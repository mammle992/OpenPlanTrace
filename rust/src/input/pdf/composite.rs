//! Keep the native polygons of layered wall bands. A transparent tint can
//! change their colour without erasing them. All other visibility inventories
//! retain their original conservative treatment of translucent paint.
use super::{
    Graphics, Point, Rect, Subpath, convex_paint_bounds,
    visibility::{self, NativeInk, VisibleFills},
};
use std::cell::Cell;

const MAX_NEUTRAL_STRIPS: usize = 4096;

fn neutral(ink: Option<NativeInk>) -> Option<f64> {
    match ink? {
        NativeInk::Gray([x]) => Some(f64::from_bits(x)),
        NativeInk::Rgb([r, g, b]) if r == g && g == b => Some(f64::from_bits(r)),
        NativeInk::Cmyk([0, 0, 0, k]) => Some(1. - f64::from_bits(k)),
        _ => None,
    }
}

/// A CAD exporter can round the two sides of one internal seam separately.
/// Only accept adjacent convex plies of the same opaque ink on the same
/// layer. Both faces must follow the seam, with the interiors on opposite
/// sides. A crossing, overprint or nested shape is still an occluder.
fn matching_seam(a: &[Point], b: &[Point]) -> bool {
    if a.len() != 4 || b.len() != 4 {
        return false;
    }
    for i in 0..4 {
        let p = a[i];
        let edge = a[(i + 1) % 4] - p;
        let len = edge.norm();
        if len <= 0. {
            continue;
        }
        let axis = edge.unit();
        let h = |v: Point| axis.cross(v - p);
        let [c, d] = [h(a[(i + 2) % 4]), h(a[(i + 3) % 4])];
        if c * d <= 0. {
            continue;
        }
        for j in 0..4 {
            let [x, y] = [b[j], b[(j + 1) % 4]];
            let [u, v] = [h(b[(j + 2) % 4]), h(b[(j + 3) % 4])];
            if u * c >= 0. || v * c >= 0. {
                continue;
            }
            let thin = c.abs().min(d.abs()).min(u.abs()).min(v.abs());
            let epsilon = (0.003 * thin).min(0.01);
            if h(x).abs().max(h(y).abs()) > epsilon || axis.cross((y - x).unit()).abs() > 0.0002 {
                continue;
            }
            let [s, t] = [(x - p).dot(axis), (y - p).dot(axis)];
            if s.min(t).max(0.) + 0.75 * len.min(x.distance(y)) <= s.max(t).min(len)
                && len >= 2. * thin
                && x.distance(y) > 0.5 * thin
            {
                return true;
            }
        }
    }
    false
}

struct Film {
    id: String,
    ring: Vec<Point>,
    ink: Option<NativeInk>,
    layer: Option<String>,
    // Charge even bounding-box hits. Two 30% overlays leave at least 49%
    // of the underlying colour contribution. Never skip an arbitrary stack.
    veils: Cell<u8>,
}

pub(super) struct Tracker {
    bands: VisibleFills<Film>,
    count: usize,
    unlayered: bool,
}
impl Tracker {
    pub(super) fn new(page: Rect) -> Self {
        Self {
            bands: VisibleFills::new(page),
            count: 0,
            unlayered: false,
        }
    }
    pub(super) fn strips(page: Rect) -> Self {
        Self {
            unlayered: true,
            ..Self::new(page)
        }
    }
    pub(super) fn unknown(&mut self, r: Option<Rect>) {
        self.bands.unknown(r)
    }
    pub(super) fn paint(
        &mut self,
        paths: &[Subpath],
        g: &Graphics,
        fill: bool,
        stroke: bool,
        even_odd: bool,
        layer: Option<&str>,
    ) {
        if self.count == 0 {
            return;
        }
        // The stock profile permits OPM without overprinting. The
        // general material profile remains independently conservative.
        let safe = if self.unlayered {
            g.stock_state_safe
        } else {
            g.material_state_safe
        };
        let unsafe_ink = g.masked || !safe || !g.pen_state_safe;
        if fill && (unsafe_ink || g.fill_alpha > 0.) {
            let tint = !stroke
                && !unsafe_ink
                && g.solid_fill_safe
                && g.default_rendering_intent
                && g.fill_alpha <= 0.3
                && g.fill_device.is_some()
                && neutral(g.fill_ink).is_some_and(|y| y >= 0.7);
            let convex = if let [path] = paths
                && path.ps.len() <= 10
                && convex_paint_bounds(path).is_some()
            {
                Some(ring(path))
            } else {
                None
            };
            self.bands.paint_clipped(paths, g, even_odd, |band| {
                if let Some(poly) = convex
                    && !visibility::convex_overlap(&band.ring, poly)
                {
                    return false;
                }
                if !stroke
                    && let Some(poly) = convex
                    && layer.is_some()
                    && band.layer.as_deref() == layer
                    && band.ink == g.opaque_native_ink()
                    && matching_seam(&band.ring, poly)
                {
                    return false;
                }
                if !self.unlayered && tint && band.veils.get() < 2 {
                    band.veils.set(band.veils.get() + 1);
                    return false;
                }
                true
            });
        }
        if stroke && (unsafe_ink || g.stroke_alpha > 0. && g.white_pen) {
            self.bands.white_stroke(paths, g);
        }
    }

