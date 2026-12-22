//! Coordinates are expressed in units of the measured wall thickness.
//! A door requires two full-depth boxes, the open leaf and its sweep. A
//! window requires a stepped reveal, two end profiles and a glazed unit.
use super::*;

fn unique<T>(mut iter: impl Iterator<Item = T>) -> Option<T> {
    let item = iter.next()?;
    iter.next().is_none().then_some(item)
}

impl<'a> Gap<'a> {
    fn project(self, r: &Rect<'_>) -> (f64, f64, f64, f64) {
        let mut x0 = f64::INFINITY;
        let mut x1 = f64::NEG_INFINITY;
        let mut y0 = x0;
        let mut y1 = x1;
        for p in r.points {
            let (x, y) = self.xy(p);
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
        (x0, x1, y0, y1)
    }
    fn aligned(self, r: &Rect<'_>) -> bool {
        let [a, b, _, d] = r.points;
        self.axis.cross((b - a).unit()).abs() < 0.001
            || self.axis.cross((d - a).unit()).abs() < 0.001
    }
    fn jamb(self, boxes: &[Rect<'a>], far: bool) -> Option<(&'a str, f64)> {
        unique(boxes.iter().filter_map(|r| {
            let (a, b, c, d) = self.project(r);
            (self.aligned(r)
                && (c + 0.5).abs() < 0.06
                && (d - 0.5).abs() < 0.06
                && (0.2..0.55).contains(&(b - a))
                && if far {
                    (b - self.width()).abs() < 0.06
                } else {
                    a.abs() < 0.06
                })
            .then_some((r.id, if far { a } else { b }))
        }))
    }
}

// Illustrator-style door symbols may use a fitted Bezier instead of an arc.
// Require a monotone sweep on the correct side of the opening, with the
// free corner of the leaf and the opposite casing as exact endpoints.
fn sweep(
    g: Gap<'_>,
    p: &Primitive,
    hinge: f64,
    latch: f64,
    side: f64,
    leaf: f64,
    edge: f64,
) -> bool {
    let Shape::Polyline {
        points,
        closed: false,
        filled: false,
    } = &p.shape
    else {
        return false;
    };
    let l = (latch - edge).abs();
    if !(9..=65).contains(&points.len()) || p.stroke_width.is_none() {
        return false;
    }
    let mut prev: Option<(f64, f64)> = None;
    let start = g.xy(points[0]);
    let reverse = (start.0 - latch).abs() < 0.025;
    for i in 0..points.len() {
        let j = if reverse { points.len() - 1 - i } else { i };
        let (x, y) = g.xy(points[j]);
        if i == 0 && ((x - edge).abs() > 0.025 || (y - leaf).abs() > 0.025)
            || i == points.len() - 1 && ((x - latch).abs() > 0.025 || (y - side).abs() > 0.025)
        {
            return false;
        }
        let a = (x - edge) / (latch - edge);
        let b = (y - side) / (leaf - side);
        if !(0.95..=1.05).contains(&a.hypot(b))
            || !(-0.005..=1.005).contains(&a)
            || !(-0.005..=1.005).contains(&b)
        {
            return false;
        }
        if let Some((px, py)) = prev
            && (a + 0.003 < px || b > py + 0.003 || (a - px).hypot(b - py) > 0.24)
        {
            return false;
        }
        prev = Some((a, b));
    }
    (l - (leaf - side).abs()).abs() < 0.08 * l && (hinge - edge).abs() < 0.1 * l
}

impl<'a> Symbols<'a> {
    pub(super) fn door(&self, g: Gap<'a>) -> Option<Evidence<'a>> {
        let (first, x) = g.jamb(&self.boxes, false)?;
        let (last, y) = g.jamb(&self.boxes, true)?;
        let span = y - x;
        if !(4.0..=12.).contains(&span) || (x - (g.width() - y)).abs() > 0.075 {
            return None;
        }
        let (id, hinge, latch, face, tip, edge, pen) = unique(self.boxes.iter().filter_map(|r| {
            let pen = r.pen?;
            let (l, h, a, b) = g.project(r);
            if !g.aligned(r)
                || !(0.018..=0.075).contains(&((h - l) / span))
                || ((b - a) - span).abs() > 0.04 * span
                || !(0.025..=0.4).contains(&(pen / (g.thickness * (h - l))))
            {
                return None;
            }
            let (face, tip) = if a > 0. { (a, b) } else { (b, a) };
            if (face.abs() - 0.5).abs() > 0.06 {
                return None;
            }
            if (l - x).abs() < 0.025 {
                Some((r.id, x, y, face, tip, h))
            } else if (h - y).abs() < 0.025 {
                Some((r.id, y, x, face, tip, l))
            } else {
                None
            }
            .map(|(i, x, y, f, t, h)| (i, x, y, f, t, h, pen))
        }))?;
        let arc = unique(self.outlines.iter().filter(|p| {
            p.stroke_width.is_some_and(|w| (w - pen).abs() < 0.01 * pen)
                && sweep(g, p, hinge, latch, face, tip, edge)
        }))?;
        Some(vec![first, last, id, &arc.id])
    }

    pub(super) fn window(&self, g: Gap<'a>) -> Option<Evidence<'a>> {
        let w = g.width();
        let reveal = unique(self.outlines.iter().filter(|r| stepped(g, r)))?;
        let jamb = |far: bool| {
            unique(self.boxes.iter().filter_map(|r| {
                let (x, y, a, b) = g.project(r);
                let mid = 0.5 * (a + b);
                (g.aligned(r)
                    && (0.11..=0.27).contains(&(y - x))
                    && (0.15..=0.3).contains(&(b - a))
                    && mid.abs() < 0.18
                    && ((x + y) * 0.5 - if far { w } else { 0. }).abs() < 0.09)
                    .then_some((r.id, if far { x } else { y }, mid))
            }))
        };
        let (first, left, y) = jamb(false)?;
        let (last, right, z) = jamb(true)?;
        if (y - z).abs() > 0.005 || left <= 0. || right >= w {
            return None;
        }
        let rail = |middle: bool, sign: f64| {
            unique(self.lines.iter().filter_map(|p| {
                let Shape::Line { start, end } = p.shape else {
                    return None;
                };
                let ((x, a), (s, b)) = (g.xy(start), g.xy(end));
                let (l, h) = (x.min(s), x.max(s));
                if (a - b).abs() > 0.002 {
                    return None;
                }
                if middle {
                    if (a - y).abs() > 0.006
                        || !(0.025..=0.15).contains(&(l - left))
                        || !(0.025..=0.15).contains(&(right - h))
                    {
                        return None;
                    }
                } else if (l - left).abs() > 0.007
                    || (h - right).abs() > 0.007
                    || !(0.032..=0.085).contains(&((a - y) * sign))
                {
                    return None;
                }
                Some((p.id.as_str(), l, h, a, p.stroke_width?))
            }))
        };
        let (top, _, _, a, pen) = rail(false, -1.)?;
        let (bottom, _, _, b, p1) = rail(false, 1.)?;
        let (center, l, h, _, p2) = rail(true, 0.)?;
        if ((a + b) * 0.5 - y).abs() > 0.009
            || !(0.05..=0.28).contains(&(pen / (g.thickness * (b - a))))
            || (p1 - pen).abs().max((p2 - pen).abs()) > 0.01 * pen
        {
            return None;
        }
        let spacer = |x: f64| {
            unique(self.lines.iter().filter_map(|p| {
                let Shape::Line { start, end } = p.shape else {
                    return None;
                };
                let ((u, s), (v, t)) = (g.xy(start), g.xy(end));
                ((u - x).abs().max((v - x).abs()) < 0.005
                    && (s.min(t) - a).abs() < 0.005
                    && (s.max(t) - b).abs() < 0.005
                    && (p.stroke_width? - pen).abs() < 0.01 * pen)
                    .then_some(p.id.as_str())
            }))
        };
        Some(vec![
            &reveal.id,
            first,
            last,
            top,
            bottom,
            center,
            spacer(l)?,
            spacer(h)?,
        ])
    }
}
fn stepped(g: Gap<'_>, p: &Primitive) -> bool {
    let Shape::Polyline {
        points,
        closed: true,
        filled: false,
    } = &p.shape
    else {
        return false;
    };
    let q = match points.as_slice() {
        [a, _, _, _, _, _, _, _, e] if a.distance(*e) < 0.001 * g.thickness => &points[..8],
        [_, _, _, _, _, _, _, _] => points.as_slice(),
        _ => return false,
    };
    let width = g.width();
    let (mut rails, mut steps, mut ends) = (0, 0, 0);
    for (&a, &b) in q.iter().zip(q.iter().cycle().skip(1)) {
        let ((x, y), (s, t)) = (g.xy(a), g.xy(b));
        if y.abs() > 0.8 || !(-0.25..=width + 0.25).contains(&x) {
            return false;
        }
        if (x - s).abs() < 0.001 && (y - t).abs() > 0.25 && x.min(width - x) < 0.07 {
            ends += 1;
        } else if (y - t).abs() < 0.001 && (x - s).abs() > width - 0.15 && y.abs() > 0.5 {
            rails += 1;
        } else if (y - t).abs() < 0.001 && (0.06..=0.2).contains(&(x - s).abs()) && y.abs() < 0.25 {
            steps += 1;
        } else {
            return false;
        }
    }
    (rails, steps, ends) == (2, 2, 4)
}
