use super::measured;
use crate::model::{
    ArcGeometry, BodyEvidence, Node, Opening, OpeningEvidence, OpeningKind, PageScan, Point, Wall,
    WindowPane,
};
use crate::placement::{WallDecision, WallReason, WallStatus, connections};
use serde_json::{Value, json};
use std::collections::HashMap;

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

pub(super) fn fixture(lines: &[(&str, Point, Point)]) -> PageScan {
    let mut page: PageScan = serde_json::from_value(json!({
        "pageNumber":1,"width":160.,"height":120.,"unitsToMillimeters":null,
        "scaleSource":null,"calibrationSourceIds":[],"primitives":[],"walls":[],
        "openings":[],"nodes":[],"edges":[],"rooms":[],"objects":[],"objectGroups":[],
        "roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
        "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],"gridAxes":[],
            "gridBays":[],"titleFields":[],"annotationBlocks":[],"roomClusters":[],
            "routing":[],"diagnostics":[]},"warnings":[]
    }))
    .unwrap();
    for &(id, start, end) in lines {
        page.walls.push(Wall {
            id: id.into(),
            page: 1,
            start,
            end,
            thickness: 4.,
            body: BodyEvidence::FilledBody,
            curve: None,
            source_ids: vec![format!("src-{id}")],
            requires_review: false,
        });
        page.placement_decisions
            .get_or_insert_default()
            .push(WallDecision {
                wall_id: id.into(),
                status: WallStatus::Ready,
                reason: WallReason::AuthoredFilledPartition,
                component_id: "component".into(),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![],
                support_source_ids: vec![],
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            });
    }
    page
}

fn opening(id: &str, start: f64, end: f64, hosts: &[&str]) -> Opening {
    Opening {
        id: id.into(),
        page: 1,
        kind: OpeningKind::Door,
        operation: "hinged".into(),
        host_wall_id: hosts[0].into(),
        host_wall_ids: hosts.iter().map(|s| (*s).into()).collect(),
        start: p(start, 20.),
        end: p(end, 20.),
        hinge: None,
        swing_observations: vec![],
        source_ids: vec!["swing".into()],
        evidence: if hosts.len() == 1 {
            OpeningEvidence::FiniteJambSwing
        } else {
            OpeningEvidence::WallGapSwing
        },
        requires_review: false,
        physical_jambs: None,
    }
}

fn project(page: &PageScan) -> Value {
    let ready = page
        .placement_decisions
        .iter()
        .flatten()
        .filter(|d| d.status == WallStatus::Ready)
        .map(|d| d.wall_id.as_str())
        .collect();
    let mut hosted = HashMap::<&str, Vec<&Opening>>::new();
    for o in page.opening_evidence() {
        for id in &o.host_wall_ids {
            hosted.entry(id).or_default().push(o);
        }
    }
    let graph = measured(page, &ready, &[], &hosted, true, true, true, true);
    let edges = graph["edges"].as_array().unwrap();
    for n in graph["nodes"].as_array().unwrap() {
        let count = edges
            .iter()
            .filter(|e| e["startNodeId"] == n["id"] || e["endNodeId"] == n["id"])
            .count();
        assert!(count > 0);
        assert_eq!(n["degree"], count);
    }
    assert!(edges.iter().all(|e| e["startNodeId"] != e["endNodeId"]));
    graph
}

fn paired(lines: &[(&str, Point, Point)]) -> PageScan {
    let mut page = fixture(lines);
    for w in &mut page.walls {
        w.body = BodyEvidence::ParallelFaces;
        w.source_ids.push(format!("opposite-{}", w.id));
    }
    for d in page.placement_decisions.as_mut().unwrap() {
        d.reason = WallReason::PairedWallNetwork;
    }
    page
}

