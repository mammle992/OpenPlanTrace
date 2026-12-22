//! Verify ambiguous breaks in one face using the original rendered pixels.
//! A shared intact face localizes a narrow strip. Only store successful,
//! image-supported proofs and remeasure them on replay.
use super::{
    PdfInput, PdfRoute, Point, Primitive, RasterBand, RasterCoursePatch, Shape, glazing, support,
};
use serde::{Deserialize, Serialize};

const PATCH_LIMIT: usize = 65_536;
const STRIP_LIMIT: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub band_index: usize,
    pub patch: RasterCoursePatch,
}

pub(crate) struct Section {
    pub first: usize,
    pub second: Option<usize>,
    pub start: Point,
    pub end: Point,
    pub ids: Vec<String>,
    rect: [usize; 4],
    vertical: bool,
}

#[derive(Clone, Copy)]
struct Face<'a> {
    id: &'a str,
    vertical: bool,
    cross: f64,
    lo: f64,
    hi: f64,
}

fn face<'a>(s: &'a Primitive, scale: [f64; 2]) -> Option<Face<'a>> {
    let Shape::Line { start, end } = s.shape else {
        return None;
    };
    if !s.id.starts_with("raster:face:") {
        return None;
    }
    let vertical = start.x == end.x;
    let (c, a, b) = if vertical {
        (start.x / scale[0], start.y / scale[1], end.y / scale[1])
    } else if start.y == end.y {
        (start.y / scale[1], start.x / scale[0], end.x / scale[0])
    } else {
        return None;
    };
    Some(Face {
        id: &s.id,
        vertical,
        cross: c,
        lo: a.min(b),
        hi: a.max(b),
    })
}
fn dense(b: &RasterBand) -> bool {
    b.dark_fraction >= 0.9 && b.mean_luma <= 30. && b.boundary_coverage.iter().all(|&x| x >= 0.98)
}

