//! Final room candidates follow the exported straight wall graph, including
//! jamb contacts and non-material apertures. The observation graph and its
//! labels remain available separately. No endpoint snapping happens here.
use crate::model::{PageScan, Point, Shape, inside};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod paired;
pub(super) mod shafts;
mod shared;
#[cfg(test)]
mod tests;

// This review projection is optional. Bound the work for dense drawings
// without failing physical placement or publishing a partial walk.
const MAX_EDGES: usize = 100_000;
const MAX_WORK: usize = 12_000_000;
fn charge(work: &mut usize, units: usize) -> Option<()> {
    *work = work.checked_sub(units)?;
    Some(())
}

fn point(value: &Value) -> Option<Point> {
    let p = Point::new(value["x"].as_f64()?, value["y"].as_f64()?);
    p.finite().then_some(p)
}

#[derive(Default)]
struct Evidence<'a> {
    walls: BTreeSet<&'a str>,
    portals: BTreeSet<&'a str>,
    solid: bool,
    pocket_jamb: bool,
}

struct Edge<'a> {
    ends: [usize; 2],
    evidence: Evidence<'a>,
}
struct Graph<'a> {
    nodes: Vec<Point>,
    edges: Vec<Edge<'a>>,
}

impl<'a> Graph<'a> {
    fn read(page: &'a PageScan, graph: &'a Value, openings: &'a [Value]) -> Option<Self> {
        let rows = graph["edges"].as_array()?;
        let vertices = graph["nodes"].as_array()?;
        if rows.len() > MAX_EDGES || vertices.len() > MAX_EDGES * 2 {
            return None;
        }
        let mut nodes = Vec::with_capacity(vertices.len());
        let mut ids = HashMap::new();
        for row in vertices {
            if ids.insert(row["id"].as_str()?, nodes.len()).is_some() {
                return None;
            }
            nodes.push(point(&row["position"])?);
        }
        let mut apertures: HashMap<_, _> = openings
            .iter()
            .filter_map(|o| o["id"].as_str().map(|id| (id, id)))
            .collect();
        for pane in &page.window_panes {
            if apertures.contains_key(pane.frame_opening_id.as_str()) {
                apertures.insert(&pane.observation.id, &pane.frame_opening_id);
            }
        }
        // Parallel evidence for an identical link must not introduce extra
        // faces. A solid conflicting with an aperture is not a usable link.
        let mut links = BTreeMap::<[usize; 2], Evidence>::new();
        for row in rows {
            // A precast layout can close a run of separate panels without
            // describing an occupiable floor, a room or a building envelope.
            if row["connectionKind"] == "PanelJoint" {
                continue;
            }
            if !row["curve"].is_null() {
                continue; // a chord is not a measured curved boundary
            }
            let mut ends = [
                *ids.get(row["startNodeId"].as_str()?)?,
                *ids.get(row["endNodeId"].as_str()?)?,
            ];
            ends.sort_unstable();
            let walls = row["wallIds"].as_array()?;
            let portals = row["openingIds"].as_array()?;
            if nodes[ends[0]] == nodes[ends[1]]
                || (walls.is_empty()
                    && portals.is_empty()
                    && !row["connectionId"].is_string()
                    && !row["junctionId"].is_string())
            {
                continue;
            }
            let link = links.entry(ends).or_default();
            link.pocket_jamb |= row["connectionKind"] == "PocketJambContact";
            link.solid |= !walls.is_empty() && portals.is_empty();
            for wall in walls {
                link.walls.insert(wall.as_str()?);
            }
            for portal in portals {
                link.portals.insert(*apertures.get(portal.as_str()?)?);
            }
        }
        let edges = links
            .into_iter()
            .filter(|(_, e)| e.portals.is_empty() || !e.solid)
            .map(|(ends, evidence)| Edge { ends, evidence })
            .collect();
        Some(Self { nodes, edges })
    }

    fn start(&self, half: usize) -> usize {
        self.edges[half / 2].ends[half % 2]
    }

