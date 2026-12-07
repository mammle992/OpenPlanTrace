//! Project certified mitre cells as material attached to two ready walls.
use super::{
    WallStatus, connections::ConnectionKind, effective_wall, exterior_cores::is_white_stock,
    exterior_piers::overlaps, masked_junction_stock::occupied, roundoff,
};
use crate::{
    input::exterior_white_stock::{batt_corner_outline, batt_mitre_outline, mitre_outline},
    model::{PageScan, Point},
};
use std::collections::HashMap;

pub(crate) struct Material<'a> {
    pub owner: &'a str,
    pub mate: &'a str,
    pub outline: [Point; 4],
    pub ids: [&'a str; 2],
}

pub(crate) fn placements<'a>(
    page: &'a PageScan,
    already_placed: &[[Point; 4]],
) -> Vec<Material<'a>> {
    if !page
        .exterior_white_stock
        .iter()
        .any(|r| !r.mitres.is_empty() || r.batt_corner.is_some() || r.batt_mitre.is_some())
    {
        return vec![];
    }
    let Some(graph) = &page.exterior_connections else {
        return vec![];
    };
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, decision)| decision.status == WallStatus::Ready)
        .map(|(wall, decision)| (effective_wall(wall, Some(decision)), decision))
        .collect();
    let by_paint: HashMap<_, _> = page
        .exterior_white_stock
        .iter()
        .filter_map(|receipt| {
            let mut hosts = ready.iter().filter(|(wall, decision)| {
                is_white_stock(wall)
                    && decision
                        .support_source_ids
                        .contains(&receipt.paint_source_id)
            });
            let (host, _) = hosts.next()?;
            hosts
                .next()
                .is_none()
                .then_some((receipt.paint_source_id.as_str(), (receipt, host.as_ref())))
        })
        .collect();
    let obstacles = occupied(page, &ready);
    let mut result: Vec<Material<'_>> = Vec::new();
    let resolved_id = |value: &str| {
        page.walls
            .iter()
            .find(|w| w.id == value)
            .map(|w| w.id.as_str())
    };
    let connected = |wall: &str, mate: &str| {
        graph.edges.iter().any(|edge| {
            edge.kind == ConnectionKind::MeasuredCorner
                && edge.wall_ids.len() == 2
                && edge.wall_ids.iter().any(|id| id == wall)
                && edge.wall_ids.iter().any(|id| id == mate)
        })
    };
    let tiles: HashMap<_, _> = page
        .material_tiles
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    let exact_host = |tile: &crate::placement::insulation::MaterialTile| {
        let mut hosts = ready.iter().filter(|(wall, d)| {
            if !super::exterior_cores::is_finite_batt(wall)
                || !d.support_source_ids.contains(&tile.id)
            {
                return false;
            }
            let outline = super::exterior_piers::corners(wall.start, wall.end, wall.thickness);
            tile.outline
                .iter()
                .all(|p| outline.iter().any(|q| p.distance(*q) <= roundoff(wall)))
        });
        let (w, _) = hosts.next()?;
        hosts.next().is_none().then_some(w.as_ref())
    };
    for receipt in &page.exterior_white_stock {
        let Some(proof) = receipt.batt_mitre.as_ref() else {
            continue;
        };
        let [Some(a), Some(b)] = proof
            .batt_source_ids
            .each_ref()
            .map(|id| tiles.get(id.as_str()))
        else {
            continue;
        };
        let Some(outline) = batt_mitre_outline(receipt, a, b) else {
            continue;
        };
        let Some((wall, mate)) = exact_host(a).zip(exact_host(b)) else {
            continue;
        };
        if !connected(&wall.id, &mate.id) {
            continue;
        }
        let eps = roundoff(wall).max(roundoff(mate));
        if obstacles.iter().any(|o| overlaps(outline, o.outline, eps))
            || already_placed
                .iter()
                .any(|&other| overlaps(outline, other, eps))
        {
            continue;
        }
        if result
            .iter()
            .any(|other| overlaps(outline, other.outline, eps))
        {
            return vec![];
        }
        if let Some((owner, mate)) = resolved_id(&wall.id).zip(resolved_id(&mate.id)) {
            result.push(Material {
                owner,
                mate,
                outline,
                ids: proof.triangles.each_ref().map(|t| t.source_id.as_str()),
            });
        }
    }
    for owner in &page.exterior_white_stock {
        let Some((_, wall)) = by_paint.get(owner.paint_source_id.as_str()) else {
            continue;
        };
        if let Some(proof) = &owner.batt_corner
            && let Some(tile) = page
                .material_tiles
                .iter()
                .find(|t| t.id == proof.batt_source_id)
            && let Some(outline) = batt_corner_outline(owner, tile)
        {
            let mut mates = ready.iter().filter(|(w, d)| {
                super::exterior_cores::is_finite_batt(w)
                    && d.support_source_ids.contains(&tile.id)
                    && connected(&wall.id, &w.id)
            });
            if let Some((mate, _)) = mates.next()
                && mates.next().is_none()
            {
                let eps = roundoff(wall).max(roundoff(mate));
                if !obstacles.iter().any(|o| overlaps(outline, o.outline, eps))
                    && !already_placed
                        .iter()
                        .any(|&other| overlaps(outline, other, eps))
                {
                    if result
                        .iter()
                        .any(|other| overlaps(outline, other.outline, eps))
                    {
                        return vec![];
                    }
                    if let Some((owner, mate)) = resolved_id(&wall.id).zip(resolved_id(&mate.id)) {
                        result.push(Material {
                            owner,
                            mate,
                            outline,
                            ids: proof.triangles.each_ref().map(|t| t.source_id.as_str()),
                        });
                    }
                }
            }
        }
        for proof in &owner.mitres {
            let Some((mate, touching)) = by_paint.get(proof.touching_paint_source_id.as_str())
            else {
                continue;
            };
            if !connected(&wall.id, &touching.id) {
                continue;
            }
            let Some(outline) = mitre_outline(owner, mate, proof) else {
                continue;
            };
            let eps = roundoff(wall).max(roundoff(touching));
            if obstacles.iter().any(|o| overlaps(outline, o.outline, eps))
                || already_placed
                    .iter()
                    .any(|&other| overlaps(outline, other, eps))
            {
                continue;
            }
            if result
                .iter()
                .any(|other| overlaps(outline, other.outline, eps))
            {
                return vec![];
            }
            // Resolve IDs to the page. Effective walls may be borrowed views or
            // owned snapshots, so do not borrow an ID from the scratch list.
            if let Some((owner, mate)) = resolved_id(&wall.id).zip(resolved_id(&touching.id)) {
                result.push(Material {
                    owner,
                    mate,
                    outline,
                    ids: proof.triangles.each_ref().map(|t| t.source_id.as_str()),
                });
            }
        }
    }
    result
}
