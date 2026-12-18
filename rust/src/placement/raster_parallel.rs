//! Only unobstructed sampled columns may add material. Never join across a
//! mask, complete the other sides of a room, or invent an opening.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::{
    input::raster::parallel,
    model::{BodyEvidence, PageScan, Wall},
};
use std::borrow::Cow;

const PREFIX: &str = "parallel-strip:";
pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

fn derive(page: &PageScan) -> Result<Vec<(Wall, Vec<String>)>, String> {
    let Some(info) = page.pdf_input.as_ref() else {
        return Ok(vec![]);
    };
    let verified = parallel::verify(info, &page.primitives, [page.width, page.height])?;
    if verified.is_empty() {
        return Ok(vec![]);
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let obstacles = occupied(page, &ready);
    if obstacles.len().saturating_mul(verified.len()) > 2_000_000 {
        return Ok(vec![]);
    }
    let mut out = vec![];
    for r in verified {
        let rect = corners(r.start, r.end, r.width);
        let wall = Wall {
            id: format!("{PREFIX}{}:{}", page.page_number, out.len() + 1),
            page: page.page_number,
            start: r.start,
            end: r.end,
            thickness: r.width,
            source_ids: r.images,
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: false,
        };
        if obstacles
            .iter()
            .any(|o| overlaps(rect, o.outline, 1e-8) || beside_ready_wall(&wall, o.outline))
        {
            continue;
        }
        out.push((wall, r.support));
    }
    Ok(out)
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let additions = derive(page)?;
    if additions.is_empty() {
        return Ok(());
    }
    let ds = page
        .placement_decisions
        .as_mut()
        .ok_or("missing parallel raster decisions")?;
    if ds.len() != page.walls.len() {
        return Err("unaligned raster decisions".into());
    }
    for (w, support_source_ids) in additions {
        ds.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedParallelStrip,
            component_id: format!("p{}:{}", page.page_number, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
        page.semantics
            .routing
            .push(crate::semantics::wall_route(&w));
        page.walls.push(w);
    }
    Ok(())
}
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let proof = page
        .pdf_input
        .as_ref()
        .is_some_and(|i| !i.raster_parallel_strips.is_empty());
    if proof && !enabled {
        return Err("parallel raster strips require scan v63 or newer".into());
    }
    if proof && !page.walls.iter().any(is_stock) && !derive(page)?.is_empty() {
        return Err("missing measured parallel wall".into());
    }
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |_| false,
        append,
        "invalid parallel wall placement",
    )
}
