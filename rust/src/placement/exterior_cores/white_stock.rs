//! Place captured white structural cores only where their framed profiles turn.
use crate::{
    input::exterior_white_stock::{self, Receipt},
    input::raster::PdfRoute,
    model::{BodyEvidence, PageScan, Point, Shape, Wall},
    placement::{
        WallDecision, WallReason, WallStatus, effective_wall,
        exterior_piers::{corners, overlaps},
        masked_junction_stock::occupied,
        roundoff,
    },
    semantics::wall_route,
};
use std::{borrow::Cow, collections::HashMap};

mod batt_corner;
mod garage_portals;
pub(crate) use garage_portals::{
    PortalProof, append_white_overhead, is_white_overhead, rewind_white_overhead,
    white_pedestrian_portals,
};

const PREFIX: &str = "white-exterior-stock:";
const REASON: WallReason = WallReason::SourceBoundedExteriorCore;

pub(crate) fn is_white_stock(wall: &Wall) -> bool {
    wall.id.starts_with(PREFIX)
}

struct Stock<'a> {
    wall: Wall,
    receipt: &'a Receipt,
    axis: Point,
    outline: [Point; 4],
    side: f64,
    profile: [f64; 4],
}

impl Stock<'_> {
    fn at(&self, p: Point) -> f64 {
        self.side * self.axis.cross(p - self.wall.start)
    }

    fn matches_corner(&self, next: &Self) -> bool {
        let eps = roundoff(&self.wall).max(roundoff(&next.wall));
        let width = self.wall.thickness.min(next.wall.thickness);
        self.receipt.layer == next.receipt.layer
            && self.axis.dot(next.axis).abs() <= 1e-6
            && (self.wall.thickness - next.wall.thickness).abs() <= width * 0.001
            && self
                .profile
                .iter()
                .zip(next.profile)
                .all(|(a, b)| (a - b).abs() <= 0.001)
            && self.at((next.wall.start + next.wall.end) * 0.5) < -width * 0.5
            && next.at((self.wall.start + self.wall.end) * 0.5) < -width * 0.5
            && self
                .outline
                .iter()
                .any(|a| next.outline.iter().any(|b| a.distance(*b) <= eps))
    }
}

pub(crate) fn append_white_stock(page: &mut PageScan) -> Result<(), String> {
    if page.exterior_white_stock.is_empty()
        || !page
            .pdf_input
            .as_ref()
            .is_some_and(|p| matches!(p.route, PdfRoute::Vector | PdfRoute::Mixed))
    {
        return Ok(());
    }
    exterior_white_stock::validate(
        page.page_number,
        &page.exterior_white_stock,
        &page.primitives,
        &page.material_tiles,
    )?;
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing exterior white stock decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("invalid exterior white stock placement input".into());
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(decisions)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let existing = occupied(page, &ready);
    let rails: HashMap<_, _> = page
        .primitives
        .iter()
        .filter_map(|p| {
            crate::layers::named_exterior_wall(p)?;
            let Shape::Line { start, .. } = p.shape else {
                return None;
            };
            Some((p.id.as_str(), start))
        })
        .collect();
    let mut candidates = Vec::new();
    for (index, receipt) in page.exterior_white_stock.iter().enumerate() {
        if receipt.batt_corner.is_some() || receipt.batt_mitre.is_some() {
            continue;
        }
        // Profile overrides affect placement authority, not the archived native receipt.
        if !receipt
            .face_source_ids
            .iter()
            .chain(&receipt.facing_source_ids)
            .all(|id| rails.contains_key(id.as_str()))
        {
            continue;
        }
        let Some(([start, end], thickness)) = receipt.body() else {
            continue;
        };
        let axis = (end - start).unit();
        let offsets = receipt
            .facing_source_ids
            .each_ref()
            .map(|id| (rails[id.as_str()] - start).cross(axis));
        let profile = offsets.map(|d| d.abs() / thickness);
        let mut source_ids = receipt.face_source_ids.to_vec();
        source_ids.sort();
        let wall = Wall {
            id: format!("{PREFIX}{}:{}", page.page_number, index + 1),
            page: page.page_number,
            start,
            end,
            thickness,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids,
            requires_review: true,
        };
        let outline = corners(start, end, thickness);
        if existing
            .iter()
            .any(|o| overlaps(outline, o.outline, roundoff(&wall)))
        {
            continue;
        }
        candidates.push(Stock {
            wall,
            receipt,
            outline,
            axis,
            side: -offsets[0].signum(),
            profile,
        });
    }
    let admissible: Vec<_> = candidates
        .iter()
        .map(|a| {
            !candidates.iter().any(|b| {
                overlaps(
                    a.outline,
                    b.outline,
                    roundoff(&a.wall).max(roundoff(&b.wall)),
                ) && a.wall.id != b.wall.id
            })
        })
        .collect();
    let mut additions = Vec::new();
    for (a, admit) in candidates.iter().zip(&admissible) {
        if !admit
            || !candidates
                .iter()
                .zip(&admissible)
                .any(|(b, good)| *good && a.matches_corner(b))
        {
            continue;
        }
        let wall = a.wall.clone();
        let mut source_ids = wall.source_ids.clone();
        source_ids.extend(a.receipt.facing_source_ids.iter().cloned());
        source_ids.push(a.receipt.paint_source_id.clone());
        source_ids.sort();
        let decision = WallDecision {
            wall_id: wall.id.clone(),
            status: WallStatus::Ready,
            reason: REASON,
            component_id: format!("p{}:{}", page.page_number, wall.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: source_ids,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        };
        additions.push((wall, decision));
    }
    let short = batt_corner::placements(page, &ready, &existing, &additions);
    additions.extend(short);
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing exterior white stock decisions")?;
    for (wall, decision) in additions {
        page.semantics.routing.push(wall_route(&wall));
        page.walls.push(wall);
        decisions.push(decision);
    }
    Ok(())
}

pub(crate) fn rewind_white_stock(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let Some(first) = page.walls.iter().position(is_white_stock) else {
        if page
            .semantics
            .routing
            .iter()
            .any(|r| r.entity_id.starts_with(PREFIX))
        {
            return Err("exterior white stock route has no wall".into());
        }
        return Ok(false);
    };
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing exterior white stock decisions")?;
    if decisions.len() != page.walls.len()
        || !page.walls[first..]
            .iter()
            .zip(&decisions[first..])
            .all(|(w, d)| {
                is_white_stock(w)
                    && w.id == d.wall_id
                    && d.status == WallStatus::Ready
                    && d.reason == REASON
            })
    {
        return Err("invalid exterior white stock suffix".into());
    }
    let base = page.to_mut();
    base.walls.truncate(first);
    base.placement_decisions
        .as_mut()
        .ok_or("missing exterior white stock decisions")?
        .truncate(first);
    base.semantics
        .routing
        .retain(|r| !r.entity_id.starts_with(PREFIX));
    Ok(true)
}
