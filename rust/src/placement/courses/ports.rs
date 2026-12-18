//! Interpret symbols only between an already verified pair of wall terminals.
//! Classification is optional: no result ever authorizes filling a gap.
use crate::model::{OpeningKind, Point, Primitive, Shape, SwingObservation};
use std::f64::consts::{FRAC_PI_2, TAU};

#[derive(Clone, Debug)]
pub(super) struct Proof {
    pub kind: OpeningKind,
    pub operation: &'static str,
    pub source_ids: Vec<String>,
    pub swing: Option<SwingObservation>,
}

fn proof(kind: OpeningKind, operation: &'static str, ids: Vec<String>) -> Proof {
    Proof {
        kind,
        operation,
        source_ids: ids,
        swing: None,
    }
}

fn pen(p: &Primitive) -> Option<f64> {
    p.stroke_width.filter(|w| w.is_finite() && *w > 0.)
}

fn same_pen(a: f64, b: f64) -> bool {
    (a - b).abs() <= a.min(b) * 0.01
}

#[derive(Clone, Copy)]
struct Gap {
    ends: [Point; 2],
    u: Point,
    len: f64,
    t: f64,
    eps: f64,
}

impl Gap {
    fn new(a: Point, b: Point, t: f64) -> Option<Self> {
        let len = a.distance(b);
        (t.is_finite() && t > 0. && len.is_finite() && len >= 1.5 * t).then(|| Self {
            ends: [a, b],
            u: (b - a).unit(),
            len,
            t,
            eps: 0.005 * t,
        })
    }

    fn local(self, p: Point) -> (f64, f64) {
        let d = p - self.ends[0];
        (d.dot(self.u), self.u.cross(d))
    }

    fn span(self, a: Point, b: Point) -> bool {
        a.distance(self.ends[0]) <= self.eps && b.distance(self.ends[1]) <= self.eps
            || a.distance(self.ends[1]) <= self.eps && b.distance(self.ends[0]) <= self.eps
    }
}

struct Leaf {
    swing: SwingObservation,
    jamb: usize,
    forward: bool,
}

fn leaf(g: Gap, arc: &Primitive, ink: &[Primitive]) -> Option<Leaf> {
    let Shape::Arc {
        center,
        radius,
        start_angle,
        sweep,
    } = arc.shape
    else {
        return None;
    };
    let width = pen(arc)?;
    let eps = (radius * 0.004).min(0.04 * g.t);
    if !(radius > g.t && (sweep.abs() - FRAC_PI_2).abs() <= 0.01 && eps > 0.) {
        return None;
    }
    let jamb = usize::from(center.distance(g.ends[1]) < center.distance(g.ends[0]));
    let dir = if jamb == 0 { g.u } else { g.u * -1. };
    let offset = center - g.ends[jamb];
    let at = |angle: f64| center + Point::new(angle.cos(), angle.sin()) * radius;
    let (mut closed, mut open) = (at(start_angle), at(start_angle + sweep));
    if (closed - center).dot(dir).abs() < (open - center).dot(dir).abs() {
        std::mem::swap(&mut open, &mut closed);
    }
    let forward = (closed - center).dot(dir) > 0.;
    if (closed - center).cross(dir).abs() > eps
        || (open - center).dot(dir).abs() > eps
        || offset.cross(dir).abs() > eps
        || offset.dot(dir) < -eps
        || offset.dot(dir) > g.t * 0.5
    {
        return None;
    }
    let mut rays = ink.iter().filter(|p| {
        let Shape::Line { start, end } = p.shape else {
            return false;
        };
        pen(p).is_some_and(|w| same_pen(width, w))
            && ((start.distance(center) <= eps && end.distance(open) <= eps)
                || (end.distance(center) <= eps && start.distance(open) <= eps))
    });
    let ray = rays.next()?;
    if rays.next().is_some() {
        return None;
    }
    Some(Leaf {
        jamb,
        forward,
        swing: SwingObservation {
            arc_source_id: arc.id.clone(),
            segment_source_ids: vec![],
            hinge: center,
            closed_tip: closed,
            open_tip: open,
            leaf_tolerance: eps,
            open_leaf_source_ids: vec![ray.id.clone()],
            closed_leaf_source_ids: vec![],
        },
    })
}

