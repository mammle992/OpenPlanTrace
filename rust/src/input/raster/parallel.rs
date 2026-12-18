//! An interrupted stripe may have no full-length line primitive. Anchor the
//! two inside faces to a pair of independent measured bands around labelled
//! floor space. Re-sample each column separately. A masked grid line, white
//! cut, or loss of the characteristic fill ends the observation immediately.
use super::{PdfInput, PdfRoute, Point, Primitive, RasterBand, RasterCoursePatch, Shape, extract};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Strip {
    #[serde(default)]
    pub body_only: bool,
    pub band_index: usize,
    pub opposite_index: usize,
    pub patch: RasterCoursePatch,
}

const MAX_STRIPS: usize = 64;
const MAX_SAMPLES: usize = 256_000;

#[derive(Clone, Copy)]
struct Frame {
    vertical: bool,
    near: usize,
    ascending: bool,
    depth: usize,
}

impl Frame {
    // Index zero is two samples inside the labelled room. The remaining
    // samples run from the inside edge of the wall towards the outside.
    fn cross(self, i: usize) -> usize {
        if self.ascending {
            self.near + i - 2
        } else {
            self.near + 1 - i
        }
    }
    fn rect(self, lo: usize, hi: usize, body_only: bool) -> [usize; 4] {
        let a = self.cross(if body_only { 2 } else { 0 });
        let b = self.cross(self.depth + 1);
        if self.vertical {
            [a.min(b), lo, a.max(b) + 1, hi]
        } else {
            [lo, a.min(b), hi, a.max(b) + 1]
        }
    }
    fn witness(self, profile: Option<&[u8]>, sample: impl Fn(usize) -> (u8, bool)) -> bool {
        let room = if profile.is_some() { 255 } else { sample(0).0 };
        if room < 192 {
            return false;
        }
        let mut middle = 0;
        let mut outside = 255;
        let mut inside = 255;
        for k in 0..self.depth {
            let (luma, ink) = sample(k + 2);
            if !ink
                || luma >= extract::THRESHOLD
                || profile.is_some_and(|m| m[k].abs_diff(luma) > 12)
            {
                return false;
            }
            if k < 3 {
                inside = inside.min(luma);
            }
            if k + 4 >= self.depth {
                outside = outside.min(luma);
            }
            if k >= 2 && k + 3 < self.depth && luma >= 104 {
                middle += 1;
            }
        }
        // Hollow trim, glazing rails, black pen strokes and dark furniture
        // silhouettes all lack at least one of these independent transitions.
        middle * 3 >= (self.depth - 5) * 2
            && outside <= 100
            && inside <= 155
            && room.saturating_sub(inside) >= 50
    }
}
// The optional room-side context can fall underneath a dimension text
// mask. Keep the entire body eligible and require every sample to match
// a fully observed profile measured over the seed on this same side.
fn reference(
    f: Frame,
    b: &RasterBand,
    along_scale: f64,
    patch: &RasterCoursePatch,
) -> Option<Vec<u8>> {
    let [x, y, u, v] = patch.bounds.map(|k| k as usize);
    let (a, c, t, z) = if f.vertical {
        (y, v, b.start.y, b.end.y)
    } else {
        (x, u, b.start.x, b.end.x)
    };
    if (c as f64).min(z / along_scale) - (a as f64).max(t / along_scale)
        < (3 * f.depth) as f64 - 1e-6
    {
        return None;
    }
    Some(
        (2..f.depth + 2)
            .map(|k| {
                let cross = f.cross(k);
                let mut vals: Vec<_> = (a..c)
                    .map(|i| {
                        patch.luma[if f.vertical {
                            (i - y) * (u - x) + cross - x
                        } else {
                            (cross - y) * (u - x) + i - x
                        }]
                    })
                    .collect();
                *vals.select_nth_unstable((c - a) / 2).1
            })
            .collect(),
    )
}

struct Pair {
    indices: [usize; 2],
    frames: [Frame; 2],
    evidence: Vec<String>,
}

