//! Place two finite stocks and retain the original corner as graph evidence.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, overlaps},
    masked_junction_stock::{Obstacle, Ready, center, crosses, matching_ready, occupied},
};
use crate::{
    input::masked_facade_corner::{self, Receipt, Verified},
    model::{BodyEvidence, OpeningEvidence, OpeningKind, PageScan, Point, Wall},
    semantics::wall_route,
};
use std::{borrow::Cow, collections::BTreeSet};

const PREFIX: &str = "masked-facade-corner:";
const REASON: WallReason = WallReason::SourceBoundedMaskedFacadeCorner;
const MAX_WORK: usize = 2_000_000;

pub(crate) struct Joint {
    pub wall_ids: [String; 2],
    pub points: [Point; 3],
    pub source_ids: Vec<String>,
}

struct Candidate {
    walls: [Wall; 2],
    outlines: [[Point; 4]; 2],
    owners: [String; 2],
    joint: Joint,
}

pub(crate) fn is_stock(wall: &Wall) -> bool {
    wall.id.starts_with(PREFIX)
}

fn supports_signed_head(
    page: &PageScan,
    stem: &Wall,
    receipt: &Receipt,
    opening_end: Point,
    eps: f64,
) -> bool {
    let mut matching = page.openings.iter().filter(|o| {
        o.kind == OpeningKind::Door
            && o.evidence == OpeningEvidence::LayerlessDashedSwing
            && o.host_wall_ids.contains(&stem.id)
            && o.source_ids.contains(&receipt.stem_paint_source_id)
            && o.source_ids.contains(&receipt.stem_pens[0].source_id)
            && [o.start, o.end]
                .iter()
                .any(|p| p.distance(opening_end) <= eps)
    });
    matching.next().is_some() && matching.next().is_none()
}

fn spans(path: [Point; 3]) -> [[Point; 2]; 2] {
    [[path[0], path[1]], [path[1], path[2]]]
}

