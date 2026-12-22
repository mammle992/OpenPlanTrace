//! Prove a connected drawing convention from pairs of independent strokes.
//! A corner is a crossing of two observed axes within PDF rounding error.
//! All other gaps stay empty, including recognized non-material thresholds.
mod faces;
mod isolation;
mod ports;

use super::{WallDecision, WallReason, WallStatus, connections};
use crate::{
    finish_visibility::FinishVisibility,
    input::raster::{PdfInput, PdfRoute},
    model::*,
    room_labels::RoomAnnotation,
    topology::{self, Topology},
};
use faces::FacePair;
use std::collections::BTreeSet;

const PREFIX: &str = "paired-wall:";
const REASON: WallReason = WallReason::PairedWallNetwork;

pub(crate) struct Network {
    pub walls: Vec<Wall>,
    pub openings: Vec<Opening>,
    pub graph: Topology,
    pub annotations: Vec<RoomAnnotation>,
    pub incidence: Vec<Connection>,
    pub decisions: Vec<WallDecision>,
}

fn ends(p: &FacePair) -> [Point; 2] {
    [p.a, p.b]
}
fn outward(p: &FacePair, end: usize) -> Point {
    (ends(p)[end] - ends(p)[1 - end]).unit()
}

fn intersection(a: Point, u: Point, b: Point, v: Point) -> Option<Point> {
    let cross = u.cross(v);
    if cross.abs() < 0.25 * u.norm() * v.norm() {
        return None;
    }
    let at = a + u * ((b - a).cross(v) / cross);
    at.finite().then_some(at)
}

// Assign each face pair its own physical body. Do not average across gaps
// or project an endpoint beyond the observed opposite wall.
fn stocks(page: u32, ink: &[Primitive], pairs: &[FacePair]) -> Option<(Vec<Wall>, Vec<usize>)> {
    let mut walls = vec![];
    let mut loose = vec![];
    let mut corners = 0;
    for (i, p) in pairs.iter().enumerate() {
        let mut tips = ends(p);
        let eps = p.pen * 0.02;
        for (side, tip) in tips.iter_mut().enumerate() {
            if p.caps[side].is_some() {
                continue;
            }
            let mut seen = None;
            for (j, q) in pairs.iter().enumerate() {
                if i == j || on_segment(*tip, q.a, q.b).0.distance(*tip) > eps {
                    continue;
                }
                // Fixed operand order makes the two owners use the same bits.
                let (x, y) = if i < j { (p, q) } else { (q, p) };
                let Some(at) = intersection(x.a, x.b - x.a, y.a, y.b - y.a) else {
                    continue;
                };
                if at.distance(*tip) > eps {
                    continue;
                }
                if seen.replace(at).is_some() {
                    return None;
                }
                if ends(q).iter().any(|b| b.distance(at) <= eps) {
                    corners += 1;
                }
            }
            if let Some(at) = seen {
                *tip = at;
            } else {
                loose.push(i * 2 + side);
            }
        }
        if p.faces
            .iter()
            .any(|&idx| !matches!(ink[idx].layer_kind(), LayerKind::Wall | LayerKind::Unknown))
        {
            return None;
        }
        let source_ids = p
            .faces
            .into_iter()
            .chain(p.caps.into_iter().flatten())
            .map(|k| ink[k].id.clone())
            .collect();
        walls.push(Wall {
            id: format!("{PREFIX}{page}:{}", i + 1),
            page,
            start: tips[0],
            end: tips[1],
            body: BodyEvidence::ParallelFaces,
            thickness: p.t,
            curve: None,
            source_ids,
            requires_review: true,
        });
    }
    // Reject dimension rails and open combs. At least three actual turns
    // are required, counting the two ends of each corner.
    (corners >= 6).then_some((walls, loose))
}

