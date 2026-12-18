//! Optional room-only projection. A service riser separates spaces but is
//! neither load-bearing wall stock nor a door. Never edit the placement graph.
use super::*;
use crate::model::Primitive;
use crate::placement::enclosures::simple_ring;

struct Axis {
    start: Point,
    dir: Point,
    width: f64,
    depth: f64,
}

impl Axis {
    fn local(&self, p: Point) -> Point {
        let v = p - self.start;
        Point::new(self.dir.cross(v), self.dir.dot(v))
    }
    fn blocks(&self, a: Point, b: Point, margin: f64) -> bool {
        let (a, b) = (self.local(a), self.local(b));
        a.x.min(b.x) <= margin
            && a.x.max(b.x) >= -margin
            && a.y.min(b.y) <= self.depth + margin
            && a.y.max(b.y) >= -margin
    }
}

fn role(p: &Primitive) -> Option<bool> {
    let layer = p.layer.as_deref()?;
    if layer.len() > 128 {
        return None;
    }
    let mut role = None;
    for word in layer.split(|c: char| !c.is_alphabetic()) {
        let service = match word.to_lowercase().as_str() {
            "zones" | "zone" | "зона" | "зони" | "зоны" | "sone" | "soner" | "room" | "rooms"
            | "raum" => false,
            "ventilation"
            | "ventilasjon"
            | "shaft"
            | "shafts"
            | "sjakt"
            | "schacht"
            | "вентиляція"
            | "вентиляция"
            | "шахта" => true,
            _ => continue,
        };
        if role.is_some_and(|r| r != service) {
            return None;
        }
        role = Some(service);
    }
    role
}

// Require two distinct, non-overlapping zone fills, both running to the
// receiving wall face. A layer name alone is never a boundary.
fn support(
    axis: &Axis,
    zones: &[&Primitive],
    service: &[&Primitive],
    work: &mut usize,
) -> Option<BTreeSet<String>> {
    let w = axis.width;
    let eps = w * 0.001;
    let near = |a: f64, b: f64| (a - b).abs() <= eps;
    let mut sides = [None, None];
    for &p in zones {
        let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
        else {
            continue;
        };
        if !(4..=128).contains(&points.len()) {
            continue;
        }
        charge(work, points.len().pow(2))?;
        let mut v: Vec<_> = points.iter().map(|&p| axis.local(p)).collect();
        if v.first() == v.last() {
            v.pop();
        }
        if v.len() < 4 || !simple_ring(&v, eps) {
            continue;
        }
        for (&a, &b) in v.iter().zip(v.iter().cycle().skip(1)) {
            let offset = a.x.abs();
            if !near(a.x, b.x)
                || !(0.49 * w..=4. * w).contains(&offset)
                || a.y.min(b.y) > -w
                || !near(a.y.max(b.y), axis.depth)
                || v.iter().any(|t| {
                    t.x * a.x.signum() < offset - eps && t.y > eps && t.y < axis.depth - eps
                })
                || !inside(Point::new(a.x + w * a.x.signum(), axis.depth * 0.5), &v)
                || inside(Point::new(0., axis.depth * 0.5), &v)
            {
                continue;
            }
            if sides[usize::from(a.x > 0.)].replace((p, a.x)).is_some() {
                return None;
            }
        }
    }
    let [(left, l), (right, r)] = [sides[0]?, sides[1]?];
    if left.id == right.id
        || left.layer != right.layer
        || !near((-l).min(r), 0.5 * w)
        || r - l > 5. * w
    {
        return None;
    }
    let mut ids = BTreeSet::from([left.id.clone(), right.id.clone()]);
    // A closed service body starts at the stem, spans both zone faces
    // and finishes either on the host face or at a separately drawn box.
    for &p in service {
        let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
        else {
            continue;
        };
        if !(4..=96).contains(&points.len()) {
            continue;
        }
        charge(work, points.len().pow(2))?;
        let mut v: Vec<_> = points.iter().map(|&p| axis.local(p)).collect();
        if v.first() == v.last() {
            v.pop();
        }
        if !simple_ring(&v, eps) {
            continue;
        }
        let h = v.iter().map(|p| p.y).fold(0., f64::max);
        let cap = |at: f64| {
            v.iter().zip(v.iter().cycle().skip(1)).any(|(a, b)| {
                near(a.y, at) && near(b.y, at) && near(a.x.min(b.x), l) && near(a.x.max(b.x), r)
            })
        };
        if h < w
            || h > axis.depth + eps
            || !cap(0.)
            || !cap(h)
            || v.iter()
                .any(|q| q.y < -eps || q.x < l - eps || q.x > r + eps)
            || !inside(Point::new(0., h * 0.5), &v)
        {
            continue;
        }
        if !near(h, axis.depth) {
            let mut lines = Vec::new();
            charge(work, service.len())?;
            for &line in service.iter().filter(|a| a.layer == p.layer) {
                if let Shape::Line { start, end } = line.shape {
                    lines.push((axis.local(start), axis.local(end), line.id.as_str()));
                }
            }
            let mut closed = None;
            for &(a, b, id) in &lines {
                if !near(a.y, h) || !near(b.y, h) {
                    continue;
                }
                let (lo, hi) = (a.x.min(b.x), a.x.max(b.x));
                if lo > l + eps || hi < r - eps || lo < l - 2. * w || hi > r + 2. * w {
                    continue;
                }
                charge(work, lines.len() * 3)?;
                let side = |x: f64| {
                    lines.iter().find(|(u, v, _)| {
                        near(u.x, x)
                            && near(v.x, x)
                            && near(u.y.min(v.y), h)
                            && near(u.y.max(v.y), axis.depth)
                    })
                };
                let bottom = lines.iter().find(|(u, v, _)| {
                    near(u.y, axis.depth)
                        && near(v.y, axis.depth)
                        && near(u.x.min(v.x), lo)
                        && near(u.x.max(v.x), hi)
                });
                if let (Some(x), Some(y), Some(z)) = (side(lo), side(hi), bottom) {
                    closed = Some([id, x.2, y.2, z.2]);
                    break;
                }
            }
            ids.extend(closed?.map(str::to_owned));
        }
        ids.insert(p.id.clone());
        return Some(ids);
    }
    None
}

