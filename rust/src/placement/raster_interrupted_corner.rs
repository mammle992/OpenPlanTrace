//! Graph-only corner between the measured stock and its existing Ready arm.
use super::{
    WallReason, WallStatus, exterior_piers,
    raster_narrow_course::{occupied_except, ready_wall},
};
use crate::{
    input::raster,
    model::{PageScan, Point},
};

pub(crate) struct InterruptedCornerSeat {
    pub wall_ids: [String; 2],
    pub points: [Point; 5],
    pub source_ids: Vec<String>,
}

fn path_clear(page: &PageScan, path: &[Point; 5], owners: [&str; 2]) -> bool {
    let margin = 64. * f64::EPSILON * page.width.max(page.height).max(1.);
    let unknown = occupied_except(page, &owners);
    path.iter().all(|p| p.finite())
        && path.windows(2).all(|p| {
            if p[0].distance(p[1]) <= margin {
                return true;
            }
            let line = exterior_piers::corners(p[0], p[1], 8. * margin);
            !unknown
                .iter()
                .any(|&q| exterior_piers::overlaps(line, q, margin))
        })
}

pub(crate) fn contacts(page: &PageScan) -> Result<Vec<InterruptedCornerSeat>, String> {
    let Some(info) = page.pdf_input.as_ref() else {
        return Ok(vec![]);
    };
    let Some(ready) = page.placement_decisions.as_deref() else {
        return Ok(vec![]);
    };
    let reason = WallReason::SourceBoundedRasterInterruptedCourse;
    if !ready
        .iter()
        .any(|d| d.status == WallStatus::Ready && d.reason == reason)
    {
        return Ok(vec![]);
    }
    let mut result = Vec::new();
    let rows =
        raster::verified_interrupted_courses(info, &page.primitives, page.width, page.height)?;
    for p in rows {
        let Some(points) = p.corner_seat else {
            continue;
        };
        let (Some(turn), Some(course)) = (
            ready_wall(
                page,
                (p.turn_start, p.turn_end, p.turn_thickness),
                WallReason::ConnectedRasterMaterialFaces,
            ),
            ready_wall(page, (p.start, p.end, p.thickness), reason),
        ) else {
            continue;
        };
        if turn.source_ids != p.turn_sources
            || course.source_ids != p.source_ids
            || !ready.iter().any(|d| {
                d.wall_id == course.id
                    && matches!(d.support_wall_ids.as_slice(), [id] if id == &turn.id)
            })
            || !path_clear(page, &points, [turn.id.as_str(), course.id.as_str()])
        {
            continue;
        }
        result.push(InterruptedCornerSeat {
            wall_ids: [turn.id.clone(), course.id.clone()],
            points,
            source_ids: p.source_ids,
        });
    }
    Ok(result)
}
