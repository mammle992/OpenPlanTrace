//! Sparse double-line drawings can have entirely white wall interiors.
//! Keep these observations separate from measured solid material. A pair
//! must have a perpendicular return and either another return or a capped
//! break with a matching opposite jamb. Never fill the interval between.
use super::{Face, MAX_FACES, Primitive, RasterBand, Shape, residual_hatch::Pixels, support};

#[derive(Clone, Copy)]
struct Pair {
    vertical: bool,
    ends: [f64; 2],
    edges: [f64; 2],
}

impl Pair {
    fn new(a: Face, b: Face, limit: f64, extended: bool) -> Option<Self> {
        let w = (a.coordinate - b.coordinate).abs();
        let lo = a.start.max(b.start);
        let hi = a.end.min(b.end);
        let tolerance = (0.15 * w).max(4.);
        if a.vertical != b.vertical
            || !(8. ..=limit).contains(&w)
            || hi - lo < (if extended { 2. } else { 4. }) * w
            || (a.start - b.start).abs() > tolerance
            || (a.end - b.end).abs() > tolerance
            || a.ink_half_width.max(b.ink_half_width) > 0.12 * w
        {
            return None;
        }
        Some(Self {
            vertical: a.vertical,
            ends: [lo, hi],
            edges: [
                a.coordinate.min(b.coordinate),
                a.coordinate.max(b.coordinate),
            ],
        })
    }

    fn width(&self) -> f64 {
        self.edges[1] - self.edges[0]
    }
    fn center(&self) -> f64 {
        (self.edges[0] + self.edges[1]) * 0.5
    }
    fn similar(&self, b: &Self) -> bool {
        (self.width() - b.width()).abs() <= (self.width() * 0.15).max(2.)
    }

    fn corner(&self, b: &Self, tip: f64) -> bool {
        let tolerance = (self.width() * 0.25).max(3.);
        self.vertical != b.vertical
            && self.similar(b)
            && (tip - b.center()).abs() <= tolerance
            && b.ends
                .iter()
                .any(|&t| (t - self.center()).abs() <= tolerance)
    }

    fn capped(&self, faces: &[Face], tip: f64) -> bool {
        let w = self.width();
        faces.iter().any(|f| {
            f.vertical != self.vertical
                && (f.coordinate - tip).abs() <= (w * 0.12).max(3.)
                && (f.start - self.edges[0]).abs() <= w * 0.15
                && (f.end - self.edges[1]).abs() <= w * 0.15
        })
    }

    fn opposite(&self, b: &Self, end: usize) -> bool {
        let w = self.width();
        let gap = if end == 0 {
            self.ends[0] - b.ends[1]
        } else {
            b.ends[0] - self.ends[1]
        };
        self.vertical == b.vertical
            && self.similar(b)
            && (self.center() - b.center()).abs() <= (w * 0.15).max(2.)
            && (2. * w..=20. * w).contains(&gap)
    }

    /// The pen at a hinge can continue directly into the leaf. Require a
    /// single-sided extension, coverage of the full cut and a free outer
    /// endpoint. A through-line (e.g. a grid) cannot serve as a cap.
    fn leaf_cap(&self, f: Face, tip: f64) -> bool {
        let w = self.width();
        if f.vertical == self.vertical
            || (f.coordinate - tip).abs() > (w * 0.12).max(3.)
            || f.ink_half_width > 0.12 * w
        {
            return false;
        }
        let a = self.edges[0] - f.start;
        let b = f.end - self.edges[1];
        a.min(b).abs() <= w * 0.15 && (0.15 * w..=18. * w).contains(&a.max(b))
    }

    fn supported(&self, pairs: &[Self], faces: &[Face], extended: bool) -> bool {
        let cap = |q: &Self, tip: f64| {
            q.capped(faces, tip) || (extended && faces.iter().any(|&f| q.leaf_cap(f, tip)))
        };
        let corners = self
            .ends
            .map(|tip| pairs.iter().any(|p| self.corner(p, tip)));
        corners.contains(&true)
            && (0..2).all(|i| {
                corners[i]
                    || (cap(self, self.ends[i])
                        && pairs
                            .iter()
                            .any(|p| self.opposite(p, i) && cap(p, p.ends[1 - i])))
            })
    }

