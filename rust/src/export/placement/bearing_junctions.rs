//! Expose the native side paint of a proven bearing contact exactly once.
use crate::{
    model::{PageScan, Point, on_segment},
    placement::{
        bearing_spine_stock::{BearingJunctionMaterial, material_contacts},
        connections::ConnectionKind,
        stroked::CornerJoint,
    },
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

const MAX_COMPARISONS: usize = 4_000_000;

pub(super) struct Footprint {
    pub(super) outline: [Point; 4],
    pub(super) min: Point,
    pub(super) max: Point,
}

impl Footprint {
    fn new(outline: [Point; 4]) -> Self {
        let mut lo = outline[0];
        let mut hi = lo;
        for p in &outline[1..] {
            lo = Point::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Point::new(hi.x.max(p.x), hi.y.max(p.y));
        }
        Self {
            outline,
            min: lo,
            max: hi,
        }
    }

    fn intersects(&self, other: &Self) -> bool {
        self.min.x < other.max.x
            && other.min.x < self.max.x
            && self.min.y < other.max.y
            && other.min.y < self.max.y
    }
}

fn point(value: &Value) -> Option<Point> {
    Some(Point::new(value["x"].as_f64()?, value["y"].as_f64()?))
}

fn body(span: &Value, width: f64) -> Option<Footprint> {
    if !span["curve"].is_null() {
        let c = point(&span["curve"]["center"])?;
        let r = span["curve"]["radius"].as_f64()? + 0.5 * width;
        let [a, b] = [c - Point::new(r, r), c + Point::new(r, r)];
        return Some(Footprint::new([
            a,
            Point::new(b.x, a.y),
            b,
            Point::new(a.x, b.y),
        ]));
    }
    let a = point(&span["start"])?;
    let b = point(&span["end"])?;
    let axis = (b - a).unit();
    let offset = Point::new(-axis.y, axis.x) * (0.5 * width);
    Some(Footprint::new([
        a + offset,
        b + offset,
        b - offset,
        a - offset,
    ]))
}

fn edges(outline: &[Point; 4]) -> impl Iterator<Item = [Point; 2]> + '_ {
    (0..4).map(|i| [outline[i], outline[(i + 1) % 4]])
}

fn contact_face(patch: &BearingJunctionMaterial, point: Point) -> Option<[Point; 2]> {
    let mut matching =
        edges(&patch.outline).filter(|[a, b]| ((*a + *b) * 0.5).distance(point) <= patch.eps);
    let face = matching.next()?;
    matching.next().is_none().then_some(face)
}

fn touches([a, b]: [Point; 2], outline: &[Point; 4], eps: f64) -> bool {
    edges(outline).any(|[p, q]| {
        p.distance(q) > eps
            && a.distance(on_segment(a, p, q).0) <= eps
            && b.distance(on_segment(b, p, q).0) <= eps
    })
}

fn same_endpoints([a, b]: [Point; 2], [p, q]: [Point; 2], eps: f64) -> bool {
    (a.distance(p).max(b.distance(q))).min(a.distance(q).max(b.distance(p))) <= eps
}

fn key<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    if a < b { (a, b) } else { (b, a) }
}