fn port(
    walls: &[Wall],
    hosts: &[usize],
    mut a: Point,
    mut b: Point,
    proof: ports::Proof,
    n: usize,
) -> Opening {
    let mut ids: Vec<_> = hosts.iter().map(|&k| walls[k].id.clone()).collect();
    let mut source_ids = proof.source_ids;
    for &k in hosts {
        source_ids.extend(walls[k].source_ids.iter().cloned());
    }
    let hinge = proof.swing.as_ref().map(|s| s.hinge);
    if hinge.is_some_and(|p| p.distance(b) < p.distance(a)) {
        std::mem::swap(&mut a, &mut b);
        ids.reverse();
    }
    let page = walls[0].page;
    Opening {
        id: format!("paired-gap:{page}:{}", n + 1),
        page,
        kind: proof.kind,
        operation: proof.operation.into(),
        host_wall_id: ids[0].clone(),
        host_wall_ids: ids,
        start: a,
        end: b,
        hinge,
        swing_observations: proof.swing.into_iter().collect(),
        source_ids,
        evidence: OpeningEvidence::PairedWallGap,
        requires_review: true,
        physical_jambs: None,
    }
}

// Several lighter strokes running exactly between the two faces are
// evidence of bays or drawer divisions. A facing spur alone cannot
// disambiguate these from paired walls, even with a closed end cap.
fn divided_strip(p: &FacePair, ink: &[Primitive]) -> bool {
    let axis = (p.b - p.a).unit();
    let eps = p.pen * 0.02;
    let mut first = None;
    for source in ink {
        let Shape::Line { start, end } = source.shape else {
            continue;
        };
        if !source
            .stroke_width
            .is_some_and(|w| w > 0. && w < p.pen - eps)
        {
            continue;
        }
        let lo = axis.cross(start - p.a);
        let hi = axis.cross(end - p.a);
        let at = axis.dot(start - p.a);
        if (lo.min(hi) + p.t * 0.5).abs() > eps
            || (lo.max(hi) - p.t * 0.5).abs() > eps
            || axis.dot(end - start).abs() > eps
            || at <= eps
            || at >= p.a.distance(p.b) - eps
        {
            continue;
        }
        let station = first.get_or_insert(at);
        if (at - *station).abs() > p.pen {
            return true;
        }
    }
    false
}

// An isolated one-ended projection can be a shelf, a counter or a dimension
// extension even when it uses the same pen as the walls and has its own cap.
// A cut opposite a compatible run remains a gap, even without a door symbol.
// Iterate because a discarded spur cannot support another spur.
fn supported_subset(
    mut pairs: Vec<FacePair>,
    signed_hosts: &BTreeSet<[usize; 2]>,
    ink: &[Primitive],
) -> Vec<FacePair> {
    let divided: BTreeSet<_> = pairs
        .iter()
        .filter(|p| divided_strip(p, ink))
        .map(|p| p.faces)
        .collect();
    for _ in 0..8 {
        let mut keep = Vec::new();
        for (i, p) in pairs.iter().enumerate() {
            let axis = (p.b - p.a).unit();
            let eps = p.pen * 0.02;
            let mut seats = Vec::new();
            let mut facing = false;
            for (j, q) in pairs.iter().enumerate() {
                if i == j {
                    continue;
                }
                let other = (q.b - q.a).unit();
                if axis.cross(other).abs() > 0.25 {
                    if let Some(at) = intersection(p.a, axis, q.a, other)
                        && on_segment(at, p.a, p.b).0.distance(at) <= eps
                        && on_segment(at, q.a, q.b).0.distance(at) <= eps
                        && !seats.iter().any(|x: &Point| x.distance(at) < p.t)
                    {
                        seats.push(at);
                    }
                } else if (q.t - p.t).abs() <= eps
                    && axis.cross(other).abs() < 0.001
                    && ends(q).iter().all(|x| axis.cross(*x - p.a).abs() <= eps)
                {
                    let gap = ends(p)
                        .into_iter()
                        .flat_map(|a| ends(q).map(|b| a.distance(b)))
                        .fold(f64::INFINITY, f64::min);
                    facing |= (1.5 * p.t..=32. * p.t).contains(&gap);
                }
            }
            if seats.len() >= 2
                || signed_hosts.contains(&p.faces)
                || (facing && !divided.contains(&p.faces))
            {
                keep.push(*p);
            }
        }
        if keep.len() == pairs.len() || keep.len() < 4 {
            return keep;
        }
        pairs = keep;
    }
    Vec::new()
}

