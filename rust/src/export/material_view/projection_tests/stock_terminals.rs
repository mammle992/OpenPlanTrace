//! The native connection pass already supplies a source-verified threshold.
//! Check that projection preserves observed frame/leaf geometry separately.
use super::*;
use crate::placement::connections::{ConnectionKind, STOCK_APERTURE_THRESHOLD};

fn pair(kind: OpeningKind, vertical: bool) -> Scan {
    let mut scan = fixture();
    scan.schema_version = "openplantrace.rust.scan.v57".into();
    scan.pages.truncate(1);
    let p = &mut scan.pages[0];
    p.window_panes.clear();
    let at = |s, t| {
        if vertical {
            point(70. - t, 100. - s)
        } else {
            point(s, 40. + t)
        }
    };
    // The lexically last wall supports the threshold's *start* node.
    p.walls = [("z", 30., 5.), ("a", 70., 95.)]
        .map(|(id, x, y)| Wall {
            id: id.into(),
            page: 3,
            start: at(x, 0.),
            end: at(y, 0.),
            curve: None,
            thickness: 8.,
            body: BodyEvidence::FilledBody,
            source_ids: vec![format!("paint:{id}")],
            requires_review: false,
        })
        .to_vec();
    p.placement_decisions = Some(
        p.walls
            .iter()
            .map(|w| decision(&w.id, WallStatus::Ready))
            .collect(),
    );
    p.openings.truncate(1);
    let o = &mut p.openings[0];
    o.id = "tested".into();
    o.kind = kind;
    o.evidence = if kind == OpeningKind::Window {
        OpeningEvidence::AuthoredWindowFrame
    } else {
        OpeningEvidence::FiniteJambSwing
    };
    o.requires_review = true;
    o.start = at(32., 1.);
    o.end = at(68., 1.);
    o.host_wall_id = "observed frame".into();
    o.host_wall_ids = vec![o.host_wall_id.clone()];
    o.source_ids = vec!["jamb1".into(), "jamb2".into()];
    let node = |id: &str, s, owner: &str, cap: bool| {
        json!({
            "id":id,"position":at(s,0.),"wallIds":[owner],
            "openingIds":if cap {vec!["tested"]} else {vec![]},"degree":if cap {2} else {1}
        })
    };
    let solid = |id: &str, from: &str, to: &str| {
        json!({
            "id":id,"startNodeId":from,"endNodeId":to,"kind":"Wall",
            "wallIds":[id],"openingIds":[],"sourceIds":[format!("paint:{id}")],
            "evidence":"placement_ready_aperture_clipped_wall_axis",
            "contributesWallMaterial":true,"addsWallMaterial":false,"requiresReview":true
        })
    };
    p.exterior_connections = Some(serde_json::from_value(json!({
        "revision":1,"pageNumber":3,
        "nodes":[node("outer1",5.,"z",false),node("start",30.,"z",true),
                 node("end",70.,"a",true),node("outer2",95.,"a",false)],
        "edges":[solid("z","outer1","start"), solid("a","end","outer2"),
            {"id":"rough","startNodeId":"start","endNodeId":"end",
             "kind":if kind == OpeningKind::Window {"WindowThreshold"} else {"DoorThreshold"},
             "wallIds":["a","z"],"openingIds":["tested"],
             "sourceIds":["jamb2","jamb1","paint:a","paint:z"],"evidence":STOCK_APERTURE_THRESHOLD,
             "contributesWallMaterial":false,"addsWallMaterial":false,"requiresReview":true}],
        "components":[],"boundaryCandidates":[],"uncertainGaps":[],"omittedWalls":[],
        "diagnostics":[],"requiresReview":true
    })).unwrap());
    scan
}

