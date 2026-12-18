//! Verify a missing envelope from the final, cut wall axes. Room face walks
//! already exclude crossing and overlapping axes. Cancel exactly reversed
//! half-edges, then check the remaining ring against the original graph rows
//! and the finite solids. No geometry is moved or inserted by this projection.
use super::super::rooms::bypass;
use crate::model::{Point, inside, on_segment};
use crate::placement::point_key;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(in crate::export::placement) fn attach(packet: &mut Value, framed_branches: bool) {
    if let Some((ring, doors)) = boundary_for(packet, framed_branches) {
        if let Some(records) =
            packet["placementRoomReconstruction"]["doorConnections"].as_array_mut()
        {
            for record in records {
                let Some((room, outside)) =
                    record["openingId"].as_str().and_then(|id| doors.get(id))
                else {
                    continue;
                };
                let outside = *outside;
                let inside = 1 - outside;
                let sides = &record["sides"];
                if record["status"] == "OneSided"
                    && sides[outside]["kind"] == "Unresolved"
                    && sides[inside]["kind"] == "Room"
                    && sides[inside]["roomId"] == room.as_str()
                    && record["roomIds"]
                        .as_array()
                        .is_some_and(|v| v.len() == 1 && v[0] == room.as_str())
                {
                    record["sides"][outside] = json!({"kind":"Exterior"});
                    record["status"] = json!("RoomToExterior");
                }
            }
        }
        packet["placementExteriorReconstruction"] = json!({
            "basis":if doors.is_empty(){"FinalWallGraphShell"}else{"FinalWallGraphRoomUnion"},
            "boundaryCandidates":[ring],
            "requiresReview":true
        });
    }
}

fn point(v: &Value) -> Option<Point> {
    let p = Point::new(v["x"].as_f64()?, v["y"].as_f64()?);
    p.finite().then_some(p)
}

fn source(v: &Value) -> bool {
    v["sourceIds"].as_array().is_some_and(|ids| {
        ids.first()
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
    })
}

fn pair(ids: &Value, a: &str, b: &str) -> bool {
    a != b
        && ids
            .as_array()
            .is_some_and(|v| v.len() == 2 && ((v[0] == a && v[1] == b) || (v[1] == a && v[0] == b)))
}

fn solid(edge: &Value) -> Option<&str> {
    let [wall] = edge["wallIds"].as_array()?.as_slice() else {
        return None;
    };
    (edge["contributesWallMaterial"] == true && edge["openingIds"].as_array()?.is_empty())
        .then_some(wall.as_str()?)
}

fn at_cap(barrier: &Value, p: Point) -> bool {
    let span = &barrier["spans"][0];
    point(&span["start"]) == Some(p) || point(&span["end"]) == Some(p)
}

fn bypass_threshold(o: &Value, e: &Value) -> bool {
    e["connectionId"]
        .as_str()
        .and_then(|v| v.strip_prefix("bypass-portal:"))
        .is_some_and(|id| o["id"] == id)
        && bypass(o)
}

// Door ID -> (interior room ID, outward side of the directed placement threshold).
type DoorSides = HashMap<String, (String, usize)>;

fn framed_packet(packet: &Value) -> Option<()> {
    let ready: HashSet<_> = packet["walls"]
        .as_array()?
        .iter()
        .filter(|w| w["decision"]["status"] == "Ready")
        .filter(|w| {
            matches!(
                w["decision"]["reason"].as_str(),
                Some("source_bounded_framed_stock" | "source_bounded_stud_return")
            ) && w["sourceIds"].as_array().is_some_and(|s| s.len() >= 4)
        })
        .filter_map(|w| w["wallId"].as_str())
        .collect();
    for b in packet["barriers"].as_array()? {
        if !ready.contains(b["wallId"].as_str()?) || b["sourceIds"].as_array()?.len() < 4 {
            return None;
        }
    }
    Some(())
}

