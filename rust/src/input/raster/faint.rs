//! Recover double-line walls when the middle is unpainted paper. A single
//! ink threshold cannot separate faded pencil strokes from a dark sheet.
//! Measure local longitudinal contrast first, then inspect individual
//! transverse sections to stop at jambs, glazing and missing faces.
use super::{
    PdfInput, PdfRoute, Point, Primitive, RasterCoursePatch, Shape, extract, parallel, support,
};
use serde::{Deserialize, Serialize};

/// Both coordinates refer to the rendered pixel grid. Cross values are
/// the two face sample indices. The longitudinal interval is half-open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Strip {
    pub vertical: bool,
    pub cross: [u32; 2],
    pub along: [u32; 2],
    pub patch: RasterCoursePatch,
}

const LIMIT: usize = 64;
const BUDGET: usize = 640_000;
const CONTEXT: usize = 24;
const STEP: usize = 16;
const MIN_FACE_GAP: usize = 11;
const MAX_FACE_GAP: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Run {
    vertical: bool,
    lo: usize,
    hi: usize,
    left: usize,
    right: usize,
}

impl Run {
    fn quarter_turn(self, height: usize) -> Self {
        if self.vertical {
            // Half-open extent, so the exclusive end maps to the low end.
            Self {
                vertical: false,
                lo: height - self.hi,
                hi: height - self.lo,
                ..self
            }
        } else {
            // Face coordinates are inclusive sample indices.
            Self {
                vertical: true,
                left: height - 1 - self.right,
                right: height - 1 - self.left,
                ..self
            }
        }
    }

    fn depth(self) -> usize {
        self.right - self.left
    }

    fn rect(self, margin: usize) -> [usize; 4] {
        let (x, y) = (self.left - margin, self.right + margin + 1);
        if self.vertical {
            [x, self.lo, y, self.hi]
        } else {
            [self.lo, x, self.hi, y]
        }
    }

    fn valid(self, w: usize, h: usize) -> bool {
        let (length, depth) = if self.vertical { (h, w) } else { (w, h) };
        self.hi <= length
            && self.lo < self.hi
            // A clipped sheet border can mimic a double face. Require a
            // full patch plus a second flank of context on both sides.
            && self.left >= 2 * CONTEXT
            && self.left < self.right
            && self.right < depth.saturating_sub(2 * CONTEXT)
            && (MIN_FACE_GAP..=MAX_FACE_GAP).contains(&self.depth())
            && 2 * (self.hi - self.lo) >= 13 * self.depth()
    }

    fn conflicts(self, other: Self) -> bool {
        let [x, y, u, v] = self.rect(0);
        let [a, b, c, d] = other.rect(0);
        x < c && y < d && a < u && b < v
    }
}

#[derive(Clone, Copy)]
struct Plane<'a> {
    bounds: [usize; 4],
    pixels: &'a [u8],
}

impl Plane<'_> {
    fn sample(self, v: bool, along: usize, cross: usize) -> f64 {
        let (a, b) = if v { (cross, along) } else { (along, cross) };
        let [x, y, u, _] = self.bounds;
        self.pixels[(b - y) * (u - x) + a - x] as f64
    }
}

struct Track {
    first: usize,
    last: usize,
    faces: [usize; 2],
    sum: [usize; 2],
    n: usize,
}

