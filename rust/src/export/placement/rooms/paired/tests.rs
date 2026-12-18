use super::super::reconstruct_current;
use super::*;
use crate::model::{BodyEvidence, Wall};
use crate::placement::WallDecision;

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn primitive(id: &str, layer: &str, shape: Shape) -> Primitive {
    Primitive {
        id: id.into(),
        layer: Some(layer.into()),
        layer_category_override: None,
        stroke_width: Some(0.25),
        shape,
    }
}

fn text(id: &str, layer: &str, at: Point, value: &str) -> Primitive {
    primitive(
        id,
        layer,
        Shape::Text {
            at,
            value: value.into(),
            height: 3.,
        },
    )
}

fn drawing() -> (PageScan, Value) {
    let mut page: PageScan = serde_json::from_value(json!({
        "pageNumber":1,"width":150.,"height":120.,"unitsToMillimeters":null,
        "scaleSource":null,"calibrationSourceIds":[],"primitives":[],"walls":[],
        "openings":[],"nodes":[],"edges":[],"rooms":[],"objects":[],"objectGroups":[],
        "roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
        "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],"gridAxes":[],
            "gridBays":[],"titleFields":[],"annotationBlocks":[],"roomClusters":[],
            "routing":[],"diagnostics":[]},"warnings":[]
    }))
    .unwrap();
    let points = [
        p(10., 10.),
        p(50., 10.),
        p(130., 10.),
        p(130., 85.),
        p(50., 85.),
        p(10., 85.),
        p(50., 30.),
        p(50., 50.),
    ];
    let nodes: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(i, p)| json!({"id":i.to_string(),"position":p}))
        .collect();
    let mut edges = Vec::new();
    for (i, (a, b)) in [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 5),
        (5, 0),
        (1, 6),
        (7, 4),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("w{i}");
        page.walls.push(Wall {
            id: id.clone(),
            page: 1,
            start: points[a],
            end: points[b],
            thickness: 3.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            requires_review: false,
            source_ids: vec![format!("face-a{i}"), format!("face-b{i}")],
        });
        page.placement_decisions
            .get_or_insert_default()
            .push(WallDecision {
                wall_id: id.clone(),
                status: WallStatus::Ready,
                reason: WallReason::PairedWallNetwork,
                component_id: "connected".into(),
                component_wall_count: 8,
                junction_node_ids: vec![],
                support_wall_ids: vec![],
                support_source_ids: vec![],
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            });
        edges.push(
            json!({"startNodeId":a.to_string(),"endNodeId":b.to_string(),
            "wallIds":[id],"openingIds":[],"contributesWallMaterial":true}),
        );
    }
    edges.push(json!({"startNodeId":"6","endNodeId":"7","wallIds":[],
        "openingIds":["shared"],"connectionKind":"DoorThreshold","contributesWallMaterial":false}));
    page.primitives = vec![
        text("label", "A-ANNO", p(25., 35.), "Office"),
        text("decoy", "A-FURN", p(72., 35.), "Shelves"),
        text("a1", "A-ANNO", p(25., 43.), "2,7 m²"),
        text("a2", "A-ANNO", p(80., 43.), "5.4 m2"),
        text("scale", "A-DIMS", p(67., 98.), "3600"),
        primitive(
            "base",
            "A-DIMS",
            Shape::Line {
                start: p(10., 100.),
                end: p(130., 100.),
            },
        ),
        primitive(
            "left",
            "A-DIMS",
            Shape::Line {
                start: p(10., 85.),
                end: p(10., 100.),
            },
        ),
        primitive(
            "right",
            "A-DIMS",
            Shape::Line {
                start: p(130., 85.),
                end: p(130., 100.),
            },
        ),
    ];
    (page, json!({"nodes":nodes,"edges":edges}))
}

fn opening(kind: &str) -> Value {
    json!({"id":"shared", "kind":kind, "start":p(50.,30.), "end":p(50.,50.)})
}