fn review(page: &PageScan, packet: &Value) -> Option<Value> {
    let original = &packet["placementRoomReconstruction"];
    if !original["uncertainBoundaries"].as_array()?.is_empty()
        || !original["doorConnections"]
            .as_array()?
            .iter()
            .any(|d| d["status"] == "Unresolved")
    {
        return None;
    }
    let (mut service, mut zones) = (Vec::new(), Vec::new());
    for p in &page.primitives {
        match role(p) {
            Some(true) => service.push(p),
            Some(false) => zones.push(p),
            _ => {}
        }
        if service.len() + zones.len() > 8192 {
            return None;
        }
    }
    if zones.len() < 2 || service.is_empty() {
        return None;
    }
    let openings = packet["openings"].as_array()?;
    let mut graph = Graph::read(page, &packet["wallGraph"], openings)?;
    let mut degree = vec![0usize; graph.nodes.len()];
    let mut work = MAX_WORK;
    let mut sizes = HashMap::new();
    for b in packet["barriers"].as_array()? {
        if b["thicknessKnown"] == true
            && b["requiresReview"] == false
            && b["spans"][0]["curve"].is_null()
        {
            sizes.insert(b["wallId"].as_str()?, b["thickness"].as_f64()?);
        }
    }
    let stock = |e: &Edge| {
        if !e.evidence.solid || e.evidence.walls.len() != 1 {
            return None;
        }
        let &t = sizes.get(e.evidence.walls.first()?)?;
        (t > 0. && t.is_finite()).then_some(t)
    };
    for e in &graph.edges {
        for i in e.ends {
            degree[i] += 1;
        }
    }
    let mut cut = None;
    for (i, e) in graph.edges.iter().enumerate() {
        let Some(w) = stock(e) else { continue };
        for [tip, tail] in [e.ends, [e.ends[1], e.ends[0]]] {
            if degree[tip] != 1 {
                continue;
            }
            let start = graph.nodes[tip];
            let dir = (start - graph.nodes[tail]).unit();
            if start.distance(graph.nodes[tail]) < 2. * w {
                continue;
            }
            charge(&mut work, graph.edges.len())?;
            for (j, h) in graph.edges.iter().enumerate() {
                let Some(t) = stock(h) else { continue };
                let [a, b] = h.ends.map(|i| graph.nodes[i]);
                if dir.dot((b - a).unit()).abs() > 1e-7
                    || dir.cross(a - start) * dir.cross(b - start) >= 0.
                    || dir.cross(a - start).abs().min(dir.cross(b - start).abs()) < 4. * w
                {
                    continue;
                }
                let span = dir.dot(a - start);
                let depth = span - t * 0.5;
                if !(w..=16. * w).contains(&depth) {
                    continue;
                }
                let axis = Axis {
                    start,
                    dir,
                    width: w,
                    depth,
                };
                charge(
                    &mut work,
                    graph.edges.len() + page.openings.len() + zones.len() + service.len(),
                )?;
                if graph.edges.iter().enumerate().any(|(k, other)| {
                    k != i
                        && k != j
                        && axis.blocks(
                            graph.nodes[other.ends[0]],
                            graph.nodes[other.ends[1]],
                            stock(other).unwrap_or(w) * 0.5,
                        )
                }) || page.openings.iter().any(|o| axis.blocks(o.start, o.end, w))
                {
                    continue;
                }
                if let Some(proof) = support(&axis, &zones, &service, &mut work) {
                    if cut.is_some() {
                        return None;
                    }
                    cut = Some((
                        tip,
                        j,
                        start + dir * span,
                        proof,
                        e.evidence.walls.first().copied()?,
                        h.evidence.walls.first().copied()?,
                    ));
                }
            }
        }
    }
    let (tip, j, end, proof, stem, host) = cut?;
    let join = graph.nodes.len();
    graph.nodes.push(end);
    let old = std::mem::replace(&mut graph.edges[j].ends[1], join);
    graph.edges.push(Edge {
        ends: [join, old],
        evidence: Evidence {
            solid: true,
            walls: BTreeSet::from([host]),
            ..Default::default()
        },
    });
    graph.edges.push(Edge {
        ends: [tip, join],
        evidence: Evidence::default(),
    });
    let mut alt = project(page, &graph, openings, false, false)?;
    if alt["rooms"].as_array()?.len() != original["rooms"].as_array()?.len() + 1
        || !alt["uncertainBoundaries"].as_array()?.is_empty()
    {
        return None;
    }
    let prior = original["doorConnections"].as_array()?;
    let after = alt["doorConnections"].as_array_mut()?;
    if prior.len() != after.len() {
        return None;
    }
    let mut resolved = false;
    for (a, b) in prior.iter().zip(after) {
        if a["openingId"] != b["openingId"] {
            return None;
        }
        if a["status"] == "Unresolved" && b["status"] == "BetweenRooms" {
            resolved = true;
        } else if a["status"] == "RoomToExterior" && b["status"] == "OneSided" {
            let outside = a["sides"]
                .as_array()?
                .iter()
                .position(|s| s["kind"] == "Exterior")?;
            if b["sides"][outside]["kind"] != "Unresolved" {
                return None;
            }
            b["sides"][outside] = json!({"kind":"Exterior"});
            b["status"] = json!("RoomToExterior");
        } else if a["status"] != b["status"] {
            return None;
        }
    }
    if !resolved {
        return None;
    }
    alt["basis"] = json!("RoomAxesWithSourceServiceBoundary");
    alt["boundary"] = json!({"start":graph.nodes[tip],"end":end,"addsWallMaterial":false,
        "sourceIds":proof,"wallIds":[stem,host],"requiresReview":true});
    Some(alt)
}