    pub(super) fn neutral_strip(&mut self, id: &str, sub: &Subpath, g: &Graphics) {
        // Only an opaque middle gray at a single convex, uncurved
        // quadrilateral can witness two later independent face strokes.
        if self.count > MAX_NEUTRAL_STRIPS
            || sub.curves != 0
            || g.finish_clip_unsafe
            || ring(sub).len() != 4
            || !g.stock_state_safe
            || !g.pen_state_safe
            || !g.solid_fill_safe
            || g.masked
            || g.fill_alpha != 1.
            || g.fill_device.is_none()
            || !g.default_rendering_intent
            || !g.fill
            || !neutral(g.fill_ink).is_some_and(|v| (0.35..=0.90).contains(&v))
        {
            return;
        }
        if let Some(bounds) = convex_paint_bounds(sub) {
            self.count += 1;
            self.bands.add(
                Film {
                    id: id.to_owned(),
                    ink: g.fill_ink,
                    layer: None,
                    ring: ring(sub).to_vec(),
                    veils: Cell::new(0),
                },
                bounds,
            );
        }
    }
    pub(super) fn finish_strips(self) -> Vec<String> {
        // Bound all candidates, but require three strips still visible after
        // later paint. Fewer cannot support a valid strip inventory.
        if self.count > MAX_NEUTRAL_STRIPS {
            return Vec::new();
        }
        let visible = self.bands.into_sorted_ids(|film| film.id);
        if visible.len() < 3 {
            Vec::new()
        } else {
            visible
        }
    }

