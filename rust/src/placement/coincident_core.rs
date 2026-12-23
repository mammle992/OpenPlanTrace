//! Two observations of one physical wall can share graph edges. A coincident
//! axis alone proves nothing. Require a surviving body and two independently
//! drawn faces along the entire proposed span, with measured ends.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
    painted_rectangle,
};
use crate::{
    finish_visibility::VisibilityStatus,
    model::{BodyEvidence, PageScan, Point, Primitive, Shape, Wall},
};
use std::collections::{BTreeSet, HashMap};

type Quad = [Point; 4];

fn bounds(points: Quad, origin: Point, axis: Point) -> (f64, f64) {
    let ts = points.map(|p| axis.dot(p - origin));
    (
        ts.into_iter().fold(f64::INFINITY, f64::min),
        ts.into_iter().fold(f64::NEG_INFINITY, f64::max),
    )
}

fn matches_body(w: &Wall, q: Quad, eps: f64) -> bool {
    let expected = corners(w.start, w.end, w.thickness);
    expected
        .iter()
        .all(|p| q.iter().any(|&v| p.distance(v) <= eps))
}

fn covers_face(a: Point, b: Point, from: Point, to: Point, eps: f64) -> bool {
    let axis = (to - from).unit();
    let [u, v] = [a - from, b - from];
    let [s, t] = [axis.dot(u), axis.dot(v)];
    axis.cross(u).abs() <= eps
        && axis.cross(v).abs() <= eps
        && s.min(t) <= eps
        && s.max(t) >= from.distance(to) - eps
}

// A return must actually meet a side of the strip at the measured end,
// turn away from its interior, and have the same gauge. A short return
// may be a jamb. It cannot establish both ends without a longer arm.
fn return_length(q: Quad, end: Point, outward: Point, width: f64, eps: f64) -> Option<f64> {
    let (lo, hi) = bounds(q, end, outward);
    let (left, right) = bounds(q, end, Point::new(-outward.y, outward.x));
    let half = width * 0.5;
    (lo.abs() <= eps
        && (hi - width).abs() <= eps
        && ((left - half).abs() <= eps || (right + half).abs() <= eps)
        && right - left >= 0.75 * width)
        .then_some(right - left)
}

fn cap(shape: &Shape, a: Point, b: Point, eps: f64) -> bool {
    let Shape::Line { start, end } = *shape else {
        return false;
    };
    (start.distance(a) <= eps && end.distance(b) <= eps)
        || (start.distance(b) <= eps && end.distance(a) <= eps)
}

fn support(
    page: &PageScan,
    by_id: &HashMap<&str, &Primitive>,
    visible: &[String],
    faces: &Wall,
    core: &Wall,
) -> Option<Vec<String>> {
    let [id] = core.source_ids.as_slice() else {
        return None;
    };
    let width = faces.thickness;
    let eps = 1e-6 * width;
    let long = faces.start.distance(faces.end);
    if visible.binary_search(id).is_err()
        || width <= 0.
        || long < 12. * width
        || (core.thickness - width).abs() > eps
        || faces.curve.is_some()
        || core.curve.is_some()
        || !(2..=32).contains(&faces.source_ids.len())
    {
        return None;
    }
    let paint = by_id.get(id.as_str())?;
    let q = painted_rectangle(&paint.shape)?;
    let axis = (faces.end - faces.start).unit();
    let (lo, hi) = bounds(q, faces.start, axis);
    if paint.layer.is_some()
        || !matches_body(core, q, eps)
        || lo > eps
        || hi < long - eps
        || [core.start, core.end]
            .iter()
            .any(|&p| axis.cross(p - faces.start).abs() > eps)
    {
        return None;
    }
    let [a, b, c, d] = corners(faces.start, faces.end, width);
    let mut sources = vec![id.clone()];
    for (from, to) in [(a, b), (d, c)] {
        let source = faces.source_ids.iter().find(|key| {
            by_id.get(key.as_str()).is_some_and(|p| {
                p.layer.is_none()
                    && matches!(p.shape,Shape::Line{start,end}
                if covers_face(start,end,from,to,eps))
            })
        })?;
        sources.push(source.clone());
    }
    let mut long_return = false;
    for (end, outward, u, v) in [(faces.start, axis * -1., a, d), (faces.end, axis, b, c)] {
        let turn = page
            .primitives
            .iter()
            .filter(|p| p.layer.is_none())
            .filter_map(|p| {
                let q = painted_rectangle(&p.shape)?;
                let len = return_length(q, end, outward, width, eps)?;
                Some((p, len))
            })
            .max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((p, len)) = turn {
            long_return |= len >= 3. * width && visible.binary_search(&p.id).is_ok();
            sources.push(p.id.clone());
        } else {
            // An independent cap is admissible only at a true end of the
            // painted body, never as a reason to split a longer rectangle.
            if core.start.distance(end).min(core.end.distance(end)) > eps {
                return None;
            }
            let p = page
                .primitives
                .iter()
                .find(|p| p.layer.is_none() && cap(&p.shape, u, v, eps))?;
            sources.push(p.id.clone());
        }
    }
    sources.sort_unstable();
    sources.dedup();
    (long_return && sources.len() == 5).then_some(sources)
}