fn hinged(g: Gap, arcs: &[&Primitive], ink: &[Primitive]) -> Option<Proof> {
    let mut result = proof(OpeningKind::Door, "SwingUnresolved", vec![]);
    let mut read = |arc: &Primitive| {
        let l = leaf(g, arc, ink)?;
        result.source_ids.push(l.swing.arc_source_id.clone());
        result
            .source_ids
            .push(l.swing.open_leaf_source_ids[0].clone());
        Some(l)
    };
    match arcs {
        [single] => {
            let l = read(single)?;
            let s = l.swing;
            if (s.hinge.distance(s.open_tip) - g.len).abs() > s.leaf_tolerance {
                return None;
            }
            // A reversed quadrant or an inset pivot witnesses a door symbol,
            // but its actual arc cannot be used to infer a closing direction.
            if l.forward
                && s.closed_tip.distance(g.ends[1 - l.jamb]) <= s.leaf_tolerance
                && s.hinge.distance(g.ends[l.jamb]) <= s.leaf_tolerance
            {
                result.operation = "Hinged";
                result.swing = Some(s);
            }
        }
        [first, second] => {
            let (a, b) = (read(first)?, read(second)?);
            let (x, y) = (&a.swing, &b.swing);
            if a.jamb == b.jamb
                || !a.forward
                || !b.forward
                || x.hinge.distance(g.ends[a.jamb]) > x.leaf_tolerance
                || y.hinge.distance(g.ends[b.jamb]) > y.leaf_tolerance
                || x.closed_tip.distance(y.closed_tip) > x.leaf_tolerance.min(y.leaf_tolerance)
                || (x.open_tip - x.hinge).dot(y.open_tip - y.hinge) <= 0.
            {
                return None;
            }
            result.operation = "DoubleSwing";
        }
        _ => return None,
    }
    Some(result)
}

fn glazing(g: Gap, ink: &[Primitive]) -> Option<Proof> {
    let mut rails = [None; 3];
    let mut sides = [0.; 3];
    let mut bars = vec![];
    for p in ink {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let ((x, y), (u, v)) = (g.local(start), g.local(end));
        if x.min(u).abs() <= g.eps
            && (x.max(u) - g.len).abs() <= g.eps
            && (y - v).abs() <= g.eps
            && y.abs().max(v.abs()) <= g.t * 0.5 + g.eps
        {
            let lane = if y.max(v) < -g.eps {
                0
            } else if y.abs().max(v.abs()) <= g.eps {
                1
            } else if y.min(v) > g.eps {
                2
            } else {
                return None;
            };
            if rails[lane].replace(p).is_some() {
                return None;
            }
            sides[lane] = (y + v) * 0.5;
        } else if x > g.eps
            && x < g.len - g.eps
            && (u - x).abs() <= g.eps
            && y.min(v) < -g.eps
            && y.max(v) > g.eps
            && y.abs().max(v.abs()) <= 0.5 * g.t + g.eps
        {
            if bars.len() == 32 {
                return None;
            }
            bars.push((x, p, y.min(v), y.max(v)));
        }
    }
    let width = pen(rails[0]?)?;
    rails[2]?;
    // The frame depth is measured from the two full jamb-to-jamb rails.
    // Leave the recess empty. No assumed fraction of the wall thickness.
    if (sides[0] + sides[2] - 2. * sides[1]).abs() > g.eps
        || (sides[1] - sides[0]).min(sides[2] - sides[1]) <= width + g.eps
    {
        return None;
    }
    let kind = if bars.is_empty() {
        rails[1]?;
        "Glazed"
    } else {
        if bars.len() < 2 || rails[1].is_none() && (sides[2] - 0.5 * g.t).abs() > g.eps {
            return None;
        }
        bars.sort_by(|a, b| a.0.total_cmp(&b.0));
        let step = g.len / (bars.len() + 1) as f64;
        if step < g.t
            || bars.iter().enumerate().any(|(i, (x, _, lo, hi))| {
                (x - step * (i + 1) as f64).abs() > g.eps
                    || (lo - sides[0]).abs() > g.eps
                    || (hi - sides[2]).abs() > g.eps
            })
        {
            return None;
        }
        "Curtain"
    };
    let mut ids = vec![];
    for p in rails
        .into_iter()
        .flatten()
        .chain(bars.into_iter().map(|(_, p, _, _)| p))
    {
        if !same_pen(width, pen(p)?) {
            return None;
        }
        ids.push(p.id.clone());
    }
    Some(proof(OpeningKind::Window, kind, ids))
}

