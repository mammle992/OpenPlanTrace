//! Review-only host axes for a native placement page. Only the original
//! barrier spans represent material. A cut is never a wall or a snap.
use crate::model::Point;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod paired;
mod review_links;
pub(super) mod survey;

// No snapping across gaps. A little transverse drafting noise is allowed
// for the two independent parallel lines of a sloping wall.
const EPS: f64 = 1e-7;
const ROUND: f64 = 5e-5;
type Id = usize;
type Failure = &'static str;

fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn ids(v: &Value) -> Option<Vec<&str>> {
    let ids: Vec<_> = v
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    (!ids.is_empty() && ids.iter().all(|s| !s.is_empty())).then_some(ids)
}

fn point(v: &Value) -> Option<Point> {
    let p = Point::new(v["x"].as_f64()?, v["y"].as_f64()?);
    p.finite().then_some(p)
}

#[derive(Clone, Copy)]
struct Axis(Point, Point);
impl Axis {
    fn read(v: &Value) -> Option<Self> {
        let a = point(&v["start"])?;
        let b = point(&v["end"])?;
        (v["curve"].is_null() && a.distance(b) > EPS).then_some(Self(a, b))
    }
    fn u(self) -> Point {
        (self.1 - self.0).unit()
    }
    fn ordered(self, u: Point) -> Self {
        if (self.1 - self.0).dot(u) < 0. {
            Self(self.1, self.0)
        } else {
            self
        }
    }
    fn rect(self, t: f64) -> [Point; 4] {
        let u = self.u();
        let v = Point::new(-u.y, u.x) * (0.5 * t);
        [self.0 + v, self.1 + v, self.1 - v, self.0 - v]
    }
    fn aligned(self, other: Axis, eps: f64) -> bool {
        let u = self.u();
        u.cross(other.u()).abs() <= ROUND
            && [other.0, other.1]
                .iter()
                .all(|p| u.cross(*p - self.0).abs() <= eps)
    }
}

// Separating axes of the finite aperture rectangle and the projected
// material polygon. Touch at a jamb has no positive-area intersection.
fn intersects(a: &[Point; 4], b: &[Point]) -> bool {
    let axes = |p: &[Point], i: usize| {
        let d = (p[(i + 1) % p.len()] - p[i]).unit();
        let project = |points: &[Point]| {
            points
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), q| {
                    let x = d.cross(*q - a[0]);
                    (lo.min(x), hi.max(x))
                })
        };
        let (l, r) = project(a);
        let (m, n) = project(b);
        d.norm() == 0. || r.min(n) - l.max(m) > EPS
    };
    (0..2).all(|i| axes(a, i)) && (0..b.len()).all(|i| axes(b, i))
}

struct Body<'a> {
    id: &'a str,
    axis: Axis,
    width: f64,
    sources: Vec<&'a str>,
}

struct Cut<'a> {
    opening: &'a Value,
    owners: [Id; 2],
    axis: Axis,
    outline: [Point; 4],
}

#[derive(Default)]
struct Evidence<'a> {
    nodes: HashMap<&'a str, Point>,
    degree: HashMap<&'a str, usize>,
    material: HashMap<&'a str, BTreeSet<&'a str>>,
    direct: BTreeMap<[Id; 2], (&'a str, Point)>,
    thresholds: HashMap<&'a str, Vec<&'a Value>>,
    bodies: BTreeMap<&'a str, Id>,
    stock: Vec<Body<'a>>,
    footprints: Vec<Vec<Point>>,
    footprint_cost: usize,
    incomplete: bool,
}

impl<'a> Evidence<'a> {
    fn load(page: &'a Value, held: &mut Vec<Value>) -> Self {
        let ready = ids(&page["wallSets"]["readyWallIds"]).unwrap_or_default();
        Self::from_parts(
            &page["wallGraph"],
            &ready,
            rows(&page["barriers"]),
            rows(&page["cornerJunctions"]),
            held,
        )
    }