fn observe(
    page: &PageScan,
    receipt: &Receipt,
    proof: Verified,
    ready: &Ready<'_>,
    occupied: &[Obstacle<'_>],
    ordinal: usize,
) -> Option<Candidate> {
    let (head, _, width) = center(proof.existing_stem_outline);
    let eps = width * 1e-4;
    let stem = matching_ready(
        ready,
        WallReason::SourceBoundedDashedSwingStock,
        &receipt.stem_paint_source_id,
        proof.existing_stem_outline,
        eps,
    )?;
    let facade = matching_ready(
        ready,
        WallReason::SourceBoundedMaskedFacadeEnd,
        &receipt.facade_paint_source_id,
        proof.existing_facade_outline,
        eps,
    )?;
    if stem.id == facade.id || !supports_signed_head(page, stem, receipt, head, eps) {
        return None;
    }

    let prior_facade = page
        .masked_facade_ends
        .iter()
        .find(|r| r.paint_source_id == receipt.facade_paint_source_id)?;
    let stem_sources = std::iter::once(&receipt.stem_paint_source_id)
        .chain(receipt.stem_pens.iter().map(|p| &p.source_id));
    let facade_sources = std::iter::once(&receipt.facade_paint_source_id)
        .chain(prior_facade.face_pens.iter().map(|p| &p.source_id))
        .chain(prior_facade.backing_pens.iter().map(|p| &p.source_id))
        .chain(std::iter::once(&receipt.upstream_backer.source_id));
    let collect = |ids: BTreeSet<&String>| ids.into_iter().cloned().collect();
    let source_ids = [
        collect(stem_sources.collect()),
        collect(facade_sources.collect()),
    ];
    let outlines = [proof.stem_tail_outline, proof.facade_lead_outline];
    let walls = outlines
        .into_iter()
        .zip(source_ids)
        .enumerate()
        .map(|(i, (outline, source_ids))| {
            let (start, end, thickness) = center(outline);
            Wall {
                id: format!("{PREFIX}{}:{ordinal}:{}", page.page_number, i + 1),
                page: page.page_number,
                start,
                end,
                thickness,
                body: BodyEvidence::ParallelFaces,
                curve: None,
                source_ids,
                requires_review: false,
            }
        })
        .collect::<Vec<_>>()
        .try_into()
        .ok()?;
    let walls: [Wall; 2] = walls;

    if overlaps(outlines[0], outlines[1], eps)
        || occupied.iter().any(|o| {
            walls
                .iter()
                .zip(outlines)
                .any(|(w, b)| overlaps(b, o.outline, eps) || beside_ready_wall(w, o.outline))
                || (o.host != Some(stem.id.as_str())
                    && o.host != Some(facade.id.as_str())
                    && spans(proof.toe_path)
                        .iter()
                        .any(|&path| crosses(path, o.outline, eps)))
        })
    {
        return None;
    }
    let joint = Joint {
        wall_ids: [stem.id.clone(), walls[1].id.clone()],
        points: proof.toe_path,
        source_ids: proof.source_ids,
    };
    Some(Candidate {
        walls,
        outlines,
        owners: [stem.id.clone(), facade.id.clone()],
        joint,
    })
}

fn conflict(a: &Candidate, b: &Candidate) -> bool {
    if a.owners.iter().any(|owner| b.owners.contains(owner)) {
        return true;
    }
    let eps = a.walls[0].thickness.min(b.walls[0].thickness) * 1e-4;
    a.walls.iter().zip(a.outlines).any(|(w, own)| {
        b.outlines.iter().any(|&other| {
            overlaps(own, other, eps)
                || beside_ready_wall(w, other)
                || spans(a.joint.points)
                    .iter()
                    .any(|&path| crosses(path, other, eps))
                || spans(b.joint.points)
                    .iter()
                    .any(|&path| crosses(path, own, eps))
        })
    })
}

fn candidates(page: &PageScan) -> Vec<Candidate> {
    if page.masked_facade_corners.is_empty() {
        return vec![];
    }
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, d)| !is_stock(w) && d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let occupied = occupied(page, &ready);
    if page
        .primitives
        .len()
        .saturating_add(occupied.len().saturating_mul(12))
        .saturating_mul(page.masked_facade_corners.len())
        > MAX_WORK
    {
        return vec![];
    }
    let found = page
        .masked_facade_corners
        .iter()
        .enumerate()
        .filter_map(|(i, receipt)| {
            observe(
                page,
                receipt,
                masked_facade_corner::verified(page, receipt)?,
                &ready,
                &occupied,
                i + 1,
            )
        })
        .collect::<Vec<_>>();
    let ambiguous = found.iter().enumerate().map(|(i, one)| {
        found
            .iter()
            .enumerate()
            .any(|(j, other)| i != j && conflict(one, other))
    });
    let allowed = ambiguous.collect::<Vec<_>>();
    found
        .into_iter()
        .zip(allowed)
        .filter_map(|(candidate, ambiguous)| (!ambiguous).then_some(candidate))
        .collect()
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    if page.masked_facade_corners.is_empty() {
        return Ok(());
    }
    if page.walls.iter().any(is_stock) {
        return Err("duplicate masked facade corner placement".into());
    }
    let proposals = candidates(page);
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("masked facade corner requires existing placement decisions")?;
    for c in proposals {
        for wall in c.walls {
            let id = wall.id.clone();
            decisions.push(WallDecision {
                wall_id: id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("p{}:{id}", page.page_number),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: c.owners.to_vec(),
                support_source_ids: c.joint.source_ids.clone(),
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            });
            page.semantics.routing.push(wall_route(&wall));
            page.walls.push(wall);
        }
    }
    Ok(())
}

pub(crate) fn rewind_recovery(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let Some(first) = page.walls.iter().position(is_stock) else {
        return Ok(false);
    };
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing masked facade corner decisions")?;
    if decisions.len() != page.walls.len()
        || !(page.walls.len() - first).is_multiple_of(2)
        || !page.walls[first..]
            .iter()
            .zip(&decisions[first..])
            .all(|(w, d)| {
                is_stock(w)
                    && d.status == WallStatus::Ready
                    && d.reason == REASON
                    && d.wall_id == w.id
            })
    {
        return Err("masked facade corner walls must form a consecutive paired suffix".into());
    }
    let ids = page.walls[first..]
        .iter()
        .map(|w| w.id.clone())
        .collect::<BTreeSet<_>>();
    let base = page.to_mut();
    base.walls.truncate(first);
    base.placement_decisions
        .as_mut()
        .expect("checked placement decisions")
        .truncate(first);
    base.semantics
        .routing
        .retain(|r| !ids.contains(r.entity_id.as_str()));
    Ok(true)
}

pub(crate) fn joints(page: &PageScan) -> Vec<Joint> {
    if page.masked_facade_corners.is_empty() {
        return vec![];
    }
    // Both solids must have survived placement and replay. Compare the actual
    // walls so a guessed or moved endpoint cannot create a logical corner.
    candidates(page)
        .into_iter()
        .filter_map(|c| {
            c.walls
                .iter()
                .all(|w| page.walls.contains(w))
                .then_some(c.joint)
        })
        .collect()
}