fn boundary_for(packet: &Value, framed_branches: bool) -> Option<(Value, DoorSides)> {
    let report = &packet["placementRoomReconstruction"];
    let rooms = report["rooms"].as_array()?;
    let edges = packet["wallGraph"]["edges"].as_array()?;
    let nodes = packet["wallGraph"]["nodes"].as_array()?;
    let unresolved = report["uncertainBoundaries"].as_array()?;
    let legacy_shell = rooms.is_empty()
        && unresolved.len() == 1
        && unresolved[0]["reason"] == "UnresolvedInteriorPartitions";
    // A branch can split off a real room without resolving all other
    // partitions. Only use those other faces in an envelope calculation.
    // They stay uncertain and cannot supply door-to-room assignments.
    let framed = framed_branches
        && !unresolved.is_empty()
        && unresolved
            .iter()
            .all(|v| v["reason"] == "UnresolvedInteriorPartitions")
        && framed_packet(packet).is_some();
    let shell = legacy_shell || framed;
    if (!shell && (rooms.len() < 2 || !unresolved.is_empty()))
        || !packet["exteriorConnections"]["boundaryCandidates"]
            .as_array()?
            .is_empty()
        || packet["exteriorEnclosures"]
            .as_array()?
            .iter()
            .any(|r| r["closed"] == true)
        || edges.len() > 100_000
        || nodes.len() > edges.len() * 2
    {
        return None;
    }
    let mut at = HashMap::new();
    let mut ids = HashMap::new();
    let mut pts = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let p = point(&n["position"])?;
        if ids.insert(n["id"].as_str()?, i).is_some() || at.insert(point_key(p), i).is_some() {
            return None;
        }
        pts.push(p);
    }
    let mut links = HashMap::new();
    let mut ends = Vec::new();
    for (i, e) in edges.iter().enumerate() {
        let a = *ids.get(e["startNodeId"].as_str()?)?;
        let b = *ids.get(e["endNodeId"].as_str()?)?;
        if a == b
            || !e["curve"].is_null()
            || links.insert((a, b), i).is_some()
            || links.insert((b, a), i).is_some()
        {
            return None;
        }
        ends.push((a, b));
    }
    let mut used = HashMap::new();
    let mut area = 0.;
    for room in rooms.iter().chain(unresolved) {
        let poly = room["polygon"].as_array()?;
        let index = |v: &Value| at.get(&point_key(point(v)?)).copied();
        let mut a = index(poly.last()?)?;
        area += room["areaDrawingUnitsSquared"].as_f64()?;
        for p in poly {
            let b = index(p)?;
            if !links.contains_key(&(a, b)) || used.insert((a, b), room).is_some() {
                return None;
            }
            a = b;
        }
    }
    let mut next = HashMap::new();
    for &(a, b) in used.keys() {
        if !used.contains_key(&(b, a)) && next.insert(a, b).is_some() {
            return None;
        }
    }
    let n = next.len();
    // Bound the independent full-graph containment and intersection checks.
    if n < 4 || n.checked_mul(edges.len())? > 4_000_000 {
        return None;
    }
    let first = *next.keys().min()?;
    let mut a = first;
    let mut walk = Vec::new();
    let mut indices = Vec::new();
    let mut polygon = Vec::new();
    while let Some(b) = next.remove(&a) {
        walk.push(a);
        indices.push(links[&(a, b)]);
        polygon.push(pts[a]);
        a = b;
    }
    if a != first || walk.len() != n {
        return None;
    }
    let measured = polygon
        .windows(2)
        .map(|p| (p[0] - polygon[0]).cross(p[1] - polygon[0]))
        .sum::<f64>()
        * 0.5;
    if !measured.is_finite() || measured <= 0. || (area - measured).abs() > measured * 1e-9 {
        return None;
    }
    let barriers: HashMap<_, _> = packet["barriers"]
        .as_array()?
        .iter()
        .filter_map(|b| Some((b["wallId"].as_str()?, b)))
        .collect();
    let apertures: HashMap<_, _> = packet["openings"]
        .as_array()?
        .iter()
        .filter_map(|o| Some((o["id"].as_str()?, o)))
        .collect();
    let mut seen = HashSet::new();
    let mut budget = 1_000_000usize;
    for uncertain in unresolved {
        let doors = uncertain["interiorOpeningIds"].as_array()?;
        if doors.len() < (if framed { 1 } else { 2 }) {
            return None;
        }
        let face = uncertain["polygon"].as_array()?;
        budget = budget.checked_sub(
            doors
                .len()
                .checked_mul(n + if framed { face.len() } else { 0 })?,
        )?;
        let face = face.iter().map(point).collect::<Option<Vec<_>>>()?;
        for id in doors {
            let o = apertures.get(id.as_str()?)?;
            let line = match o["placementHostWallIds"].as_array()?.as_slice() {
                [] => *o,
                [l, r] if framed => {
                    // Only genuine thresholds inside an unresolved face
                    // qualify. Require the exact graph link and both caps.
                    let t = &o["placementThreshold"];
                    let (u, v) = (point(&t["start"])?, point(&t["end"])?);
                    let a = *at.get(&point_key(u))?;
                    let b = *at.get(&point_key(v))?;
                    let e = &edges[*links.get(&(a, b))?];
                    if e["connectionKind"] != "DoorThreshold"
                        || (o["evidence"] == "CappedBypassDoor" && !bypass_threshold(o, e))
                        || e["contributesWallMaterial"] != false
                        || e["openingIds"].as_array()?.as_slice() != std::slice::from_ref(id)
                        || !pair(&e["materialWallIds"], l.as_str()?, r.as_str()?)
                        || used.contains_key(&(a, b))
                        || used.contains_key(&(b, a))
                    {
                        return None;
                    }
                    let l = barriers.get(l.as_str()?)?;
                    let r = barriers.get(r.as_str()?)?;
                    if !((at_cap(l, u) && at_cap(r, v)) || (at_cap(l, v) && at_cap(r, u))) {
                        return None;
                    }
                    t
                }
                _ => return None,
            };
            if o["kind"] != "Door"
                || (o["evidence"] != "WallGapSwing"
                    && !(framed && (o["evidence"] == "CappedLayeredSwing" || bypass(o))))
                || (framed && !seen.insert(id.as_str()?))
                || ![point(&line["start"])?, point(&line["end"])?]
                    .into_iter()
                    .all(|p| inside(p, &polygon) && (!framed || inside(p, &face)))
            {
                return None;
            }
        }
    }
    let mut walls = BTreeSet::new();
    let mut portals = BTreeSet::new();
    let mut windows = Vec::new();
    let mut doors = DoorSides::new();
    let mut thin = f64::INFINITY;
    let mut thick = 0_f64;
    let edge = |i: usize| &edges[indices[i % n]];
    let dir = |i: usize| (polygon[(i + 1) % n] - polygon[i % n]).unit();
    for i in 0..n {
        let e = edge(i);
        let a = polygon[i];
        let b = polygon[(i + 1) % n];
        if let Some(wall) = solid(e) {
            let body = *barriers.get(wall)?;
            let [span] = body["spans"].as_array()?.as_slice() else {
                return None;
            };
            let w = body["thickness"].as_f64()?;
            let u = point(&span["start"])?;
            let v = point(&span["end"])?;
            if !source(body)
                || body["thicknessKnown"] != true
                || !span["curve"].is_null()
                || w <= 0.
                || [a, b]
                    .iter()
                    .any(|&p| on_segment(p, u, v).0.distance(p) > w * 1e-8)
            {
                return None;
            }
            thin = thin.min(w);
            thick = thick.max(w);
            walls.insert(wall);
            continue;
        }
        if (shell || framed_branches)
            && e["connectionId"]
                .as_str()
                .is_some_and(|id| id.contains(":framed-corner:"))
        {
            framed_hub(edges, &indices, &polygon, i, &barriers, framed_branches)?;
            continue;
        }
        // A measured mitre uses two arms through the same vertex. Check
        // both adjoining solids and both half-widths, including a joint
        // that wraps around the start of the directed face walk.
        if e["connectionId"]
            .as_str()
            .is_some_and(|id| id.contains(":composite-joint:"))
        {
            let j = if edge(i + 1)["connectionId"] == e["connectionId"] {
                i
            } else if edge(i + n - 1)["connectionId"] == e["connectionId"] {
                i + n - 1
            } else {
                return None;
            };
            let left = solid(edge(j + n - 1))?;
            let right = solid(edge(j + 2))?;
            let [a, h, b] = [j, j + 1, j + 2].map(|v| polygon[v % n]);
            let first = edge(j);
            let second = edge(j + 1);
            if ![first, second].iter().all(|v| {
                v["connectionKind"] == "SourceBackedLiningContact"
                    && v["contributesWallMaterial"] == false
                    && v["wallIds"].as_array().is_some_and(Vec::is_empty)
                    && v["openingIds"].as_array().is_some_and(Vec::is_empty)
                    && pair(&v["materialWallIds"], left, right)
                    && v["sourceIds"]
                        .as_array()
                        .is_some_and(|s| s.len() == 2 && s[0] != s[1])
                    && source(v)
            }) || first["sourceIds"] != second["sourceIds"]
            {
                return None;
            }
            let l = *barriers.get(left)?;
            let r = *barriers.get(right)?;
            let wl = l["thickness"].as_f64()?;
            let wr = r["thickness"].as_f64()?;
            if !at_cap(l, a)
                || !at_cap(r, b)
                || dir(j + n - 1).dot(dir(j)) < 0.999999
                || dir(j + 1).dot(dir(j + 2)) < 0.999999
                || dir(j).dot(dir(j + 1)).abs() > 1e-6
                || (a.distance(h) - 0.5 * wr).abs() > wr * 0.002
                || (b.distance(h) - 0.5 * wl).abs() > wl * 0.002
                || ![l, r].iter().all(|w| {
                    w["sourceIds"].as_array().is_some_and(|ids| {
                        ids.iter()
                            .any(|s| first["sourceIds"].as_array().unwrap().contains(s))
                    })
                })
            {
                return None;
            }
            continue;
        }
        // A logical contact must name the actual solids on either side.
        let prev = i + n - 1;
        let left = solid(edge(prev))?;
        let right = solid(edge(i + 1))?;
        if e["contributesWallMaterial"] != false
            || !e["wallIds"].as_array()?.is_empty()
            || !pair(&e["materialWallIds"], left, right)
            || !e["connectionId"].is_string()
        {
            return None;
        }
        let d = dir(i);
        let openings = e["openingIds"].as_array()?;
        if e["connectionKind"] == "SourceBackedLiningContact" {
            // A butt joint spans only the half-thickness of its cross wall.
            let cross = if d.dot(dir(prev)) > 0.9999 {
                right
            } else if d.dot(dir(i + 1)) > 0.9999 {
                left
            } else {
                return None;
            };
            let half = barriers.get(cross)?["thickness"].as_f64()? * 0.5;
            if !openings.is_empty()
                || !source(e)
                || dir(prev).dot(dir(i + 1)).abs() > 0.001
                || (a.distance(b) - half).abs() > half * 0.001
            {
                return None;
            }
            continue;
        }
        let [id] = openings.as_slice() else {
            return None;
        };
        let id = id.as_str()?;
        let o = *apertures.get(id)?;
        let t = &o["placementThreshold"];
        let (u, v) = (point(&t["start"])?, point(&t["end"])?);
        if !source(o)
            || (o["evidence"] == "CappedBypassDoor" && !(framed_branches && bypass_threshold(o, e)))
            || !portals.insert(id)
            || !pair(&o["placementHostWallIds"], left, right)
            || !((a == u && b == v) || (a == v && b == u))
            || !at_cap(barriers.get(left)?, a)
            || !at_cap(barriers.get(right)?, b)
            || d.dot(dir(prev)) < 0.9999
            || d.dot(dir(i + 1)) < 0.9999
        {
            return None;
        }
        match (e["connectionKind"].as_str()?, o["kind"].as_str()?) {
            ("WindowThreshold", "Window") => windows.push(d),
            ("DoorThreshold", "Door") => {
                // The side convention in rooms::door_connections is relative
                // to the directed threshold, not the order of the face walk.
                // A positive face has its interior on the left. Require both
                // incidence and opposite signed probes of the full envelope.
                let room = used[&(walk[i], walk[(i + 1) % n])];
                let outside = usize::from(u == a);
                let mid = (u + v) * 0.5;
                let normal = Point::new(u.y - v.y, v.x - u.x) * 1e-4;
                let probes = [mid + normal, mid - normal];
                if inside(probes[outside], &polygon) || !inside(probes[1 - outside], &polygon) {
                    return None;
                }
                if !shell {
                    doors.insert(id.to_owned(), (room["id"].as_str()?.to_owned(), outside));
                }
            }
            _ => return None,
        }
    }
    // Require a coherent heavy envelope with windows facing opposite ways
    // and an entrance. A closed room alone is not exterior evidence.
    if walls.len() < 4
        || (framed
            && apertures
                .iter()
                .any(|(id, o)| o["kind"] == "Window" && !portals.contains(id)))
        || thick > (if shell { 1.03 } else { 1.02 }) * thin
        || measured < 16. * thick * thick
        || (if shell {
            portals.len() <= windows.len()
        } else {
            doors.is_empty()
        })
        || !windows
            .iter()
            .any(|a| windows.iter().any(|&b| a.dot(b) < -0.99))
    {
        return None;
    }
    let ring: HashSet<_> = walk.iter().copied().collect();
    for (i, &(a, b)) in ends.iter().enumerate() {
        if indices.contains(&i) {
            continue;
        }
        // A dangling return cannot cross the shell. A physical wall may
        // project beyond the axis at a corner by the other half of the cap.
        for k in 0..n {
            let (c, d) = (walk[k], walk[(k + 1) % n]);
            if [a, b].iter().any(|&u| u == c || u == d) {
                continue;
            }
            if intersects(pts[a], pts[b], pts[c], pts[d]) {
                return None;
            }
        }
        for (u, v) in [(a, b), (b, a)] {
            if ring.contains(&u) || inside(pts[u], &polygon) {
                continue;
            }
            let wall = solid(&edges[i])?;
            if !ring.contains(&v)
                || !walls.contains(wall)
                || !at_cap(barriers.get(wall)?, pts[u])
                || pts[u].distance(pts[v]) > 0.501 * thick
            {
                return None;
            }
        }
    }
    let node_ids: Vec<_> = walk.iter().map(|&i| &nodes[i]["id"]).collect();
    Some((
        json!({
            "id":format!("p{}:placement-exterior:1", packet["pageNumber"].as_u64()?),
            "nodeIds":node_ids,"edgeIndices":indices,"polygon":polygon,
            "wallIds":walls,"openingIds":portals,"closed":true,
            "areaDrawingUnitsSquared":measured,"areaBasis":"wall_axis_connection_boundary",
            "exteriorStatus":"source_supported_final_wall_axis_cycle",
            "requiresReview":true
        }),
        doors,
    ))
}