    fn from_parts(
        graph: &'a Value,
        ready: &[&str],
        barriers: &'a [Value],
        corners: &[Value],
        held: &mut Vec<Value>,
    ) -> Self {
        let mut data = Self::default();
        for n in rows(&graph["nodes"]) {
            if let (Some(id), Some(p)) = (n["id"].as_str(), point(&n["position"])) {
                data.nodes.insert(id, p);
            }
        }
        for e in rows(&graph["edges"]) {
            for field in ["startNodeId", "endNodeId"] {
                if let Some(id) = e[field].as_str() {
                    *data.degree.entry(id).or_default() += 1;
                }
            }
            if e["contributesWallMaterial"] == true
                && e["openingIds"].as_array().is_some_and(Vec::is_empty)
                && let [owner] = rows(&e["wallIds"])
                && let Some(owner) = owner.as_str().filter(|s| !s.is_empty())
            {
                for field in ["startNodeId", "endNodeId"] {
                    if let Some(id) = e[field].as_str() {
                        data.material.entry(id).or_default().insert(owner);
                    }
                }
            }
            for id in ids(&e["openingIds"]).unwrap_or_default() {
                data.thresholds.entry(id).or_default().push(e);
            }
        }
        let ready: BTreeSet<_> = ready.iter().copied().collect();
        let mut bars = barriers.iter().collect::<Vec<_>>();
        bars.sort_by_key(|b| b["wallId"].as_str());
        for b in bars {
            let id = b["wallId"].as_str().unwrap_or("");
            for field in ["materialLayers", "junctionMaterial"] {
                for layer in rows(&b[field]) {
                    data.outline(&layer["outline"]);
                }
            }
            let valid = if !ready.contains(id) || b["requiresReview"] != false {
                Err("not_ready")
            } else if b["thicknessKnown"] != true {
                Err("unknown_thickness")
            } else if let [s] = rows(&b["spans"]) {
                match (Axis::read(s), b["thickness"].as_f64(), ids(&b["sourceIds"])) {
                    (Some(axis), Some(width), Some(sources))
                        if width > EPS && width.is_finite() =>
                    {
                        Ok(Body {
                            id,
                            axis,
                            width,
                            sources,
                        })
                    }
                    _ => Err("unsupported_geometry_or_source"),
                }
            } else {
                Err("unsupported_span_count")
            };
            match valid {
                Ok(body) => {
                    data.bodies.insert(id, data.stock.len());
                    data.stock.push(body);
                }
                Err(reason) => {
                    // Never ignore unmodelled obstacles when proving a cut.
                    data.incomplete = true;
                    held.push(json!({"wallId":id,"reason":reason,"requiresReview":true}));
                }
            }
        }
        for j in corners {
            if j["materialAdded"] != false {
                data.outline(&j["polygon"]);
            }
        }
        // A straight split already shared by both material tips is harmless.
        // Even a logical third arm makes this a junction, not a continuation.
        for (&node, walls) in &data.material {
            if data.degree.get(node) != Some(&2) || walls.len() != 2 {
                continue;
            }
            let Some(&p) = data.nodes.get(node) else {
                continue;
            };
            let mut ids = walls.iter().filter_map(|id| data.bodies.get(id).copied());
            let (Some(i), Some(j)) = (ids.next(), ids.next()) else {
                continue;
            };
            let (a, b) = (&data.stock[i], &data.stock[j]);
            let u = a.axis.u();
            let x = a.axis.ordered(u);
            let y = b.axis.ordered(u);
            if (a.width - b.width).abs() <= EPS
                && x.aligned(y, EPS)
                && ((x.0 == p && y.1 == p) || (x.1 == p && y.0 == p))
            {
                data.direct.insert([i, j], (node, p));
            }
        }
        data
    }

    fn outline(&mut self, poly: &Value) {
        let points = rows(poly).iter().map(point).collect::<Option<Vec<_>>>();
        if let Some(p) = points.filter(|p| (3..=128).contains(&p.len())) {
            // Each polygon edge requires projecting every vertex.
            self.footprint_cost = self
                .footprint_cost
                .saturating_add(p.len().pow(2).div_ceil(16));
            self.footprints.push(p);
        } else {
            self.incomplete = true;
        }
    }

