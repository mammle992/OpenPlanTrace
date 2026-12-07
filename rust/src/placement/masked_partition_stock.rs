//! Reconcile overlapping wall observations when a caption is the sole cover
//! on exact, independently outlined bearing material.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
    painted_rectangle,
};
use crate::model::{BodyEvidence, LayerKind, PageScan, Point, Primitive, Shape, Wall};
use std::collections::HashMap;

const MAX_WORK: usize = 2_000_000;

fn in_review(decision: &WallDecision) -> bool {
    decision.status == WallStatus::Review
        && decision.reason == WallReason::OverlappingWallAxes
        && decision.placement_extent.is_none()
        && decision.opening_ids.is_empty()
}

/// Require two independent wall-layer lines outside the paint, one at each
/// measured face. Coincident sketch strokes and room boundaries cannot qualify.
fn rails<'a>(
    body: &Wall,
    outline: &'a Wall,
    layer: &str,
    sources: &HashMap<&str, &'a Primitive>,
) -> Option<[&'a str; 2]> {
    let axis = (body.end - body.start).unit();
    let length = body.start.distance(body.end);
    let eps = (body.thickness * 3e-5).max(1e-7);
    let local = |p: Point| {
        let q = p - body.start;
        Point::new(q.dot(axis), axis.cross(q))
    };
    let [a, b] = [local(outline.start), local(outline.end)];
    let extension = 0.20 * body.thickness;
    if outline.body != BodyEvidence::ParallelFaces
        || outline.curve.is_some()
        || !outline.thickness.is_finite()
        || outline.thickness <= body.thickness + eps
        || outline.thickness > body.thickness + 2. * extension
        || a.y.abs().max(b.y.abs()) > eps
        || a.x.min(b.x).abs() > extension
        || (a.x.max(b.x) - length).abs() > extension
    {
        return None;
    }
    let mut faces = [None, None];
    for id in &outline.source_ids {
        let Some(&p) = sources.get(id.as_str()) else {
            continue;
        };
        if p.layer.as_deref() != Some(layer)
            || p.layer_category_override
                .is_some_and(|_| p.layer_kind() != LayerKind::Wall)
            || !id.contains(":path:")
            || id.contains(":clip:")
        {
            continue;
        }
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let [a, b] = [local(start), local(end)];
        let side = usize::from(a.y >= 0.);
        if (a.y.abs() - outline.thickness * 0.5).abs() <= eps
            && (b.y - a.y).abs() <= eps
            && a.x.min(b.x) <= eps
            && a.x.max(b.x) >= length - extension
        {
            faces[side].get_or_insert(id.as_str());
        }
    }
    Some([faces[0]?, faces[1]?])
}

fn original_body(wall: &Wall, paint: &Primitive) -> Option<[Point; 4]> {
    let stock = painted_rectangle(&paint.shape)?;
    let expected = corners(wall.start, wall.end, wall.thickness);
    let eps = (wall.thickness * 3e-5).max(1e-7);
    if wall.body != BodyEvidence::FilledBody
        || wall.curve.is_some()
        || !wall.thickness.is_finite()
        || wall.thickness <= 0.
        || !expected
            .iter()
            .all(|p| stock.iter().any(|q| q.distance(*p) <= eps))
    {
        return None;
    }
    Some(stock)
}

pub(crate) fn apply(page: &mut PageScan) -> Result<(), String> {
    let receipts = page
        .placement_paint_remainders
        .iter()
        .filter(|p| p.annotation_mask.is_some())
        .collect::<Vec<_>>();
    if receipts.is_empty() {
        return Ok(());
    }
    let Some(decisions) = page.placement_decisions.as_ref() else {
        return Err("annotated partition requires existing placement decisions".into());
    };
    if decisions.len() != page.walls.len() {
        return Err(
            "annotated partition placement inventory disagrees with wall observations".into(),
        );
    }
    let ready = page
        .walls
        .iter()
        .zip(decisions)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let occupied = occupied(page, &ready);
    if receipts
        .len()
        .saturating_mul(page.walls.len().saturating_add(4 * occupied.len()))
        > MAX_WORK
    {
        return Ok(());
    }
    let sources: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut proposals = Vec::new();
    for receipt in receipts {
        let Some(&paint) = sources.get(receipt.source_id.as_str()) else {
            continue;
        };
        let Some(layer) = paint.layer.as_deref() else {
            continue;
        };
        let mut owners =
            page.walls
                .iter()
                .zip(decisions)
                .enumerate()
                .filter_map(|(i, (wall, decision))| {
                    let [source] = wall.source_ids.as_slice() else {
                        return None;
                    };
                    if !in_review(decision) || source != &receipt.source_id {
                        return None;
                    }
                    Some((i, wall, original_body(wall, paint)?))
                });
        let Some((i, body, stock)) = owners.next() else {
            continue;
        };
        if owners.next().is_some() {
            continue;
        }
        let eps = (body.thickness * 3e-5).max(1e-7);
        if occupied
            .iter()
            .any(|o| overlaps(stock, o.outline, eps) || beside_ready_wall(body, o.outline))
        {
            continue;
        }
        let mut competing = page.walls.iter().zip(decisions).filter_map(|(w, d)| {
            if !in_review(d) {
                return None;
            }
            Some((w.id.clone(), rails(body, w, layer, &sources)?))
        });
        let Some((other, [left, right])) = competing.next() else {
            continue;
        };
        if competing.next().is_some() {
            continue;
        }
        let mut evidence = [receipt.source_id.clone(), left.to_owned(), right.to_owned()];
        evidence.sort_unstable();
        proposals.push((i, other, evidence, stock, eps));
    }
    let overlaps_another = |i: usize, stock: [Point; 4], eps: f64| {
        proposals
            .iter()
            .enumerate()
            .any(|(j, (_, _, _, other, _))| i != j && overlaps(stock, *other, eps))
    };
    let ambiguous: Vec<_> = proposals
        .iter()
        .enumerate()
        .map(|(i, (_, _, _, stock, eps))| overlaps_another(i, *stock, *eps))
        .collect();
    let decisions = page
        .placement_decisions
        .as_mut()
        .expect("placement decisions checked");
    for ((i, outline, evidence, _, _), conflict) in proposals.into_iter().zip(ambiguous) {
        if !conflict {
            let decision = &mut decisions[i];
            decision.status = WallStatus::Ready;
            decision.reason = WallReason::SourceBoundedAnnotatedPartition;
            decision.support_wall_ids = vec![outline];
            decision.support_source_ids = evidence.into();
        }
    }
    Ok(())
}
