//! Project measured native storage-wall stock and evidence-only seats.
use super::{
    WallDecision, WallReason, WallStatus, exterior_piers,
    raster_narrow_course::{append_rows, occupied, occupied_except, ready_wall, replay_rows},
};
use crate::{
    input::raster::{self, VerifiedRasterTransverseCourse},
    model::{BodyEvidence, PageScan, Point, Wall},
};
use std::borrow::Cow;

const PREFIX: &str = "raster-transverse-course:";
const DESCRIPTION: &str = "raster transverse course";
const REASON: WallReason = WallReason::SourceBoundedRasterTransverseCourse;

fn verified(page: &PageScan) -> Result<Vec<VerifiedRasterTransverseCourse>, String> {
    let Some(info) = page.pdf_input.as_ref() else {
        return Ok(vec![]);
    };
    raster::verified_transverse_courses(info, &page.primitives, page.width, page.height)
}

fn anchors<'a>(page: &'a PageScan, p: &VerifiedRasterTransverseCourse) -> Option<[&'a Wall; 2]> {
    let west = ready_wall(
        page,
        (p.west.start, p.west.end, p.west.thickness),
        WallReason::SourceBoundedRasterJambReturn,
    )?;
    let east = ready_wall(
        page,
        (p.east.start, p.east.end, p.east.thickness),
        WallReason::SourceBoundedRasterCornerCourse,
    )?;
    Some([west, east])
}

fn path_clear(page: &PageScan, path: &[Point], ignored: &[&str]) -> bool {
    let eps = 64. * f64::EPSILON * page.width.max(page.height).max(1.);
    let stock = occupied_except(page, ignored);
    path.len() >= 2
        && path.iter().all(|p| p.finite())
        && path.windows(2).all(|q| {
            if q[0].distance(q[1]) <= eps {
                return true;
            }
            let trace = exterior_piers::corners(q[0], q[1], 8. * eps);
            !stock
                .iter()
                .any(|&p| exterior_piers::overlaps(trace, p, eps))
        })
}

fn observations(page: &PageScan) -> Result<Vec<(Wall, WallDecision)>, String> {
    let proofs = verified(page)?;
    if proofs.is_empty() {
        return Ok(vec![]);
    }
    let eps = 64. * f64::EPSILON * page.width.max(page.height).max(1.);
    let mut stock = occupied(page);
    let mut rows = Vec::new();
    for p in proofs {
        let Some([west, east]) = anchors(page, &p) else {
            continue;
        };
        let parts = [&p.head, &p.body];
        let extents = parts.map(|s| exterior_piers::corners(s.start, s.end, s.thickness));
        if extents
            .iter()
            .any(|&r| stock.iter().any(|&q| exterior_piers::overlaps(r, q, eps)))
            || exterior_piers::overlaps(extents[0], extents[1], eps)
            || !path_clear(page, &p.west_cap, &[west.id.as_str()])
            || !path_clear(page, &p.short_seat, &[])
            || !path_clear(page, &p.corner_seat, &[east.id.as_str()])
        {
            continue;
        }
        let n = page.page_number;
        for section in parts {
            let ordinal = rows.len() + 1;
            let id = format!("{PREFIX}{n}:{ordinal}");
            let wall = Wall {
                id: id.clone(),
                page: n,
                start: section.start,
                end: section.end,
                thickness: section.thickness,
                body: BodyEvidence::ParallelFaces,
                curve: None,
                source_ids: p.source_ids.clone(),
                requires_review: false,
            };
            let decision = WallDecision {
                wall_id: id,
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("p{n}:raster-transverse-course:{ordinal}"),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![west.id.clone(), east.id.clone()],
                support_source_ids: p.source_ids.clone(),
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            };
            rows.push((wall, decision));
        }
        stock.extend(extents);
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
        .is_some_and(|i| !i.raster_transverse_courses.is_empty());
    replay_rows(
        page,
        supported,
        receipt,
        PREFIX,
        DESCRIPTION,
        46,
        observations,
    )
}

pub(crate) struct TransverseContact {
    pub wall_ids: [String; 2],
    pub points: Vec<Point>,
    pub source_ids: Vec<String>,
}

pub(crate) fn contacts(page: &PageScan) -> Result<Vec<TransverseContact>, String> {
    let mut result = Vec::new();
    for p in verified(page)? {
        let Some([west, east]) = anchors(page, &p) else {
            continue;
        };
        let (Some(head), Some(body)) = (
            ready_wall(page, (p.head.start, p.head.end, p.head.thickness), REASON),
            ready_wall(page, (p.body.start, p.body.end, p.body.thickness), REASON),
        ) else {
            continue;
        };
        for ([first, second], points) in [
            ([west, head], p.west_cap),
            ([head, body], p.short_seat),
            ([body, east], p.corner_seat),
        ] {
            if path_clear(page, &points, &[first.id.as_str(), second.id.as_str()]) {
                result.push(TransverseContact {
                    wall_ids: [first.id.clone(), second.id.clone()],
                    points,
                    source_ids: p.source_ids.clone(),
                });
            }
        }
    }
    Ok(result)
}
