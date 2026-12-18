//! Recover the still-visible material between broken stripe observations on a
//! scanned sheet. Existing paired lines nominate small search windows. Their
//! extensions never grant support: remeasure both edges and the middle on every
//! cross-section, and subtract even unplaced bands before emitting a trace.
use crate::input::raster::RasterBand;
use crate::model::{Point, Primitive, Shape};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Rail {
    across: usize,
    lo: usize,
    hi: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Strip {
    left: usize,
    right: usize,
    lo: usize,
    hi: usize,
}

impl Strip {
    fn width(self) -> usize {
        self.right - self.left
    }

    fn length(self) -> usize {
        self.hi - self.lo
    }

    fn overlaps(self, other: Self) -> bool {
        self.lo < other.hi
            && other.lo < self.hi
            && self.left < other.right
            && other.left < self.right
    }
}

struct View<'a> {
    vertical: bool,
    dimensions: [usize; 2],
    scale: [f64; 2],
    ink: &'a [bool],
    luma: &'a [u8],
}

impl View<'_> {
    fn index(&self, along: usize, across: usize) -> usize {
        if self.vertical {
            along * self.dimensions[0] + across
        } else {
            across * self.dimensions[0] + along
        }
    }

    fn point(&self, along: usize, across: f64) -> Point {
        let [sx, sy] = self.scale;
        if self.vertical {
            Point::new(across * sx, along as f64 * sy)
        } else {
            Point::new(along as f64 * sx, across * sy)
        }
    }

    fn rail(&self, start: Point, end: Point) -> Option<Rail> {
        let [sx, sy] = self.scale;
        let (c, a, b) = if self.vertical && start.x == end.x {
            (start.x / sx, start.y / sy, end.y / sy)
        } else if !self.vertical && start.y == end.y {
            (start.y / sy, start.x / sx, end.x / sx)
        } else {
            return None;
        };
        let r = Rail {
            across: c.round() as usize,
            lo: a.min(b).round() as usize,
            hi: a.max(b).round() as usize,
        };
        (r.lo < r.hi
            && r.hi <= self.dimensions[self.vertical as usize]
            && r.across >= 5
            && r.across.saturating_add(5) < self.dimensions[(!self.vertical) as usize])
            .then_some(r)
    }

    fn seeds(&self, primitives: &[Primitive]) -> Vec<Rail> {
        let mut rails: Vec<_> = primitives
            .iter()
            .filter_map(|p| {
                let Shape::Line { start, end } = p.shape else {
                    return None;
                };
                self.rail(start, end)
            })
            .collect();
        rails.sort_unstable();
        // Adjacent fragments may seed a longer search. No intervening pixel
        // is implicitly marked as present by this operation.
        let mut joined: Vec<Rail> = Vec::new();
        for r in rails {
            if let Some(prev) = joined.last_mut()
                && (r.across == prev.across || (r.across == prev.across + 1 && r.lo >= prev.hi))
                && r.lo <= prev.hi + 4
            {
                prev.hi = prev.hi.max(r.hi);
            } else {
                joined.push(r);
            }
        }
        joined
    }

    fn edge(&self, t: usize, c: usize) -> bool {
        (c - 2..=c + 2).any(|j| self.ink[self.index(t, j)])
    }

    fn measured(&self, s: Strip, t: usize) -> bool {
        self.edge(t, s.left)
            && self.edge(t, s.right - 1)
            && (s.left + 3..s.right - 3).any(|j| self.ink[self.index(t, j)])
    }

    fn supported(&self, s: Strip, t: usize) -> bool {
        if self.measured(s, t) {
            return true;
        }
        // A solid core may survive a nick in a face. Require nearby paired
        // edges and actual dense ink, including on this exact section.
        let margin = s.width() / 4;
        let core = s.left + margin..s.right - margin;
        let n = core.len();
        let count = core.filter(|&j| self.ink[self.index(t, j)]).count();
        count * 6 >= n * 5
            && (t.saturating_sub(3).max(s.lo)..(t + 4).min(s.hi))
                .filter(|&k| self.measured(s, k))
                .take(3)
                .count()
                == 3
    }

    fn material(&self, s: Strip) -> bool {
        // A dark and persistent middle half, or a consistent diagonal
        // displacement repeated across the strip. Stationary glazing rails,
        // striped siding, border rules and hollow frames do not qualify.
        let n = s.length();
        let margin = s.width() / 4;
        let core = s.left + margin..s.right - margin;
        // A long solid wall can dominate the average on both sides of a
        // window. A stationary sash down the middle is insufficient: each
        // third of the core needs actual ink within every local wall width.
        for k in 0..3 {
            let stripe = core.start + k * core.len() / 3..core.start + (k + 1) * core.len() / 3;
            let mut blank = 0;
            for t in s.lo..s.hi {
                if stripe.clone().any(|j| self.ink[self.index(t, j)]) {
                    blank = 0;
                } else {
                    blank += 1;
                    if blank >= s.width() {
                        return false;
                    }
                }
            }
        }
        let mut min = n;
        let mut max = 0;
        let mut total = 0;
        for j in core.clone() {
            let count = (s.lo..s.hi).filter(|&t| self.ink[self.index(t, j)]).count();
            min = min.min(count);
            max = max.max(count);
            total += count;
        }
        if min * 10 >= n * 7 && total * 10 >= n * core.len() * 9 {
            return true;
        }
        if min * 7 < n || max * 6 > n * 5 {
            return false;
        }
        // Compare Hamming distance at a three-pixel cross offset under
        // stationary and both diagonal shifts. The view may be mirrored.
        let mut mismatch = [0usize; 3];
        for t in s.lo + 3..s.hi - 3 {
            for j in core.start..core.end - 3 {
                let flag = self.ink[self.index(t, j)];
                for (k, u) in [t - 3, t, t + 3].into_iter().enumerate() {
                    mismatch[k] += usize::from(flag != self.ink[self.index(u, j + 3)]);
                }
            }
        }
        let samples = (n - 6) * (core.len() - 3);
        let [a, b, c] = mismatch;
        b > a.min(c) + samples / 5
    }

    fn trim_solid_ends(&self, mut s: Strip) -> Strip {
        // Thin parallel jamb pens can continue a few samples past a solid
        // wall. Stop on sustained solid ink, not a dark frame crossbar.
        let margin = s.width() / 4;
        let core = s.left + margin..s.right - margin;
        let dense =
            |t| core.clone().filter(|&j| self.ink[self.index(t, j)]).count() * 4 >= core.len() * 3;
        if (s.lo..s.hi).filter(|&t| dense(t)).count() * 4 < s.length() * 3 {
            return s;
        }
        while s.length() >= 3 && !(s.lo..s.lo + 3).all(dense) {
            s.lo += 1;
        }
        while s.length() >= 3 && !(s.hi - 3..s.hi).all(dense) {
            s.hi -= 1;
        }
        s
    }

    fn measure(&self, s: Strip) -> Option<RasterBand> {
        let n = s.length();
        let edges = [s.left, s.right - 1].map(|c| {
            let paper = if c == s.left {
                s.left - 5..s.left - 1
            } else {
                s.right + 1..s.right + 5
            };
            (s.lo..s.hi)
                .filter(|&t| self.edge(t, c) && paper.clone().any(|j| !self.ink[self.index(t, j)]))
                .count() as f64
                / n as f64
        });
        if edges.iter().any(|&e| e < 0.82) || !self.material(s) {
            return None;
        }
        let mut count = 0usize;
        let mut gray = 0usize;
        for t in s.lo..s.hi {
            for j in s.left + 1..s.right - 1 {
                let i = self.index(t, j);
                count += usize::from(self.ink[i]);
                gray += self.luma[i] as usize;
            }
        }
        let m = (n * (s.width() - 2)) as f64;
        let mid = (s.left + s.right) as f64 * 0.5;
        Some(RasterBand {
            hatch: None,
            face_source_ids: Default::default(),
            start: self.point(s.lo, mid),
            end: self.point(s.hi, mid),
            thickness: s.width() as f64 * self.scale[(!self.vertical) as usize],
            width_pixels: s.width() as f64,
            dark_fraction: count as f64 / m,
            mean_luma: gray as f64 / m,
            boundary_coverage: edges,
        })
    }

    fn trace(
        &self,
        primitives: &[Primitive],
        bands: &[RasterBand],
    ) -> Option<Vec<(Strip, RasterBand)>> {
        let rails = self.seeds(primitives);
        let along_limit = self.dimensions[self.vertical as usize];
        let cross_scale = self.scale[(!self.vertical) as usize];
        // Project existing source bands outwards to the nearest whole
        // pixel. Already measured stock has priority even when held.
        let occupied: Vec<Strip> = bands
            .iter()
            .filter_map(|b| {
                let r = self.rail(b.start, b.end)?;
                let mid = (if self.vertical { b.start.x } else { b.start.y }) / cross_scale;
                Some(Strip {
                    left: (mid - b.width_pixels * 0.5 + 1e-6).floor() as usize,
                    right: (mid + b.width_pixels * 0.5 - 1e-6).ceil() as usize,
                    lo: r.lo,
                    hi: r.hi,
                })
            })
            .collect();
        let mut found = Vec::new();
        // Keep optional recovery independent of the normal raster budget.
        // Abandon this orientation rather than favor the top of a dense sheet.
        let mut budget = 12_000_000usize;
        for (i, a) in rails.iter().enumerate() {
            for b in &rails[i + 1..] {
                let w = b.across - a.across;
                if w > 32 {
                    break;
                }
                budget = budget.checked_sub(8)?;
                // Four quarters of at least three samples, a full-width
                // mutual witness and at least one sustained original edge.
                if w < 12
                    || a.hi.min(b.hi) < a.lo.max(b.lo) + w
                    || (a.hi - a.lo).max(b.hi - b.lo) < 6 * w
                {
                    continue;
                }
                let s = Strip {
                    left: a.across,
                    right: b.across,
                    lo: a.lo.min(b.lo).saturating_sub(8 * w),
                    hi: (a.hi.max(b.hi) + 8 * w).min(along_limit),
                };
                budget = budget.checked_sub(s.length() * w + occupied.len())?;
                let mut available = vec![true; s.length()];
                for &old in &occupied {
                    if s.overlaps(old) {
                        available[old.lo.max(s.lo) - s.lo..old.hi.min(s.hi) - s.lo].fill(false);
                    }
                }
                let mut lo = s.lo;
                for t in s.lo..=s.hi {
                    if t < s.hi && available[t - s.lo] && self.supported(s, t) {
                        continue;
                    }
                    let raw = Strip { lo, hi: t, ..s };
                    if raw.length() >= 4 * w {
                        let residual = self.trim_solid_ends(raw);
                        if residual.length() >= 4 * w
                            && residual.hi > a.lo.min(b.lo)
                            && residual.lo < a.hi.max(b.hi)
                            && let Some(band) = self.measure(residual)
                        {
                            found.push((residual, band));
                            if found.len() > 1024 {
                                return None;
                            }
                        }
                    }
                    lo = t + 1;
                }
            }
        }
        found.sort_unstable_by_key(|(s, _)| (std::cmp::Reverse(s.length()), *s));
        Some(found)
    }
}

