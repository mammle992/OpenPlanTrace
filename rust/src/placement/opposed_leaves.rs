//! A pair of door leaves opening away from each other can vote for a
//! fictitious thick wall. Only the two continuous, independently inked
//! partition faces between the swings may become material.
use super::{
    WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    framed_stock::{obstructs, orient},
    masked_junction_stock::occupied,
};
use crate::{
    finish_visibility::VisibilityStatus,
    model::{BodyEvidence, PageScan, Point, Primitive, Shape, Wall, segment_iter},
};
use std::collections::{HashMap, HashSet};

type Row = (Wall, Vec<String>);
fn plain(p: &Primitive) -> bool {
    p.layer.is_none()
        && p.layer_category_override.is_none()
        && p.id.starts_with("pdf:")
        && !p.id.contains(":clip:")
}
fn unique<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let a = it.next()?;
    it.next().is_none().then_some(a)
}

struct Run {
    vertical: bool,
    t: f64,
    length: f64,
    origin: Point,
    sign: f64,
    pen: f64,
}
impl Run {
    // Frame the proof in wall thicknesses, looking from the paired jambs
    // towards the return. Reversing or mirroring the drawing is immaterial.
    fn at(&self, p: Point) -> Point {
        let d = orient(p - self.origin, self.vertical);
        Point::new(self.sign * d.x / self.t, d.y / self.t)
    }
    fn heavy(&self, p: &Primitive) -> bool {
        plain(p)
            && p.stroke_width
                .is_some_and(|w| (w / self.pen - 1.).abs() < 0.02)
    }
    fn along(&self, p: &Primitive) -> Option<(Point, Point)> {
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let (a, b) = (self.at(start), self.at(end));
        ((a.y - b.y).abs() < 1e-6).then_some(if a.x < b.x { (a, b) } else { (b, a) })
    }
    // A leaf can be the first stroke of the arc polyline or an independent
    // segment. Fit a monotone quarter circle about the actual hinge.
    fn arc(&self, p: &Primitive, hinge: Point, tip: Point, side: f64, leaf: &Primitive) -> bool {
        if !plain(p) || p.stroke_width != leaf.stroke_width {
            return false;
        }
        let Shape::Polyline {
            points,
            closed: false,
            filled: false,
        } = &p.shape
        else {
            return false;
        };
        if !(7..=64).contains(&points.len()) {
            return false;
        }
        let mut path: Vec<_> = points.iter().map(|&q| self.at(q)).collect();
        if path.last().unwrap().distance(tip) < 1e-5 || path.last().unwrap().distance(hinge) < 1e-5
        {
            path.reverse()
        }
        if p.id == leaf.id {
            if path[0].distance(hinge) > 1e-5 {
                return false;
            }
            path.remove(0);
        }
        if path.len() < 7 || path[0].distance(tip) > 1e-5 {
            return false;
        }
        let r = tip.x - hinge.x;
        let mut angle = 0.;
        for q in &path[1..] {
            let d = *q - hinge;
            let next = (d.y * side).atan2(d.x);
            if (d.norm() / r - 1.).abs() > 0.065 || next <= angle || next - angle > 0.35 {
                return false;
            }
            angle = next;
        }
        (angle - std::f64::consts::FRAC_PI_2).abs() < 0.07
    }
    fn prove(&self, page: &PageScan, leaves: [&Primitive; 2]) -> Option<Vec<String>> {
        let mut proof = vec![];
        let mut width = None;
        for leaf in leaves {
            if !plain(leaf) || !(0.12..0.4).contains(&(leaf.stroke_width? / self.pen)) {
                return None;
            }
            let (hinge, tip) = unique(segment_iter(&leaf.shape).filter_map(|(a, b)| {
                let (a, b) = (self.at(a), self.at(b));
                let (a, b) = if a.x < b.x { (a, b) } else { (b, a) };
                ((a.y - b.y).abs() < 1e-6
                    && (-0.6..-0.1).contains(&a.x)
                    && (0.8..1.65).contains(&a.y.abs())
                    && (3.0..8.0).contains(&(b.x - a.x))
                    && b.x < self.length * 0.45)
                    .then_some((a, b))
            }))?;
            let side = hinge.y.signum();
            if width
                .is_some_and(|(s, r): (f64, f64)| s == side || (r - (tip.x - hinge.x)).abs() > 0.1)
            {
                return None;
            }
            width = Some((side, tip.x - hinge.x));
            let arc = unique(
                page.primitives
                    .iter()
                    .filter(|p| self.arc(p, hinge, tip, side, leaf)),
            )?;
            proof.extend([leaf.id.clone(), arc.id.clone()]);
            // Two matched caps per swing must straddle the hinge plane
            // and span the entire thickness of its perpendicular jamb.
            for far in [false, true] {
                let cap = unique(page.primitives.iter().filter(|p| {
                    if !self.heavy(p) {
                        return false;
                    }
                    let Some((a, b)) = self.along(p) else {
                        return false;
                    };
                    let dy = side * (b.y - hinge.y);
                    let target = if far { tip.x - hinge.x } else { 0. };
                    b.x.abs() < 1e-6
                        && (-1.1..-0.4).contains(&a.x)
                        && (a.x * 0.5 - hinge.x).abs() < 0.1
                        && b.y * side > 0.52
                        && ((dy - target) * if far { 1. } else { -1. }) > 0.02
                        && (dy - target).abs() < 0.45
                }))?;
                proof.push(cap.id.clone());
            }
        }
        // At the far end require the inside edge of nested rectangular
        // returns. Use the rings only for incidence, never as solid walls.
        let mut boxes = vec![];
        for p in &page.primitives {
            let Shape::Polyline {
                points,
                closed: true,
                filled: false,
            } = &p.shape
            else {
                continue;
            };
            if points.len() != 4 || !plain(p) {
                continue;
            }
            let q = |i: usize| self.at(points[i]);
            let (a, b) = (q(0), q(2));
            if a.x.min(b.x) > 0.
                || a.y.min(b.y) > -3.
                || a.y.max(b.y) < 3.
                || (0..4).any(|i| {
                    let v = q(i) - q((i + 1) % 4);
                    v.x.abs().min(v.y.abs()) > 1e-6 || v.norm() < 6.
                })
            {
                continue;
            }
            boxes.push((p, a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)));
        }
        let inner = unique(boxes.iter().filter(|b| (b.3 - self.length).abs() < 1e-6))?;
        let outer = unique(boxes.iter().filter(|b| {
            let gap = b.3 - inner.3;
            (0.55..1.8).contains(&gap)
                && [inner.1 - b.1, inner.2 - b.2, b.4 - inner.4]
                    .iter()
                    .all(|d| (d - gap).abs() < 0.05)
        }))?;
        proof.extend([inner.0.id.clone(), outer.0.id.clone()]);
        proof.sort_unstable();
        proof.dedup();
        Some(proof)
    }

    // The dimension ticks in a drafted partition can extend slightly past
    // its faces. A crossing stroke still needs a demonstrable drafting mark
    // (opposite diagonal ticks centred on its two intersections).
    fn clear(&self, page: &PageScan, wall: &Wall) -> bool {
        let mut ticks = vec![];
        let mut through = vec![];
        let mut labels = 0;
        for p in &page.primitives {
            let overlaps_box = |a: Point, b: Point| {
                obstructs(
                    wall,
                    (
                        Point::new(a.x.min(b.x), a.y.min(b.y)),
                        Point::new(a.x.max(b.x), a.y.max(b.y)),
                    ),
                    false,
                )
            };
            match &p.shape {
                Shape::Image { min, max } if overlaps_box(*min, *max) => return false,
                Shape::Arc { center, radius, .. } => {
                    let r = Point::new(*radius, *radius);
                    if overlaps_box(*center - r, *center + r) {
                        return false;
                    }
                }
                Shape::Polyline {
                    points,
                    filled: true,
                    ..
                } => {
                    let Some(&first) = points.first() else {
                        continue;
                    };
                    let (mut a, mut b) = (first, first);
                    for q in points {
                        a.x = a.x.min(q.x);
                        a.y = a.y.min(q.y);
                        b.x = b.x.max(q.x);
                        b.y = b.y.max(q.y);
                    }
                    if !overlaps_box(a, b) {
                        continue;
                    }
                    // Only tiny inset outlined glyphs beside a dimension
                    // may occupy the core. No masks, boxes or face cuts.
                    let (a, b) = (self.at(a), self.at(b));
                    if !plain(p)
                        || points.len() < 15
                        || points.len() > 128
                        || (b.x - a.x).abs() > 0.5
                        || a.y.abs().max(b.y.abs()) > 0.4
                        || a.x.min(b.x) < 0.5
                        || a.x.max(b.x) > self.length - 0.5
                    {
                        return false;
                    }
                    labels += 1;
                    if labels > 24 {
                        return false;
                    }
                    continue;
                }
                _ => {}
            }
            for (a, b) in segment_iter(&p.shape) {
                if !overlaps_box(a, b) {
                    continue;
                }
                if !plain(p)
                    || !matches!(p.shape, Shape::Line { .. })
                    || !p.stroke_width.is_some_and(|v| v > 0. && v < 0.4 * self.pen)
                {
                    return false;
                }
                let (a, b) = (self.at(a), self.at(b));
                let delta = b - a;
                let center = (a + b) * 0.5;
                if delta.y.abs() < 1e-6 && center.y.abs() < 0.05 && delta.x.abs() < 1.5 {
                    continue;
                }
                if delta.x.abs() < 1e-6 {
                    if a.y.min(b.y) < -0.49 && a.y.max(b.y) > 0.49 {
                        through.push(a.x);
                        if through.len() > 8 {
                            return false;
                        }
                    } else if a.y.abs().min(b.y.abs()) < 0.39 || a.y.signum() != b.y.signum() {
                        return false;
                    }
                } else if (center.y.abs() - 0.5).abs() < 0.04
                    && (0.3..0.65).contains(&delta.x.abs())
                    && (0.85..1.15).contains(&(delta.y / delta.x).abs())
                {
                    ticks.push(center);
                    if ticks.len() > 64 {
                        return false;
                    }
                } else {
                    return false;
                }
            }
        }
        through.iter().all(|x| {
            [-0.5, 0.5].iter().all(|y| {
                ticks
                    .iter()
                    .any(|p| (p.x - x).abs() < 0.04 && (p.y - y).abs() < 0.04)
            })
        }) && (labels == 0 || !through.is_empty())
    }
}