fn strong(b: &RasterBand) -> bool {
    b.hatch.is_none()
        && (10.0..=48.).contains(&b.width_pixels)
        && b.start.distance(b.end) >= 7. * b.thickness
        && b.dark_fraction >= 0.97
        && (105.0..=170.).contains(&b.mean_luma)
        && b.boundary_coverage.iter().all(|v| *v >= 0.96)
}

fn pair(info: &PdfInput, sources: &[Primitive], size: [f64; 2]) -> Option<Pair> {
    if info.route != PdfRoute::Mixed
        || info.analysis_revision != 2
        || info.bands.len() > 4096
        || info.render_width == 0
        || info.render_height == 0
        || info.render_width > 32768
        || info.render_height > 32768
        || !size.iter().all(|v| v.is_finite() && *v > 0.)
        || sources.len() > 80_000
    {
        return None;
    }
    let seeds: Vec<_> = info
        .bands
        .iter()
        .enumerate()
        .filter(|(_, b)| strong(b))
        .collect();
    if !(2..=128).contains(&seeds.len()) {
        return None;
    }
    let tags = crate::room_labels::observe(sources).ok()?.records;
    if !(2..=128).contains(&tags.len()) {
        return None;
    }
    let mut pairs = vec![];
    let mut work = 0usize;
    for &(i, a) in &seeds {
        let v = a.start.x == a.end.x;
        let orient = |p: Point| if v { Point::new(p.y, p.x) } else { p };
        let (start, end) = (orient(a.start), orient(a.end));
        for &(j, b) in &seeds {
            let (u, w) = (orient(b.start), orient(b.end));
            let depth = a.thickness.min(b.thickness);
            let gap = u.y - start.y;
            let lo = start.x.max(u.x);
            let hi = end.x.min(w.x);
            if start.y != end.y
                || u.y != w.y
                || gap < 18. * depth
                || hi - lo < 6. * depth
                || a.thickness.max(b.thickness) > depth * 1.33
                || (a.mean_luma - b.mean_luma).abs() > 14.
                || a.face_source_ids
                    .iter()
                    .any(|id| b.face_source_ids.contains(id))
            {
                continue;
            }
            let [pixels, extent] = if v {
                [info.render_width as f64, size[0]]
            } else {
                [info.render_height as f64, size[1]]
            };
            let unit = extent / pixels;
            let f = (start.y + a.thickness * 0.5) / unit;
            let g = (u.y - b.thickness * 0.5) / unit;
            if !(f > 0.
                && g < pixels
                && (f - f.round()).abs() < 0.01
                && (g - g.round()).abs() < 0.01)
            {
                continue;
            }
            // A thicker pen fringe at one face cannot enlarge the body.
            // Keep the entire depth supported by both chosen measurements.
            let d = depth / unit;
            let depth_px = (d + 1e-6).floor() as usize;
            if !(10..=48).contains(&depth_px) || f < d + 1. || g + d + 1. >= pixels {
                continue;
            }
            let mut left = None;
            let mut right = None;
            for tag in &tags {
                let q = orient(tag.anchor);
                if q.y < start.y + gap * 0.15
                    || q.y > u.y - gap * 0.15
                    || tag.label_source_id.is_none()
                    || tag.area_square_meters < 4.
                    || tag.area_source_ids.is_empty()
                {
                    continue;
                }
                if q.x < lo && q.x > lo - 2. * gap {
                    left = Some(tag);
                }
                if q.x > hi && q.x < hi + 2. * gap {
                    right = Some(tag);
                }
            }
            let (Some(l), Some(r)) = (left, right) else {
                continue;
            };
            work += 1;
            if work > 256 {
                return None;
            }
            let mut evidence = a.face_source_ids.to_vec();
            evidence.extend(b.face_source_ids.clone());
            for t in [l, r] {
                evidence.extend(t.label_source_id.iter().cloned());
                evidence.extend(t.area_source_ids.iter().cloned());
            }
            pairs.push((
                hi - lo,
                Pair {
                    indices: [i, j],
                    frames: [
                        Frame {
                            vertical: v,
                            near: f.round() as usize,
                            ascending: false,
                            depth: depth_px,
                        },
                        Frame {
                            vertical: v,
                            near: g.round() as usize,
                            ascending: true,
                            depth: depth_px,
                        },
                    ],
                    evidence,
                },
            ));
        }
    }
    // Do not extrapolate several independent wall rows into each other.
    pairs.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.frames[0].depth.cmp(&b.1.frames[0].depth))
    });
    let best = &pairs.first()?.1;
    if pairs.iter().any(|(_, other)| {
        other
            .frames
            .iter()
            .zip(&best.frames)
            .any(|(f, g)| f.vertical != g.vertical || f.near != g.near)
    }) {
        return None;
    }
    Some(pairs.remove(0).1)
}

