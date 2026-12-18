//! Recover measured sections on empty sheets. A rotated, independently
//! double-faced divider can coexist with separately verified return profiles.
//! Keep the initial observations and all review decisions intact. Replay the
//! same pass against the final opening inventory before undoing older passes.
use super::{
    PageScan, Wall, WallDecision, WallReason, WallStatus, axis_resolution, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    grouped_hosts,
    masked_junction_stock::occupied,
    raster, repeated_hatch, semantic_faces,
};
use crate::model::{Point, Shape};
use std::borrow::Cow;
mod brochure;
mod divider;
mod fills;
#[cfg(test)]
mod tests;

const PREFIX: &str = "measured-section:";
type Row = (Wall, Vec<String>);
const LIMIT: usize = 2048;
const WORK: usize = 8_000_000;

fn proposals(page: &PageScan, initial: &[WallDecision], current: bool) -> Vec<Row> {
    let mut ds = initial.to_vec();
    if page
        .pdf_input
        .as_ref()
        .is_some_and(|i| i.route == crate::input::raster::PdfRoute::Raster)
    {
        raster::anchored::select_partition(page, &mut ds);
    } else {
        semantic_faces::select(page, &mut ds);
        if !ds.iter().any(|d| d.status == WallStatus::Ready) {
            repeated_hatch::select(page, &mut ds);
        }
    }
    let mut rows = vec![];
    for (w, d) in page.walls.iter().zip(&ds) {
        if d.status != WallStatus::Ready {
            continue;
        }
        let mut body = effective_wall(w, Some(d)).into_owned();
        if let Some(extent) = &d.placement_extent {
            body.source_ids.clone_from(&extent.source_ids);
        }
        rows.push((body, d.support_source_ids.clone()));
    }
    rows.extend(fills::select(page));
    if current {
        if page
            .pdf_input
            .as_ref()
            .is_some_and(|p| p.route == crate::input::raster::PdfRoute::Raster)
        {
            if rows.is_empty() {
                rows.extend(raster::anchored::thin_stock(page));
            }
        } else {
            rows.extend(semantic_faces::paired_strokes(page));
            if rows.is_empty() {
                rows.extend(brochure::select(page));
            }
            if rows.is_empty() {
                rows.extend(super::paired_fill::outlined(page));
            }
            if rows.is_empty() {
                rows.extend(fills::additional(page));
            }
        }
    }
    rows
}

fn derive(page: &PageScan) -> Vec<Row> {
    derive_version(page, true)
}
fn derive_version(page: &PageScan, current: bool) -> Vec<Row> {
    let Some(initial) = page.placement_decisions.as_deref() else {
        return vec![];
    };
    if page.pdf_input.is_none()
        || initial.len() != page.walls.len()
        || initial.len() > LIMIT
        || page.primitives.len() > 100_000
    {
        return vec![];
    }
    let ready = page
        .walls
        .iter()
        .zip(initial)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let mut rows = if ready.is_empty() {
        proposals(page, initial, current)
    } else if current
        && ready.len() == 1
        && ready[0].1.reason == WallReason::SupportedPhysicalEndpoints
        && divider::proof(page, &ready[0].0).is_some()
    {
        // An angled divider can get its second junction in only one
        // traversal order. Do not suppress independently proved profiles.
        fills::additional(page)
    } else {
        return vec![];
    };
    if current && ready.is_empty() && !rows.is_empty() {
        rows.extend(divider::select(page, initial));
    }
    if rows.is_empty() || rows.len() > LIMIT {
        return vec![];
    }
    let obstacles = occupied(page, &ready);
    if rows.len().saturating_mul(obstacles.len() + rows.len()) > WORK {
        return vec![];
    }
    let mut placed: Vec<Row> = vec![];
    for (mut w, mut proof) in rows {
        if w.curve.is_some()
            || w.thickness <= 0.
            || w.source_ids.is_empty()
            || proof.is_empty()
            || w.start.distance(w.end) <= 1e-6
        {
            continue;
        }
        let q = corners(w.start, w.end, w.thickness);
        if obstacles.iter().any(|o| overlaps(q, o.outline, 1e-7))
            || placed.iter().any(|(other, _)| {
                let r = corners(other.start, other.end, other.thickness);
                overlaps(q, r, 1e-7) || beside_ready_wall(&w, r)
            })
        {
            continue;
        }
        w.id = format!("{PREFIX}p{}:{}", page.page_number, placed.len() + 1);
        w.requires_review = true;
        proof.sort();
        proof.dedup();
        placed.push((w, proof));
    }
    placed
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    axis_resolution::record(page, derive(page), WallReason::SourceBoundedWallSection)
}
fn append_legacy(page: &mut PageScan) -> Result<(), String> {
    axis_resolution::record(
        page,
        derive_version(page, false),
        WallReason::SourceBoundedWallSection,
    )
}
#[cfg(test)]
fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    rewind_version(page, enabled, true)
}
pub(crate) fn rewind_version(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    current: bool,
) -> Result<(), String> {
    grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| !derive_version(p, current).is_empty(),
        if current { append } else { append_legacy },
        "wall sections disagree with the source faces, visible material or openings",
    )
}