/// Accumulate short longitudinal projections at overlapping positions.
/// Matching adjacent minima prevents an internal pane or an intervening
/// line from being treated as the hollow core of a much wider wall.
fn proposals(luma: &[u8], w: usize, h: usize, vertical: bool) -> Option<Vec<Run>> {
    let (along, cross) = if vertical { (h, w) } else { (w, h) };
    let mut sums = vec![0u16; cross * (along / STEP)];
    for (y, row) in luma.chunks_exact(w).enumerate() {
        if vertical {
            if let Some(dest) = sums.get_mut((y / STEP) * w..(y / STEP + 1) * w) {
                for (total, &a) in dest.iter_mut().zip(row) {
                    *total += u16::from(a);
                }
            }
        } else {
            for (i, p) in row.chunks_exact(STEP).enumerate() {
                sums[i * h + y] = p.iter().map(|&v| u16::from(v)).sum();
            }
        }
    }
    let mut tracks: Vec<Track> = vec![];
    let mut profile = vec![0.0; cross];
    let mut work = 4_000_000usize;
    for (i, block) in sums.windows(2 * cross).step_by(cross).enumerate() {
        for ((dst, &a), &b) in profile.iter_mut().zip(block).zip(&block[cross..]) {
            *dst = f64::from(a + b) / (2 * STEP) as f64;
        }
        let t = i * STEP;
        let mut last = None;
        for j in 7..cross - 7 {
            let x = profile[j];
            if x >= profile[j - 1] || x > profile[j + 1] {
                continue;
            }
            let side = (profile[j - 6] + profile[j - 5]).min(profile[j + 5] + profile[j + 6]) * 0.5;
            if side - x < 9. {
                continue;
            }
            let Some(k) = last.replace(j) else { continue };
            let depth = j - k;
            if !(MIN_FACE_GAP..=MAX_FACE_GAP).contains(&depth) {
                continue;
            }
            let middle = &profile[k + depth / 4..=j - depth / 4];
            let paper = middle.iter().sum::<f64>() / middle.len() as f64;
            let contrast = paper - x.max(profile[k]);
            let other =
                (profile[k - 6] + profile[k - 5]).min(profile[k + 5] + profile[k + 6]) * 0.5;
            if !(104.0..=245.).contains(&paper)
                || contrast < 10.
                || middle.iter().any(|v| paper - *v > 0.35 * contrast + 3.)
                || (side - other).abs() > 0.5 * contrast + 10.
            {
                continue;
            }
            work = work.checked_sub(tracks.len())?;
            let faces = [k, j];
            if let Some(r) = tracks.iter_mut().rev().find(|r| {
                r.last < t
                    && t - r.last <= 2 * STEP
                    && r.faces[0].abs_diff(k) <= 2
                    && r.faces[1].abs_diff(j) <= 2
            }) {
                r.last = t;
                r.faces = faces;
                r.sum[0] += k;
                r.sum[1] += j;
                r.n += 1;
            } else {
                if tracks.len() >= 8192 {
                    return None;
                }
                tracks.push(Track {
                    first: t,
                    last: t,
                    faces,
                    sum: faces,
                    n: 1,
                });
            }
        }
    }
    Some(
        tracks
            .into_iter()
            .filter_map(|r| {
                let [left, right] = r.sum.map(|s| (s + r.n / 2) / r.n);
                let run = Run {
                    vertical,
                    lo: r.first,
                    hi: r.last + 2 * STEP,
                    left,
                    right,
                };
                let n = run.hi - run.lo;
                (run.valid(w, h) && n >= 110 && (r.n - 1) * STEP * 100 >= 56 * n).then_some(run)
            })
            .collect(),
    )
}

#[derive(Clone, Copy)]
struct Profile {
    paper: f64,
    contrast: f64,
    faded: bool,
}

impl Profile {
    /// Average along each face to suppress JPEG grain. Require paper
    /// beyond both strokes as well as between them. Closely spaced third
    /// strokes suggest a frame, schedule or a different wall layer.
    fn measure(p: Plane<'_>, r: Run) -> Option<Self> {
        let w = r.depth();
        let n = r.hi - r.lo;
        let mut profile = [0.; MAX_FACE_GAP + 2 * CONTEXT + 1];
        let values = &mut profile[..=w + 2 * CONTEXT];
        for (j, q) in values.iter_mut().enumerate() {
            *q = (r.lo..r.hi)
                .map(|a| p.sample(r.vertical, a, r.left - CONTEXT + j))
                .sum::<f64>()
                / n as f64;
        }
        let trough = |v: &[f64]| v.iter().copied().fold(255., f64::min);
        let center = &values[CONTEXT + w / 4..=CONTEXT + w - w / 4];
        let paper = center.iter().sum::<f64>() / center.len() as f64;
        let contrast = paper
            - [CONTEXT, CONTEXT + w]
                .into_iter()
                .map(|i| trough(&values[i - 2..=i + 2]))
                .fold(0., f64::max);
        let faded = paper < 205.;
        let flank = trough(&values[4..CONTEXT - 5])
            .min(trough(&values[CONTEXT + w + 6..=CONTEXT + w + 20]));
        let middle = &values[CONTEXT + w / 3..=CONTEXT + w - w / 3];
        if !(110.0..=245.).contains(&paper)
            || paper - flank > (contrast * 0.4).max(9.)
            || paper - trough(middle) > contrast * 0.18 + 3.
            || if faded {
                w < 20 || !(11.0..=60.).contains(&contrast)
            } else {
                w > 24 || contrast < 116.
            }
        {
            return None;
        }
        Some(Self {
            paper,
            contrast,
            faded,
        })
    }