pub(super) fn recover(page: &PageScan, decisions: &mut [WallDecision]) {
    let Some(v) = page.finish_visibility.as_ref() else {
        return;
    };
    let visible = &v.visible_core_ids;
    if v.status != VisibilityStatus::Available
        || visible.is_empty()
        || page.walls.len() != decisions.len()
        || page.walls.len() > 8192
    {
        return;
    }
    let index: HashMap<_, _> = page
        .walls
        .iter()
        .enumerate()
        .map(|(i, w)| (w.id.as_str(), i))
        .collect();
    let mut pairs = BTreeSet::new();
    let mut blocked = BTreeSet::new();
    for e in &page.edges {
        let pair = match e.wall_ids.as_slice() {
            [a, b] if e.opening_ids.is_empty() => index.get(a.as_str()).zip(index.get(b.as_str())),
            _ => None,
        };
        if let Some((&i, &j)) = pair {
            let (i, j) = if page.walls[i].body == BodyEvidence::ParallelFaces {
                (i, j)
            } else {
                (j, i)
            };
            if page.walls[i].body == BodyEvidence::ParallelFaces
                && page.walls[j].body == BodyEvidence::FilledBody
            {
                pairs.insert((i, j));
                continue;
            }
        }
        if e.wall_ids.len() > 1 || !e.opening_ids.is_empty() {
            blocked.extend(
                e.wall_ids
                    .iter()
                    .filter_map(|id| index.get(id.as_str()).copied()),
            );
        }
    }
    let mut owners = vec![0; page.walls.len()];
    for &(i, j) in &pairs {
        owners[i] += 1;
        owners[j] += 1;
    }
    pairs.retain(|&(i, j)| {
        [i, j].into_iter().all(|k| {
            let d = &decisions[k];
            owners[k] == 1
                && !blocked.contains(&k)
                && d.wall_id == page.walls[k].id
                && d.status == WallStatus::Review
                && d.reason == WallReason::OverlappingWallAxes
                && d.placement_extent.is_none()
                && d.opening_ids.is_empty()
        })
    });
    if pairs.is_empty() || pairs.len() > 256 {
        return;
    }
    let ready = page
        .walls
        .iter()
        .zip(decisions.iter())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let guards = occupied(page, &ready);
    let cost = page.primitives.len() * 4 + page.walls.len() + guards.len();
    if pairs.len().saturating_mul(cost) > 8_000_000 {
        return;
    }
    let by_id = page
        .primitives
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect::<HashMap<_, _>>();
    let mut accept = vec![];
    for (i, j) in pairs {
        let w = &page.walls[i];
        let Some(ids) = support(page, &by_id, visible, w, &page.walls[j]) else {
            continue;
        };
        let outline = corners(w.start, w.end, w.thickness);
        if guards.iter().any(|b| {
            overlaps(outline, b.outline, 1e-7)
                || (b.host.is_some() && beside_ready_wall(w, b.outline))
        }) {
            continue;
        }
        let axis = (w.end - w.start).unit();
        if page.walls.iter().enumerate().any(|(k, p)| {
            k != i
                && k != j
                && p.curve.is_none()
                && axis.cross((p.end - p.start).unit()).abs() < 1e-5
                && overlaps(outline, corners(p.start, p.end, p.thickness), 1e-7)
        }) {
            continue;
        }
        accept.push((i, j, ids, outline));
    }
    for (i, j, ids, q) in &accept {
        if accept
            .iter()
            .any(|(k, _, _, b)| i != k && overlaps(*q, *b, 1e-7))
        {
            continue;
        }
        let d = &mut decisions[*i];
        d.reason = WallReason::SourceBoundedCoincidentCore;
        d.status = WallStatus::Ready;
        d.support_wall_ids = vec![page.walls[*j].id.clone()];
        d.support_source_ids = ids.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{finish_visibility::FinishVisibility, model::Edge};

    fn sample(angle: f64, scale: f64) -> (PageScan, Vec<WallDecision>) {
        let (mut page, mut ds) =
            crate::placement::painted_junctions::tests::fixture(angle, scale, true);
        let axis = Point::new(angle.cos(), angle.sin());
        let n = Point::new(-axis.y, axis.x);
        let at = |x: f64, y: f64| Point::new(1000., 1000.) + (axis * x + n * y) * scale;
        page.primitives.truncate(1);
        page.primitives[0].layer = None;
        let mut push = |id: &str, shape| {
            page.primitives.push(Primitive {
                id: id.into(),
                layer: None,
                layer_category_override: None,
                stroke_width: None,
                shape,
            })
        };
        push(
            "outer",
            Shape::Line {
                start: at(190., 5.),
                end: at(0., 5.),
            },
        );
        push(
            "inner",
            Shape::Line {
                start: at(0., -5.),
                end: at(200., -5.),
            },
        );
        push(
            "cap",
            Shape::Line {
                start: at(0., -5.),
                end: at(0., 5.),
            },
        );
        push(
            "jamb",
            Shape::Polyline {
                points: vec![at(190., 5.), at(190., 45.), at(200., 45.), at(200., 5.)],
                closed: true,
                filled: true,
            },
        );
        let mut faces = page.walls[0].clone();
        faces.id = "faces".into();
        faces.start = at(0., 0.);
        faces.end = at(190., 0.);
        faces.body = BodyEvidence::ParallelFaces;
        faces.source_ids = vec!["inner".into(), "outer".into()];
        let mut decision = ds[0].clone();
        decision.wall_id = faces.id.clone();
        ds.push(decision);
        page.edges = vec![Edge {
            start_node: 0,
            end_node: 1,
            wall_ids: vec![faces.id.clone(), page.walls[0].id.clone()],
            opening_ids: vec![],
        }];
        page.walls.push(faces);
        let mut v = FinishVisibility::unavailable();
        v.status = VisibilityStatus::Available;
        v.visible_core_ids = vec!["jamb".into(), "main paint".into()];
        page.finish_visibility = Some(v);
        (page, ds)
    }

    #[test]
    fn shared_interval_only_even_when_reversed_rotated_or_scaled() {
        for (angle, scale) in [(0., 1.), (0.71, 0.4), (-2., 3.)] {
            let (page, mut d) = sample(angle, scale);
            let core = d[0].clone();
            recover(&page, &mut d);
            assert_eq!(d[0], core);
            assert_eq!(d[1].status, WallStatus::Ready);
            assert_eq!(d[1].reason, WallReason::SourceBoundedCoincidentCore);
            assert_eq!(d[1].support_source_ids.len(), 5);
            assert_eq!(d[1].support_wall_ids, [core.wall_id]);
            assert!(d[1].placement_extent.is_none());
            let old = d.clone();
            recover(&page, &mut d);
            assert_eq!(d, old);
        }
    }

    #[test]
    fn no_promotion_through_missing_ink_competitors_or_apertures() {
        for case in 0..9 {
            let (mut page, mut d) = sample(0., 1.);
            match case {
                0 => page
                    .finish_visibility
                    .as_mut()
                    .unwrap()
                    .visible_core_ids
                    .truncate(1),
                1 => page.edges[0].wall_ids.push("other".into()),
                2 => page.edges[0].opening_ids.push("glazing".into()),
                3 => page.walls[1].thickness *= 1.02,
                4 => page.walls[1].end.y += 0.1,
                5 => {
                    page.primitives.remove(1);
                }
                6 => {
                    page.primitives.remove(3);
                }
                7 => {
                    page.primitives.pop();
                }
                _ => {
                    let (_, _, mut door) = crate::openings::physical_jambs::tests::fixture();
                    door.start = Point::new(1070., 1000.);
                    door.end = Point::new(1090., 1000.);
                    page.openings.push(door);
                }
            }
            let before = d.clone();
            recover(&page, &mut d);
            assert_eq!(d, before, "case {case}");
        }
    }
}
