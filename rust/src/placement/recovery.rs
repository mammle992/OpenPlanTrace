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
pub(crate) mod framed_profiles;
pub(crate) mod junctions;
pub(crate) mod short_profiles;
#[cfg(test)]
mod tests;

const PREFIX: &str = "measured-section:";
type Row = (Wall, Vec<String>);
const LIMIT: usize = 2048;
const WORK: usize = 8_000_000;

fn proposals(
    page: &PageScan,
    initial: &[WallDecision],
    revision: u8,
    continuations: &mut Vec<Row>,
) -> Vec<Row> {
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
            repeated_hatch::select_version(page, &mut ds, continuations, revision >= 81);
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
    if revision >= 72 {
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
            if revision >= 82 && rows.is_empty() {
                rows.extend(framed_profiles::select(page));
                if revision >= 84 {
                    rows.extend(short_profiles::select(page, &rows));
                }
            }
        }
    }
    rows
}

#[cfg(test)]
fn derive(page: &PageScan) -> Vec<Row> {
    derive_version(page, crate::model::CURRENT_REVISION)
}
fn derive_version(page: &PageScan, revision: u8) -> Vec<Row> {
    let current = revision >= 72;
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
    // A first tiled T must not suppress the independent facade hatching
    // fallback. Replay the original reviews for proposal generation only.
    // Keep all three actual bodies as obstacles below, including the stem.
    let mut initial = Cow::Borrowed(initial);
    if revision >= 86
        && !ready.is_empty()
        && page
            .finish_visibility
            .as_ref()
            .is_some_and(|v| !v.visible_junction_tiles.is_empty())
        && ready.iter().all(|(w, d)| {
            d.reason == WallReason::SourceBoundedWallSection
                && !w.id.starts_with(PREFIX)
                && d.placement_extent.is_none()
        })
    {
        for d in initial
            .to_mut()
            .iter_mut()
            .filter(|d| d.status == WallStatus::Ready)
        {
            d.status = WallStatus::Review;
            d.reason = WallReason::ConnectedWallNeedsReview;
            d.support_source_ids.clear();
        }
    }
    let fallback = ready.is_empty() || matches!(&initial, Cow::Owned(_));
    let mut continuations = vec![];
    let mut rows = if fallback {
        proposals(page, &initial, revision, &mut continuations)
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
    if current && fallback && !rows.is_empty() {
        rows.extend(divider::select(page, &initial));
    }
    if rows.is_empty() || rows.len() > LIMIT {
        return vec![];
    }
    let obstacles = occupied(page, &ready);
    if rows.len().saturating_mul(obstacles.len() + rows.len()) > WORK {
        return vec![];
    }
    // Additional hatch runs must not displace any existing proposal, even
    // when the combined work would exceed the page budget.
    let prior = rows.len();
    let total = prior + continuations.len();
    if total <= LIMIT && total.saturating_mul(obstacles.len() + total) <= WORK {
        rows.extend(continuations);
    }
    let mut placed: Vec<Row> = vec![];
    for (index, (mut w, mut proof)) in rows.into_iter().enumerate() {
        if w.curve.is_some()
            || w.thickness <= 0.
            || w.source_ids.is_empty()
            || proof.is_empty()
            || w.start.distance(w.end) <= 1e-6
        {
            continue;
        }
        if index >= prior
            && !placed.iter().any(|(prev, _)| {
                prev.thickness == w.thickness
                    && (prev.start == w.start || prev.end == w.start)
                    && (prev.start - prev.end)
                        .unit()
                        .cross((w.end - w.start).unit())
                        .abs()
                        < 1e-7
                    && prev.source_ids.iter().any(|id| w.source_ids.contains(id))
            })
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
    if revision >= 83 && !placed.is_empty() {
        junctions::add_through(page, &obstacles, &mut placed);
    }
    placed
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    append_version(page, crate::model::CURRENT_REVISION)
}
fn append_v83(page: &mut PageScan) -> Result<(), String> {
    append_version(page, 83)
}
fn append_version(page: &mut PageScan, revision: u8) -> Result<(), String> {
    let prior = page.walls.len();
    axis_resolution::record(
        page,
        derive_version(page, revision),
        WallReason::SourceBoundedWallSection,
    )?;
    if page.walls.len() >= prior + 2 {
        repeated_hatch::corners::record(page);
        junctions::record(page);
    }
    Ok(())
}
fn append_v81(page: &mut PageScan) -> Result<(), String> {
    axis_resolution::record(
        page,
        derive_version(page, 81),
        WallReason::SourceBoundedWallSection,
    )
}
fn append_legacy(page: &mut PageScan) -> Result<(), String> {
    axis_resolution::record(
        page,
        derive_version(page, 71),
        WallReason::SourceBoundedWallSection,
    )
}
fn append_single_hatch(page: &mut PageScan) -> Result<(), String> {
    axis_resolution::record(
        page,
        derive_version(page, 80),
        WallReason::SourceBoundedWallSection,
    )
}
#[cfg(test)]
fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    rewind_version(page, enabled, crate::model::CURRENT_REVISION)
}
pub(crate) fn rewind_version(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    revision: u8,
) -> Result<(), String> {
    grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| !derive_version(p, revision).is_empty(),
        match revision {
            0..=71 => append_legacy,
            72..=80 => append_single_hatch,
            81 => append_v81,
            82..=83 => append_v83,
            _ => append,
        },
        "wall sections disagree with the source faces, visible material or openings",
    )
}
