//! Glazing requires two verified, collinear wall ends AND a visible frame
//! between them. Reuse the rendered samples, retaining only the small gap
//! and its two shoulders so export can repeat the same measurement.
use super::{PdfInput, PdfRoute, Point, Primitive, RasterCoursePatch, Shape, extract, support};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub solid: bool,
    pub before: usize,
    pub after: usize,
    /// Distances from the adjacent wall tips inward to the visible pane.
    pub pane_inset: [usize; 2],
    pub patch: RasterCoursePatch,
}
pub(crate) struct Verified {
    pub tips: [Point; 2],
    pub width: f64,
    pub images: Vec<String>,
}

const LIMIT: usize = 32;
const AREA: usize = 400_000;
const PAD: usize = 10;

#[derive(Clone, Copy)]
struct End<'a> {
    vertical: bool,
    along: usize,
    mid: f64,
    depth: usize,
    patch: &'a RasterCoursePatch,
}
fn endpoint(info: &PdfInput, solid: bool, i: usize, before: bool) -> Option<End<'_>> {
    let (vertical, along, cross, slope, patch) = if solid {
        let r = info.raster_solid_strips.get(i)?;
        (r.vertical, r.along, r.cross, r.slope, &r.patch)
    } else {
        let r = info.raster_faint_strips.get(i)?;
        (r.vertical, r.along, r.cross, 0, &r.patch)
    };
    let [a, b] = along.map(|v| v as usize);
    let [l, r] = cross.map(|v| v as usize);
    if a >= b || l >= r || b > 32768 || r > 32768 || slope.unsigned_abs() > 145 {
        return None;
    }
    let t = if before { b } else { a };
    let mid = (l + r + usize::from(!solid)) as f64 * 0.5
        + (t as f64 - (a + b) as f64 * 0.5) * slope as f64 / 4096.;
    Some(End {
        vertical,
        along: t,
        mid,
        depth: r - l,
        patch,
    })
}

#[derive(Clone, Copy)]
struct Gap {
    solid: bool,
    vertical: bool,
    length: usize,
    depth: usize,
}
impl Gap {
    fn between(a: End, b: End, solid: bool, w: usize, h: usize) -> Option<(Self, [usize; 4])> {
        let length = b.along.checked_sub(a.along)?;
        let depth = (a.depth + b.depth).div_ceil(2);
        if a.vertical != b.vertical
            || (a.mid - b.mid).abs() > depth as f64 * 0.25
            || a.depth.abs_diff(b.depth) * 5 > depth
            || !(11..=128).contains(&depth)
            || length > 480
            || length < depth
            || (solid && (depth < 32 || length > 5 * depth))
            || (!solid && !(3 * depth..=9 * depth).contains(&length))
        {
            return None;
        }
        let pos = ((a.mid + b.mid - depth as f64 - f64::from(!solid)) * 0.5).round() as usize;
        let l = pos.checked_sub(PAD)?;
        let r = pos + depth + PAD + 1;
        let start = a.along.checked_sub(PAD)?;
        let end = b.along + PAD;
        let rect = if a.vertical {
            [l, start, r, end]
        } else {
            [start, l, end, r]
        };
        (rect[2] <= w && rect[3] <= h).then_some((
            Self {
                solid,
                vertical: a.vertical,
                length,
                depth,
            },
            rect,
        ))
    }

    fn sample(self, p: &RasterCoursePatch, t: usize, j: usize) -> u8 {
        let k = if self.vertical {
            t * (self.depth + 2 * PAD + 1) + j
        } else {
            j * (self.length + 2 * PAD) + t
        };
        let value = p.luma[k];
        // The hollow-face detector works on contrasts against tinted
        // paper. Whitening non-neutral paper here would invent rail edges.
        if self.solid && value < extract::THRESHOLD && !p.neutral_ink[k] {
            255
        } else {
            value
        }
    }