    /// Each half-edge has exactly one successor in the planar rotation
    /// system. Peel loose branches locally so e.g. one freestanding return
    /// cannot make a closed boundary walk double back along that return.
    fn successors(&self) -> Vec<usize> {
        let mut outgoing = vec![vec![]; self.nodes.len()];
        for h in 0..self.edges.len() * 2 {
            outgoing[self.start(h)].push(h);
        }
        let mut degree: Vec<_> = outgoing.iter().map(Vec::len).collect();
        let mut leaves: Vec<_> = (0..degree.len()).filter(|&i| degree[i] == 1).collect();
        let mut active = vec![true; self.edges.len()];
        while let Some(i) = leaves.pop() {
            for &h in &outgoing[i] {
                if std::mem::take(&mut active[h / 2]) {
                    let end = self.start(h ^ 1);
                    degree[end] -= 1;
                    if degree[end] == 1 {
                        leaves.push(end);
                    }
                }
            }
        }
        let mut next = vec![usize::MAX; self.edges.len() * 2];
        for (node, incident) in outgoing.iter_mut().enumerate() {
            incident.retain(|&h| active[h / 2]);
            let angle = |h| {
                let d = self.nodes[self.start(h ^ 1)] - self.nodes[node];
                d.y.atan2(d.x)
            };
            incident.sort_by(|&a, &b| angle(a).total_cmp(&angle(b)).then(a.cmp(&b)));
            for (i, &half) in incident.iter().enumerate() {
                next[half ^ 1] = incident[(i + incident.len() - 1) % incident.len()];
            }
        }
        next
    }

    /// Withhold walks that involve an unsplit crossing or an overlapping
    /// axis. Never turn a geometric crossing into an invented junction.
    fn conflicts(&self, next: &[usize], work: &mut usize) -> Option<Vec<bool>> {
        let mut spans = Vec::new();
        for (i, edge) in self.edges.iter().enumerate() {
            if next[2 * i] == usize::MAX {
                continue;
            }
            let [a, b] = edge.ends.map(|n| self.nodes[n]);
            spans.push((a.x.min(b.x), a.x.max(b.x), i, a, b));
        }
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut bad = vec![false; self.edges.len()];
        for (at, &(_, max, i, a, b)) in spans.iter().enumerate() {
            for &(min, _, j, c, d) in &spans[at + 1..] {
                if min > max {
                    break;
                }
                charge(work, 1)?;
                if a.y.max(b.y) < c.y.min(d.y) || c.y.max(d.y) < a.y.min(b.y) {
                    continue;
                }
                let ab = b - a;
                let cd = d - c;
                let incident = self.edges[i]
                    .ends
                    .iter()
                    .any(|n| self.edges[j].ends.contains(n));
                if incident {
                    let (p, u, v) = if a == c {
                        (a, b, d)
                    } else if a == d {
                        (a, b, c)
                    } else if b == c {
                        (b, a, d)
                    } else {
                        (b, a, c)
                    };
                    if (u - p).cross(v - p) != 0. || (u - p).dot(v - p) <= 0. {
                        continue;
                    }
                } else if ab.cross(c - a) * ab.cross(d - a) > 0.
                    || cd.cross(a - c) * cd.cross(b - c) > 0.
                {
                    continue;
                }
                bad[i] = true;
                bad[j] = true;
            }
        }
        Some(bad)
    }

    fn faces(&self, work: &mut usize) -> Option<Vec<Face>> {
        let next = self.successors();
        let bad = self.conflicts(&next, work)?;
        let mut seen = vec![false; next.len()];
        let mut faces = Vec::new();
        for first in 0..next.len() {
            if seen[first] || next[first] == usize::MAX {
                continue;
            }
            let mut walk = Vec::new();
            let mut polygon = Vec::new();
            let mut distinct = HashSet::new();
            let mut simple = true;
            let mut half = first;
            while !seen[half] {
                seen[half] = true;
                let node = self.start(half);
                simple &= distinct.insert(node) && !bad[half / 2];
                polygon.push(self.nodes[node]);
                walk.push(half);
                half = next[half];
            }
            let origin = polygon[0];
            let area = polygon
                .windows(2)
                .map(|p| (p[0] - origin).cross(p[1] - origin))
                .sum::<f64>()
                * 0.5;
            if area.is_finite() && area > 0. && walk.len() >= 3 && half == first {
                faces.push(Face {
                    polygon,
                    walk,
                    area,
                    simple,
                });
            }
        }
        Some(faces)
    }
}

