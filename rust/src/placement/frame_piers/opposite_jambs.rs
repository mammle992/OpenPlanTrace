//! A measured window can certify the short return to a door when the
//! opposite side is independently established by another window or by
//! a visible capped course. The hinge of a fitted swing may extend slightly
//! beyond the physical cap. Keep every guard intact and trim back to the
//! outside of the fitted sweep and the complete closed-leaf guard.
use super::super::masked_junction_stock::Obstacle;
use super::*;
use crate::model::{Opening, OpeningKind, SwingObservation};

fn clear(w: &Wall, obstacles: &[Obstacle<'_>], protected: &[Guard<'_>], accepted: &[Row]) -> bool {
    let outline = corners(w.start, w.end, w.thickness);
    let hits = |other| overlaps(outline, other, 1e-8) || beside_ready_wall(w, other);
    !protected.iter().any(|g| obstructs(w, g.0, false))
        && !obstacles.iter().any(|g| hits(g.outline))
        && !accepted
            .iter()
            .any(|(v, _)| hits(corners(v.start, v.end, v.thickness)))
}

pub(crate) fn setback(side: Point, tip: Point, swing: &SwingObservation) -> f64 {
    let chord = corners(swing.hinge, swing.closed_tip, 2. * swing.leaf_tolerance);
    chord
        .iter()
        .map(|&p| (p - tip).dot(side))
        .fold(0., f64::max)
}

fn trim(w: &mut Wall, side: Point, tip: Point, swing: &SwingObservation, limit: f64) -> Option<()> {
    let trim = setback(side, tip, swing);
    if trim > limit * w.thickness
        || swing.hinge.distance(tip) > 0.55 * w.thickness
        || (swing.hinge - swing.closed_tip).unit().dot(side) < 0.999
        || (swing.open_tip - tip).dot(side) > 0.
    {
        return None;
    }
    let (near, far) = if side.x + side.y > 0. {
        (&mut w.start, w.end)
    } else {
        (&mut w.end, w.start)
    };
    if near.distance(tip) > 1e-6 || (far - tip).dot(side) < w.thickness {
        return None;
    }
    *near = tip + side * trim;
    Some(())
}

// A single opening can have a long already-established course on the
// latch side. Require exact, directly visible outer AND stud closures,
// with the same four strokes continuing down the full placed body.
pub(crate) fn opposed(
    w: &Wall,
    proof: &[String],
    tip: Point,
    away: Point,
    cap: &(Point, Point, String),
    src: &HashMap<&str, &Primitive>,
) -> bool {
    if !super::super::framed_stock::is_stock(w)
        || w.source_ids.len() != 4
        || w.curve.is_some()
        || cap.0.distance(cap.1) <= 0.
        || (cap.0.distance(cap.1) - w.thickness).abs() > 1e-6
        || ((cap.0 + cap.1) * 0.5).distance(tip) > 1e-6
        || (cap.0 - cap.1).dot(away).abs() > 1e-6
        || ![w.start, w.end].iter().any(|&p| p.distance(tip) < 1e-6)
        || (w.start + w.end - tip * 2.).unit().dot(away) < 0.999999999
    {
        return false;
    }
    let Some(p) = src.get(cap.2.as_str()) else {
        return false;
    };
    let Some((group, false)) = p.layer.as_deref().and_then(role) else {
        return false;
    };
    let valid = |q: &Primitive, stud: bool| {
        q.layer_category_override.is_none()
            && q.layer.as_deref().and_then(role) == Some((group, stud))
            && q.stroke_width.is_some_and(|n| {
                if stud {
                    (0.01..0.06).contains(&(n / w.thickness))
                } else {
                    (0.065..0.2).contains(&(n / w.thickness))
                }
            })
    };
    if !valid(p, false)
        || !segment_iter(&p.shape)
            .any(|(a, b)| (a == cap.0 && b == cap.1) || (a == cap.1 && b == cap.0))
    {
        return false;
    }
    let mut inset = proof
        .iter()
        .filter_map(|id| src.get(id.as_str()))
        .filter(|q| valid(q, true))
        .flat_map(|q| segment_iter(&q.shape))
        .filter(|&(a, b)| {
            let (a, b) = (a - tip, b - tip);
            a.dot(away).abs().max(b.dot(away).abs()) <= 1e-6
                && a.cross(away) * b.cross(away) < 0.
                && [a, b]
                    .iter()
                    .all(|&q| (0.28..0.43).contains(&(q.cross(away).abs() / w.thickness)))
        });
    let Some((a, b)) = inset.next() else {
        return false;
    };
    if inset.next().is_some() {
        return false;
    }
    [(cap.0, false), (cap.1, false), (a, true), (b, true)]
        .into_iter()
        .all(|(q, stud)| {
            w.source_ids
                .iter()
                .filter_map(|id| src.get(id.as_str()))
                .any(|p| {
                    valid(p, stud)
                        && segment_iter(&p.shape).any(|(a, b)| {
                            let (a, b) = if a.distance(q) < b.distance(q) {
                                (a, b)
                            } else {
                                (b, a)
                            };
                            a.distance(q) < 1e-6
                                && (b - a).cross(away).abs() < 1e-6
                                && (b - a).dot(away) + 1e-6 >= w.start.distance(w.end)
                        })
                })
        })
}