    /// Follow a strong pair past a broken projection only while *every*
    /// new pixel row has both strokes and a clear middle. This is stricter
    /// than accepting a seed. A transverse cap, third rail or lost face
    /// ends the search immediately. Pencil strokes are too noisy for this.
    fn trace(self, p: Plane<'_>, mut r: Run) -> Run {
        if self.faded {
            return r;
        }
        let depth = r.depth();
        let axis = usize::from(r.vertical);
        let limit = p.bounds[axis + 2];
        let clear = |t| {
            let darkness = |j| self.paper - p.sample(r.vertical, t, j);
            [r.left, r.right].into_iter().all(|c| {
                (c - 3..=c + 3)
                    .filter(|&j| darkness(j) > 0.5 * self.contrast)
                    .count()
                    >= 2
            }) && (r.left + depth / 4..=r.right - depth / 4)
                .all(|j| darkness(j) < 0.35 * self.contrast)
        };
        let first = r.lo.saturating_sub(5 * depth).max(p.bounds[axis]);
        let last = limit.min(r.hi + 5 * depth);
        while r.lo > first && clear(r.lo - 1) {
            r.lo -= 1;
        }
        while r.hi < last && clear(r.hi) {
            r.hi += 1;
        }
        r
    }

    /// Aged stock can fall below the normal global ink threshold, even
    /// where there is no line. Compare each section with local paper.
    /// Strong high-contrast drawings also require substantial pen weight.
    fn sections(self, p: Plane<'_>, r: Run, min_cap: f64) -> Vec<bool> {
        let n = r.hi - r.lo;
        let mut face_count = [0usize; 2];
        let mut strokes = vec![false; n];
        let mut fill = vec![0.; n];
        let depth = r.depth();
        let mid = r.left + depth / 2;
        let radius = depth / 6;
        for (i, a) in (r.lo..r.hi).enumerate() {
            let x = |j| p.sample(r.vertical, a, j);
            fill[i] = if self.faded {
                self.paper
                    - (mid - radius..=mid + radius).map(x).sum::<f64>() / (radius * 2 + 1) as f64
            } else {
                // Even a narrow glazing bar inside the core matters.
                (r.left + depth / 4..=r.right - depth / 4)
                    .map(|j| self.paper - x(j))
                    .fold(0., f64::max)
            };
            let mut valid = true;
            for (k, c) in [r.left, r.right].into_iter().enumerate() {
                let mut darkest = 0.0f64;
                let mut pen = 0;
                for j in c - 3..=c + 3 {
                    let d = self.paper - x(j);
                    darkest = darkest.max(d);
                    if d > self.contrast * 0.5 {
                        pen += 1;
                    }
                }
                face_count[k] += pen;
                valid &= darkest > (0.5 * self.contrast).max(11.) && (self.faded || pen >= 2);
            }
            strokes[i] = valid;
        }
        // The first and final projections can include background beyond
        // a jamb. Density is a coarse gate. Local strokes still have to
        // certify each section after clipping.
        if !self.faded && face_count.into_iter().min().unwrap() < 3 * n.saturating_sub(2 * STEP) {
            return vec![false; n];
        }
        (0..n)
            .map(|i| {
                if self.faded {
                    // Even a narrow transverse cap divides otherwise identical
                    // outlines into separate walls and possible open passages.
                    let cut = &fill[i.saturating_sub(1)..n.min(i + 2)];
                    cut.iter().sum::<f64>() / cut.len() as f64
                        <= (self.contrast * 0.48).max(min_cap)
                } else {
                    let window = &strokes[i.saturating_sub(2)..n.min(i + 3)];
                    // Allow an occasional crossing dimension line, never
                    // persistent internal strokes such as a sliding panel.
                    let inner = &fill[i.saturating_sub(6)..n.min(i + 7)];
                    window.iter().filter(|&&b| b).count() * 5 >= window.len() * 3
                        && inner.iter().filter(|&&v| v > self.contrast * 0.4).count() < 9
                }
            })
            .collect()
    }

