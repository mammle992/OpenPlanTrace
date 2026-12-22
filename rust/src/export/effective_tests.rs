//! Compare the borrowed export view with the original whole-page projection.
use super::*;
use crate::placement::{PlacementExtent, WallDecision, WallReason, WallStatus};

#[test]
fn indexed_structure_preserves_host_membership_panes_and_source_order() {
    let mut scan = fixture();
    scan.schema_version = CURRENT_NATIVE_SCAN.to_string();
    let page = &mut scan.pages[0];
    let first = page.walls[0].id.clone();
    page.openings[0]
        .host_wall_ids
        .extend([String::from("oblique"), first]);
    page.openings[1].host_wall_ids.clear();
    page.window_panes[0]
        .observation
        .host_wall_ids
        .push("oblique".into());
    let projection = structure(&scan);
    let page = &scan.pages[0];
    for (wall, run) in page
        .walls
        .iter()
        .zip(projection["pages"][0]["wallRuns"].as_array().unwrap())
    {
        let expected: Vec<_> = page
            .opening_evidence()
            .filter(|o| o.host_wall_ids.contains(&wall.id))
            .collect();
        let (intervals, solid) = wall_coverage(wall, expected.iter().copied());
        assert_eq!(run["id"], wall.id);
        assert_eq!(
            run["openingIds"],
            json!(expected.iter().map(|o| &o.id).collect::<Vec<_>>())
        );
        assert_eq!(run["openingIntervals"], json!(intervals));
        assert_eq!(run["solidSegments"], json!(solid));
    }
}

fn decision(id: &str, extent: Option<PlacementExtent>) -> WallDecision {
    WallDecision {
        wall_id: id.into(),
        status: WallStatus::Ready,
        reason: WallReason::SourceBoundedPrecastPanel,
        component_id: "component".into(),
        component_wall_count: 1,
        junction_node_ids: vec![],
        support_wall_ids: vec![],
        support_source_ids: vec![],
        opening_ids: vec![],
        room_ids: vec![],
        placement_extent: extent,
    }
}

fn extent(start: (f64, f64), end: (f64, f64), thickness: Option<f64>) -> PlacementExtent {
    PlacementExtent {
        start: Point::new(start.0, start.1),
        end: Point::new(end.0, end.1),
        thickness,
        source_ids: vec!["measured source".into()],
    }
}

fn fixture() -> Scan {
    let wall = |id, start, end, thickness, curve| Wall {
        id: String::from(id),
        page: 1,
        start,
        end,
        thickness,
        curve,
        body: BodyEvidence::ParallelFaces,
        source_ids: vec!["unchanged evidence".into()],
        requires_review: false,
    };
    let curved = ArcGeometry {
        center: Point::new(60., 60.),
        radius: 12.,
        start_angle: 0.3,
        sweep: -std::f64::consts::TAU,
    };
    let opening = |id, kind, a, b| Opening {
        id: String::from(id),
        page: 1,
        kind,
        operation: "test".into(),
        host_wall_id: "straight<&\"".into(),
        host_wall_ids: vec!["straight<&\"".into()],
        start: Point::new(a, 12.),
        end: Point::new(b, 12.),
        hinge: None,
        swing_observations: vec![],
        source_ids: vec![],
        evidence: if kind == OpeningKind::Door {
            OpeningEvidence::FiniteJambSwing
        } else {
            OpeningEvidence::ExplicitWindowFrame
        },
        requires_review: false,
        physical_jambs: None,
    };
    let mut page: PageScan = serde_json::from_value(json!({
        "pageNumber":1,"width":120.,"height":100.,
        "unitsToMillimeters":1.,"scaleSource":"fixture","calibrationSourceIds":[],
        "primitives":[],"walls":[],"withheldWalls":null,"openings":[],
        "nodes":[],"edges":[],"rooms":[],"objects":[],"objectGroups":[],
        "roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
        "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],
            "gridAxes":[],"gridBays":[],"titleFields":[],"annotationBlocks":[],
            "roomClusters":[],"routing":[],"diagnostics":[]},"warnings":[]
    }))
    .unwrap();
    page.walls = vec![
        wall(
            "straight<&\"",
            Point::new(0., 10.),
            Point::new(100., 10.),
            8.,
            None,
        ),
        wall(
            "oblique",
            Point::new(0., 20.),
            Point::new(80., 60.),
            0.,
            None,
        ),
        wall("curved", curved.at(0.), curved.at(1.), 3., Some(curved)),
        wall(
            "unchanged",
            Point::new(2., 90.),
            Point::new(110., 90.),
            5.,
            None,
        ),
    ];
    page.placement_decisions = Some(vec![
        decision(
            "straight<&\"",
            Some(extent((5., 12.), (95., 12.), Some(12.))),
        ),
        decision("oblique", Some(extent((8., 24.), (72., 56.), None))),
        decision("curved", None),
    ]);
    page.openings = vec![
        opening("door<&\"", OpeningKind::Door, 40., 30.),
        opening("overlapping-door", OpeningKind::Door, 35., 45.),
        opening("window", OpeningKind::Window, 55., 60.),
    ];
    page.window_panes = vec![WindowPane {
        frame_opening_id: "window".into(),
        opening_index: 3,
        observation: opening("retained-pane", OpeningKind::Window, 65., 75.),
    }];
    page.rooms = vec![Room {
        id: "room".into(),
        boundary_evidence: None,
        polygon: vec![
            Point::new(10., 20.),
            Point::new(30., 20.),
            Point::new(30., 40.),
            Point::new(10., 40.),
        ],
        area: 400.,
        wall_ids: vec![],
        label: None,
        label_source_id: None,
        requires_review: false,
    }];
    page.objects = vec![Object {
        geometry: None,
        profile_signature: None,
        footprint: Some(FurnitureFootprint {
            selection_id: "furniture".into(),
            polygon: [
                Point::new(12., 22.),
                Point::new(18., 22.),
                Point::new(18., 28.),
                Point::new(12., 28.),
            ],
        }),
        id: "object".into(),
        at: Point::new(15., 25.),
        category: "furniture".into(),
        name: "test object".into(),
        room_id: None,
        source_ids: vec![],
        requires_review: false,
    }];
    let mut second = page.clone();
    second.page_number = 2;
    second.placement_decisions = None;
    second.walls.reverse();
    Scan {
        schema_version: "openplantrace.rust.scan.v56".into(),
        engine_version: "test".into(),
        source_sha256: None,
        visual_classification: None,
        layer_profile: None,
        object_label_profile: None,
        pages: vec![page, second],
        warnings: vec![],
    }
}

