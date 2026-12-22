//! Last-resort observation of solid stock on an otherwise empty page.
//! Follow both ink transitions together. A wall can be wider than the
//! stripe filter at close zoom, or drift by several pixels across a run.
//! Never rotate the bitmap, interpolate missing ink, or bridge a break.
use super::{MAX_BANDS, MAX_FACES, Point, Primitive, RasterBand, Shape};
mod inclined_solid;
mod short_return;
mod tilted;
pub(super) use inclined_solid::collect as inclined_solid_stock;
pub(super) use short_return::collect as short_return;

// A short remaining pair (for example a divider interrupted by a passage)
// may have been found before the enclosing stock. Keep it unless the new
// survey actually reproduces both faces over its entire measured length.
pub(super) fn accounts_for(
    old: &RasterBand,
    candidate: &RasterBand,
    survey: &[RasterBand],
) -> bool {
    let u = (candidate.end - candidate.start).unit();
    let t = old.thickness;
    (0.84..=1.04).contains(&(candidate.thickness / t))
        && [old.start, old.end].into_iter().all(|p| {
            let before = (candidate.start - p).dot(u);
            let after = (p - candidate.end).dot(u);
            let tip = if before > after {
                candidate.start
            } else {
                candidate.end
            };
            (p - candidate.start).cross(u).abs() < 0.08 * t
                && (before.max(after) <= 0.1 * t
                    || survey.iter().any(|host| {
                        let v = (host.end - host.start).unit();
                        v.dot(u).abs() < 0.01
                            && (tip - host.start).cross(v).abs() < 0.10 * host.thickness
                            && (tip - host.start).dot(v) > 0.5 * t
                            && (host.end - tip).dot(v) > 0.5 * t
                            && (p - host.start).cross(v).abs() <= 0.60 * host.thickness
                    }))
        })
}

struct Ribbon {
    vertical: bool,
    first: usize,
    edges: Vec<[usize; 2]>,
}

impl Ribbon {
    fn width(&self) -> usize {
        let [a, b] = self.edges[self.edges.len() / 2];
        b - a
    }

    fn tolerance(&self) -> usize {
        self.width().div_ceil(20).clamp(2, 4)
    }

    // A printed cap may add a few wider samples at a strip end. Trim
    // only this fringe. Any interior discontinuity still fails straight().
    fn trim_caps(&mut self) {
        let width = self.width();
        let tolerance = self.tolerance();
        let stable = |e: &[usize; 2]| (e[1] - e[0]).abs_diff(width) <= tolerance;
        let first = self.edges.iter().position(stable).unwrap();
        let last = self.edges.iter().rposition(stable).unwrap();
        self.edges.truncate(last + 1);
        self.edges.drain(..first);
        self.first += first;
    }

    fn mid(&self, i: usize) -> f64 {
        (self.edges[i][0] + self.edges[i][1]) as f64 * 0.5
    }

    fn straight(&self) -> bool {
        let last = self.edges.len() - 1;
        let slope = (self.mid(last) - self.mid(0)) / last as f64;
        slope.abs() <= 0.04
            && self.edges.iter().enumerate().all(|(i, e)| {
                (e[1] - e[0]).abs_diff(self.width()) <= self.tolerance()
                    && (self.mid(i) - self.mid(0) - slope * i as f64).abs()
                        <= (self.width() as f64 * 0.04).clamp(1.5, 3.)
            })
    }

    // Raster stair steps can quantize the end stations in opposite
    // directions. Fit the entire strip before rejecting it on two samples.
    fn fit(&self) -> Option<f64> {
        self.fit_limit(0.04)
    }

