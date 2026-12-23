//! A partition drawn as two collinear runs interrupted by the full-width
//! tile of a transverse, jamb-capped wall. The three measured rectangles
//! must independently tessellate and have five exact outline strokes.
use super::{WallDecision, WallReason, WallStatus, effective_wall, overlap};
use crate::model::{BodyEvidence, LayerKind, PageScan, Point, Primitive, Shape, Wall};
use std::collections::HashMap;

fn eligible(p: &Primitive) -> bool {
    matches!(p.layer_kind(), LayerKind::Unknown | LayerKind::Wall)
}

// Corner masks in cyclic order. A union of four vertices alone would
// also accept triangles overlapping on a boundary rather than a diagonal.
fn tile(w: &Wall, ink: &HashMap<&str, &Primitive>) -> Option<[String; 2]> {
    let u = (w.end - w.start).unit();
    let n = Point::new(-u.y, u.x) * (w.thickness * 0.5);
    let corners = [w.start + n, w.end + n, w.end - n, w.start - n];
    let mut masks: [Option<&str>; 16] = [None; 16];
    for id in &w.source_ids {
        let p = ink.get(id.as_str())?;
        let Shape::Polyline {
            points,
            closed: true,
            filled: false,
        } = &p.shape
        else {
            continue;
        };
        if !eligible(p) || !(points.len() == 3 || points.len() == 4 && points[0] == points[3]) {
            continue;
        }
        let mut mask = 0usize;
        for q in &points[..3] {
            if let Some(i) = corners
                .iter()
                .position(|c| c.distance(*q) <= w.thickness * 1e-5)
            {
                mask |= 1 << i;
            }
        }
        if mask.count_ones() == 3 {
            let other = mask ^ if mask & 5 == 5 { 10 } else { 5 };
            if let Some(first) = masks[other] {
                return Some([String::from(first), id.clone()]);
            }
            masks[mask] = Some(id.as_str());
        }
    }
    None
}

fn stroke<'a>(ink: &'a [Primitive], a: Point, b: Point, eps: f64) -> Option<&'a Primitive> {
    ink.iter().find(|p| {
        let Shape::Line { start, end } = p.shape else {
            return false;
        };
        ((start.distance(a) <= eps && end.distance(b) <= eps)
            || (start.distance(b) <= eps && end.distance(a) <= eps))
            && eligible(p)
    })
}

fn intact(p: &Primitive) -> bool {
    p.stroke_width.is_some_and(|x| x.is_finite() && x > 0.)
}

// Match the opposite jamb and a swing about one of its corners. Only
// the end point is used, as a PDF arc may have been split for drafting.
fn doorway(ink: &[Primitive], tip: Point, u: Point, n: Point, t: f64) -> Option<[String; 3]> {
    // Separate door blocks can round differently under nested transforms.
    // Compare their marks within 0.1% of the gauge. Do not move the wall.
    let eps = t * 0.001;
    let cap = stroke(ink, tip - n, tip + n, eps)?;
    if !intact(cap) {
        return None;
    }
    for p in ink {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let mid = (start + end) * 0.5;
        let width = (mid - tip).dot(u);
        if !intact(p)
            || !eligible(p)
            || !(4.0..=12.0).contains(&(width / t))
            || (mid - tip).cross(u).abs() > eps
            || (start.distance(end) - t).abs() > eps
            || (start - end).dot(u).abs() > eps
        {
            continue;
        }
        for q in ink {
            let Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } = q.shape
            else {
                continue;
            };
            if (width - radius).abs() > 0.06 * t || !(0.45..=1.60).contains(&sweep.abs()) {
                continue;
            }
            for side in [n, n * -1.] {
                if center.distance(mid + side) < 0.06 * t
                    && [start_angle, start_angle + sweep].iter().any(|a| {
                        (center + Point::new(a.cos(), a.sin()) * radius).distance(tip + side)
                            < 0.06 * t
                    })
                {
                    return Some([cap.id.clone(), p.id.clone(), q.id.clone()]);
                }
            }
        }
    }
    None
}

