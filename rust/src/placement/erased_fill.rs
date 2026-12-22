//! Authored filled partitions need positive surviving paint. A named
//! layer and a supporting T junction cannot prove continuity through a cut.
use super::{
    WallDecision, WallReason, WallStatus, axis_resolution, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    grouped_hosts,
    masked_junction_stock::material_obstacles,
};
use crate::model::{BodyEvidence, PageScan, Shape, Wall};
use std::{borrow::Cow, collections::HashMap};

const PREFIX: &str = "visible-partition:";

pub(crate) fn demote(page: &PageScan, decisions: &mut [WallDecision]) {
    if page.pdf_input.is_none() {
        return;
    }
    let paint = page.placement_paint_ids.as_deref().unwrap_or_default();
    let junctions = page
        .finish_visibility
        .as_ref()
        .map(|v| v.unmasked_partition_ids.as_slice())
        .unwrap_or_default();
    let mut sources = None;
    for (wall, d) in page.walls.iter().zip(decisions) {
        // These selectors populate support_source_ids from the exact named
        // fill and, when both complete faces exist, all of their outline pens.
        if d.status != WallStatus::Ready
            || wall.body != BodyEvidence::FilledBody
            || !matches!(
                d.reason,
                WallReason::AuthoredFilledPartition
                    | WallReason::AuthoredPaintedAndOutlinedWall
                    | WallReason::SupportedPhysicalEndpoints
                    | WallReason::SupportedRoomBoundary
            )
            || d.support_source_ids.is_empty()
            || d.support_source_ids
                .iter()
                .any(|id| paint.binary_search(id).is_ok() || junctions.binary_search(id).is_ok())
        {
            continue;
        }
        // Independent complete faces may still establish the wall through an
        // interior overprint. Width receipts are retired on an erased pen.
        if d.support_source_ids.len() > 1 {
            let by_id = sources.get_or_insert_with(|| {
                page.primitives
                    .iter()
                    .map(|p| (p.id.as_str(), p))
                    .collect::<HashMap<_, _>>()
            });
            let mut intact = 0;
            let complete = d.support_source_ids.iter().all(|id| {
                let Some(p) = by_id.get(id.as_str()) else {
                    return false;
                };
                if matches!(
                    p.shape,
                    Shape::Line { .. } | Shape::Polyline { filled: false, .. }
                ) {
                    intact += 1;
                    p.stroke_width.is_some()
                } else {
                    true
                }
            });
            if complete && intact >= 2 {
                continue;
            }
        }
        d.status = WallStatus::Review;
        d.reason = if page.finish_visibility.as_ref().is_some_and(|v| {
            d.support_source_ids.iter().any(|id| {
                v.partition_cuts
                    .binary_search_by(|c| c.source_id.cmp(id))
                    .is_ok()
            })
        }) {
            WallReason::InterruptedPartition
        } else {
            WallReason::IncompletePhysicalSpan
        };
    }
}

type Row = (Wall, Vec<String>);

fn fragments(page: &PageScan) -> Vec<Row> {
    let Some(inventory) = &page.finish_visibility else {
        return vec![];
    };
    let Some(ds) = &page.placement_decisions else {
        return vec![];
    };
    if inventory.partition_cuts.is_empty()
        || page.walls.len() != ds.len()
        || ds.len() > 8192
        || !ds
            .iter()
            .any(|d| d.reason == WallReason::InterruptedPartition)
    {
        return vec![];
    }
    let ready = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let obstacles = material_obstacles(page, &ready);
    let widths: HashMap<_, _> = page
        .walls
        .iter()
        .map(|w| (w.id.as_str(), w.thickness))
        .collect();
    let mut openings = Vec::new();
    for o in page.opening_evidence() {
        let width = o
            .host_wall_ids
            .iter()
            .filter_map(|id| widths.get(id.as_str()).copied())
            .fold(1e-5, f64::max);
        // Never trim the actual aperture. Independently sampled swing tips
        // may stray a fraction of the leaf tolerance past the measured jamb.
        openings.push((corners(o.start, o.end, width), 1e-7));
        for swing in &o.swing_observations {
            let tol = swing.leaf_tolerance;
            openings.push((
                corners(swing.hinge, swing.closed_tip, (tol * 2.).max(1e-5)),
                (tol * 0.002).min(width * 0.0005).max(1e-7),
            ));
        }
    }
    let mut result: Vec<Row> = vec![];
    let mut work = 2_000_000usize;
    for (w, d) in page.walls.iter().zip(ds) {
        if d.reason != WallReason::InterruptedPartition
            || d.status != WallStatus::Review
            || w.body != BodyEvidence::FilledBody
            || w.curve.is_some()
            || d.placement_extent.is_some()
        {
            continue;
        }
        let mut proof = d.support_source_ids.iter().filter_map(|id| {
            let i = inventory
                .partition_cuts
                .binary_search_by(|c| c.source_id.cmp(id))
                .ok()?;
            inventory.partition_cuts.get(i)
        });
        let Some(cut) = proof.next() else { continue };
        if proof.next().is_some() || !w.source_ids.contains(&cut.source_id) {
            continue;
        }
        let body = corners(w.start, w.end, w.thickness);
        let Some(intervals) = cut.intervals(body[0], body[1], body[3]) else {
            continue;
        };
        let axis = (w.end - w.start).unit();
        for [start, end] in intervals {
            let Some(next) = work.checked_sub(obstacles.len() + openings.len() + result.len() + 1)
            else {
                return vec![];
            };
            work = next;
            let mut piece = w.clone();
            piece.start = w.start + axis * start;
            piece.end = w.start + axis * end;
            piece.source_ids = vec![cut.source_id.clone()];
            let strip = corners(piece.start, piece.end, piece.thickness);
            if openings.iter().any(|&(q, eps)| overlaps(strip, q, eps)) {
                continue;
            }
            if obstacles.iter().any(|o| {
                // The intact source already established perpendicular joins.
                // A same-axis neighbour or opening still vetoes the child.
                let cross = (o.outline[1] - o.outline[0]).unit();
                if o.host.is_some() && axis.dot(cross).abs() < 1e-6 {
                    return false;
                }
                overlaps(strip, o.outline, 1e-7)
                    || o.host.is_some() && beside_ready_wall(&piece, o.outline)
            }) || result.iter().any(|(other, _)| {
                let existing = corners(other.start, other.end, other.thickness);
                overlaps(strip, existing, 1e-7) || beside_ready_wall(&piece, existing)
            }) {
                continue;
            }
            piece.id = format!("{PREFIX}p{}:{}", page.page_number, result.len() + 1);
            piece.requires_review = true;
            result.push((piece, vec![cut.source_id.clone()]));
        }
    }
    result
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    axis_resolution::record(page, fragments(page), WallReason::VisiblePartitionFragment)
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    if enabled {
        crate::finish_visibility::validate_layer_requests(page)?;
    }
    grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| !fragments(p).is_empty(),
        append,
        "partition fragment disagrees with positive surviving paint or opening evidence",
    )
}