fn select(page: &PageScan) -> Option<Vec<Row>> {
    page.pdf_input.as_ref()?;
    let inv = page.finish_visibility.as_ref()?;
    let ds = page.placement_decisions.as_ref()?;
    if inv.revision != 1
        || inv.status != VisibilityStatus::Available
        || ds.len() != page.walls.len()
        || page.primitives.len() > 50_000
        || page.walls.len() > 4096
    {
        return None;
    }
    let competing = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(w, d)| {
            d.status == WallStatus::Review
                && d.reason == WallReason::OverlappingWallAxes
                && w.body == BodyEvidence::ParallelFaces
                && w.curve.is_none()
        })
        .map(|(w, _)| w)
        .collect::<Vec<_>>();
    if !(2..=256).contains(&competing.len()) {
        return None;
    }
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let index: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut work = 6_000_000usize;
    let mut cost = page.primitives.len() * 12;
    for p in &page.primitives {
        if let Shape::Polyline { points, .. } = &p.shape {
            cost = cost.checked_add(points.len())?;
        }
    }
    let mut candidates = vec![];
    for &w in &competing {
        let t = w.thickness;
        if t <= 0. || w.start.distance(w.end) < 10. * t || w.source_ids.len() > 64 {
            continue;
        }
        let v = (w.start.x - w.end.x).abs() < (w.start.y - w.end.y).abs();
        let (a, b) = (orient(w.start, v), orient(w.end, v));
        let (a, b) = if a.x < b.x { (a, b) } else { (b, a) };
        if (a.y - b.y).abs() > 1e-7 {
            continue;
        }
        let faces = w
            .source_ids
            .iter()
            .filter_map(|id| {
                let p = *index.get(id.as_str())?;
                let Shape::Line { start, end } = p.shape else {
                    return None;
                };
                let (s, e) = (orient(start, v), orient(end, v));
                if !plain(p)
                    || !(0.065..0.2).contains(&(p.stroke_width? / t))
                    || (s.x.min(e.x) - a.x).abs() > 1e-7
                    || (s.x.max(e.x) - b.x).abs() > 1e-7
                    || (s.y - e.y).abs() > 1e-7
                    || ((s.y - a.y).abs() - t * 0.5).abs() > 1e-7
                {
                    return None;
                }
                Some((p, s.y))
            })
            .collect::<Vec<_>>();
        if faces.len() != 2
            || faces[0].0.stroke_width != faces[1].0.stroke_width
            || (faces[0].1 - faces[1].1).abs() < 0.99 * t
        {
            continue;
        }
        let Some(leaf) = unique(competing.iter().copied().filter(|q| {
            let (s, e) = (orient(q.start, v), orient(q.end, v));
            (1.6..3.3).contains(&(q.thickness / t))
                && (s.y - a.y).abs() < 0.05 * t
                && (e.y - a.y).abs() < 0.05 * t
                && (3.0..8.0).contains(&((e.x - s.x).abs() / t))
                && s.x.min(e.x) < b.x
                && s.x.max(e.x) > a.x
        })) else {
            continue;
        };
        if leaf.source_ids.len() != 2 {
            continue;
        }
        let leaves = [
            *index.get(leaf.source_ids[0].as_str())?,
            *index.get(leaf.source_ids[1].as_str())?,
        ];
        let left = orient(leaf.start, v).x.min(orient(leaf.end, v).x) < a.x;
        let run = Run {
            vertical: v,
            t,
            length: (b.x - a.x) / t,
            origin: orient(if left { a } else { b }, v),
            sign: if left { 1. } else { -1. },
            pen: faces[0].0.stroke_width?,
        };
        work = work.checked_sub(cost)?;
        let Some(proof) = run.prove(page, leaves) else {
            continue;
        };
        let mut body = w.clone();
        body.start = orient(a, v);
        body.end = orient(b, v);
        body.source_ids = faces.iter().map(|f| f.0.id.clone()).collect();
        body.source_ids.sort_unstable();
        if proof
            .iter()
            .chain(&body.source_ids)
            .any(|id| excluded.contains(id))
            || !run.clear(page, &body)
        {
            continue;
        }
        candidates.push((body, proof));
    }
    if candidates.is_empty() {
        return None;
    }
    let ready = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let obstacles = occupied(page, &ready);
    work.checked_sub(
        candidates
            .len()
            .saturating_mul(candidates.len() + obstacles.len()),
    )?;
    let outlines = candidates
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect::<Vec<_>>();
    let mut rows = vec![];
    for (i, (mut w, proof)) in candidates.into_iter().enumerate() {
        let hit = |o| overlaps(outlines[i], o, 1e-8) || beside_ready_wall(&w, o);
        if obstacles.iter().any(|o| hit(o.outline))
            || outlines
                .iter()
                .enumerate()
                .any(|(j, &other)| i != j && hit(other))
        {
            continue;
        }
        w.id = format!("leaf-partition:{}:{}", page.page_number, rows.len() + 1);
        rows.push((w, proof));
    }
    Some(rows)
}