pub(in crate::export::placement) fn attach(page: &PageScan, packet: &mut Value) {
    if let Some(review) = review(page, packet) {
        packet["placementRoomReconstruction"]["serviceBoundaryReview"] = review;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shape(id: &str, layer: &str, x: f64, y: f64, u: f64, v: f64) -> Primitive {
        let points = [
            Point::new(x, y),
            Point::new(u, y),
            Point::new(u, v),
            Point::new(x, v),
        ];
        serde_json::from_value(json!({"id":id,"layer":layer,"shape":{
            "kind":"polyline","points":points,"closed":true,"filled":true
        }}))
        .unwrap()
    }

    #[test]
    fn requires_both_zone_faces_and_full_service_depth() {
        let axis = Axis {
            start: Point::default(),
            dir: Point::new(0., 1.),
            width: 2.,
            depth: 10.,
        };
        let west = shape("a", "ARCH_rooms", -10., -12., -1., 10.);
        let east = shape("b", "ARCH_rooms", 3., -12., 10., 10.);
        let duct = |h| shape("c", "MEP_Shaft", -1., 0., 3., h);
        let mut work = MAX_WORK;
        assert_eq!(role(&west), Some(false));
        assert_eq!(role(&duct(10.)), Some(true));
        assert!(support(&axis, &[&west, &east], &[&duct(10.)], &mut work).is_some());
        assert!(support(&axis, &[&west, &east], &[&duct(9.9)], &mut work).is_none());
        assert!(support(&axis, &[&east], &[&duct(10.)], &mut work).is_none());
        assert!(support(&axis, &[&west, &east, &east], &[&duct(10.)], &mut work).is_none());
        assert!(support(&axis, &[&west, &east], &[&duct(10.)], &mut 0).is_none());
        assert!(axis.blocks(Point::new(-4., 9.), Point::new(5., 9.), 1.));
        assert!(!axis.blocks(Point::new(4., 9.), Point::new(5., 9.), 1.));
        assert!(role(&shape("x", "ARCH_rooms_Shaft", 0., 0., 2., 2.)).is_none());
    }
}
