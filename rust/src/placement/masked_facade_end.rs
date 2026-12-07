//! Place only the visible facade strip, leaving both visibility limits open.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::{
    input::masked_facade_end,
    model::{BodyEvidence, PageScan, Point, Wall},
    semantics::wall_route,
};
use std::{borrow::Cow, collections::BTreeSet};

const PREFIX: &str = "masked-facade-end:";
const REASON: WallReason = WallReason::SourceBoundedMaskedFacadeEnd;
const MAX_WORK: usize = 2_000_000;

pub(crate) fn is_stock(wall: &Wall) -> bool {
    wall.id.starts_with(PREFIX)
}

fn visibility_limits(wall: &Wall, eps: f64) -> [[Point; 4]; 2] {
    let along = (wall.end - wall.start).unit() * (2. * eps);
    [wall.start, wall.end].map(|at| corners(at - along, at + along, wall.thickness))
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    if page.masked_facade_ends.is_empty() {
        return Ok(());
    }
    if page.walls.iter().any(is_stock) {
        return Err("duplicate masked facade placement".into());
    }
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let occupied = occupied(page, &ready);
    if occupied
        .len()
        .saturating_mul(page.masked_facade_ends.len())
        .saturating_mul(8)
        > MAX_WORK
    {
        return Ok(());
    }
    let mut proposals = Vec::new();
    for (i, receipt) in page.masked_facade_ends.iter().enumerate() {
        let visible = masked_facade_end::verified(page, receipt)
            .ok_or("invalid masked facade placement evidence")?;
        let thickness = visible.outline[0].distance(visible.outline[3]);
        let id = format!("{PREFIX}{}:{}", page.page_number, i + 1);
        let source_ids = receipt
            .placement_source_ids()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let wall = Wall {
            id: id.clone(),
            page: page.page_number,
            start: visible.incomplete_backing_end,
            end: visible.mask_limited_end,
            thickness,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids,
            requires_review: false,
        };
        let eps = thickness * 1e-4;
        let ends = visibility_limits(&wall, eps);
        if occupied.iter().any(|o| {
            overlaps(visible.outline, o.outline, eps)
                || beside_ready_wall(&wall, o.outline)
                || ends.iter().any(|&end| overlaps(end, o.outline, eps))
        }) {
            continue;
        }
        let decision = WallDecision {
            wall_id: id.clone(),
            status: WallStatus::Ready,
            reason: REASON,
            component_id: format!("p{}:{id}", page.page_number),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: receipt
                .retained_source_ids()
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        };
        proposals.push((wall, decision, visible.outline));
    }
    let ambiguous = proposals
        .iter()
        .enumerate()
        .map(|(i, (wall, _, a))| {
            let eps = wall.thickness * 1e-4;
            proposals.iter().enumerate().any(|(j, (other, _, b))| {
                i != j
                    && (overlaps(*a, *b, eps)
                        || beside_ready_wall(wall, *b)
                        || visibility_limits(wall, eps)
                            .into_iter()
                            .any(|end| overlaps(end, *b, eps))
                        || visibility_limits(other, eps)
                            .into_iter()
                            .any(|end| overlaps(end, *a, eps)))
            })
        })
        .collect::<Vec<_>>();
    drop(occupied);
    drop(ready);
    let Some(decisions) = page.placement_decisions.as_mut() else {
        return Err("masked facade placement requires existing placement decisions".into());
    };
    for ((wall, decision, _), conflict) in proposals.into_iter().zip(ambiguous) {
        if conflict {
            continue;
        }
        page.semantics.routing.push(wall_route(&wall));
        page.walls.push(wall);
        decisions.push(decision);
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
        .ok_or("missing masked facade decisions")?;
    if decisions.len() != page.walls.len()
        || !page.walls[first..]
            .iter()
            .zip(&decisions[first..])
            .all(|(wall, d)| {
                is_stock(wall)
                    && d.status == WallStatus::Ready
                    && d.reason == REASON
                    && d.wall_id == wall.id
            })
    {
        return Err("masked facade walls must form a consecutive placement suffix".into());
    }
    let ids = page.walls[first..]
        .iter()
        .map(|w| w.id.clone())
        .collect::<BTreeSet<_>>();
    let base = page.to_mut();
    base.walls.truncate(first);
    base.placement_decisions
        .as_mut()
        .expect("placement decisions verified")
        .truncate(first);
    base.semantics
        .routing
        .retain(|r| !ids.contains(r.entity_id.as_str()));
    Ok(true)
}