/// Review-only observations for complete, unmasked raster sheets. Each pair
/// has explicit raster-line provenance and follows every established band.
pub(crate) fn recover(
    dimensions: [usize; 2],
    scale: [f64; 2],
    ink: &[bool],
    luma: &[u8],
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
    limits: [usize; 2],
) {
    let old = primitives.len();
    let mut remaining = 64
        .min(limits[1].saturating_sub(bands.len()))
        .min(limits[0].saturating_sub(old) / 2);
    for vertical in [false, true] {
        if remaining == 0 {
            return;
        }
        let view = View {
            vertical,
            dimensions,
            scale,
            ink,
            luma,
        };
        let Some(found) = view.trace(&primitives[..old], bands) else {
            continue;
        };
        let mut accepted = Vec::new();
        for (strip, mut band) in found {
            if accepted.iter().any(|&p| strip.overlaps(p)) {
                continue;
            }
            accepted.push(strip);
            for (i, c) in [strip.left, strip.right].into_iter().enumerate() {
                let id = format!("raster:trace:{}", primitives.len() - old + 1);
                band.face_source_ids[i] = id.clone();
                primitives.push(Primitive {
                    id,
                    layer: None,
                    stroke_width: None,
                    layer_category_override: None,
                    shape: Shape::Line {
                        start: view.point(strip.lo, c as f64),
                        end: view.point(strip.hi, c as f64),
                    },
                });
            }
            bands.push(band);
            remaining -= 1;
            if remaining == 0 {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