    fn accepts(self, p: Plane<'_>, r: Run) -> bool {
        // Recomputing local paper after splitting can move the cap cutoff
        // by one grey level. Keep the original cuts, allow that rounding
        // error when checking the cropped profile.
        if !self.sections(p, r, 12.).into_iter().all(|v| v) {
            return false;
        }
        if !self.faded {
            return true;
        }
        // Verify both faces repeatedly. A local gap cannot be compensated
        // by a stronger pair elsewhere on the strip.
        (r.lo..r.hi).step_by(32).all(|a| {
            let b = (a + 32).min(r.hi);
            let a = b - 32;
            let mut seen = 0;
            for t in a..b {
                if [r.left, r.right].into_iter().all(|c| {
                    (c - 3..=c + 3).any(|j| {
                        self.paper - p.sample(r.vertical, t, j) > (self.contrast * 0.48).max(10.)
                    })
                }) {
                    seen += 1;
                }
            }
            seen >= 16
        })
    }
}

fn common_depth(runs: &[Run]) -> Option<(usize, usize)> {
    let mut depths: Vec<_> = runs.iter().map(|r| r.depth()).collect();
    depths.sort_unstable();
    let typical = *depths.get(depths.len() / 2)?;
    // Allow pen jitter on each side, or proportional variation at higher
    // magnification. A thinner stair railing is a different assembly.
    // Dark, heavy pens on narrow outlines add up to two pixels per side.
    let tolerance = if typical < 20 {
        4
    } else {
        (typical / 8).max(3)
    };
    Some((typical, tolerance))
}

fn repeated(runs: &[Run]) -> bool {
    let Some((typical, tolerance)) = common_depth(runs) else {
        return false;
    };
    if runs.iter().any(|r| r.depth().abs_diff(typical) > tolerance) {
        return false;
    }
    [false, true].into_iter().all(|v| {
        let aligned: Vec<_> = runs.iter().filter(|r| r.vertical == v).collect();
        aligned.iter().any(|r| {
            aligned.iter().any(|s| {
                r.left.abs_diff(s.left) >= 5 * r.depth()
                    && 3 * r.depth().abs_diff(s.depth()) <= r.depth().min(s.depth())
            })
        })
    })
}

fn candidates(luma: &[u8], w: usize, h: usize) -> Vec<Run> {
    let plane = Plane {
        bounds: [0, 0, w, h],
        pixels: luma,
    };
    let mut selected: Vec<Run> = vec![];
    let mut work = 8_000_000usize;
    for vertical in [false, true] {
        let Some(initial) = proposals(luma, w, h, vertical) else {
            return vec![];
        };
        for r in initial {
            let len = r.hi - r.lo;
            let Some(left) = work.checked_sub(len * (r.depth() + 2 * CONTEXT + 1)) else {
                return vec![];
            };
            work = left;
            let Some(profile) = Profile::measure(plane, r) else {
                continue;
            };
            let r = profile.trace(plane, r);
            let mut lo = r.lo;
            for (hi, ok) in
                (r.lo..=r.hi).zip(profile.sections(plane, r, 11.).into_iter().chain([false]))
            {
                if ok {
                    continue;
                }
                let mut sub = Run { lo, hi, ..r };
                lo = hi + 1;
                // A transverse wall can occupy the final projection. Clip
                // an overlapping end to that wall and remeasure the strip.
                // Never extend into a gap or split at a deeper crossing.
                for &other in &selected {
                    if other.vertical == sub.vertical || !sub.conflicts(other) {
                        continue;
                    }
                    if other.right >= sub.lo && other.right < sub.lo + STEP {
                        sub.lo = other.right + 1;
                    }
                    if sub.hi > other.left && sub.hi - other.left <= STEP {
                        sub.hi = other.left;
                    }
                }
                if !sub.valid(w, h) || selected.iter().any(|&v| v.conflicts(sub)) {
                    continue;
                }
                if let Some(q) = Profile::measure(plane, sub)
                    && q.accepts(plane, sub)
                {
                    selected.push(sub);
                    if selected.len() > LIMIT {
                        return vec![];
                    }
                }
            }
        }
    }
    if let Some((typical, tolerance)) = common_depth(&selected) {
        selected.retain(|r| r.depth().abs_diff(typical) <= tolerance);
    }
    if !repeated(&selected) {
        return vec![];
    }
    selected.sort_unstable();
    selected
}