    // In a heavy filled cut a narrow dark pane crosses the reveal.
    // Require a continuous central rail, two spreading shoulders and
    // substantial wall material outside both shoulders.
    fn reveal(self, p: &RasterCoursePatch) -> Option<[usize; 2]> {
        let (n, w) = (self.length, self.depth);
        let mut profile = Vec::with_capacity(n + 2 * PAD);
        for t in 0..n + 2 * PAD {
            let dark = |&j: &usize| self.sample(p, t, PAD + j) < 135;
            if (w * 3 / 10..w * 7 / 10).filter(dark).count() * 12 < w {
                return None;
            }
            profile.push((0..w).filter(dark).count() * 1000 / w);
        }
        let span = &profile[PAD..n + PAD];
        let thin = |&s: &usize| s < 275;
        let first = span.iter().position(thin)?;
        let end = span.iter().rposition(thin)? + 1;
        // A cross-wall running into a rail must never be bridged. Check the
        // whole interior, including any second wall beyond a narrow pane.
        if !span[first..end].iter().all(thin)
            || (end - first) * 5 < n * 3
            || (end - first) * 4 < 3 * w
        {
            return None;
        }
        // Separated bars, diagonal marks and dashed lines do not form a
        // common central strip even if every column contains some ink.
        let common = (w / 4..3 * w / 4)
            .filter(|&j| {
                (first..end)
                    .filter(|&t| self.sample(p, t + PAD, j + PAD) < 135)
                    .count()
                    * 20
                    >= (end - first) * 19
            })
            .count();
        if common * 16 < w {
            return None;
        }
        for shoulder in [&profile[..PAD + first], &profile[PAD + end..]] {
            if shoulder.len() > PAD + w / 2
                || shoulder
                    .iter()
                    .filter(|&&s| (275..=805).contains(&s))
                    .count()
                    * 20
                    < w
                || !shoulder.iter().any(|&s| s >= 700)
            {
                return None;
            }
        }
        Some([first, end])
    }

    // An outline frame has at least three separated longitudinal rails
    // and two darker transverse caps. Estimate paper locally for old scans.
    fn outlines(self, p: &RasterCoursePatch) -> Option<[usize; 2]> {
        let (n, w) = (self.length, self.depth);
        let middle = PAD + n / 5..PAD + n - n / 5;
        let rows = 0..w + 2 * PAD + 1;
        let means: Vec<_> = rows
            .map(|j| {
                middle
                    .clone()
                    .map(|t| self.sample(p, t, j) as usize)
                    .sum::<usize>()
                    / middle.len()
            })
            .collect();
        let paper = *means.iter().max()?;
        let faded = paper < 190;
        let threshold = paper.checked_sub(if faded { 14 } else { 80 })?;
        let mut rails = Vec::new();
        let mut j = 1;
        while j < means.len() - 1 {
            if means[j] >= threshold {
                j += 1;
                continue;
            }
            let a = j;
            while j < means.len() && means[j] < threshold {
                j += 1
            }
            if j == means.len() || j - a > 6.max(w / 3) {
                continue;
            }
            let peak = (a..j).min_by_key(|&r| means[r])?;
            rails.push(peak);
        }
        if !(3..=5).contains(&rails.len()) {
            return None;
        }
        let (a, b) = (rails[0], *rails.last()?);
        if (b - a) * 5 < w * 4 || (b - a) * 3 > w * 5 || (a + b).abs_diff(w + 2 * PAD) > w {
            return None;
        }
        let darkness = |t: usize| {
            (a..=b)
                .map(|j| self.sample(p, t + PAD, j) as usize)
                .sum::<usize>()
                / (b - a + 1)
        };
        let search = w.min(n / 4);
        let left = (0..search).min_by_key(|&t| darkness(t))?;
        let right = (n - search..n).min_by_key(|&t| darkness(t))?;
        let center = means[a..=b].iter().sum::<usize>() / (b - a + 1);
        let cap = darkness(left).max(darkness(right));
        let min_contrast = if faded { 20 } else { 55 };
        if cap + min_contrast > center {
            return None;
        }
        // Confirm that both caps cross the entire frame and the rails
        // reach them. Allow a few speckled samples on faded scans only.
        let dark = |t: usize, j: usize| (self.sample(p, t + PAD, j) as usize) < threshold;
        for t in [left, right] {
            if (a..=b).filter(|&j| dark(t, j)).count() * 10 < 9 * (b - a + 1) {
                return None;
            }
        }
        for peak in rails {
            let mut gap = 0;
            let mut hits = 0;
            for t in left..=right {
                if (peak - 1..=peak + 1).any(|j| dark(t, j)) {
                    gap = 0;
                    hits += 1;
                } else {
                    gap += 1;
                    if gap > 3.max(w / 2) {
                        return None;
                    }
                }
            }
            if hits * 5 < 4 * (right - left + 1) {
                return None;
            }
        }
        Some([left, right])
    }
    fn frame(self, p: &RasterCoursePatch) -> Option<[usize; 2]> {
        let area = (self.depth + 2 * PAD + 1) * (self.length + 2 * PAD);
        if p.luma.len() != area || p.neutral_ink.len() != area {
            return None;
        }
        if self.solid {
            self.reveal(p)
        } else {
            self.outlines(p)
        }
    }
}

