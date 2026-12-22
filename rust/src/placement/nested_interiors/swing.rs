//! Recognize a through-jamb box independently of candidate wall axes.
//! The box gives the two physical limits. A sampled swing and a separate
//! open leaf prove which face is the threshold. Never extend by the radius.
use crate::model::{LayerKind, PageScan, Point, Primitive, Shape};

type Observation = (Point, Point, Vec<String>);

pub(super) fn observations(page: &PageScan) -> Vec<Observation> {
    collect(&page.primitives)
}

fn eligible(p: &Primitive) -> bool {
    matches!(
        p.layer_kind(),
        LayerKind::Unknown | LayerKind::Door | LayerKind::Wall
    )
}

// A quarter turn has two possible circle centers. The signed progression
// and the radius of every sample distinguish the drawn quadrant from the
// opposite one, a folded polyline, a shallow bow or a three-quarter turn.
fn quarter(points: &[Point]) -> Option<Point> {
    if !(7..=129).contains(&points.len()) {
        return None;
    }
    let first = points[0];
    let last = points[points.len() - 1];
    let chord = last - first;
    let half = (first + last) * 0.5;
    for sign in [-1., 1.] {
        let center = half + Point::new(-chord.y, chord.x) * (sign * 0.5);
        let radius = first.distance(center);
        if !radius.is_finite() || radius <= 1e-8 {
            continue;
        }
        let mut prev = (first - center) * (1. / radius);
        if points[1..].iter().all(|&q| {
            let v = (q - center) * (1. / radius);
            let step = prev.cross(v) * sign;
            let ok = (v.dot(v) - 1.).abs() <= 0.016 && step > 0. && prev.dot(v) > 0.92;
            prev = v;
            ok
        }) {
            return Some(center);
        }
    }
    None
}

// Measure the two jamb midpoints. Require matching rebates on the closed
// side and a parallel back edge on the side away from the open leaf.
fn jambs(points: &[Point], pivot: Point, shut: Point, tip: Point) -> Option<(Point, Point)> {
    let corners = match points {
        [a, b, c, d] => [*a, *b, *c, *d],
        [a, b, c, d, e] if a == e => [*a, *b, *c, *d],
        _ => return None,
    };
    let r = pivot.distance(shut);
    let along = (shut - pivot).unit();
    let inward = (pivot - tip).unit();
    let tol = 0.006 * r;
    for i in 0..4 {
        let a = corners[i];
        let margin = (pivot - a).dot(along);
        if !(0.01 * r..=0.10 * r).contains(&margin) || (pivot - a).dot(inward).abs() > tol {
            continue;
        }
        for step in [1, 3] {
            let b = corners[(i + step) % 4];
            let c = corners[(i + 2) % 4];
            let d = corners[(i + 4 - step) % 4];
            let depth = (d - a).dot(inward);
            if (0.07 * r..=0.45 * r).contains(&depth)
                && (b - shut).dot(inward).abs() <= tol
                && ((b - shut).dot(along) - margin).abs() <= tol
                && (b - a).dot(inward).abs() <= tol
                && (d - a).dot(along).abs() <= tol
                && (c - b).distance(d - a) <= tol
            {
                return Some(((a + d) * 0.5, (b + c) * 0.5));
            }
        }
    }
    None
}