    fn candidate<'o>(
        &self,
        o: &'o Value,
        proposed: Option<&Value>,
        work: &mut usize,
    ) -> Result<Cut<'o>, Failure> {
        let kind = match o["kind"].as_str() {
            Some("Door") => "DoorThreshold",
            Some("Window") => "WindowThreshold",
            _ => return Err("unsupported_opening_kind"),
        };
        if ids(&o["sourceIds"]).is_none() || o["evidence"].as_str().is_none_or(str::is_empty) {
            return Err("missing_opening_source");
        }
        if o["recessedFrameAssembly"]["includesSidePanel"] == true {
            return Err("includes_side_panel");
        }
        let hosts = ids(&o["placementHostWallIds"]).ok_or("no_placement_hosts")?;
        if hosts.len() != 2 || hosts[0] == hosts[1] {
            return Err(if hosts.len() == 1 {
                "one_sided"
            } else {
                "ambiguous_hosts"
            });
        }
        let [i, j] = [hosts[0], hosts[1]].map(|id| self.bodies.get(id).copied());
        let (Some(i), Some(j)) = (i, j) else {
            return Err("unsupported_host");
        };
        let (x, y) = (&self.stock[i], &self.stock[j]);
        let id = o["id"].as_str().ok_or("missing_opening_id")?;
        let e = match (self.thresholds.get(id).map(Vec::as_slice), proposed) {
            (Some([edge]), None) => *edge,
            (None, Some(edge)) => edge,
            _ => return Err("missing_or_split_threshold"),
        };
        let owners = ids(&e["materialWallIds"]).ok_or("missing_threshold_owners")?;
        if e["connectionKind"] != kind
            || e["contributesWallMaterial"] != false
            || e["wallIds"] != json!([])
            || rows(&e["openingIds"]).len() != 1
            || owners.len() != 2
            || !hosts.iter().all(|id| owners.contains(id))
        {
            return Err("unsupported_threshold");
        }
        let axis =
            Axis::read(o.get("placementThreshold").unwrap_or(o)).ok_or("invalid_threshold")?;
        let t = x.width.min(y.width);
        let eps = EPS + ROUND * t;
        if (x.width - y.width).abs() > eps {
            return Err("different_thickness");
        }
        if !axis.aligned(x.axis, eps) || !axis.aligned(y.axis, eps) {
            return Err("offset_or_angled");
        }
        let u = axis.u();
        let (a, b) = if x.axis.ordered(u).1.distance(axis.0) <= EPS {
            (i, j)
        } else {
            (j, i)
        };
        let n1 = e["startNodeId"].as_str().ok_or("missing_threshold_nodes")?;
        let n2 = e["endNodeId"].as_str().ok_or("missing_threshold_nodes")?;
        let Some(&p) = self.nodes.get(n1) else {
            return Err("missing_threshold_nodes");
        };
        let (n1, n2) = if p.distance(axis.0) <= EPS {
            (n1, n2)
        } else {
            (n2, n1)
        };
        for (id, node, tip, end) in [
            (a, n1, axis.0, self.stock[a].axis.ordered(u).1),
            (b, n2, axis.1, self.stock[b].axis.ordered(u).0),
        ] {
            if tip.distance(end) > EPS
                || self.nodes.get(node).is_none_or(|q| q.distance(tip) > EPS)
                || !self
                    .material
                    .get(node)
                    .is_some_and(|s| s.contains(self.stock[id].id))
            {
                return Err("unseated_jamb");
            }
        }
        if self.incomplete {
            return Err("unverified_obstacles");
        }
        *work = work
            .checked_sub(self.stock.len().saturating_add(self.footprint_cost))
            .ok_or("review_limit")?;
        let outline = axis.rect(x.width.max(y.width));
        if self
            .stock
            .iter()
            .enumerate()
            .any(|(k, b)| k != i && k != j && intersects(&outline, &b.axis.rect(b.width)))
            || self.footprints.iter().any(|p| intersects(&outline, p))
        {
            return Err("material_crosses_cut");
        }
        Ok(Cut {
            opening: o,
            owners: [a, b],
            axis,
            outline,
        })
    }
}

fn unresolved(opening: &Value, reason: Failure) -> Value {
    json!({"openingId":opening["id"],"kind":opening["kind"],"reason":reason,"requiresReview":true})
}