#[test]
fn direct_wall_terminals_are_ordered_by_incidence_and_add_no_material() {
    for kind in [OpeningKind::Door, OpeningKind::Window] {
        for vertical in [true, false] {
            let mut scan = pair(kind, vertical);
            let graph = scan.pages[0].exterior_connections.as_mut().unwrap();
            let mut extra = graph.edges[0].clone();
            extra.id = "contact".into();
            extra.kind = ConnectionKind::MaterialContact;
            graph.edges.push(extra);
            graph.edges.reverse();
            let source = &scan.pages[0].openings[0];
            let full = crate::export::placement(&scan);
            let projected = &full["pages"][0]["openings"][0];
            assert_eq!(projected["hostWallIds"], json!(["observed frame"]));
            assert_eq!(projected["placementHostWallIds"], json!(["z", "a"]));
            assert_eq!(projected["requiresReview"], true);
            assert_eq!(projected["start"], json!(source.start));
            assert_eq!(projected["end"], json!(source.end));
            let view = assert_equivalent(&scan).unwrap();
            let cut = view.pages[0].openings[0]
                .placement_threshold
                .as_ref()
                .unwrap();
            assert_eq!(cut.start, scan.pages[0].walls[0].start);
            assert_eq!(cut.end, scan.pages[0].walls[1].start);
            assert!(
                view.pages[0]
                    .svg(true)
                    .contains("data-geometry-basis=\"placementThreshold\"")
            );
            scan.schema_version = "openplantrace.rust.scan.v56".into();
            let old = crate::export::placement(&scan);
            assert!(
                old["pages"][0]["openings"][0]
                    .get("placementThreshold")
                    .is_none()
            );
            assert_eq!(old["pages"][0]["barriers"], full["pages"][0]["barriers"]);
        }
    }
}

#[test]
fn batt_window_needs_two_independent_end_caps_and_the_current_schema() {
    use crate::placement::connections::BATT_APERTURE_THRESHOLD;
    for case in 0..5 {
        let mut scan = pair(
            if case == 4 {
                OpeningKind::Door
            } else {
                OpeningKind::Window
            },
            true,
        );
        scan.schema_version = format!(
            "openplantrace.rust.scan.v{}",
            if case == 1 { 59 } else { 60 }
        );
        let page = &mut scan.pages[0];
        let edge = &mut page.exterior_connections.as_mut().unwrap().edges[2];
        edge.evidence = BATT_APERTURE_THRESHOLD.into();
        let decisions = page.placement_decisions.as_mut().unwrap();
        for (i, cap) in ["cap-z", "cap-a"].into_iter().enumerate() {
            edge.source_ids.push(cap.into());
            decisions[i].support_source_ids = vec![cap.into()];
        }
        if case == 2 {
            decisions[1].support_source_ids = vec!["jamb1".into()];
        }
        if case == 3 {
            page.exterior_connections.as_mut().unwrap().nodes[2]
                .position
                .y += 0.2;
        }
        let view = assert_equivalent(&scan).unwrap();
        let o = &view.pages[0].openings[0];
        assert_eq!(o.placement_threshold.is_some(), case == 0, "case {case}");
        assert_eq!(
            o.placement_host_wall_ids.len(),
            if case == 0 { 2 } else { 0 },
            "case {case}"
        );
    }
}

fn batt_door(recessed: bool) -> Scan {
    use crate::model::{Primitive, Shape, SwingObservation};
    use crate::placement::connections::{BATT_APERTURE_THRESHOLD, RECESSED_BATT_THRESHOLD};
    let mut scan = pair(OpeningKind::Door, false);
    scan.schema_version = "openplantrace.rust.scan.v61".into();
    let p = &mut scan.pages[0];
    let o = &mut p.openings[0];
    o.operation = "Hinged".into();
    (o.start, o.end) = if recessed {
        (point(35., 41.), point(57., 41.))
    } else {
        (point(32., 46.), point(68., 46.))
    };
    o.hinge = Some(o.start);
    let radius = o.start.distance(o.end);
    o.swing_observations = vec![SwingObservation {
        arc_source_id: "arc".into(),
        segment_source_ids: vec![],
        hinge: o.start,
        closed_tip: o.end,
        open_tip: o.start + point(0., radius),
        leaf_tolerance: 0.5,
        open_leaf_source_ids: vec!["leaf".into()],
        closed_leaf_source_ids: vec![],
    }];
    let e = &mut p.exterior_connections.as_mut().unwrap().edges[2];
    e.evidence = if recessed {
        RECESSED_BATT_THRESHOLD
    } else {
        BATT_APERTURE_THRESHOLD
    }
    .into();
    for d in p.placement_decisions.as_mut().unwrap() {
        d.reason = WallReason::SourceBoundedExteriorCore;
        d.support_source_ids = vec![format!("paint:{}", d.wall_id)];
    }
    if recessed {
        let ink = |id: &str, shape| Primitive {
            id: id.into(),
            layer: Some("Exterior-wall".into()),
            stroke_width: Some(0.1),
            layer_category_override: None,
            shape,
        };
        p.primitives.push(ink(
            "arc",
            Shape::Arc {
                center: o.start,
                radius,
                start_angle: 0.,
                sweep: std::f64::consts::FRAC_PI_2,
            },
        ));
        for (id, x, y, u, v) in [
            ("casingA", 33., 36., 70., 36.),
            ("casingB", 33., 46., 70., 46.),
            ("near", 59., 41., 59., 45.),
            ("far", 68., 41., 68., 45.),
            ("faceA", 59., 41., 68., 41.),
            ("faceB", 59., 45., 68., 45.),
            ("mid", 59., 43., 68., 43.),
        ] {
            p.primitives.push(ink(
                id,
                Shape::Line {
                    start: point(x, y),
                    end: point(u, v),
                },
            ));
        }
        e.source_ids
            .extend(["casingA", "casingB", "near", "arc"].map(String::from));
    }
    scan
}

