//! Two continuous, slightly sloped pen tracks. Fit the tracks in the
//! original pixel grid. Keep the axial fallback for legacy observations.
use super::super::residual_hatch::Pixels;
use super::{MAX_FACES, Primitive, RasterBand, Ribbon, Shape, trace, trace_limit};
mod full;
pub(crate) use full::collect_full;

struct Pair<'a> {
    edges: [&'a Ribbon; 2],
    ends: [usize; 2],
    width: f64,
    tilt: f64,
}

impl<'a> Pair<'a> {
    fn new(a: &'a Ribbon, b: &'a Ribbon, limit: f64) -> Option<Self> {
        if a.vertical != b.vertical {
            return None;
        }
        let lo = a.first.max(b.first);
        let hi = (a.first + a.edges.len()).min(b.first + b.edges.len());
        if hi <= lo {
            return None;
        }
        // Estimate spacing across several stations. Sampling the exact
        // center alone can put opposite pens on different pixel steps.
        let spacing = |i: usize| a.mid(i - a.first) - b.mid(i - b.first);
        let diff = (lo..hi).map(spacing).sum::<f64>() / (hi - lo) as f64;
        let width = diff.abs();
        if width < 12.
            || ((hi - lo) as f64) < 4. * width
            || a.width().max(b.width()) as f64 > 0.20 * width
            || a.first.abs_diff(b.first) as f64 > width * 0.8
            || (a.first + a.edges.len()).abs_diff(b.first + b.edges.len()) as f64 > width * 0.8
        {
            return None;
        }
        let slopes = [a.fit_limit(limit)?, b.fit_limit(limit)?];
        if (slopes[0] - slopes[1]).abs() > 0.008 {
            return None;
        }
        let tilt = (slopes[0] + slopes[1]) * if a.vertical { -0.5 } else { 0.5 };
        if tilt.abs() < 0.005 || (lo + 4..hi - 4).any(|i| (spacing(i) - diff).abs() > 4.) {
            return None;
        }
        Some(Self {
            edges: if diff < 0. { [a, b] } else { [b, a] },
            ends: [lo, hi],
            width,
            tilt,
        })
    }
    fn vertical(&self) -> bool {
        self.edges[0].vertical
    }
    fn cross(&self, t: usize) -> [f64; 2] {
        self.edges.map(|e| e.mid(t - e.first))
    }
    fn tip(&self, i: usize) -> (f64, f64) {
        let [a, b] = self.cross(self.ends[i] - i);
        (self.ends[i] as f64, (a + b) * 0.5)
    }
    fn same(&self, b: &Self) -> bool {
        (b.width - self.width).abs() <= self.width * 0.14 && (b.tilt - self.tilt).abs() <= 0.008
    }
    fn corner(&self, i: usize, b: &Self) -> bool {
        let (t, c) = self.tip(i);
        let tol = self.width * 0.78;
        self.vertical() != b.vertical()
            && self.same(b)
            && (0..2).any(|j| {
                let (y, x) = b.tip(j);
                (t - x).abs() <= tol && (c - y).abs() <= tol
            })
    }
    fn capped(&self, i: usize, p: &Pixels<'_>) -> bool {
        let v = self.vertical();
        let (t, c) = self.tip(i);
        let delta = (self.width * 0.20).ceil() as usize;
        // At a thick terminal pen the measured spacing can shrink. Reject
        // an ideal cap outside the page, never sample a neighboring row.
        let across = if v { p.width } else { p.height };
        let half = self.width * 0.4;
        if c < half || c + half > across as f64 {
            return false;
        }
        let start = (c - half).ceil() as usize;
        let end = (c + half).floor() as usize;
        let max = if v { p.height } else { p.width };
        let lo = (t as usize).saturating_sub(delta);
        let hi = (t as usize + delta).min(max);
        (start..end)
            .filter(|&u| (lo..hi).any(|s| p.ink[p.index(v, s, u)]))
            .count()
            * 10
            >= (end - start) * 9
    }
    fn facing(&self, i: usize, b: &Self) -> bool {
        let (t, a) = self.tip(i);
        let (u, c) = b.tip(1 - i);
        let gap = if i == 0 { t - u } else { u - t };
        let shift = (u - t) * self.tilt * if self.vertical() { -1. } else { 1. };
        self.vertical() == b.vertical()
            && self.same(b)
            && (self.width * 2. ..=self.width * 20.).contains(&gap)
            && (c - a - shift).abs() <= (self.width * 0.13).max(3.)
    }
    fn supported(&self, pairs: &[Self], p: &Pixels<'_>) -> bool {
        let corner = [0, 1].map(|i| pairs.iter().any(|b| self.corner(i, b)));
        corner.contains(&true)
            && (0..2).all(|i| {
                corner[i]
                    || self.capped(i, p)
                        && pairs
                            .iter()
                            .any(|b| self.facing(i, b) && b.capped(1 - i, p))
            })
    }