fn placements(
    page: &PageScan,
    barriers: &[Value],
    corners: &[CornerJoint],
) -> Option<Vec<(usize, BearingJunctionMaterial)>> {
    let graph = page.exterior_connections.as_ref()?;
    let material = material_contacts(page);
    if material.is_empty() {
        return Some(vec![]);
    }
    let nodes: HashMap<_, _> = graph
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.position))
        .collect();
    let mut contacts: HashMap<_, Vec<_>> = HashMap::new();
    for edge in graph
        .edges
        .iter()
        .filter(|e| e.kind == ConnectionKind::BearingStockContact)
    {
        let [a, b] = edge.wall_ids.as_slice() else {
            continue;
        };
        let [Some(&p), Some(&q)] = [
            nodes.get(edge.start_node_id.as_str()),
            nodes.get(edge.end_node_id.as_str()),
        ] else {
            continue;
        };
        if !edge.adds_wall_material
            && !edge.contributes_wall_material
            && edge.opening_ids.is_empty()
        {
            contacts
                .entry(key(a, b))
                .or_default()
                .push(([p, q], &edge.source_ids));
        }
    }
    let (occupied, walls) = footprints(barriers, corners)?;
    if material
        .len()
        .saturating_mul(occupied.len() + material.len())
        > MAX_COMPARISONS
    {
        return None;
    }

    let mut proposed = Vec::new();
    let mut seen_paint = HashMap::new();
    for patch in &material {
        *seen_paint.entry(patch.paint_id.as_str()).or_insert(0u32) += 1;
    }
    for patch in &material {
        if seen_paint[patch.paint_id.as_str()] != 1 {
            continue;
        }
        let Some(ports) = contacts.get(&key(&patch.owner_id, &patch.target_id)) else {
            continue;
        };
        if !ports.iter().any(|(path, ids)| {
            ids.contains(&patch.paint_id) && same_endpoints(*path, patch.across, patch.eps)
        }) {
            continue;
        }
        let faces = [&patch.target_id, &patch.owner_id]
            .into_iter()
            .zip(patch.across)
            .all(|(id, p)| {
                let Some((_, range)) = walls.get(id.as_str()) else {
                    return false;
                };
                let Some(face) = contact_face(patch, p) else {
                    return false;
                };
                occupied[range.clone()]
                    .iter()
                    .any(|body| touches(face, &body.outline, patch.eps))
            });
        if !faces {
            continue;
        }
        let footprint = Footprint::new(patch.outline);
        if occupied
            .iter()
            .any(|body| footprint.intersects(body) && patch.overlaps(body.outline))
        {
            continue;
        }
        proposed.push((walls[patch.owner_id.as_str()].0, patch, footprint));
    }
    let allowed = proposed
        .iter()
        .filter_map(|(_, patch, footprint)| {
            let distinct = proposed.iter().all(|(_, other, body)| {
                std::ptr::eq(*patch, *other)
                    || !footprint.intersects(body)
                    || !patch.overlaps(other.outline)
            });
            distinct.then_some(patch.paint_id.clone())
        })
        .collect::<HashSet<_>>();
    let mut kept = material
        .into_iter()
        .filter_map(|patch| {
            let (owner, _) = walls.get(patch.owner_id.as_str())?;
            allowed.contains(&patch.paint_id).then_some((*owner, patch))
        })
        .collect::<Vec<_>>();
    kept.sort_unstable_by(|(_, a), (_, b)| {
        (&a.owner_id, &a.target_id, &a.paint_id).cmp(&(&b.owner_id, &b.target_id, &b.paint_id))
    });
    Some(kept)
}

pub(super) type SpanRanges<'a> = HashMap<&'a str, (usize, Range<usize>)>;

/// Include the actual supplemental layers, joint patches and measured corners
/// in clearance checks. Only straight solid spans can witness an end plane.
pub(super) fn footprints<'a>(
    barriers: &'a [Value],
    corners: &[CornerJoint],
) -> Option<(Vec<Footprint>, SpanRanges<'a>)> {
    let mut occupied = Vec::new();
    let mut walls = HashMap::new();
    for (index, barrier) in barriers.iter().enumerate() {
        let id = barrier["wallId"].as_str()?;
        let width = barrier["thickness"].as_f64()?;
        let spans = barrier["spans"].as_array()?;
        let start = occupied.len();
        for span in spans.iter().filter(|s| s["curve"].is_null()) {
            occupied.push(body(span, width)?);
        }
        if walls.insert(id, (index, start..occupied.len())).is_some() {
            return None;
        }
        for span in spans.iter().filter(|s| !s["curve"].is_null()) {
            occupied.push(body(span, width)?);
        }
        for field in ["materialLayers", "junctionMaterial"] {
            if let Some(rows) = barrier.get(field) {
                for row in rows.as_array()? {
                    let [a, b, c, d] = row["outline"].as_array()?.as_slice() else {
                        return None;
                    };
                    occupied.push(Footprint::new([point(a)?, point(b)?, point(c)?, point(d)?]));
                }
            }
        }
    }
    occupied.extend(
        corners
            .iter()
            .filter(|p| p.adds_material)
            .map(|p| Footprint::new(p.polygon)),
    );
    Some((occupied, walls))
}

pub(super) fn append(page: &PageScan, barriers: &mut [Value], corners: &[CornerJoint]) {
    for (index, patch) in placements(page, barriers, corners).unwrap_or_default() {
        let barrier = &mut barriers[index];
        if barrier.get("junctionMaterial").is_none() {
            barrier["junctionMaterial"] = json!([]);
        }
        if let Some(rows) = barrier["junctionMaterial"].as_array_mut() {
            rows.push(json!({
                "touchingWallId":patch.target_id,
                "sourcePaintId":patch.paint_id,
                "outline":patch.outline,
                "sourceIds":patch.source_ids,
            }));
        }
    }
}
