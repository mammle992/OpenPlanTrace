//! These selectors run on the final unambiguous material, after placements
//! from conventional layered stock. Reproduce both in reverse at replay.
use super::{
    PageScan, Wall, WallDecision, WallReason, WallStatus, gray_strips, grouped_hosts,
    opposed_leaves,
};
use std::borrow::Cow;

pub(super) fn record(
    page: &mut PageScan,
    rows: Vec<(Wall, Vec<String>)>,
    reason: WallReason,
) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing axis decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("misaligned axis decisions".into());
    }
    for (w, support_source_ids) in rows {
        decisions.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason,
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
fn opposed(page: &mut PageScan) -> Result<(), String> {
    record(
        page,
        opposed_leaves::derive(page),
        WallReason::SourceBoundedOpposedLeaves,
    )
}
fn gray(page: &mut PageScan) -> Result<(), String> {
    record(
        page,
        gray_strips::derive(page),
        WallReason::SourceBoundedGrayStrip,
    )
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    opposed(page)?;
    gray(page)
}
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    grouped_hosts::rewind_frames(
        page,
        enabled,
        "neutral-strip:",
        |p| !gray_strips::derive(p).is_empty(),
        gray,
        "gray wall strip disagrees with observed fill and pens",
    )?;
    grouped_hosts::rewind_frames(
        page,
        enabled,
        "leaf-partition:",
        |p| !opposed_leaves::derive(p).is_empty(),
        opposed,
        "wall between door leaves disagrees with structural evidence",
    )
}