    pub(super) fn observe(&mut self, id: &str, sub: &Subpath, g: &Graphics, layer: Option<&str>) {
        if self.count > 16384
            || !(4..=10).contains(&sub.ps.len())
            || !neutral(g.opaque_native_ink()).is_some_and(|y| (0.12..=0.8).contains(&y))
        {
            return;
        }
        if let Some(bounds) = convex_paint_bounds(sub)
            && ring(sub).len() >= 4
        {
            self.count += 1;
            self.bands.add(
                Film {
                    id: id.to_owned(),
                    ink: g.opaque_native_ink(),
                    layer: layer
                        .filter(|l| !l.is_empty() && l.len() <= 256)
                        .map(str::to_owned),
                    ring: ring(sub).to_vec(),
                    veils: Cell::new(0),
                },
                bounds,
            );
        }
    }
    pub(super) fn finish(self) -> Vec<String> {
        if self.count > 16384 {
            return vec![];
        }
        self.bands.into_sorted_ids(|film| film.id)
    }
}
fn ring(path: &Subpath) -> &[Point] {
    let ps = &path.ps;
    if ps.len() > 1 && ps.first() == ps.last() {
        &ps[..ps.len() - 1]
    } else {
        ps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Mat;

    #[test]
    fn rounded_edge_is_distinct_from_overpaint_or_crossing() {
        let rect = |y: f64, depth: f64| {
            [
                Point::new(1., y),
                Point::new(12., y),
                Point::new(12., y + depth),
                Point::new(1., y + depth),
            ]
        };
        let a = rect(0., 1.);
        assert!(matching_seam(&a, &rect(0.999, 2.)));
        assert!(!matching_seam(&a, &rect(0.96, 2.)));
        assert!(!matching_seam(&a, &a));
        assert!(!matching_seam(&a, &rect(0.25, 0.5)));
    }

    #[test]
    fn rounded_joint_requires_same_opaque_ink_and_named_layer() {
        let page = Rect {
            l: 0.,
            t: 0.,
            r: 100.,
            b: 100.,
        };
        let face = |x: f64| Subpath {
            ps: vec![
                Point::new(x, 10.),
                Point::new(x + 5., 10.),
                Point::new(x + 5., 90.),
                Point::new(x, 90.),
            ],
            closed: true,
            ..Default::default()
        };
        for (layer, gray, ok) in [
            (Some("wall"), 0.5_f64, true),
            (None, 0.5, false),
            (Some("fixtures"), 0.5, false),
            (Some("wall"), 0.4, false),
        ] {
            let mut tracker = Tracker::new(page);
            let mut g = Graphics::new(Mat::ID, page);
            g.fill_ink = Some(NativeInk::Gray([0.5_f64.to_bits()]));
            tracker.observe("first", &face(20.), &g, Some("wall"));
            g.fill_ink = Some(NativeInk::Gray([gray.to_bits()]));
            tracker.paint(&[face(24.995)], &g, true, false, false, layer);
            assert_eq!(!tracker.finish().is_empty(), ok, "{layer:?} {gray}");
        }
    }

    fn strip(y: f64) -> Subpath {
        Subpath {
            ps: vec![
                Point::new(5., y),
                Point::new(80., y),
                Point::new(80., y + 3.),
                Point::new(5., y + 3.),
            ],
            closed: true,
            ..Default::default()
        }
    }

    #[test]
    fn layerless_gray_needs_safe_stock_and_surviving_ink() {
        let page = Rect {
            l: 0.,
            t: 0.,
            r: 100.,
            b: 100.,
        };
        for (stock, masked, covered, expected) in [
            (true, false, 0, vec!["0", "1", "2", "3"]),
            (false, false, 0, vec![]),
            (true, true, 0, vec![]),
            (true, false, 1, vec!["1", "2", "3"]),
            (true, false, 2, vec![]),
            (true, false, 3, vec![]),
            (true, false, 4, vec![]),
        ] {
            let mut t = Tracker::strips(page);
            let mut g = Graphics::new(Mat::ID, page);
            g.material_state_safe = false;
            g.stock_state_safe = stock;
            g.masked = masked;
            g.fill_ink = Some(NativeInk::Gray([0.875_f64.to_bits()]));
            let rows = [10., 20., 30., 40.];
            for (i, y) in rows.into_iter().enumerate() {
                t.neutral_strip(&i.to_string(), &strip(y), &g);
            }
            g.fill_ink = Some(NativeInk::Gray([1.0_f64.to_bits()]));
            for y in rows.into_iter().take(covered) {
                t.paint(&[strip(y)], &g, true, false, false, None);
            }
            assert_eq!(t.finish_strips(), expected);
        }
    }

    #[test]
    fn neutral_strip_cap_applies_before_occlusion() {
        let page = Rect {
            l: 0.,
            t: 0.,
            r: 100.,
            b: 20_000.,
        };
        for (count, expected) in [(4096, 4096), (4097, 0)] {
            let mut t = Tracker::strips(page);
            let mut g = Graphics::new(Mat::ID, page);
            g.fill_ink = Some(NativeInk::Gray([0.5_f64.to_bits()]));
            for i in 0..count {
                t.neutral_strip(&i.to_string(), &strip(1. + 4. * f64::from(i)), &g);
            }
            if count > 4096 {
                // Erasing one brings the visible count back within the limit.
                g.fill_ink = Some(NativeInk::Gray([1.0_f64.to_bits()]));
                t.paint(&[strip(1.)], &g, true, false, false, None);
            }
            assert_eq!(t.finish_strips().len(), expected);
        }
    }

    fn survives(alpha: f64, n: usize, masked: bool) -> bool {
        let page = Rect {
            l: 0.,
            t: 0.,
            r: 100.,
            b: 100.,
        };
        let mut tracker = Tracker::new(page);
        let mut g = Graphics::new(Mat::ID, page);
        g.fill_ink = Some(NativeInk::Gray([0.5f64.to_bits()]));
        let path = Subpath {
            ps: vec![
                Point::new(20., 10.),
                Point::new(25., 10.),
                Point::new(25., 90.),
                Point::new(20., 89.),
            ],
            closed: true,
            ..Default::default()
        };
        tracker.observe("stock", &path, &g, None);
        g.fill_ink = Some(NativeInk::Gray([0.85f64.to_bits()]));
        g.fill_alpha = alpha;
        g.masked = masked;
        for _ in 0..n {
            tracker.paint(std::slice::from_ref(&path), &g, true, false, false, None);
        }
        !tracker.finish().is_empty()
    }
    #[test]
    fn only_bounded_translucent_tints_leave_band_evidence() {
        assert!(survives(0.25, 2, false));
        assert!(!survives(0.25, 3, false));
        assert!(!survives(0.25, 1, true));
        assert!(!survives(1., 1, false));
        assert!(!survives(0.45, 1, false));
    }
}
