//! Rebuild after an edit, using only the current straight wall axes, surviving
//! source joints and aperture thresholds. Original face IDs, labels, floor
//! outlines and exterior claims can all be stale after a single deletion.
use super::originals::Prior;
use crate::model::{Point, inside};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Wall,
    Door,
    Window,
    Joint,
    PocketJoint,
    SourceDoor,
    SourceWindow,
}

impl Kind {
    fn joint(self) -> bool {
        matches!(self, Self::Joint | Self::PocketJoint)
    }

    fn source_portal(self) -> bool {
        matches!(self, Self::SourceDoor | Self::SourceWindow)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Line {
    pub(super) id: String,
    pub(super) start: Point,
    pub(super) end: Point,
    pub(super) thickness: f64,
    pub(super) kind: Kind,
}

const LIMIT: &str = "Edited wall graph exceeds reconstruction budget";

fn charge(work: &mut usize, n: usize) -> Result<(), String> {
    *work = work.checked_sub(n).ok_or(LIMIT)?;
    Ok(())
}

// Merge only roundoff at the drawing's coordinate magnitude. Wall thickness,
// zoom and display pixels must never determine whether a physical gap closes.
#[derive(Default)]
struct Nodes {
    points: Vec<Point>,
    cells: HashMap<(i64, i64), Vec<usize>>,
    eps: f64,
}

impl Nodes {
    fn intern(&mut self, p: Point) -> Result<usize, String> {
        if !p.finite() {
            return Err("Invalid edited axis intersection".into());
        }
        let x = (p.x / self.eps).floor() as i64;
        let y = (p.y / self.eps).floor() as i64;
        for u in x - 1..=x + 1 {
            for v in y - 1..=y + 1 {
                if let Some(ids) = self.cells.get(&(u, v)) {
                    for &i in ids {
                        if self.points[i].distance(p) <= self.eps {
                            return Ok(i);
                        }
                    }
                }
            }
        }
        let i = self.points.len();
        self.points.push(p);
        self.cells.entry((x, y)).or_default().push(i);
        Ok(i)
    }
}

#[derive(Default)]
struct Edge<'a> {
    ends: [usize; 2],
    walls: BTreeSet<&'a str>,
    width: f64,
    opening: Option<&'a str>,
    joint: Option<&'a str>,
    pocket: bool,
}

struct Graph<'a> {
    points: Vec<Point>,
    edges: Vec<Edge<'a>>,
    outgoing: Vec<Vec<usize>>,
    unsupported: Vec<&'a Line>,
}