pub(super) fn derive(page: &PageScan) -> Vec<Row> {
    select(page).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finish_visibility::FinishVisibility;
    use std::f64::consts::FRAC_PI_2;

    fn fixture(vertical: bool, mirrored: bool, scale: f64) -> PageScan {
        let (mut p, mut decisions) = super::super::painted_junctions::tests::fixture(0., 1., false);
        p.objects.clear();
        p.rooms.clear();
        p.openings.clear();
        p.primitives.clear();
        let mut source = FinishVisibility::unavailable();
        source.status = VisibilityStatus::Available;
        p.finish_visibility = Some(source);
        let at = |x: f64, y: f64| {
            orient(
                Point::new(
                    300. + scale * x * if mirrored { -1. } else { 1. },
                    300. + scale * y,
                ),
                vertical,
            )
        };
        let id = |n| format!("pdf:p1:path:{n}:subpath:1");
        let mark = |n, pen, shape| Primitive {
            id: id(n),
            layer: None,
            layer_category_override: None,
            stroke_width: Some(pen * scale),
            shape,
        };
        let line = |n, pen, x, y, u, v| {
            mark(
                n,
                pen,
                Shape::Line {
                    start: at(x, y),
                    end: at(u, v),
                },
            )
        };
        p.primitives.extend([
            line(1, 1., 200., -5., 0., -5.),
            line(2, 1., 0., 5., 200., 5.),
        ]);
        for (n, s) in [(3, -1.), (7, 1.)] {
            let mut arc = (0..=10)
                .map(|j| {
                    let a = FRAC_PI_2 * j as f64 / 10.;
                    at(-3. + 40. * a.cos(), s * (11. + 40. * a.sin()))
                })
                .collect::<Vec<_>>();
            arc.reverse();
            p.primitives.extend([
                line(n, 0.25, -3., s * 11., 37., s * 11.),
                mark(
                    n + 1,
                    0.25,
                    Shape::Polyline {
                        points: arc,
                        closed: false,
                        filled: false,
                    },
                ),
                line(n + 2, 1., -6., 9. * s, 0., 9. * s),
                line(n + 3, 1., -6., 53. * s, 0., 53. * s),
            ]);
        }
        for (n, a) in [(11, 0.), (12, 10.)] {
            p.primitives.push(mark(
                n,
                1.,
                Shape::Polyline {
                    points: vec![
                        at(-100. - a, -100. - a),
                        at(200. + a, -100. - a),
                        at(200. + a, 100. + a),
                        at(-100. - a, 100. + a),
                    ],
                    closed: true,
                    filled: false,
                },
            ));
        }
        let mk = |n, a, b, t, i, j| Wall {
            id: format!("page:1:wall:{n}"),
            page: 1,
            start: at(a, 0.),
            end: at(b, 0.),
            thickness: t * scale,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            requires_review: true,
            source_ids: vec![id(i), id(j)],
        };
        p.walls = vec![mk(1, 0., 200., 10., 1, 2), mk(2, -3., 37., 22., 3, 7)];
        decisions.truncate(1);
        decisions.push(decisions[0].clone());
        for (d, w) in decisions.iter_mut().zip(&p.walls) {
            d.wall_id = w.id.clone();
            d.status = WallStatus::Review;
            d.reason = WallReason::OverlappingWallAxes;
        }
        p.placement_decisions = Some(decisions);
        p.pdf_input=Some(serde_json::from_value(serde_json::json!({
            "analysisRevision":2,"route":"vector","vectorPrimitiveCount":p.primitives.len(),"sourceImageIds":[],
            "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
        })).unwrap());
        p
    }

    #[test]
    fn exact_extent_survives_rotations_and_reversal() {
        for (v, r, k) in [
            (false, false, 1.),
            (true, false, 0.25),
            (true, true, 2.),
            (false, true, 1.),
        ] {
            let page = fixture(v, r, k);
            let rows = derive(&page);
            assert_eq!(rows.len(), 1);
            let (w, proof) = &rows[0];
            assert_eq!(w.thickness, 10. * k);
            assert_eq!(w.start.distance(w.end), 200. * k);
            assert_eq!(w.id, "leaf-partition:1:1");
            assert_eq!(w.source_ids, page.walls[0].source_ids);
            assert_eq!(proof.len(), 10);
            assert!(proof.windows(2).all(|w| w[0] < w[1]));
        }
    }

    #[test]
    fn independent_sweep_jamb_and_endpoint_required() {
        for i in 0..12 {
            let mut p = fixture(false, false, 1.);
            p.primitives.remove(i);
            assert!(derive(&p).is_empty(), "missing proof {i}");
        }
        let mut p = fixture(false, false, 1.);
        p.primitives[1].layer = Some("Furniture".into());
        assert!(derive(&p).is_empty());
        p.primitives[1].layer = None;
        p.primitives[5].stroke_width = Some(0.25);
        assert!(derive(&p).is_empty());
    }

    #[test]
    fn crossing_or_mask_vetoes_placement() {
        for shape in [
            Shape::Line {
                start: Point::new(390., 290.),
                end: Point::new(390., 310.),
            },
            Shape::Image {
                min: Point::new(340., 299.),
                max: Point::new(342., 302.),
            },
            Shape::Polyline {
                points: vec![
                    Point::new(390., 295.),
                    Point::new(400., 295.),
                    Point::new(400., 305.),
                ],
                closed: true,
                filled: true,
            },
        ] {
            let mut p = fixture(false, false, 1.);
            p.primitives.push(Primitive {
                id: "pdf:p1:path:100:subpath:1".into(),
                shape,
                layer: None,
                layer_category_override: None,
                stroke_width: Some(0.25),
            });
            assert!(derive(&p).is_empty());
        }
        let mut p = fixture(false, false, 1.);
        let mut other = p.walls[1].clone();
        other.id = "crossing".into();
        other.start = Point::new(400., 280.);
        other.end = Point::new(400., 320.);
        let ds = p.placement_decisions.as_mut().unwrap();
        let mut d = ds[1].clone();
        d.wall_id = other.id.clone();
        d.status = WallStatus::Ready;
        ds.push(d);
        p.walls.push(other);
        assert!(derive(&p).is_empty());
    }
}