    fn fit_limit(&self, limit: f64) -> Option<f64> {
        let n = self.edges.len();
        // At a pen turn a jamb can blend into the last few stations.
        // Estimate the direction on the interior. The omitted end samples
        // remain excluded from emitted outline pieces.
        let pen = self.width() <= 8;
        let inset = if pen { 4.min(n / 8) } else { 0 };
        let samples = inset..n - inset;
        let count = samples.len() as f64;
        let center = (n - 1) as f64 / 2.;
        let average = samples.clone().map(|i| self.mid(i)).sum::<f64>() / count;
        let slope = samples
            .clone()
            .map(|i| (i as f64 - center) * (self.mid(i) - average))
            .sum::<f64>()
            * 12.
            / (count * (count * count - 1.));
        let tol = if pen {
            2.75
        } else {
            (self.width() as f64 * 0.04).clamp(2., 3.)
        };
        // The narrow pen's center is more stable than its sampled width.
        // Permit the width variation of one stair step on each boundary.
        let variation = if pen { 5 } else { self.tolerance().max(3) };
        (slope.abs() <= limit
            && samples.clone().all(|i| {
                let e = self.edges[i];
                (e[1] - e[0]).abs_diff(self.width()) <= variation
                    && (self.mid(i) - average - slope * (i as f64 - center)).abs() <= tol
            }))
        .then_some(slope)
    }

    // A white margin outside the image is unmeasured. Keep both edges,
    // the complete interior and a clear margin in the source footprint.
    fn observed(&self, mask: &[bool], w: usize) -> bool {
        let left = self.edges.iter().map(|e| e[0]).min().unwrap() - 2;
        let right = self.edges.iter().map(|e| e[1]).max().unwrap() + 2;
        let Some(lo) = self.first.checked_sub(2) else {
            return false;
        };
        let hi = self.first + self.edges.len() + 2;
        let bounds = if self.vertical {
            [left, lo, right, hi]
        } else {
            [lo, left, hi, right]
        };
        super::support::supported_box(mask, w, bounds)
    }

    // At a corner the perpendicular stroke absorbs the cross section:
    // both measured ends terminate approximately half a thickness short.
    fn corner(&self, other: &Self) -> bool {
        if self.vertical == other.vertical
            || self.width().abs_diff(other.width()) > self.tolerance().max(other.tolerance())
        {
            return false;
        }
        let tips = |s: &Self| {
            let half = s.width() as f64 / 2.;
            let len = s.edges.len();
            [
                (s.first as f64 - half, s.mid(0)),
                ((s.first + len) as f64 + half, s.mid(len - 1)),
            ]
        };
        let tolerance = 3. + self.width() as f64 * 0.1;
        tips(self).iter().any(|&(x, y)| {
            tips(other)
                .iter()
                .any(|&(v, u)| (x - u).abs() <= tolerance && (y - v).abs() <= tolerance)
        })
    }

    fn facing(&self, other: &Self) -> bool {
        let end = self.first + self.edges.len();
        self.vertical == other.vertical
            && end < other.first
            && self.width().abs_diff(other.width()) <= self.tolerance().max(other.tolerance())
            && (self.mid(self.edges.len() - 1) - other.mid(0)).abs()
                <= 3. + 0.04 * (other.first - end) as f64
    }

    // The perpendicular strip consumes the transverse run at a turn.
    // Measure its entire cross-section in the original bitmap up to (and
    // never past) the returning axis. A single uninked pixel vetoes this
    // extension. A jamb without an orthogonal return keeps its full inset.
    fn turn(
        &self,
        side: usize,
        others: &[&Self],
        ink: &[bool],
        stride: usize,
        across: [usize; 2],
    ) -> Option<usize> {
        let center = (across[0] + across[1]) as f64 / 2.;
        let original = self.first + side * self.edges.len();
        let tol = self.tolerance().max(2) as f64;
        let mut turns = others.iter().filter_map(|o| {
            if !self.corner(o) {
                return None;
            }
            let a = o.mid(0);
            let b = o.mid(o.edges.len() - 1);
            if (a - b).abs() > 1. {
                return None;
            }
            let axis = (a + b) * 0.5;
            let offset = if side == 0 {
                original as f64 - axis
            } else {
                axis - original as f64
            };
            if (offset - o.width() as f64 * 0.5).abs() > tol {
                return None;
            }
            let half = self.width() as f64 / 2.;
            if ((o.first as f64 - half - center).abs())
                .min(((o.first + o.edges.len()) as f64 + half - center).abs())
                > tol
            {
                return None;
            }
            Some(if side == 0 {
                axis.ceil() as usize
            } else {
                axis.floor() as usize
            })
        });
        let tip = turns.next()?;
        if turns.next().is_some() {
            return None;
        }
        let [left, right] = across;
        (tip.min(original)..tip.max(original))
            .all(|t| {
                (left..right).all(|s| {
                    ink[if self.vertical {
                        t * stride + s
                    } else {
                        s * stride + t
                    }]
                })
            })
            .then_some(tip)
    }
}