// Each consecutive pair must share an actual terminal or a measured cut.
// Check the full axis to bound drift.
fn assemble(data: &Evidence, mut members: Vec<Id>, cuts: &[&Cut], page: u64) -> Option<Value> {
    let bodies = &data.stock;
    let first = &bodies[*members.iter().min()?];
    let id = format!("p{page}:host:{}", first.id);
    let mut u = first.axis.u();
    if (if u.x.abs() >= u.y.abs() { u.x } else { u.y }) < 0. {
        u = u * -1.;
    }
    members.sort_by(|&a, &b| {
        bodies[a]
            .axis
            .ordered(u)
            .0
            .dot(u)
            .total_cmp(&bodies[b].axis.ordered(u).0.dot(u))
    });
    let start = bodies[members[0]].axis.ordered(u).0;
    let end = bodies[*members.last()?].axis.ordered(u).1;
    let axis = Axis(start, end);
    let length = start.distance(end);
    let t = first.width;
    let eps = EPS + ROUND * t;
    let mut sources = BTreeSet::new();
    let mut spans = vec![];
    let mut apertures = vec![];
    let mut wall_ids = vec![];
    let mut joins = vec![];
    let key = |a: Id, b: Id| [a.min(b), a.max(b)];
    let by_pair: BTreeMap<_, _> = cuts
        .iter()
        .map(|c| (key(c.owners[0], c.owners[1]), *c))
        .collect();
    if by_pair.len() != cuts.len() || length <= EPS {
        return None;
    }
    for (i, &k) in members.iter().enumerate() {
        let b = &bodies[k];
        let body = b.axis.ordered(u);
        if (b.width - t).abs() > eps || !axis.aligned(body, eps) {
            return None;
        }
        sources.extend(b.sources.iter().copied());
        wall_ids.push(b.id);
        spans.push(json!({"wallId":b.id,"start":body.0,"end":body.1,"thickness":b.width,"sourceIds":b.sources}));
        if i == 0 {
            continue;
        }
        let prev = members[i - 1];
        let pair = key(prev, k);
        if let Some(&(node, position)) = data.direct.get(&pair) {
            if bodies[prev].axis.ordered(u).1 != position || body.0 != position {
                return None;
            }
            joins.push(
                json!({"nodeId":node,"wallIds":[bodies[prev].id,b.id],"position":position,
                "contributesWallMaterial":false}),
            );
            continue;
        }
        let cut = by_pair.get(&pair)?;
        // The logical host has a canonical direction. Door-side information
        // follows placementThreshold (or the observation if absent); reverse
        // left/right exactly when the cut runs opposite that source direction.
        let threshold = cut.axis.ordered(u);
        let reversed = threshold.0 == cut.axis.1;
        if threshold.0.distance(bodies[prev].axis.ordered(u).1) > EPS
            || threshold.1.distance(body.0) > EPS
            || !axis.aligned(threshold, eps)
        {
            return None;
        }
        let o = cut.opening;
        sources.extend(ids(&o["sourceIds"])?);
        let fraction = ((threshold.0 + threshold.1) * 0.5 - start).dot(axis.u()) / length;
        apertures.push(
            json!({"openingId":o["id"],"hostId":id,"kind":o["kind"],"operation":o["operation"],
            "placementHostWallIds":o["placementHostWallIds"],"start":threshold.0,"end":threshold.1,
            "width":threshold.0.distance(threshold.1),"centerFraction":fraction,
            "reversedFromThreshold":reversed,
            "sourceIds":o["sourceIds"],"requiresReview":true,"contributesWallMaterial":false}),
        );
    }
    if apertures.len() != cuts.len() {
        return None;
    }
    Some(
        json!({"id":id,"wallIds":wall_ids,"sourceIds":sources,"start":start,"end":end,"thickness":t,
        "spans":spans,"cuts":apertures,"joins":joins,"requiresReview":true,"addsWallMaterial":false}),
    )
}

pub(super) fn reconstruct(page: &Value) -> Value {
    reconstruct_impl(page, None, 0)
}

pub(super) fn reconstruct_with_source(
    page: &Value,
    source: &crate::model::PageScan,
    revision: u8,
) -> Value {
    reconstruct_impl(page, Some(source), revision)
}