    fn pieces(
        &self,
        p: &Pixels<'_>,
        faces: &mut Vec<Primitive>,
        bands: &mut Vec<RasterBand>,
        budget: &mut usize,
    ) -> Option<()> {
        let v = self.vertical();
        let [from, to] = self.ends;
        let inset = ((self.width * 0.13).ceil() as usize).max(4);
        let n = to - from - 2 * inset;
        let pieces = n.div_ceil((self.width * 2.) as usize);
        if pieces + bands.len() > 256 {
            return None;
        }
        for i in 0..pieces {
            let lo = from + inset + i * n / pieces;
            let hi = from + inset + (i + 1) * n / pieces;
            let edges = self.cross((lo + hi) / 2);
            let [a, b] = edges.map(|x| x.floor() as usize);
            let width = edges[1] - edges[0];
            *budget = budget.checked_sub((hi - lo) * (b - a + 6))?;
            let mut ink = 0;
            let mut gray = 0usize;
            let mut support = [0usize; 2];
            let margin = (width * 0.22).ceil() as usize;
            if a + 2 * margin >= b {
                return None;
            }
            for t in lo..hi {
                for (j, e) in self.edges.iter().enumerate() {
                    let [left, right] = e.edges[t - e.first];
                    if edges[j] + 1. >= left as f64 && edges[j] <= right as f64 + 1. {
                        support[j] += 1;
                    }
                }
                for s in a + margin..b - margin {
                    let j = p.index(v, t, s);
                    ink += usize::from(p.ink[j]);
                    gray += p.luma[j] as usize;
                }
            }
            let count = ((hi - lo) * (b - a - 2 * margin)) as f64;
            let dark_fraction = ink as f64 / count;
            let mean_luma = gray as f64 / count;
            let mid = (edges[0] + edges[1]) * 0.5;
            if dark_fraction > 0.04 || mean_luma < 230. {
                return None;
            }
            let at = |t: usize, u: f64| p.point(v, t as f64, u);
            let face_source_ids = edges.map(|u| {
                let id = format!("raster:trace:tilted-outline:{}", faces.len() + 1);
                faces.push(Primitive {
                    id: id.clone(),
                    layer: None,
                    stroke_width: None,
                    layer_category_override: None,
                    shape: Shape::Line {
                        start: at(lo, u),
                        end: at(hi, u),
                    },
                });
                id
            });
            bands.push(RasterBand {
                face_source_ids,
                start: at(lo, mid),
                end: at(hi, mid),
                thickness: width * p.scale[(!v) as usize],
                width_pixels: width,
                dark_fraction,
                mean_luma,
                boundary_coverage: support.map(|k| k as f64 / (hi - lo) as f64),
                hatch: None,
            });
        }
        Some(())
    }
}

pub(in crate::input::raster::extract) fn collect(
    p: &Pixels<'_>,
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
) {
    if p.mask.is_some() || p.ink.len() > 9_000_000 || !bands.is_empty() {
        return;
    }
    let mut tracks = vec![];
    for v in [false, true] {
        if trace([p.width, p.height], p.ink, v, &mut tracks, true).is_none() {
            return;
        }
    }
    let Some(pairs) = supported_pairs(&tracks, p, 0.04) else {
        return;
    };
    let mut budget = 8_000_000;
    let mut faces = vec![];
    let mut measured = vec![];
    for q in &pairs {
        if q.pieces(p, &mut faces, &mut measured, &mut budget)
            .is_none()
        {
            return;
        }
    }
    if primitives.len() + faces.len() <= MAX_FACES {
        primitives.extend(faces);
        bands.extend(measured);
    }
}