// Validate two consecutive arms of an authored stud hub on the shell.
// A return at a T continues inward and never becomes exterior material.
fn framed_hub(
    edges: &[Value],
    indices: &[usize],
    poly: &[Point],
    i: usize,
    barriers: &HashMap<&str, &Value>,
    framed_branches: bool,
) -> Option<()> {
    let n = poly.len();
    let edge = |j: usize| &edges[indices[j % n]];
    let at = |j: usize| poly[j % n];
    let dir = |j: usize| (at(j + 1) - at(j)).unit();
    let id = &edge(i)["connectionId"];
    let j = if edge(i + 1)["connectionId"] == *id {
        i
    } else if edge(i + n - 1)["connectionId"] == *id {
        i + n - 1
    } else {
        return None;
    };
    let a = edge(j);
    let b = edge(j + 1);
    let left = solid(edge(j + n - 1))?;
    let right = solid(edge(j + 2))?;
    let bodies = a["materialWallIds"].as_array()?;
    let proof = a["sourceIds"].as_array()?;
    if left == right
        || a["connectionKind"] != b["connectionKind"]
        || b["materialWallIds"] != a["materialWallIds"]
        || a["sourceIds"] != b["sourceIds"]
        || proof.len() < 4
        || proof.len() > 64
        || ![a, b].iter().all(|v| {
            v["contributesWallMaterial"] == false
                && v["openingIds"].as_array().is_some_and(Vec::is_empty)
                && v["wallIds"].as_array().is_some_and(Vec::is_empty)
        })
    {
        return None;
    }
    let l = *barriers.get(left)?;
    let r = *barriers.get(right)?;
    let wl = l["thickness"].as_f64()?;
    let wr = r["thickness"].as_f64()?;
    let [p, h, q] = [at(j), at(j + 1), at(j + 2)];
    if !at_cap(l, p)
        || !at_cap(r, q)
        || !bodies.iter().any(|v| v == left)
        || !bodies.iter().any(|v| v == right)
        || dir(j + n - 1).dot(dir(j)) < 0.9999
        || dir(j + 1).dot(dir(j + 2)) < 0.9999
    {
        return None;
    }
    for k in bodies {
        let w = *barriers.get(k.as_str()?)?;
        let ids = w["sourceIds"].as_array()?;
        if ids.len() < 4 || ids.len() > 64 || !ids.iter().all(|s| proof.contains(s)) {
            return None;
        }
    }
    let turn = dir(j + n - 1).dot(dir(j + 2));
    let (da, db) = match (a["connectionKind"].as_str()?, bodies.len()) {
        ("SourceBackedLiningContact", 2) if turn.abs() < 1e-6 => (wr, wl),
        ("SourceBackedLiningContact", 2) if turn > 0.999999 => {
            // The branch may have a different thickness than the wall.
            // Require both uninterrupted rear rails on the adjoining
            // solids and the actual midpoint of the measured return.
            if framed_branches
                && (wl - wr).abs() <= wl.min(wr) * 0.018
                && (0.65..=1.55).contains(&(p.distance(q) / wl))
                && h.distance((p + q) * 0.5) <= wl * 1e-6
            {
                let right = r["sourceIds"].as_array()?;
                let shared: HashSet<_> = l["sourceIds"]
                    .as_array()?
                    .iter()
                    .filter(|id| right.contains(id))
                    .filter_map(Value::as_str)
                    .collect();
                if shared.len() == 2 {
                    return Some(());
                }
            }
            (wl, wr)
        }
        ("SourceBackedPartitionT", 3) if turn > 0.999999 => {
            let stem = bodies
                .iter()
                .find(|v| **v != left && **v != right)?
                .as_str()?;
            let w = *barriers.get(stem)?;
            let tip = [
                point(&w["spans"][0]["start"])?,
                point(&w["spans"][0]["end"])?,
            ]
            .into_iter()
            .min_by(|a, b| a.distance(h).total_cmp(&b.distance(h)))?;
            let t = w["thickness"].as_f64()?;
            let mut other = edges.iter().filter(|e| {
                e["connectionId"] == *id
                    && e["startNodeId"] != a["startNodeId"]
                    && e["startNodeId"] != b["startNodeId"]
            });
            let arm = other.next()?;
            if other.next().is_some() {
                return None;
            }
            if arm["endNodeId"] != a["endNodeId"]
                || arm["sourceIds"] != a["sourceIds"]
                || arm["materialWallIds"] != a["materialWallIds"]
                || arm["connectionKind"] != a["connectionKind"]
                || arm["contributesWallMaterial"] != false
                || !inside(tip, poly)
                || (tip.distance(h) - 0.5 * wl).abs() > 0.025 * wl
                || (tip - h).unit().dot(dir(j + n - 1)).abs() > 0.01
            {
                return None;
            }
            (t, t)
        }
        _ => return None,
    };
    ((p.distance(h) - 0.5 * da).abs() <= 0.025 * da
        && (q.distance(h) - 0.5 * db).abs() <= 0.025 * db)
        .then_some(())
}

