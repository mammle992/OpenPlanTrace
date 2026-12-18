//! Place only the still-visible parts of separately proven pixel strips.
//! All intervals are clipped inward. No endpoint may grow beyond its proof.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::{
    input::raster::{faint, solid},
    model::{BodyEvidence, PageScan, Point, Wall},
};
use std::borrow::Cow;
const PREFIX: &str = "pixel-profile:";
pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}
const LIMIT: usize = 2_000_000;

/// Remove the projection of each crossing body. Projecting all four corners
/// overestimates the cut at an oblique junction, leaving it open for review.
fn remaining(w: &Wall, occupied: &[[Point; 4]], min_widths: f64) -> Vec<[Point; 2]> {
    let area = corners(w.start, w.end, w.thickness);
    let axis = (w.end - w.start).unit();
    let length = w.start.distance(w.end);
    let eps = super::roundoff(w);
    let mut cuts = vec![];
    for &r in occupied {
        if !overlaps(area, r, eps) && !beside_ready_wall(w, r) {
            continue;
        }
        let t = r.map(|p| (p - w.start).dot(axis));
        let a = t.into_iter().fold(length, f64::min).max(0.);
        let b = t.into_iter().fold(0., f64::max).min(length);
        if b > a + eps {
            cuts.push((a, b));
        }
    }
    if cuts.is_empty() {
        return vec![[w.start, w.end]];
    }
    cuts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut lo: f64 = 0.;
    let mut out = vec![];
    for (a, b) in cuts.into_iter().chain([(length, length)]) {
        if a - lo >= min_widths * w.thickness {
            out.push([w.start + axis * lo, w.start + axis * a]);
        }
        lo = lo.max(b);
    }
    out
}

fn derive(page: &PageScan) -> Result<Vec<(Wall, WallReason, Vec<String>)>, String> {
    let Some(info) = page.pdf_input.as_ref() else {
        return Ok(vec![]);
    };
    if info.raster_solid_strips.is_empty() && info.raster_faint_strips.is_empty() {
        return Ok(vec![]);
    }
    let size = [page.width, page.height];
    let mut measured = solid::verify(info, &page.primitives, size)?
        .into_iter()
        .map(|r| (r, WallReason::SourceBoundedRasterSolid))
        .chain(
            faint::verify(info, &page.primitives, size)?
                .into_iter()
                .map(|r| (r, WallReason::SourceBoundedFaintFaces)),
        )
        .collect::<Vec<_>>();
    // Resolve the broad continuous body first, regardless of page rotation.
    measured.sort_by(|(a, _), (b, _)| {
        (b.width * b.start.distance(b.end)).total_cmp(&(a.width * a.start.distance(a.end)))
    });
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let mut taken = occupied(page, &ready)
        .into_iter()
        .map(|o| o.outline)
        .collect::<Vec<_>>();
    let mut out = vec![];
    let mut budget = LIMIT;
    for (r, why) in measured {
        if !r.start.finite()
            || !r.end.finite()
            || !r.width.is_finite()
            || r.width <= 0.
            || r.start.distance(r.end) <= 0.
        {
            return Err("invalid measured pixel wall extent".into());
        }
        let mut w = Wall {
            id: String::new(),
            page: page.page_number,
            start: r.start,
            end: r.end,
            thickness: r.width,
            source_ids: r.images,
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: false,
        };
        let Some(work) = budget.checked_sub(taken.len()) else {
            return Ok(vec![]);
        };
        budget = work;
        let min_widths = if why == WallReason::SourceBoundedRasterSolid
            && w.thickness >= page.width.min(page.height) * 0.02
        {
            1.5
        } else {
            3.
        };
        for [a, b] in remaining(&w, &taken, min_widths) {
            let Some(work) = budget.checked_sub(taken.len()) else {
                return Ok(vec![]);
            };
            budget = work;
            let rect = corners(a, b, w.thickness);
            w.start = a;
            w.end = b;
            if taken
                .iter()
                .any(|&q| overlaps(rect, q, super::roundoff(&w)) || beside_ready_wall(&w, q))
            {
                continue;
            }
            if out.len() >= 512 {
                return Ok(vec![]);
            }
            w.id = format!("{PREFIX}{}:{}", page.page_number, out.len() + 1);
            taken.push(rect);
            out.push((w.clone(), why, r.support.clone()));
        }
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
        .ok_or("missing raster decisions")?;
    if ds.len() != page.walls.len() {
        return Err("unaligned raster decisions".into());
    }
    for (w, reason, support_source_ids) in additions {
        ds.push(WallDecision {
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
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let claimed = page
        .pdf_input
        .as_ref()
        .is_some_and(|i| !i.raster_solid_strips.is_empty() || !i.raster_faint_strips.is_empty());
    if claimed && !enabled {
        return Err("adaptive pixel strips require scan v64 or newer".into());
    }
    if claimed && !page.walls.iter().any(|w| w.id.starts_with(PREFIX)) && !derive(page)?.is_empty()
    {
        return Err("missing verified pixel wall".into());
    }
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |_| false,
        append,
        "invalid pixel wall placement",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cropped_stock_protects_overlapping_cuts_in_any_direction() {
        for d in [
            Point::new(1., 0.),
            Point::new(0., -1.),
            Point::new(-0.8, 0.6),
        ] {
            let center = Point::new(10., 20.);
            let at = |t: f64| center + d * t;
            let w = Wall {
                id: String::new(),
                page: 1,
                start: at(0.),
                end: at(60.),
                thickness: 2.,
                curve: None,
                body: BodyEvidence::ParallelFaces,
                requires_review: true,
                source_ids: vec![],
            };
            let obs = [
                corners(at(20.), at(30.), 4.),
                corners(at(17.), at(23.), 2.),
                corners(at(54.), at(58.), 6.),
            ];
            let parts = remaining(&w, &obs, 3.);
            assert_eq!(parts.len(), 2);
            for (p, t) in parts.into_iter().flatten().zip([0., 17., 30., 54.]) {
                assert!(p.distance(at(t)) < 1e-6)
            }
        }
    }
}