    fn measure(&self, p: &Pixels<'_>, budget: &mut usize) -> Option<RasterBand> {
        let v = self.vertical;
        let w = self.width();
        // Exclude pen tails at open tips and corner overlaps from the
        // observation. Endpoint tolerances cannot add source material.
        let inset = (0.10 * w).ceil();
        let [lo, hi] = [
            (self.ends[0] + inset).ceil() as usize,
            (self.ends[1] - inset).floor() as usize,
        ];
        let [a, b] = self.edges.map(|x| x.floor() as usize);
        let border = (w * 0.20).ceil() as usize;
        let (along, across) = if v {
            (p.height, p.width)
        } else {
            (p.width, p.height)
        };
        if a < 2 || b + 2 >= across || hi > along || lo >= hi || a + 2 * border >= b {
            return None;
        }
        *budget = budget.checked_sub((hi - lo) * (b - a + 6))?;
        let bounds = if v {
            [a - 2, lo, b + 3, hi]
        } else {
            [lo, a - 2, hi, b + 3]
        };
        if p.mask
            .is_some_and(|m| !support::supported_box(m, p.width, bounds))
        {
            return None;
        }
        let coverage = [a, b].map(|u| {
            (lo..hi)
                .filter(|&t| (u - 1..=u + 1).any(|s| p.ink[p.index(v, t, s)]))
                .count() as f64
                / (hi - lo) as f64
        });
        if coverage.iter().any(|&x| x < 0.97) {
            return None;
        }
        let mut dark = 0usize;
        let mut total = 0usize;
        for t in lo..hi {
            for s in a + border..b - border {
                let idx = p.index(v, t, s);
                dark += usize::from(p.ink[idx]);
                total += p.luma[idx] as usize;
            }
        }
        let count = ((hi - lo) * (b - a - 2 * border)) as f64;
        let dark_fraction = dark as f64 / count;
        let mean_luma = total as f64 / count;
        if dark_fraction > 0.035 || mean_luma < 235. {
            return None;
        }
        Some(RasterBand {
            hatch: None,
            face_source_ids: Default::default(),
            start: p.point(v, lo as f64, self.center()),
            end: p.point(v, hi as f64, self.center()),
            thickness: w * p.scale[(!v) as usize],
            width_pixels: w,
            dark_fraction,
            mean_luma,
            boundary_coverage: coverage,
        })
    }
}

pub(super) fn collect(
    p: &Pixels<'_>,
    faces: &[Face],
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
    pure_raster: bool,
) {
    if !bands.is_empty() || !(10..=100).contains(&faces.len()) {
        return;
    }
    let mut trial = vec![];
    let recover_grid = pure_raster && p.mask.is_none();
    collect_pairs(p, faces, primitives, &mut trial, false, recover_grid);
    if trial.is_empty() && p.ink.len() <= 9_000_000 {
        // Only keep an alternative survey when another independent break
        // has two continuous rails. Never replace an existing observation.
        let mut extra = vec![];
        collect_pairs(p, faces, &mut extra, &mut trial, true, recover_grid);
        // The mixed image is already composited with unsupported pixels
        // excluded. The rail sampler requires complete coverage, so first
        // prove it over the full footprint including the intervening air.
        let probe = Pixels { mask: None, ..*p };
        if trial.len() < 6
            || extra.len() + primitives.len() > MAX_FACES
            || (p.mask.is_some()
                && (pure_raster || !support::survey_supported(p.mask, p.width, p.scale, &trial)))
            || super::framing::framed(&probe, &trial).is_none()
        {
            return;
        }
        for (pair, band) in extra.chunks_exact_mut(2).zip(&mut trial) {
            for (face, id) in pair.iter_mut().zip(&mut band.face_source_ids) {
                *id = format!("raster:trace:outline:{}", primitives.len() + 1);
                face.id.clone_from(id);
                primitives.push(face.clone());
            }
        }
    }
    *bands = trial;
}