/// Every material intersection splits both axes. A crossing in the middle
/// of a threshold or a contact invalidates the link, instead of cutting a
/// new node into a door or inventing a load-bearing window mullion.
fn build<'a>(lines: &'a [Line], work: &mut usize) -> Result<Graph<'a>, String> {
    if lines.len() > 8192 {
        return Err(LIMIT.into());
    }
    let mut magnitude: f64 = 1.;
    for l in lines {
        if l.id.trim().is_empty()
            || l.id.len() > 512
            || !l.start.finite()
            || !l.end.finite()
            || !l.thickness.is_finite()
            || l.thickness < 0.
            || l.thickness > 1e12
            || l.kind == Kind::Wall && l.thickness == 0.
        {
            return Err("Invalid edited wall or opening".into());
        }
        magnitude = magnitude.max(l.start.norm()).max(l.end.norm());
    }
    if magnitude > 1e12 {
        return Err("Edited coordinates out of range".into());
    }
    let eps = 32. * f64::EPSILON * magnitude;
    let mut nodes = Nodes {
        eps,
        ..Nodes::default()
    };
    let mut cuts = Vec::new();
    let mut spans = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let a = nodes.intern(l.start)?;
        let b = nodes.intern(l.end)?;
        if a == b || l.start.distance(l.end) <= eps {
            return Err("Degenerate edited wall or opening".into());
        }
        cuts.push(vec![a, b]);
        spans.push((l.start.x.min(l.end.x), l.start.x.max(l.end.x), i));
    }
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut rejected = vec![false; lines.len()];
    let mut splits = 60_000;
    for (k, &(_, max, i)) in spans.iter().enumerate() {
        let a = &lines[i];
        let u = a.end - a.start;
        let ul = u.norm();
        for &(min, _, j) in &spans[k + 1..] {
            if min > max + eps {
                break;
            }
            charge(work, 1)?;
            let b = &lines[j];
            if b.start.y.min(b.end.y) > a.start.y.max(a.end.y) + eps
                || a.start.y.min(a.end.y) > b.start.y.max(b.end.y) + eps
            {
                continue;
            }
            let v = b.end - b.start;
            let vl = v.norm();
            let d = b.start - a.start;
            let det = u.cross(v);
            let mut record = |line: usize, node: usize| -> Result<(), String> {
                if !cuts[line][..2].contains(&node) {
                    if lines[line].kind == Kind::Wall {
                        charge(&mut splits, 1)?;
                        cuts[line].push(node);
                    } else {
                        rejected[line] = true;
                    }
                }
                Ok(())
            };
            if det.abs() > ul * vl * 16. * f64::EPSILON {
                let t = d.cross(v) / det;
                let s = d.cross(u) / det;
                if t < -eps / ul || t > 1. + eps / ul || s < -eps / vl || s > 1. + eps / vl {
                    continue;
                }
                let p = a.start + u * t;
                let q = b.start + v * s;
                if p.distance(q) > eps {
                    return Err("Unstable edited wall intersection".into());
                }
                let n = nodes.intern(p)?;
                record(i, n)?;
                record(j, n)?;
            } else if d.cross(u).abs() <= eps * ul {
                // In a collinear overlap, split at each actual endpoint.
                // Any positive-length overlap disqualifies a logical link.
                let x = d.dot(u) / ul;
                let y = (b.end - a.start).dot(u) / ul;
                if x.max(y).min(ul) - x.min(y).max(0.) <= eps {
                    continue;
                }
                for (idx, l, r) in [(i, a, b), (j, b, a)] {
                    if l.kind != Kind::Wall {
                        rejected[idx] = true;
                        continue;
                    }
                    let dir = (l.end - l.start).unit();
                    for p in [r.start, r.end] {
                        let t = (p - l.start).dot(dir);
                        if t > eps && t < l.start.distance(l.end) - eps {
                            charge(&mut splits, 1)?;
                            cuts[idx].push(nodes.intern(p)?);
                        }
                    }
                }
            }
        }
    }

    let points = nodes.points;
    let mut links = BTreeMap::<[usize; 2], Edge>::new();
    let mut material = HashSet::new();
    for (l, ids) in lines.iter().zip(&mut cuts) {
        if l.kind != Kind::Wall {
            continue;
        }
        let project = |i: &usize| (points[*i] - l.start).dot(l.end - l.start);
        ids.sort_by(|a, b| project(a).total_cmp(&project(b)).then(a.cmp(b)));
        ids.dedup();
        material.extend(ids.iter().copied());
        for w in ids.windows(2) {
            let mut ends = [w[0], w[1]];
            ends.sort_unstable();
            let edge = links.entry(ends).or_default();
            edge.ends = ends;
            edge.width = edge.width.max(l.thickness);
            edge.walls.insert(&l.id);
        }
    }
    // Reach stock through the complete surviving joint chain. A measured
    // turn can have two separate legs before reaching an aperture jamb.
    let mut contacts = vec![vec![]; points.len()];
    let mut portals = vec![vec![]; points.len()];
    for (i, l) in lines.iter().enumerate() {
        if rejected[i] {
            continue;
        }
        let adj = if l.kind.joint() {
            &mut contacts
        } else if l.kind.source_portal() {
            &mut portals
        } else {
            continue;
        };
        let (a, b) = (cuts[i][0], cuts[i][1]);
        adj[a].push(b);
        adj[b].push(a);
    }
    let mut stack: Vec<_> = material.iter().copied().collect();
    let mut jambs = material;
    while let Some(i) = stack.pop() {
        for &j in &contacts[i] {
            if jambs.insert(j) {
                stack.push(j);
            }
        }
    }
    // A graph-certified door/window assembly may have an intermediate
    // frame node. Accept only a degree-two chain with both outside ends
    // anchored. Freehand openings can never bootstrap one another.
    let mut supported = jambs.clone();
    let mut visited = vec![false; points.len()];
    for i in 0..points.len() {
        if visited[i] || jambs.contains(&i) || portals[i].is_empty() {
            continue;
        }
        let mut chain = vec![];
        let mut ends = BTreeSet::new();
        stack.push(i);
        while let Some(j) = stack.pop() {
            if jambs.contains(&j) {
                ends.insert(j);
                continue;
            }
            if std::mem::replace(&mut visited[j], true) {
                continue;
            }
            chain.push(j);
            stack.extend(&portals[j]);
        }
        if ends.len() == 2
            && chain
                .iter()
                .all(|&j| portals[j].len() == 2 && contacts[j].is_empty())
        {
            supported.extend(chain);
        }
    }
    let mut unsupported = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.kind == Kind::Wall {
            continue;
        }
        let mut ends = [cuts[i][0], cuts[i][1]];
        ends.sort_unstable();
        let anchors = if l.kind.source_portal() {
            &supported
        } else {
            &jambs
        };
        if rejected[i] || !ends.iter().all(|n| anchors.contains(n)) || links.contains_key(&ends) {
            unsupported.push(l);
            continue;
        }
        let mut e = Edge {
            ends,
            ..Edge::default()
        };
        if l.kind.joint() {
            e.joint = Some(&l.id);
            e.pocket = l.kind == Kind::PocketJoint;
        } else {
            e.opening = Some(&l.id);
        }
        links.insert(ends, e);
    }
    let edges: Vec<_> = links.into_values().collect();
    let mut outgoing = vec![vec![]; points.len()];
    for (i, edge) in edges.iter().enumerate() {
        for side in 0..2 {
            outgoing[edge.ends[side]].push(2 * i + side);
        }
    }
    Ok(Graph {
        points,
        edges,
        outgoing,
        unsupported,
    })
}

