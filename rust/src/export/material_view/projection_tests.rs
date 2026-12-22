//! Differential oracle: material-only presentation against the complete packet.
use super::*;
use crate::{
    model::{BodyEvidence, Opening, OpeningEvidence, PageScan, Wall, WindowPane},
    placement::{PlacementExtent, WallDecision, WallReason, WallStatus},
};
use serde_json::json;

mod stock_terminals;

fn point(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn decision(id: &str, status: WallStatus) -> WallDecision {
    WallDecision {
        wall_id: id.into(),
        status,
        reason: WallReason::SourceBoundedPrecastPanel,
        component_id: "component".into(),
        component_wall_count: 1,
        junction_node_ids: vec![],
        support_wall_ids: vec![],
        support_source_ids: vec![],
        opening_ids: vec![],
        room_ids: vec![],
        placement_extent: None,
    }
}

fn fixture() -> Scan {
    let mut page: PageScan = serde_json::from_value(json!({
        "pageNumber":3,"width":140.,"height":100.,
        "unitsToMillimeters":2.,"scaleSource":"test scale","calibrationSourceIds":[],
        "primitives":[],"walls":[],"openings":[],"nodes":[],"edges":[],
        "rooms":[{"id":"room", "polygon":[point(10.,20.),point(30.,20.),point(30.,40.),point(10.,40.)],
            "area":400.,"wallIds":[],"label":null,"labelSourceId":null,"requiresReview":false}],
        "objects":[{"id":"chair","at":point(15.,25.),"category":"Furniture","name":"chair",
            "roomId":"room","sourceIds":[],"requiresReview":true}],
        "objectGroups":[],"roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
        "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],
            "gridAxes":[],"gridBays":[],"titleFields":[],"annotationBlocks":[],
            "roomClusters":[],"routing":[],"diagnostics":[]},
        "warnings":["Source warning remains visible"]
    }))
    .unwrap();
    let wall = |id: &str, a, b, width, curve| Wall {
        id: id.into(),
        page: 3,
        start: a,
        end: b,
        thickness: width,
        curve,
        body: BodyEvidence::FilledBody,
        source_ids: vec![format!("source:{id}")],
        requires_review: false,
    };
    let curve = ArcGeometry {
        center: point(95., 60.),
        radius: 12.,
        start_angle: 0.3,
        sweep: -std::f64::consts::TAU,
    };
    page.walls = vec![
        wall("host<&\"", point(0., 10.), point(100., 10.), 8., None),
        wall("curve", curve.at(0.), curve.at(1.), 3., Some(curve)),
        wall("unknown-width", point(10., 80.), point(60., 80.), 0., None),
        wall("lining", point(5., 19.), point(95., 19.), 2., None),
        wall("review", point(70., 30.), point(120., 30.), 4., None),
        wall("evidence", point(70., 40.), point(120., 40.), 4., None),
    ];
    let mut decisions = vec![
        decision("host<&\"", WallStatus::Ready),
        decision("curve", WallStatus::Ready),
        decision("unknown-width", WallStatus::Ready),
        decision("lining", WallStatus::EvidenceOnly),
        decision("review", WallStatus::Review),
        decision("evidence", WallStatus::EvidenceOnly),
    ];
    decisions[0].reason = WallReason::SourceBoundedRasterCourse;
    decisions[0].placement_extent = Some(PlacementExtent {
        start: point(5., 12.),
        end: point(95., 12.),
        thickness: Some(12.),
        source_ids: vec!["measured extent source".into()],
    });
    decisions[3].reason = WallReason::SourceBoundedWallLining;
    decisions[3].support_wall_ids = vec!["host<&\"".into()];
    decisions[3].support_source_ids = vec!["lining source".into()];
    page.placement_decisions = Some(decisions);
    let opening = |id: &str, kind, a, b| Opening {
        id: id.into(),
        page: 3,
        kind,
        operation: "test".into(),
        host_wall_id: "host<&\"".into(),
        host_wall_ids: vec!["host<&\"".into()],
        start: point(a, 12.),
        end: point(b, 12.),
        hinge: None,
        swing_observations: vec![],
        source_ids: vec![format!("opening source:{id}")],
        evidence: OpeningEvidence::FiniteJambSwing,
        requires_review: false,
        physical_jambs: None,
    };
    page.openings = vec![
        opening("door<&\"", OpeningKind::Door, 40., 30.),
        opening("overlapping door", OpeningKind::Door, 35., 45.),
        opening("window", OpeningKind::Window, 60., 65.),
        opening("short swing", OpeningKind::Door, 70., 75.),
    ];
    page.openings[2].evidence = OpeningEvidence::ExplicitWindowFrame;
    page.openings[3].evidence = OpeningEvidence::AuthoredShortSwingDoor;
    page.window_panes.push(WindowPane {
        frame_opening_id: "window".into(),
        opening_index: 4,
        observation: opening("retained pane", OpeningKind::Window, 65., 70.),
    });
    page.exterior_connections = Some(serde_json::from_value(json!({
        "revision":1,"pageNumber":3,
        "nodes":[
            {"id":"a","position":point(30.,12.),"wallIds":["host<&\""],"openingIds":["door<&\""],"degree":1},
            {"id":"b","position":point(40.,12.),"wallIds":["host<&\""],"openingIds":["door<&\""],"degree":1}
        ],
        "edges":[{"id":"threshold","startNodeId":"a","endNodeId":"b","kind":"DoorThreshold",
            "wallIds":["host<&\""],"openingIds":["door<&\""],"sourceIds":["jambs"],
            "evidence":crate::placement::connections::FRAMED_DOOR_THRESHOLD,
            "contributesWallMaterial":false,"addsWallMaterial":false,"requiresReview":false}],
        "components":[],"boundaryCandidates":[],"uncertainGaps":[],"omittedWalls":[],
        "diagnostics":[],"requiresReview":true
    })).unwrap());
    let mut second = page.clone();
    second.page_number = 9;
    second.placement_decisions = None;
    second.exterior_connections = None;
    second.walls.reverse();
    for wall in &mut second.walls {
        wall.page = 9;
    }
    for opening in &mut second.openings {
        opening.page = 9;
    }
    Scan {
        schema_version: "openplantrace.rust.scan.v56".into(),
        engine_version: "test".into(),
        source_sha256: None,
        visual_classification: None,
        layer_profile: None,
        object_label_profile: None,
        pages: vec![page, second],
        warnings: vec!["Scan warning remains visible".into()],
    }
}