pub(crate) fn capture(rgba: &[u8], w: usize, rect: [usize; 4]) -> RasterCoursePatch {
    let [x, y, u, v] = rect;
    let mut bytes = Vec::with_capacity(4 * (u - x) * (v - y));
    for row in y..v {
        bytes.extend_from_slice(&rgba[4 * (w * row + x)..4 * (w * row + u)])
    }
    let (luma, neutral_ink) = extract::luma_and_ink(&bytes, None);
    RasterCoursePatch {
        bounds: rect.map(|i| i as u32),
        luma,
        neutral_ink,
    }
}

pub(super) fn collect(
    info: &PdfInput,
    rgba: &[u8],
    eligible: &[bool],
    remaining: &mut usize,
) -> Vec<Receipt> {
    let (w, h) = (info.render_width, info.render_height);
    let mut out = vec![];
    if info.route != PdfRoute::Raster
        || w.max(h) > 32768
        || w.min(h) < 256
        || rgba.len() != 4 * w * h
        || eligible.len() != w * h
    {
        return out;
    }
    let mut work = 3_000_000usize;
    let mut budget = AREA.min(*remaining);
    for (solid, count) in [
        (false, info.raster_faint_strips.len()),
        (true, info.raster_solid_strips.len()),
    ] {
        for before in 0..count {
            let Some(a) = endpoint(info, solid, before, true) else {
                continue;
            };
            for after in 0..count {
                let Some(b) = endpoint(info, solid, after, false) else {
                    continue;
                };
                let Some((gap, rect)) = Gap::between(a, b, solid, w, h) else {
                    continue;
                };
                let area = (rect[2] - rect[0]) * (rect[3] - rect[1]);
                let Some(rest) = work.checked_sub(area) else {
                    return out;
                };
                work = rest;
                if area > budget || !support::supported_box(eligible, w, rect) {
                    continue;
                }
                let patch = capture(rgba, w, rect);
                if let Some([l, r]) = gap.frame(&patch) {
                    let pane_inset = [l, gap.length - r];
                    out.push(Receipt {
                        solid,
                        before,
                        after,
                        pane_inset,
                        patch,
                    });
                    budget -= area;
                    *remaining -= area;
                    if out.len() >= LIMIT {
                        return out;
                    }
                }
            }
        }
    }
    out
}

// A repeated pixel must agree with its independently verified wall patch.
fn agrees(p: &RasterCoursePatch, q: &RasterCoursePatch) -> bool {
    let [x, y, u, v] = p.bounds.map(|n| n as usize);
    let [a, b, c, d] = q.bounds.map(|n| n as usize);
    if x.max(a) >= u.min(c) || y.max(b) >= v.min(d) || c.max(d) > 32768 {
        return false;
    }
    for j in y.max(b)..v.min(d) {
        for i in x.max(a)..u.min(c) {
            let m = (j - y) * (u - x) + i - x;
            let n = (j - b) * (c - a) + i - a;
            if p.luma.get(m) != q.luma.get(n) || p.neutral_ink.get(m) != q.neutral_ink.get(n) {
                return false;
            }
        }
    }
    true
}