fn trace(
    [w, h]: [usize; 2],
    ink: &[bool],
    vertical: bool,
    out: &mut Vec<Ribbon>,
    pen: bool,
) -> Option<()> {
    trace_limit([w, h], ink, vertical, out, pen, 0.04)
}

fn trace_limit(
    [w, h]: [usize; 2],
    ink: &[bool],
    vertical: bool,
    out: &mut Vec<Ribbon>,
    pen: bool,
    limit: f64,
) -> Option<()> {
    let (along, across) = if vertical { (h, w) } else { (w, h) };
    let min = if pen { 1 } else { (w.min(h) / 200).max(9) };
    let max = if pen {
        (w.min(h) / 175).clamp(4, 14)
    } else {
        w.min(h) / 20
    };
    let mut active: Vec<Ribbon> = vec![];
    let mut next = vec![];
    let mut runs = 0;
    for t in 0..=along {
        let dark = |s: usize| ink[if vertical { t * w + s } else { s * w + t }];
        let mut s = 0;
        while t < along && s < across {
            if !dark(s) {
                s += 1;
                continue;
            }
            let lo = s;
            while s < across && dark(s) {
                s += 1;
            }
            if lo < 2 || s + 1 >= across || !(min..=max).contains(&(s - lo)) {
                continue;
            }
            runs += 1;
            if runs > 100_000 || next.len() >= 64 {
                return None;
            }
            let mut strip = if let Some(i) = active.iter().position(|r| {
                let [a, b] = *r.edges.last().unwrap();
                // At high zoom a single source pixel can occupy several
                // samples. Constrain both edge shifts by local thickness.
                let step = if pen { 5 } else { r.tolerance().max(3) };
                a.abs_diff(lo) <= step && b.abs_diff(s) <= step
            }) {
                active.swap_remove(i)
            } else {
                Ribbon {
                    vertical,
                    first: t,
                    edges: vec![],
                }
            };
            strip.edges.push([lo, s]);
            next.push(strip);
        }
        for mut strip in active.drain(..) {
            if strip.edges.len() < strip.width() * 2 || (pen && strip.edges.len() < 64) {
                continue;
            }
            if pen {
                if strip.fit_limit(limit).is_none() {
                    continue;
                }
            } else {
                strip.trim_caps();
                if strip.edges.len() < strip.width() * 2
                    || (!strip.straight() && strip.fit().is_none())
                {
                    continue;
                }
            }
            out.push(strip);
            if out.len() > 64 {
                return None;
            }
        }
        std::mem::swap(&mut active, &mut next);
    }
    Some(())
}

