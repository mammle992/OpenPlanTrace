//! A sparse illustration can preserve the wall profile and the complete
//! joinery even when it has no usable pen widths. Require the same gauge
//! on both sides of a three-line window with separate end stock, and a
//! perpendicular return. Use native contours rather than extrapolating
//! material from an inferred wall axis. No inferred paint opacity.
use super::slabs;
use crate::model::{BodyEvidence, PageScan, Point, Primitive, Shape, Wall};
mod insulated;
mod tessellated;
mod triangles;

#[derive(Clone, Copy)]
struct Strip {
    src: usize,
    outline: Option<usize>,
    v: bool,
    lo: f64,
    hi: f64,
    axis: f64,
    t: f64,
}
impl Strip {
    fn xy(self, p: Point) -> (f64, f64) {
        if self.v { (p.y, p.x) } else { (p.x, p.y) }
    }
    fn point(self, x: f64) -> Point {
        if self.v {
            Point::new(self.axis, x)
        } else {
            Point::new(x, self.axis)
        }
    }
    fn same(self, b: Self) -> bool {
        self.v == b.v
            && (self.axis - b.axis).abs() < self.t * 0.01
            && (self.t - b.t).abs() < self.t * 0.01
    }
    fn arm(self, b: Self) -> bool {
        self.v != b.v
            && (self.t - b.t).abs() < self.t * 0.01
            && (self.axis - b.lo).abs().min((self.axis - b.hi).abs()) <= self.t * 0.51
            && (b.axis - self.lo).abs().min((b.axis - self.hi).abs()) <= self.t * 0.51
    }
}

fn strips(ink: &[Primitive]) -> Option<Vec<Strip>> {
    let mut out = Vec::new();
    let mut work = 1_000_000usize;
    for (i, p) in ink.iter().enumerate() {
        let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
        else {
            continue;
        };
        if !(4..=64).contains(&points.len())
            || !p.id.ends_with(":subpath:1")
            || points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .any(|(u, v)| u.x != v.x && u.y != v.y)
        {
            continue;
        }
        work = work.checked_sub(i * points.len())?;
        let outline = ink[..i].iter().position(|x| {
            matches!(&x.shape,
                 Shape::Polyline{points:q,closed:true,filled:false}
                    if q.len()==points.len()+1 && q.first()==q.last() && q.starts_with(points))
        });
        // A simple rectangle may be tied to its own frame symbols. More
        // complex silhouettes need a second path tracing every turn.
        if points.len() != 4 && outline.is_none() {
            continue;
        }
        for [a, _, b, _] in slabs::inscribed(points) {
            let d = b - a;
            let t = d.x.min(d.y);
            if !(2.5..=70.).contains(&(d.x.max(d.y) / t)) {
                continue;
            }
            let v = d.y > d.x;
            let (lo, hi, axis) = if v {
                (a.y, b.y, (a.x + b.x) / 2.)
            } else {
                (a.x, b.x, (a.y + b.y) / 2.)
            };
            out.push(Strip {
                src: i,
                outline,
                v,
                lo,
                hi,
                axis,
                t,
            });
            if out.len() > 128 {
                return None;
            }
        }
    }
    Some(out)
}

// A small, closed rectangle must sit astride each jamb plane. A line
// touching the end or an unbounded grid rule is not an end fitting.
fn jamb(ink: &[Primitive], a: Strip, end: f64) -> Option<usize> {
    ink.iter().position(|p| {
        let Shape::Polyline {
            points,
            closed: true,
            filled: false,
        } = &p.shape
        else {
            return false;
        };
        if points.len() != 4
            || points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .any(|(u, v)| u.x != v.x && u.y != v.y)
        {
            return false;
        }
        let (x, y) = a.xy(points[0]);
        let (u, v) = a.xy(points[2]);
        (x - end).abs().min((u - end).abs()) < 0.13 * a.t
            && (x - u).abs() < 0.5 * a.t
            && (x - u).abs() > 0.03 * a.t
            && (y - v).abs() > 0.15 * a.t
            && (y - a.axis).abs().max((v - a.axis).abs()) <= 0.6 * a.t
    })
}

