//! Place finite material only after replaying the interrupted source course.
use super::{
    WallDecision, WallReason, WallStatus, exterior_piers,
    raster_narrow_course::{append_rows, occupied, ready_wall, replay_rows},
};
use crate::{
    input::raster,
    model::{BodyEvidence, PageScan, Wall},
};
use std::borrow::Cow;

const PREFIX: &str = "raster-interrupted-course:";
const DESCRIPTION: &str = "raster interrupted course";

fn observations(page: &PageScan) -> Result<Vec<(Wall, WallDecision)>, String> {
    let Some(info) = page.pdf_input.as_ref() else {
        return Ok(vec![]);
    };
    let proofs =
        raster::verified_interrupted_courses(info, &page.primitives, page.width, page.height)?;
    if proofs.is_empty() {
        return Ok(vec![]);
    }
    let eps = 64. * f64::EPSILON * page.width.max(page.height).max(1.);
    let mut existing = occupied(page);
    let mut rows = Vec::new();
    for p in proofs {
        let Some(turn) = ready_wall(
            page,
            (p.turn_start, p.turn_end, p.turn_thickness),
            WallReason::ConnectedRasterMaterialFaces,
        ) else {
            continue;
        };
        let footprint = exterior_piers::corners(p.start, p.end, p.thickness);
        if turn.source_ids != p.turn_sources
            || existing
                .iter()
                .any(|&q| exterior_piers::overlaps(footprint, q, eps))
        {
            continue;
        }
        let number = page.page_number;
        let ordinal = rows.len() + 1;
        let id = format!("{PREFIX}{number}:{ordinal}");
        let wall = Wall {
            id: id.clone(),
            page: number,
            start: p.start,
            end: p.end,
            thickness: p.thickness,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: p.source_ids.clone(),
            requires_review: false,
        };
        let decision = WallDecision {
            wall_id: id,
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedRasterInterruptedCourse,
            component_id: format!("p{number}:raster-interrupted-course:{ordinal}"),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![turn.id.clone()],
            support_source_ids: p.source_ids,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        };
        existing.push(footprint);
        rows.push((wall, decision));
    }
    Ok(rows)
}

pub(crate) fn append(page: &mut PageScan) -> Result<bool, String> {
    let rows = observations(page)?;
    append_rows(page, rows, DESCRIPTION)
}

pub(crate) fn before_replay(page: &PageScan, supported: bool) -> Result<Cow<'_, PageScan>, String> {
    let receipt = page
        .pdf_input
        .as_ref()
        .is_some_and(|i| !i.raster_interrupted_courses.is_empty());
    replay_rows(
        page,
        supported,
        receipt,
        PREFIX,
        DESCRIPTION,
        47,
        observations,
    )
}