impl Graph<'_> {
    fn start(&self, h: usize) -> usize {
        self.edges[h / 2].ends[h % 2]
    }

    fn export(&self, page: u32) -> Value {
        let id = |i: usize| format!("p{page}:edited-node:{}", i + 1);
        let nodes: Vec<_> = self
            .outgoing
            .iter()
            .enumerate()
            .filter(|(_, out)| !out.is_empty())
            .map(|(i, out)| {
                let walls: BTreeSet<_> =
                    out.iter().flat_map(|h| &self.edges[h / 2].walls).collect();
                json!({"id":id(i), "position":self.points[i], "degree":out.len(), "wallIds":walls})
            })
            .collect();
        let edges: Vec<_> = self
            .edges
            .iter()
            .map(|e| {
                let mut row = json!({"startNodeId":id(e.ends[0]), "endNodeId":id(e.ends[1]),
                "wallIds":e.walls, "openingIds":e.opening.into_iter().collect::<Vec<_>>(),
                "contributesWallMaterial":!e.walls.is_empty()});
                if let Some(j) = e.joint {
                    row["connectionId"] = json!(j);
                    if e.pocket {
                        row["connectionKind"] = json!("PocketJambContact");
                    }
                }
                row
            })
            .collect();
        let unsupported: BTreeSet<_> = self.unsupported.iter().map(|l| &l.id).collect();
        json!({"nodes":nodes, "edges":edges, "unsupportedLinkIds":unsupported})
    }

    // The scanner's rotation system: remove loose branches only for the
    // face walk. Every directed edge left has exactly one successor.
    fn successors(&self) -> Vec<usize> {
        let mut degree: Vec<_> = self.outgoing.iter().map(Vec::len).collect();
        let mut leaves: Vec<_> = (0..degree.len()).filter(|&i| degree[i] == 1).collect();
        let mut active = vec![true; self.edges.len()];
        while let Some(i) = leaves.pop() {
            for &h in &self.outgoing[i] {
                if std::mem::take(&mut active[h / 2]) {
                    let j = self.start(h ^ 1);
                    degree[j] -= 1;
                    if degree[j] == 1 {
                        leaves.push(j);
                    }
                }
            }
        }
        let mut next = vec![usize::MAX; self.edges.len() * 2];
        for (i, incident) in self.outgoing.iter().enumerate() {
            let mut around: Vec<_> = incident.iter().copied().filter(|h| active[h / 2]).collect();
            let angle = |h: usize| {
                let d = self.points[self.start(h ^ 1)] - self.points[i];
                d.y.atan2(d.x)
            };
            around.sort_by(|&a, &b| angle(a).total_cmp(&angle(b)).then(a.cmp(&b)));
            for (j, &h) in around.iter().enumerate() {
                next[h ^ 1] = around[(j + around.len() - 1) % around.len()];
            }
        }
        next
    }

    // A second loop strictly inside a face is a hole. A threshold or
    // partition left loose inside it can mean that two rooms were merged.
    // Neither supports a single, measured floor area for that walk.
    fn ambiguity(
        &self,
        polygon: &[Point],
        boundary: &HashSet<usize>,
        next: &[usize],
        work: &mut usize,
        prior: Option<&Prior<'_>>,
    ) -> Result<Option<&'static str>, String> {
        let mut lo = polygon[0];
        let mut hi = lo;
        for p in polygon {
            lo.x = lo.x.min(p.x);
            lo.y = lo.y.min(p.y);
            hi.x = hi.x.max(p.x);
            hi.y = hi.y.max(p.y);
        }
        charge(work, self.edges.len() + self.unsupported.len())?;
        let mut internal = |p: Point| -> Result<bool, String> {
            if p.x <= lo.x || p.x >= hi.x || p.y <= lo.y || p.y >= hi.y {
                return Ok(false);
            }
            charge(work, polygon.len())?;
            Ok(inside(p, polygon))
        };
        for (i, e) in self.edges.iter().enumerate() {
            if boundary.contains(&i) {
                continue;
            }
            let [a, b] = e.ends.map(|n| self.points[n]);
            if !internal((a + b) * 0.5)? {
                continue;
            }
            if next[i * 2] != usize::MAX {
                return Ok(Some("NestedBoundary"));
            }
            if e.opening
                .is_some_and(|id| !prior.is_some_and(|p| p.same_threshold(id, a, b)))
                || !e.walls.is_empty()
                    && (a.distance(b) > 2. * e.width || prior.is_some())
                    && !prior
                        .is_some_and(|source| e.walls.iter().all(|id| source.unchanged(id, a, b)))
            {
                return Ok(Some("UnresolvedInteriorPartitions"));
            }
        }
        for l in &self.unsupported {
            if !l.kind.joint() && internal((l.start + l.end) * 0.5)? {
                return Ok(Some("UnresolvedInteriorPartitions"));
            }
        }
        Ok(None)
    }

    fn rooms(
        &self,
        page: u32,
        mm: Option<f64>,
        lines: &[Line],
        work: &mut usize,
        prior: &Prior<'_>,
    ) -> Result<Value, String> {
        let next = self.successors();
        let mut seen = vec![false; next.len()];
        let mut rooms = Vec::new();
        let mut uncertain = Vec::new();
        let mut slivers = 0usize;
        let supported: HashSet<_> = self.edges.iter().filter_map(|e| e.opening).collect();
        let mut doors: BTreeMap<_, BTreeSet<String>> = lines
            .iter()
            .filter(|l| matches!(l.kind, Kind::Door | Kind::SourceDoor))
            .map(|l| (l.id.as_str(), BTreeSet::new()))
            .collect();

        for first in 0..next.len() {
            if seen[first] || next[first] == usize::MAX {
                continue;
            }
            let mut h = first;
            let mut boundary = HashSet::new();
            let mut nodes = HashSet::new();
            let mut polygon = Vec::new();
            let mut widths = Vec::new();
            let mut walls = BTreeSet::new();
            let mut openings = BTreeSet::new();
            let mut perimeter = 0.;
            let mut pocket_contacts = 0;
            while !seen[h] {
                seen[h] = true;
                let e = &self.edges[h / 2];
                pocket_contacts += usize::from(e.pocket);
                boundary.insert(h / 2);
                let n = self.start(h);
                nodes.insert(n);
                polygon.push(self.points[n]);
                perimeter += self.points[n].distance(self.points[self.start(h ^ 1)]);
                walls.extend(e.walls.iter().copied());
                openings.extend(e.opening);
                if !e.walls.is_empty() {
                    widths.push(e.width);
                }
                h = next[h];
            }
            if h != first || polygon.len() < 3 {
                continue;
            }
            let origin = polygon[0];
            let area = polygon
                .windows(2)
                .map(|p| (p[0] - origin).cross(p[1] - origin))
                .sum::<f64>()
                * 0.5;
            if area <= 0. {
                continue;
            } // Unbounded side of the walk
            widths.sort_by(f64::total_cmp);
            let width = widths.get(widths.len() / 2).copied().unwrap_or_default();
            let chase = pocket_contacts == 4 && walls.len() == 2 && openings.is_empty();
            if chase
                || walls.is_empty()
                || area <= 4. * width * width
                || 2. * area <= width * perimeter
            {
                slivers += 1;
                continue;
            }
            let mut row = json!({"polygon":polygon, "wallIds":walls, "openingIds":openings,
                "areaDrawingUnitsSquared":area, "areaBasis":"WallCenterlines", "requiresReview":true});
            let reason = if nodes.len() != polygon.len() {
                Some("NonSimpleBoundary")
            } else if prior.possible_void(&row) {
                Some("PossibleVoid")
            } else {
                let known = prior.existing(&row).then_some(prior);
                self.ambiguity(&polygon, &boundary, &next, work, known)?
            };
            if let Some(reason) = reason {
                row["reason"] = json!(reason);
                uncertain.push(row);
                continue;
            }
            let id = format!("p{page}:edited-room:{}", rooms.len() + 1);
            let mut has_door = false;
            for o in openings {
                if let Some(ids) = doors.get_mut(o) {
                    ids.insert(id.clone());
                    has_door = true;
                }
            }
            if !has_door {
                row["reviewReason"] = json!("PossibleVoid");
            }
            row["id"] = json!(id);
            if let Some(mm) = mm {
                let m2 = area * (mm / 1000.).powi(2);
                if !m2.is_finite() || m2 <= 0. {
                    return Err("Invalid edited area scale".into());
                }
                row["areaSquareMeters"] = json!(m2);
            }
            rooms.push(row);
        }
        let connections: Vec<_> = doors
            .into_iter()
            .map(|(id, ids)| {
                let status = match ids.len() {
                    2 => "BetweenRooms",
                    1 => "OneSided",
                    _ if !supported.contains(id) => "NoSupportedThreshold",
                    _ => "Unresolved",
                };
                json!({"openingId":id, "status":status, "roomIds":ids, "requiresReview":true})
            })
            .collect();
        Ok(
            json!({"status":if rooms.is_empty() {"NoResolvedRooms"} else {"Review"},
            "basis":"EditedWallAxesAndNonMaterialPortals",
            "rooms":rooms, "doorConnections":connections, "uncertainBoundaries":uncertain,
            "excludedSliverCount":slivers, "requiresReview":true}),
        )
    }
}