fn frame(ink: &[Primitive], a: Strip, b: Strip) -> Option<Vec<usize>> {
    let gap = b.lo - a.hi;
    if !a.same(b) || !(1.6..=10.).contains(&(gap / a.t)) {
        return None;
    }
    let mut ids = vec![jamb(ink, a, a.hi)?, jamb(ink, b, b.lo)?];
    let mut rails = Vec::new();
    for (i, p) in ink.iter().enumerate() {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let (x, y) = a.xy(start);
        let (u, v) = a.xy(end);
        if (y - v).abs() < 0.002 * a.t
            && (y - a.axis).abs() <= 0.32 * a.t
            && (x.min(u) - a.hi).abs() <= 0.18 * gap
            && (x.max(u) - b.lo).abs() <= 0.18 * gap
            && rails.iter().all(|r: &f64| (*r - y).abs() > 0.025 * a.t)
        {
            ids.push(i);
            rails.push(y);
        }
    }
    (rails.len() == 3).then_some(ids)
}

fn joins(inside: Strip, outer: Strip) -> bool {
    inside.v != outer.v
        && inside.axis > outer.lo
        && inside.axis < outer.hi
        && (inside.lo - outer.axis)
            .abs()
            .min((inside.hi - outer.axis).abs())
            <= 0.51 * outer.t
}

// A later fill crossing the stock can be a masked opening. A contour
// terminating against the existing end stock may overlap its end square.
// Test the core independently of that short return.
fn occluded(ink: &[Primitive], a: Strip) -> bool {
    ink[a.src + 1..].iter().any(|p| {
        let Shape::Polyline {
            points,
            filled: true,
            ..
        } = &p.shape
        else {
            return false;
        };
        let (mut low, mut high, mut left, mut right) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for &q in points {
            let (x, y) = a.xy(q);
            low = low.min(x);
            high = high.max(x);
            left = left.min(y);
            right = right.max(y);
        }
        high > a.lo + a.t * 1.001
            && low < a.hi - a.t * 1.001
            && left < a.axis + 0.1 * a.t
            && right > a.axis - 0.1 * a.t
    })
}

// Identify a door between two thinner sections only when the drawing
// shows the two jamb blocks, a swinging leaf and its complete sweep.
fn door(ink: &[Primitive], a: Strip, b: Strip) -> Option<Vec<usize>> {
    let gap = b.lo - a.hi;
    if !a.same(b) || !(5.0..=14.).contains(&(gap / a.t)) {
        return None;
    }
    let (j, k) = (jamb(ink, a, a.hi)?, jamb(ink, b, b.lo)?);
    for (i, p) in ink.iter().enumerate() {
        let Shape::Polyline {
            points,
            closed: false,
            filled: false,
        } = &p.shape
        else {
            continue;
        };
        if !(9..=65).contains(&points.len()) {
            continue;
        }
        for (hinge, latch) in [(a.hi, b.lo), (b.lo, a.hi)] {
            let (x, y) = a.xy(points[0]);
            let (u, v) = a.xy(*points.last()?);
            if (x - hinge).abs() > a.t
                || (u - latch).abs() > a.t
                || (v - a.axis).abs() > 0.6 * a.t
                || !((0.8 * gap)..gap).contains(&(y - v).abs())
            {
                continue;
            }
            let radius = (y - v).abs();
            if points.windows(2).all(|pair| {
                let (c, d) = a.xy(pair[1] - pair[0]);
                c * (u - x) >= 0. && d * (v - y) >= 0. && c.hypot(d) < 0.3 * gap
            }) && points.iter().all(|&q| {
                let (c, d) = a.xy(q);
                ((c - x).hypot(d - v) - radius).abs() < 0.07 * gap
            }) && let Some(leaf) = ink.iter().position(|s| {
                let Shape::Polyline {
                    points,
                    closed: true,
                    filled: false,
                } = &s.shape
                else {
                    return false;
                };
                points.len() == 4
                    && [y, v].iter().all(|z| {
                        points.iter().any(|&q| {
                            let (c, d) = a.xy(q);
                            (c - x).abs() < 0.1 * a.t && (d - z).abs() < 0.1 * a.t
                        })
                    })
            }) {
                return Some(vec![j, k, i, leaf]);
            }
        }
    }
    None
}