fn profile(g: Gap, p: &Primitive) -> Option<Proof> {
    let Shape::Polyline {
        points,
        closed: false,
        filled: false,
    } = &p.shape
    else {
        return None;
    };
    pen(p)?;
    if !(4..=65).contains(&points.len()) {
        return None;
    }
    let (x, _) = g.local(points[0]);
    let mut pts: Vec<_> = points.iter().map(|&p| g.local(p)).collect();
    if x > g.len / 2. {
        pts.reverse();
    }
    let n = pts.len() - 1;
    let (kind, operation) = if n == 3 {
        let [(a, h), (b, k)] = [pts[1], pts[2]];
        if !g.span(points[0], points[n])
            || h.abs() < g.t
            || (h - k).abs() > g.eps
            || a < 0.5 * g.t
            || b - a < g.t
            || (a + b - g.len).abs() > g.eps
            || !(0.4..=3.).contains(&(h / a).abs())
        {
            return None;
        }
        (OpeningKind::Window, "Bay")
    } else {
        // Folding leaves return to the axis between pairs. A shutter is
        // a finer regular zigzag contained entirely within the wall depth.
        let (lo, hi) = (pts[0].1, pts[1].1);
        let step = g.len / n as f64;
        if n % 2 != 0
            || pts.iter().enumerate().any(|(i, (along, across))| {
                (along - i as f64 * step).abs() > g.eps || (across - [lo, hi][i % 2]).abs() > g.eps
            })
            || !(0.3..=2.).contains(&((hi - lo).abs() / step))
        {
            return None;
        }
        if n <= 8 && lo.abs() <= g.eps && hi.abs() > g.t && step >= g.t {
            (OpeningKind::Door, "Folding")
        } else if n >= 12 && (lo + hi).abs() <= g.eps && (0.1..=0.4).contains(&(lo / g.t).abs()) {
            (OpeningKind::Door, "Shutter")
        } else {
            return None;
        }
    };
    Some(proof(kind, operation, vec![p.id.clone()]))
}