struct Face {
    polygon: Vec<Point>,
    walk: Vec<usize>,
    area: f64,
    simple: bool,
}

impl Face {
    /// Peeling a dangling branch must not silently merge the rooms on its
    /// sides. A portal inside the walk or a full partition stopping just
    /// short of the opposite face is evidence of unresolved subdivision.
    /// An ordinary free return into open space is allowed.
    fn unresolved_divider(
        &self,
        graph: &Graph,
        widths: &HashMap<&str, f64>,
        work: &mut usize,
    ) -> Option<bool> {
        charge(work, graph.edges.len() + self.walk.len())?;
        let on_walk: HashSet<_> = self.walk.iter().map(|h| h / 2).collect();
        let mut degrees = vec![0usize; graph.nodes.len()];
        for edge in &graph.edges {
            for tip in edge.ends {
                degrees[tip] += 1;
            }
        }
        for (i, edge) in graph.edges.iter().enumerate() {
            if on_walk.contains(&i) {
                continue;
            }
            let [a, b] = edge.ends.map(|k| graph.nodes[k]);
            let portal = !edge.evidence.portals.is_empty();
            let width = edge
                .evidence
                .walls
                .iter()
                .filter_map(|id| widths.get(id))
                .copied()
                .fold(0., f64::max);
            if !portal
                && (!edge.evidence.solid
                    || width <= 0.
                    || a.distance(b) <= width
                    || edge.ends.iter().all(|k| degrees[*k] != 1))
            {
                continue;
            }
            charge(work, self.polygon.len() * 4)?;
            let mid = (a + b) * 0.5;
            if !inside(mid, &self.polygon) {
                continue;
            }
            if portal {
                return Some(true);
            }
            for ([p, q], idx) in [([a, b], edge.ends[0]), ([b, a], edge.ends[1])] {
                if degrees[idx] != 1 {
                    continue;
                }
                let u = (p - q).unit();
                for (&x, &y) in self.polygon.iter().zip(self.polygon.iter().cycle().skip(1)) {
                    if (y - x).unit().dot(u).abs() > 0.02 {
                        continue;
                    }
                    let v = crate::model::on_segment(p, x, y).0 - p;
                    // At a stepped exterior the closest transverse axis can
                    // terminate just outside the divider's face. Flag that
                    // ambiguity for review without joining the two walls.
                    if v.dot(u) > 0. && v.norm() <= 2. * width && v.cross(u).abs() <= width {
                        return Some(true);
                    }
                }
            }
        }
        Some(false)
    }

