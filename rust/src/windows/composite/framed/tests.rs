use super::*;
use crate::placement::{WallDecision, WallReason};
use crate::windows::{retained_window_observations, separate_panes, validate_window_units};

fn ink(id: &str, x: f64, y: f64, x2: f64, y2: f64) -> Primitive {
    Primitive {
        id: id.into(),
        layer: None,
        stroke_width: None,
        layer_category_override: None,
        shape: Shape::Line {
            start: Point::new(x, y),
            end: Point::new(x2, y2),
        },
    }
}

fn divided(count: usize) -> PageScan {
    let mut page: PageScan = serde_json::from_value(serde_json::json!({
        "pageNumber":1,"width":150.,"height":100.,
        "unitsToMillimeters":1.,"scaleSource":"fixture","calibrationSourceIds":[],
        "primitives":[],"walls":[],"withheldWalls":null,"openings":[],
        "nodes":[],"edges":[],"rooms":[],"objects":[],"objectGroups":[],
        "roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
        "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],
            "gridAxes":[],"gridBays":[],"titleFields":[],"annotationBlocks":[],
            "roomClusters":[],"routing":[],"diagnostics":[]},"warnings":[]
    }))
    .unwrap();
    page.walls.push(Wall {
        id: "host".into(),
        page: 1,
        start: Point::new(0., 50.),
        end: Point::new(140., 50.),
        thickness: 10.,
        curve: None,
        body: BodyEvidence::ParallelFaces,
        source_ids: vec!["before".into(), "after".into()],
        requires_review: true,
    });
    page.placement_decisions = Some(vec![WallDecision {
        wall_id: "host".into(),
        status: WallStatus::Review,
        reason: WallReason::IsolatedWall,
        component_id: "c".into(),
        component_wall_count: 1,
        junction_node_ids: vec![],
        support_wall_ids: vec![],
        support_source_ids: vec![],
        opening_ids: vec![],
        room_ids: vec![],
        placement_extent: None,
    }]);
    let right = 20. + count as f64 * 30.;
    page.primitives.extend([
        ink("sill", 20., 45., right, 45.),
        ink("before", 0., 45., 20., 45.),
        ink("after", right, 45., 140., 45.),
        ink("left", 20., 45., 20., 55.),
        ink("right", right, 45., right, 55.),
    ]);
    for i in 0..count {
        let x = 20. + i as f64 * 30.;
        let mut source_ids = vec![];
        for y in [49., 51.] {
            let id = format!("rail{i}-{y}");
            page.primitives.extend([
                ink(&format!("a{i}-{y}"), x, y, x + 2., y),
                ink(&id, x + 2., y, x + 28., y),
                ink(&format!("b{i}-{y}"), x + 28., y, x + 30., y),
            ]);
            source_ids.push(id);
        }
        page.openings.push(Opening {
            id: format!("pane{i}"),
            page: 1,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: "host".into(),
            host_wall_ids: vec!["host".into()],
            start: Point::new(x + 2., 50.),
            end: Point::new(x + 28., 50.),
            hinge: None,
            swing_observations: vec![],
            physical_jambs: None,
            source_ids,
            evidence: OpeningEvidence::FiniteWindowAssembly,
            requires_review: true,
        });
    }
    page
}

#[test]
fn one_complete_casing_retains_every_pane_and_requires_new_replay() {
    for count in [2, 3] {
        let mut page = divided(count);
        let original = page.openings.clone();
        separate_panes(&mut page).unwrap();
        assert_eq!(page.openings.len(), 1);
        let frame = &page.openings[0];
        assert_eq!(frame.start, Point::new(20., 50.));
        assert_eq!(frame.end, Point::new(20. + count as f64 * 30., 50.));
        assert!(frame.requires_review);
        assert_eq!(page.window_panes.len(), count);
        let before = retained_window_observations(&page).unwrap();
        assert_eq!(before.openings, original);
        validate_window_units(&page, &before, true, true, true).unwrap();
        assert!(validate_window_units(&page, &before, true, true, false).is_err());
    }
}

#[test]
fn require_both_stops_jambs_and_uninterrupted_sash_rails() {
    for id in ["sill", "before", "after", "left", "right", "b0-49", "a1-51"] {
        let mut page = divided(2);
        page.primitives.retain(|p| p.id != id);
        assert!(proposals(&page, &[None, None], &[]).is_empty(), "{id}");
    }
}

#[test]
fn reject_painted_pier_or_full_wall_depth_stop_or_competing_door() {
    let mut page = divided(2);
    let mut pier = ink("pier", 50., 45., 50., 55.);
    page.primitives.push(pier.clone());
    assert!(proposals(&page, &[None, None], &[]).is_empty());
    page.primitives.pop();
    page.primitives.extend([
        ink("upper", 50., 45., 50., 52.),
        ink("lower", 50., 52., 50., 55.),
    ]);
    assert!(proposals(&page, &[None, None], &[]).is_empty());
    page.primitives.truncate(page.primitives.len() - 2);
    pier.shape = Shape::Polyline {
        filled: true,
        closed: true,
        points: vec![
            Point::new(49.9, 45.),
            Point::new(50.1, 45.),
            Point::new(50.1, 55.),
            Point::new(49.9, 55.),
        ],
    };
    page.primitives.push(pier);
    assert!(proposals(&page, &[None, None], &[]).is_empty());
    page.primitives.pop();
    let mut other = page.openings[0].clone();
    other.id = "door".into();
    other.kind = OpeningKind::Door;
    page.openings.push(other);
    assert!(proposals(&page, &[None, None, None], &[]).is_empty());
}

#[test]
fn rounding_allowance_is_confined_to_the_outer_bead() {
    for (x, far, expected) in [(79.8, 90., 1), (79.5, 90., 0), (79.8, 80.1, 0)] {
        let mut page = divided(2);
        let mut ink = ink("backing", x, 45., far, 45.);
        ink.shape = Shape::Polyline {
            filled: true,
            closed: true,
            points: vec![
                Point::new(x, 45.),
                Point::new(far, 45.),
                Point::new(far, 55.),
                Point::new(x, 55.),
            ],
        };
        page.primitives.push(ink);
        assert_eq!(proposals(&page, &[None, None], &[]).len(), expected);
    }
}

#[test]
fn preserve_previous_owners_and_placed_hosts() {
    let mut page = divided(2);
    assert!(proposals(&page, &[Some("frame".into()), None], &[]).is_empty());
    page.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Ready;
    assert!(proposals(&page, &[None, None], &[]).is_empty());
    page.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Review;
    page.openings[0].source_ids = vec!["other".into()];
    assert!(proposals(&page, &[None, None], &[]).is_empty());
}