fn intersects(a: Point, b: Point, c: Point, d: Point) -> bool {
    a.x.min(b.x) <= c.x.max(d.x)
        && c.x.min(d.x) <= a.x.max(b.x)
        && a.y.min(b.y) <= c.y.max(d.y)
        && c.y.min(d.y) <= a.y.max(b.y)
        && (b - a).cross(c - a) * (b - a).cross(d - a) <= 0.
        && (d - c).cross(a - c) * (d - c).cross(b - c) <= 0.
}

#[cfg(test)]
mod tests {
    use super::*;
    fn boundary(packet: &Value) -> Option<(Value, DoorSides)> {
        boundary_for(packet, false)
    }

    // Two room faces with a shared partition, a physical corner return,
    // opposite glazing and an entrance. IDs deliberately follow face order
    // rather than the labels used by the scanner.
    fn packet() -> Value {
        let coords = [
            (0, 0),
            (3, 0),
            (7, 0),
            (10, 0),
            (20, 0),
            (20, 6),
            (20, 14),
            (20, 20),
            (10, 20),
            (7, 20),
            (3, 20),
            (0, 20),
            (0, 1),
        ];
        let p = |i: usize| Point::new(f64::from(coords[i].0), f64::from(coords[i].1));
        let id = |i: usize| format!("node-{i}");
        let wall = |i: usize| format!("body-{i}");
        let nodes: Vec<_> = (0..coords.len())
            .map(|i| json!({"position":p(i),"id":id(i)}))
            .collect();
        let mut edges = Vec::new();
        let mut barriers = Vec::new();
        let mut openings = Vec::new();
        let n = coords.len();
        for i in 0..=n {
            let (a, b) = if i == n { (3, 8) } else { (i, (i + 1) % n) };
            let mut edge = json!({"startNodeId":id(a),"endNodeId":id(b),
                "wallIds":[],"openingIds":[],"contributesWallMaterial":false});
            if matches!(i, 1 | 5 | 9 | 12) {
                let hosts = [wall(i - 1), wall(b)];
                edge["materialWallIds"] = json!(hosts);
                edge["connectionId"] = json!(format!("link-{i}"));
                if i == 12 {
                    edge["connectionKind"] = json!("SourceBackedLiningContact");
                    edge["sourceIds"] = json!(["cap"]);
                } else {
                    let kind = if i == 5 { "Door" } else { "Window" };
                    let key = format!("portal-{i}");
                    edge["connectionKind"] = json!(format!("{kind}Threshold"));
                    edge["openingIds"] = json!([key]);
                    openings.push(json!({"id":key,"kind":kind,"sourceIds":["frame"],
                        "placementThreshold":{"start":p(b),"end":p(a)},"placementHostWallIds":hosts}));
                }
            } else {
                edge["wallIds"] = json!([wall(i)]);
                edge["contributesWallMaterial"] = json!(true);
                barriers.push(json!({"wallId":wall(i),"thickness":2,"thicknessKnown":true,
                    "sourceIds":["ink"],"spans":[{"start":p(a),"end":p(b)}]}));
            }
            edges.push(edge);
        }
        let face = |ii: &[usize]| {
            json!({"id":format!("room-{}",ii[0]),"areaDrawingUnitsSquared":200,
            "polygon":ii.iter().map(|&i| p(i)).collect::<Vec<_>>()})
        };
        json!({"pageNumber":3,"wallGraph":{"edges":edges,"nodes":nodes},
            "placementRoomReconstruction":{"rooms":[face(&[0,1,2,3,8,9,10,11,12]),face(&[3,4,5,6,7,8])],
                "uncertainBoundaries":[],"doorConnections":[]},
            "exteriorConnections":{"boundaryCandidates":[]},"exteriorEnclosures":[],
            "barriers":barriers,"openings":openings})
    }

