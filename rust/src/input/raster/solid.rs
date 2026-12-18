//! Thick, solid wall ink in scanned line drawings. First find many matching
//! transverse strokes, then fit both edges of each run. Interruptions in the
//! centre of the strip stop the measurement even if a fine line continues.
use super::{PdfInput, PdfRoute, Point, Primitive, RasterCoursePatch, Shape, extract, parallel};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SolidReceipt {
    pub vertical: bool,
    pub slope: i32,
    pub along: [u32; 2],
    pub cross: [u32; 2],
    pub patch: RasterCoursePatch,
}

const MAX_PATCHES: usize = 64;
const MAX_AREA: usize = 640_000;
const MAX_WORK: usize = 20_000_000;
const DARK: u8 = 105;

#[derive(Clone, Copy)]
struct Plane<'a> {
    rect: [usize; 4],
    turns: u8,
    luma: &'a [u8],
    ink: &'a [bool],
}
impl Plane<'_> {
    fn sample(self, v: bool, t: usize, c: usize) -> (u8, bool) {
        let [l, b, r, _] = self.rect;
        let (x, y) = if v { (c, t) } else { (t, c) };
        let i = (y - b) * (r - l) + x - l;
        let i = if self.turns == 0 {
            i
        } else {
            super::rotation::index(i, r - l, self.rect[3] - b, self.turns)
        };
        (self.luma[i], self.ink[i])
    }
    fn dark(self, v: bool, t: usize, c: usize) -> bool {
        let (shade, ink) = self.sample(v, t, c);
        shade <= DARK && ink
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Axis {
    v: bool,
    a: usize,
    b: usize,
    // Cross-section centre in half pixels at midpoint; slope in 1/4096 pixels.
    center: i32,
    slope: i32,
    width: usize,
}
impl Axis {
    fn rotated(mut self, mut w: usize, mut h: usize, turns: u8) -> Self {
        // Axis boundaries use pixel edges, unlike indices into the luma plane.
        for _ in 0..turns {
            if self.v {
                (self.a, self.b) = (h - self.b, h - self.a);
            } else {
                self.center = 2 * h as i32 - self.center;
            }
            self.v = !self.v;
            self.slope = -self.slope;
            std::mem::swap(&mut w, &mut h);
        }
        self
    }
    fn oblique(self) -> bool {
        self.slope.unsigned_abs() > 145
    }
    fn strong_end(self, rows: &[Self], short: usize) -> bool {
        if !self.oblique() {
            return true;
        }
        // A chamfer projects onto both axes. Require a real abutting
        // partition at one end and a parallel exterior pier at the other.
        if !(3450..=4740).contains(&self.slope.unsigned_abs())
            || self.b - self.a > short / 6
            || self.width >= short / 50
        {
            return false;
        }
        [(self.a, self.b), (self.b, self.a)].iter().any(|&(a, b)| {
            let x = self.mid(a);
            let join = rows.iter().any(|g| {
                g.v != self.v
                    && !g.oblique()
                    && g.width < short / 50
                    && [g.a, g.b].iter().any(|&u| {
                        (x - u as f64).abs() < self.width as f64
                            && (a as f64 - g.mid(u)).abs() < self.width as f64
                    })
            });
            join && rows.iter().any(|g| {
                g.v == self.v
                    && !g.oblique()
                    && g.width >= short / 50
                    && [g.a, g.b].iter().any(|&u| {
                        (self.mid(b) - g.mid(u)).abs() < g.width as f64
                            && b.abs_diff(u) < 3 * g.width
                    })
            })
        })
    }
    fn conflicts(self, g: Self) -> bool {
        let a = self.a.max(g.a);
        let b = self.b.min(g.b);
        if self.v != g.v || self.oblique() != g.oblique() || a >= b {
            return false;
        }
        let left = self.mid(a) - g.mid(a);
        let right = self.mid(b) - g.mid(b);
        left * right <= 0. || left.abs().min(right.abs()) < (self.width + g.width) as f64 * 0.5
    }

    fn combined(self, g: Self) -> Option<Self> {
        if self.width.abs_diff(g.width) > 3 {
            return None;
        }
        let a = self.a.min(g.a);
        let b = self.b.max(g.b);
        let left = if self.a < g.a { self.mid(a) } else { g.mid(a) };
        let right = if self.b > g.b { self.mid(b) } else { g.mid(b) };
        let slope = ((right - left) * 4096. / (b - a) as f64).round() as i32;
        if slope.abs() > 145 {
            return None;
        }
        let width = self.width.min(g.width);
        let center = (left + right).round() as i32;
        let center = center - (center - width as i32).rem_euclid(2);
        Some(Self {
            v: self.v,
            a,
            b,
            center,
            slope,
            width,
        })
    }
    fn mid(self, t: usize) -> f64 {
        self.center as f64 * 0.5
            + (2 * t as i32 - (self.a + self.b) as i32) as f64 * self.slope as f64 / 8192.
    }
    fn left(self, t: usize) -> i32 {
        (self.mid(t) - self.width as f64 * 0.5).round() as i32
    }
    fn bounds(self) -> Option<[usize; 4]> {
        let l = self.left(self.a);
        let r = self.left(self.b);
        let c = usize::try_from(l.min(r) - 6).ok()?;
        let d = (l.max(r) as usize) + self.width + 6;
        Some(if self.v {
            [c, self.a, d, self.b]
        } else {
            [self.a, c, self.b, d]
        })
    }
}
#[derive(Clone, Copy, Debug)]
struct Stroke {
    t: usize,
    center: i32,
    width: usize,
}

fn median(mut a: Vec<i32>) -> i32 {
    let n = a.len() / 2;
    *a.select_nth_unstable(n).1
}

fn minimum(short: usize) -> usize {
    (short / 165).clamp(10, 22)
}
fn measurable(length: usize, w: usize, short: usize) -> bool {
    let thick = w >= short / 50;
    w >= minimum(short)
        && w <= short / 20
        && length >= short / 25
        && if thick {
            length * 4 >= w * 7
        } else {
            length >= w * 5
        }
}

fn fit(v: bool, run: &[Stroke], short: usize) -> Option<Axis> {
    let a = run.first()?.t;
    let b = run.last()?.t + 1;
    if b - a < short / 34 || run.len() * 3 < b - a || run.len() < 4 {
        return None;
    }
    let mut width = median(run.iter().map(|s| s.width as i32).collect()) as usize;
    if !measurable(b - a + width, width, short) {
        return None;
    }
    let q = run.len() / 3;
    let first = median(run[..q].iter().map(|s| s.center).collect());
    let last = median(run[run.len() - q..].iter().map(|s| s.center).collect());
    let offset = (run[run.len() - q / 2 - 1].t - run[q / 2].t) as i32;
    let slope = ((last - first) * 2048) / offset.max(1);
    if slope.abs() > 145 {
        if !(3450..=4740).contains(&slope.unsigned_abs()) {
            return None;
        }
        // Use a conservative cross section on a taper. The perpendicular
        // thickness is smaller still and is calculated during replay.
        width = width.saturating_sub(3);
    }
    let slope = if (last - first).abs() <= 3 { 0 } else { slope };
    let center = median(
        run.iter()
            .map(|s| s.center - ((2 * s.t as i32 + 1 - (a + b) as i32) * slope) / 4096)
            .collect(),
    );
    Some(Axis {
        v,
        a,
        b,
        center,
        slope,
        width,
    })
}

fn seeds(plane: Plane<'_>, v: bool, short: usize, work: &mut usize) -> Option<Vec<Axis>> {
    let [_, _, w, h] = plane.rect;
    let (len, depth) = if v { (h, w) } else { (w, h) };
    let min = minimum(short);
    // Track normal wall strokes separately from the larger shifts of a
    // chamfer. At a bend the two interpretations compete for the same pixels.
    let mut runs = [Vec::<Vec<Stroke>>::new(), Vec::new()];
    let mut out = vec![];
    let mut finish = |r: &[Stroke], oblique: bool| {
        if let Some(f) = fit(v, r, short)
            && f.oblique() == oblique
        {
            out.push(f);
        }
    };
    for t in (0..len).step_by(2) {
        for (k, bucket) in runs.iter_mut().enumerate() {
            bucket.retain(|r| {
                if t > r.last().unwrap().t + 16 {
                    finish(r, k == 1);
                    false
                } else {
                    true
                }
            });
        }
        let mut k = 0;
        while k < depth {
            if !plane.dark(v, t, k) {
                k += 1;
                continue;
            }
            let start = k;
            let mut end = k + 1;
            while end < depth {
                if plane.dark(v, t, end) {
                    end += 1;
                } else if end + 1 < depth && plane.dark(v, t, end + 1) {
                    end += 2;
                } else {
                    break;
                }
            }
            k = end + 1;
            let width = end - start;
            if width < min.saturating_sub(2) || width > short / 20 {
                continue;
            }
            let center = (start + end) as i32;
            let s = Stroke { t, center, width };
            for (k, bucket) in runs.iter_mut().enumerate() {
                *work = work.checked_sub(bucket.len() + 1)?;
                if let Some(r) = bucket.iter_mut().find(|r| {
                    let last = r.last().unwrap();
                    last.t < t
                        && last.center.abs_diff(center) <= if k == 0 { 6 } else { 8 }
                        && last.width.abs_diff(width) <= 5
                        && r.first().unwrap().width.abs_diff(width)
                            <= if k == 1 && width < short / 50 { 12 } else { 5 }
                }) {
                    r.push(s);
                } else {
                    bucket.push(vec![s]);
                }
            }
        }
    }
    for (k, bucket) in runs.into_iter().enumerate() {
        for r in bucket {
            finish(&r, k == 1);
        }
    }
    (out.len() <= 512).then_some(out)
}

fn solid(p: Plane<'_>, f: Axis, t: usize) -> bool {
    let x = f.left(t);
    let end = if f.v { p.rect[2] } else { p.rect[3] };
    if x < 6 || x as usize + f.width + 6 > end {
        return false;
    }
    let l = x as usize;
    let low = l + f.width / 6;
    let high = l + f.width - f.width / 6;
    let core = (low..high).filter(|&c| p.dark(f.v, t, c)).count();
    if core * 2 < high - low
        || (l..l + f.width).filter(|&c| p.dark(f.v, t, c)).count() * 3 < f.width * 2
    {
        return false;
    }
    if core * 3 >= (high - low) * 2 {
        return true;
    }
    // Paper loss in a broad black fill can punch a small white island in
    // the middle. Require ink around all four sides. An end, opening, or
    // pair of rails cannot supply this support.
    if f.width < 48 || f.oblique() || t < f.a + 4 || t + 4 >= f.b {
        return false;
    }
    [l..low, high..l + f.width].into_iter().all(|range| {
        let n = range.len();
        range.filter(|&c| p.dark(f.v, t, c)).count() * 5 >= n * 4
    }) && [t - 4, t + 4]
        .into_iter()
        .all(|row| (l..l + f.width).filter(|&c| p.dark(f.v, row, c)).count() * 10 >= f.width * 9)
}

fn extend(p: Plane<'_>, f: Axis, short: usize, work: &mut usize) -> Option<Axis> {
    let n = if f.v { p.rect[3] } else { p.rect[2] };
    let extra = f.width + 6;
    let mut a = f.a;
    let mut b = f.b;
    *work = work.checked_sub((b - a + 2 * extra) * f.width)?;
    while a < b && !solid(p, f, a) {
        a += 1;
    }
    while b > a && !solid(p, f, b - 1) {
        b -= 1;
    }
    // A missing transverse row cannot be inferred from the fitted axis.
    // Retain the longest intact portion, ending on the supported side.
    let mut start = a;
    let mut best = (a, a);
    for t in a..=b {
        if t == b || !solid(p, f, t) {
            if t - start > best.1 - best.0 {
                best = (start, t);
            }
            start = t + 1;
        }
    }
    (a, b) = best;
    if a >= b {
        return None;
    }
    while a > f.a.saturating_sub(extra) && solid(p, f, a - 1) {
        a -= 1;
    }
    while b < (f.b + extra).min(n) && solid(p, f, b) {
        b += 1;
    }
    if !measurable(b - a, f.width, short) {
        return None;
    }
    let mut center = (f.mid(a) + f.mid(b)).round() as i32;
    center -= (center - f.width as i32).rem_euclid(2);
    let updated = Axis { a, b, center, ..f };
    while a < b && !solid(p, updated, a) {
        a += 1;
    }
    while b > a && !solid(p, updated, b - 1) {
        b -= 1;
    }
    measurable(b - a, f.width, short).then_some(Axis { a, b, ..updated })
}

fn witness(p: Plane<'_>, f: Axis) -> bool {
    let mut edges = [0; 2];
    let mut hits = 0;
    let mut sum = 0;
    let length = f.b - f.a;
    for t in f.a..f.b {
        if !solid(p, f, t) {
            return false;
        }
        let l = f.left(t) as usize;
        let r = l + f.width;
        let mut n = 0;
        for i in l..r {
            let (value, dark) = p.sample(f.v, t, i);
            n += usize::from(dark && value <= DARK);
            sum += usize::from(value);
        }
        if n * 3 < f.width * 2 {
            return false;
        }
        hits += n;
        for (i, c) in [l - 4, r + 3].into_iter().enumerate() {
            let probe = if f.oblique() {
                if i == 0 { l - 6 } else { r + 5 }
            } else {
                c
            };
            let outside = p.sample(f.v, t, probe).0;
            let inside = if i == 0 { l + 2 } else { r - 3 };
            if outside >= 185 && p.dark(f.v, t, inside) {
                edges[i] += 1;
            }
        }
    }
    let n = f.width * length;
    hits * 100 >= n * 91 && sum <= n * 62 && edges.iter().all(|&count| count * 10 >= length * 5)
}

// A drawing can have valid walls and a detached legend or cabinet in the
// same ink. Require each group of short strokes to reach a repeated pier or
// a substantial partition. Proximity only selects evidence, never fills gaps.
fn structural(rows: &[Axis], short: usize) -> Vec<bool> {
    let heavy = short / 50;
    let mut keep: Vec<_> = rows
        .iter()
        .map(|f| {
            if f.width >= heavy {
                return rows.iter().any(|g| {
                    f != g
                        && f.v == g.v
                        && g.width >= heavy
                        && f.center.abs_diff(g.center) < f.width as u32
                });
            }
            // Long detached partitions still have to fall inside the
            // crosswise extent of the surrounding exterior strokes.
            let mut lo = usize::MAX;
            let mut hi = 0;
            for g in rows.iter().filter(|g| g.v != f.v && g.width >= heavy) {
                lo = lo.min(g.a);
                hi = hi.max(g.b);
            }
            !f.oblique()
                && f.b - f.a >= 14 * f.width
                && (lo..=hi).contains(&(f.center as usize / 2))
        })
        .collect();
    let reaches = |f: Axis, g: Axis, slack: f64| {
        let t = g.mid(f.center as usize / 2);
        let margin = g.width as f64 * 0.5 + slack;
        t >= f.a as f64 - margin && t <= f.b as f64 + margin
    };
    let mut queue: Vec<_> = (0..rows.len()).filter(|&i| keep[i]).collect();
    while let Some(i) = queue.pop() {
        let f = rows[i];
        for (j, &g) in rows.iter().enumerate() {
            if keep[j] || g.v == f.v || f.oblique() || g.oblique() {
                continue;
            }
            let slack = 2. * f.width.min(g.width) as f64;
            if reaches(f, g, slack) && reaches(g, f, slack) {
                keep[j] = true;
                queue.push(j);
            }
        }
    }
    keep
}

fn recurrent(rows: &[Axis], short: usize) -> bool {
    if rows.iter().any(|f| !f.strong_end(rows, short)) {
        return false;
    }
    [false, true].into_iter().all(|v| {
        let heavy: Vec<_> = rows
            .iter()
            .filter(|f| f.v == v && f.width >= short / 50)
            .collect();
        let light: Vec<_> = rows
            .iter()
            .filter(|f| !f.oblique() && f.v == v && f.width < short / 50)
            .collect();
        heavy.len() >= 2
            && light.len() >= 2
            && heavy.iter().map(|f| f.b - f.a).sum::<usize>() >= short / 6
            && light.iter().map(|f| f.b - f.a).sum::<usize>() >= short / 6
            // A heavy title box with thin cells can satisfy both width
            // families. Look for actual separated piers on a common line.
            && heavy.iter().any(|f| heavy.iter().any(|g| {
                g.a >= f.b + f.width
                    && g.a <= f.b + 6 * f.width
                    && g.width.abs_diff(f.width) * 4 <= f.width
                    && (f.mid(f.b) - g.mid(g.a)).abs() < f.width as f64 * 0.5
            }))
    })
}

fn measure(
    w: usize,
    h: usize,
    luma: &[u8],
    ink: &[bool],
    eligible: &[bool],
    remaining: &mut usize,
    turns: u8,
) -> Vec<SolidReceipt> {
    let (dw, dh) = (w, h);
    let (w, h) = if turns % 2 == 1 { (h, w) } else { (w, h) };
    let p = Plane {
        rect: [0, 0, w, h],
        turns,
        luma,
        ink,
    };
    let short = w.min(h);
    let mut work = MAX_WORK;
    let mut out = vec![];
    let mut budget = MAX_AREA.min(*remaining);
    let mut axes = Vec::<Axis>::new();
    let supported = |f: Axis| {
        let Some([l, b, r, t]) = f.bounds() else {
            return false;
        };
        r <= w
            && t <= h
            && (b..t).all(|y| {
                if turns == 0 {
                    eligible[y * w + l..y * w + r].iter().all(|&k| k)
                } else {
                    (l..r).all(|x| eligible[super::rotation::index(y * w + x, w, h, turns)])
                }
            })
            && witness(p, f)
    };
    for v in [false, true] {
        let Some(proposals) = seeds(p, v, short, &mut work) else {
            return vec![];
        };
        for seed in proposals {
            let Some(f) = extend(p, seed, short, &mut work) else {
                continue;
            };
            if !supported(f) {
                continue;
            }
            if let Some(index) = axes.iter().position(|&g| f.conflicts(g)) {
                // Re-measure the whole union. A junction can interrupt
                // either boundary but must not hide a break in the stock.
                let g = axes[index];
                let merged = g
                    .combined(f)
                    .filter(|&m| supported(m))
                    .unwrap_or_else(|| if g.b - g.a >= f.b - f.a { g } else { f });
                if !axes
                    .iter()
                    .enumerate()
                    .any(|(i, &x)| i != index && merged.conflicts(x))
                {
                    axes[index] = merged;
                }
                continue;
            }
            if axes.len() >= MAX_PATCHES {
                return vec![];
            }
            axes.push(f);
        }
    }
    // Oblique candidates need support from the retained straight strokes.
    // Never let a discarded chamfer lend support to those same strokes.
    let oblique: Vec<_> = axes.iter().copied().filter(|f| f.oblique()).collect();
    axes.retain(|f| !f.oblique());
    loop {
        let n = axes.len();
        let mut keep = structural(&axes, short).into_iter();
        axes.retain(|_| keep.next().unwrap());
        if axes.len() == n {
            break;
        }
    }
    for f in oblique {
        if f.strong_end(&axes, short) {
            axes.push(f);
        }
    }
    if !recurrent(&axes, short) {
        return vec![];
    }
    if turns != 0 {
        // Fit on the original sampling grid, but archive and replay the exact
        // displayed patches. Recheck ink after reflection and rounding.
        let display = Plane {
            rect: [0, 0, dw, dh],
            luma,
            ink,
            turns: 0,
        };
        for f in &mut axes {
            *f = f.rotated(w, h, turns);
            let Some([l, b, r, t]) = f.bounds() else {
                return vec![];
            };
            if r > dw
                || t > dh
                || !(b..t).all(|y| eligible[y * dw + l..y * dw + r].iter().all(|&k| k))
                || !witness(display, *f)
            {
                return vec![];
            }
        }
        let straight: Vec<_> = axes.iter().copied().filter(|f| !f.oblique()).collect();
        if !recurrent(&axes, short)
            || structural(&straight, short).contains(&false)
            || axes
                .iter()
                .enumerate()
                .any(|(i, f)| axes[..i].iter().any(|g| g.conflicts(*f)))
        {
            return vec![];
        }
    }
    let w = dw;
    axes.sort_unstable();
    for f in axes {
        let bounds = f.bounds().unwrap();
        let [l, b, r, t] = bounds;
        let n = (r - l) * (t - b);
        if n > budget {
            return vec![];
        }
        budget -= n;
        let mut patch = RasterCoursePatch {
            bounds: bounds.map(|i| i as u32),
            luma: Vec::with_capacity(n),
            neutral_ink: Vec::with_capacity(n),
        };
        for row in b..t {
            patch
                .luma
                .extend_from_slice(&luma[row * w + l..row * w + r]);
            patch
                .neutral_ink
                .extend_from_slice(&ink[row * w + l..row * w + r]);
        }
        let left = (f.center as usize - f.width) / 2;
        out.push(SolidReceipt {
            vertical: f.v,
            slope: f.slope,
            along: [f.a as u32, f.b as u32],
            cross: [left as u32, (left + f.width) as u32],
            patch,
        });
    }
    *remaining -= out.iter().map(|r| r.patch.luma.len()).sum::<usize>();
    out
}

pub(super) fn collect(
    width: usize,
    height: usize,
    rgba: &[u8],
    eligible: &[bool],
    remaining: &mut usize,
    turns: u8,
) -> Vec<SolidReceipt> {
    if turns > 3
        || width.min(height) < 256
        || width.max(height) > 32768
        || width * height > 32 * 1024 * 1024
        || rgba.len() != 4 * width * height
        || eligible.len() != width * height
    {
        return vec![];
    }
    let (luma, ink) = extract::luma_and_ink(rgba, Some(eligible));
    measure(width, height, &luma, &ink, eligible, remaining, turns)
}

pub(crate) fn verify(
    info: &PdfInput,
    src: &[Primitive],
    size: [f64; 2],
) -> Result<Vec<parallel::Verified>, String> {
    let rows = &info.raster_solid_strips;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    const ERR: &str = "invalid solid raster wall evidence";
    let w = info.render_width;
    let h = info.render_height;
    if info.route != PdfRoute::Raster
        || info.threshold != extract::THRESHOLD
        || rows.len() > MAX_PATCHES
        || w.min(h) < 256
        || w.max(h) > 32768
        || w * h > 32 * 1024 * 1024
        || !size.iter().all(|v| v.is_finite() && *v > 0.)
    {
        return Err(ERR.into());
    }
    let mut axes = vec![];
    let mut total = 0;
    let mut out = vec![];
    let sx = size[0] / w as f64;
    let sy = size[1] / h as f64;
    let sources: Vec<_> = src
        .iter()
        .filter_map(|s| match s.shape {
            Shape::Image { min, max } if info.source_image_ids.binary_search(&s.id).is_ok() => {
                Some((&s.id, min, max))
            }
            _ => None,
        })
        .collect();
    for row in rows {
        let [a, b] = row.along.map(|v| v as usize);
        let [x, y] = row.cross.map(|v| v as usize);
        if b <= a
            || y <= x
            || b > if row.vertical { h } else { w }
            || y > if row.vertical { w } else { h }
            || !measurable(b - a, y - x, w.min(h))
            || row.slope.unsigned_abs() > 4740
        {
            return Err(ERR.into());
        }
        let f = Axis {
            v: row.vertical,
            a,
            b,
            center: (x + y) as i32,
            slope: row.slope,
            width: y - x,
        };
        let rect = f.bounds().ok_or(ERR)?;
        let [l, j, r, t] = rect;
        let n = (r - l) * (t - j);
        total += n;
        if total > MAX_AREA
            || r > w
            || t > h
            || rect.map(|v| v as u32) != row.patch.bounds
            || row.patch.luma.len() != n
            || row.patch.neutral_ink.len() != n
            || row
                .patch
                .neutral_ink
                .iter()
                .zip(&row.patch.luma)
                .any(|(&ink, &v)| ink && v >= extract::THRESHOLD)
            || axes.iter().any(|g: &Axis| *g >= f || g.conflicts(f))
            || !witness(
                Plane {
                    rect,
                    turns: 0,
                    luma: &row.patch.luma,
                    ink: &row.patch.neutral_ink,
                },
                f,
            )
        {
            return Err(ERR.into());
        }
        axes.push(f);
        let mut images: Vec<String> = sources
            .iter()
            .filter(|(_, min, max)| {
                min.x < r as f64 * sx
                    && max.x > l as f64 * sx
                    && min.y < t as f64 * sy
                    && max.y > j as f64 * sy
            })
            .map(|(id, _, _)| (*id).clone())
            .collect();
        images.sort_unstable();
        images.dedup();
        if images.is_empty() || images.len() > 128 {
            return Err(ERR.into());
        }
        let point = |k: usize| {
            if f.v {
                Point::new(f.mid(k) * sx, k as f64 * sy)
            } else {
                Point::new(k as f64 * sx, f.mid(k) * sy)
            }
        };
        out.push(parallel::Verified {
            start: point(a),
            end: point(b),
            width: f.width as f64 * sx * sy
                / if f.v {
                    sy.hypot(sx * f.slope as f64 / 4096.)
                } else {
                    sx.hypot(sy * f.slope as f64 / 4096.)
                },
            images,
            support: vec![],
        });
    }
    if !recurrent(&axes, w.min(h)) {
        return Err(ERR.into());
    }
    axes.retain(|f| !f.oblique());
    if structural(&axes, w.min(h)).contains(&false) {
        return Err(ERR.into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 1024;
    fn block(pixels: &mut [u8], [l, t, r, b]: [usize; 4], shade: u8) {
        for y in t..b {
            pixels[y * N + l..y * N + r].fill(shade);
        }
    }

    #[test]
    fn inclined_axis_rotates_about_rectangle_edges() {
        let f = Axis {
            v: false,
            a: 20,
            b: 85,
            center: 96,
            width: 12,
            slope: 125,
        };
        let g = f.rotated(120, 230, 1);
        assert_eq!(
            g,
            Axis {
                v: true,
                center: 364,
                slope: -125,
                ..f
            }
        );
        assert_eq!(g.rotated(230, 120, 3), f);
        assert_eq!(
            f.rotated(120, 230, 2),
            Axis {
                a: 35,
                b: 100,
                center: 364,
                ..f
            }
        );
    }

    #[test]
    fn heavy_stock_stops_at_fine_window_rails_and_respects_source_and_budget() {
        let mut p = vec![248; N * N];
        let mut mask = vec![true; N * N];
        let mut remaining = MAX_AREA;
        let scan = |p: &[u8], mask: &[bool], budget: &mut usize| {
            let ink: Vec<_> = p.iter().map(|&v| v < 174).collect();
            measure(N, N, p, &ink, mask, budget, 0)
        };
        for rect in [
            [300, 240, 313, 780],
            [700, 240, 713, 780],
            [200, 200, 800, 214],
            [200, 800, 800, 814],
            [420, 500, 445, 515],
            [450, 500, 470, 515],
        ] {
            block(&mut p, rect, 22);
        }
        // A table with a couple of dark labels has no exterior stock.
        assert!(scan(&p, &mask, &mut remaining).is_empty());
        for rect in [
            [80, 70, 350, 100],
            [520, 70, 940, 100],
            [350, 84, 520, 86],
            [80, 920, 940, 950],
            [50, 100, 80, 610],
            [50, 740, 80, 920],
            [64, 610, 66, 740],
            [940, 100, 970, 920],
        ] {
            block(&mut p, rect, 22);
        }
        let rows = scan(&p, &mask, &mut remaining);
        assert_eq!(rows.len(), 10);
        let axis = |r: &SolidReceipt| Axis {
            v: r.vertical,
            a: r.along[0] as usize,
            b: r.along[1] as usize,
            center: (r.cross[0] + r.cross[1]) as i32,
            width: (r.cross[1] - r.cross[0]) as usize,
            slope: r.slope,
        };
        for turns in 1..=3 {
            let mut display = vec![255; N * N];
            for (i, &v) in p.iter().enumerate() {
                display[super::super::rotation::index(i, N, N, turns)] = v;
            }
            let ink: Vec<_> = display.iter().map(|&v| v < 174).collect();
            let mut budget = MAX_AREA;
            let measured = measure(N, N, &display, &ink, &mask, &mut budget, turns);
            let mut expected: Vec<_> = rows.iter().map(|r| axis(r).rotated(N, N, turns)).collect();
            expected.sort_unstable();
            assert_eq!(measured.iter().map(axis).collect::<Vec<_>>(), expected);
            assert_eq!(budget, remaining);
        }
        let spent: usize = rows.iter().map(|r| r.patch.luma.len()).sum();
        assert_eq!(MAX_AREA - remaining, spent);
        let mut limited = spent - 1;
        assert!(scan(&p, &mask, &mut limited).is_empty());
        assert_eq!(limited, spent - 1);
        // A detached cabinet and an annotation on the very same sheet
        // cannot borrow structural support from the exterior walls.
        let mut furniture = p.clone();
        for rect in [
            [100, 30, 345, 42],
            [428, 320, 439, 410],
            [550, 320, 561, 410],
            [428, 320, 561, 331],
            [428, 398, 561, 409],
        ] {
            block(&mut furniture, rect, 15);
        }
        let mut budget = MAX_AREA;
        let after = scan(&furniture, &mask, &mut budget);
        assert_eq!(after, rows);
        for row in &rows {
            if row.cross == [70, 100] {
                assert!(!row.vertical && (row.along[1] <= 350 || row.along[0] >= 520));
            }
            if row.cross == [50, 80] {
                assert!(row.vertical && (row.along[1] <= 610 || row.along[0] >= 740));
            }
        }
        mask[940 * N + 400] = false;
        let clipped = scan(&p, &mask, &mut remaining);
        assert!(!clipped.iter().any(|r| r.cross == [920, 950]));
        mask.fill(true);
        block(&mut p, [350, 70, 520, 100], 22);
        block(&mut p, [50, 610, 80, 740], 22);
        assert!(scan(&p, &mask, &mut remaining).is_empty());
    }

    #[test]
    fn speckle_exception_requires_enclosing_material_on_all_sides() {
        let f = Axis {
            v: false,
            a: 200,
            b: 600,
            center: 800,
            slope: 0,
            width: 72,
        };
        let mut p = vec![255; N * N];
        let ink = vec![true; N * N];
        let check = |luma: &[u8]| {
            witness(
                Plane {
                    rect: [0, 0, N, N],
                    turns: 0,
                    luma,
                    ink: &ink,
                },
                f,
            )
        };
        block(&mut p, [200, 364, 600, 436], 10);
        block(&mut p, [340, 390, 343, 410], 255);
        assert!(check(&p));
        block(&mut p, [344, 390, 345, 410], 255);
        assert!(!check(&p));
        block(&mut p, [344, 390, 345, 410], 10);
        block(&mut p, [340, 364, 341, 368], 255);
        assert!(!check(&p));
        block(&mut p, [340, 364, 341, 368], 10);
        block(&mut p, [599, 390, 600, 410], 255);
        assert!(!check(&p));
    }

    #[test]
    fn chamfer_needs_both_anchors_and_unbroken_ink_under_flips_and_rotations() {
        for v in [true, false] {
            for slope in [-4096, 4096] {
                for reverse in [true, false] {
                    let f = Axis {
                        v,
                        a: 280,
                        b: 410,
                        center: 1280,
                        slope,
                        width: 18,
                    };
                    let (start, end) = if reverse { (f.b, f.a) } else { (f.a, f.b) };
                    let x = f.mid(start) as usize;
                    let arm = Axis {
                        v: !v,
                        a: x - 155,
                        b: x,
                        center: 2 * start as i32,
                        width: 14,
                        slope: 0,
                    };
                    let pier = Axis {
                        v,
                        a: end - 160,
                        b: end - 45,
                        center: 2 * f.mid(end) as i32,
                        width: 30,
                        slope: 0,
                    };
                    assert!(f.strong_end(&[arm, pier], N));
                    assert!(!f.strong_end(&[arm], N));
                    assert!(!f.strong_end(&[pier], N));
                    let mut p = vec![255; N * N];
                    let ink = vec![true; N * N];
                    let band = |t| {
                        let l = f.left(t) as usize;
                        if v {
                            [l, t, l + 18, t + 1]
                        } else {
                            [t, l, t + 1, l + 18]
                        }
                    };
                    for t in f.a..f.b {
                        block(&mut p, band(t), 20);
                    }
                    let check = |luma: &[u8]| {
                        witness(
                            Plane {
                                rect: [0, 0, N, N],
                                turns: 0,
                                luma,
                                ink: &ink,
                            },
                            f,
                        )
                    };
                    assert!(check(&p));
                    block(&mut p, band(316), 255);
                    assert!(!check(&p));
                }
            }
        }
    }
}