pub(super) fn recover(
    dims: [usize; 2],
    [sx, sy]: [f64; 2],
    ink: &[bool],
    luma: &[u8],
    mask: Option<&[bool]>,
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
) {
    if ink.len() > 9_000_000 || !bands.is_empty() {
        return;
    }
    let mut strips = vec![];
    for vertical in [false, true] {
        if trace(dims, ink, vertical, &mut strips, false).is_none() {
            return;
        }
    }
    if let Some(m) = mask {
        strips.retain(|s| s.observed(m, dims[0]));
    }
    let supported: Vec<_> = strips
        .iter()
        .filter(|s| strips.iter().any(|r| s.corner(r)))
        .collect();
    // Require an assembly with multiple corners and at least one break.
    // A single rectangle, even with matching heavy borders, is ambiguous.
    if supported.len() < 5
        || !supported
            .iter()
            .any(|s| supported.iter().any(|r| s.facing(r)))
        || ![false, true].iter().all(|v| {
            supported
                .iter()
                .filter(|r| r.vertical == *v && r.edges.len() >= 8 * r.width())
                .count()
                >= 2
        })
    {
        return;
    }
    let tilted = supported
        .iter()
        .any(|s| (s.mid(0) - s.mid(s.edges.len() - 1)).abs() > 2.);
    let kind = if tilted { "oblique" } else { "stock" };
    let mut faces = vec![];
    let mut measured = vec![];
    for &r in &supported {
        // Raster receipts are axial. For small tilts, emit short review
        // pieces on their common ink core, never a projected full-length
        // chord that cuts a corner or runs through the background.
        let n = r.edges.len();
        let pieces = if tilted { n.div_ceil(r.width() * 4) } else { 1 };
        let point = |t: usize, u: f64| {
            if r.vertical {
                Point::new(u * sx, t as f64 * sy)
            } else {
                Point::new(t as f64 * sx, u * sy)
            }
        };
        for i in 0..pieces {
            // A thin end-cap or jamb pen may bleed into a clear span.
            // Reserve an uncertainty margin only at the measured ends.
            let inset = r.width().div_ceil(12);
            let a = i * n / pieces + usize::from(i == 0) * inset;
            let b = (i + 1) * n / pieces - usize::from(i + 1 == pieces) * inset;
            let slice = &r.edges[a..b];
            let left = slice.iter().map(|e| e[0]).max().unwrap();
            let right = slice.iter().map(|e| e[1]).min().unwrap();
            if right.saturating_sub(left) * 4 < r.width() * 3 {
                continue;
            }
            if measured.len() >= MAX_BANDS.min(512)
                || faces.len() + primitives.len() + 2 > MAX_FACES
            {
                return;
            }
            let mut lo = r.first + a;
            let mut hi = r.first + b;
            if !tilted && mask.is_none() && r.edges.iter().all(|&[a, b]| a <= left && b >= right) {
                lo = r
                    .turn(0, &supported, ink, dims[0], [left, right])
                    .unwrap_or(lo);
                hi = r
                    .turn(1, &supported, ink, dims[0], [left, right])
                    .unwrap_or(hi);
            }
            let mut sum = 0u64;
            for t in lo..hi {
                for u in left..right {
                    sum += luma[if r.vertical {
                        t * dims[0] + u
                    } else {
                        u * dims[0] + t
                    }] as u64;
                }
            }
            let mid = (left + right) as f64 * 0.5;
            let width_pixels = (right - left) as f64;
            let face_source_ids = [left, right].map(|u| {
                let id = format!("raster:trace:{kind}:{}", faces.len() + 1);
                faces.push(Primitive {
                    id: id.clone(),
                    layer: None,
                    stroke_width: None,
                    layer_category_override: None,
                    shape: Shape::Line {
                        start: point(lo, u as f64),
                        end: point(hi, u as f64),
                    },
                });
                id
            });
            measured.push(RasterBand {
                face_source_ids,
                start: point(lo, mid),
                end: point(hi, mid),
                thickness: width_pixels * if r.vertical { sx } else { sy },
                width_pixels,
                dark_fraction: 1.,
                mean_luma: sum as f64 / ((hi - lo) * (right - left)) as f64,
                boundary_coverage: [0, 1].map(|j| {
                    slice
                        .iter()
                        .filter(|e| e[j].abs_diff([left, right][j]) <= 1)
                        .count() as f64
                        / slice.len() as f64
                }),
                hatch: None,
            });
        }
    }
    primitives.extend(faces);
    bands.extend(measured);
}

pub(super) use tilted::collect as tilted_outline;
pub(super) use tilted::collect_full as measured_outline;

#[cfg(test)]
mod tests {
    use super::*;