#[test]
fn inset_batt_swing_projects_only_symmetric_caps_with_v61_hosts() {
    for case in 0..4 {
        let mut scan = batt_door(false);
        let p = &mut scan.pages[0];
        match case {
            1 => scan.schema_version = "openplantrace.rust.scan.v60".into(),
            2 => p.openings[0].end.x -= 1.,
            3 => {
                p.placement_decisions.as_mut().unwrap()[0].reason =
                    WallReason::SourceBoundedPrecastPanel
            }
            _ => {}
        }
        let leaf = p.openings[0].end;
        let row = &crate::export::placement(&scan)["pages"][0]["openings"][0];
        assert_eq!(
            row.get("placementThreshold").is_some(),
            case == 0,
            "case {case}"
        );
        assert_eq!(row["end"], json!(leaf));
        assert!(row.get("recessedFrameAssembly").is_none());
    }
}

#[test]
fn recessed_batt_frame_keeps_its_side_panel_out_of_the_swing() {
    for case in 0..3 {
        let mut scan = batt_door(true);
        if case == 1 {
            scan.schema_version = "openplantrace.rust.scan.v60".into();
        } else if case == 2 {
            scan.pages[0].primitives.pop();
        }
        let row = &crate::export::placement(&scan)["pages"][0]["openings"][0];
        assert!(row.get("placementThreshold").is_none());
        assert_eq!(row["start"], json!(point(35., 41.)));
        assert_eq!(row["end"], json!(point(57., 41.)));
        let f = row.get("recessedFrameAssembly");
        assert_eq!(f.is_some(), case == 0, "case {case}");
        if let Some(f) = f {
            assert_eq!(f["start"], json!(point(33., 41.)));
            assert_eq!(f["end"], json!(point(70., 41.)));
            assert_eq!(f["sidePanel"]["start"], json!(point(59., 43.)));
            assert_eq!(f["isClearPassage"], false);
        }
    }
}

#[test]
fn shared_ambiguous_shifted_and_obstructed_terminals_stay_unassigned() {
    for change in 0..9 {
        let mut scan = pair(OpeningKind::Window, false);
        let page = &mut scan.pages[0];
        let graph = page.exterior_connections.as_mut().unwrap();
        match change {
            0 => {
                graph.edges[2].evidence =
                    "authored_exterior_shared_jamb_threshold_no_material".into()
            }
            1 => {
                graph.edges.remove(0);
            }
            2 => graph.edges.push(graph.edges[0].clone()),
            3 => graph.nodes[1].position.x -= 0.2,
            4 => graph.edges[2].source_ids.clear(),
            5 => graph.edges[2].kind = ConnectionKind::DoorThreshold,
            6 => graph.edges.push(graph.edges[2].clone()),
            7 => page.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Review,
            8 => {
                let mut wall = page.walls[0].clone();
                wall.id = "obstruction".into();
                wall.start = point(50., 30.);
                wall.end = point(50., 50.);
                page.placement_decisions
                    .as_mut()
                    .unwrap()
                    .push(decision(&wall.id, WallStatus::Ready));
                page.walls.push(wall);
            }
            _ => unreachable!(),
        }
        let view = project(&scan).unwrap();
        let o = &view.pages[0].openings[0];
        assert!(o.placement_host_wall_ids.is_empty(), "case {change}");
        assert!(o.placement_threshold.is_none(), "case {change}");
    }
}