/// With nearest-neighbor magnification by an odd number of pixels per two
/// samples, even sample boundaries are exact. Odd boundaries can round in
/// either direction. Require actual adjacent sample transitions on both axes,
/// including both cell widths. A repeated stroke width alone proves nothing.
fn repeated_samples(p: &Pixels<'_>, period: usize, vertical: bool) -> bool {
    let (along, across) = if vertical {
        (p.height, p.width)
    } else {
        (p.width, p.height)
    };
    if !across.is_multiple_of(period) {
        return false;
    }
    let half = period / 2;
    let mut cells = vec![0u8; across / period];
    for t in (0..along).step_by(along.div_ceil(128)) {
        let mut last = 0;
        for x in 1..across {
            if p.luma[p.index(vertical, t, x)] == p.luma[p.index(vertical, t, x - 1)] {
                continue;
            }
            let r = x % period;
            if r != 0 && r != half && r != half + 1 {
                return false;
            }
            if last > 0 {
                let distance = x - last;
                if distance < half {
                    return false;
                }
                if distance <= half + 1 {
                    cells[last / period] |= 1 << (distance - half);
                }
            }
            last = x;
        }
    }
    [1, 2]
        .into_iter()
        .all(|bit| cells.iter().filter(|&&v| v & bit != 0).count() >= 8)
}

/// Only correct a coherent half-render-pixel bias on two-sample pens.
/// Never lengthen a span into a cut, change wall thickness or alter raw faces.
fn outline_shifts(
    p: &Pixels<'_>,
    faces: &[Face],
    pairs: &[(Pair, RasterBand)],
) -> Option<[f64; 2]> {
    let mut common = None;
    let mut shifts = [None; 2];
    for (q, _) in pairs {
        for edge in q.edges {
            let f = faces.iter().find(|f| {
                f.vertical == q.vertical
                    && f.coordinate == edge
                    && f.start <= q.ends[0]
                    && f.end >= q.ends[1]
            })?;
            let period = (2. * f.ink_half_width) as usize;
            if period < 5 || period.is_multiple_of(2) || common.is_some_and(|k| k != period) {
                return None;
            }
            let step = period as f64;
            let shift = (edge / step).round() * step - edge;
            let axis = &mut shifts[q.vertical as usize];
            if shift.abs() != 0.5 || axis.is_some_and(|s| s != shift) {
                return None;
            }
            *axis = Some(shift);
            common = Some(period);
        }
    }
    let period = common?;
    (repeated_samples(p, period, true) && repeated_samples(p, period, false))
        .then_some([shifts[0]?, shifts[1]?])
}

