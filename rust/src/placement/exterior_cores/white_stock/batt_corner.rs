//! Place measured short stock beside a finite wall and a matching window.
use super::*;
use crate::model::{OpeningEvidence, OpeningKind, Primitive};
use crate::placement::{
    exterior_cores::is_finite_batt,
    masked_junction_stock::{Obstacle, Ready},
};

type Sources<'a> = HashMap<&'a str, &'a Primitive>;

pub(super) fn placements(
    page: &PageScan,
    ready: &Ready<'_>,
    occupied: &[Obstacle<'_>],
    added: &[(Wall, WallDecision)],
) -> Vec<(Wall, WallDecision)> {
    if !page
        .exterior_white_stock
        .iter()
        .any(|r| r.batt_corner.is_some())
    {
        return vec![];
    }
    let sources: Sources<'_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            crate::layers::named_exterior_wall(p)?;
            Some((p.id.as_str(), p))
        })
        .collect();
    let mut candidates = Vec::new();
    for (i, receipt) in page.exterior_white_stock.iter().enumerate() {
        let Some(proof) = &receipt.batt_corner else {
            continue;
        };
        if receipt
            .face_source_ids
            .iter()
            .chain(&receipt.facing_source_ids)
            .any(|id| !sources.contains_key(id.as_str()))
        {
            continue;
        }
        let Some(tile) = page
            .material_tiles
            .iter()
            .find(|t| t.id == proof.batt_source_id)
        else {
            continue;
        };
        let Some(mitre) = exterior_white_stock::batt_corner_outline(receipt, tile) else {
            continue;
        };
        let Some(([start, end], thickness)) = receipt.body() else {
            continue;
        };
        let mut mates = ready.iter().filter(|(w, d)| {
            is_finite_batt(w)
                && d.support_source_ids.contains(&tile.id)
                && tile.outline.iter().all(|p| {
                    corners(w.start, w.end, w.thickness)
                        .iter()
                        .any(|q| p.distance(*q) <= roundoff(w))
                })
        });
        let Some((mate, _)) = mates.next() else {
            continue;
        };
        if mates.next().is_some() {
            continue;
        }
        let mut wall = Wall {
            id: format!("{PREFIX}{}:{}", page.page_number, i + 1),
            page: page.page_number,
            start,
            end,
            thickness,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: receipt.face_source_ids.to_vec(),
            requires_review: true,
        };
        let eps = roundoff(&wall).max(roundoff(mate));
        let outline = corners(start, end, thickness);
        if occupied
            .iter()
            .any(|o| overlaps(outline, o.outline, eps) || overlaps(mitre, o.outline, eps))
            || added.iter().any(|(w, _)| {
                let band = corners(w.start, w.end, w.thickness);
                overlaps(outline, band, eps) || overlaps(mitre, band, eps)
            })
        {
            continue;
        }
        let axis = (end - start).unit();
        let m = mitre.into_iter().fold(Point::new(0., 0.), |sum, p| sum + p) * 0.25;
        let (rough, toward) = if (m - start).dot(axis) > 0. {
            (start, axis * -1.)
        } else {
            (end, axis)
        };
        let mut glazing = page.opening_evidence().filter(|o| {
            o.kind == OpeningKind::Window
                && matches!(
                    o.evidence,
                    OpeningEvidence::FiniteWindowAssembly
                        | OpeningEvidence::AuthoredWindowFrame
                        | OpeningEvidence::CompositeWindowFrame
                )
                && opening_matches(
                    o.start,
                    o.end,
                    &o.source_ids,
                    rough,
                    toward,
                    thickness,
                    eps,
                    &sources,
                )
        });
        let Some(opening) = glazing.next() else {
            continue;
        };
        if glazing.next().is_some() {
            continue;
        }
        wall.source_ids.sort();
        let mut support_source_ids = Vec::new();
        support_source_ids.extend(receipt.face_source_ids.iter().cloned());
        support_source_ids.extend(receipt.facing_source_ids.iter().cloned());
        support_source_ids.push(receipt.paint_source_id.clone());
        support_source_ids.push(tile.id.clone());
        support_source_ids.extend(proof.triangles.iter().map(|t| t.source_id.clone()));
        support_source_ids.extend(opening.source_ids.iter().cloned());
        support_source_ids.sort_unstable();
        support_source_ids.dedup();
        let decision = WallDecision {
            wall_id: wall.id.clone(),
            status: WallStatus::Ready,
            reason: REASON,
            component_id: format!("p{}:{}", page.page_number, wall.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            // Existing source-backed corner logic uses the exact solid edges.
            // A perpendicular arm cannot substitute as an aperture host.
            support_wall_ids: vec![],
            support_source_ids,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        };
        candidates.push((outline, wall, decision));
    }
    candidates
        .iter()
        .filter(|(a, wall, _)| {
            !candidates.iter().any(|(b, next, _)| {
                wall.id != next.id && overlaps(*a, *b, roundoff(wall).max(roundoff(next)))
            })
        })
        .map(|(_, w, d)| (w.clone(), d.clone()))
        .collect()
}

fn opening_matches(
    a: Point,
    b: Point,
    ids: &[String],
    rough: Point,
    axis: Point,
    width: f64,
    eps: f64,
    sources: &Sources<'_>,
) -> bool {
    let [u, v] = [a - rough, b - rough];
    let first = u.dot(axis).min(v.dot(axis));
    let span = (v - u).dot(axis).abs();
    if first < -eps
        || first > width * 0.5 + eps
        || span < 2. * width
        || (v - u).cross(axis).abs() > eps
        || u.cross(axis).abs() > 0.5 * width + eps
    {
        return false;
    }
    ids.iter()
        .filter_map(|id| sources.get(id.as_str()))
        .any(|p| {
            let Shape::Line { start, end } = p.shape else {
                return false;
            };
            let [c, d] = [start - rough, end - rough];
            let [s, t] = [c.cross(axis), d.cross(axis)];
            p.stroke_width.is_some_and(|w| w > 0. && w.is_finite())
                && (c.dot(axis) - first).abs().max((d.dot(axis) - first).abs()) <= eps
                && s.max(t).min(width * 0.5) - s.min(t).max(-width * 0.5) > width * 0.15
        })
}