fn supported_pairs<'a>(tracks: &'a [Ribbon], p: &Pixels<'_>, limit: f64) -> Option<Vec<Pair<'a>>> {
    let mut pairs = vec![];
    for (i, t) in tracks.iter().enumerate() {
        for u in &tracks[i + 1..] {
            if let Some(pair) = Pair::new(t, u, limit) {
                pairs.push(pair);
                if pairs.len() > 32 {
                    return None;
                }
            }
        }
    }
    loop {
        if pairs.len() < 5 {
            return None;
        }
        let keep: Vec<_> = pairs.iter().map(|a| a.supported(&pairs, p)).collect();
        if keep.iter().all(|v| *v) {
            break;
        }
        let mut it = keep.into_iter();
        pairs.retain(|_| it.next().unwrap());
    }
    if ![false, true]
        .iter()
        .all(|v| pairs.iter().filter(|q| q.vertical() == *v).count() >= 2)
        || !pairs.iter().any(|q| pairs.iter().any(|r| q.facing(1, r)))
    {
        return None;
    }
    Some(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn drawing(angle: f64, cap: bool) -> Vec<RasterBand> {
        observed(angle, cap, false, false).1
    }

    fn observed(
        angle: f64,
        cap: bool,
        full: bool,
        masked: bool,
    ) -> (Vec<Primitive>, Vec<RasterBand>) {
        observed_shell(angle, cap, full, masked, false)
    }

    fn observed_shell(
        angle: f64,
        cap: bool,
        full: bool,
        masked: bool,
        opposing: bool,
    ) -> (Vec<Primitive>, Vec<RasterBand>) {
        let (width, height) = (960, 720);
        let ink: Vec<_> = (0..width * height)
            .map(|i| {
                let a = (i % width) as f64 - 480.;
                let b = (i / width) as f64 - 360.;
                let x = a + angle * b;
                let y = b - angle * a;
                let horizontal = x.abs() <= 370.
                    && ((y.abs() - 224.).abs() - 12.).abs() < 1.5
                    && ((!opposing && y > 0.) || x.abs() >= 85.);
                let vertical = y.abs() <= 224. && ((x.abs() - 370.).abs() - 12.).abs() < 1.5;
                let jamb = cap
                    && (x.abs() - 85.).abs() < 1.5
                    && (opposing || y < 0.)
                    && (y.abs() - 224.).abs() <= 12.;
                let shelf = (x.abs() <= 140. && (y.abs() - 12.).abs() < 1.5)
                    || ((x.abs() - 140.).abs() < 1.5 && y.abs() <= 12.);
                horizontal || vertical || jamb || shelf
            })
            .collect();
        let luma = ink
            .iter()
            .map(|&i| if i { 0 } else { 255 })
            .collect::<Vec<_>>();
        let mask = masked.then(|| vec![true; ink.len()]);
        let p = Pixels {
            width,
            height,
            scale: [1., 1.],
            ink: &ink,
            luma: &luma,
            mask: mask.as_deref(),
        };
        let mut b = vec![];
        let mut faces = vec![];
        if full {
            collect_full(&p, &mut faces, &mut b);
        } else {
            collect(&p, &mut faces, &mut b);
        }
        (faces, b)
    }
    #[test]
    fn continuous_outline_has_five_runs_with_local_thickness_and_four_shared_turns() {
        for slope in [-0.078, -0.024, 0.013, 0.078] {
            let (faces, bands) = observed(slope, true, true, false);
            assert_eq!(bands.len(), 5, "slope {slope}");
            assert_eq!(faces.len(), 10);
            let mut free = 0;
            for (i, b) in bands.iter().enumerate() {
                let expected = 24. / slope.hypot(1.);
                assert!((b.width_pixels - expected).abs() < 0.25);
                assert!((b.thickness - expected).abs() < 0.25);
                let axis = (b.end - b.start).unit();
                for id in &b.face_source_ids {
                    let face = faces.iter().find(|f| &f.id == id).unwrap();
                    let Shape::Line { start, end } = face.shape else {
                        panic!()
                    };
                    for d in [start - b.start, end - b.end] {
                        assert!(d.dot(axis).abs() < 1e-8);
                        assert!((d.norm() - 0.5 * b.thickness).abs() < 1e-8);
                    }
                }
                for tip in [b.start, b.end] {
                    if bands.iter().enumerate().any(|(j, a)| {
                        i != j && [a.start, a.end].iter().any(|p| tip.distance(*p) < 1e-7)
                    }) {
                        continue;
                    }
                    // Only the two jambs may be free. Project back to the
                    // source to check the opening remains clear.
                    let x = tip.x - 480.;
                    let y = tip.y - 360.;
                    assert!((y - x * slope + 224.).abs() < 1.);
                    assert!((85. ..90.).contains(&(x + y * slope).abs()));
                    free += 1;
                }
            }
            assert_eq!(free, 2);
        }
    }
    #[test]
    fn steeper_outline_needs_two_opposed_capped_breaks_and_ignores_the_shelf() {
        for slope in [-0.115, 0.115] {
            let (faces, bands) = observed_shell(slope, true, true, false, true);
            assert_eq!((faces.len(), bands.len()), (12, 6));
            let mut cut_tips = 0;
            for band in bands {
                for tip in [band.start, band.end] {
                    let x = tip.x - 480.;
                    let y = tip.y - 360.;
                    let along = (x + slope * y).abs();
                    let across = (y - slope * x).abs();
                    assert!((across - 224.).abs() < 1.);
                    if along < 360. {
                        assert!((85. ..92.).contains(&along));
                        cut_tips += 1;
                    }
                }
            }
            assert_eq!(cut_tips, 4);
            for (cap, masked, opposite) in [
                (true, false, false),
                (false, false, true),
                (true, true, true),
            ] {
                assert!(
                    observed_shell(slope, cap, true, masked, opposite)
                        .1
                        .is_empty()
                );
            }
        }
    }
    #[test]
    fn continuous_outline_rejects_unsupported_tips_incompatible_skew_and_masks() {
        for (slope, caps, mask) in [
            (0.024, false, false),
            (0.1, true, false),
            (-0.024, true, true),
        ] {
            let (faces, bands) = observed(slope, caps, true, mask);
            assert!(faces.is_empty() && bands.is_empty());
        }
    }
    #[test]
    fn tilted_face_pairs_keep_shelf_and_break_unobserved() {
        for a in [-0.024, 0.024] {
            let b = drawing(a, true);
            assert!(!b.is_empty());
            assert!(
                b.iter()
                    .all(|r| (r.start.y - 360.).abs() > 120. || (r.start.x - 480.).abs() > 340.)
            );
            assert!(
                b.iter()
                    .filter(|r| r.start.y < 180.)
                    .all(|r| r.end.x < 410. || r.start.x > 550.)
            );
        }
    }
    #[test]
    fn tilt_needs_opposing_caps_and_is_limited() {
        assert!(drawing(0.024, false).is_empty());
        assert!(drawing(0.1, true).is_empty());
    }

    #[test]
    fn a_pinched_cap_cannot_sample_beyond_the_page() {
        let p = Pixels {
            width: 40,
            height: 40,
            scale: [1., 1.],
            ink: &[true; 1600],
            luma: &[0; 1600],
            mask: None,
        };
        for vertical in [false, true] {
            let edge = |x, y| Ribbon {
                vertical,
                first: 12,
                edges: vec![[x, x + 1], [y, y + 1]],
            };
            let a = edge(2, 33);
            let b = edge(6, 37);
            let pair = Pair {
                edges: [&a, &b],
                ends: [12, 14],
                width: 14.,
                tilt: 0.02,
            };
            assert!(!pair.capped(0, &p));
            assert!(!pair.capped(1, &p));
        }
    }
}
