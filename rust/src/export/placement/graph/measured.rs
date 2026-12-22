//! Selected topology for scans with final placement geometry. A wall's placement reason
//! does not determine its geometry. Only the effective axis and the same cuts used by
//! the barrier projection can supply physical edges. A connection proof can split an
//! axis or join two cuts, but cannot extend a wall past its measured end.
use super::{Vertex, edge, point_key};
use crate::{
    export::wall_coverage,
    model::{ArcGeometry, Opening, PageScan, Point, Wall, on_segment},
    placement::{
        connections::{ConnectionEdge, ConnectionKind},
        roundoff,
        stroked::CornerJoint,
    },
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

mod adaptive;
mod batt_joints;
mod composite;
mod finish;
mod floor_joints;
mod framed;
mod gray_joints;
mod outlined;
mod paint;
mod pixel_contacts;
mod sections;
mod slider;

type Key = (u64, u64);

#[derive(Default)]
struct Graph<'a> {
    page: u32,
    vertices: Vec<Vertex<'a>>,
    at: HashMap<Key, usize>,
    edges: Vec<Value>,
    linked: HashSet<(usize, usize)>,
    portals: HashSet<&'a str>,
    solids: HashSet<(&'a str, usize)>,
    offsets: Vec<(usize, Point, &'a ConnectionEdge, &'a Wall)>,
}

impl<'a> Graph<'a> {
    fn node(&mut self, p: Point) -> usize {
        *self.at.entry(point_key(p)).or_insert_with(|| {
            let i = self.vertices.len();
            self.vertices.push(Vertex {
                id: format!("p{}:placement-node:{}", self.page, i + 1),
                position: p,
                walls: BTreeSet::new(),
                degree: 0,
            });
            i
        })
    }

    fn run(&mut self, a: usize, b: usize, wall: &'a str, openings: &[&'a str]) {
        if a == b {
            return;
        }
        if openings.is_empty() {
            self.solids.extend([(wall, a), (wall, b)]);
        } else {
            self.portals.extend(openings.iter().copied());
        }
        self.linked.insert((a.min(b), a.max(b)));
        edge(&mut self.vertices, &mut self.edges, a, b, &[wall], openings);
        self.edges.last_mut().unwrap()["contributesWallMaterial"] = json!(openings.is_empty());
    }

    fn arc(&mut self, w: &'a Wall, curve: ArcGeometry) {
        let start = self.node(w.start);
        let closed =
            w.start.distance(w.end) <= roundoff(w) && curve.sweep.abs() > std::f64::consts::PI;
        // A full circle needs two analytic edges, not a chord or a self-loop.
        let pieces = if closed { 2 } else { 1 };
        let mut a = start;
        for i in 0..pieces {
            let b = if !closed {
                self.node(w.end)
            } else if i == 0 {
                self.node(curve.at(0.5))
            } else {
                start
            };
            if a != b {
                let sweep = curve.sweep / f64::from(pieces);
                let part = ArcGeometry {
                    start_angle: curve.start_angle + f64::from(i) * sweep,
                    sweep,
                    ..curve
                };
                self.run(a, b, &w.id, &[]);
                self.edges.last_mut().unwrap()["curve"] = json!(part);
            }
            a = b;
        }
    }

    fn link(&mut self, a: usize, b: usize, openings: &[&str]) -> Option<&mut Value> {
        if a == b || !self.linked.insert((a.min(b), a.max(b))) {
            return None;
        }
        edge(&mut self.vertices, &mut self.edges, a, b, &[], openings);
        let row = self.edges.last_mut()?;
        row["contributesWallMaterial"] = json!(false);
        Some(row)
    }

    fn finish(self) -> Value {
        let nodes: Vec<_> = self
            .vertices
            .into_iter()
            .filter(|v| v.degree > 0)
            .map(|v| json!({"id":v.id,"position":v.position,"wallIds":v.walls,"degree":v.degree}))
            .collect();
        json!({"nodes":nodes, "edges":self.edges})
    }

    fn cut_node(&mut self, point: Point, group: &[Cut], eps: f64) -> usize {
        // Connection incidence can choose the same representative for two
        // computations of a true T. Reuse that vertex only within roundoff
        // and only with the shared connection key, never by proximity alone.
        if let Some(&v) = group
            .iter()
            .filter_map(|c| c.contact)
            .filter_map(|c| self.at.get(&point_key(c.point)))
            .find(|&&i| self.vertices[i].position.distance(point) <= eps)
        {
            *self.at.entry(point_key(point)).or_insert(v)
        } else {
            self.node(point)
        }
    }

    fn attach_nominal_contacts(&mut self, links: &HashMap<Key, Option<Point>>) {
        // Only process offsets once all actual bodies are in the index. A
        // different wall may have a true endpoint exactly at the nominal point.
        for (v, nominal, proof, wall) in std::mem::take(&mut self.offsets) {
            let key = point_key(nominal);
            let point = self.vertices[v].position;
            if let Some(Some(other)) = links.get(&key)
                && on_segment(point, nominal, *other).0.distance(point) <= roundoff(wall)
                && *self.at.entry(key).or_insert(v) == v
            {
                // This proved return already passes through the terminal.
                // Trim the return instead of adding an overlapping link.
                continue;
            }
            if links.contains_key(&key) || self.at.contains_key(&key) {
                let b = self.node(nominal);
                if let Some(row) = self.link(v, b, &[]) {
                    row["connectionId"] = json!(proof.id);
                    row["connectionKind"] = json!("NominalAxisContact");
                    row["materialWallIds"] = json!([wall.id]);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Contact<'a> {
    point: Point,
    // Only an incidence on a validated connection Wall can use a nominal core axis.
    proof: Option<&'a ConnectionEdge>,
}

struct Cut<'a> {
    t: f64,
    point: Point,
    contact: Option<Contact<'a>>,
    change: Option<(&'a str, bool)>,
}

fn axis_cut<'a>(w: &Wall, c: Contact<'a>) -> Option<Cut<'a>> {
    let (projection, t) = on_segment(c.point, w.start, w.end);
    let eps = roundoff(w);
    let point = if projection.distance(c.point) <= eps {
        c.point
    } else {
        // The connection pass sometimes uses a proven offset within the same
        // continuous core. Never apply that offset to the placement centerline.
        let delta = c.point - projection;
        if c.proof.is_none()
            || delta.norm() > w.thickness * 0.15 + eps
            || delta.dot((w.end - w.start).unit()).abs() > eps
        {
            return None;
        }
        projection
    };
    Some(Cut {
        t,
        point,
        contact: Some(c),
        change: None,
    })
}

fn straight<'a>(
    g: &mut Graph<'a>,
    wall: &'a Wall,
    contacts: &[Contact<'a>],
    hosted: &[&'a Opening],
    frames: &HashMap<&str, &'a str>,
) {
    let length = wall.start.distance(wall.end);
    if length == 0. {
        return;
    }
    let eps = roundoff(wall);
    let (intervals, _) = wall_coverage(wall, hosted.iter().copied());
    let mut cuts = Vec::with_capacity(2 + contacts.len() + 2 * intervals.len());
    let mut boundary = |t: f64, change| {
        let point = if t == 1. {
            wall.end
        } else {
            wall.start + (wall.end - wall.start) * t
        };
        cuts.push(Cut {
            t,
            point,
            contact: None,
            change,
        });
    };
    boundary(0., None);
    boundary(1., None);
    // Merge only touching/overlapping observations of the *same* frame.
    // Distinct frames and genuine solid strips still get separate events.
    let mut last_end = HashMap::<&str, usize>::new();
    let mut portals = Vec::<(&str, f64, f64)>::new();
    for iv in intervals {
        let id = frames.get(iv.opening_id).copied().unwrap_or(iv.opening_id);
        if let Some(&i) = last_end.get(id)
            && iv.start <= portals[i].2
        {
            portals[i].2 = portals[i].2.max(iv.end);
        } else {
            last_end.insert(id, portals.len());
            portals.push((id, iv.start, iv.end));
        }
    }
    for (id, start, end) in portals {
        boundary(start, Some((id, true)));
        boundary(end, Some((id, false)));
    }
    cuts.extend(contacts.iter().filter_map(|&c| axis_cut(wall, c)));
    cuts.sort_by(|a, b| a.t.total_cmp(&b.t));
    // Sweep aperture events once. Overlapping aperture observations share an
    // opening edge and retained pane observations refer to their physical frame.
    let mut active = BTreeSet::<&str>::new();
    let mut previous = None;
    let mut rest = cuts.as_slice();
    while let Some(first) = rest.first() {
        let count = 1 + rest[1..]
            .iter()
            .take_while(|cut| (cut.t - first.t) * length <= eps)
            .count();
        let (group, tail) = rest.split_at(count);
        rest = tail;
        let boundary = group.iter().find(|cut| cut.contact.is_none());
        if boundary.is_none() && !active.is_empty() {
            // A source observation inside a doorway is not a wall contact.
            continue;
        }
        let point = boundary.unwrap_or(first).point;
        let v = g.cut_node(point, group, eps);
        if let Some(a) = previous {
            g.run(a, v, &wall.id, &active.iter().copied().collect::<Vec<_>>());
        }
        previous = Some(v);
        for cut in group {
            if let Some((id, starts)) = cut.change {
                if starts {
                    active.insert(id);
                } else {
                    active.remove(id);
                }
            }
            if let Some(c) = cut.contact {
                let key = point_key(c.point);
                if c.point.distance(point) <= eps {
                    // Alias only a proven cut and its numerical representation.
                    g.at.entry(key).or_insert(v);
                } else if let Some(proof) = c.proof {
                    g.offsets.push((v, c.point, proof, wall));
                }
            }
        }
    }
}

#[cfg(test)]
pub(in crate::export::placement) fn measured<'a>(
    page: &'a PageScan,
    ready: &HashSet<&str>,
    joints: &'a [CornerJoint],
    hosted: &HashMap<&str, Vec<&'a Opening>>,
    painted_contacts: bool,
    floor_contacts: bool,
    floor_seams: bool,
    connected_cores: bool,
) -> Value {
    measured_with_returns(
        page,
        ready,
        joints,
        hosted,
        painted_contacts,
        floor_contacts,
        floor_seams,
        connected_cores,
        &[],
        false,
        false,
        false,
        false,
        false,
        false,
    )
}

pub(in crate::export::placement) fn measured_with_returns<'a>(
    page: &'a PageScan,
    ready: &HashSet<&str>,
    joints: &'a [CornerJoint],
    hosted: &HashMap<&str, Vec<&'a Opening>>,
    painted_contacts: bool,
    floor_contacts: bool,
    floor_seams: bool,
    connected_cores: bool,
    returns: &[super::super::insulated_returns::Passage<'a>],
    structural_contacts: bool,
    verified_contacts: bool,
    native_contacts: bool,
    closure_contacts: bool,
    v70: bool,
    section_contacts: bool,
) -> Value {
    let mut g = Graph {
        page: page.page_number,
        ..Graph::default()
    };
    // Layered sections have a final, replay-checked graph. Preserve exact
    // tips and thresholds, including nonmaterial links around framed turns.
    // Running the earlier section contact collector would duplicate joins.
    if let Some(pass) = page
        .exterior_connections
        .as_ref()
        .filter(|p| p.revision == 2)
        && crate::placement::connections::v78::applicable(page)
    {
        let vertices: HashMap<_, _> = pass
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), g.node(n.position)))
            .collect();
        for e in &pass.edges {
            let (Some(&a), Some(&b)) = (
                vertices.get(e.start_node_id.as_str()),
                vertices.get(e.end_node_id.as_str()),
            ) else {
                continue;
            };
            if e.kind == ConnectionKind::Wall {
                if let [id] = e.wall_ids.as_slice() {
                    g.run(a, b, id, &[]);
                }
            } else {
                let portals: Vec<_> = e.opening_ids.iter().map(String::as_str).collect();
                if let Some(row) = g.link(a, b, &portals) {
                    row["connectionId"] = json!(e.id);
                    row["connectionKind"] = json!(e.kind);
                    row["materialWallIds"] = json!(e.wall_ids);
                    row["sourceIds"] = json!(e.source_ids);
                }
            }
        }
        return g.finish();
    }
    // The paired-face pass already owns every final material span and
    // threshold. Reuse its exact splits. In particular a bay with a tee
    // along the opening contains two edges sharing the same aperture ID.
    if !ready.is_empty()
        && ready.len() == page.walls.len()
        && page.placement_decisions.as_ref().is_some_and(|ds| {
            ds.len() == page.walls.len()
                && ds
                    .iter()
                    .all(|d| d.reason == crate::placement::WallReason::PairedWallNetwork)
        })
        && let Some(pass) = &page.exterior_connections
    {
        let vertices: HashMap<_, _> = pass
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), g.node(n.position)))
            .collect();
        for e in &pass.edges {
            let (Some(&a), Some(&b)) = (
                vertices.get(e.start_node_id.as_str()),
                vertices.get(e.end_node_id.as_str()),
            ) else {
                continue;
            };
            if e.kind == ConnectionKind::Wall
                && e.contributes_wall_material
                && let [wall] = e.wall_ids.as_slice()
                && ready.contains(wall.as_str())
            {
                g.run(a, b, wall, &[]);
            } else if matches!(
                e.kind,
                ConnectionKind::DoorThreshold | ConnectionKind::WindowThreshold
            ) && !e.contributes_wall_material
                && !e.adds_wall_material
                && let [id] = e.opening_ids.as_slice()
                && let Some(row) = g.link(a, b, &[id.as_str()])
            {
                row["connectionId"] = json!(e.id);
                row["connectionKind"] = json!(e.kind);
                row["materialWallIds"] = json!(e.wall_ids);
                row["sourceIds"] = json!(e.source_ids);
            }
        }
        return g.finish();
    }
    let walls: HashMap<_, _> = page
        .walls
        .iter()
        .filter(|w| ready.contains(w.id.as_str()))
        .map(|w| (w.id.as_str(), w))
        .collect();
    let frames: HashMap<_, _> = page
        .window_panes
        .iter()
        .map(|p| (p.observation.id.as_str(), p.frame_opening_id.as_str()))
        .collect();
    let mut cuts = HashMap::<&str, Vec<Contact>>::new();
    let mut links = Vec::new();
    let mut linked_positions = HashMap::new();
    if let Some(pass) = &page.exterior_connections {
        let nodes: HashMap<_, _> = pass
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.position))
            .collect();
        for e in &pass.edges {
            let (Some(&a), Some(&b)) = (
                nodes.get(e.start_node_id.as_str()),
                nodes.get(e.end_node_id.as_str()),
            ) else {
                continue;
            };
            if e.kind == ConnectionKind::Wall {
                for id in &e.wall_ids {
                    if ready.contains(id.as_str()) {
                        cuts.entry(id)
                            .or_default()
                            .extend([a, b].map(|point| Contact {
                                point,
                                proof: Some(e),
                            }));
                    }
                }
            } else if !e.wall_ids.is_empty()
                && e.wall_ids.iter().all(|id| ready.contains(id.as_str()))
            {
                let trim = !matches!(
                    e.kind,
                    ConnectionKind::DoorThreshold | ConnectionKind::WindowThreshold
                );
                for (from, to) in [(a, b), (b, a)] {
                    linked_positions
                        .entry(point_key(from))
                        .and_modify(|p| *p = None)
                        .or_insert(trim.then_some(to));
                }
                links.push((a, b, e));
            }
        }
    } else {
        // For unconnected inputs only a shared, on-axis observation can split a
        // measured run. Never reuse the observation graph's edge geometry.
        for n in &page.nodes {
            if n.wall_ids.len() > 1 {
                for id in &n.wall_ids {
                    if ready.contains(id.as_str()) {
                        cuts.entry(id).or_default().push(Contact {
                            point: n.position,
                            proof: None,
                        });
                    }
                }
            }
        }
    }
    let crossings = if floor_contacts {
        batt_joints::crossings(page, &walls, &links)
    } else {
        HashMap::new()
    };
    for &(id, point) in crossings.values() {
        cuts.entry(id)
            .or_default()
            .push(Contact { point, proof: None });
    }
    let mut lining = super::assembly::lining_contacts(page, ready);
    if floor_contacts {
        let mut measured = batt_joints::lined_terminals(page, &walls);
        measured.retain(|c| {
            !lining
                .iter()
                .any(|r| c.walls == r.walls && c.ends == r.ends)
        });
        lining.extend(measured);
    }
    let painted = if painted_contacts {
        paint::contacts(page, ready)
    } else {
        Vec::new()
    };
    if floor_seams {
        let existing = lining.len();
        floor_joints::through(page, &walls, &links, &mut lining, connected_cores);
        if connected_cores && !painted.is_empty() {
            // Keep the original, more specific proof and classification
            // when a painted facing already certified the same endpoints.
            let proven: HashSet<_> = painted
                .iter()
                .map(|p| (p.walls, p.ends.map(point_key)))
                .collect();
            let mut added = lining.split_off(existing);
            added.retain(|p| !proven.contains(&(p.walls, p.ends.map(point_key))));
            lining.extend(added);
        }
    }
    let finish_start = lining.len();
    if structural_contacts {
        let contacts = finish::contacts(page, &walls, &links, &lining);
        lining.extend(contacts);
        lining.extend(adaptive::contacts(page, &walls));
    }
    if verified_contacts {
        lining.extend(adaptive::additional_contacts(page, &walls));
        lining.extend(pixel_contacts::contacts(page, &walls));
    }
    let composite_start = lining.len();
    if closure_contacts {
        composite::through(page, &walls, &mut lining);
    }
    let gray_start = lining.len();
    if v70 {
        gray_joints::through(page, &walls, &mut lining);
    }
    let slider_start = lining.len();
    if connected_cores {
        lining.extend(slider::junctions(page, &walls));
    }
    let lining_count = lining.len();
    lining.extend(painted);
    for contact in &lining {
        for (id, point) in contact.walls.into_iter().zip(contact.ends) {
            cuts.entry(id)
                .or_default()
                .push(Contact { point, proof: None });
        }
    }
    let sections = if section_contacts {
        sections::collect(page, &walls)
    } else {
        Vec::new()
    };
    for joint in &sections {
        if let Some((id, point)) = joint.through_cut() {
            cuts.entry(id)
                .or_default()
                .push(Contact { point, proof: None });
        }
    }
    let mut corners = Vec::new();
    for (serial, j) in joints.iter().enumerate() {
        if !j.wall_ids.iter().all(|id| ready.contains(id.as_str())) {
            continue;
        }
        let center = (j.polygon[0] + j.polygon[2]) * 0.5;
        for (index, (id, side)) in j.incident_ends().enumerate() {
            let Some(&w) = walls.get(id) else { continue };
            let point = if let Some(points) = j.contact_points {
                points[index]
            } else if !j.adds_material
                && on_segment(center, w.start, w.end).0.distance(center) <= roundoff(w)
            {
                center
            } else {
                [w.start, w.end][side]
            };
            cuts.entry(id)
                .or_default()
                .push(Contact { point, proof: None });
            corners.push((serial, id, point, center));
        }
    }
    // Source order fixes node and edge IDs. Neither hash iteration nor the
    // presence of an older observation edge determines selected membership.
    for w in page.walls.iter().filter(|w| ready.contains(w.id.as_str())) {
        if let Some(curve) = w.curve {
            g.arc(w, curve);
        } else {
            straight(
                &mut g,
                w,
                cuts.get(w.id.as_str()).map_or(&[], Vec::as_slice),
                hosted.get(w.id.as_str()).map_or(&[], Vec::as_slice),
                &frames,
            );
        }
    }
    for (serial, id, point, center) in corners {
        let Some(&a) = g.at.get(&point_key(point)) else {
            continue;
        };
        if !g.solids.contains(&(id, a)) {
            continue;
        }
        let b = g.node(center);
        g.vertices[b].walls.insert(id);
        if let Some(row) = g.link(a, b, &[]) {
            row["junctionId"] = json!(format!("p{}:corner:{}", page.page_number, serial + 1));
            row["materialWallIds"] = json!([id]);
        }
    }
    g.attach_nominal_contacts(&linked_positions);
    let replaced = partition_contacts(&mut g, page, ready, &links);
    let seams = if floor_contacts {
        floor_joints::attach(
            &mut g,
            page,
            &walls,
            &links,
            floor_seams,
            structural_contacts,
        )
    } else {
        HashSet::new()
    };
    if floor_contacts {
        batt_joints::returns(&mut g, page, &walls, &links);
    }
    if connected_cores && slider_start < lining_count {
        // A newly measured physical return and its transverse cut now
        // replace the old two-leg detour around the same corner.
        let mut superseded = HashSet::new();
        for c in &lining[slider_start..lining_count] {
            let [Some(&tip), Some(&hub)] = c.ends.map(|p| g.at.get(&point_key(p))) else {
                continue;
            };
            if !g.solids.contains(&(c.walls[0], tip)) || !g.solids.contains(&(c.walls[1], hub)) {
                continue;
            }
            let Some(body) = walls.get(c.walls[1]) else {
                continue;
            };
            for end in [body.start, body.end] {
                let Some(&at) = g.at.get(&point_key(end)) else {
                    continue;
                };
                if !g.solids.contains(&(c.walls[1], at))
                    || !g.linked.contains(&(at.min(hub), at.max(hub)))
                {
                    continue;
                }
                let mut corners = links.iter().filter(|(_, _, e)| {
                    e.kind == ConnectionKind::MeasuredCorner
                        && e.wall_ids.iter().any(|id| id == c.walls[0])
                        && e.opening_ids.is_empty()
                });
                let Some(&(a, b, first)) =
                    corners.find(|&&(a, b, _)| a == c.ends[0] || b == c.ends[0])
                else {
                    continue;
                };
                let turn = if a == c.ends[0] { b } else { a };
                if let Some((_, _, other)) = links.iter().find(|&&(u, v, e)| {
                    e.kind == first.kind
                        && e.wall_ids == first.wall_ids
                        && e.opening_ids.is_empty()
                        && ((u == end && v == turn) || (u == turn && v == end))
                }) {
                    superseded.extend([first.id.as_str(), other.id.as_str()]);
                }
            }
        }
        links.retain(|(_, _, e)| !superseded.contains(e.id.as_str()));
    }
    for (a, b, e) in links {
        if seams.contains(e.id.as_str())
            || replaced.contains(&point_key(a))
            || replaced.contains(&point_key(b))
        {
            continue;
        }
        let threshold = matches!(
            e.kind,
            ConnectionKind::DoorThreshold | ConnectionKind::WindowThreshold
        );
        if (threshold || e.kind == ConnectionKind::OpeningJambContact)
            && e.opening_ids
                .iter()
                .any(|id| g.portals.contains(id.as_str()))
        {
            // A through-host cut already has a complete on-axis portal.
            continue;
        }
        let portals = if threshold {
            e.opening_ids.iter().map(String::as_str).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let (a, b) = (g.node(a), g.node(b));
        if let Some(&(id, point)) = crossings.get(e.id.as_str())
            && let Some(&at) = g.at.get(&point_key(point))
            && g.solids.contains(&(id, at))
            && ![a, b].contains(&at)
        {
            for (from, to) in [(a, at), (at, b)] {
                if let Some(row) = g.link(from, to, &[]) {
                    row["connectionId"] = json!(e.id);
                    row["connectionKind"] = json!(e.kind);
                    row["materialWallIds"] = json!(e.wall_ids);
                }
            }
            continue;
        }
        if let Some(row) = g.link(a, b, &portals) {
            row["connectionId"] = json!(e.id);
            row["connectionKind"] = json!(e.kind);
            row["materialWallIds"] = json!(e.wall_ids);
            // Reuse the validated seam and its exact hub, including both
            // arms of an elbow. Never rerun the detector or fill a joint.
            if e.kind == ConnectionKind::PanelJoint {
                row["sourceIds"] = json!(e.source_ids);
            }
        }
    }
    for (i, contact) in lining.iter().enumerate() {
        let [Some(a), Some(b)] = [0, 1].map(|j| {
            let &v = g.at.get(&point_key(contact.ends[j]))?;
            g.solids.contains(&(contact.walls[j], v)).then_some(v)
        }) else {
            continue;
        };
        let painted = i >= lining_count;
        if (painted || (finish_start..slider_start).contains(&i)) && g.vertices[a].degree != 1 {
            continue;
        }
        let gray = (gray_start..slider_start).contains(&i);
        if gray && g.vertices[b].degree != 2 {
            continue;
        }
        if let Some(row) = g.link(a, b, &[]) {
            let (name, kind) = if painted {
                ("paint-contact", "SourceBackedPaintContact")
            } else if gray {
                ("gray-through", "SourceBackedLiningContact")
            } else if (composite_start..gray_start).contains(&i) {
                ("composite-through", "SourceBackedLiningContact")
            } else {
                ("lining-contact", "SourceBackedLiningContact")
            };
            row["connectionId"] = json!(format!("p{}:{name}:{}", page.page_number, i + 1));
            row["connectionKind"] = json!(kind);
            row["materialWallIds"] = json!(contact.walls);
            row["sourceIds"] = json!(contact.sources);
        }
    }
    if floor_seams {
        for (id, [left, right]) in crate::placement::grouped_hosts::short::pairs(page) {
            let [Some(&a), Some(&b)] = [left, right].map(|w| g.at.get(&point_key(w.start))) else {
                continue;
            };
            if g.solids.contains(&(left.id.as_str(), a))
                && g.solids.contains(&(right.id.as_str(), b))
                && !g.portals.contains(id)
                && let Some(row) = g.link(a, b, &[id])
            {
                row["connectionId"] = json!(format!("short-frame:{id}"));
                row["connectionKind"] = json!(ConnectionKind::DoorThreshold);
                row["materialWallIds"] = json!([left.id, right.id]);
            }
        }
    }
    if connected_cores {
        slider::attach(&mut g, page);
        floor_joints::cores(&mut g, page, &walls, structural_contacts);
        for passage in returns {
            let [Some(&a), Some(&b)] = passage.ends.map(|p| g.at.get(&point_key(p))) else {
                continue;
            };
            if g.solids.contains(&(passage.hosts[0], a))
                && g.solids.contains(&(passage.hosts[1], b))
                && !g.portals.contains(passage.id)
                && let Some(row) = g.link(a, b, &[passage.id])
            {
                let corrected = page.frame_axis.iter().find(|c| c.opening.id == passage.id);
                let glazing = verified_contacts
                    && page.openings.iter().any(|o| {
                        o.id == passage.id && crate::placement::pixel_glazing::is_glazing(o)
                    });
                let frame = native_contacts
                    && corrected.is_none()
                    && page.openings.iter().any(|o| {
                        o.id == passage.id
                            && o.kind == crate::model::OpeningKind::Window
                            && matches!(
                                o.evidence,
                                crate::model::OpeningEvidence::ExplicitWindowFrame
                                    | crate::model::OpeningEvidence::CompositeWindowFrame
                            )
                    });
                let composite = closure_contacts
                    && corrected.is_none()
                    && page.openings.iter().any(|o| {
                        o.id == passage.id
                            && matches!(
                                o.evidence,
                                crate::model::OpeningEvidence::FiniteWindowAssembly
                                    | crate::model::OpeningEvidence::CompositeJambSwing
                            )
                            && passage.hosts.iter().all(|id| {
                                walls
                                    .get(id)
                                    .is_some_and(|w| crate::placement::composite_stock::is_stock(w))
                            })
                    });
                let framed_swing = closure_contacts
                    && corrected.is_none()
                    && passage.hosts.iter().all(|id| {
                        walls.get(id).is_some_and(|w| {
                            crate::placement::frame_piers::is_stock(w)
                                || v70 && crate::placement::frame_turns::is_stock(w)
                                || v70 && crate::placement::framed_stock::is_stock(w)
                        })
                    })
                    && page.openings.iter().any(|o| {
                        o.id == passage.id
                            && (o.evidence == crate::model::OpeningEvidence::WallGapSwing
                                || (v70
                                    && o.evidence
                                        == crate::model::OpeningEvidence::CappedLayeredSwing))
                    });
                let bypass = v70
                    && page.openings.iter().any(|o| {
                        o.id == passage.id
                            && o.evidence == crate::model::OpeningEvidence::CappedBypassDoor
                    });
                let kind = if bypass {
                    "bypass-portal"
                } else if framed_swing {
                    "framed-portal"
                } else if composite {
                    "composite-portal"
                } else if frame {
                    "measured-frame"
                } else if glazing {
                    "pixel-glazing"
                } else if corrected.is_some() {
                    "frame-axis"
                } else if structural_contacts
                    && crate::openings::signed_short_swing::returns::is_return(passage.id)
                {
                    "interior-return"
                } else {
                    "insulated-return"
                };
                row["connectionId"] = json!(format!("{kind}:{}", passage.id));
                let threshold = if frame
                    || (composite
                        && page.openings.iter().any(|o| {
                            o.id == passage.id && o.kind == crate::model::OpeningKind::Window
                        }))
                    || glazing
                    || corrected
                        .is_some_and(|c| c.opening.kind == crate::model::OpeningKind::Window)
                {
                    ConnectionKind::WindowThreshold
                } else {
                    ConnectionKind::DoorThreshold
                };
                row["connectionKind"] = json!(threshold);
                row["materialWallIds"] = json!(passage.hosts);
                if native_contacts {
                    g.portals.insert(passage.id);
                }
            }
        }
    }
    if structural_contacts {
        adaptive::tees(&mut g, page);
        if verified_contacts {
            adaptive::elbows(&mut g, page);
            outlined::elbows(&mut g, page);
        }
    }
    if native_contacts {
        framed::attach(&mut g, page, closure_contacts, v70);
    }
    if closure_contacts {
        composite::elbows(&mut g, page, &walls);
    }
    sections::attach(&mut g, sections);
    g.finish()
}