/// The former SVG/spatial view eagerly cloned a page and changed only walls.
/// Remove consumed decisions so the renderers receive that exact old geometry
/// without exercising their new per-wall adjustment a second time.
fn eager_reference(scan: &Scan) -> Scan {
    let mut reference = scan.clone();
    for page in &mut reference.pages {
        *page = crate::placement::effective_page(page).into_owned();
        page.placement_decisions = None;
    }
    reference
}

fn assert_equivalent(scan: &Scan) {
    let before = serde_json::to_vec(scan).unwrap();
    let reference = eager_reference(scan);
    for (page, expected) in scan.pages.iter().zip(&reference.pages) {
        for openings in [false, true] {
            assert_eq!(svg(page, openings), svg(expected, openings));
        }
    }
    for transform in [
        None,
        Some([0.001, 0., 10., 0., -0.001, 55.]),
        Some([0.0007, 0.0002, -70., -0.0003, 0.001, 40.]),
        Some([0., 0., 0., 0., 0., 0.]),
        Some([f64::NAN, 0., 0., 0., 1., 0.]),
        Some([1., 0., 400., 0., 1., 100.]),
    ] {
        assert_eq!(spatial(scan, transform), spatial(&reference, transform));
    }
    assert_eq!(serde_json::to_vec(scan).unwrap(), before);
}

#[test]
fn borrowed_wall_exports_match_eager_page_with_cuts_curves_widths_and_transforms() {
    let scan = fixture();
    assert_equivalent(&scan);
    let svg = svg(&scan.pages[0], true);
    assert!(svg.contains("stroke-width=\"12\" x1=\"5\" y1=\"12\" x2=\"30\" y2=\"12\""));
    assert!(svg.contains("stroke-width=\"0.6\" x1=\"8\" y1=\"24\" x2=\"72\" y2=\"56\""));
    assert!(svg.contains("<path data-wall=\"curved\""));
    let spatial = spatial(&scan, None).unwrap();
    let ids: Vec<_> = spatial["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["properties"]["pageNumber"] == 1)
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "straight<&\":solid:1",
            "straight<&\":solid:2",
            "straight<&\":solid:3",
            "straight<&\":solid:4",
            "oblique:solid:1",
            "curved:solid:1",
            "unchanged:solid:1",
            "door<&\"",
            "overlapping-door",
            "window",
            "room",
            "object"
        ]
    );

    // Projection functions do not validate callers' records themselves. Even an
    // extent on a curved observation must retain the old endpoints/arc behavior.
    let mut curved_extent = scan.clone();
    curved_extent.pages[0].placement_decisions.as_mut().unwrap()[2].placement_extent =
        Some(extent((75., 62.), (74., 63.), Some(4.)));
    assert_equivalent(&curved_extent);

    let mut no_extents = scan.clone();
    for d in no_extents.pages[0].placement_decisions.as_mut().unwrap() {
        d.placement_extent = None;
    }
    assert_equivalent(&no_extents);
}

#[test]
fn borrowed_wall_exports_preserve_last_duplicate_decision_even_without_extent() {
    for replacement in [
        None,
        Some(extent((15., 12.), (85., 12.), Some(0.))),
        Some(extent((15., 12.), (15., 12.), None)),
    ] {
        let mut scan = fixture();
        let decisions = scan.pages[0].placement_decisions.as_mut().unwrap();
        decisions.push(decision("straight<&\"", replacement.clone()));
        decisions.push(decision(
            "absent-wall",
            Some(extent((1., 2.), (3., 4.), None)),
        ));
        assert_equivalent(&scan);
        if replacement.is_none() {
            let svg = svg(&scan.pages[0], false);
            assert!(svg.contains("stroke-width=\"8\" x1=\"0\" y1=\"10\" x2=\"30\" y2=\"10\""));
        }
    }
}