fn candidate(
    info: &PdfInput,
    lines: &[Face<'_>],
    scale: [f64; 2],
    i: usize,
    side: usize,
) -> Option<Section> {
    let b = &info.bands[i];
    let t = b.width_pixels;
    let solid = dense(b);
    if b.hatch.is_some()
        || !(11. ..=20.).contains(&t)
        || (!solid
            && (!(0.3..=0.62).contains(&b.dark_fraction)
                || b.boundary_coverage.iter().any(|&v| v < 0.93)))
    {
        return None;
    }
    let shared = lines.iter().find(|f| f.id == b.face_source_ids[side])?;
    let other = lines.iter().find(|f| f.id == b.face_source_ids[1 - side])?;
    let vertical = shared.vertical;
    let length = shared.hi - shared.lo;
    if shared.vertical != other.vertical
        || ((shared.cross - other.cross).abs() - t).abs() > 1e-5
        || length < (if solid { 6. } else { 12. }) * t
        || length > 40. * t
    {
        return None;
    }
    let mut parts = Vec::new();
    for f in lines {
        if f.vertical != vertical || f.hi.min(shared.hi) - f.lo.max(shared.lo) <= t {
            continue;
        }
        if (f.cross - other.cross).abs() <= 1e-5 {
            if parts.len() >= 6 {
                return None;
            }
            parts.push(*f);
        } else if (f.cross - 0.5 * (shared.cross + other.cross)).abs() < 0.24 * t
            && f.hi.min(shared.hi) - f.lo.max(shared.lo) > 3. * t
        {
            return None;
        }
    }
    parts.sort_unstable_by(|a, b| a.lo.total_cmp(&b.lo));
    let first = parts.first()?;
    let last = parts.last()?;
    if !parts.iter().any(|p| p.id == other.id) {
        return None;
    }
    let along = scale[vertical as usize];
    let extents = |band: &RasterBand| {
        let (a, b) = if vertical {
            (band.start.y, band.end.y)
        } else {
            (band.start.x, band.end.x)
        };
        (a.min(b) / along, a.max(b) / along)
    };
    let (lo, hi, second) = if solid {
        // A solid interruption needs two separately measured dense shoulders.
        let [l, r] = parts.as_slice() else {
            return None;
        };
        if l.id != other.id || r.lo <= l.hi || r.lo - l.hi > 0.5 * t {
            return None;
        }
        let (a, z) = extents(b);
        if z - a < 3. * t || (z - l.hi).abs() > 1e-5 {
            return None;
        }
        let j = info.bands.iter().position(|q| {
            let (a, z) = extents(q);
            q.face_source_ids[side] == shared.id
                && q.face_source_ids[1 - side] == r.id
                && q.hatch.is_none()
                && dense(q)
                && (a - r.lo).abs() < 1e-5
                && z - a >= 3. * t
                && (q.width_pixels - t).abs() < 1e-5
        })?;
        (z, r.lo, Some(j))
    } else {
        // Textured material must recur through the entire common extent,
        // including every break. The uninterrupted edge bounds both tips.
        if parts.len() < 3
            || first.lo > shared.lo + t
            || last.hi < shared.hi - t
            || parts
                .windows(2)
                .any(|w| w[1].lo <= w[0].hi || w[1].lo - w[0].hi > 2. * t)
        {
            return None;
        }
        (first.lo.max(shared.lo), last.hi.min(shared.hi), None)
    };
    let center = if vertical { b.start.x } else { b.start.y };
    let point = |j: f64| {
        if vertical {
            Point::new(center, j * along)
        } else {
            Point::new(j * along, center)
        }
    };
    let c = ((shared.cross.min(other.cross) + 1e-6).floor() as usize).checked_sub(4)?;
    let d = ((shared.cross.max(other.cross) - 1e-6).ceil() as usize).checked_add(4)?;
    let a = lo.round() as usize;
    let z = hi.round() as usize;
    let rect = if vertical { [c, a, d, z] } else { [a, c, z, d] };
    if (lo - a as f64).abs() > 1e-5
        || (hi - z as f64).abs() > 1e-5
        || a >= z
        || c >= d
        || rect[2] > info.render_width
        || rect[3] > info.render_height
    {
        return None;
    }
    let mut ids = vec![shared.id.to_string()];
    ids.extend(parts.iter().map(|p| p.id.to_string()));
    Some(Section {
        first: i,
        second,
        start: point(lo),
        end: point(hi),
        ids,
        rect,
        vertical,
    })
}

fn candidates(info: &PdfInput, src: &[Primitive], size: [f64; 2]) -> Vec<Section> {
    if info.route != PdfRoute::Raster
        || info.analysis_revision != 1
        || info.source_image_ids.len() != 1
        || info.render_width == 0
        || info.render_height == 0
        || info.raster_source_ids.len() > 12000
        || info.bands.len() > 512
        || info.raster_source_ids.len() * info.bands.len() > 2_000_000
    {
        return vec![];
    }
    let scale = [
        size[0] / info.render_width as f64,
        size[1] / info.render_height as f64,
    ];
    let lines: Vec<_> = src.iter().filter_map(|p| face(p, scale)).collect();
    let mut out: Vec<Section> = Vec::new();
    for i in 0..info.bands.len() {
        for side in [0, 1] {
            if let Some(q) = candidate(info, &lines, scale, i, side) {
                if !out.iter().any(|r| r.rect == q.rect) {
                    out.push(q);
                    if out.len() == STRIP_LIMIT {
                        return out;
                    }
                }
                break;
            }
        }
    }
    out
}

fn holds(q: &Section, p: &RasterCoursePatch) -> bool {
    let [x, y, u, v] = q.rect;
    let (w, h) = (u - x, v - y);
    if p.bounds != q.rect.map(|j| j as u32) || p.luma.len() != w * h || p.neutral_ink.len() != w * h
    {
        return false;
    }
    let (n, m) = if q.vertical { (h, w) } else { (w, h) };
    if n == 0 || !(19..=30).contains(&m) {
        return false;
    }
    let mut rail = [0usize; 2];
    let mut white = [0usize; 2];
    let mut run = [0usize; 2];
    let mut transitions = 0usize;
    let mut mixed = 0usize;
    let mut prev = 0usize;
    let mut stable = 0usize;
    let mut blank = 0usize;
    let dense = q.second.is_some();
    for i in 0..n {
        let idx = |j| if q.vertical { i * w + j } else { j * w + i };
        let ink = |j| p.neutral_ink[idx(j)] && p.luma[idx(j)] < 174;
        for (j, edge) in [4, m - 4].into_iter().enumerate() {
            if (edge - 2..edge + 2).any(ink) {
                rail[j] += 1;
                run[j] = 0;
            } else {
                run[j] += 1;
                // A light patch in one side is possible on a photocopy.
                // Its extent is limited by the local material thickness.
                if dense || run[j] > (m - 8) / 4 {
                    return false;
                }
            }
            let g = if j == 0 { 0 } else { m - 2 };
            if (g..g + 2).all(|k| p.luma[idx(k)] > 210) {
                white[j] += 1;
            }
        }
        let mut mask = 0usize;
        for j in 7..m - 7 {
            let dark = ink(j);
            if dense && (!dark || p.luma[idx(j)] >= 90) {
                return false;
            }
            mask = (mask << 1) | usize::from(dark);
        }
        if run[0] > 0 && run[1] > 0 {
            return false;
        }
        if mask == 0 {
            // A diagonal hatch can leave a single empty interior row.
            // Require both rails, neighbouring interior strokes and no
            // second empty row anywhere along the entire strip.
            if dense || blank != 0 || prev == 0 || i + 1 == n || run != [0, 0] {
                return false;
            }
            blank += 1;
        } else if run != [0, 0] && mask.count_ones() < 2 {
            return false;
        } else if mask != (1usize << (m - 14)) - 1 {
            mixed += 1;
        }
        if mask != prev {
            transitions += 1;
            stable = 0;
        } else {
            stable += 1;
        }
        if !dense && stable > 10 {
            return false;
        }
        prev = mask;
    }
    rail.iter().all(|&s| s * 100 >= n * 90)
        && white.iter().all(|&s| s * 100 >= n * 55)
        && white.iter().any(|&s| s * 100 >= n * 85)
        && (dense || (mixed * 100 >= n * 80 && transitions * 100 >= n * 35))
}

pub(super) fn collect(
    info: &PdfInput,
    src: &[Primitive],
    size: [f64; 2],
    rgba: &[u8],
    eligible: &[bool],
    remaining: &mut usize,
) -> Vec<Receipt> {
    let mut out = vec![];
    let mut budget = PATCH_LIMIT.min(*remaining);
    for q in candidates(info, src, size) {
        let [x, y, u, v] = q.rect;
        let area = (u - x) * (v - y);
        if area > budget || !support::supported_box(eligible, info.render_width, q.rect) {
            continue;
        }
        let patch = glazing::capture(rgba, info.render_width, q.rect);
        if holds(&q, &patch) {
            budget -= area;
            *remaining -= area;
            out.push(Receipt {
                band_index: q.first,
                patch,
            });
        }
    }
    out
}

pub(crate) fn verify(
    info: &PdfInput,
    src: &[Primitive],
    size: [f64; 2],
) -> Result<Vec<Section>, String> {
    if info.raster_outline_strips.is_empty() {
        return Ok(vec![]);
    }
    let error = "outlined raster stock disagrees with its measured faces or material";
    if info.raster_outline_strips.len() > STRIP_LIMIT {
        return Err(error.into());
    }
    let mut candidates = candidates(info, src, size).into_iter();
    let mut out = vec![];
    let mut budget = PATCH_LIMIT;
    for r in &info.raster_outline_strips {
        let q = candidates.find(|q| q.first == r.band_index).ok_or(error)?;
        budget = budget.checked_sub(r.patch.luma.len()).ok_or(error)?;
        if !holds(&q, &r.patch) {
            return Err(error.into());
        }
        let [x, y, u, v] = q.rect;
        // Mirror the half-open footprint rounding of raster::mask without
        // allocating another full-page bitmap for a single image.
        let (w, h) = (info.render_width as f64, info.render_height as f64);
        if !src.iter().any(|s| {
            let Shape::Image { min, max } = s.shape else {
                return false;
            };
            s.id == info.source_image_ids[0]
                && (x as f64) >= (min.x / size[0] * w).floor()
                && (y as f64) >= (min.y / size[1] * h).floor()
                && (u as f64) <= (max.x / size[0] * w).ceil()
                && (v as f64) <= (max.y / size[1] * h).ceil()
        }) {
            return Err(error.into());
        }
        out.push(q);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn probe(
        vertical: bool,
        solid: bool,
        ink: impl Fn(usize, usize) -> bool,
    ) -> (Section, RasterCoursePatch) {
        let (n, m) = (if solid { 8 } else { 240 }, 24);
        let (w, h) = if vertical { (m, n) } else { (n, m) };
        let rect = [0, 0, w, h];
        let mut bytes = vec![255; 4 * w * h];
        for i in 0..n {
            for j in 0..m {
                if ink(i, j) {
                    let k = 4 * if vertical { i * w + j } else { j * w + i };
                    bytes[k..k + 3].fill(0);
                }
            }
        }
        (
            Section {
                first: 0,
                second: solid.then_some(1),
                start: Point::new(0., 0.),
                end: Point::new(1., 0.),
                ids: vec![],
                rect,
                vertical,
            },
            glazing::capture(&bytes, w, rect),
        )
    }
    #[test]
    fn dark_shoulders_never_justify_a_break_in_the_core() {
        for v in [false, true] {
            let (q, mut patch) = probe(v, true, |_, j| (4..20).contains(&j));
            assert!(holds(&q, &patch));
            patch.neutral_ink[if v { 24 * 4 + 12 } else { 8 * 12 + 4 }] = false;
            assert!(!holds(&q, &patch));
            let (_, p) = probe(v, true, |i, j| i != 3 && (4..20).contains(&j));
            assert!(!holds(&q, &p));
        }
    }
    #[test]
    fn preserve_apertures_and_reject_glazing_or_interrupted_texture() {
        let hatch = |i, j| (4..20).contains(&j) && (!(6..18).contains(&j) || (i + j) % 7 < 2);
        for v in [false, true] {
            let (q, mut patch) = probe(v, false, hatch);
            assert!(holds(&q, &patch));
            patch.bounds[0] += 1;
            assert!(!holds(&q, &patch));
            let (_, p) = probe(v, false, |i, j| i != 52 && hatch(i, j));
            assert!(!holds(&q, &p));
            let (_, p) = probe(v, false, |i, j| {
                if i == 52 {
                    matches!(j, 4 | 19)
                } else {
                    hatch(i, j)
                }
            });
            assert!(holds(&q, &p));
            let (_, p) = probe(v, false, |i, j| {
                if i == 52 || i == 53 {
                    matches!(j, 4 | 19)
                } else {
                    hatch(i, j)
                }
            });
            assert!(!holds(&q, &p));
            let (_, p) = probe(v, false, |i, j| if i == 52 { j == 4 } else { hatch(i, j) });
            assert!(!holds(&q, &p));
            let (_, p) = probe(v, false, |i, j| {
                if (50..54).contains(&i) {
                    matches!(j, 4 | 9 | 10)
                } else {
                    hatch(i, j)
                }
            });
            assert!(holds(&q, &p));
            let (_, p) = probe(v, false, |i, j| {
                if (50..55).contains(&i) {
                    matches!(j, 4 | 9 | 10)
                } else {
                    hatch(i, j)
                }
            });
            assert!(!holds(&q, &p));
            let (_, p) = probe(v, false, |i, j| (i < 50 || i > 120 || j > 7) && hatch(i, j));
            assert!(!holds(&q, &p));
            let (_, p) = probe(v, false, |_, j| matches!(j, 4 | 5 | 11 | 12 | 18 | 19));
            assert!(!holds(&q, &p));
            let (_, p) = probe(v, false, |i, j| j < 3 || hatch(i, j));
            assert!(!holds(&q, &p));
        }
    }
}