// Four independent radial leaves, a ring seated on both jambs, and circular
// ink at every leaf tip. A circular mark alone could just be furniture.
fn revolving(g: Gap, ink: &[Primitive]) -> Option<Proof> {
    let mid = (g.ends[0] + g.ends[1]) * 0.5;
    let r = 0.5 * g.len;
    let mut spokes = vec![];
    for p in ink {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let (a, b) = if start.distance(mid) < end.distance(mid) {
            (start, end)
        } else {
            (end, start)
        };
        if a.distance(mid) <= g.eps && (b.distance(mid) - r).abs() <= g.eps {
            let u = (b - mid).unit();
            if u.cross(g.u).abs().min(u.dot(g.u).abs()) < 0.2 || spokes.len() == 4 {
                return None;
            }
            spokes.push((u, pen(p)?, p.id.clone()));
        }
    }
    if spokes.len() != 4 {
        return None;
    }
    let mut ids = vec![];
    let mut bearings = vec![0., TAU * 0.5];
    let angle = |p: Point| g.u.cross(p).atan2(g.u.dot(p)).rem_euclid(TAU);
    for (i, (u, w, id)) in spokes.iter().enumerate() {
        if !same_pen(*w, spokes[0].1)
            || spokes[..i].iter().any(|(v, _, _)| {
                let d = u.dot(*v);
                d.abs() > 0.005 && d > -0.99999
            })
        {
            return None;
        }
        ids.push(id.clone());
        bearings.push(angle(*u));
    }
    // Clipped chords can lose their pen receipt at the page boundary. They
    // establish only a symbol with already verified leaves, never material.
    let mut arcs = vec![];
    for p in ink {
        match p.shape {
            Shape::Arc {
                center,
                radius,
                sweep,
                ..
            } if center.distance(mid) <= g.eps
                && (radius - r).abs() <= g.eps
                && (sweep.abs() - TAU).abs() <= 0.005
                && pen(p).is_some() =>
            {
                arcs.push((0., TAU));
                ids.push(p.id.clone());
            }
            Shape::Line { start, end }
                if [start, end]
                    .iter()
                    .all(|&q| (q.distance(mid) - r).abs() <= 0.002 * r)
                    && start.distance(end) < 0.18 * r
                    && (pen(p).is_some() || p.id.contains(":clip:")) =>
            {
                let (x, y) = (angle(start - mid), angle(end - mid));
                let (lo, hi) = (x.min(y), x.max(y));
                if hi - lo > 0.5 * TAU {
                    arcs.extend([(0., lo), (hi, TAU)]);
                } else {
                    arcs.push((lo, hi));
                }
                ids.push(p.id.clone());
            }
            _ => {}
        }
        if ids.len() > 256 {
            return None;
        }
    }
    arcs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut covered = 0.;
    let mut last = 0.;
    for &(lo, hi) in &arcs {
        if lo < last - 1e-5 {
            return None;
        }
        covered += hi - lo;
        last = hi;
    }
    if covered < 0.8 * TAU
        || bearings.iter().any(|&a| {
            !arcs
                .iter()
                .any(|&(lo, hi)| a >= lo - 1e-4 && a <= hi + 1e-4)
        })
    {
        return None;
    }
    Some(proof(OpeningKind::Door, "Revolving", ids))
}

pub(super) fn classify(
    ink: &[Primitive],
    start: Point,
    end: Point,
    thickness: f64,
) -> Option<Proof> {
    let g = Gap::new(start, end, thickness)?;
    let mut arcs = vec![];
    let mut result = glazing(g, ink);
    for p in ink {
        if let Shape::Arc { center, radius, .. } = p.shape {
            if radius > g.t && g.ends.iter().any(|&q| center.distance(q) <= 0.55 * g.t) {
                arcs.push(p);
                if arcs.len() > 2 {
                    return None;
                }
            }
        } else if let Some(profile) = profile(g, p) {
            if result.replace(profile).is_some() {
                return None;
            }
        }
    }
    if !arcs.is_empty() {
        if result.is_some() {
            return None;
        }
        return hinged(g, &arcs, ink);
    }
    if let Some(rotor) = revolving(g, ink) {
        if result.replace(rotor).is_some() {
            return None;
        }
    }
    result
}