    fn contains_island(&self, faces: &[Face], work: &mut usize) -> Option<bool> {
        for other in faces {
            charge(work, 1)?;
            if other.area >= self.area {
                continue;
            }
            // Test strictly inside the other face, never a shared vertex.
            let a = other.polygon[0];
            let b = other.polygon[1];
            let probe = (a + b) * 0.5 + Point::new(a.y - b.y, b.x - a.x) * 1e-6;
            charge(work, self.polygon.len() + other.polygon.len())?;
            if inside(probe, &other.polygon) && inside(probe, &self.polygon) {
                return Some(true);
            }
        }
        Some(false)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Room(usize),
    Exterior,
    PossibleVoid,
    Unresolved,
}
impl Side {
    fn record(self, rooms: &[Value]) -> Value {
        match self {
            Self::Room(i) => json!({"kind":"Room","roomId": rooms[i]["id"]}),
            Self::Exterior => json!({"kind":"Exterior"}),
            Self::PossibleVoid => json!({"kind":"PossibleVoid"}),
            Self::Unresolved => json!({"kind":"Unresolved"}),
        }
    }
}

fn door_connections(
    page: &PageScan,
    graph: &Graph,
    openings: &[Value],
    rooms: &[Value],
    sides: &[Side],
    work: &mut usize,
) -> Option<Vec<Value>> {
    let mut portals: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, edge) in graph.edges.iter().enumerate() {
        for &id in &edge.evidence.portals {
            portals.entry(id).or_default().push(2 * i);
        }
    }
    let mut exterior: HashMap<&str, Vec<&[Point]>> = HashMap::new();
    if let Some(report) = &page.exterior_connections {
        for ring in &report.boundary_candidates {
            if matches!(
                ring.exterior_status.as_str(),
                "matches_existing_source_exterior_enclosure"
                    | "source_authored_exterior_wall_axis_cycle"
            ) {
                for id in &ring.opening_ids {
                    exterior.entry(id).or_default().push(&ring.polygon);
                }
            }
        }
    }
    let mut records = Vec::new();
    for door in openings.iter().filter(|o| o["kind"] == "Door") {
        let id = door["id"].as_str()?;
        let threshold = door.get("placementThreshold").unwrap_or(door);
        let axis = point(&threshold["end"])? - point(&threshold["start"])?;
        let mut incidence = None;
        let unresolved = [Side::Unresolved; 2];
        for &h in portals.get(id).into_iter().flatten() {
            let [mut a, mut b] = graph.edges[h / 2].ends.map(|i| graph.nodes[i]);
            let reverse = (b - a).dot(axis) < 0.;
            if reverse {
                std::mem::swap(&mut a, &mut b);
            }
            let half = h ^ usize::from(reverse);
            let mut pair = [sides[half], sides[half ^ 1]];
            // A missing face alone is no evidence of an exterior. Only use
            // independent exterior rings that actually name this aperture.
            let mid = (a + b) * 0.5;
            let delta = Point::new(a.y - b.y, b.x - a.x) * 1e-4;
            for ring in exterior.get(id).into_iter().flatten() {
                charge(work, ring.len() * 2)?;
                let within = [inside(mid + delta, ring), inside(mid - delta, ring)];
                if within[0] != within[1] {
                    let outside = usize::from(within[0]);
                    if pair[outside] == Side::Unresolved {
                        pair[outside] = Side::Exterior;
                    }
                }
            }
            // All pieces of a split threshold must identify the same pair.
            if incidence.is_some_and(|old| old != pair) || (b - a).dot(axis) <= 0. {
                incidence = Some(unresolved);
                break;
            }
            incidence = Some(pair);
        }
        let mut pair = incidence.unwrap_or(unresolved);
        if pair[0] == pair[1] {
            pair = unresolved;
        }
        let room_ids: Vec<_> = pair
            .iter()
            .filter_map(|s| match s {
                Side::Room(i) => Some(&rooms[*i]["id"]),
                _ => None,
            })
            .collect();
        let status = match room_ids.len() {
            2 => "BetweenRooms",
            1 if pair.contains(&Side::Exterior) => "RoomToExterior",
            1 => "OneSided",
            _ if incidence.is_none() => "NoSupportedThreshold",
            _ => "Unresolved",
        };
        records.push(json!({"openingId":id, "status":status,
            "roomIds":room_ids, "sides": pair.map(|s|s.record(rooms)), "requiresReview":true}));
    }
    Some(records)
}

/// A wide centred label may start too far from the area text to be
/// associated during observation. Only a single text run on the same
/// layer, in the same confirmed floor footprint, one line away, qualifies.
fn footprint_label<'a>(
    page: &'a PageScan,
    tag: &crate::room_labels::RoomAnnotation,
    face: &Face,
    work: &mut usize,
) -> Option<(&'a str, &'a str)> {
    let footprint = &tag.floor_footprint.as_ref()?.polygon;
    let [id] = tag.area_source_ids.as_slice() else {
        return None;
    };
    charge(work, page.primitives.len().checked_mul(2)?)?;
    let source = page.primitives.iter().find(|p| p.id == *id)?;
    let layer = source.layer.as_deref()?;
    let Shape::Text { height: h, .. } = source.shape else {
        return None;
    };
    if h <= 0. {
        return None;
    }
    let mut found = None;
    for p in &page.primitives {
        let Shape::Text {
            at,
            ref value,
            height,
        } = p.shape
        else {
            continue;
        };
        let offset = at - tag.anchor;
        if p.layer.as_deref() != Some(layer)
            || p.layer_kind() != source.layer_kind()
            || (height - h).abs() > h * 0.01
            || !(0.75 * h..=1.8 * h).contains(&offset.y.abs())
            || offset.x.abs() > h * (value.chars().count() as f64) * 0.5
            || !crate::room_labels::plausible(value)
            || value.chars().any(char::is_numeric)
        {
            continue;
        }
        charge(work, face.polygon.len() + footprint.len())?;
        if inside(at, footprint) && inside(at, &face.polygon) {
            if found.is_some() {
                return None;
            }
            found = Some((value.as_str(), p.id.as_str()));
        }
    }
    found
}

