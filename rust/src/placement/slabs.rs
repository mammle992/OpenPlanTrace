//! Inscribed sections of one closed, filled PDF path. This is only a
//! geometric decomposition. Paint visibility and wall selection are separate.
use crate::model::Point;

const MAX_POINTS: usize = 96;
const MAX_SECTIONS: usize = 96;
const MIN_WIDTH: f64 = 1e-5;

#[derive(Clone, Copy)]
struct Band {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Band {
    fn width(self) -> f64 {
        self.right - self.left
    }
    fn height(self) -> f64 {
        self.bottom - self.top
    }
    fn transpose(self) -> Self {
        Self {
            left: self.top,
            right: self.bottom,
            top: self.left,
            bottom: self.right,
        }
    }
    fn corners(self) -> [Point; 4] {
        [
            Point::new(self.left, self.top),
            Point::new(self.right, self.top),
            Point::new(self.right, self.bottom),
            Point::new(self.left, self.bottom),
        ]
    }
    fn overlaps(self, b: Self) -> bool {
        self.left < b.right && self.right > b.left && self.top < b.bottom && self.bottom > b.top
    }
    fn join(&mut self, s: Self) -> bool {
        let tol = 0.003 * self.height().min(s.height());
        if self.right != s.left
            || (self.top - s.top).abs().max((self.bottom - s.bottom).abs()) > tol
        {
            return false;
        }
        // A barely sloping stroke may be shared by several slabs. Use
        // their common interior, never the average or an outer envelope.
        self.right = s.right;
        self.top = self.top.max(s.top);
        self.bottom = self.bottom.min(s.bottom);
        true
    }
}

fn edges(p: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    p.iter().copied().zip(p.iter().copied().cycle().skip(1))
}

fn simple(p: &[Point]) -> bool {
    let n = p.len();
    for (i, (a, b)) in edges(p).enumerate() {
        let v = b - a;
        let (short, long) = (v.x.abs().min(v.y.abs()), v.x.abs().max(v.y.abs()));
        // Allow drafting noise along a face. A diagonal end cut on a
        // quadrilateral is clipped by the same two-sided sweep.
        if long < 1e-8 || (short > 0.02 * long && !(n == 4 && short >= 0.75 * long)) {
            return false;
        }
        let w = p[(i + 2) % n] - b;
        if v.cross(w) == 0. && v.dot(w) < 0. {
            return false;
        }
        for (j, (c, d)) in edges(p).enumerate().skip(i + 2) {
            if (i == 0 && j == n - 1)
                || a.x.max(b.x) < c.x.min(d.x)
                || c.x.max(d.x) < a.x.min(b.x)
                || a.y.max(b.y) < c.y.min(d.y)
                || c.y.max(d.y) < a.y.min(b.y)
            {
                continue;
            }
            // Reject both crossings and nonadjacent contacts. Parity of a
            // self-intersecting contour need not match PDF nonzero fill.
            let same_side = |x: f64, y: f64| x > 0. && y > 0. || x < 0. && y < 0.;
            if !same_side(v.cross(c - a), v.cross(d - a))
                && !same_side((d - c).cross(a - c), (d - c).cross(b - c))
            {
                return false;
            }
        }
    }
    true
}

fn sweep(p: &[Point], transpose: bool, out: &mut Vec<Band>) -> Option<()> {
    let mut stations = p.iter().map(|q| q.x).collect::<Vec<_>>();
    stations.sort_unstable_by(f64::total_cmp);
    stations.dedup();
    let mut marks = Vec::with_capacity(p.len());
    let mut active: Vec<Band> = Vec::with_capacity(p.len() / 2);
    let mut next = Vec::with_capacity(p.len() / 2);
    let mut finish = |b: Band| {
        if b.height() >= MIN_WIDTH && b.width() >= 2. * b.height() {
            if out.len() == MAX_SECTIONS {
                return None;
            }
            out.push(if transpose { b.transpose() } else { b });
        }
        Some(())
    };
    for endpoints in stations.windows(2) {
        let (l, r) = (endpoints[0], endpoints[1]);
        marks.clear();
        for (mut a, mut b) in edges(p) {
            if a.x > b.x {
                std::mem::swap(&mut a, &mut b)
            }
            if a.x > l || b.x < r {
                continue;
            }
            let height = |x| {
                if x == a.x {
                    a.y
                } else if x == b.x {
                    b.y
                } else {
                    a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x))
                }
            };
            let (u, v) = (height(l), height(r));
            marks.push((u, v));
        }
        if !marks.len().is_multiple_of(2) {
            return None;
        }
        marks.sort_unstable_by(|(a, b), (c, d)| (a + b).total_cmp(&(c + d)));
        // Between consecutive vertex stations each boundary is linear.
        // Its two endpoint extrema bound the full open interval, even
        // when a face is tilted or a mitre tapers to zero at one end.
        for pair in marks.chunks_exact(2) {
            let (a, b) = pair[0];
            let (c, d) = pair[1];
            let s = Band {
                left: l,
                right: r,
                top: a.max(b),
                bottom: c.min(d),
            };
            if s.height() < MIN_WIDTH {
                continue;
            }
            if let Some(i) = active.iter_mut().position(|q| q.join(s)) {
                next.push(active.swap_remove(i));
            } else {
                next.push(s);
            }
        }
        for b in active.drain(..) {
            finish(b)?;
        }
        std::mem::swap(&mut active, &mut next);
    }
    for b in active {
        finish(b)?;
    }
    Some(())
}