pub(super) fn collect(
    info: &PdfInput,
    sources: &[Primitive],
    size: [f64; 2],
    rgba: &[u8],
    eligible: &[bool],
    remaining: &mut usize,
) -> Vec<Strip> {
    let Some(p) = pair(info, sources, size) else {
        return vec![];
    };
    let w = info.render_width;
    let mut result = vec![];
    let mut budget = MAX_SAMPLES.min(*remaining);
    for (side, f) in p.frames.into_iter().enumerate() {
        let limit = if f.vertical { info.render_height } else { w };
        let stride = f.depth + 2;
        let [x, y, u, v] = f.rect(0, limit, false);
        let mut raw = Vec::with_capacity((u - x) * (v - y) * 4);
        for row in y..v {
            raw.extend_from_slice(&rgba[4 * (row * w + x)..4 * (row * w + u)]);
        }
        let (luma, neutral_ink) = extract::luma_and_ink(&raw, None);
        let at = |a, b| {
            if f.vertical {
                a * stride + b - x
            } else {
                (b - y) * limit + a
            }
        };
        let mut profile = None;
        for body_only in [false, true] {
            if body_only && profile.is_none() {
                break;
            }
            let mut first = 0;
            let mut count = 0;
            for a in 0..=limit {
                let allowed = |k| {
                    let c = f.cross(k);
                    eligible[if f.vertical { a * w + c } else { c * w + a }]
                };
                if a < limit
                    && body_only != (allowed(0) && allowed(1))
                    && (2..stride).all(allowed)
                    && f.witness(if body_only { profile.as_deref() } else { None }, |k| {
                        let i = at(a, f.cross(k));
                        (luma[i], neutral_ink[i])
                    })
                {
                    continue;
                }
                if a - first >= 3 * f.depth {
                    let bounds = f.rect(first, a, body_only);
                    let [x0, y0, x1, y1] = bounds;
                    let n = (x1 - x0) * (y1 - y0);
                    if n > budget || result.len() >= MAX_STRIPS {
                        return vec![];
                    }
                    budget -= n;
                    let mut patch = RasterCoursePatch {
                        bounds: bounds.map(|k| k as u32),
                        luma: Vec::with_capacity(n),
                        neutral_ink: Vec::with_capacity(n),
                    };
                    for row in y0..y1 {
                        let b = (row - y) * (u - x) + x0 - x;
                        patch.luma.extend_from_slice(&luma[b..b + x1 - x0]);
                        patch
                            .neutral_ink
                            .extend_from_slice(&neutral_ink[b..b + x1 - x0]);
                    }
                    if profile.is_none() {
                        profile = reference(
                            f,
                            &info.bands[p.indices[side]],
                            size[usize::from(f.vertical)] / limit as f64,
                            &patch,
                        );
                    }
                    result.push(Strip {
                        body_only,
                        band_index: p.indices[side],
                        opposite_index: p.indices[1 - side],
                        patch,
                    });
                    count += a - first;
                }
                first = a + 1;
            }
            if !body_only && (count < 20 * f.depth || profile.is_none()) {
                return vec![];
            }
        }
    }
    *remaining -= result.iter().map(|s| s.patch.luma.len()).sum::<usize>();
    result
}