    fn perimeter(slope: f64, interrupted: bool) -> Vec<RasterBand> {
        let ink: Vec<_> = (0..740 * 480)
            .map(|i| {
                let u = (i % 740) as f64 - 370.;
                let v = (i / 740) as f64 - 240.;
                let x = u + slope * v;
                let y = v - slope * u;
                let cut = interrupted && x.abs() < 50.;
                (x.abs() <= 260. && (y.abs() - 145.).abs() < 9. && !cut)
                    || (y.abs() <= 145. && (x.abs() - 260.).abs() < 9.)
            })
            .collect();
        let luma: Vec<_> = ink.iter().map(|&v| if v { 24 } else { 255 }).collect();
        let mut bands = vec![];
        let mut mask = vec![true; ink.len()];
        mask[..740 * 10].fill(false);
        recover(
            [740, 480],
            [0.5; 2],
            &ink,
            &luma,
            Some(&mask),
            &mut vec![],
            &mut bands,
        );
        bands
    }
    #[test]
    fn recovers_thick_ink_and_gentle_tilt_without_crossing_empty_cuts() {
        for slope in [-0.023, 0., 0.023] {
            let bands = perimeter(slope, true);
            assert!(bands.len() >= 6);
            assert!(
                bands
                    .iter()
                    .all(|b| b.face_source_ids[0].starts_with("raster:trace:")
                        && (b.end.x < 165. || b.start.x > 205.)
                        && b.mean_luma == 24.)
            );
        }
    }
    #[test]
    fn no_review_trace_for_closed_box_or_steep_edges() {
        assert!(perimeter(0., false).is_empty());
        assert!(perimeter(0.12, true).is_empty());
    }

    #[test]
    fn masked_ink_or_masked_white_at_a_face_disqualifies_a_ribbon() {
        for vertical in [false, true] {
            let strip = Ribbon {
                vertical,
                first: 5,
                edges: vec![[10, 20]; 24],
            };
            let mut m = vec![true; 40 * 40];
            assert!(strip.observed(&m, 40));
            for (t, s) in [(5, 9), (20, 16), (29, 15)] {
                let at = if vertical { t * 40 + s } else { s * 40 + t };
                m[at] = false;
                assert!(!strip.observed(&m, 40));
                m[at] = true;
            }
        }
    }

    #[test]
    fn source_pixel_steps_at_zoom_need_straight_opposing_edges() {
        let mut strip = Ribbon {
            vertical: false,
            first: 12,
            edges: (0..400)
                .map(|i| {
                    let edge = 40 + 3 * ((i + 50) / 100);
                    [edge, edge + 64]
                })
                .collect(),
        };
        assert!(strip.straight());
        strip.edges[146][0] += 6;
        assert!(!strip.straight());
    }

    #[test]
    fn trims_a_terminal_pen_but_never_mends_an_interior_break() {
        let mut strip = Ribbon {
            vertical: false,
            first: 9,
            edges: vec![[21, 81]; 150],
        };
        strip.edges[0] = [24, 78];
        strip.edges[149] = [18, 84];
        strip.trim_caps();
        assert_eq!(strip.first, 10);
        assert_eq!(strip.edges.len(), 148);
        assert!(strip.straight());
        strip.edges[70] = [24, 78];
        strip.trim_caps();
        assert!(!strip.straight());
    }

    #[test]
    fn corner_needs_every_ink_pixel_to_reach_the_other_axis() {
        let a = Ribbon {
            vertical: false,
            first: 36,
            edges: vec![[20, 32]; 100],
        };
        let b = Ribbon {
            vertical: true,
            first: 32,
            edges: vec![[24, 36]; 80],
        };
        let mut ink = vec![true; 160 * 160];
        assert_eq!(a.turn(0, &[&b], &ink, 160, [20, 32]), Some(30));
        ink[24 * 160 + 31] = false;
        assert!(a.turn(0, &[&b], &ink, 160, [20, 32]).is_none());
        assert!(a.turn(1, &[&b], &ink, 160, [20, 32]).is_none());
    }
}