#[test]
fn paired_network_preserves_bay_t_junction_and_two_threshold_pieces() {
    let mut page = paired(&[
        ("west", p(0., 20.), p(30., 20.)),
        ("east", p(70., 20.), p(100., 20.)),
        ("right", p(100., 20.), p(100., 100.)),
        ("base", p(100., 100.), p(0., 100.)),
        ("left", p(0., 100.), p(0., 20.)),
        ("stem", p(40., 20.), p(40., 100.)),
    ]);
    let mut bay = opening("bay", 30., 70., &["east", "west"]);
    bay.kind = OpeningKind::Window;
    bay.evidence = OpeningEvidence::PairedWallGap;
    bay.operation = "Bay".into();
    page.openings.push(bay);
    let pass = connections::build_paired_runs(&page).unwrap();
    assert_eq!(pass.components.len(), 1);
    assert!(pass.uncertain_gaps.is_empty());
    assert_eq!(pass.boundary_candidates.len(), 1);
    assert_eq!(
        pass.boundary_candidates[0].area_drawing_units_squared,
        8000.
    );
    assert_eq!(
        pass.boundary_candidates[0].exterior_status,
        "source_authored_exterior_wall_axis_cycle"
    );
    assert_eq!(pass.boundary_candidates[0].opening_ids, ["bay"]);
    assert!(pass.edges.iter().all(|e| !e.adds_wall_material));
    page.exterior_connections = Some(pass);
    let graph = project(&page);
    let edges = graph["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 9);
    assert_eq!(
        edges
            .iter()
            .filter(|e| e["contributesWallMaterial"] == true)
            .count(),
        7
    );
    let pieces = edges
        .iter()
        .filter(|e| e["openingIds"] == json!(["bay"]))
        .collect::<Vec<_>>();
    assert_eq!(pieces.len(), 2);
    assert!(
        pieces
            .iter()
            .all(|e| e["connectionKind"] == "WindowThreshold"
                && e["contributesWallMaterial"] == false
                && e["sourceIds"] == json!(page.openings[0].source_ids))
    );
    assert_eq!(
        graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["degree"] == 3)
            .count(),
        2
    );
    // The special tee applies only to a bay chord. A flat window or
    // doorway crossed by a wall cannot be rescued by threshold splitting.
    page.openings[0].operation = "Glazed".into();
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
    page.openings[0].operation = "Bay".into();
    page.openings[0].kind = OpeningKind::Door;
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
    page.openings[0].kind = OpeningKind::Window;
    let mut opposed = page.walls[5].clone();
    opposed.id = "opposed".into();
    opposed.end = p(40., 0.);
    page.walls.push(opposed);
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
    page.walls.pop();
    page.walls[5].start.y -= 0.01;
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
}

#[test]
fn paired_return_needs_both_panes_and_an_exact_shared_corner() {
    let mut page = paired(&[
        ("upper", p(40., 20.), p(100., 20.)),
        ("right", p(100., 20.), p(100., 100.)),
        ("base", p(100., 100.), p(0., 100.)),
        ("left", p(0., 100.), p(0., 40.)),
    ]);
    let mut upper = opening("horizontal", 0., 40., &["upper"]);
    upper.kind = OpeningKind::Window;
    upper.evidence = OpeningEvidence::PairedWallGap;
    upper.operation = "Corner".into();
    upper.source_ids = vec!["paired-outer".into(), "paired-inner".into()];
    page.openings.push(upper);
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
    let mut left = page.openings[0].clone();
    left.id = "vertical".into();
    left.start = p(0., 40.);
    left.end = p(0., 20.);
    left.host_wall_id = "left".into();
    left.host_wall_ids = vec!["left".into()];
    page.openings.push(left);
    let pass = connections::build_paired_runs(&page).unwrap();
    assert_eq!(pass.components.len(), 1);
    assert!(pass.components[0].closed);
    assert_eq!(pass.boundary_candidates[0].opening_ids.len(), 2);
    page.exterior_connections = Some(pass);
    let graph = project(&page);
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 6);
    assert_eq!(
        graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["connectionKind"] == "WindowThreshold")
            .count(),
        2
    );
    page.openings[1].end.y += 0.001;
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
    page.openings[1].end.y = 20.;
    page.openings[1].source_ids[1] = "unrelated".into();
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
}

#[test]
fn paired_cross_has_one_vertex_and_no_portal_or_unmeasured_bridge() {
    let mut page = paired(&[
        ("a", p(0., 35.), p(100., 35.)),
        ("b", p(60., 0.), p(60., 100.)),
        ("c", p(0., 35.001), p(0., 100.)),
    ]);
    let pass = connections::build_paired_runs(&page).unwrap();
    assert_eq!(pass.components.len(), 2);
    assert_eq!(pass.edges.len(), 5);
    assert_eq!(pass.nodes.iter().filter(|v| v.degree == 4).count(), 1);
    assert_eq!(pass.uncertain_gaps.len(), 6);
    assert!(pass.boundary_candidates.is_empty());
    page.exterior_connections = Some(pass);
    let graph = project(&page);
    assert_eq!(graph["edges"].as_array().unwrap().len(), 5);
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 7);
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
    page.walls[2].start = p(0., 35.);
    assert!(connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
    page.walls[2].end = p(5., 35.);
    assert!(!connections::paired_runs_consistent(
        &page.walls,
        &page.openings
    ));
}