pub(crate) struct Verified {
    pub start: Point,
    pub end: Point,
    pub width: f64,
    pub images: Vec<String>,
    pub support: Vec<String>,
}
pub(crate) fn verify(
    info: &PdfInput,
    sources: &[Primitive],
    size: [f64; 2],
) -> Result<Vec<Verified>, String> {
    let rows = &info.raster_parallel_strips;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    const ERR: &str = "invalid measured parallel raster strip";
    if rows.len() > MAX_STRIPS {
        return Err(ERR.into());
    }
    let p = pair(info, sources, size).ok_or(ERR)?;
    let sx = size[0] / info.render_width as f64;
    let sy = size[1] / info.render_height as f64;
    let images: Vec<_> = sources
        .iter()
        .filter_map(|s| match s.shape {
            Shape::Image { min, max } if info.source_image_ids.binary_search(&s.id).is_ok() => {
                Some((&s.id, min, max))
            }
            _ => None,
        })
        .collect();
    let mut totals = [0; 2];
    let mut ranges: [Vec<(usize, usize)>; 2] = Default::default();
    let mut profiles: [Option<Vec<u8>>; 2] = [None, None];
    let mut out = vec![];
    for r in rows {
        let side = usize::from(r.band_index != p.indices[0]);
        let f = p.frames[side];
        let [x, y, u, v] = r.patch.bounds.map(|n| n as usize);
        let [lo, hi] = if f.vertical { [y, v] } else { [x, u] };
        if [r.band_index, r.opposite_index] != [p.indices[side], p.indices[1 - side]]
            || x >= u
            || y >= v
            || u > info.render_width
            || v > info.render_height
            || f.rect(lo, hi, r.body_only) != [x, y, u, v]
            || hi - lo < 3 * f.depth
            || ranges[side].iter().any(|&(a, b)| lo < b && hi > a)
            || r.patch.luma.len() != (u - x) * (v - y)
            || r.patch.neutral_ink.len() != r.patch.luma.len()
        {
            return Err(ERR.into());
        }
        let profile = if r.body_only {
            Some(profiles[side].as_deref().ok_or(ERR)?)
        } else {
            None
        };
        for a in lo..hi {
            if !f.witness(profile, |k| {
                let c = f.cross(k);
                let i = if f.vertical {
                    (a - y) * (u - x) + c - x
                } else {
                    (c - y) * (u - x) + a - x
                };
                (r.patch.luma[i], r.patch.neutral_ink[i])
            }) {
                return Err(ERR.into());
            }
        }
        if !r.body_only {
            totals[side] += hi - lo;
            if profiles[side].is_none() {
                profiles[side] = reference(
                    f,
                    &info.bands[r.band_index],
                    if f.vertical { sy } else { sx },
                    &r.patch,
                );
            }
        }
        ranges[side].push((lo, hi));
        let mut ids: Vec<_> = images
            .iter()
            .filter(|(_, a, b)| {
                a.x < u as f64 * sx
                    && a.y < v as f64 * sy
                    && b.x > x as f64 * sx
                    && b.y > y as f64 * sy
            })
            .map(|(id, _, _)| (*id).clone())
            .collect();
        ids.sort_unstable();
        if ids.is_empty() || ids.len() > 128 {
            return Err(ERR.into());
        }
        let mid = f.near as f64 + (if f.ascending { 0.5 } else { -0.5 }) * f.depth as f64;
        let point = |t: usize| {
            if f.vertical {
                Point::new(mid * sx, t as f64 * sy)
            } else {
                Point::new(t as f64 * sx, mid * sy)
            }
        };
        out.push(Verified {
            start: point(lo),
            end: point(hi),
            width: f.depth as f64 * if f.vertical { sx } else { sy },
            images: ids,
            support: p.evidence.clone(),
        });
    }
    if profiles.iter().any(Option::is_none)
        || totals.iter().any(|n| *n < 20 * p.frames[0].depth)
        || rows.iter().map(|r| r.patch.luma.len()).sum::<usize>() > MAX_SAMPLES
    {
        return Err(ERR.into());
    }
    Ok(out)
}