struct Evidence<'a, 'b> {
    runs: &'a [(&'b Wall, Run<'b>)],
    rails: &'a [Rail<'b>],
    protected: &'a [Guard<'b>],
    obstacles: &'a [Obstacle<'b>],
    page: &'b PageScan,
}

impl Evidence<'_, '_> {
    fn side(
        &self,
        door: &Opening,
        cap: &(Point, Point, String),
        tip: Point,
        axis: Point,
        accepted: &[Row],
    ) -> Option<Row> {
        let t = cap.0.distance(cap.1);
        let vertical = axis.y.abs() > axis.x.abs();
        let high = axis.x + axis.y > 0.;
        let mut runs = self.runs.iter().filter(|(_, r)| {
            let end = orient(Point::new(if high { r.l } else { r.r }, r.y), vertical);
            r.vertical == vertical
                && r.ends[usize::from(high)].is_some()
                && r.ends[usize::from(!high)].is_none()
                && (r.t - t).abs() < 1e-6
                && end.distance(tip) < 1e-6
        });
        let &(host, run) = runs.next()?;
        if runs.next().is_some() {
            return None;
        }
        let width = |id: &str, a, b| crate::input::local_pen::width(self.page, id, a, b);
        let (mut wall, mut proof) = run.measure(host, self.rails, false, Some(&width))?;
        let single = door.swing_observations.len() == 1;
        if !proof.contains(&cap.2)
            || !self
                .rails
                .iter()
                .any(|q| q.id == cap.2 && !q.stud && q.visible(t))
            || !single
                && !self
                    .rails
                    .iter()
                    .any(|q| wall.source_ids.iter().any(|id| id == q.id) && !q.stud && q.visible(t))
        {
            return None;
        }
        let obs = door
            .swing_observations
            .iter()
            .find(|s| s.hinge.distance(tip) < t)?;
        if single {
            let l = orient(wall.start, vertical).x;
            let r = orient(wall.end, vertical).x;
            if !wall.source_ids.iter().all(|id| {
                self.rails.iter().any(|s| {
                    if s.id != id || s.vertical != vertical || s.a.x > l + 1e-6 || s.b.x < r - 1e-6
                    {
                        return false;
                    }
                    let mut q = *s;
                    let at = |x| orient(Point::new(x, s.at(x)), vertical);
                    q.pen = q.pen.or_else(|| width(id, at(l), at(r)));
                    q.visible(t)
                })
            }) {
                return None;
            }
        }
        trim(
            &mut wall,
            axis,
            tip,
            obs,
            if single { 0.05 } else { 0.0125 },
        )?;
        run.stop_at_ink(&mut wall, self.protected);
        if !clear(&wall, self.obstacles, self.protected, accepted) {
            return None;
        }
        proof.push(obs.arc_source_id.clone());
        proof.extend(obs.open_leaf_source_ids.iter().cloned());
        proof.sort_unstable();
        proof.dedup();
        Some((wall, proof))
    }
}