    #[test]
    fn sliding_entry_needs_both_measured_hosts_and_its_own_threshold() {
        let mut p = packet();
        let door = &mut p["openings"][1];
        door["evidence"] = json!("CappedBypassDoor");
        door["operation"] = json!("Sliding");
        door["hostWallIds"] = json!([]);
        door["hostWallId"] = json!("");
        door["sourceIds"] = json!(["a", "b", "c", "d", "e", "f"]);
        assert!(boundary_for(&p, true).is_none());
        p["wallGraph"]["edges"][5]["connectionId"] = json!("bypass-portal:portal-5");
        assert!(boundary_for(&p, true).is_some());
        assert!(boundary_for(&p, false).is_none());
        p["openings"][1]["placementHostWallIds"] = json!(["body-4"]);
        assert!(boundary_for(&p, true).is_none());
    }

    #[test]
    fn a_single_unhosted_swing_and_a_complete_room_can_share_a_verified_envelope() {
        let mut p = packet();
        let mut left = p["placementRoomReconstruction"]["rooms"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        left["reason"] = json!("UnresolvedInteriorPartitions");
        left["interiorOpeningIds"] = json!(["inner"]);
        p["placementRoomReconstruction"]["uncertainBoundaries"] = json!([left]);
        p["openings"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"inner","kind":"Door",
            "evidence":"CappedLayeredSwing","start":{"x":3,"y":2},"end":{"x":3,"y":8},
            "placementHostWallIds":[]}));
        assert!(boundary_for(&p, true).is_none());
        for w in p["barriers"].as_array_mut().unwrap() {
            w["sourceIds"] = json!(["face-1", "face-2", "stud-1", "stud-2"]);
        }
        p["walls"] = p["barriers"].clone();
        for w in p["walls"].as_array_mut().unwrap() {
            w["decision"] = json!({"status":"Ready","reason":"source_bounded_framed_stock"});
        }
        assert!(boundary(&p).is_none());
        let before = p["placementRoomReconstruction"].clone();
        attach(&mut p, true);
        assert_eq!(
            p["placementExteriorReconstruction"]["basis"],
            "FinalWallGraphShell"
        );
        assert_eq!(before, p["placementRoomReconstruction"]);
        let mut bad = p.clone();
        bad["openings"][3]["end"]["x"] = json!(14.);
        assert!(boundary_for(&bad, true).is_none());
        let mut bad = p.clone();
        bad["walls"][1]["decision"]["reason"] = json!("other");
        assert!(boundary_for(&bad, true).is_none());
        // A peeled branch can support a real threshold without dividing
        // the entire room. Its claimed hosts must exist on that exact link.
        let mut dangling = p.clone();
        let d = &mut dangling["openings"][3];
        d["placementHostWallIds"] = json!(["post-a", "post-b"]);
        d["placementThreshold"] = json!({"start":d["start"],"end":d["end"]});
        assert!(boundary_for(&dangling, true).is_none());
        for (name, y) in [("a", 1), ("b", 2), ("c", 8), ("d", 9)] {
            dangling["wallGraph"]["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                "id":name,"position":{"x":3,"y":y}}));
        }
        for (wall, start, end, y1, y2) in [("post-a", "a", "b", 1, 2), ("post-b", "c", "d", 8, 9)] {
            let body = json!({"wallId":wall,"sourceIds":["face-1","face-2","stud-1","stud-2"],
                "decision":{"status":"Ready","reason":"source_bounded_framed_stock"},
                "spans":[{"start":{"x":3,"y":y1},"end":{"x":3,"y":y2}}]});
            dangling["barriers"]
                .as_array_mut()
                .unwrap()
                .push(body.clone());
            dangling["walls"].as_array_mut().unwrap().push(body);
            dangling["wallGraph"]["edges"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                "startNodeId":start,"endNodeId":end,"contributesWallMaterial":true,
                "wallIds":[wall],"openingIds":[]}));
        }
        dangling["wallGraph"]["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({
            "startNodeId":"b","endNodeId":"c","contributesWallMaterial":false,
            "connectionKind":"DoorThreshold","materialWallIds":["post-a","post-b"],
            "wallIds":[],"openingIds":["inner"]}));
        assert!(boundary_for(&dangling, true).is_some());
        dangling["openings"][3]["placementThreshold"]["start"]["y"] = json!(2.01);
        assert!(boundary_for(&dangling, true).is_none());
        p["openings"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"other","kind":"Window"}));
        assert!(boundary_for(&p, true).is_none());
    }

    #[test]
    fn unequal_width_branch_requires_two_shared_backing_rails_and_exact_midpoint() {
        let at = Point::new;
        let mut poly = [
            at(0., 0.),
            at(8., 0.),
            at(9.3, 0.),
            at(10.6, 0.),
            at(20., 0.),
        ];
        let l = json!({"sourceIds":["face","stud","a","b"],"thickness":2.,"spans":[{"start":poly[0],"end":poly[1]}]});
        let r = json!({"sourceIds":["face","stud","c","d"],"thickness":2.,"spans":[{"start":poly[3],"end":poly[4]}]});
        let make =
            |id: &str| json!({"wallIds":[id],"contributesWallMaterial":true,"openingIds":[]});
        let arm = json!({"wallIds":[],"openingIds":[],"contributesWallMaterial":false,
            "connectionKind":"SourceBackedLiningContact","connectionId":"c",
            "materialWallIds":["l","r"],"sourceIds":["face","stud","a","b","c","d","other"]});
        let edges = [make("l"), arm.clone(), arm, make("r")];
        let check = |p: &[Point], right: &Value, enabled: bool| {
            framed_hub(
                &edges,
                &[0, 1, 2, 3, 0],
                p,
                1,
                &HashMap::from([("l", &l), ("r", right)]),
                enabled,
            )
            .is_some()
        };
        assert!(!check(&poly, &r, false));
        assert!(check(&poly, &r, true));
        let mut bad = r.clone();
        bad["sourceIds"][1] = json!("other");
        assert!(!check(&poly, &bad, true));
        poly[2].x += 0.01;
        assert!(!check(&poly, &r, true));
    }

    #[test]
    fn verified_shell_leaves_unassigned_rooms_and_doors_for_review() {
        let mut p = packet();
        let mut ring = p["placementRoomReconstruction"]["rooms"][0].clone();
        ring["polygon"] = Value::Array(
            p["wallGraph"]["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n["position"].clone())
                .collect(),
        );
        ring["reason"] = json!("UnresolvedInteriorPartitions");
        ring["areaDrawingUnitsSquared"] = json!(400.);
        ring["interiorOpeningIds"] = json!(["inner-1", "inner-2"]);
        for (id, x) in [("inner-1", 4), ("inner-2", 16)] {
            p["openings"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":id,"kind":"Door","evidence":"WallGapSwing",
                "start":{"x":x,"y":3},"end":{"x":x,"y":10},"placementHostWallIds":[]}));
        }
        p["placementRoomReconstruction"]["rooms"] = json!([]);
        p["placementRoomReconstruction"]["uncertainBoundaries"] = json!([ring]);
        let before = p["placementRoomReconstruction"].clone();
        attach(&mut p, false);
        assert_eq!(
            p["placementExteriorReconstruction"]["basis"],
            "FinalWallGraphShell"
        );
        assert_eq!(p["placementRoomReconstruction"], before);
        p["openings"][3]["end"]["y"] = json!(23.);
        assert!(boundary(&p).is_none());
    }

    #[test]
    fn a_verified_mitre_needs_two_legs_and_two_distinct_cores() {
        let mut p = packet();
        let tip = json!({"x":1,"y":0});
        let zero = json!({"x":0,"y":0});
        p["wallGraph"]["nodes"][0]["position"] = tip.clone();
        p["wallGraph"]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"hub","position":zero}));
        let poly = p["placementRoomReconstruction"]["rooms"][0]["polygon"]
            .as_array_mut()
            .unwrap();
        poly[0] = tip.clone();
        poly.push(zero);
        p["barriers"][0]["spans"][0]["start"] = tip;
        p["barriers"][0]["sourceIds"] = json!(["top"]);
        p["barriers"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|b| b["wallId"] == "body-11")
            .unwrap()["sourceIds"] = json!(["left"]);
        let e = &mut p["wallGraph"]["edges"][12];
        e["connectionId"] = json!("p3:composite-joint:1");
        e["endNodeId"] = json!("hub");
        e["sourceIds"] = json!(["top", "left"]);
        let mut arm = e.clone();
        arm["startNodeId"] = json!("hub");
        arm["endNodeId"] = json!("node-0");
        p["wallGraph"]["edges"].as_array_mut().unwrap().push(arm);
        assert!(boundary(&p).is_some());
        for (path, v) in [
            ("/wallGraph/edges/14/sourceIds", json!(["left", "left"])),
            (
                "/wallGraph/edges/12/connectionId",
                json!("p3:composite-joint:2"),
            ),
            ("/wallGraph/edges/14/contributesWallMaterial", json!(true)),
            ("/barriers/0/sourceIds", json!(["unrelated"])),
        ] {
            let mut changed = p.clone();
            *changed.pointer_mut(path).unwrap() = v;
            assert!(boundary(&changed).is_none(), "{path}");
        }
    }

    #[test]
    fn cancels_shared_partition_preserving_all_nonmaterial_edges() {
        let mut page = packet();
        let before = page.clone();
        attach(&mut page, false);
        let report = page
            .as_object_mut()
            .unwrap()
            .remove("placementExteriorReconstruction")
            .unwrap();
        let ring = &report["boundaryCandidates"][0];
        assert_eq!(ring["edgeIndices"], json!((0..13).collect::<Vec<_>>()));
        assert_eq!(ring["openingIds"].as_array().unwrap().len(), 3);
        assert_eq!(ring["areaDrawingUnitsSquared"], 400.);
        assert_eq!(page, before);
    }

    #[test]
    fn only_an_exact_matching_interior_side_acquires_an_exterior_neighbor() {
        for reverse in [false, true] {
            let mut page = packet();
            let mut sides = [
                json!({"kind":"Unresolved"}),
                json!({"kind":"Room","roomId":"room-3"}),
            ];
            if reverse {
                let t = &mut page["openings"][1]["placementThreshold"];
                let swap = json!({"start":t["end"],"end":t["start"]});
                *t = swap;
                sides.reverse();
            }
            let connection = json!({"openingId":"portal-5","roomIds":["room-3"],"sides":sides,"status":"OneSided"});
            page["placementRoomReconstruction"]["doorConnections"] = json!([connection]);
            let mut incorrect = page.clone();
            incorrect["placementRoomReconstruction"]["doorConnections"][0]["sides"]
                .as_array_mut()
                .unwrap()
                .reverse();
            attach(&mut incorrect, false);
            assert_eq!(
                incorrect["placementRoomReconstruction"]["doorConnections"][0]["status"],
                "OneSided"
            );
            attach(&mut page, false);
            let d = &page["placementRoomReconstruction"]["doorConnections"][0];
            assert_eq!(d["status"], "RoomToExterior");
            assert_eq!(d["sides"][usize::from(reverse)]["kind"], "Exterior");
            assert_eq!(d["sides"][usize::from(!reverse)]["roomId"], "room-3");
        }
    }

    #[test]
    fn gaps_uncertain_bridges_and_unhosted_frames_withhold_the_ring() {
        let mut gap = packet();
        gap["wallGraph"]["edges"].as_array_mut().unwrap().remove(12);
        assert!(boundary(&gap).is_none());
        for (path, value) in [
            ("/wallGraph/edges/12/sourceIds", json!([])),
            ("/wallGraph/edges/12/connectionKind", json!("NearestEnd")),
            ("/wallGraph/edges/1/contributesWallMaterial", json!(true)),
            ("/openings/0/placementHostWallIds", json!(["body-0"])),
            ("/openings/0/placementThreshold/end/x", json!(3.0001)),
            ("/barriers/0/spans/0/end/x", json!(3.5)),
            ("/exteriorConnections/boundaryCandidates", json!([{}])),
            (
                "/placementRoomReconstruction/uncertainBoundaries",
                json!([{}]),
            ),
        ] {
            let mut page = packet();
            *page.pointer_mut(path).unwrap() = value;
            assert!(boundary(&page).is_none(), "{path}");
        }
    }

    #[test]
    fn no_exterior_inference_when_glazing_is_only_on_one_side_or_a_wall_escapes() {
        let mut page = packet();
        page["openings"][2]["kind"] = json!("Door");
        page["wallGraph"]["edges"][9]["connectionKind"] = json!("DoorThreshold");
        assert!(boundary(&page).is_none());
        let mut page = packet();
        page["wallGraph"]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"spur",
            "position":{"x":10,"y":26}}));
        page["wallGraph"]["edges"].as_array_mut().unwrap().push(json!({"startNodeId":"node-8",
            "endNodeId":"spur","wallIds":["body-13"],"openingIds":[],"contributesWallMaterial":true}));
        assert!(boundary(&page).is_none());
    }
}
