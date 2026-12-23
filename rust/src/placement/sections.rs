//! Final source-backed additions. Rebuild the same additions, in order, on
//! the saved observation set. A later hypothesis cannot displace older work.
use super::{
    PageScan, Wall, WallReason, WallStatus, axis_resolution, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    grouped_hosts,
    masked_junction_stock::occupied,
};
use std::borrow::Cow;

type Row = (Wall, Vec<String>);
type Selector = fn(&PageScan) -> Vec<Row>;
const LIMIT: usize = 2048;

fn compound(page: &PageScan) -> Vec<Row> {
    let Some(v) = &page.finish_visibility else {
        return vec![];
    };
    if v.compound_sections.is_empty() {
        return vec![];
    }
    let lookup: std::collections::HashMap<_, _> =
        page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    v.compound_sections
        .iter()
        .filter_map(|s| {
            let mut w = (**lookup.get(s.source_id.as_str())?).clone();
            if w.source_ids.len() != 2 || w.source_ids[0] == w.source_ids[1] {
                return None;
            }
            w.start = s.start;
            w.end = s.end;
            w.thickness = s.width;
            let proof = w.source_ids.clone();
            Some((w, proof))
        })
        .collect()
}

fn derive(page: &PageScan, reason: WallReason, revision: u8) -> Vec<Row> {
    let Some(initial) = page.placement_decisions.as_deref() else {
        return vec![];
    };
    let Some(pdf) = page.pdf_input.as_ref() else {
        return vec![];
    };
    if initial.len() != page.walls.len() || initial.len() > LIMIT || page.primitives.len() > 100_000
    {
        return vec![];
    }
    let raster = pdf.route == crate::input::raster::PdfRoute::Raster;
    let empty = !initial.iter().any(|d| d.status == WallStatus::Ready);
    let (prefix, select): (_, Selector) = match reason {
        WallReason::RepeatedLayerSection if empty && !raster && revision >= 78 => {
            ("layer-section:", super::nested_interiors::recover_v78)
        }
        WallReason::RepeatedLayerSection if empty && !raster => {
            ("layer-section:", super::nested_interiors::recover)
        }
        WallReason::CompoundWallSection if empty && !raster => ("compound-body:", compound),
        WallReason::SparseWallSection if empty && !raster && revision >= 86 => {
            ("sparse-body:", super::sparse_recovery::recover_v86)
        }
        WallReason::SparseWallSection if empty && !raster => {
            ("sparse-body:", super::sparse_recovery::recover)
        }
        WallReason::OverprintedCore if !raster => {
            ("overprinted-core:", super::overprinted_cores::recover)
        }
        WallReason::VerifiedWallSection if !empty && !raster => {
            ("verified-body:", super::verified_recovery::recover)
        }
        WallReason::OutlinedRasterSection if raster => (
            "outlined-raster:",
            super::raster::anchored::outlined::recover,
        ),
        _ => return vec![],
    };
    let rows = select(page);
    if rows.is_empty() || rows.len() > LIMIT {
        return vec![];
    }
    let ready = page
        .walls
        .iter()
        .zip(initial)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let obstacles = occupied(page, &ready);
    if rows.len().saturating_mul(obstacles.len() + rows.len()) > 8_000_000 {
        return vec![];
    }
    let mut placed: Vec<Row> = vec![];
    for (mut w, mut proof) in rows {
        if w.curve.is_some()
            || !w.start.finite()
            || !w.end.finite()
            || !w.thickness.is_finite()
            || w.thickness <= 0.
            || w.start.distance(w.end) <= 1e-6
            || w.source_ids.is_empty()
            || proof.is_empty()
        {
            continue;
        }
        let q = corners(w.start, w.end, w.thickness);
        if obstacles.iter().any(|o| {
            overlaps(q, o.outline, 1e-7) || o.host.is_some() && beside_ready_wall(&w, o.outline)
        }) || placed.iter().any(|(other, _)| {
            let r = corners(other.start, other.end, other.thickness);
            overlaps(q, r, 1e-7) || beside_ready_wall(&w, r)
        }) {
            continue;
        }
        w.id = format!("{prefix}p{}:{}", page.page_number, placed.len() + 1);
        w.requires_review = true;
        proof.sort_unstable();
        proof.dedup();
        placed.push((w, proof));
    }
    placed
}

type Step = (
    &'static str,
    WallReason,
    fn(&mut PageScan) -> Result<(), String>,
);
const STEPS: [Step; 5] = [
    ("compound-body:", WallReason::CompoundWallSection, |p| {
        record(p, WallReason::CompoundWallSection)
    }),
    ("sparse-body:", WallReason::SparseWallSection, |p| {
        record(p, WallReason::SparseWallSection)
    }),
    ("overprinted-core:", WallReason::OverprintedCore, |p| {
        record(p, WallReason::OverprintedCore)
    }),
    ("verified-body:", WallReason::VerifiedWallSection, |p| {
        record(p, WallReason::VerifiedWallSection)
    }),
    ("outlined-raster:", WallReason::OutlinedRasterSection, |p| {
        record(p, WallReason::OutlinedRasterSection)
    }),
];
fn record(page: &mut PageScan, reason: WallReason) -> Result<(), String> {
    axis_resolution::record(
        page,
        derive(page, reason, crate::model::CURRENT_REVISION),
        reason,
    )
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    for (_, _, add) in STEPS {
        add(page)?;
    }
    layers(page)
}
fn layers(page: &mut PageScan) -> Result<(), String> {
    record(page, WallReason::RepeatedLayerSection)
}
fn legacy_layers(page: &mut PageScan) -> Result<(), String> {
    let reason = WallReason::RepeatedLayerSection;
    axis_resolution::record(page, derive(page, reason, 77), reason)
}
pub(crate) fn rewind_layers(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    revision: u8,
) -> Result<(), String> {
    grouped_hosts::rewind_frames(
        page,
        enabled,
        "layer-section:",
        |p| !derive(p, WallReason::RepeatedLayerSection, revision).is_empty(),
        if revision >= 78 {
            layers
        } else {
            legacy_layers
        },
        "layered wall disagrees with surviving faces or measured frames",
    )
}
fn legacy_sparse(page: &mut PageScan) -> Result<(), String> {
    let reason = WallReason::SparseWallSection;
    axis_resolution::record(page, derive(page, reason, 85), reason)
}
pub(crate) fn rewind(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    revision: u8,
) -> Result<(), String> {
    for (prefix, reason, add) in STEPS.into_iter().rev() {
        grouped_hosts::rewind_frames(
            page,
            enabled,
            prefix,
            |p| !derive(p, reason, revision).is_empty(),
            if revision < 86 && reason == WallReason::SparseWallSection {
                legacy_sparse
            } else {
                add
            },
            "additional wall section disagrees with source, openings or visible placement",
        )?;
    }
    Ok(())
}