#[cfg(test)]
fn reconstruct(page: u32, lines: &[Line], mm: Option<f64>) -> Result<(Value, Value), String> {
    reconstruct_with_source(page, lines, mm, &Prior::default())
}
pub(super) fn reconstruct_with_source(
    page: u32,
    lines: &[Line],
    mm: Option<f64>,
    prior: &Prior<'_>,
) -> Result<(Value, Value), String> {
    if mm.is_some_and(|s| !s.is_finite() || s <= 0.) {
        return Err("Invalid drawing units for edited rooms".into());
    }
    let mut work = 12_000_000;
    let graph = build(lines, &mut work)?;
    let rooms = graph.rooms(page, mm, lines, &mut work, prior)?;
    Ok((graph.export(page), rooms))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall(id: &str, a: (f64, f64), b: (f64, f64)) -> Line {
        Line {
            id: id.into(),
            start: Point::new(a.0, a.1),
            end: Point::new(b.0, b.1),
            thickness: 0.1,
            kind: Kind::Wall,
        }
    }
    fn link(id: &str, kind: Kind, a: (f64, f64), b: (f64, f64)) -> Line {
        Line {
            kind,
            thickness: 0.,
            ..wall(id, a, b)
        }
    }
    fn square(min: f64, max: f64) -> Vec<Line> {
        vec![
            wall("n", (min, min), (max, min)),
            wall("e", (max, min), (max, max)),
            wall("s", (max, max), (min, max)),
            wall("w", (min, max), (min, min)),
        ]
    }

    #[test]
    fn split_crossings_and_deduplicate_collinear_stock_at_any_angle() {
        let mut walls = square(0., 10.);
        walls.extend([
            wall("across", (0., 5.), (10., 5.)),
            wall("down", (5., 0.), (5., 10.)),
            wall("overlap", (8., 5.), (2., 5.)),
        ]);
        for w in &mut walls {
            let rotate = |p: Point| Point::new(0.8 * p.x - 0.6 * p.y, 0.6 * p.x + 0.8 * p.y);
            w.start = rotate(w.start);
            w.end = rotate(w.end);
        }
        let (graph, result) = reconstruct(2, &walls, Some(100.)).unwrap();
        assert_eq!(graph["edges"].as_array().unwrap().len(), 14);
        let rooms = result["rooms"].as_array().unwrap();
        assert_eq!(rooms.len(), 4);
        for room in rooms {
            assert!((room["areaDrawingUnitsSquared"].as_f64().unwrap() - 25.).abs() < 1e-10);
            assert!((room["areaSquareMeters"].as_f64().unwrap() - 0.25).abs() < 1e-10);
            assert_eq!(room["requiresReview"], true);
        }
    }

    #[test]
    fn deleting_a_threshold_invalidates_both_rooms_without_phantom_reclosure() {
        let mut walls = square(0., 10.);
        walls.extend([
            wall("jamb_a", (5., 0.), (5., 4.)),
            wall("jamb_b", (5., 6.), (5., 10.)),
            link("portal", Kind::Door, (5., 4.), (5., 6.)),
        ]);
        let (graph, r) = reconstruct(1, &walls, None).unwrap();
        assert_eq!(r["rooms"].as_array().unwrap().len(), 2);
        assert!(r["rooms"][0].get("areaSquareMeters").is_none());
        assert_eq!(r["doorConnections"][0]["status"], "BetweenRooms");
        assert!(
            graph["edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["openingIds"] == json!(["portal"])
                    && e["contributesWallMaterial"] == false)
        );
        walls.pop();
        let (_, r) = reconstruct(1, &walls, None).unwrap();
        assert_eq!(r["rooms"], json!([]));
        assert_eq!(
            r["uncertainBoundaries"][0]["reason"],
            "UnresolvedInteriorPartitions"
        );
    }

    #[test]
    fn only_supported_contacts_and_windows_can_close_measured_gaps() {
        let mut lines = square(0., 10.);
        lines[0].end.x = 7.;
        lines.push(link("window", Kind::Window, (7., 0.), (9.99, 0.)));
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        assert_eq!(g["unsupportedLinkIds"], json!(["window"]));
        assert_eq!(r["rooms"], json!([]));
        lines.push(link("contact", Kind::Joint, (9.99, 0.), (10., 0.)));
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        assert_eq!(r["rooms"][0]["openingIds"], json!(["window"]));
        assert_eq!(r["rooms"][0]["reviewReason"], "PossibleVoid");
        assert_eq!(
            g["edges"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["contributesWallMaterial"] == false)
                .count(),
            2
        );
        lines.push(wall("crossing", (9., -1.), (9., 1.)));
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        assert_eq!(g["unsupportedLinkIds"], json!(["window"]));
        assert_eq!(r["rooms"], json!([]));
    }

    #[test]
    fn portals_cannot_bootstrap_each_other_or_overlay_material() {
        let mut lines = square(0., 10.);
        lines[0].end.x = 7.;
        lines.extend([
            link("door", Kind::Door, (7., 0.), (8., 0.)),
            link("window", Kind::Window, (8., 0.), (10., 0.)),
        ]);
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        assert_eq!(g["unsupportedLinkIds"], json!(["door", "window"]));
        assert_eq!(r["rooms"], json!([]));
        lines.pop();
        lines[0].end.x = 10.;
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        assert_eq!(g["unsupportedLinkIds"], json!(["door"]));
        assert_eq!(r["doorConnections"][0]["status"], "NoSupportedThreshold");
    }

    #[test]
    fn never_bridge_small_real_gaps_or_double_count_nested_faces() {
        let mut walls = square(0., 10.);
        walls[0].start.x = 1e-7;
        assert_eq!(reconstruct(1, &walls, None).unwrap().1["rooms"], json!([]));
        walls[0].start.x = 0.;
        walls.extend(square(2., 4.));
        let (_, r) = reconstruct(1, &walls, None).unwrap();
        assert_eq!(r["rooms"].as_array().unwrap().len(), 1);
        assert_eq!(r["rooms"][0]["areaDrawingUnitsSquared"], 4.);
        assert_eq!(r["uncertainBoundaries"][0]["reason"], "NestedBoundary");
        let (_, r) = reconstruct(1, &square(0., 0.15), None).unwrap();
        assert_eq!(r["excludedSliverCount"], 1);
    }

    #[test]
    fn source_assembly_requires_stock_at_both_ends_even_after_edits() {
        let mut lines = square(0., 10.);
        lines[0].end.x = 6.;
        lines.extend([
            link("glass", Kind::SourceWindow, (6., 0.), (8., 0.)),
            link("door", Kind::SourceDoor, (8., 0.), (9., 0.)),
            link("first", Kind::Joint, (9., 0.), (9.5, 0.)),
            link("second", Kind::Joint, (9.5, 0.), (10., 0.)),
        ]);
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        assert_eq!(g["unsupportedLinkIds"], json!([]));
        assert_eq!(r["rooms"][0]["areaDrawingUnitsSquared"], 100.);
        assert_eq!(r["doorConnections"][0]["status"], "OneSided");
        lines.pop();
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        assert_eq!(r["rooms"], json!([]));
        assert_eq!(g["unsupportedLinkIds"], json!(["door", "first", "glass"]));
    }

    #[test]
    fn pocket_rails_enclose_a_cavity_even_when_the_rails_are_thin() {
        let lines = [
            wall("left", (0., 0.), (0., 5.)),
            wall("right", (1., 0.), (1., 5.)),
            link("a", Kind::PocketJoint, (0., 0.), (0.5, 0.)),
            link("b", Kind::PocketJoint, (0.5, 0.), (1., 0.)),
            link("c", Kind::PocketJoint, (0., 5.), (0.5, 5.)),
            link("d", Kind::PocketJoint, (0.5, 5.), (1., 5.)),
        ];
        let (_, r) = reconstruct(1, &lines, None).unwrap();
        assert_eq!(r["rooms"], json!([]));
        assert_eq!(r["excludedSliverCount"], 1);
    }

    #[test]
    fn unsupported_opening_symbol_never_acquires_a_threshold_on_unrelated_edit() {
        let mut sheet = super::super::Sheet {
            number: 1,
            width: 10.,
            height: 10.,
            walls: vec![],
            openings: vec![json!({
                "id":"door", "kind":"Door", "start":Point::new(1.,0.), "end":Point::new(2.,0.)
            })],
            changed: HashSet::from(["unrelated".into()]),
            portals: HashSet::new(),
            scale: None,
        };
        let source = json!({"wallGraph":{"nodes":[],"edges":[]}});
        assert!(sheet.lines(&source).unwrap().is_empty());
        sheet.portals.insert("door".into());
        assert_eq!(sheet.lines(&source).unwrap()[0].kind, Kind::Door);
    }

    #[test]
    fn known_free_return_survives_but_new_interior_geometry_requires_review() {
        let mut lines = square(0., 10.);
        lines.push(wall("return", (2., 0.), (2., 4.)));
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        let old = r["uncertainBoundaries"][0].clone();
        assert_eq!(old["reason"], "UnresolvedInteriorPartitions");
        let src = json!({"wallGraph":g,"placementRoomReconstruction":{"rooms":[old]}});
        let prior = Prior::read(&src, &HashSet::new(), &HashSet::new());
        lines.push(wall("elsewhere", (20., 1.), (20., 5.)));
        let (_, r) = reconstruct_with_source(1, &lines, None, &prior).unwrap();
        assert_eq!(r["rooms"].as_array().unwrap().len(), 1);
        lines.push(wall("broken", (4., 1.), (4., 5.)));
        let (_, r) = reconstruct_with_source(1, &lines, None, &prior).unwrap();
        assert_eq!(r["rooms"], json!([]));
        assert_eq!(
            r["uncertainBoundaries"][0]["reason"],
            "UnresolvedInteriorPartitions"
        );
    }

    #[test]
    fn unchanged_threshold_in_an_existing_free_return_survives_an_unrelated_edit() {
        let mut lines = square(0., 10.);
        lines.extend([
            wall("a", (2., 0.), (2., 1.)),
            link("door", Kind::SourceDoor, (2., 1.), (2., 2.)),
            wall("b", (2., 2.), (2., 4.)),
        ]);
        let (g, r) = reconstruct(1, &lines, None).unwrap();
        let old = r["uncertainBoundaries"][0].clone();
        let src = json!({"wallGraph":g,"placementRoomReconstruction":{"rooms":[old]}});
        let outside = HashSet::from(["elsewhere".into()]);
        lines.push(wall("elsewhere", (20., 1.), (20., 5.)));
        let prior = Prior::read(&src, &outside, &HashSet::new());
        let (_, r) = reconstruct_with_source(1, &lines, None, &prior).unwrap();
        assert_eq!(r["rooms"].as_array().unwrap().len(), 1);
        let changed = Prior::read(&src, &outside, &HashSet::from(["door".into()]));
        let (_, r) = reconstruct_with_source(1, &lines, None, &changed).unwrap();
        assert_eq!(r["rooms"], json!([]));
    }

    #[test]
    fn invalid_input_cannot_leave_partial_room_data() {
        assert!(reconstruct(1, &[], Some(f64::INFINITY)).is_err());
        assert!(reconstruct(1, &square(0., 10.), Some(1e300)).is_err());
        assert!(reconstruct(1, &square(1., 1.), None).is_err());
        assert!(reconstruct(1, &square(0., f64::NAN), None).is_err());
    }
}