// At a transverse return the receiving surface is a face of the other
// wall. Require both traced outlines, both jambs, a circular swing and
// a leaf with one long edge running from the pivot to the open end.
fn at_return(ink: &[Primitive], a: Strip, receiver: Strip) -> Option<Vec<usize>> {
    let mut proof = vec![a.outline?, receiver.outline?];
    if a.v == receiver.v
        || !(0.3..0.85).contains(&(a.t / receiver.t))
        || a.axis - a.t / 2. < receiver.lo
        || a.axis + a.t / 2. > receiver.hi
    {
        return None;
    }
    let dir = if receiver.axis > a.hi { 1. } else { -1. };
    let stop = if dir > 0. { a.hi } else { a.lo };
    let hinge = receiver.axis - dir * receiver.t / 2.;
    let gap = (hinge - stop) * dir;
    if !(3.0..=12.).contains(&(gap / a.t)) {
        return None;
    }
    proof.extend([jamb(ink, a, stop)?, jamb(ink, a, hinge)?]);
    let eps = 0.01 * a.t;
    for (i, p) in ink.iter().enumerate() {
        let Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } = p.shape
        else {
            continue;
        };
        let (x, y) = a.xy(center);
        if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() > 0.005
            || ((hinge - x) * dir) < 0.
            || (hinge - x).abs() > 0.45 * a.t
            || (a.axis - y).abs() > 0.5 * a.t
            || (radius + ((hinge - x) * dir) - gap).abs() > 0.45 * a.t
        {
            continue;
        }
        let endpoint = |t: f64| center + Point::new(t.cos(), t.sin()) * radius;
        let start = endpoint(start_angle);
        let end = endpoint(start_angle + sweep);
        for (closed, open) in [(start, end), (end, start)] {
            let (u, v) = a.xy(closed);
            if (v - y).abs() > eps
                || ((u - stop) * dir) < 0.
                || (u - stop).abs() > 0.45 * a.t
                || (a.xy(open).0 - x).abs() > eps
            {
                continue;
            }
            if let Some(leaf) = ink.iter().position(|s| {
                let Shape::Polyline {
                    points,
                    closed: true,
                    filled: false,
                } = &s.shape
                else {
                    return false;
                };
                points.len() == 4
                    && points
                        .iter()
                        .zip(points.iter().cycle().skip(1))
                        .any(|(&p, &q)| {
                            p.distance(center).min(q.distance(center)) < eps
                                && p.distance(open).min(q.distance(open)) < eps
                        })
            }) {
                proof.extend([i, leaf]);
                return Some(proof);
            }
        }
    }
    None
}

fn sections(ink: &[Primitive]) -> Vec<(Strip, Vec<usize>)> {
    let Some(mut cells) = strips(ink) else {
        return vec![];
    };
    if cells.len() * cells.len() * ink.len() > 6_000_000
        || ink
            .iter()
            .filter_map(|p| match &p.shape {
                Shape::Polyline { points, .. } => Some(points.len()),
                _ => None,
            })
            .sum::<usize>()
            > 30_000
    {
        return vec![];
    }
    cells.retain(|&s| !occluded(ink, s));
    let mut out = vec![];
    for &a in &cells {
        for &b in &cells {
            let Some(mut proof) = frame(ink, a, b) else {
                continue;
            };
            let Some(&arm) = cells.iter().find(|&&c| a.arm(c) || b.arm(c)) else {
                continue;
            };
            proof.extend([a.src, b.src, arm.src]);
            proof.extend([a.outline, b.outline, arm.outline].into_iter().flatten());
            out.push((a, proof.clone()));
            out.push((b, proof.clone()));
            if arm.outline.is_some() && (arm.src == a.src || arm.src == b.src) {
                out.push((arm, proof.clone()));
            }
            if out.len() > 128 || out.len() * cells.len() * ink.len() > 8_000_000 {
                return vec![];
            }
        }
    }
    let anchors = out.clone();
    for &a in &cells {
        for (receiver, base) in &anchors {
            if let Some(mut proof) = at_return(ink, a, *receiver) {
                proof.extend(base);
                out.push((a, proof));
                break;
            }
        }
        if let Some((_, base)) = anchors
            .iter()
            .find(|(w, _)| joins(a, *w) && (0.2..0.65).contains(&(a.t / w.t)))
        {
            for &b in &cells {
                if let Some(mut proof) = door(ink, a, b).or_else(|| door(ink, b, a)) {
                    proof.extend(base);
                    proof.extend([a.src, b.src]);
                    out.push((a, proof.clone()));
                    out.push((b, proof));
                    break;
                }
            }
        }
    }
    out
}

pub(crate) fn recover_v86(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    let previous = recover(page);
    if previous.is_empty() {
        triangles::recover(page)
    } else {
        previous
    }
}