fn thresholds(
    ink: &[Primitive],
    pairs: &[FacePair],
    walls: &mut [Wall],
    loose: &[usize],
) -> Result<Vec<Opening>, &'static str> {
    let mut result = vec![];
    let mut used = vec![false; pairs.len() * 2];
    let mut junctions = vec![];
    let free = |k: usize| pairs[k / 2].caps[k % 2].is_some() || loose.contains(&k);
    // Bounded work even on pages with many compatible short strokes.
    let mut budget = 12_000_000usize;
    for i in 0..used.len() {
        if used[i] || !free(i) {
            continue;
        }
        let p = &pairs[i / 2];
        let a = ends(p)[i % 2];
        let u = outward(p, i % 2);
        let eps = 0.02 * p.pen;
        let mut mates = vec![];
        for j in 0..used.len() {
            if j / 2 == i / 2 || !free(j) {
                continue;
            }
            let q = &pairs[j / 2];
            let b = ends(q)[j % 2];
            if (q.t - p.t).abs() > eps
                || u.cross(b - a).abs() > eps
                || u.dot(b - a) < 1.5 * p.t
                || u.dot(b - a) > 32. * p.t
                || u.dot(outward(q, j % 2)) > -0.99999
            {
                continue;
            }
            mates.push((a.distance(b), j));
        }
        mates.sort_by(|x, y| x.0.total_cmp(&y.0));
        let Some(&(len, j)) = mates.first() else {
            continue;
        };
        if used[j] || mates.get(1).is_some_and(|x| x.0 - len <= eps) {
            continue;
        }
        let q = &pairs[j / 2];
        let b = ends(q)[j % 2];
        // Never skip intervening material on the way to a farther jamb.
        if pairs.iter().enumerate().any(|(k, r)| {
            k != i / 2
                && k != j / 2
                && ends(r).iter().all(|x| u.cross(*x - a).abs() < eps)
                && ends(r)
                    .iter()
                    .any(|x| (eps..len - eps).contains(&u.dot(*x - a)))
        }) {
            continue;
        }
        budget = budget.checked_sub(ink.len()).ok_or("threshold_budget")?;
        let Some(proof) = ports::classify(ink, a, b, p.t) else {
            continue;
        };
        if (p.caps[i % 2].is_none() || q.caps[j % 2].is_none())
            && !matches!(proof.operation, "Hinged" | "Glazed")
        {
            continue;
        }
        let bay = proof.operation == "Bay";
        result.push(port(walls, &[i / 2, j / 2], a, b, proof, result.len()));
        used[i] = true;
        used[j] = true;
        if bay {
            junctions.push((a, b, eps));
        }
    }
    // The chord of a projecting bay can seat a drawn partition at its
    // measured tip. No cross-wall may continue through a door or flat pane.
    for &k in loose {
        if used[k] {
            continue;
        }
        let w = &mut walls[k / 2];
        let tip = if k % 2 == 0 { &mut w.start } else { &mut w.end };
        for &(a, b, eps) in &junctions {
            let (q, t) = on_segment(*tip, a, b);
            if q.distance(*tip) <= eps && t > 0. && t < 1. {
                *tip = q;
                used[k] = true;
            }
        }
    }
    // Two uncapped turns may form a glazed corner. Require both complete
    // return rails to fit the common elbow, independently of axis labels.
    for &i in loose {
        if used[i] {
            continue;
        }
        let p = &pairs[i / 2];
        let a = ends(p)[i % 2];
        let u = outward(p, i % 2);
        for &j in loose {
            if i / 2 == j / 2 || used[j] {
                continue;
            }
            let q = &pairs[j / 2];
            let b = ends(q)[j % 2];
            let v = outward(q, j % 2);
            if u.dot(v).abs() > 1e-5 || (p.t - q.t).abs() > 0.02 * p.pen {
                continue;
            }
            let hub = intersection(a, u, b, v).ok_or("ambiguous_glazed_corner")?;
            if (hub - a).dot(u) <= 0.
                || (hub - b).dot(v) <= 0.
                || a.distance(hub).max(b.distance(hub)) > 32. * p.t
            {
                continue;
            }
            budget = budget.checked_sub(ink.len()).ok_or("threshold_budget")?;
            if let Some([one, two]) = ports::corner(ink, a, hub, b, p.t) {
                result.push(port(walls, &[i / 2], a, hub, one, result.len()));
                result.push(port(walls, &[j / 2], b, hub, two, result.len()));
                used[i] = true;
                used[j] = true;
                break;
            }
        }
    }
    // Unlabelled breaks are kept open. A completely unsigned grid or shelf
    // has no authority to become a wall network.
    let unsupported = loose.iter().filter(|&&k| !used[k]).count();
    if unsupported > pairs.len() / 3 {
        return Err("unsupported_terminals");
    }
    if !result.iter().any(|o| o.kind == OpeningKind::Door) {
        return Err("missing_signed_door");
    }
    Ok(result)
}