fn reconstruct_impl(page: &Value, source: Option<&crate::model::PageScan>, revision: u8) -> Value {
    let number = page["pageNumber"].as_u64().unwrap_or(0);
    let mut unresolved_walls = vec![];
    let data = Evidence::load(page, &mut unresolved_walls);
    let mut held = vec![];
    let mut cuts = vec![];
    let mut work = 8_000_000;
    let mut exhausted = false;
    for o in rows(&page["openings"]) {
        match data.candidate(o, None, &mut work) {
            Ok(c) => cuts.push(c),
            Err("review_limit") => {
                exhausted = true;
                held.push(unresolved(o, "review_limit"));
            }
            Err(reason) => held.push(unresolved(o, reason)),
        }
    }
    // Never publish a partial answer if competing cuts could be untested.
    if exhausted || cuts.len().saturating_mul(cuts.len()) > work {
        held.extend(
            cuts.drain(..)
                .map(|c| unresolved(c.opening, "review_limit")),
        );
    }
    let mut links = vec![vec![]; data.stock.len()];
    let mut neighbors = vec![vec![]; data.stock.len()];
    for &[i, j] in data.direct.keys() {
        neighbors[i].push(j);
        neighbors[j].push(i);
    }
    for (i, c) in cuts.iter().enumerate() {
        if cuts
            .iter()
            .enumerate()
            .any(|(j, b)| i != j && intersects(&c.outline, &b.outline))
        {
            held.push(unresolved(c.opening, "competing_thresholds"));
            continue;
        }
        for k in c.owners {
            links[k].push(i);
        }
    }
    let mut visited = vec![false; links.len()];
    let mut hosts = vec![];
    for root in 0..links.len() {
        if visited[root] {
            continue;
        }
        let mut todo = vec![root];
        let mut members = vec![];
        let mut group = BTreeSet::new();
        while let Some(k) = todo.pop() {
            if std::mem::replace(&mut visited[k], true) {
                continue;
            }
            members.push(k);
            todo.extend(&neighbors[k]);
            for &i in &links[k] {
                if group.insert(i) {
                    todo.extend(cuts[i].owners);
                }
            }
        }
        let components = group.into_iter().map(|k| &cuts[k]).collect::<Vec<_>>();
        if let Some(host) = assemble(&data, members.clone(), &components, number) {
            hosts.push(host);
        } else {
            for c in components {
                held.push(unresolved(c.opening, "nonlinear_chain"));
            }
            for k in members {
                hosts.extend(assemble(&data, vec![k], &[], number));
            }
        }
    }
    hosts.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    held.sort_by(|a, b| a["openingId"].as_str().cmp(&b["openingId"].as_str()));
    let attachments: Vec<_> = hosts.iter().flat_map(|h| rows(&h["cuts"])).collect();
    let mut result = json!({"hosts":hosts,"attachments":attachments,"unresolved":held,"unresolvedWalls":unresolved_walls,
        "requiresReview":true,"addsWallMaterial":false});
    if let Some(source) = source {
        paired::append(page, source, &data, &cuts, &mut result, &mut work);
        if revision >= 85 && !exhausted {
            review_links::append(page, &data, &cuts, &mut result, work);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    mod review_links_tests;

    fn p(x: f64) -> Point {
        Point::new(x, 0.)
    }
    fn barrier(id: &str, a: Point, b: Point) -> Value {
        json!({"wallId":id,"thicknessKnown":true,"thickness":2.0,"requiresReview":false,
            "sourceIds":[format!("body-{id}")],"spans":[{"start":a,"end":b}]})
    }

    fn sample() -> Value {
        let mut page = json!({"pageNumber":3,"wallSets":{"readyWallIds":["a","b","c"]},
            "barriers":[barrier("a",p(0.),p(10.)), barrier("b",p(27.),p(15.)),barrier("c",p(35.),p(60.))],
            "wallGraph":{"nodes":[],"edges":[]}, "openings":[]});
        for (i, x) in [0., 10., 15., 27., 35., 60.].into_iter().enumerate() {
            page["wallGraph"]["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":i.to_string(),"position":p(x)}));
        }
        for (i, id) in ["a", "b", "c"].into_iter().enumerate() {
            page["wallGraph"]["edges"].as_array_mut().unwrap().push(json!({"startNodeId":(2*i).to_string(),
                "endNodeId":(2*i+1).to_string(),"wallIds":[id],"openingIds":[],"contributesWallMaterial":true}));
        }
        for (id, kind, a, b, x, y, n1, n2) in [
            ("d", "Door", "a", "b", 11., 14., "1", "2"),
            ("w", "Window", "b", "c", 27., 35., "3", "4"),
        ] {
            page["openings"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":id,"kind":kind,
                "sourceIds":[format!("symbol-{id}")],"start":p(x),"end":p(y),"evidence":"paired",
                "operation":"Unknown","placementHostWallIds":[b,a]}));
            page["wallGraph"]["edges"]
                .as_array_mut()
                .unwrap()
                .push(json!({"startNodeId":n2,
                "endNodeId":n1,"connectionKind":format!("{kind}Threshold"),"openingIds":[id],
                "wallIds":[],"materialWallIds":[a,b],"contributesWallMaterial":false}));
        }
        page["openings"][0]["placementThreshold"] = json!({"start":p(10.),"end":p(15.)});
        page
    }

    fn surveyed() -> Value {
        let mut page = sample();
        page["wallGraph"]["edges"]
            .as_array_mut()
            .unwrap()
            .truncate(3);
        for n in page["wallGraph"]["nodes"].as_array_mut().unwrap() {
            n["degree"] = json!(1);
        }
        for b in page["barriers"].as_array_mut().unwrap() {
            let id = b["wallId"].as_str().unwrap();
            b["sourceIds"] = json!([format!("{id}1"), format!("{id}2")]);
        }
        for (i, kind, sources, x, y) in [
            (0, "RasterSurveyDoor", ["a1", "a2", "b1", "b2"], 10., 15.),
            (
                1,
                "RasterSurveyWindow",
                ["c1", "c2", "b1", "b2"],
                34.8,
                27.2,
            ),
        ] {
            let o = &mut page["openings"][i];
            o.as_object_mut().unwrap().remove("placementThreshold");
            o["hostWallIds"] = o["placementHostWallIds"].clone();
            o["evidence"] = json!(kind);
            o["sourceIds"] = json!(sources);
            o["start"] = json!(p(x));
            o["end"] = json!(p(y));
            o["requiresReview"] = json!(true);
        }
        page
    }

    fn seat(page: &mut Value) {
        let mut graph = page["wallGraph"].take();
        let mut openings = page["openings"].take();
        survey::attach(
            &mut graph,
            &ids(&page["wallSets"]["readyWallIds"]).unwrap(),
            rows(&page["barriers"]),
            rows(&page["cornerJunctions"]),
            openings.as_array_mut().unwrap(),
            0.01,
        );
        page["wallGraph"] = graph;
        page["openings"] = openings;
    }

    #[test]
    fn survey_seats_opposite_tips_on_one_host_without_changing_material_or_observations() {
        let mut page = surveyed();
        let before = page.clone();
        seat(&mut page);
        assert_eq!(page["barriers"], before["barriers"]);
        let graph = &page["wallGraph"];
        assert_eq!(rows(&graph["edges"]).len(), 5);
        assert_eq!(graph["edges"][3]["connectionKind"], "DoorThreshold");
        assert_eq!(graph["edges"][4]["connectionKind"], "WindowThreshold");
        for e in &rows(&graph["edges"])[3..] {
            assert_eq!(e["contributesWallMaterial"], false);
            assert_eq!(e["wallIds"], json!([]));
        }
        for n in &rows(&graph["nodes"])[1..5] {
            assert_eq!(n["degree"], 2);
        }
        let w = &page["openings"][1];
        assert_eq!(w["start"], json!(p(34.8)));
        assert_eq!(w["placementThreshold"]["start"], json!(p(35.)));
        assert_eq!(w["placementThreshold"]["end"], json!(p(27.)));
        assert_eq!(w["requiresReview"], true);
        let result = reconstruct(&page);
        assert_eq!(rows(&result["hosts"]).len(), 1);
        assert_eq!(rows(&result["attachments"]).len(), 2);
        let once = page.clone();
        seat(&mut page);
        assert_eq!(page, once);
    }

    #[test]
    fn survey_rejects_both_competing_claims_regardless_of_order() {
        for reverse in [false, true] {
            let mut page = surveyed();
            let openings = page["openings"].as_array_mut().unwrap();
            let mut other = openings[1].clone();
            other["id"] = json!("second");
            openings.push(other);
            if reverse {
                openings.reverse();
            }
            seat(&mut page);
            let graph = &page["wallGraph"];
            assert_eq!(rows(&graph["edges"]).len(), 4);
            assert_eq!(graph["edges"][3]["connectionKind"], "DoorThreshold");
            assert_eq!(graph["nodes"][3]["degree"], 1);
            assert_eq!(graph["nodes"][4]["degree"], 1);
        }
    }

    #[test]
    fn survey_rejects_unverified_or_obstructed_jambs() {
        for (path, value) in [
            ("/openings/0/start/x", json!(10.01)),
            ("/openings/0/evidence", json!("other")),
            ("/openings/0/sourceIds/0", json!("other")),
            ("/openings/0/placementHostWallIds", json!(["a"])),
            ("/barriers/0/thickness", json!(2.5)),
            ("/wallGraph/nodes/1/degree", json!(2)),
            ("/wallGraph/nodes/1/position/y", json!(0.1)),
            ("/openings/1/start/x", json!(34.)),
            // Frame recognition can survive an inset too wide for a host cut.
            ("/openings/1/start/x", json!(34.55)),
            ("/openings/1/end/x", json!(26.9)),
        ] {
            let mut page = surveyed();
            *page.pointer_mut(path).unwrap() = value;
            seat(&mut page);
            assert_eq!(rows(&page["wallGraph"]["edges"]).len(), 4, "{path}");
        }
        let mut page = surveyed();
        page["cornerJunctions"] = json!([{"materialAdded":true,"polygon":[
            p(11.),p(12.),Point::new(12.,1.)
        ]}]);
        seat(&mut page);
        assert_eq!(rows(&page["wallGraph"]["edges"]).len(), 4);
        assert!(page["openings"][0].get("placementThreshold").is_none());
    }

    #[test]
    fn sorts_measured_cuts_without_extending_original_material() {
        let mut page = sample();
        let result = reconstruct(&page);
        assert_eq!(rows(&result["hosts"]).len(), 1);
        let h = &result["hosts"][0];
        assert_eq!(h["id"], "p3:host:a");
        assert_eq!(h["wallIds"], json!(["a", "b", "c"]));
        assert_eq!(
            h["sourceIds"],
            json!(["body-a", "body-b", "body-c", "symbol-d", "symbol-w"])
        );
        assert_eq!(h["spans"][1]["start"], json!(p(15.)));
        assert_eq!(h["spans"][1]["end"], json!(p(27.)));
        assert_eq!(h["addsWallMaterial"], false);
        assert_eq!(h["cuts"], result["attachments"]);
        assert_eq!(h["cuts"][0]["kind"], "Door");
        assert_eq!(h["cuts"][0]["width"], 5.);
        assert_eq!(h["cuts"][0]["reversedFromThreshold"], false);
        assert_eq!(h["cuts"][0]["centerFraction"], 12.5 / 60.);
        assert_eq!(h["cuts"][1]["kind"], "Window");
        assert_eq!(h["cuts"][1]["width"], 8.);
        assert_eq!(h["cuts"][1]["contributesWallMaterial"], false);
        page["barriers"].as_array_mut().unwrap().reverse();
        page["openings"].as_array_mut().unwrap().reverse();
        page["wallGraph"]["edges"].as_array_mut().unwrap().reverse();
        assert_eq!(reconstruct(&page), result);
    }

    #[test]
    fn marks_reversed_source_direction_without_changing_host_or_physical_sides() {
        let mut page = sample();
        let original = reconstruct(&page);
        page["openings"][0]["placementThreshold"] = json!({"start":p(15.),"end":p(10.)});
        page["openings"][1]["start"] = json!(p(35.));
        page["openings"][1]["end"] = json!(p(27.));
        let reversed = reconstruct(&page);
        for i in [0, 1] {
            let mut expected = original["attachments"][i].clone();
            expected["reversedFromThreshold"] = json!(true);
            assert_eq!(reversed["attachments"][i], expected);
            assert_eq!(reversed["hosts"][0]["cuts"][i], expected);
        }
        assert_eq!(original["hosts"][0]["spans"], reversed["hosts"][0]["spans"]);
    }

    #[test]
    fn unsupported_cuts_are_local_and_explicit() {
        for (path, value, reason) in [
            (
                "/openings/0/placementHostWallIds",
                json!(["a"]),
                "one_sided",
            ),
            (
                "/openings/0/kind",
                json!("Unknown"),
                "unsupported_opening_kind",
            ),
            ("/openings/0/sourceIds", json!([]), "missing_opening_source"),
            (
                "/openings/0/placementThreshold/start/x",
                json!(10.2),
                "unseated_jamb",
            ),
            (
                "/barriers/0/spans/0/start/y",
                json!(0.1),
                "offset_or_angled",
            ),
            ("/barriers/0/thickness", json!(3.), "different_thickness"),
            (
                "/wallGraph/edges/3/openingIds",
                json!([]),
                "missing_or_split_threshold",
            ),
            (
                "/wallGraph/edges/3/contributesWallMaterial",
                json!(true),
                "unsupported_threshold",
            ),
            ("/wallGraph/edges/0/wallIds", json!(["c"]), "unseated_jamb"),
        ] {
            let mut page = sample();
            *page.pointer_mut(path).unwrap() = value;
            let result = reconstruct(&page);
            assert_eq!(result["unresolved"][0]["reason"], reason, "{path}");
            assert_eq!(rows(&result["attachments"]).len(), 1);
            assert_eq!(result["attachments"][0]["openingId"], "w");
        }
        let mut page = sample();
        page["openings"][0]["recessedFrameAssembly"] = json!({"includesSidePanel":true});
        assert_eq!(
            reconstruct(&page)["unresolved"][0]["reason"],
            "includes_side_panel"
        );
    }

    #[test]
    fn crossing_a_face_or_competing_for_a_gap_suppresses_attachment() {
        let mut page = sample();
        page["wallSets"]["readyWallIds"]
            .as_array_mut()
            .unwrap()
            .push(json!("t"));
        page["barriers"].as_array_mut().unwrap().push(barrier(
            "t",
            Point::new(12., 0.8),
            Point::new(12., 9.),
        ));
        assert_eq!(
            reconstruct(&page)["unresolved"][0]["reason"],
            "material_crosses_cut"
        );
        let mut page = sample();
        let mut other = page["openings"][0].clone();
        other["id"] = json!("d2");
        page["openings"].as_array_mut().unwrap().push(other);
        let mut edge = page["wallGraph"]["edges"][3].clone();
        edge["openingIds"] = json!(["d2"]);
        page["wallGraph"]["edges"]
            .as_array_mut()
            .unwrap()
            .push(edge);
        let r = reconstruct(&page);
        assert_eq!(rows(&r["attachments"]).len(), 1);
        assert_eq!(rows(&r["unresolved"]).len(), 2);
        assert_eq!(r["unresolved"][0]["reason"], "competing_thresholds");
    }

    #[test]
    fn continuation_requires_an_exact_shared_material_tip_with_no_third_arm() {
        let mut page = sample();
        page["openings"].as_array_mut().unwrap().remove(0);
        page["wallGraph"]["edges"].as_array_mut().unwrap().remove(3);
        page["wallGraph"]["edges"][1]["startNodeId"] = json!("1");
        page["barriers"][1]["spans"][0]["end"] = json!(p(10.));
        let r = reconstruct(&page);
        assert_eq!(rows(&r["hosts"]).len(), 1);
        assert_eq!(r["hosts"][0]["joins"][0]["nodeId"], "1");
        assert_eq!(r["hosts"][0]["joins"][0]["wallIds"], json!(["a", "b"]));
        assert_eq!(rows(&r["attachments"]).len(), 1);
        let mut forged = page.clone();
        forged["wallGraph"]["edges"][0]["wallIds"] = json!(["a", "b"]);
        forged["wallGraph"]["edges"][1]["contributesWallMaterial"] = json!(false);
        assert_eq!(rows(&reconstruct(&forged)["hosts"]).len(), 3);
        page["barriers"][1]["spans"][0]["end"] = json!(p(10.000001));
        assert_eq!(rows(&reconstruct(&page)["hosts"]).len(), 2);
        page["barriers"][1]["spans"][0]["end"] = json!(p(10.));
        page["wallGraph"]["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"startNodeId":"1",
            "endNodeId":"2","wallIds":[],"openingIds":[],"contributesWallMaterial":false}));
        assert_eq!(rows(&reconstruct(&page)["hosts"]).len(), 2);
    }
}