fn applicable(info: &PdfInput, size: [f64; 2]) -> bool {
    info.route == PdfRoute::Raster
        && info.analysis_revision == 1
        && info.threshold == extract::THRESHOLD
        && (256..=3200).contains(&info.render_width)
        && (256..=3200).contains(&info.render_height)
        && (1..=16).contains(&info.source_image_ids.len())
        && size.iter().all(|d| d.is_finite() && *d > 0.)
}

fn images(info: &PdfInput, sources: &[Primitive], size: [f64; 2], rect: [usize; 4]) -> Vec<String> {
    let [x, y, u, v] = rect;
    let sx = size[0] / info.render_width as f64;
    let sy = size[1] / info.render_height as f64;
    let mut ids: Vec<_> = sources
        .iter()
        .filter_map(|s| match s.shape {
            Shape::Image { min, max }
                if info.source_image_ids.binary_search(&s.id).is_ok()
                    && min.x <= x as f64 * sx
                    && min.y <= y as f64 * sy
                    && max.x >= u as f64 * sx
                    && max.y >= v as f64 * sy =>
            {
                Some(s.id.clone())
            }
            _ => None,
        })
        .collect();
    ids.sort_unstable();
    ids
}

pub(super) fn collect(
    info: &PdfInput,
    sources: &[Primitive],
    size: [f64; 2],
    rgba: &[u8],
    eligible: &[bool],
    remaining: &mut usize,
    turns: u8,
) -> Vec<Strip> {
    let (w, h) = (info.render_width, info.render_height);
    if !applicable(info, size) || rgba.len() != w * h * 4 || eligible.len() != w * h {
        return vec![];
    }
    let mut available = BUDGET.min(*remaining);
    let (luma, ink) = extract::luma_and_ink(rgba, None);
    // The periodic projection windows have a phase. Always seed them
    // from the PDF crop origin, then verify in displayed coordinates.
    let runs = if turns == 0 {
        candidates(&luma, w, h)
    } else {
        let (sw, sh) = if turns % 2 == 1 { (h, w) } else { (w, h) };
        let source: Vec<_> = (0..w * h)
            .map(|i| luma[super::rotation::index(i, sw, sh, turns)])
            .collect();
        let mut runs = candidates(&source, sw, sh);
        for i in 0..turns {
            for r in &mut runs {
                *r = r.quarter_turn(if i % 2 == 0 { sh } else { sw });
            }
        }
        let plane = Plane {
            bounds: [0, 0, w, h],
            pixels: &luma,
        };
        runs.retain(|&r| {
            r.valid(w, h) && Profile::measure(plane, r).is_some_and(|q| q.accepts(plane, r))
        });
        if !repeated(&runs) {
            return vec![];
        }
        runs.sort_unstable();
        runs
    };
    let mut output = vec![];
    for r in runs {
        let rect = r.rect(CONTEXT);
        let [x, y, u, v] = rect;
        let n = (u - x) * (v - y);
        if n > available
            || !support::supported_box(eligible, w, rect)
            || images(info, sources, size, rect).is_empty()
        {
            return vec![];
        }
        available -= n;
        let mut patch = RasterCoursePatch {
            bounds: rect.map(|j| j as u32),
            luma: Vec::with_capacity(n),
            neutral_ink: Vec::with_capacity(n),
        };
        for row in y..v {
            patch
                .luma
                .extend_from_slice(&luma[row * w + x..row * w + u]);
            patch
                .neutral_ink
                .extend_from_slice(&ink[row * w + x..row * w + u]);
        }
        output.push(Strip {
            vertical: r.vertical,
            cross: [r.left as u32, r.right as u32],
            along: [r.lo as u32, r.hi as u32],
            patch,
        });
    }
    *remaining -= output.iter().map(|r| r.patch.luma.len()).sum::<usize>();
    output
}