/// A source-supported T supersedes a previous two-arm route between the same
/// two tips. Retaining both would invent a closed face inside the wall core.
fn partition_contacts<'a>(
    g: &mut Graph<'a>,
    page: &'a PageScan,
    ready: &HashSet<&str>,
    links: &[(Point, Point, &ConnectionEdge)],
) -> HashSet<Key> {
    let mut pairs = HashSet::new();
    // No individual branch may imply a measured T if another arm ends in
    // an aperture. Resolve all three material terminals before adding a link.
    for (i, contact) in super::assembly::contacts(page, ready).iter().enumerate() {
        let center = contact[0].ends[1];
        let [Some(x), Some(y), Some(z)] = contact.each_ref().map(|arm| {
            let &v = g.at.get(&point_key(arm.ends[0]))?;
            (arm.ends[1] == center && g.solids.contains(&(arm.walls[0], v))).then_some(v)
        }) else {
            continue;
        };
        let b = g.node(center);
        for (u, v) in [(x, y), (y, z), (z, x)] {
            pairs.insert((u.min(v), u.max(v)));
        }
        for (arm, a) in contact.iter().zip([x, y, z]) {
            if let Some(row) = g.link(a, b, &[]) {
                row["connectionId"] =
                    json!(format!("p{}:partition-contact:{}", page.page_number, i + 1));
                row["connectionKind"] = json!("SourceBackedPartitionT");
                row["materialWallIds"] = json!(arm.walls);
                row["sourceIds"] = json!(arm.sources);
            }
        }
    }
    let mut replaced = HashSet::new();
    if pairs.is_empty() {
        return replaced;
    }
    let mut turns = HashMap::<Key, Vec<Option<usize>>>::new();
    for &(a, b, e) in links {
        for (center, tip) in [(a, b), (b, a)] {
            if !g.at.contains_key(&point_key(center)) {
                let other =
                    g.at.get(&point_key(tip))
                        .copied()
                        .filter(|_| e.kind == ConnectionKind::MeasuredCorner);
                turns.entry(point_key(center)).or_default().push(other);
            }
        }
    }
    for (point, ends) in turns {
        if let &[Some(u), Some(v)] = ends.as_slice()
            && pairs.contains(&(u.min(v), u.max(v)))
        {
            replaced.insert(point);
        }
    }
    replaced
}