#[test]
fn near_parallel_overlap_is_blocked_even_across_a_clear_threshold() {
    let mut page = paired(&[
        ("first", p(0., 20.), p(40., 20.)),
        ("second", p(80., 20.), p(120., 20.)),
        ("offset", p(42., 23.), p(78., 23.001)),
    ]);
    let mut door = opening("passage", 40., 80., &["first", "second"]);
    door.evidence = OpeningEvidence::PairedWallGap;
    page.openings.push(door);
    // Evaluate physical conflict independently of page connectivity.
    assert!(connections::build_paired_runs(&page).is_err());
    page.walls[2].start = p(41., 25.);
    page.walls[2].end = p(76., 25.);
    assert!(connections::build_paired_runs(&page).is_ok());
    page.walls[2].start = p(30., 23.);
    page.walls[2].end = p(2., 23.);
    assert!(connections::build_paired_runs(&page).is_err());
    page.walls[2].start = p(54., 21.);
    page.walls[2].end = p(54., 62.);
    assert!(connections::build_paired_runs(&page).is_err());
    page.walls[2].start = p(54., 22.);
    assert!(connections::build_paired_runs(&page).is_ok());
}

#[test]
fn all_ready_axes_survive_missing_or_displaced_observations_without_gap_snapping() {
    let mut page = fixture(&[
        ("left", p(0., 20.), p(45., 20.)),
        ("right", p(45.001, 20.), p(105., 20.)),
        ("review", p(0., 20.1), p(105., 20.1)),
    ]);
    page.placement_decisions.as_mut().unwrap()[2].status = WallStatus::Review;
    page.nodes.push(Node {
        id: "displaced".into(),
        position: p(32., 20.1),
        wall_ids: vec!["left".into(), "review".into()],
        requires_review: true,
    });
    let graph = project(&page);
    let nodes = graph["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 4);
    assert_eq!(graph["edges"].as_array().unwrap().len(), 2);
    for (n, x) in nodes.iter().zip([0., 45., 45.001, 105.]) {
        assert_eq!(n["position"], json!(p(x, 20.)));
        assert_eq!(n["degree"], 1);
        assert_eq!(n["wallIds"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn finite_t_and_cross_host_threshold_are_retained_without_extruding_the_gap() {
    let mut page = fixture(&[
        ("left", p(0., 20.), p(45., 20.)),
        ("right", p(80., 20.), p(140., 20.)),
        ("stem", p(25., 20.), p(25., 90.)),
    ]);
    page.openings
        .push(opening("door", 45., 80., &["left", "right"]));
    page.exterior_connections = Some(connections::build(&page).unwrap());
    let graph = project(&page);
    assert!(
        graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["position"] == json!(p(25., 20.))
                && v["wallIds"] == json!(["left", "stem"])
                && v["degree"] == 3)
    );
    let edges = graph["edges"].as_array().unwrap();
    assert_eq!(
        edges
            .iter()
            .filter(|e| e["contributesWallMaterial"] == true)
            .count(),
        4
    );
    let portals: Vec<_> = edges
        .iter()
        .filter(|e| e["openingIds"] == json!(["door"]))
        .collect();
    assert_eq!(portals.len(), 1, "{graph}");
    let portal = portals[0];
    assert_eq!(portal["wallIds"], json!([]));
    assert_eq!(portal["connectionKind"], "DoorThreshold");
    assert_eq!(portal["contributesWallMaterial"], false);
}

#[test]
fn through_host_cut_has_one_logical_edge_even_when_connection_pass_marks_it() {
    let mut page = fixture(&[("host", p(10., 20.), p(110., 20.))]);
    page.openings.push(opening("door", 75., 40., &["host"]));
    page.exterior_connections = Some(connections::build(&page).unwrap());
    let graph = project(&page);
    assert_eq!(graph["edges"].as_array().unwrap().len(), 3);
    assert_eq!(graph["edges"][1]["openingIds"], json!(["door"]));
    assert_eq!(graph["edges"][1]["contributesWallMaterial"], false);
    assert_eq!(graph["nodes"][1]["position"], json!(p(40., 20.)));
    assert_eq!(graph["nodes"][2]["position"], json!(p(75., 20.)));
}

#[test]
fn panel_joint_projection_keeps_finite_bodies_and_shares_only_supplied_hubs() {
    use connections::{ConnectionEdge, ConnectionKind, ConnectionNode};

    let mut page = fixture(&[
        ("n1", p(12., 10.), p(49.9, 10.)),
        ("n2", p(50.1, 10.), p(88., 10.)),
        ("e", p(90., 12.), p(90., 78.)),
        ("s", p(88., 80.), p(12., 80.)),
        ("w", p(10., 78.), p(10., 12.)),
    ]);
    for d in page.placement_decisions.as_mut().unwrap() {
        d.reason = WallReason::SourceBoundedPrecastPanel;
    }
    let old = project(&page);
    let physical = old["edges"].as_array().unwrap();
    assert_eq!(physical.len(), 5);
    // Supply already certified logical edges. Deliberately do not run a
    // drawing detector here. The projection must preserve their IDs exactly.
    let mut pass = connections::build(&page).unwrap();
    pass.nodes.clear();
    pass.edges.clear();
    for i in 0..page.walls.len() {
        let a = &page.walls[i];
        let b = &page.walls[(i + 1) % page.walls.len()];
        let ids = vec![a.id.clone(), b.id.clone()];
        let mut points = vec![a.end];
        if i > 0 {
            points.push(if i % 2 == 1 {
                p(b.start.x, a.end.y)
            } else {
                p(a.end.x, b.start.y)
            });
        }
        points.push(b.start);
        for (j, &position) in points.iter().enumerate() {
            let id = format!("node:{i}:{j}");
            if j > 0 {
                pass.edges.push(ConnectionEdge {
                    id: format!("panel:{i}:{j}"),
                    start_node_id: format!("node:{i}:{}", j - 1),
                    end_node_id: id.clone(),
                    kind: ConnectionKind::PanelJoint,
                    wall_ids: ids.clone(),
                    opening_ids: vec![],
                    source_ids: vec![format!("cap:{i}"), format!("rail:{i}")],
                    evidence: "source_supported_panel_seam_no_material".into(),
                    contributes_wall_material: false,
                    adds_wall_material: false,
                    requires_review: true,
                });
            }
            pass.nodes.push(ConnectionNode {
                id,
                position,
                wall_ids: ids.clone(),
                opening_ids: vec![],
                degree: 2,
            });
        }
    }
    page.exterior_connections = Some(pass);
    let graph = project(&page);
    let edges = graph["edges"].as_array().unwrap();
    let nodes = graph["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 14); // 10 measured tips + four shared elbows
    assert!(nodes.iter().all(|v| v["degree"] == 2));
    assert_eq!(&edges[..5], physical.as_slice());
    let seams = &edges[5..];
    assert_eq!(seams.len(), 9);
    for (link, proof) in seams
        .iter()
        .zip(&page.exterior_connections.as_ref().unwrap().edges)
    {
        assert_eq!(link["connectionId"], proof.id);
        assert_eq!(link["connectionKind"], "PanelJoint");
        assert_eq!(link["materialWallIds"], json!(proof.wall_ids));
        assert_eq!(link["sourceIds"], json!(proof.source_ids));
        assert_eq!(link["wallIds"], json!([]));
        assert_eq!(link["openingIds"], json!([]));
        assert_eq!(link["contributesWallMaterial"], false);
    }
    let report = super::super::rooms::reconstruct_current(&page, &graph, &[], true, true);
    assert_eq!(report["rooms"], json!([]));
    assert_eq!(report["uncertainBoundaries"], json!([]));
    assert_eq!(report["status"], "NoResolvedRooms");

    // A through-panel can extend past the elbow. The connection pass
    // then supplies a wall cut and only one logical arm. Keep the short
    // measured cap as solid without overlaying a second arm on its axis.
    let mut through = page.clone();
    through.walls[1].end = p(92., 10.);
    let pass = through.exterior_connections.as_mut().unwrap();
    let cut = &mut pass.edges[1];
    cut.kind = ConnectionKind::Wall;
    cut.wall_ids = vec!["n2".into()];
    cut.contributes_wall_material = true;
    pass.nodes
        .iter_mut()
        .find(|n| n.id == cut.start_node_id)
        .unwrap()
        .position = through.walls[1].start;
    let projected = project(&through);
    let rows = projected["edges"].as_array().unwrap();
    assert_eq!(rows.len(), 14);
    assert_eq!(
        rows.iter()
            .filter(|e| e["connectionKind"] == "PanelJoint")
            .count(),
        8
    );
    let split = projected["nodes"].as_array().unwrap();
    let at = |q| split.iter().find(|n| n["position"] == json!(q)).unwrap();
    let hub = at(p(90., 10.));
    let cap = at(p(92., 10.));
    assert_eq!(hub["degree"], 3);
    assert_eq!(cap["degree"], 1);
    assert!(rows.iter().any(|e| e["startNodeId"] == hub["id"]
        && e["endNodeId"] == cap["id"]
        && e["wallIds"] == json!(["n2"])
        && e["contributesWallMaterial"] == true));

    // Withhold both arms of any elbow missing even one ready body.
    page.placement_decisions.as_mut().unwrap()[2].status = WallStatus::Review;
    let without_east = project(&page);
    assert_eq!(without_east["edges"].as_array().unwrap().len(), 9);
    assert_eq!(without_east["nodes"].as_array().unwrap().len(), 10);
}

#[test]
fn a_measured_return_stops_on_the_true_axis_without_a_duplicate_nominal_stub() {
    let mut page = fixture(&[
        ("run", p(15., 20.), p(75., 20.)),
        ("stem", p(75., 22.), p(75., 60.)),
    ]);
    let mut pass = connections::build(&page).unwrap();
    // Move only the logical source core, preserving the nominal wall and
    // the certified material-return evidence for its right-hand terminal.
    for node in &mut pass.nodes {
        if node.position.y == 20. {
            node.position.y -= 0.25;
        }
    }
    page.exterior_connections = Some(pass);
    let graph = project(&page);
    let nodes = graph["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 4, "{graph}");
    assert!(
        nodes
            .iter()
            .all(|n| n["position"]["y"].as_f64().unwrap() >= 20.)
    );
    assert!(
        nodes
            .iter()
            .any(|n| n["position"] == json!(p(75., 20.)) && n["degree"] == 2)
    );
    let edges = graph["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 3);
    assert_eq!(edges[2]["wallIds"], json!([]));
    assert_eq!(edges[2]["contributesWallMaterial"], false);
}

#[test]
fn overlapping_frame_and_pane_cuts_keep_their_union_and_one_frame_id() {
    let mut page = fixture(&[("host", p(0., 20.), p(100., 20.))]);
    let mut frame = opening("frame", 20., 60., &["host"]);
    frame.kind = OpeningKind::Window;
    frame.evidence = OpeningEvidence::ExplicitWindowFrame;
    let mut pane = frame.clone();
    pane.id = "pane".into();
    pane.start = p(45., 20.);
    pane.end = p(70., 20.);
    page.openings.push(frame);
    page.window_panes.push(WindowPane {
        frame_opening_id: "frame".into(),
        opening_index: 1,
        observation: pane,
    });
    let graph = project(&page);
    let edges = graph["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 3);
    assert_eq!(edges[1]["openingIds"], json!(["frame"]));
    assert_eq!(edges[1]["contributesWallMaterial"], false);
    assert_eq!(graph["nodes"][1]["position"], json!(p(20., 20.)));
    assert_eq!(graph["nodes"][2]["position"], json!(p(70., 20.)));
}

#[test]
fn full_circle_keeps_two_signed_arc_edges_without_a_chord() {
    let arc = ArcGeometry {
        center: p(65., 50.),
        radius: 19.,
        start_angle: 0.2,
        sweep: -std::f64::consts::TAU,
    };
    let mut page = fixture(&[("circle", arc.at(0.), arc.at(1.))]);
    page.walls[0].curve = Some(arc);
    let graph = project(&page);
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 2);
    let edges = graph["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 2);
    for e in edges {
        let part: ArcGeometry = serde_json::from_value(e["curve"].clone()).unwrap();
        assert_eq!(part.sweep, arc.sweep / 2.);
        assert_eq!(part.radius, arc.radius);
    }
}