fn decide(
    page: u32,
    walls: &[Wall],
    openings: &[Opening],
    graph: &Topology,
    groups: &[usize],
) -> Option<Vec<WallDecision>> {
    // No disconnected furniture, inset detail or unrelated floor can ride
    // on an aperture elsewhere on the page.
    let mut adj = vec![vec![]; graph.nodes.len()];
    for e in &graph.edges {
        adj[e.start_node].push(e.end_node);
        adj[e.end_node].push(e.start_node);
    }
    if adj.is_empty() {
        return None;
    }
    let mut stack = vec![];
    let mut visited = vec![false; adj.len()];
    let mut start = 0;
    let mut decisions = vec![];
    for (group, &size) in groups.iter().enumerate() {
        let slice = &walls[start..start + size];
        let ids: BTreeSet<_> = slice.iter().map(|w| &w.id).collect();
        let root = if groups.len() == 1 {
            0
        } else {
            graph
                .nodes
                .iter()
                .position(|n| n.wall_ids.iter().any(|id| ids.contains(id)))?
        };
        if visited[root] {
            return None;
        }
        stack.push(root);
        let mut seen = BTreeSet::new();
        while let Some(k) = stack.pop() {
            if !std::mem::replace(&mut visited[k], true) {
                stack.extend_from_slice(&adj[k]);
                seen.extend(graph.nodes[k].wall_ids.iter());
            }
        }
        if groups.len() > 1 && seen != ids {
            return None;
        }
        start += size;
        for w in slice {
            let mut peers = BTreeSet::new();
            let mut junction_node_ids = vec![];
            for n in &graph.nodes {
                if n.wall_ids.len() > 1 && n.wall_ids.contains(&w.id) {
                    junction_node_ids.push(n.id.clone());
                    peers.extend(n.wall_ids.iter().filter(|id| **id != w.id).cloned());
                }
            }
            let mut opening_ids = vec![];
            for o in openings.iter().filter(|o| o.host_wall_ids.contains(&w.id)) {
                opening_ids.push(o.id.clone());
                peers.extend(o.host_wall_ids.iter().filter(|id| **id != w.id).cloned());
            }
            if peers.is_empty() && opening_ids.is_empty() {
                return None;
            }
            decisions.push(WallDecision {
                wall_id: w.id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: if groups.len() == 1 {
                    format!("p{page}:paired-network")
                } else {
                    format!("p{page}:paired-network:{}", group + 1)
                },
                component_wall_count: size,
                junction_node_ids,
                support_wall_ids: peers.into_iter().collect(),
                support_source_ids: w.source_ids.clone(),
                opening_ids,
                room_ids: graph
                    .rooms
                    .iter()
                    .filter(|r| r.wall_ids.contains(&w.id))
                    .map(|r| r.id.clone())
                    .collect(),
                placement_extent: None,
            });
        }
    }
    (!visited.contains(&false) && start == walls.len()).then_some(decisions)
}