fn clear(w: &Wall, ink: &[Primitive]) -> bool {
    let u = (w.end - w.start).unit();
    let len = w.start.distance(w.end);
    let eps = w.thickness * 1e-5;
    ink.iter().all(|p| {
        let bounds;
        let points: &[Point] = match &p.shape {
            Shape::Image { min, max } => {
                bounds = [
                    *min,
                    *max,
                    Point::new(min.x, max.y),
                    Point::new(max.x, min.y),
                ];
                &bounds
            }
            Shape::Polyline {
                points,
                filled: true,
                ..
            } => points,
            _ => return true,
        };
        // Conservative bounds, including overpaint of the exposed faces.
        points.iter().all(|a| (*a - w.start).dot(u) <= eps)
            || points.iter().all(|a| (*a - w.start).dot(u) >= len - eps)
            || points
                .iter()
                .all(|a| (*a - w.start).cross(u) <= -0.5 * w.thickness + eps)
            || points
                .iter()
                .all(|a| (*a - w.start).cross(u) >= 0.5 * w.thickness - eps)
    })
}

fn proof(
    ink: &[Primitive],
    branch: &Wall,
    a: &Wall,
    b: &Wall,
    root: Point,
    tip: Point,
) -> Option<Vec<String>> {
    let t = branch.thickness;
    let eps = t * 1e-5;
    let u = (tip - root).unit();
    let n = Point::new(-u.y, u.x) * (0.5 * t);
    let across = u * t;
    let joint = root + across * 0.5;
    let end = |w: &Wall, near: Point, side: Point| {
        if (w.thickness - t).abs() > eps {
            return None;
        }
        let q = if w.start.distance(near) <= eps {
            w.end
        } else if w.end.distance(near) <= eps {
            w.start
        } else {
            return None;
        };
        ((q - near).dot(side) > 0. && (q - near).dot(u).abs() <= eps).then_some(q - across * 0.5)
    };
    let left = end(a, joint + n, n)?;
    let right = end(b, joint - n, n * -1.)?;
    let faces = [
        stroke(ink, left, right, eps)?,
        stroke(ink, left + across, root + across + n, eps)?,
        stroke(ink, right + across, root + across - n, eps)?,
        stroke(ink, root + across + n, tip + n, eps)?,
        stroke(ink, root + across - n, tip - n, eps)?,
    ];
    // Require the continuous through-face and both jamb faces to retain
    // their full weight. A tick may retire one shorter, inside face only
    // if its actual filled material is independently certified intact.
    if !intact(faces[0])
        || !intact(faces[3])
        || !intact(faces[4])
        || !(intact(faces[1]) || intact(faces[2]))
    {
        return None;
    }
    let mut ids = faces.map(|p| p.id.clone()).to_vec();
    ids.extend(doorway(ink, tip, u, n, t)?);
    Some(ids)
}