/// Return non-overlapping clockwise boxes starting at the top left.
/// A path beyond the point or section budget contributes no partial result.
pub(crate) fn inscribed(points: &[Point]) -> Vec<[Point; 4]> {
    if !(4..=MAX_POINTS + 1).contains(&points.len())
        || points
            .iter()
            .any(|p| !p.finite() || p.x.abs().max(p.y.abs()) > 1e9)
    {
        return vec![];
    }
    let mut pts = points.to_vec();
    pts.dedup();
    if pts.first() == pts.last() {
        pts.pop();
    }
    if !(4..=MAX_POINTS).contains(&pts.len()) || !simple(&pts) {
        return vec![];
    }
    let mut runs = Vec::new();
    if sweep(&pts, false, &mut runs).is_none() {
        return vec![];
    }
    for v in &mut pts {
        std::mem::swap(&mut v.x, &mut v.y);
    }
    if sweep(&pts, true, &mut runs).is_none() {
        return vec![];
    }
    let area = |r: &Band| r.width() * r.height();
    runs.sort_unstable_by(|a, b| {
        area(b)
            .total_cmp(&area(a))
            .then_with(|| a.top.total_cmp(&b.top))
            .then_with(|| a.left.total_cmp(&b.left))
            .then_with(|| a.bottom.total_cmp(&b.bottom))
    });
    let mut selected = Vec::new();
    for r in runs {
        if !selected.iter().any(|&b| r.overlaps(b)) {
            selected.push(r);
        }
    }
    selected.into_iter().map(Band::corners).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poly(coords: &[(f64, f64)]) -> Vec<Point> {
        coords.iter().map(|&(x, y)| Point::new(x, y)).collect()
    }
    fn rect(x: f64, y: f64, w: f64, h: f64) -> [Point; 4] {
        Band {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
        .corners()
    }
    #[test]
    fn repeated_vertices_collinear_edges_and_path_order_do_not_change_solid() {
        let mut path = poly(&[
            (4., 6.),
            (24., 6.),
            (24., 9.),
            (24., 12.),
            (24., 12.),
            (4., 12.),
            (4., 6.),
        ]);
        for _ in 0..2 {
            assert_eq!(inscribed(&path), [rect(4., 6., 20., 6.)]);
            path.reverse();
        }
        assert_eq!(inscribed(&rect(0., 2., 3., 6.)), [rect(0., 2., 3., 6.)]);
        assert!(inscribed(&rect(0., 0., 1., 1.)).is_empty());
    }
    #[test]
    fn concave_returns_never_bridge_the_open_bay() {
        // A U with a side branch. All returned footprints must remain
        // on one of the four finite strokes under rotation and reflection.
        let src = poly(&[
            (0., 0.),
            (40., 0.),
            (40., 25.),
            (36., 25.),
            (36., 4.),
            (4., 4.),
            (4., 16.),
            (17., 16.),
            (17., 18.),
            (4., 18.),
            (4., 25.),
            (0., 25.),
        ]);
        for switch in [false, true] {
            for scale in [0.125, 1., 8.] {
                let map = |p: Point| {
                    if switch {
                        Point::new(-p.y, p.x) * scale
                    } else {
                        p * scale
                    }
                };
                let path = src.iter().copied().map(map).collect::<Vec<_>>();
                let boxes = inscribed(&path);
                assert!(boxes.len() >= 4);
                let mut seen = Vec::new();
                for [a, _, b, _] in boxes {
                    assert!(a.x < b.x && a.y < b.y);
                    let r = Band {
                        left: a.x,
                        top: a.y,
                        right: b.x,
                        bottom: b.y,
                    };
                    assert!(!seen.iter().any(|q| r.overlaps(*q)));
                    seen.push(r);
                    for x in 0..9 {
                        for y in 0..9 {
                            let c = Point::new(
                                a.x + (b.x - a.x) * f64::from(x) / 8.,
                                a.y + (b.y - a.y) * f64::from(y) / 8.,
                            ) * (1. / scale);
                            let p = if switch { Point::new(c.y, -c.x) } else { c };
                            assert!(
                                p.x <= 4.
                                    || p.x >= 36.
                                    || p.y <= 4.
                                    || ((16.0..=18.).contains(&p.y) && p.x <= 17.)
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn mitres_and_noisy_faces_choose_common_interior() {
        let mut trapezoid = poly(&[(2., 11.), (5., 7.9), (5., 50.), (2., 53.)]);
        for _ in 0..2 {
            assert_eq!(inscribed(&trapezoid), [rect(2., 11., 3., 39.)]);
            trapezoid.reverse();
        }
        let noisy = poly(&[(0., 0.), (100., 0.01), (100., 4.), (50., 3.999), (0., 4.)]);
        let out = inscribed(&noisy);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0][0], Point::new(0., 0.01));
        assert_eq!(out[0][2], Point::new(100., 3.999));
    }
    #[test]
    fn never_infer_material_from_a_retraced_outline_or_complex_glyph() {
        let crossing = poly(&[
            (0., 0.),
            (40., 0.),
            (40., 8.),
            (10., 8.),
            (10., -1.),
            (3., -1.),
            (3., 20.),
            (0., 20.),
        ]);
        let retraced = poly(&[(0., 0.), (20., 0.), (18., 0.), (18., 4.), (0., 4.)]);
        assert!(inscribed(&crossing).is_empty());
        assert!(inscribed(&retraced).is_empty());
        assert!(inscribed(&[Point::new(0., 0.); MAX_POINTS + 2]).is_empty());
        assert!(inscribed(&rect(0., 0., f64::NAN, 1.)).is_empty());
    }
}