struct Certified {
    walls: Vec<Wall>,
    openings: Vec<Opening>,
}

impl Network {
    pub(crate) fn derive(
        number: u32,
        ink: &[Primitive],
        width: f64,
        height: f64,
        pdf: Option<&PdfInput>,
    ) -> Option<Self> {
        Self::route(number, ink, width, height, pdf, false).ok()
    }

    pub(crate) fn derive_current(
        number: u32,
        ink: &[Primitive],
        width: f64,
        height: f64,
        pdf: Option<&PdfInput>,
    ) -> Result<Self, &'static str> {
        Self::route(number, ink, width, height, pdf, true)
    }

    fn route(
        number: u32,
        ink: &[Primitive],
        width: f64,
        height: f64,
        pdf: Option<&PdfInput>,
        current: bool,
    ) -> Result<Self, &'static str> {
        let input = pdf.ok_or("not_pdf")?;
        if input.route == PdfRoute::Raster {
            return Err("raster_page");
        }
        if !input.raster_source_ids.is_empty() {
            return Err("raster_sources");
        }
        if !input.bands.is_empty() {
            return Err("raster_bands");
        }
        if ink.len() > 24_000 {
            return Err("primitive_budget");
        }
        if ink.iter().any(|p| p.layer_category_override.is_some()) {
            return Err("layer_category_override");
        }
        if input.route != PdfRoute::Vector {
            if !current {
                return Err("mixed_page");
            }
            isolation::disjoint_image(input, ink, width, height)?;
        }
        let all = faces::collect(ink, width, height, current)?;
        let parts = match Self::certify(number, ink, &all) {
            Ok(one) => vec![one],
            Err(reason @ "inconsistent_or_disconnected_runs") if current => {
                // Only retry the connectivity veto. The entire page already
                // passed the native stroke, terminal and aperture checks.
                let groups = isolation::separate(ink, &all).ok_or(reason)?;
                let mut parts = vec![];
                for pairs in groups {
                    match Self::certify(number, ink, &pairs) {
                        Ok(part) => parts.push(part),
                        Err("missing_signed_door") => (), // an unsigned detail has no authority
                        Err(e) => return Err(e),
                    }
                }
                if parts.is_empty() {
                    return Err("missing_signed_door");
                }
                parts
            }
            Err(e) => return Err(e),
        };
        Self::combine(number, ink, parts)
    }

    fn certify(
        number: u32,
        ink: &[Primitive],
        all: &[FacePair],
    ) -> Result<Certified, &'static str> {
        let (mut walls, loose) = stocks(number, ink, all).ok_or("unverified_stock_or_corners")?;
        let mut openings = thresholds(ink, all, &mut walls, &loose)?;
        let signed_hosts = walls
            .iter()
            .zip(all)
            .filter_map(|(w, p)| {
                openings
                    .iter()
                    .any(|o| o.host_wall_ids.contains(&w.id))
                    .then_some(p.faces)
            })
            .collect();
        let count = all.len();
        let pairs = supported_subset(all.to_vec(), &signed_hosts, ink);
        if pairs.len() < 4 {
            return Err("insufficient_supported_runs");
        }
        if pairs.len() != count {
            let (subset, loose) =
                stocks(number, ink, &pairs).ok_or("unverified_supported_stock")?;
            walls = subset;
            openings = thresholds(ink, &pairs, &mut walls, &loose)?;
        }
        if !connections::paired_runs_consistent(&walls, &openings) {
            return Err("inconsistent_or_disconnected_runs");
        }
        Ok(Certified { walls, openings })
    }

    fn combine(
        number: u32,
        ink: &[Primitive],
        parts: Vec<Certified>,
    ) -> Result<Self, &'static str> {
        let mut walls: Vec<Wall> = vec![];
        let mut openings: Vec<Opening> = vec![];
        let mut groups = vec![];
        for mut part in parts {
            groups.push(part.walls.len());
            if !walls.is_empty() {
                let mut ids = std::collections::BTreeMap::new();
                for (i, w) in part.walls.iter_mut().enumerate() {
                    let name = format!("{PREFIX}{number}:{}", walls.len() + i + 1);
                    ids.insert(std::mem::replace(&mut w.id, name.clone()), name);
                }
                for (i, o) in part.openings.iter_mut().enumerate() {
                    o.id = format!("paired-gap:{number}:{}", openings.len() + i + 1);
                    o.host_wall_id = ids[&o.host_wall_id].clone();
                    for h in &mut o.host_wall_ids {
                        *h = ids[h].clone();
                    }
                }
            }
            walls.append(&mut part.walls);
            openings.append(&mut part.openings);
        }
        let min_t = walls
            .iter()
            .map(|w| w.thickness)
            .fold(f64::INFINITY, f64::min);
        let opts = Options {
            snap_tolerance: min_t * 0.001,
            min_room_area: 9. * min_t * min_t,
            ..Default::default()
        };
        let mut graph = topology::build_sources(number, ink, &walls, &openings, &opts)
            .map_err(|_| "topology")?;
        let annotations = crate::room_labels::observe(ink)
            .map_err(|_| "room_annotation")?
            .bind(&mut graph.rooms)
            .map_err(|_| "room_binding")?;
        let decisions =
            decide(number, &walls, &openings, &graph, &groups).ok_or("disconnected_topology")?;
        let incidence = openings
            .iter()
            .filter(|o| o.kind == OpeningKind::Door)
            .map(|o| Connection {
                opening_id: o.id.clone(),
                room_ids: graph
                    .rooms
                    .iter()
                    .filter(|r| crate::pipeline::belongs(o, r, opts.snap_tolerance))
                    .map(|r| r.id.clone())
                    .collect(),
            })
            .collect();
        Ok(Self {
            walls,
            openings,
            graph,
            annotations,
            decisions,
            incidence,
        })
    }

    pub(crate) fn validate(&self, page: &PageScan) -> Result<(), String> {
        if page.walls != self.walls
            || page.openings != self.openings
            || !page.window_panes.is_empty()
            || page.placement_decisions.as_ref() != Some(&self.decisions)
            || page.withheld_walls.as_ref().is_none_or(|x| !x.is_empty())
            || page.nodes != self.graph.nodes
            || page.edges != self.graph.edges
            || page.rooms != self.graph.rooms
            || page.room_connections != self.incidence
            || page.room_annotations != self.annotations
            || !page.exterior_jamb_backings.is_empty()
            || !page.frame_axis.is_empty()
            || !page.pocket_glazing_observations.is_empty()
            || page.finish_visibility.as_ref() != Some(&FinishVisibility::unavailable())
        {
            return Err("paired wall, aperture or room disagrees with original strokes".into());
        }
        Ok(())
    }
}
pub(crate) fn claims(page: &PageScan) -> bool {
    page.walls.iter().any(|w| w.id.starts_with(PREFIX))
        || page
            .placement_decisions
            .iter()
            .flatten()
            .any(|d| d.reason == REASON)
        || page
            .opening_evidence()
            .any(|o| o.evidence == OpeningEvidence::PairedWallGap)
}