pub(crate) fn verify(
    info: &PdfInput,
    sources: &[Primitive],
    size: [f64; 2],
) -> Result<Vec<parallel::Verified>, String> {
    const ERR: &str = "invalid measured hollow raster strip";
    let rows = &info.raster_faint_strips;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    if !applicable(info, size) || rows.len() > LIMIT {
        return Err(ERR.into());
    }
    let (w, h) = (info.render_width, info.render_height);
    let sx = size[0] / w as f64;
    let sy = size[1] / h as f64;
    let mut runs: Vec<Run> = vec![];
    let mut budget = BUDGET;
    let mut result = vec![];
    for s in rows {
        let [left, right] = s.cross.map(|n| n as usize);
        let [lo, hi] = s.along.map(|n| n as usize);
        let r = Run {
            vertical: s.vertical,
            lo,
            hi,
            left,
            right,
        };
        if !r.valid(w, h)
            || runs.last().is_some_and(|&prev| prev >= r)
            || runs.iter().any(|&other| r.conflicts(other))
        {
            return Err(ERR.into());
        }
        let rect = r.rect(CONTEXT);
        let [x, y, u, v] = rect;
        let area = (u - x) * (v - y);
        budget = budget.checked_sub(area).ok_or(ERR)?;
        if rect != s.patch.bounds.map(|n| n as usize)
            || s.patch.luma.len() != area
            || s.patch.neutral_ink.len() != area
            || s.patch
                .luma
                .iter()
                .zip(&s.patch.neutral_ink)
                .any(|(&q, &b)| b && q >= extract::THRESHOLD)
        {
            return Err(ERR.into());
        }
        let p = Plane {
            bounds: rect,
            pixels: &s.patch.luma,
        };
        if !Profile::measure(p, r).is_some_and(|q| q.accepts(p, r)) {
            return Err(ERR.into());
        }
        let evidence = images(info, sources, size, rect);
        if evidence.is_empty() {
            return Err(ERR.into());
        }
        let mid = (r.left + r.right + 1) as f64 * 0.5;
        let point = |t: usize| {
            if r.vertical {
                Point::new(mid * sx, t as f64 * sy)
            } else {
                Point::new(t as f64 * sx, mid * sy)
            }
        };
        result.push(parallel::Verified {
            start: point(lo),
            end: point(hi),
            width: r.depth() as f64 * if r.vertical { sx } else { sy },
            images: evidence,
            support: vec![],
        });
        runs.push(r);
    }
    if !repeated(&runs) {
        return Err(ERR.into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SIDE: usize = 800;

    // Four unrelated wall spans spaced far enough apart that no end or
    // casing is inferred from the extent of a perpendicular neighbour.
    fn drawing(paper: u8, delta: u8, width: usize) -> Vec<u8> {
        let mut p = vec![paper; SIDE * SIDE];
        for v in [false, true] {
            for c in [64, 670] {
                for t in 128..640 {
                    for edge in [c, c + width] {
                        for j in edge - 1..=edge + 1 {
                            p[if v { t * SIDE + j } else { j * SIDE + t }] = paper - delta;
                        }
                    }
                }
            }
        }
        p
    }

    #[test]
    fn rotated_faces_use_inclusive_samples_and_half_open_lengths() {
        let r = Run {
            vertical: false,
            lo: 40,
            hi: 700,
            left: 65,
            right: 85,
        };
        let turned = r.quarter_turn(526);
        assert_eq!((turned.left, turned.right), (440, 460));
        let flipped = turned.quarter_turn(803);
        assert_eq!((flipped.lo, flipped.hi), (103, 763));
        assert_eq!(flipped.quarter_turn(526).quarter_turn(803), r);
    }
    #[test]
    fn detects_hollow_faces_at_two_scales_and_stops_at_jambs() {
        let mut faded = drawing(158, 29, 30);
        let runs = candidates(&faded, SIDE, SIDE);
        assert_eq!(runs.len(), 4);
        for x in [345, 458] {
            for y in 64..=94 {
                for k in x - 1..=x + 1 {
                    faded[y * SIDE + k] = 90;
                }
            }
        }
        let cuts = candidates(&faded, SIDE, SIDE);
        assert!(
            cuts.iter()
                .all(|r| r.vertical || r.left > 100 || r.hi <= 345 || r.lo >= 458)
        );
        assert_eq!(candidates(&drawing(228, 159, 16), SIDE, SIDE).len(), 4);
    }

    #[test]
    fn rejects_solid_shading_glass_and_a_lone_pair() {
        for mut page in [drawing(155, 31, 30), drawing(230, 160, 16)] {
            let mut solid = page.clone();
            let depth = if page[0] == 155 { 30 } else { 16 };
            for v in [false, true] {
                for c in [64, 670] {
                    for t in 128..640 {
                        for k in c..=c + depth {
                            let index = if v { t * SIDE + k } else { k * SIDE + t };
                            if k == c + depth / 2 {
                                page[index] = 62;
                            }
                            solid[index] = 55;
                        }
                    }
                }
            }
            assert!(candidates(&solid, SIDE, SIDE).is_empty());
            assert!(candidates(&page, SIDE, SIDE).is_empty());
        }
        let mut lone = drawing(154, 25, 28);
        lone[100 * SIDE..].fill(154);
        assert!(candidates(&lone, SIDE, SIDE).is_empty());
    }

    #[test]
    fn high_contrast_continuation_stops_at_a_pane_or_lost_face() {
        let mut image = drawing(228, 159, 16);
        for i in 128..200 {
            image[72 * SIDE + i] = 49;
        }
        for i in 500..512 {
            for j in 79..=81 {
                image[j * SIDE + i] = 228;
            }
        }
        let plane = Plane {
            bounds: [0, 0, SIDE, SIDE],
            pixels: &image,
        };
        let seed = Run {
            vertical: false,
            lo: 248,
            hi: 461,
            left: 64,
            right: 80,
        };
        let profile = Profile::measure(plane, seed).unwrap();
        let extended = profile.trace(plane, seed);
        assert_eq!((extended.lo, extended.hi), (200, 500));
        assert!(profile.accepts(plane, extended));
        assert!(!profile.accepts(
            plane,
            Run {
                lo: 164,
                ..extended
            }
        ));
        assert!(!profile.accepts(
            plane,
            Run {
                hi: 550,
                ..extended
            }
        ));
    }

    #[test]
    fn replay_remeasures_both_faces_and_charges_only_valid_proofs() {
        let mut info: PdfInput = serde_json::from_value(json!({
            "route":"raster","analysisRevision":1,"vectorPrimitiveCount":0,
            "sourceImageIds":["image"],"imageCoverage":1.,
            "renderWidth":SIDE,"renderHeight":SIDE,"threshold":174,
            "rasterSourceIds":[],"bands":[]
        }))
        .unwrap();
        let bounds = [SIDE as f64; 2];
        let sources = [Primitive {
            id: "image".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Image {
                min: Point::new(0., 0.),
                max: Point::new(bounds[0], bounds[1]),
            },
        }];
        let rgba: Vec<_> = drawing(155, 24, 28)
            .into_iter()
            .flat_map(|v| [v, v, v, 255])
            .collect();
        let mut mask = vec![true; SIDE * SIDE];
        let mut budget = 32;
        assert!(collect(&info, &sources, bounds, &rgba, &mask, &mut budget, 0).is_empty());
        assert_eq!(budget, 32);
        budget = BUDGET;
        mask[64 * SIDE + 256] = false;
        assert!(collect(&info, &sources, bounds, &rgba, &mask, &mut budget, 0).is_empty());
        assert_eq!(budget, BUDGET);
        mask.fill(true);
        info.raster_faint_strips = collect(&info, &sources, bounds, &rgba, &mask, &mut budget, 0);
        assert_eq!(verify(&info, &sources, bounds).unwrap().len(), 4);
        assert_eq!(
            BUDGET - budget,
            info.raster_faint_strips
                .iter()
                .map(|s| s.patch.luma.len())
                .sum::<usize>()
        );
        assert!(verify(&info, &[], bounds).is_err());
        let mut forged = info.clone();
        forged.raster_faint_strips[0].cross[1] = u32::MAX;
        assert!(verify(&forged, &sources, bounds).is_err());
        let first = &mut info.raster_faint_strips[0];
        first.patch.luma.fill(155);
        assert!(verify(&info, &sources, bounds).is_err());
    }
}