pub(super) fn extend(
    page: &PageScan,
    runs: &[(&Wall, Run<'_>)],
    rails: &[Rail<'_>],
    protected: &[Guard<'_>],
    obstacles: &[Obstacle<'_>],
    accepted: &mut Vec<Row>,
) {
    let mut doors = page
        .openings
        .iter()
        .filter(|o| {
            o.kind == OpeningKind::Door
                && o.evidence == OpeningEvidence::CappedLayeredSwing
                && matches!(o.swing_observations.len(), 1 | 2)
        })
        .peekable();
    if doors.peek().is_none() {
        return;
    }
    let src = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let evidence = Evidence {
        page,
        runs,
        rails,
        protected,
        obstacles,
    };
    let mut work = LIMIT;
    let mut proposals = vec![];
    for door in doors {
        let Some(left) = work.checked_sub(
            2 * (rails.len() * 20
                + runs.len()
                + protected.len() * 2
                + obstacles.len()
                + accepted.len()
                + page.walls.len()),
        ) else {
            return;
        };
        work = left;
        let Some([a, b]) = crate::openings::capped_layered::caps(door, &src) else {
            continue;
        };
        let axis = (door.end - door.start).unit();
        if axis.x.abs().min(axis.y.abs()) > 1e-9 {
            continue;
        }
        let Some(l) = evidence.side(door, &a, door.start, axis * (-1.), accepted) else {
            continue;
        };
        if door.swing_observations.len() == 1 {
            let Some(decisions) = page.placement_decisions.as_ref() else {
                return;
            };
            if page
                .walls
                .iter()
                .zip(decisions)
                .filter(|(w, d)| {
                    d.status == WallStatus::Ready
                        && d.reason == WallReason::SourceBoundedFramedStock
                        && opposed(w, &d.support_source_ids, door.end, axis, &b, &src)
                })
                .count()
                == 1
            {
                proposals.push(vec![l]);
            }
            continue;
        }
        let Some(r) = evidence.side(door, &b, door.end, axis, accepted) else {
            continue;
        };
        if (l.0.thickness - r.0.thickness).abs() < 1e-6 {
            proposals.push(vec![l, r]);
        }
    }
    if proposals
        .len()
        .saturating_mul(proposals.len())
        .saturating_mul(4)
        > work
    {
        return;
    }
    for (i, pair) in proposals.iter().enumerate() {
        if proposals
            .iter()
            .enumerate()
            .any(|(j, other)| i != j && pair.iter().any(|(w, _)| !clear(w, &[], &[], other)))
        {
            continue;
        }
        for (mut w, proof) in pair.clone() {
            w.id = format!("{PREFIX}{}:{}", page.page_number, accepted.len() + 1);
            accepted.push((w, proof));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stock(overrun: f64) -> (Wall, SwingObservation) {
        let (_, mut w, mut opening) = crate::openings::physical_jambs::tests::fixture();
        let mut obs = opening.swing_observations.remove(0);
        w.start = Point::new(10., 5.);
        w.end = Point::new(35., 5.);
        obs.hinge = Point::new(35. - overrun, 0.);
        obs.closed_tip = Point::new(75., 0.);
        obs.open_tip = Point::new(37., -40.);
        obs.leaf_tolerance = 2.5;
        (w, obs)
    }

    #[test]
    fn keep_fitted_hinge_out_of_both_the_core_and_faces() {
        let (mut w, obs) = stock(0.1);
        let chord = Obstacle {
            host: None,
            outline: corners(obs.hinge, obs.closed_tip, 2. * obs.leaf_tolerance),
        };
        assert!(!clear(&w, std::slice::from_ref(&chord), &[], &[]));
        let tip = w.end;
        assert!(trim(&mut w, Point::new(-1., 0.), tip, &obs, 0.0125).is_some());
        assert_eq!(w.end, Point::new(34.9, 5.));
        assert!(clear(&w, &[chord], &[], &[]));
        let opening = ((Point::new(17., 2.), Point::new(26., 8.)), None);
        assert!(!clear(&w, &[], &[opening], &[]));
        assert!(!clear(&w, &[], &[], &[(w.clone(), vec![])]));
    }

    #[test]
    fn no_clipping_to_fit_a_different_leaf_or_missing_stock() {
        for bad in 0..4 {
            let (mut w, mut obs) = stock(0.1);
            let tip = w.end;
            match bad {
                0 => obs.hinge.x -= 0.05,
                1 => obs.open_tip.x = 34.98,
                2 => obs.closed_tip.y += 4.,
                _ => w.end.x -= 0.01,
            }
            let before = w.end;
            assert!(trim(&mut w, Point::new(-1., 0.), tip, &obs, 0.0125).is_none());
            assert_eq!(w.end, before);
        }
    }

    #[test]
    fn single_leaf_needs_both_visible_caps_and_four_full_opposing_strokes() {
        let p = Point::new;
        let tip = p(10., 5.);
        let away = p(1., 0.);
        let panel = (p(10., 0.), p(10., 10.), String::from("cap"));
        let mut wall = stock(0.).0;
        wall.id = "framed-stock:1:10".into();
        wall.source_ids = ["t", "b", "x", "y"].map(String::from).to_vec();
        let src = |id: &str, stud: bool, start, end| Primitive {
            id: id.into(),
            layer: Some(if stud { "A-Stud" } else { "A-Wall" }.into()),
            stroke_width: Some(if stud { 0.25 } else { 1. }),
            layer_category_override: None,
            shape: Shape::Line { start, end },
        };
        let ink = [
            src("cap", false, panel.0, panel.1),
            src("inset", true, p(10., 1.5), p(10., 8.5)),
            src("t", false, panel.0, p(35., 0.)),
            src("b", false, p(35., 10.), panel.1),
            src("x", true, p(10., 1.5), p(35., 1.5)),
            src("y", true, p(10., 8.5), p(35., 8.5)),
        ];
        for i in 0..=ink.len() {
            let mut strokes = ink.clone();
            if let Some(p) = strokes.get_mut(i) {
                p.stroke_width = None;
            }
            let sources = strokes.iter().map(|p| (p.id.as_str(), p)).collect();
            assert_eq!(
                opposed(&wall, &["inset".into()], tip, away, &panel, &sources),
                i == ink.len()
            );
            assert!(!opposed(&wall, &[], tip, away, &panel, &sources));
        }
        let (mut arm, obs) = stock(0.45);
        let end = arm.end;
        assert!(trim(&mut arm, away * (-1.), end, &obs, 0.05).is_some());
        assert_eq!(arm.end.x, obs.hinge.x);
        let (mut arm, obs) = stock(0.501);
        assert!(trim(&mut arm, away * (-1.), end, &obs, 0.05).is_none());
    }
}