fn project(page: &PageScan, graph: &Value) -> Vec<Value> {
    reconstruct_current(page, graph, &[opening("Door")], true, true)["rooms"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn unique_caption_or_untitled_metric_space_needs_a_complete_certified_boundary() {
    let (mut page, graph) = drawing();
    let rooms = project(&page, &graph);
    assert_eq!(rooms.len(), 2);
    let left = rooms
        .iter()
        .find(|r| r["areaDrawingUnitsSquared"] == 3000.)
        .unwrap();
    assert_eq!(left["sourceCaption"], "Office");
    assert_eq!(left["sourceCaptionId"], "label");
    assert_eq!(left["roomBasis"], "PairedWallNetwork");
    assert!(
        rooms
            .iter()
            .all(|r| r["label"].is_null() && r["requiresReview"] == true)
    );
    assert_eq!(
        rooms
            .iter()
            .filter(|r| r["sourceCaption"].is_string())
            .count(),
        1
    );
    page.placement_decisions.as_mut().unwrap()[6].reason = WallReason::SupportedRoomBoundary;
    assert!(
        project(&page, &graph)
            .iter()
            .all(|r| r.get("roomBasis").is_none())
    );
}

#[test]
fn no_assumed_scale_or_net_area_without_corroboration() {
    let (mut page, graph) = drawing();
    let rooms = project(&page, &graph);
    assert_eq!(rooms.len(), 2);
    for room in rooms {
        let m = room["axisAreaSquareMeters"].as_f64().unwrap();
        assert!((m - room["printedAreaSquareMeters"].as_f64().unwrap()).abs() < 1e-8);
        assert_eq!(room["millimetersPerDrawingUnit"], 30.);
        assert!(room["netAreaSquareMeters"].is_null());
    }
    assert!(page.units_to_millimeters.is_none());
    page.primitives[2] = text("a1", "A-ANNO", p(25., 43.), "2.4 m2");
    assert!(
        project(&page, &graph)
            .iter()
            .all(|r| r.get("axisAreaSquareMeters").is_none())
    );
    page.primitives[2] = text("a1", "A-ANNO", p(25., 43.), "2.7 m2");
    page.primitives.pop();
    assert!(
        project(&page, &graph)
            .iter()
            .all(|r| r.get("axisAreaSquareMeters").is_none())
    );
}

#[test]
fn missing_divider_loose_branch_and_duplicate_captions_do_not_merge_spaces() {
    let (mut page, mut graph) = drawing();
    graph["edges"].as_array_mut().unwrap().truncate(6);
    let packet = reconstruct_current(&page, &graph, &[opening("Door")], true, true);
    assert_eq!(packet["rooms"], json!([]));
    assert_eq!(
        packet["uncertainBoundaries"][0]["reason"],
        "InteriorNetworkOpening"
    );
    // With the missing divider and doorway unobserved the two source area
    // texts or two same-size captions still contradict a single room.
    page.room_annotations.push(
        serde_json::from_value(json!({
            "areaSquareMeters":2.7,"areaSourceIds":["a1"],"anchor":p(25.,43.)
        }))
        .unwrap(),
    );
    let reason = |page: &PageScan, graph: &Value| {
        reconstruct_current(page, graph, &[], true, true)["uncertainBoundaries"][0]["reason"]
            .clone()
    };
    assert_eq!(reason(&page, &graph), "MultipleAreaAnnotations");
    page.primitives.retain(|p| p.id == "label");
    page.primitives
        .push(text("other", "A-ANNO", p(80., 35.), "Office"));
    assert_eq!(reason(&page, &graph), "MultipleInteriorCaptions");
    page.primitives.pop();
    graph["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"inside","position":p(50.,42.)}));
    graph["edges"].as_array_mut().unwrap().push(json!({
        "startNodeId":"1","endNodeId":"inside","wallIds":["w6"],"openingIds":[]}));
    assert_eq!(reason(&page, &graph), "InteriorNetworkBranch");
}

#[test]
fn unlabelled_faces_need_access_or_an_independent_area_anchor() {
    let (mut page, mut graph) = drawing();
    page.primitives.clear();
    let packet = reconstruct_current(&page, &graph, &[opening("Door")], true, true);
    assert_eq!(packet["rooms"].as_array().unwrap().len(), 2);
    assert_eq!(packet["doorConnections"][0]["status"], "BetweenRooms");
    assert!(
        packet["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r.get("sourceCaption").is_none() && r.get("axisAreaSquareMeters").is_none())
    );
    graph["edges"][8]["connectionKind"] = json!("WindowThreshold");
    page.primitives
        .push(text("note", "A-ANNO", p(30., 30.), "Shelves"));
    let project_window =
        |page: &PageScan| reconstruct_current(page, &graph, &[opening("Window")], true, true);
    assert_eq!(project_window(&page)["rooms"], json!([]));
    page.room_annotations.push(
        serde_json::from_value(json!({
            "areaSquareMeters":5.4,"areaSourceIds":["m"],"anchor":p(80.,43.)
        }))
        .unwrap(),
    );
    page.primitives
        .push(text("m", "ROOM", p(80., 43.), "5.4 m²"));
    let packet = project_window(&page);
    assert_eq!(packet["rooms"].as_array().unwrap().len(), 1);
    assert_eq!(packet["rooms"][0]["printedAreaSquareMeters"], 5.4);
    assert!(packet["rooms"][0].get("sourceCaption").is_none());
}
