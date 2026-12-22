//! Graph-level controls isolate final face extraction from detection.
//! Coordinates use the displayed page frame, with y increasing downwards.
use super::*;
use crate::model::{BodyEvidence, Wall};

struct Plan {
    page: PageScan,
    nodes: Vec<Point>,
    edges: Vec<Value>,
    portals: Vec<Value>,
}

impl Plan {
    fn new() -> Self {
        let (page, _, _) = fixture();
        Self {
            page,
            nodes: vec![],
            edges: vec![],
            portals: vec![],
        }
    }

    fn node(&mut self, p: Point) -> String {
        if let Some(i) = self.nodes.iter().position(|&q| q == p) {
            return i.to_string();
        }
        self.nodes.push(p);
        (self.nodes.len() - 1).to_string()
    }

    fn edge(&mut self, from: (f64, f64), to: (f64, f64), portal: Option<(&str, &str)>) {
        let p = Point::new(from.0, from.1);
        let q = Point::new(to.0, to.1);
        let a = self.node(p);
        let b = self.node(q);
        let mut e = json!({"startNodeId":a, "endNodeId":b,"wallIds":[],
            "openingIds":[], "contributesWallMaterial":portal.is_none()});
        if let Some((id, kind)) = portal {
            e["openingIds"] = json!([id]);
            e["connectionId"] = json!(id);
            e["connectionKind"] = json!(format!("{kind}Threshold"));
            if let Some(open) = self.portals.iter_mut().find(|o| o["id"] == id) {
                assert_eq!(open["end"], json!(p));
                open["end"] = json!(q);
            } else {
                self.portals
                    .push(json!({"id":id,"kind":kind,"start":p,"end":q}));
            }
        } else {
            let id = format!("w{}", self.page.walls.len());
            e["wallIds"] = json!([id]);
            self.page.walls.push(Wall {
                id,
                page: 1,
                start: p,
                end: q,
                thickness: 2.,
                curve: None,
                source_ids: vec![],
                requires_review: false,
                body: BodyEvidence::ParallelFaces,
            });
        }
        self.edges.push(e);
    }

    fn chain(&mut self, points: &[(f64, f64)]) {
        for segment in points.windows(2) {
            self.edge(segment[0], segment[1], None);
        }
    }

    fn packet(&self) -> Value {
        let nodes: Vec<_> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, p)| json!({"id":i.to_string(),"position":p}))
            .collect();
        reconstruct_current(
            &self.page,
            &json!({"nodes":nodes,"edges":self.edges}),
            &self.portals,
            true,
            true,
        )
    }

    fn tag(&mut self, id: &str, x: f64, y: f64, m2: f64) {
        self.page.room_annotations.push(
            serde_json::from_value(json!({
                "label":id,"labelSourceId":id,"anchor":Point::new(x,y),"areaSourceIds":[id],
                "areaSquareMeters":m2,"roomId":null
            }))
            .unwrap(),
        );
    }
}

fn rectangle() -> Plan {
    let mut plan = Plan::new();
    plan.page.units_to_millimeters = Some(10.);
    plan.page.scale_source = Some("ExplicitOverride".into());
    plan.chain(&[(0., 0.), (2., 0.)]);
    plan.edge((2., 0.), (8., 0.), Some(("entry", "Door")));
    plan.edge((8., 0.), (13., 0.), None);
    plan.edge((13., 0.), (17., 0.), Some(("glazing", "Window")));
    plan.chain(&[(17., 0.), (30., 0.), (30., 40.), (0., 40.), (0., 0.)]);
    plan
}

#[test]
fn inside_faces_openings_and_a_courtyard_are_not_axis_area() {
    let mut p = rectangle();
    let r = p.packet();
    let room = &r["rooms"][0];
    assert_eq!(room["areaDrawingUnitsSquared"], 1200.);
    assert_eq!(room["openingIds"], json!(["entry", "glazing"]));
    assert_eq!(r["doorConnections"].as_array().unwrap().len(), 1);
    assert_eq!(r["doorConnections"][0]["status"], "OneSided");
    assert_eq!(room["requiresReview"], true);
    assert!(room.get("netAreaSquareMeters").is_none());
    assert!(room.get("heatedAreaSquareMeters").is_none());
    let k = p.page.units_to_millimeters.unwrap();
    let area = room["areaDrawingUnitsSquared"].as_f64().unwrap() * (k / 1000.).powi(2);
    assert!((area - 0.12).abs() < 1e-10);
    assert_eq!(Point::new(0., 0.).distance(Point::new(30., 40.)) * k, 500.);
    // Axis 30 by 40. Inside faces inset one unit. Courtyard axes 2 by 4
    // exclude 4 by 6 measured to the outside of their surrounding walls.
    // Independent floor convention excludes reveals at both apertures.
    p.chain(&[(12., 15.), (14., 15.), (14., 19.), (12., 19.), (12., 15.)]);
    let inside = (28. * 38. - 4. * 6.) * (k / 1000.).powi(2);
    assert!((inside - 0.104).abs() < 1e-10);
    let r = p.packet();
    assert_eq!(r["rooms"], json!([]));
    assert_eq!(r["uncertainBoundaries"][0]["reason"], "NestedBoundary");
    assert_eq!(r["doorConnections"][0]["status"], "Unresolved");
    assert_eq!(r["excludedSliverCount"], 1);
}

