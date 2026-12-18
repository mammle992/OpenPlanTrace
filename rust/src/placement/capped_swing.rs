//! Short returns at opposite ends of a measured swing opening.
//! A room polygon or snap to an infinite axis cannot certify these pieces.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{corners, overlaps},
    masked_junction_stock::material_obstacles,
};
use crate::{
    model::{BodyEvidence, LayerKind, OpeningEvidence, PageScan, Point, Primitive, Shape, Wall},
    openings,
};
use std::collections::HashMap;

fn joins(a: Point, b: Point, p: Point, q: Point, eps: f64) -> bool {
    (a.distance(p) <= eps && b.distance(q) <= eps) || (a.distance(q) <= eps && b.distance(p) <= eps)
}

fn outline(
    w: &Wall,
    at: Point,
    away: Point,
    lines: [&Primitive; 3],
    pen: f64,
) -> Option<[Point; 4]> {
    let t = w.thickness;
    let eps = t * 0.005;
    let len = w.start.distance(w.end);
    if w.body != BodyEvidence::ParallelFaces
        || w.curve.is_some()
        || w.start.distance(at) > eps
        || !(0.25..=1.5).contains(&(len / t))
        || !(0.06..=0.22).contains(&(pen / t))
        || (w.end - at).dot(away) <= 0.
        || (w.end - at).cross(away).abs() > eps
    {
        return None;
    }
    let rect = corners(w.start, w.end, t);
    let mut bits = 0;
    for p in lines {
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        if p.layer_kind() != LayerKind::Wall
            || p.layer != lines[0].layer
            || !p.stroke_width.is_some_and(|v| (v - pen).abs() < pen * 0.01)
        {
            return None;
        }
        for (k, (a, b)) in [(0, 1), (2, 3), (0, 3)].into_iter().enumerate() {
            if joins(start, end, rect[a], rect[b], eps) {
                bits |= 1 << k;
            }
        }
    }
    (bits == 7).then_some(rect)
}

pub(super) fn select(page: &PageScan, ds: &mut [WallDecision]) {
    if !page
        .openings
        .iter()
        .any(|o| o.evidence == OpeningEvidence::WallGapSwing && o.host_wall_ids.len() == 2)
    {
        return;
    }
    let walls: HashMap<_, _> = page
        .walls
        .iter()
        .enumerate()
        .map(|(i, w)| (w.id.as_str(), i))
        .collect();
    let src: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut pairs = Vec::new();
    for o in &page.openings {
        let [l, r] = o.host_wall_ids.as_slice() else {
            continue;
        };
        if o.evidence != OpeningEvidence::WallGapSwing
            || o.source_ids.len() != 8
            || o.physical_jambs.is_some()
        {
            continue;
        }
        let (Some(&i), Some(&j)) = (walls.get(l.as_str()), walls.get(r.as_str())) else {
            continue;
        };
        if i == j
            || [i, j].iter().any(|&k| {
                let d = &ds[k];
                d.status != WallStatus::Review
                    || d.reason != WallReason::ConnectedWallNeedsReview
                    || d.placement_extent.is_some()
                    || d.junction_node_ids.is_empty()
                    || d.opening_ids.as_slice() != std::slice::from_ref(&o.id)
            })
        {
            continue;
        }
        if !openings::layered_swing::measured_leaf(o, &src)
            || !openings::validate_swing_sources(o, &src)
        {
            continue;
        }
        let a = &page.walls[i];
        let b = &page.walls[j];
        let t = a.thickness;
        if (t - b.thickness).abs() > t * 0.01
            || !(4.0..=10.).contains(&(o.start.distance(o.end) / t))
        {
            continue;
        }
        let axis = (o.end - o.start).unit();
        let get = |w: &Wall| {
            let [p, q, r] = w.source_ids.as_slice() else {
                return None;
            };
            if !w.source_ids.iter().all(|id| o.source_ids.contains(id)) {
                return None;
            }
            Some([
                *src.get(p.as_str())?,
                *src.get(q.as_str())?,
                *src.get(r.as_str())?,
            ])
        };
        let (Some(left), Some(right)) = (get(a), get(b)) else {
            continue;
        };
        let Some(pen) = left[0].stroke_width else {
            continue;
        };
        if left[0].layer != right[0].layer {
            continue;
        }
        let (Some(x), Some(y)) = (
            outline(a, o.start, axis * (-1.), left, pen),
            outline(b, o.end, axis, right, pen),
        ) else {
            continue;
        };
        pairs.push(([i, j], [x, y], o));
    }
    if pairs.is_empty() {
        return;
    }
    let ready = page
        .walls
        .iter()
        .zip(ds.iter())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let solid = material_obstacles(page, &ready);
    let gaps = super::exterior_piers::aperture_guard(page);
    if pairs
        .len()
        .saturating_mul(solid.len() + gaps.len() + 2 * pairs.len())
        > 2_000_000
    {
        return;
    }
    let mut accepted = vec![];
    for (k, (indices, rects, o)) in pairs.iter().enumerate() {
        // Arc tips describe the door leaf, whose tolerance can project into
        // its own jamb. Recheck the true cap-to-cap interval for this door.
        let mut start = 0;
        for v in page.opening_evidence() {
            if v.id == o.id {
                break;
            }
            start += 1 + v.swing_observations.len();
        }
        if start + 1 >= gaps.len()
            || rects.iter().any(|r| {
                solid.iter().any(|s| overlaps(*r, s.outline, 1e-7))
                    || gaps
                        .iter()
                        .enumerate()
                        .any(|(m, &g)| m != start + 1 && overlaps(*r, g, 1e-7))
                    || pairs.iter().enumerate().any(|(m, (_, other, _))| {
                        m != k && other.iter().any(|b| overlaps(*r, *b, 1e-7))
                    })
            })
        {
            continue;
        }
        accepted.push((*indices, *o));
    }
    for (indices, o) in accepted {
        for i in indices {
            ds[i].status = WallStatus::Ready;
            ds[i].reason = WallReason::PairedSwingReturns;
            ds[i].support_source_ids = o.source_ids.clone();
        }
    }
}

#[test]
fn return_requires_both_rails_and_cap_each_with_visible_pen() {
    let p = Point::new;
    let mut w = Wall {
        id: "w".into(),
        page: 1,
        start: p(0., 0.),
        end: p(5., 0.),
        thickness: 8.,
        curve: None,
        body: BodyEvidence::ParallelFaces,
        requires_review: true,
        source_ids: vec![],
    };
    let mut lines = [
        (p(0., 4.), p(5., 4.)),
        (p(5., -4.), p(0., -4.)),
        (p(0., 4.), p(0., -4.)),
    ]
    .map(|(start, end)| Primitive {
        id: String::new(),
        layer: Some("A-Wall".into()),
        layer_category_override: None,
        stroke_width: Some(1.),
        shape: Shape::Line { start, end },
    });
    let valid = |w: &Wall, lines: &[Primitive; 3]| {
        outline(w, p(0., 0.), p(1., 0.), lines.each_ref(), 1.).is_some()
    };
    assert!(valid(&w, &lines));
    w.end.x = 6.;
    assert!(!valid(&w, &lines));
    w.end.x = 5.;
    lines[2].stroke_width = None;
    assert!(!valid(&w, &lines));
    lines[2] = lines[0].clone();
    assert!(!valid(&w, &lines));
}