pub(crate) fn verify(
    info: &PdfInput,
    sources: &[Primitive],
    size: [f64; 2],
) -> Result<Vec<Verified>, String> {
    const ERR: &str = "invalid bounded glazing evidence";
    if info.raster_glazing.is_empty() {
        return Ok(vec![]);
    }
    let (w, h) = (info.render_width, info.render_height);
    if info.route != PdfRoute::Raster
        || info.threshold != extract::THRESHOLD
        || w.max(h) > 32768
        || w.min(h) < 256
        || info.raster_glazing.len() > LIMIT
        || size.iter().any(|s| !s.is_finite() || *s <= 0.)
    {
        return Err(ERR.into());
    }
    let (sx, sy) = (size[0] / w as f64, size[1] / h as f64);
    let mut budget = AREA;
    let mut prev = None;
    let mut out = vec![];
    for r in &info.raster_glazing {
        let key = (r.solid, r.before, r.after);
        if prev.replace(key).is_some_and(|k| k >= key) {
            return Err(ERR.into());
        }
        let a = endpoint(info, r.solid, r.before, true).ok_or(ERR)?;
        let b = endpoint(info, r.solid, r.after, false).ok_or(ERR)?;
        let (gap, rect) = Gap::between(a, b, r.solid, w, h).ok_or(ERR)?;
        let [x, y, u, v] = rect;
        budget = budget.checked_sub((u - x) * (v - y)).ok_or(ERR)?;
        let p = &r.patch;
        if p.bounds != rect.map(|i| i as u32)
            || p.luma.len() != (u - x) * (v - y)
            || p.neutral_ink.len() != p.luma.len()
            || p.luma
                .iter()
                .zip(&p.neutral_ink)
                .any(|(&q, &ink)| ink && q >= extract::THRESHOLD)
            || !agrees(p, a.patch)
            || !agrees(p, b.patch)
        {
            return Err(ERR.into());
        }
        let [left, right] = gap.frame(p).ok_or(ERR)?;
        if [left, gap.length - right] != r.pane_inset {
            return Err(ERR.into());
        }
        let mut images: Vec<_> = sources
            .iter()
            .filter_map(|s| match s.shape {
                Shape::Image { min, max }
                    if min.x < u as f64 * sx
                        && max.x > x as f64 * sx
                        && min.y < v as f64 * sy
                        && max.y > y as f64 * sy
                        && info.source_image_ids.binary_search(&s.id).is_ok() =>
                {
                    Some(s.id.clone())
                }
                _ => None,
            })
            .collect();
        images.sort_unstable();
        images.dedup();
        if images.is_empty() || images.len() > 128 {
            return Err(ERR.into());
        }
        let tips = [a, b].map(|e| {
            if e.vertical {
                Point::new(sx * e.mid, sy * e.along as f64)
            } else {
                Point::new(sx * e.along as f64, sy * e.mid)
            }
        });
        out.push(Verified {
            tips,
            width: gap.depth as f64 * if gap.vertical { sx } else { sy },
            images,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(g: Gap, ink: impl Fn(isize, isize) -> bool) -> RasterCoursePatch {
        let (u, v) = (g.length + 2 * PAD, g.depth + 2 * PAD + 1);
        let (w, h) = if g.vertical { (v, u) } else { (u, v) };
        let mut luma = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let (t, j) = if g.vertical { (y, x) } else { (x, y) };
                let line = ink(t as isize - PAD as isize, j as isize - PAD as isize);
                luma.push(if line {
                    90
                } else if g.solid {
                    255
                } else {
                    155
                });
            }
        }
        RasterCoursePatch {
            bounds: [0, 0, w as u32, h as u32],
            neutral_ink: luma.iter().map(|&q| q < extract::THRESHOLD).collect(),
            luma,
        }
    }

    #[test]
    fn a_splayed_reveal_needs_one_uninterrupted_rail_and_two_shoulders() {
        for vertical in [true, false] {
            let g = Gap {
                solid: true,
                vertical,
                length: 100,
                depth: 40,
            };
            let rail = |t: isize, j: isize| {
                let edge = t.min(99 - t);
                let half = if edge < 0 {
                    20
                } else if edge < 6 {
                    16 - 2 * edge
                } else {
                    3
                };
                (20 - half..20 + half).contains(&j)
            };
            assert_eq!(g.frame(&draw(g, rail)), Some([6, 94]));
            // Blank doorway, crossing stock, and an unsplayed butt joint.
            assert_eq!(g.frame(&draw(g, |t, j| rail(t, j) && t != 44)), None);
            assert_eq!(g.frame(&draw(g, |t, j| rail(t, j) || t == 44)), None);
            assert_eq!(
                g.frame(&draw(g, |t, j| rail(t, j) && (t > 8 || (17..23).contains(&j)))),
                None
            );
        }
    }

    #[test]
    fn outline_needs_two_caps_and_an_internal_rail_on_both_axes() {
        for vertical in [true, false] {
            let g = Gap {
                solid: false,
                vertical,
                length: 96,
                depth: 16,
            };
            let glass = |t: isize, j: isize| matches!(j, 0 | 8 | 16) || matches!(t, 5 | 88);
            assert_eq!(g.frame(&draw(g, glass)), Some([5, 88]));
            let mut tinted = draw(g, glass);
            tinted.neutral_ink.fill(false);
            assert_eq!(g.frame(&tinted), Some([5, 88]));
            assert_eq!(g.frame(&draw(g, |t, j| glass(t, j) && t != 5)), None);
            assert_eq!(g.frame(&draw(g, |t, j| glass(t, j) && j != 8)), None);
            assert_eq!(
                g.frame(&draw(g, |t, j| glass(t, j) && !(50..60).contains(&t))),
                None
            );
            let mut clipped = draw(g, glass);
            clipped.neutral_ink.pop();
            assert_eq!(g.frame(&clipped), None);
        }
    }

    #[test]
    fn recheck_retained_caps_host_agreement_and_exact_budgets() {
        use crate::input::raster::faint::Strip;
        let mut info: PdfInput = serde_json::from_value(serde_json::json!({
            "route":"raster","analysisRevision":1,"vectorPrimitiveCount":0,
            "sourceImageIds":["image"],"imageCoverage":1.,
            "renderWidth":400,"renderHeight":400,"threshold":174,
            "rasterSourceIds":[],"bands":[]
        }))
        .unwrap();
        let src = [Primitive {
            id: "image".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Image {
                min: Point::new(0., 0.),
                max: Point::new(400., 400.),
            },
        }];
        let mut rgba = vec![255; 400 * 400 * 4];
        for y in 80..=96 {
            for x in 20..380 {
                if y == 80
                    || y == 96
                    || x == 155
                    || x == 238
                    || (y == 88 && (155..=238).contains(&x))
                {
                    let n = 4 * (y * 400 + x);
                    rgba[n..n + 3].fill(55);
                }
            }
        }
        for [lo, hi] in [[20, 150], [246, 380]] {
            info.raster_faint_strips.push(Strip {
                vertical: false,
                cross: [80, 96],
                along: [lo, hi],
                patch: capture(&rgba, 400, [lo as usize, 56, hi as usize, 121]),
            });
        }
        let area = (96 + 2 * PAD) * (17 + 2 * PAD);
        let mut eligible = vec![true; 400 * 400];
        let mut budget = area - 1;
        assert!(collect(&info, &rgba, &eligible, &mut budget).is_empty());
        assert_eq!(budget, area - 1);
        budget = area;
        eligible[88 * 400 + 170] = false;
        assert!(collect(&info, &rgba, &eligible, &mut budget).is_empty());
        eligible.fill(true);
        info.raster_glazing = collect(&info, &rgba, &eligible, &mut budget);
        assert_eq!(budget, 0);
        let recheck = |input: &PdfInput| verify(input, &src, [400., 400.]);
        let proof = recheck(&info).unwrap();
        assert_eq!(proof.len(), 1);
        assert_eq!(
            proof[0].tips,
            [Point::new(150., 88.5), Point::new(246., 88.5)]
        );
        assert_eq!(info.raster_glazing[0].pane_inset, [5, 8]);
        assert!(verify(&info, &[], [400., 400.]).is_err());
        let mut fake = info.clone();
        fake.raster_glazing[0].pane_inset[0] += 1;
        assert!(recheck(&fake).is_err());
        let mut fake = info.clone();
        fake.raster_glazing[0].patch.luma[0] -= 1;
        assert!(recheck(&fake).is_err());
        let mut fake = info.clone();
        fake.raster_glazing.push(info.raster_glazing[0].clone());
        assert!(recheck(&fake).is_err());
        info.raster_glazing[0].after = usize::MAX;
        assert!(recheck(&info).is_err());
    }
}