fn collect(primitives: &[Primitive]) -> Vec<Observation> {
    let mut out = Vec::new();
    // Fail closed instead of producing order-dependent partial observations.
    // Only actual quarter circles consume a whole-page symbol lookup.
    let mut budget = 8_000_000usize;
    for arc in primitives {
        let Shape::Polyline {
            points,
            closed: false,
            filled: false,
        } = &arc.shape
        else {
            continue;
        };
        let Some(center) = quarter(points) else {
            continue;
        };
        if !eligible(arc) {
            continue;
        }
        let Some(next) = budget.checked_sub(primitives.len()) else {
            return vec![];
        };
        budget = next;
        let first = points[0];
        let last = points[points.len() - 1];
        let tol = first.distance(center) * 0.006;
        // A symbol can draw both the open leaf and the closed leaf along
        // the box. Resolve their roles against the measured frame, without
        // depending on stroke order or treating both as separate doors.
        let mut leaves = [None; 2];
        let mut frame = None;
        for p in primitives {
            match &p.shape {
                Shape::Line { start, end } => {
                    let (pivot, tip) = if start.distance(center) <= tol {
                        (*start, *end)
                    } else if end.distance(center) <= tol {
                        (*end, *start)
                    } else {
                        continue;
                    };
                    let (index, shut) = if tip.distance(first) <= tol {
                        (0, last)
                    } else if tip.distance(last) <= tol {
                        (1, first)
                    } else {
                        continue;
                    };
                    if eligible(p) {
                        if leaves[index].is_some() {
                            leaves = [None; 2];
                            break;
                        }
                        leaves[index] = Some((p, pivot, tip, shut));
                    }
                }
                Shape::Polyline {
                    points,
                    closed: true,
                    filled: false,
                } => {
                    if (jambs(points, center, last, first).is_some()
                        || jambs(points, center, first, last).is_some())
                        && eligible(p)
                    {
                        if frame.is_some() {
                            frame = None;
                            break;
                        }
                        frame = Some((p, points))
                    }
                }
                _ => (),
            }
        }
        let Some((rect, corners)) = frame else {
            continue;
        };
        let mut matches = leaves
            .into_iter()
            .flatten()
            .filter_map(|(line, pivot, tip, shut)| {
                jambs(corners, pivot, shut, tip).map(|(a, b)| (line, a, b))
            });
        if let Some((line, a, b)) = matches.next()
            && matches.next().is_none()
        {
            out.push((a, b, vec![arc.id.clone(), line.id.clone(), rect.id.clone()]))
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(hand: f64, scale: f64) -> Vec<Primitive> {
        let at = |x: f64, y: f64| {
            Point::new(6., -7.)
                + Point::new(0.8 * x - 0.6 * y * hand, 0.6 * x + 0.8 * y * hand) * scale
        };
        let p = |id: &str, shape: Shape| Primitive {
            id: id.to_owned(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape,
        };
        let points = (0..=12)
            .map(|i| {
                let a = std::f64::consts::FRAC_PI_2 * i as f64 / 12.;
                at(a.cos(), a.sin())
            })
            .collect();
        vec![
            p(
                "box",
                Shape::Polyline {
                    points: vec![at(1.05, -0.2), at(-0.05, -0.2), at(-0.05, 0.), at(1.05, 0.)],
                    closed: true,
                    filled: false,
                },
            ),
            p(
                "leaf",
                Shape::Line {
                    start: at(0., 1.),
                    end: at(0., 0.),
                },
            ),
            p(
                "arc",
                Shape::Polyline {
                    points,
                    closed: false,
                    filled: false,
                },
            ),
        ]
    }

    #[test]
    fn measured_box_extends_past_both_leaf_limits() {
        for (hand, scale) in [(1., 12.), (-1., 150.)] {
            let mut parts = symbol(hand, scale);
            if hand < 0.
                && let Shape::Polyline { points, .. } = &mut parts[2].shape
            {
                points.reverse()
            }
            let hits = collect(&parts);
            assert_eq!(hits.len(), 1);
            let (start, end, ids) = &hits[0];
            assert!((start.distance(*end) - 1.1 * scale).abs() < 1e-8);
            assert!(
                start.distance(
                    Point::new(6., -7.)
                        + Point::new(-0.04 + 0.06 * hand, -0.03 - 0.08 * hand) * scale
                ) < 1e-8
            );
            assert_eq!(ids.as_slice(), ["arc", "leaf", "box"]);
        }
    }

    #[test]
    fn both_leaf_positions_select_open_stroke_from_frame() {
        let mut parts = symbol(-1., 30.);
        let mut shut = parts[1].clone();
        shut.id = "closed".into();
        shut.shape = Shape::Line {
            start: Point::new(6., -7.),
            end: Point::new(30., 11.),
        };
        parts.insert(0, shut);
        let hits = collect(&parts);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].2[1], "leaf");
        parts.remove(2);
        assert!(collect(&parts).is_empty());
    }

    #[test]
    fn reject_unproven_or_conflicting_doors() {
        for i in 0..3 {
            let mut parts = symbol(1., 28.);
            parts.remove(i);
            assert!(collect(&parts).is_empty());
        }
        let mut parts = symbol(1., 28.);
        parts[1].layer = Some("FURNITURE".into());
        assert!(collect(&parts).is_empty());
        let mut parts = symbol(1., 28.);
        if let Shape::Polyline { points, .. } = &mut parts[2].shape {
            points.swap(4, 5)
        }
        assert!(collect(&parts).is_empty());
        let mut parts = symbol(1., 28.);
        if let Shape::Polyline { points, .. } = &mut parts[0].shape {
            points[0].x += 1.
        }
        assert!(collect(&parts).is_empty());
        let mut parts = symbol(1., 28.);
        parts.push(parts[1].clone());
        assert!(collect(&parts).is_empty());
    }
}