pub(crate) fn recover(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    let ink = &page.primitives;
    if page.pdf_input.as_ref().is_some_and(|p| {
        matches!(
            p.route,
            crate::input::raster::PdfRoute::Vector | crate::input::raster::PdfRoute::Mixed
        )
    }) {
        let rows = insulated::recover(page);
        if !rows.is_empty() {
            return rows;
        }
    }
    if !page
        .pdf_input
        .as_ref()
        .is_some_and(|p| p.route == crate::input::raster::PdfRoute::Vector)
        || ink.len() > 5000
        || ink.iter().any(|p| {
            p.layer.is_some()
                || p.layer_category_override.is_some()
                || !p.id.starts_with("pdf:")
                || matches!(p.shape, Shape::Image { .. } | Shape::Insert { .. })
        })
    {
        return vec![];
    }
    let rows = tessellated::recover(page);
    if !rows.is_empty() || ink.len() > 1500 {
        return rows;
    }
    let mut selected = Vec::<Strip>::new();
    let mut out = vec![];
    for (mut a, proof) in sections(ink) {
        if selected.iter().any(|x| x.src == a.src && x.v == a.v) {
            continue;
        }
        // End an incoming stem at the actual face, preserving the full
        // through-section and never drawing material twice.
        for &x in &selected {
            if joins(a, x) {
                if (a.lo - x.axis).abs() <= (x.t * 0.51) {
                    a.lo = a.lo.max(x.axis + x.t / 2.);
                } else {
                    a.hi = a.hi.min(x.axis - x.t / 2.);
                }
            }
        }
        if a.hi - a.lo < 2.4 * a.t {
            continue;
        }
        let support = proof
            .into_iter()
            .filter(|&i| i != a.src)
            .map(|i| ink[i].id.clone())
            .collect();
        selected.push(a);
        out.push((
            Wall {
                id: String::new(),
                page: page.page_number,
                start: a.point(a.lo),
                end: a.point(a.hi),
                thickness: a.t,
                body: BodyEvidence::FilledBody,
                curve: None,
                source_ids: vec![ink[a.src].id.clone()],
                requires_review: true,
            },
            support,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source(shape: Shape) -> Primitive {
        Primitive {
            id: "pdf:p1:path:1:subpath:1".into(),
            layer: None,
            layer_category_override: None,
            stroke_width: None,
            shape,
        }
    }
    fn rect(x: f64, y: f64, w: f64, h: f64, filled: bool) -> Primitive {
        source(Shape::Polyline {
            points: vec![
                Point::new(x, y),
                Point::new(x + w, y),
                Point::new(x + w, y + h),
                Point::new(x, y + h),
            ],
            closed: true,
            filled,
        })
    }
    fn fixture() -> Vec<Primitive> {
        let mut v = vec![
            rect(0., 0., 45., 5., true),
            rect(65., 0., 52., 5., true),
            rect(0., 0., 5., 90., true),
            rect(45., 1., 1., 3., false),
            rect(64., 1., 1., 3., false),
        ];
        for y in [2., 2.5, 3.] {
            v.push(source(Shape::Line {
                start: Point::new(46., y),
                end: Point::new(64., y),
            }));
        }
        v
    }
    #[test]
    fn both_jambs_three_rails_and_a_real_return_are_required() {
        let v = fixture();
        let rows = sections(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].0.hi, rows[1].0.lo), (45., 65.));
        for i in 2..v.len() {
            let mut w = v.clone();
            w.remove(i);
            assert!(sections(&w).is_empty(), "missing support {i}");
        }
        let mut erased = v;
        erased.push(rect(24., 0., 3., 6., true));
        assert!(sections(&erased).is_empty());
    }

    #[test]
    fn a_transverse_return_requires_the_open_leaf() {
        let mut v = vec![rect(35., 8., 1., 3., false), rect(53., 8., 1., 3., false)];
        let a = Strip {
            src: 0,
            outline: Some(0),
            v: false,
            lo: 0.,
            hi: 35.,
            axis: 9.5,
            t: 3.,
        };
        let b = Strip {
            src: 1,
            outline: Some(1),
            v: true,
            lo: 0.,
            hi: 140.,
            axis: 56.5,
            t: 5.,
        };
        v.push(source(Shape::Arc {
            center: Point::new(53., 11.),
            radius: 17.,
            start_angle: std::f64::consts::PI,
            sweep: -std::f64::consts::FRAC_PI_2,
        }));
        assert!(at_return(&v, a, b).is_none());
        v.push(rect(52., 11., 1., 17., false));
        assert!(at_return(&v, a, b).is_some());
        v.remove(1);
        assert!(at_return(&v, a, b).is_none());
    }
}