pub(super) fn recover(page: &PageScan, decisions: &mut [WallDecision]) {
    let ink = &page.primitives;
    let Some(vis) = &page.finish_visibility else {
        return;
    };
    if vis.visible_junction_tiles.is_empty() {
        return;
    }
    if page.pdf_input.is_none()
        || ink.len() > 6000
        || page.walls.len() > 1024
        || !decisions
            .iter()
            .any(|d| d.reason == WallReason::ConnectedWallNeedsReview)
        || ink
            .iter()
            .map(|p| match &p.shape {
                Shape::Polyline { points, .. } => points.len(),
                _ => 0,
            })
            .sum::<usize>()
            > 80_000
    {
        return;
    }
    let sources = ink.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut candidates = vec![];
    for (i, (w, d)) in page.walls.iter().zip(decisions.iter()).enumerate() {
        if w.curve.is_some()
            || w.body != BodyEvidence::ParallelFaces
            || w.thickness <= 0.
            || w.start.distance(w.end) < 5. * w.thickness
            || d.status != WallStatus::Review
            || d.reason != WallReason::ConnectedWallNeedsReview
            || !d.opening_ids.is_empty()
            || d.placement_extent.is_some()
        {
            continue;
        }
        let Some(pair) = tile(w, &sources) else {
            continue;
        };
        if !vis.visible_junction_tiles.iter().any(|cell|
            matches!(cell.source_ids.as_slice(),[a,b] if a==&pair[0] && b==&pair[1] || a==&pair[1] && b==&pair[0])) {continue}
        if page
            .opening_evidence()
            .any(|o| overlap::aperture_crosses(w, o))
            || !clear(w, ink)
        {
            continue;
        }
        candidates.push((i, w, pair));
        if candidates.len() > 48 {
            return;
        }
    }
    for (i, branch, x) in &candidates {
        for (root, tip) in [(branch.start, branch.end), (branch.end, branch.start)] {
            for (j, a, y) in &candidates {
                if i == j || a.start.distance(root).min(a.end.distance(root)) > branch.thickness {
                    continue;
                }
                for (k, b, z) in &candidates {
                    if k == i || k == j {
                        continue;
                    }
                    let group = [*i, *j, *k];
                    if group
                        .iter()
                        .any(|&m| decisions[m].status != WallStatus::Review)
                    {
                        continue;
                    }
                    let Some(mut ids) = proof(ink, branch, a, b, root, tip) else {
                        continue;
                    };
                    if page.walls.iter().zip(decisions.iter()).any(|(w, d)| {
                        d.status == WallStatus::Ready
                            && [branch, a, b].iter().any(|q| {
                                overlap::parallel_bodies_overlap(q, &effective_wall(w, Some(d)))
                            })
                    }) {
                        continue;
                    }
                    ids.extend([x, y, z].into_iter().flatten().cloned());
                    ids.sort_unstable();
                    ids.dedup();
                    for m in group {
                        decisions[m].status = WallStatus::Ready;
                        decisions[m].reason = WallReason::SourceBoundedWallSection;
                        decisions[m].support_source_ids = ids.clone();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wall(start: Point, end: Point) -> Wall {
        Wall {
            id: String::new(),
            page: 1,
            start,
            end,
            thickness: 2.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["a".into(), "b".into()],
            requires_review: true,
        }
    }
    fn source(id: &str, shape: Shape) -> Primitive {
        Primitive {
            id: id.into(),
            layer: None,
            layer_category_override: None,
            stroke_width: Some(0.2),
            shape,
        }
    }
    #[test]
    fn complementary_triangles_only() {
        let p = Point::new;
        let w = wall(p(0., 0.), p(0., 20.));
        let tri = |id: &str, points| {
            source(
                id,
                Shape::Polyline {
                    points,
                    filled: false,
                    closed: true,
                },
            )
        };
        let a = tri("a", vec![p(-1., 0.), p(-1., 20.), p(1., 20.)]);
        let b = tri("b", vec![p(1., 20.), p(1., 0.), p(-1., 0.)]);
        let overlap = tri("b", vec![p(-1., 0.), p(-1., 20.), p(1., 0.)]);
        assert!(tile(&w, &HashMap::from([("a", &a), ("b", &b)])).is_some());
        assert!(tile(&w, &HashMap::from([("a", &a), ("b", &overlap)])).is_none());
        assert!(tile(&w, &HashMap::from([("a", &a)])).is_none());
    }

    #[test]
    fn oblique_joint_needs_all_faces_both_caps_and_swing() {
        let p = |x, y| Point::new(x * 0.8 - y * 0.6 + 7., x * 0.6 + y * 0.8 - 4.);
        let arm = wall(p(0., 0.), p(18., 0.));
        let a = wall(p(1., 1.), p(1., 24.));
        let b = wall(p(1., -16.), p(1., -1.));
        let mut ink = vec![];
        for (start, end) in [
            (p(0., -16.), p(0., 24.)),
            (p(2., 24.), p(2., 1.)),
            (p(2., -16.), p(2., -1.)),
            (p(2., 1.), p(18., 1.)),
            (p(18., -1.), p(2., -1.)),
            (p(18., -1.), p(18., 1.)),
            (p(30., 1.), p(30., -1.)),
        ] {
            ink.push(source(&ink.len().to_string(), Shape::Line { start, end }));
        }
        ink.push(source(
            "swing",
            Shape::Arc {
                center: p(30., 1.),
                radius: 12.,
                start_angle: (-0.6_f64).atan2(-0.8),
                sweep: 1.5,
            },
        ));
        let matches = |src: &[Primitive]| proof(src, &arm, &a, &b, arm.start, arm.end).is_some();
        assert!(matches(&ink));
        let mut erased = ink.clone();
        erased[3].stroke_width = None;
        assert!(!matches(&erased));
        for i in 0..ink.len() {
            let mut missing = ink.clone();
            missing.remove(i);
            assert!(!matches(&missing));
        }
        assert!(clear(&arm, &ink));
        ink.push(source(
            "overprint",
            Shape::Polyline {
                points: vec![p(4., -2.), p(4., 2.), p(6., 2.), p(6., -2.)],
                filled: true,
                closed: true,
            },
        ));
        assert!(!clear(&arm, &ink));
    }
}