// A sliding pair has two visible leaves, two casing returns and two stud
// caps. It has no hinge, original wall axis or swing, even when hosted later.
pub(super) fn bypass(o: &Value) -> bool {
    o["evidence"] == "CappedBypassDoor"
        && o["operation"] == "Sliding"
        && o["kind"] == "Door"
        && o["hostWallId"] == ""
        && o["hostWallIds"].as_array().is_some_and(Vec::is_empty)
        && o["hinge"].is_null()
        && (o["swingObservations"].is_null()
            || o["swingObservations"].as_array().is_some_and(Vec::is_empty))
        && o["sourceIds"].as_array().is_some_and(|v| {
            v.len() == 6 && v.iter().all(|s| s.as_str().is_some_and(|s| !s.is_empty()))
        })
}

// An unlabelled outline with independent internal doorways warrants
// partition review. A valid threshold can also be on a loose branch
// removed by successors(), leaving a false room around the entire house.
fn interior_swings<'a>(
    rows: &'a [Value],
    boundary: &BTreeSet<&str>,
    poly: &[Point],
    framed: bool,
    work: &mut usize,
) -> Option<Vec<&'a str>> {
    let mut ids = Vec::new();
    charge(work, rows.len())?;
    for o in rows {
        let id = o["id"].as_str()?;
        let swing = o["kind"] == "Door"
            && o["operation"] == "Hinged"
            && (o["evidence"] == "WallGapSwing" || framed && o["evidence"] == "CappedLayeredSwing")
            && o["swingObservations"]
                .as_array()
                .is_some_and(|v| !v.is_empty());
        if !(swing || framed && bypass(o)) || boundary.contains(id) {
            continue;
        }
        let line = match o["placementHostWallIds"].as_array().map(Vec::as_slice) {
            Some([]) => o,
            Some([a, b]) if framed && a != b && o["placementThreshold"].is_object() => {
                &o["placementThreshold"]
            }
            _ => continue,
        };
        charge(work, poly.len() * 3)?;
        let (a, b) = (point(&line["start"])?, point(&line["end"])?);
        if [0.1, 0.5, 0.9]
            .iter()
            .all(|&k| inside(a + (b - a) * k, poly))
        {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Some(ids)
}

fn project(
    page: &PageScan,
    graph: &Graph,
    openings: &[Value],
    open_plan: bool,
    framed_branches: bool,
) -> Option<Value> {
    let mut work = MAX_WORK;
    let faces = graph.faces(&mut work)?;
    let thickness: HashMap<_, _> = page
        .walls
        .iter()
        .map(|w| (w.id.as_str(), w.thickness))
        .collect();
    let doors: HashSet<_> = openings
        .iter()
        .filter(|o| o["kind"] == "Door")
        .filter_map(|o| o["id"].as_str())
        .collect();
    let mut rooms = Vec::new();
    let mut uncertain = Vec::new();
    let mut sides = vec![Side::Unresolved; graph.edges.len() * 2];
    let mut slivers = 0;
    let mut framing = HashSet::new();
    let network = paired::Network::certified(page);
    if framed_branches {
        use crate::placement::{WallReason, WallStatus};
        for d in page.placement_decisions.iter().flatten() {
            if d.status == WallStatus::Ready
                && matches!(
                    d.reason,
                    WallReason::SourceBoundedFramedStock | WallReason::SourceBoundedStudReturn
                )
            {
                framing.insert(d.wall_id.as_str());
            }
        }
    }
    for f in &faces {
        let mut walls = BTreeSet::new();
        let mut portals = BTreeSet::new();
        let mut perimeter = 0.;
        let mut pocket_contacts = 0;
        for &half in &f.walk {
            let edge = &graph.edges[half / 2];
            pocket_contacts += usize::from(edge.evidence.pocket_jamb);
            walls.extend(edge.evidence.walls.iter().copied());
            portals.extend(edge.evidence.portals.iter().copied());
            perimeter += graph.nodes[edge.ends[0]].distance(graph.nodes[edge.ends[1]]);
        }
        let mut widths: Vec<_> = walls
            .iter()
            .filter_map(|id| thickness.get(id).copied())
            .filter(|w| w.is_finite() && *w > 0.)
            .collect();
        widths.sort_by(f64::total_cmp);
        // A tiny corner circuit or a long wall-lining cavity has no
        // room-scale clearance. Use local wall widths, not PDF resolution.
        let width = widths.get(widths.len() / 2).copied().unwrap_or_default();
        // Only the v62 graph emits pocket contacts. A cavity bounded by
        // the two rails and both pairs of end links is part of the door.
        // The neighbouring rooms include a threshold and remain eligible.
        let chase = pocket_contacts == 4 && walls.len() == 2 && portals.is_empty();
        if chase
            || walls.is_empty()
            || f.area <= 4. * width * width
            || 2. * f.area <= width * perimeter
        {
            slivers += 1;
            continue;
        }
        charge(
            &mut work,
            page.room_annotations.len().checked_mul(f.polygon.len())?,
        )?;
        let tags: Vec<_> = page
            .room_annotations
            .iter()
            .filter(|tag| inside(tag.anchor, &f.polygon))
            .collect();
        let shared = if open_plan
            && f.simple
            && tags.len() == 2
            && portals.iter().any(|id| doors.contains(id))
        {
            shared::verify(page, &tags, f, width, &mut work)
        } else {
            None
        };
        // A single confirmed door away from the boundary is enough to
        // withhold an unlabelled framed face. Its perimeter may still be
        // useful independently of unresolved interior room assignments.
        let framed = !framing.is_empty() && walls.iter().all(|id| framing.contains(id));
        let missing = if open_plan
            && f.simple
            && tags.is_empty()
            && portals.iter().any(|id| doors.contains(id))
        {
            interior_swings(openings, &portals, &f.polygon, framed, &mut work)?
        } else {
            vec![]
        };
        let paired = network.as_ref().map(|n| {
            n.inspect(
                !tags.is_empty(),
                graph,
                f,
                openings,
                &portals,
                &doors,
                width,
                &mut work,
            )
        });
        let reason = if !f.simple {
            Some("NonSimpleBoundary")
        } else if tags.len() > 1 && shared.is_none() {
            Some("MultipleAreaAnnotations")
        } else if f.contains_island(&faces, &mut work)? {
            Some("NestedBoundary")
        } else if missing.len() >= 2
            || framed && !missing.is_empty()
            || page
                .exterior_connections
                .as_ref()
                .is_some_and(|pass| pass.revision == 2)
                && f.unresolved_divider(graph, &thickness, &mut work)?
        {
            Some("UnresolvedInteriorPartitions")
        } else if let Some(result) = &paired {
            result.as_ref().err().copied()
        } else if tags.is_empty() && !portals.iter().any(|id| doors.contains(id)) {
            Some("PossibleVoid")
        } else {
            None
        };
        let side = if let Some(reason) = reason {
            let mut boundary = json!({"reason":reason, "areaDrawingUnitsSquared":f.area,
                "annotationCount":tags.len(),"openingIds":portals, "wallIds":walls,
                "requiresReview":true});
            if reason == "UnresolvedInteriorPartitions" {
                boundary["polygon"] = json!(f.polygon);
                boundary["interiorOpeningIds"] = json!(missing);
            }
            uncertain.push(boundary);
            if reason == "PossibleVoid" {
                Side::PossibleVoid
            } else {
                Side::Unresolved
            }
        } else {
            let index = rooms.len();
            let mut room = json!({"id":format!("p{}:placement-room:{}",page.page_number,index+1),
                "polygon":f.polygon,"areaDrawingUnitsSquared":f.area, "wallIds":walls,
                "openingIds":portals, "requiresReview":true});
            if let Some(zones) = shared {
                room["floorZones"] = zones;
                room["roomBasis"] = json!("SharedOpenFloor");
                room["areaSourceIds"] = json!(
                    tags.iter()
                        .flat_map(|tag| &tag.area_source_ids)
                        .collect::<Vec<_>>()
                );
            } else if let Some(tag) = tags.first() {
                room["label"] = json!(tag.label);
                room["labelSourceId"] = json!(tag.label_source_id);
                room["printedAreaSquareMeters"] = json!(tag.area_square_meters);
                room["areaSourceIds"] = json!(tag.area_source_ids);
                if tag.label.is_none()
                    && let Some((label, id)) = footprint_label(page, tag, f, &mut work)
                {
                    room["label"] = json!(label);
                    room["labelSourceId"] = json!(id);
                    room["labelBasis"] = json!("UniqueTextRowInsideMeasuredFloor");
                }
            }
            if let Some(Ok(ink)) = paired {
                ink.mark(&mut room);
            }
            rooms.push(room);
            Side::Room(index)
        };
        for &h in &f.walk {
            if !graph.edges[h / 2].evidence.portals.is_empty() {
                let a = graph.nodes[graph.start(h)];
                let b = graph.nodes[graph.start(h ^ 1)];
                let offset = Point::new(a.y - b.y, b.x - a.x) * 1e-4;
                charge(&mut work, f.polygon.len() * 2)?;
                if inside((a + b) * 0.5 + offset, &f.polygon)
                    && !inside((a + b) * 0.5 - offset, &f.polygon)
                {
                    sides[h] = side;
                }
            }
        }
    }
    if network.is_some() {
        paired::measure(page, graph, &mut rooms, &mut work);
    }
    mark_area_consistency(&mut rooms);
    let connections = door_connections(page, graph, openings, &rooms, &sides, &mut work)?;
    Some(json!({
        "status": if rooms.is_empty() { "NoResolvedRooms" } else { "Review" },
        "basis":"MeasuredWallAxesAndNonMaterialPortals",
        "rooms":rooms, "doorConnections":connections, "uncertainBoundaries":uncertain,
        "excludedSliverCount":slivers, "requiresReview":true
    }))
}

/// Compare the enclosed wall-axis area to independent printed net areas
/// on this page. No inferred scale is exported. An unusual ratio can be
/// caused by a stair void, a missing partition or a different detail scale.
fn mark_area_consistency(rooms: &mut [Value]) {
    let mut seen = HashSet::<String>::new();
    let mut logs = Vec::new();
    for (i, room) in rooms.iter().enumerate() {
        let (Some(area), Some(printed), Some(ids)) = (
            room["areaDrawingUnitsSquared"].as_f64(),
            room["printedAreaSquareMeters"].as_f64(),
            room["areaSourceIds"].as_array(),
        ) else {
            continue;
        };
        if area <= 0.
            || printed <= 0.
            || ids.is_empty()
            || ids
                .iter()
                .any(|id| id.as_str().is_none_or(|s| s.is_empty() || seen.contains(s)))
        {
            continue;
        }
        seen.extend(ids.iter().filter_map(Value::as_str).map(str::to_owned));
        logs.push((i, area.ln() - printed.ln()));
    }
    if logs.len() < 4 {
        return;
    }
    // Use log ratios so both high and low deviations are comparable.
    // Median absolute deviation limits the influence of any one large room.
    let median = |mut data: Vec<f64>| {
        data.sort_by(f64::total_cmp);
        data[(data.len() - 1) / 2].midpoint(data[data.len() / 2])
    };
    let center = median(logs.iter().map(|v| v.1).collect());
    let mad = median(logs.iter().map(|v| (v.1 - center).abs()).collect());
    // Allow for ordinary wall thickness and rounded net-area labels.
    let limit = (4.5 * mad).max(1.5_f64.ln());
    for (index, ratio) in logs {
        rooms[index]["areaConsistency"] = json!(if (ratio - center).abs() > limit {
            "ReviewAreaOutlier"
        } else {
            "WithinPageRange"
        });
    }
}

pub(super) fn reconstruct(page: &PageScan, graph: &Value, openings: &[Value]) -> Value {
    Graph::read(page, graph, openings)
        .and_then(|g| project(page, &g, openings, false, false))
        .unwrap_or_else(withheld)
}

fn withheld() -> Value {
    json!({"status":"Withheld","rooms":[],"doorConnections":[],
            "uncertainBoundaries":[], "requiresReview":true})
}

pub(super) fn reconstruct_current(
    page: &PageScan,
    graph: &Value,
    openings: &[Value],
    open_plan: bool,
    framed_branches: bool,
) -> Value {
    let Some(g) = Graph::read(page, graph, openings) else {
        return withheld();
    };
    let Some(mut packet) = project(page, &g, openings, open_plan, framed_branches) else {
        return withheld();
    };
    if let Some(gaps) = missing_side(page, &g, &packet)
        && !gaps.is_empty()
    {
        packet["unresolvedFloorEdges"] = Value::Array(gaps);
    }
    packet
}

/// Locate the one unsupported side of rectangular printed floors bounded
/// on the other three sides by final ready material. A floor change need
/// not be a partition and an uncovered interval may be a door.
fn missing_side(page: &PageScan, graph: &Graph, packet: &Value) -> Option<Vec<Value>> {
    let mut work = 2_000_000usize;
    let mut gaps = Vec::new();
    if !page
        .room_annotations
        .iter()
        .any(|t| t.floor_footprint.is_some())
    {
        return Some(gaps);
    }
    let resolved: HashSet<_> = packet["rooms"]
        .as_array()?
        .iter()
        .filter_map(|r| r["areaSourceIds"].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let widths: HashMap<_, _> = page
        .walls
        .iter()
        .map(|w| (w.id.as_str(), w.thickness))
        .collect();
    for tag in &page.room_annotations {
        let Some(f) = &tag.floor_footprint else {
            continue;
        };
        let Ok(rect) = <&[Point; 4]>::try_from(f.polygon.as_slice()) else {
            continue;
        };
        if !crate::placement::insulation::rectangle(rect)
            || tag
                .area_source_ids
                .iter()
                .any(|s| resolved.contains(s.as_str()))
        {
            continue;
        }
        let mut missing = Vec::new();
        let mut threshold = false;
        let mut support = BTreeSet::new();
        for i in 0..4 {
            let (a, b) = (rect[i], rect[(i + 1) % 4]);
            let dir = (b - a).unit();
            let outward = (a - rect[(i + 3) % 4]).unit();
            let length = a.distance(b);
            let eps = length * 1e-8;
            let mut intervals = Vec::new();
            charge(&mut work, graph.edges.len())?;
            for edge in &graph.edges {
                let [p, q] = edge.ends.map(|v| graph.nodes[v] - a);
                if (q - p).dot(outward).abs() > eps {
                    continue;
                }
                let lo = p.dot(dir).min(q.dot(dir)).max(0.);
                let hi = p.dot(dir).max(q.dot(dir)).min(length);
                if hi <= lo + eps {
                    continue;
                }
                if !edge.evidence.portals.is_empty() && edge.evidence.walls.is_empty() {
                    // A detached threshold need not have a wall owner.
                    // Do not recommend closing a floor-side doorway.
                    let offset = p.dot(outward);
                    if offset >= -eps && offset < 0.25 * a.distance(rect[(i + 3) % 4]) {
                        threshold = true;
                    }
                }
                charge(&mut work, edge.evidence.walls.len())?;
                for &id in &edge.evidence.walls {
                    let &width = widths.get(id)?;
                    let depth = p.dot(outward);
                    if depth >= width * 0.5 - eps && depth <= width * 0.65 + eps {
                        intervals.push((lo, hi, id));
                    }
                }
            }
            intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut end = 0.;
            for (lo, hi, id) in intervals {
                if lo > end + eps {
                    missing.push([a + dir * end, a + dir * lo]);
                }
                support.insert(id);
                end = end.max(hi);
            }
            if length > end + eps {
                missing.push([a + dir * end, b]);
            }
        }
        if let [[start, end]] = missing.as_slice()
            && support.len() >= 3
            && !threshold
        {
            gaps.push(
                json!({"floorSourceId":f.source_id,"areaSourceIds":tag.area_source_ids,
                "start":start,"end":end,"supportWallIds":support,"requiresReview":true}),
            );
        }
    }
    Some(gaps)
}