#[test]
fn disconnected_concave_room_and_thin_passage_do_not_merge() {
    let mut p = rectangle();
    p.edge((45., 0.), (55., 0.), Some(("other", "Door")));
    p.chain(&[
        (55., 0.),
        (85., 0.),
        (85., 15.),
        (50., 15.),
        (50., 40.),
        (45., 40.),
        (45., 0.),
    ]);
    let r = p.packet();
    let rooms = r["rooms"].as_array().unwrap();
    assert_eq!(rooms.len(), 2);
    assert_eq!(rooms[1]["areaDrawingUnitsSquared"], 40. * 15. + 5. * 25.);
    assert_ne!(
        r["doorConnections"][0]["roomIds"],
        r["doorConnections"][1]["roomIds"]
    );
    for room in rooms {
        let ring: Vec<Point> = serde_json::from_value(room["polygon"].clone()).unwrap();
        let twice: f64 = ring
            .iter()
            .zip(ring.iter().cycle().skip(1))
            .map(|(a, b)| a.cross(*b))
            .sum();
        assert_eq!(
            twice,
            room["areaDrawingUnitsSquared"].as_f64().unwrap() * 2.
        );
    }
    assert_eq!(r["uncertainBoundaries"], json!([]));
}

#[test]
fn a_missing_contact_even_smaller_than_a_drafting_tolerance_stays_open() {
    for gap in [1e-8, 1e-6, 0.01, 1.51] {
        let mut p = rectangle();
        let new_tip = p.node(Point::new(0., gap));
        p.edges.last_mut().unwrap()["endNodeId"] = json!(new_tip);
        p.page.walls.last_mut().unwrap().end = Point::new(0., gap);
        let r = p.packet();
        assert_eq!(r["rooms"], json!([]));
        assert_eq!(r["doorConnections"][0]["status"], "Unresolved");
    }
}

#[test]
fn a_door_across_a_t_or_x_cannot_certify_a_unique_room_pair() {
    for x in [false, true] {
        let mut p = Plan::new();
        p.chain(&[
            (0., 20.),
            (0., 0.),
            (30., 0.),
            (60., 0.),
            (60., 20.),
            (60., 40.),
            (30., 40.),
            (0., 40.),
            (0., 20.),
            (30., 20.),
        ]);
        p.edge((30., 0.), (30., 10.), None);
        p.edge((30., 10.), (30., 20.), Some(("split", "Door")));
        p.edge((30., 20.), (30., 30.), Some(("split", "Door")));
        p.edge((30., 30.), (30., 40.), None);
        if x {
            p.edge((30., 20.), (60., 20.), None);
        }
        let r = p.packet();
        assert_eq!(r["rooms"].as_array().unwrap().len(), if x { 4 } else { 3 });
        assert_eq!(r["doorConnections"][0]["status"], "Unresolved");
        assert_eq!(r["doorConnections"][0]["roomIds"], json!([]));
        assert_eq!(r["doorConnections"][0]["requiresReview"], true);
        let mut cloned = p.edges.last().unwrap().clone();
        let end = cloned["endNodeId"].take();
        cloned["endNodeId"] = cloned["startNodeId"].take();
        cloned["startNodeId"] = end;
        p.edges.push(cloned);
        assert_eq!(r, p.packet());
    }
}

#[test]
fn conflicting_area_labels_and_missing_partition_do_not_make_a_single_room() {
    let mut p = rectangle();
    p.tag("outside", 35., 5., 7.);
    assert!(p.packet()["rooms"][0].get("label").is_none());
    p.tag("first", 5., 12., 0.05);
    p.tag("second", 24., 12., 0.06);
    let r = p.packet();
    assert_eq!(r["rooms"], json!([]));
    assert_eq!(
        r["uncertainBoundaries"][0]["reason"],
        "MultipleAreaAnnotations"
    );
    assert_eq!(r["uncertainBoundaries"][0]["annotationCount"], 2);
    assert_eq!(r["uncertainBoundaries"][0]["requiresReview"], true);
}