fn collect_pairs(
    p: &Pixels<'_>,
    faces: &[Face],
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
    extended: bool,
    recover_grid: bool,
) {
    let limit = p.width.min(p.height) as f64 * 0.065;
    let mut candidates = vec![];
    let mut budget = 8_000_000;
    for (i, &a) in faces.iter().enumerate() {
        for &b in &faces[i + 1..] {
            if let Some(pair) = Pair::new(a, b, limit, extended) {
                if candidates.len() >= 64 {
                    return;
                }
                candidates.push(pair);
            }
        }
    }
    let mut measured = vec![];
    for q in &candidates {
        if q.supported(&candidates, faces, extended) {
            if let Some(b) = q.measure(p, &mut budget) {
                measured.push((*q, b));
            }
        }
    }
    // A rejected or masked pair cannot support a neighboring observation.
    while measured.len() >= 5 {
        let pairs: Vec<_> = measured.iter().map(|(q, _)| *q).collect();
        measured.retain(|(q, _)| q.supported(&pairs, faces, extended));
        if measured.len() == pairs.len() {
            break;
        }
    }
    if measured.len() < 5
        || primitives.len() + measured.len() * 2 > MAX_FACES
        || ![true, false]
            .iter()
            .all(|v| measured.iter().filter(|(q, _)| &q.vertical == v).count() >= 2)
        || !measured
            .iter()
            .any(|(q, _)| measured.iter().any(|(r, _)| q.opposite(r, 1)))
    {
        return;
    }
    for (i, (q, _)) in measured.iter().enumerate() {
        if measured[i + 1..].iter().any(|(r, _)| {
            q.vertical == r.vertical
                && q.ends[0] < r.ends[1]
                && r.ends[0] < q.ends[1]
                && q.edges[0] <= r.edges[1]
                && r.edges[0] <= q.edges[1]
        }) {
            return;
        }
    }
    let shifts = if recover_grid {
        outline_shifts(p, faces, &measured)
    } else {
        None
    };
    for (mut q, mut b) in measured {
        let v = q.vertical;
        let t = |a: super::Point| {
            if v {
                a.y / p.scale[1]
            } else {
                a.x / p.scale[0]
            }
        };
        if let Some(shifts) = shifts {
            q.edges = q.edges.map(|s| s + shifts[v as usize]);
            b.start = p.point(v, t(b.start), q.center());
            b.end = p.point(v, t(b.end), q.center());
        }
        b.face_source_ids = q.edges.map(|s| {
            let id = format!("raster:trace:outline:{}", primitives.len() + 1);
            primitives.push(Primitive {
                id: id.clone(),
                layer: None,
                stroke_width: None,
                layer_category_override: None,
                shape: Shape::Line {
                    start: p.point(v, t(b.start), s),
                    end: p.point(v, t(b.end), s),
                },
            });
            id
        });
        bands.push(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_two_sample_pen_centers_only_with_independent_grid_evidence() {
        // A paired outline with a capped break, rendered at 2.5x or 3.5x.
        // Opposite tie directions on the two axes are both legitimate.
        for period in [5usize, 7] {
            let (width, height) = (140 * period, 110 * period);
            let mut luma = vec![255; width * height];
            let mut faces = vec![];
            let mut rail = |vertical: bool, at: usize, lo: usize, hi: usize| {
                let first = at * period - period / 2 - usize::from(vertical);
                for t in lo * period..hi * period {
                    for u in first..first + period {
                        luma[if vertical {
                            t * width + u
                        } else {
                            u * width + t
                        }] = 64;
                    }
                }
                faces.push(Face {
                    vertical,
                    start: (lo * period) as f64,
                    end: (hi * period) as f64,
                    coordinate: first as f64 + period as f64 / 2.,
                    ink_half_width: period as f64 / 2.,
                });
            };
            for offset in [0, 6] {
                rail(false, 12 + offset, 16, 49);
                rail(false, 12 + offset, 81, 124);
                rail(false, 92 + offset, 16, 124);
                rail(true, 13 + offset, 15, 95);
                rail(true, 121 + offset, 15, 95);
            }
            rail(true, 49, 12, 18);
            rail(true, 81, 12, 18);
            let ink: Vec<_> = luma.iter().map(|&v| v < 174).collect();
            let scan = |luma: &[u8], faces: &[Face], pure_raster| {
                let p = Pixels {
                    width,
                    height,
                    ink: &ink,
                    luma,
                    scale: [1., 1.],
                    mask: None,
                };
                let (mut bands, mut lines) = (vec![], vec![]);
                collect(&p, faces, &mut lines, &mut bands, pure_raster);
                assert_eq!(bands.len(), 5);
                assert_eq!(lines.len(), 10);
                for (b, rails) in bands.iter().zip(lines.chunks_exact(2)) {
                    for (i, line) in rails.iter().enumerate() {
                        let Shape::Line { start, end } = &line.shape else {
                            panic!()
                        };
                        let d = (i as f64 - 0.5) * b.thickness;
                        let (x, y) = if b.start.x == b.end.x {
                            (d, 0.)
                        } else {
                            (0., d)
                        };
                        assert_eq!((start.x, start.y), (b.start.x + x, b.start.y + y));
                        assert_eq!((end.x, end.y), (b.end.x + x, b.end.y + y));
                    }
                }
                bands
            };
            let raw = scan(&luma, &faces, true);
            let step = period as f64;
            assert_eq!(raw[0].start.y, 15. * step + 0.5);
            assert_eq!(raw[3].start.x, 16. * step - 0.5);
            // Repeated source samples outside the walls. Distinct tones within
            // each period make both cell widths independently observable.
            for y in 0..10 * period {
                for x in 0..10 * period {
                    let a = u8::from(x % period >= period / 2);
                    let b = u8::from(y % period > period / 2);
                    luma[y * width + x] = 200 + 10 * a + 20 * b;
                }
            }
            let corrected = scan(&luma, &faces, true);
            for (a, b) in corrected.iter().zip(&raw) {
                let (x, y) = if b.start.x == b.end.x {
                    (0.5, 0.)
                } else {
                    (0., -0.5)
                };
                assert_eq!(a.thickness, b.thickness);
                assert_eq!((a.start.x, a.start.y), (b.start.x + x, b.start.y + y));
                assert_eq!((a.end.x, a.end.y), (b.end.x + x, b.end.y + y));
            }
            assert_eq!(scan(&luma, &faces, false)[0].start.y, raw[0].start.y);
            let mut ambiguous = faces.clone();
            ambiguous[0].coordinate -= 1.;
            assert_eq!(scan(&luma, &ambiguous, true)[3].start.x, raw[3].start.x);
            luma[1] = 255;
            assert_eq!(scan(&luma, &faces, true)[0].start.y, raw[0].start.y);
        }
    }

    #[test]
    fn hinge_cap_must_span_the_cut_and_stop_on_one_face() {
        let wall = Pair {
            vertical: false,
            ends: [30., 160.],
            edges: [40., 60.],
        };
        let leaf = Face {
            vertical: true,
            coordinate: 160.,
            start: 40.,
            end: 140.,
            ink_half_width: 1.,
        };
        assert!(wall.leaf_cap(leaf, 160.));
        assert!(wall.leaf_cap(
            Face {
                start: 5.,
                end: 60.,
                ..leaf
            },
            160.
        ));
        for f in [
            Face { start: 25., ..leaf },
            Face { start: 51., ..leaf },
            Face {
                coordinate: 166.,
                ..leaf
            },
            Face {
                vertical: false,
                ..leaf
            },
        ] {
            assert!(!wall.leaf_cap(f, 160.));
        }
    }

    fn drawing(capped: bool, masked: bool) -> Vec<RasterBand> {
        let (width, height) = (460, 320);
        let mut faces = vec![];
        let mut ink = vec![false; width * height];
        let mut add = |vertical: bool, at: usize, lo: usize, hi: usize| {
            for t in lo..hi {
                ink[if vertical {
                    t * width + at
                } else {
                    at * width + t
                }] = true;
            }
            faces.push(Face {
                vertical,
                coordinate: at as f64,
                start: lo as f64,
                end: hi as f64,
                ink_half_width: 0.5,
            });
        };
        for k in [0, 12] {
            add(false, 44 + k, 54, 198);
            add(false, 44 + k, 274, 404);
            add(false, 254 + k, 54, 404);
            add(true, 48 + k, 50, 260);
            add(true, 398 + k, 50, 260);
            // An equally thick shelf with two square ends inside the plan.
            add(false, 149 + k, 106, 241);
        }
        add(true, 106, 149, 161);
        add(true, 241, 149, 161);
        add(true, 198, 44, 56);
        if capped {
            add(true, 274, 44, 56);
        }
        let mut mask = vec![true; width * height];
        if masked {
            mask[50 * width + 302] = false;
        }
        let luma = ink
            .iter()
            .map(|&v| if v { 0 } else { 255 })
            .collect::<Vec<_>>();
        let p = Pixels {
            width,
            height,
            luma: &luma,
            ink: &ink,
            scale: [1., 1.],
            mask: Some(&mask),
        };
        let mut bands = vec![];
        collect(&p, &faces, &mut vec![], &mut bands, true);
        bands
    }

    #[test]
    fn paired_rails_leave_the_capped_break_and_shelf_clear() {
        let bands = drawing(true, false);
        assert_eq!(bands.len(), 5);
        assert!(bands.iter().all(|b| {
            b.start.y != 155.
                && b.end.y != 155.
                && b.face_source_ids
                    .iter()
                    .all(|s| s.starts_with("raster:trace:outline:"))
                && (b.start.y != 50. || b.end.y != 50. || b.end.x < 198. || b.start.x > 274.)
        }));
    }

    #[test]
    fn missing_cap_or_unknown_pixel_cannot_confirm_an_outline() {
        assert!(drawing(false, false).is_empty());
        assert!(drawing(true, true).is_empty());
    }
}