pub(super) fn corner(
    ink: &[Primitive],
    a: Point,
    hub: Point,
    b: Point,
    t: f64,
) -> Option<[Proof; 2]> {
    let (left, right) = (Gap::new(hub, a, t)?, Gap::new(hub, b, t)?);
    let (u, v) = (left.u, right.u);
    if u.dot(v).abs() > 1e-5 {
        return None;
    }
    let mut ids = vec![];
    let mut widths = vec![];
    for sign in [-0.5, 0.5] {
        let d = sign * t;
        let elbow = hub + (u + v) * d;
        let mut candidates = ink.iter().filter(|p| {
            let Shape::Polyline {
                points,
                closed: false,
                filled: false,
            } = &p.shape
            else {
                return false;
            };
            let [x, y, z] = points.as_slice() else {
                return false;
            };
            let at = |p: Point, q: Point| p.distance(q) <= left.eps;
            at(*y, elbow)
                && (at(*x, a + v * d) && at(*z, b + u * d)
                    || at(*z, a + v * d) && at(*x, b + u * d))
        });
        let p = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        widths.push(pen(p)?);
        ids.push(p.id.clone());
    }
    if !same_pen(widths[0], widths[1]) {
        return None;
    }
    let w = proof(OpeningKind::Window, "Corner", ids);
    Some([w.clone(), w])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }
    fn ink(i: usize, shape: Shape) -> Primitive {
        Primitive {
            id: format!("ink-{i}"),
            layer: None,
            layer_category_override: None,
            stroke_width: Some(0.3),
            shape,
        }
    }
    fn line(i: usize, start: Point, end: Point) -> Primitive {
        ink(i, Shape::Line { start, end })
    }
    fn path(i: usize, points: Vec<Point>) -> Primitive {
        ink(
            i,
            Shape::Polyline {
                points,
                closed: false,
                filled: false,
            },
        )
    }
    fn leaf(i: usize, x: f64, length: f64, reverse: bool) -> [Primitive; 2] {
        let center = p(x, 0.);
        [
            line(i, center, p(x, length)),
            ink(
                i + 1,
                Shape::Arc {
                    center,
                    radius: length,
                    start_angle: FRAC_PI_2,
                    sweep: if reverse { FRAC_PI_2 } else { -FRAC_PI_2 },
                },
            ),
        ]
    }

    #[test]
    fn keep_reverse_symbols_distinct_from_observed_sweeps() {
        let classify = |ink: &[Primitive]| super::classify(ink, p(80., 0.), p(0., 0.), 10.);
        let mut s = leaf(0, 0., 80., false);
        let proof = classify(&s).unwrap();
        assert_eq!(proof.operation, "Hinged");
        assert_eq!(proof.swing.unwrap().hinge, p(0., 0.));
        for x in [0., 3.] {
            let proof = classify(&leaf(0, x, 80., true)).unwrap();
            assert_eq!(proof.operation, "SwingUnresolved");
            assert!(proof.swing.is_none());
            assert_eq!(proof.source_ids.len(), 2);
        }
        assert!(classify(&leaf(0, 20., 80., true)).is_none());
        assert!(classify(&leaf(0, 0., 70., true)).is_none());
        assert!(classify(&s[1..]).is_none());
        s[0].stroke_width = None;
        assert!(classify(&s).is_none());
    }

    #[test]
    fn double_needs_two_independent_leaves_meeting_inside() {
        let mut pair = leaf(0, 0., 42., false).to_vec();
        let identify = |s: &[Primitive]| classify(s, p(0., 0.), p(84., 0.), 10.);
        assert!(identify(&pair).is_none());
        pair.extend(leaf(2, 84., 42., true));
        assert_eq!(identify(&pair).unwrap().operation, "DoubleSwing");
        pair[2..].clone_from_slice(&leaf(2, 84., 39., true));
        assert!(identify(&pair).is_none());
    }

    #[test]
    fn glazing_needs_third_rail_or_regular_full_depth_divisions() {
        let stock = |y| line((y + 5.) as usize, p(0., y), p(60., y));
        let identify = |s: &[Primitive]| classify(s, p(0., 0.), p(60., 0.), 10.);
        let mut glass = vec![stock(5.), stock(-5.)];
        assert!(identify(&glass).is_none());
        glass.push(stock(0.));
        assert_eq!(identify(&glass).unwrap().operation, "Glazed");
        glass.extend(leaf(20, 0., 60., false));
        assert!(identify(&glass).is_none());
        glass.truncate(2);
        glass.extend([
            line(11, p(20., 5.), p(20., -5.)),
            line(12, p(40., 5.), p(40., -5.)),
        ]);
        assert_eq!(identify(&glass).unwrap().operation, "Curtain");
        glass[3] = line(12, p(42., 5.), p(42., -5.));
        assert!(identify(&glass).is_none());
    }

    #[test]
    fn recessed_glazing_is_measured_from_the_rails_but_still_reaches_both_jambs() {
        let rail = |i, x, end| line(i, p(x, 10.), p(x, end));
        let identify = |s: &[Primitive]| classify(s, p(15., 50.), p(15., 10.), 12.);
        for d in [0.75, 2.63, 4.8, 5.7, 6.] {
            let pane = [
                rail(0, 15. + d, 50.),
                rail(1, 15., 50.),
                rail(2, 15. - d, 50.),
            ];
            let r = identify(&pane).unwrap();
            assert_eq!(r.kind, OpeningKind::Window);
            assert_eq!(r.source_ids.len(), 3);
        }
        for (left, center, right, reach) in [
            (11., 15., 18., 50.),   // asymmetric sides
            (12., 16., 20., 50.),   // not centered in the wall
            (8., 15., 22., 50.),    // outside its faces
            (14.8, 15., 15.2, 50.), // pens overlap
            (11., 15., 19., 49.),   // rail misses the jamb
        ] {
            assert!(
                identify(&[
                    rail(0, left, 50.),
                    rail(1, center, 50.),
                    rail(2, right, reach)
                ])
                .is_none()
            );
        }
    }

    #[test]
    fn sloped_fold_bay_and_shutter_require_matching_jambs() {
        let at = |x, y| p(7. + 0.6 * x - 0.8 * y, 19. + 0.8 * x + 0.6 * y);
        let identify = |s: Primitive| classify(&[s], at(0., 0.), at(80., 0.), 8.);
        let bay = path(0, vec![at(80., 0.), at(60., 25.), at(20., 25.), at(0., 0.)]);
        assert_eq!(identify(bay).unwrap().operation, "Bay");
        let zigzag = |count: usize, y0: f64, y1: f64| {
            path(
                0,
                (0..=count)
                    .map(|i| {
                        at(
                            i as f64 * 80. / count as f64,
                            if i % 2 == 0 { y0 } else { y1 },
                        )
                    })
                    .collect(),
            )
        };
        assert_eq!(identify(zigzag(4, 0., 14.)).unwrap().operation, "Folding");
        assert_eq!(
            identify(zigzag(16, -1.6, 1.6)).unwrap().operation,
            "Shutter"
        );
        assert!(identify(zigzag(16, 0., 3.)).is_none());
        assert!(identify(zigzag(4, 1., 14.)).is_none());
    }

    #[test]
    fn corner_needs_both_turns_with_correct_offsets() {
        let rail = |i, x| path(i, vec![p(70., x), p(x, x), p(x, 50.)]);
        let identify = |s: &[Primitive]| corner(s, p(0., 50.), p(0., 0.), p(70., 0.), 10.);
        let mut ink = [rail(1, 5.), rail(2, -5.)];
        let [a, b] = identify(&ink).unwrap();
        assert_eq!(a.operation, "Corner");
        assert_eq!(a.source_ids, b.source_ids);
        assert_eq!(a.source_ids.len(), 2);
        assert!(identify(&ink[..1]).is_none());
        ink[1] = rail(2, -4.);
        assert!(identify(&ink).is_none());
    }

    #[test]
    fn ring_needs_opposed_pairs_of_four_radial_leaves() {
        let mid = p(30., 0.);
        let mut s = vec![ink(
            0,
            Shape::Arc {
                center: mid,
                radius: 30.,
                start_angle: 0.,
                sweep: TAU,
            },
        )];
        let identify = |s: &[Primitive]| classify(s, p(0., 0.), p(60., 0.), 10.);
        for i in 1..=4 {
            let a = (i as f64 - 0.5) * FRAC_PI_2;
            s.push(line(i, mid, mid + p(a.cos(), a.sin()) * 30.));
        }
        assert_eq!(identify(&s).unwrap().operation, "Revolving");
        assert!(identify(&s[1..]).is_none());
        assert!(identify(&s[..4]).is_none());
    }
}