fn reference(scan: &Scan) -> Result<MaterialView, String> {
    let packet = serde_json::from_value(super::super::placement(scan))
        .map_err(|e| format!("invalid placement presentation: {e}"))?;
    project_packet(scan, packet)
}

fn assert_equivalent(scan: &Scan) -> Result<MaterialView, String> {
    let original = serde_json::to_vec(scan).unwrap();
    let full = super::super::placement(scan);
    let expected = reference(scan);
    let actual = project(scan);
    match (&expected, &actual) {
        (Ok(expected), Ok(actual)) => {
            assert_eq!(
                serde_json::to_vec(actual).unwrap(),
                serde_json::to_vec(expected).unwrap()
            );
            for (actual, expected) in actual.pages.iter().zip(&expected.pages) {
                for openings in [false, true] {
                    assert_eq!(actual.svg(openings), expected.svg(openings));
                }
            }
            let (shared, shared_view) = project_with_placement(scan).unwrap();
            assert_eq!(shared, full, "viewer still receives the complete placement");
            assert_eq!(
                serde_json::to_vec(&shared_view).unwrap(),
                serde_json::to_vec(actual).unwrap()
            );
        }
        (Err(expected), Err(actual)) => assert_eq!(actual, expected),
        _ => panic!("material-only and complete presentation results differ"),
    }
    assert_eq!(
        serde_json::to_vec(scan).unwrap(),
        original,
        "projection is immutable"
    );
    assert_eq!(super::super::placement(scan), full);
    actual
}

#[test]
fn material_only_packet_preserves_all_schema_gates_and_physical_parts() {
    let mut scan = fixture();
    for version in 1..=60 {
        scan.schema_version = format!("openplantrace.rust.scan.v{version}");
        assert_equivalent(&scan).unwrap();
    }
    scan.schema_version = "unknown legacy schema".into();
    assert_equivalent(&scan).unwrap();
    scan.schema_version = "openplantrace.rust.scan.v56".into();
    let view = assert_equivalent(&scan).unwrap();
    let page = &view.pages[0];
    assert!(
        page.materials
            .iter()
            .any(|part| part.kind == MaterialKind::MaterialLayer)
    );
    assert!(
        page.materials
            .iter()
            .any(|part| matches!(part.geometry, MaterialGeometry::CircularStrip { .. }))
    );
    assert!(
        page.warnings
            .iter()
            .any(|w| w.contains("no measured thickness"))
    );
    assert!(page.openings[0].placement_threshold.is_some());
    assert!(page.openings[3].placement_host_wall_ids.is_empty());
    assert!(view.pages[1].materials.is_empty());
    let minimal = super::super::placement_projection(
        &scan,
        super::super::placement::Projection::MaterialOnly,
    );
    for page in minimal["pages"].as_array().unwrap() {
        let keys = page
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            ["barriers", "cornerJunctions", "openings", "pageNumber"]
        );
    }
}

#[test]
fn material_only_preserves_source_order_duplicates_and_missing_decisions() {
    let mut scan = fixture();
    let mut superseded = decision("host<&\"", WallStatus::Review);
    superseded.support_source_ids = vec!["last decision".into()];
    scan.pages[0]
        .placement_decisions
        .as_mut()
        .unwrap()
        .push(superseded);
    assert_equivalent(&scan).unwrap();
    scan = fixture();
    scan.pages[0].walls.reverse();
    scan.pages[0]
        .placement_decisions
        .as_mut()
        .unwrap()
        .reverse();
    scan.pages[0].openings.reverse();
    assert_equivalent(&scan).unwrap();
    scan.pages[0].placement_decisions = None;
    assert_equivalent(&scan).unwrap();
    scan.pages.clear();
    assert_equivalent(&scan).unwrap();
}

#[test]
fn material_only_reports_the_same_malformed_presentation_errors() {
    let mut failures = 0;
    for change in 0..9 {
        let mut scan = fixture();
        let page = &mut scan.pages[0];
        match change {
            0 => page.width = -1.,
            1 => page.walls[1].thickness = -3.,
            2 => page.walls[1].thickness = f64::NAN,
            3 => page.walls[1].curve.as_mut().unwrap().radius = 0.,
            4 => page.walls[1].curve.as_mut().unwrap().sweep = 0.,
            5 => page.openings[0].start.x = f64::NAN,
            6 => page.walls[3].thickness = 0.,
            7 => {
                page.exterior_connections.as_mut().unwrap().nodes[0]
                    .position
                    .x = f64::NAN
            }
            8 => {
                page.placement_decisions.as_mut().unwrap()[0]
                    .placement_extent
                    .as_mut()
                    .unwrap()
                    .start
                    .x = f64::NAN
            }
            _ => unreachable!(),
        }
        assert!(assert_equivalent(&scan).is_err(), "malformed case {change}");
        failures += 1;
    }
    assert_eq!(failures, 9);
}
