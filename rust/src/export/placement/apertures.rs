//! A source frame and the rough opening between two wall ends can differ.
//! Project only source-proved terminal pairs. A shared jamb can be supported
//! by another opening instead of a wall, so it must not inherit the chain's IDs.
use super::bearing_junctions::{Footprint, footprints};
use crate::{
    model::{OpeningKind, PageScan, Point},
    placement::{
        WallStatus,
        connections::{
            BATT_APERTURE_THRESHOLD, ConnectionEdge, ConnectionKind, RECESSED_BATT_THRESHOLD,
            STOCK_APERTURE_THRESHOLD,
        },
        stroked::CornerJoint,
    },
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

mod recessed;

/// Separating axes of a finite segment and a material quadrilateral. Touching
/// the terminal face is expected. Crossing its interior vetoes the projection.
fn blocks(body: &Footprint, a: Point, b: Point, eps: f64) -> bool {
    if body.max.x <= a.x.min(b.x) + eps
        || body.min.x >= a.x.max(b.x) - eps
        || body.max.y <= a.y.min(b.y) + eps
        || body.min.y >= a.y.max(b.y) - eps
    {
        return false;
    }
    let points = &body.outline;
    std::iter::once(b - a)
        .chain((0..4).map(|i| points[(i + 1) % 4] - points[i]))
        .all(|axis| {
            let t = axis.cross(b - a);
            let pad = eps * axis.norm();
            let lo = t.min(0.) + pad;
            let hi = t.max(0.) - pad;
            points.iter().any(|&p| axis.cross(p - a) > lo)
                && points.iter().any(|&p| axis.cross(p - a) < hi)
        })
}

pub(super) fn attach(
    page: &PageScan,
    barriers: &[Value],
    corners: &[CornerJoint],
    openings: &mut [Value],
    include_batt_windows: bool,
    include_batt_doors: bool,
) {
    let Some(graph) = &page.exterior_connections else {
        return;
    };
    let batt_threshold = |e: &ConnectionEdge| {
        ((include_batt_windows && e.kind == ConnectionKind::WindowThreshold
            || include_batt_doors && e.kind == ConnectionKind::DoorThreshold)
            && e.evidence == BATT_APERTURE_THRESHOLD)
            || (include_batt_doors
                && e.kind == ConnectionKind::DoorThreshold
                && e.evidence == RECESSED_BATT_THRESHOLD)
    };
    let has_batt = graph.edges.iter().any(batt_threshold);
    if !has_batt
        && !graph
            .edges
            .iter()
            .any(|e| e.evidence == STOCK_APERTURE_THRESHOLD)
    {
        return;
    }
    // The observed glass is inset. The transverse batt caps are evidence
    // on the placement decision, not the two long wall-face observations.
    let mut caps = HashMap::new();
    if has_batt {
        for d in page
            .placement_decisions
            .iter()
            .flatten()
            .filter(|d| d.status == WallStatus::Ready)
        {
            caps.insert(d.wall_id.as_str(), &d.support_source_ids);
        }
    }
    let Some((material, spans)) = footprints(barriers, corners) else {
        return;
    };
    let nodes: HashMap<_, _> = graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let walls: HashMap<_, _> = page
        .walls
        .iter()
        .filter(|w| spans.contains_key(w.id.as_str()))
        .map(|w| (w.id.as_str(), w))
        .collect();
    let mut thresholds: HashMap<&str, Option<&ConnectionEdge>> = HashMap::new();
    let mut incident = HashMap::new();
    for e in &graph.edges {
        match e.kind {
            ConnectionKind::WindowThreshold | ConnectionKind::DoorThreshold => {
                for id in &e.opening_ids {
                    thresholds
                        .entry(id)
                        .and_modify(|v| *v = None)
                        .or_insert(Some(e));
                }
            }
            ConnectionKind::Wall => {
                let owner = match e.wall_ids.as_slice() {
                    [id] if e.contributes_wall_material
                        && !e.adds_wall_material
                        && walls.contains_key(id.as_str()) =>
                    {
                        Some(id.as_str())
                    }
                    _ => None,
                };
                for node in [&e.start_node_id, &e.end_node_id] {
                    // MaterialContact links may also touch this point. Only a
                    // second solid edge makes the terminal ambiguous.
                    incident
                        .entry(node.as_str())
                        .and_modify(|v| *v = None)
                        .or_insert(owner);
                }
            }
            _ => {}
        }
    }
    // A small broad phase over the final, clipped material. Sort references
    // only, since the span ranges above index the original footprint order.
    let mut by_x: Vec<_> = material.iter().collect();
    by_x.sort_unstable_by(|a, b| a.min.x.total_cmp(&b.min.x));
    let mut furthest = f64::NEG_INFINITY;
    let right: Vec<_> = by_x
        .iter()
        .map(|s| {
            furthest = furthest.max(s.max.x);
            furthest
        })
        .collect();
    let eps = page.width.max(page.height).max(1.) * 128. * f64::EPSILON;
    let mut frame_work = 2_000_000usize;
    for (o, row) in page.openings.iter().zip(openings) {
        let Some(&Some(e)) = thresholds.get(o.id.as_str()) else {
            continue;
        };
        let kind = match o.kind {
            OpeningKind::Door => ConnectionKind::DoorThreshold,
            OpeningKind::Window => ConnectionKind::WindowThreshold,
        };
        let batt = batt_threshold(e);
        let door = batt && kind == ConnectionKind::DoorThreshold;
        let recessed = door && e.evidence == RECESSED_BATT_THRESHOLD;
        let Some(existing) = row["placementHostWallIds"].as_array() else {
            continue;
        };
        if door
            && (o.swing_observations.len() != 1
                || existing.len() != 2
                || !e
                    .wall_ids
                    .iter()
                    .all(|id| existing.iter().any(|w| w.as_str() == Some(id))))
        {
            continue;
        }
        if (!batt && e.evidence != STOCK_APERTURE_THRESHOLD)
            || e.kind != kind
            || e.adds_wall_material
            || e.contributes_wall_material
            || e.opening_ids.len() != 1
            || e.wall_ids.len() != 2
            || row.get("placementThreshold").is_some()
            || !door && !existing.is_empty()
        {
            continue;
        }
        let [Some(a), Some(b)] =
            [&e.start_node_id, &e.end_node_id].map(|id| nodes.get(id.as_str()).copied())
        else {
            continue;
        };
        let axis = (b.position - a.position).unit();
        let observed = o.end - o.start;
        if observed.dot(axis) <= eps || observed.cross(axis).abs() > eps {
            continue;
        }
        // The swing follows the finish face outside the insulation core.
        // A nearly symmetric pair of jamb rebates excludes a side light.
        if door
            && !recessed
            && (((o.start - a.position).dot(axis) - (b.position - o.end).dot(axis)).abs()
                > 0.01 * observed.norm()
                || observed.norm() < 0.8 * a.position.distance(b.position))
        {
            continue;
        }
        let sources: HashSet<_> = e.source_ids.iter().collect();
        if o.source_ids.is_empty() || !o.source_ids.iter().all(|id| sources.contains(id)) {
            continue;
        }
        // The stock proof has checked distinct source jambs and competing
        // apertures. Reconcile it with the exact material actually exported.
        // Connection edge wall IDs are sorted, not ordered by physical side.
        let hosts = [(a, o.start, axis), (b, o.end, axis * -1.)].map(|(node, frame, inward)| {
            let id = (*incident.get(node.id.as_str())?)?;
            let wall = walls.get(id)?;
            let p = node.position;
            let inset = (frame - p).dot(inward);
            let half = wall.thickness * 0.5;
            let witnessed = if batt {
                caps.get(id)?
                    .iter()
                    .any(|s| sources.contains(s) && !o.source_ids.contains(s))
            } else {
                wall.source_ids.iter().any(|s| sources.contains(s))
            };
            if node.opening_ids != e.opening_ids
                || !e.wall_ids.iter().any(|w| w == id)
                || !witnessed
                || wall.curve.is_some()
                || half <= eps
                || inset < -eps
                || !recessed && inset > half + eps
                || (frame - p).cross(inward).abs() > (if door { 2. * half } else { half }) + eps
                || (wall.end - wall.start).cross(inward).abs() > eps
                || p.distance(wall.start).min(p.distance(wall.end)) > eps
            {
                return None;
            }
            let (_, range) = spans.get(id)?;
            material[range.clone()]
                .iter()
                .any(|span| {
                    let [u, v, w, x] = span.outline;
                    let caps = [(u + x) * 0.5, (v + w) * 0.5];
                    caps.iter().any(|&q| p.distance(q) <= eps)
                        && caps.iter().any(|&q| (p - q).dot(inward) > eps)
                })
                .then_some(id)
        });
        let [Some(left), Some(right_host)] = hosts else {
            continue;
        };
        let start = a.position;
        let end = b.position;
        let first = right.partition_point(|&x| x < start.x.min(end.x));
        let last = by_x.partition_point(|s| s.min.x <= start.x.max(end.x));
        if left == right_host || by_x[first..last].iter().any(|s| blocks(s, start, end, eps)) {
            continue;
        }
        if recessed {
            // A recessed frame may include a side panel. Its endpoints
            // are never the ends of the traversable opening.
            if let Some(frame) = recessed::assembly(page, o, &sources, start, end, &mut frame_work)
            {
                row["recessedFrameAssembly"] = frame;
            }
            continue;
        }
        if !door {
            row["placementHostWallIds"] = json!([left, right_host]);
        }
        row["placementThreshold"] = json!({"start":start, "end":end});
    }
}
