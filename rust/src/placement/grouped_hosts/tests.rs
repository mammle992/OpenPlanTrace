use super::*;
use crate::openings::physical_jambs::tests::{fixture as base, line};

fn fill(id: &str, y0: f64, y1: f64) -> Primitive {
    Primitive {
        id: id.into(),
        layer: Some("A-WALL".into()),
        stroke_width: None,
        layer_category_override: None,
        shape: Shape::Polyline {
            closed: true,
            filled: true,
            points: vec![
                Point::new(95., y0),
                Point::new(105., y0),
                Point::new(105., y1),
                Point::new(95., y1),
            ],
        },
    }
}

pub(super) fn fixture() -> PageScan {
    let (mut ink, mut host, mut o) = base();
    ink.iter_mut().find(|p| p.id == "swing").unwrap().layer = Some("A-WALL".into());
    ink.extend([
        line("outer a", (95., 45.), (95., 70.)),
        line("outer b", (105., 70.), (105., 45.)),
        line("lane a", (97., 49.), (97., 67.)),
        line("lane b", (101., 67.), (101., 49.)),
        fill("before", 10., 45.),
        fill("after", 70., 105.),
    ]);
    host.source_ids.push("outer a".into());
    let lane = Wall {
        id: "inner".into(),
        start: Point::new(99., 49.),
        end: Point::new(99., 67.),
        thickness: 4.,
        source_ids: vec!["lane a".into(), "lane b".into()],
        ..host.clone()
    };
    o.host_wall_ids.push(lane.id.clone());
    let walls = vec![host, lane];
    let decisions: Vec<_> = walls
        .iter()
        .map(|w| WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Review,
            reason: WallReason::OverlappingWallAxes,
            component_id: "component".into(),
            component_wall_count: 2,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: vec![],
            opening_ids: vec![o.id.clone()],
            room_ids: vec![],
            placement_extent: None,
        })
        .collect();
    serde_json::from_value(serde_json::json!({
        "pageNumber":1,"width":200.,"height":200.,"calibrationSourceIds":[],
        "placementPaintIds":["before","after"],"primitives":ink,"walls":walls,
        "placementDecisions":decisions,"openings":[o],"nodes":[],"edges":[],"rooms":[],
        "objects":[],"objectGroups":[],"roomConnections":[],"drawingFeatures":[],
        "semantics":crate::semantics::PageSemantics::default(),"roomAnnotations":[],"warnings":[]
    }))
    .unwrap()
}

fn prepare(page: &mut PageScan) {
    let mut proposals = corrections(page, &page.openings).unwrap();
    assert_eq!(proposals.len(), 1);
    let c = proposals.pop().unwrap();
    let o = &mut page.openings[0];
    assert_eq!(c.start, Point::new(100., 70.));
    assert_eq!(c.end, Point::new(100., 45.));
    o.start = c.start;
    o.end = c.end;
    o.physical_jambs = Some(c.evidence);
}

#[test]
fn groups_symbol_and_outer_faces_and_preserves_observations() {
    let mut page = fixture();
    prepare(&mut page);
    let before = serde_json::to_value(&page).unwrap();
    apply(&mut page).unwrap();
    assert_eq!(page.walls.len(), 4);
    assert_eq!(hosts(&page)["signed door"].len(), 2);
    assert!(
        page.walls[2..]
            .iter()
            .all(|w| !super::super::overlap::aperture_crosses(w, &page.openings[0]))
    );
    let mut base = Cow::Borrowed(&page);
    assert!(rewind(&mut base).unwrap());
    assert_eq!(before, serde_json::to_value(&*base).unwrap());
}

#[test]
fn rejects_partial_caps_furniture_ambiguous_rail_or_non_nested_host() {
    for case in 0..4 {
        let mut page = fixture();
        match case {
            0 => page.primitives.retain(|p| p.id != "north cap east"),
            1 => {
                page.primitives
                    .iter_mut()
                    .find(|p| p.id == "outer b")
                    .unwrap()
                    .layer = Some("A-FURN".into())
            }
            2 => page
                .primitives
                .push(line("ambiguous", (105., 45.), (105., 70.))),
            _ => page.walls[1].end = Point::new(99., 71.),
        }
        assert!(
            corrections(&page, &page.openings).unwrap().is_empty(),
            "case {case}"
        );
    }
}

#[test]
fn bare_glazing_and_unrelated_openings_do_not_receive_solid_material() {
    for case in 0..3 {
        let mut page = fixture();
        prepare(&mut page);
        match case {
            0 => page
                .placement_paint_ids
                .as_mut()
                .unwrap()
                .retain(|id| id != "before"),
            1 => {
                page.primitives
                    .iter_mut()
                    .find(|p| p.id == "before")
                    .unwrap()
                    .layer = Some("A-FURN".into())
            }
            _ => {
                let mut window = page.openings[0].clone();
                window.kind = OpeningKind::Window;
                window.id = "window".into();
                window.start = Point::new(100., 15.);
                window.end = Point::new(100., 29.);
                window.swing_observations.clear();
                window.physical_jambs = None;
                page.openings.push(window);
            }
        }
        apply(&mut page).unwrap();
        assert_eq!(page.walls.len(), 3, "case {case}");
        assert_eq!(page.walls[2].start, Point::new(100., 70.));
        assert!(hosts(&page).is_empty());
    }
}

#[test]
fn existing_ready_core_is_reused_once() {
    let mut page = fixture();
    prepare(&mut page);
    let mut w = page.walls[0].clone();
    w.id = "existing".into();
    w.end = Point::new(100., 45.);
    w.thickness = 8.;
    let d = page.placement_decisions.as_mut().unwrap();
    d.push(WallDecision {
        wall_id: w.id.clone(),
        status: WallStatus::Ready,
        ..d[0].clone()
    });
    page.walls.push(w);
    apply(&mut page).unwrap();
    assert_eq!(page.walls.len(), 4);
    assert_eq!(hosts(&page)["signed door"][1].id, "existing");
}

#[test]
fn adjacent_door_fronts_share_exactly_one_pier_on_a_common_observation() {
    let mut page = fixture();
    prepare(&mut page);
    let mut next = page.openings[0].clone();
    next.id = "second".into();
    next.start.y += 60.;
    next.end.y += 60.;
    let proof = next.physical_jambs.as_mut().unwrap();
    proof.rail_source_ids = vec!["next a".into(), "next b".into()];
    proof.original_start.y += 60.;
    proof.original_end.y += 60.;
    for s in &mut next.swing_observations {
        s.hinge.y += 60.;
        s.closed_tip.y += 60.;
        s.open_tip.y += 60.;
    }
    page.openings.push(next);
    page.walls[0].end.y = 165.;
    page.primitives.extend([
        line("next a", (95., 105.), (95., 130.)),
        line("next b", (105., 130.), (105., 105.)),
        line("end a", (95., 130.), (95., 165.)),
        line("end b", (105., 130.), (105., 165.)),
        fill("end paint", 130., 165.),
    ]);
    page.placement_paint_ids
        .as_mut()
        .unwrap()
        .push("end paint".into());
    apply(&mut page).unwrap();
    assert_eq!(page.walls.len(), 5);
    let links = hosts(&page);
    assert_eq!(links["signed door"][0].id, links["second"][1].id);
    for wall in &page.walls[2..] {
        assert!(
            page.openings
                .iter()
                .all(|opening| !super::super::overlap::aperture_crosses(wall, opening))
        );
    }
}

#[test]
fn clipped_core_stops_at_short_face_and_rejects_a_notch() {
    for notch in [false, true] {
        let mut page = fixture();
        prepare(&mut page);
        page.placement_paint_ids
            .as_mut()
            .unwrap()
            .retain(|id| id != "before");
        page.placement_polygon_paint_ids = Some(vec!["before".into()]);
        let p = page
            .primitives
            .iter_mut()
            .find(|p| p.id == "before")
            .unwrap();
        let clip = if notch {
            Point::new(100., 15.)
        } else {
            Point::new(104., 10.)
        };
        p.shape = Shape::Polyline {
            closed: true,
            filled: true,
            points: vec![
                Point::new(95., 10.),
                clip,
                Point::new(105., 12.),
                Point::new(105., 45.),
                Point::new(95., 45.),
                Point::new(95., 10.),
            ],
        };
        apply(&mut page).unwrap();
        if notch {
            assert_eq!(page.walls.len(), 3);
            assert!(hosts(&page).is_empty());
        } else {
            assert_eq!(page.walls.len(), 4);
            assert_eq!(page.walls[3].end, Point::new(100., 12.));
        }
    }
}

#[test]
fn missing_outer_finish_places_only_the_certified_central_band() {
    let mut page = fixture();
    prepare(&mut page);
    let p = page
        .primitives
        .iter_mut()
        .find(|p| p.id == "before")
        .unwrap();
    let Shape::Polyline { points, .. } = &mut p.shape else {
        unreachable!()
    };
    for p in points {
        p.x = if p.x < 100. { 96. } else { 104. }
    }
    let mut side = fill("finish", 10., 45.);
    let Shape::Polyline { points, .. } = &mut side.shape else {
        unreachable!()
    };
    for p in points {
        p.x = p.x.min(96.)
    }
    page.primitives.push(side);
    page.placement_paint_ids
        .as_mut()
        .unwrap()
        .push("finish".into());
    apply(&mut page).unwrap();
    assert_eq!(page.walls.len(), 4);
    assert_eq!(page.walls[3].thickness, 8.);
}

fn short_fixture() -> PageScan {
    let mut page = fixture();
    let door = &mut page.openings[0];
    door.evidence = OpeningEvidence::AuthoredShortSwingDoor;
    door.host_wall_ids.truncate(1);
    door.start.y = 69.;
    door.end.y = 46.;
    // Resize only the transverse dimensions to a realistic door/wall ratio.
    let scale = |p: &mut Point| p.x = 100. + (p.x - 100.) * 0.4;
    for p in &mut page.primitives {
        match &mut p.shape {
            Shape::Line { start, end } => {
                scale(start);
                scale(end);
                if p.id.contains("cap") {
                    door.source_ids.push(p.id.clone())
                }
            }
            Shape::Polyline { points, .. } => points.iter_mut().for_each(scale),
            _ => {}
        }
    }
    page
}

#[test]
fn short_door_uses_caps_not_inner_lane_and_replays_without_mutating_observations() {
    let mut page = short_fixture();
    let before = serde_json::to_value(&page).unwrap();
    short::append(&mut page).unwrap();
    let pairs = short::pairs(&page);
    assert_eq!(pairs.len(), 1);
    let (id, [left, right]) = pairs[0];
    assert_eq!(id, page.openings[0].id);
    assert_eq!(left.start, Point::new(100., 70.));
    assert_eq!(right.start, Point::new(100., 45.));
    assert!(short::rewind(&mut Cow::Borrowed(&page), false).is_err());
    let mut replay = Cow::Borrowed(&page);
    short::rewind(&mut replay, true).unwrap();
    assert_eq!(serde_json::to_value(replay.as_ref()).unwrap(), before);
    page.walls[3].end.y += 0.1;
    assert!(short::rewind(&mut Cow::Borrowed(&page), true).is_err());
}

#[test]
fn no_short_hosts_for_unpaired_paint_furniture_broken_caps_or_overlapping_openings() {
    for case in 0..4 {
        let mut page = short_fixture();
        match case {
            0 => page.placement_paint_ids.as_mut().unwrap().truncate(1),
            1 => {
                page.primitives
                    .iter_mut()
                    .find(|p| p.id == "after")
                    .unwrap()
                    .layer = Some("A-FURN".into())
            }
            2 => page.primitives.retain(|p| p.id != "north cap west"),
            _ => {
                let mut window = page.openings[0].clone();
                window.id = "another opening".into();
                window.kind = OpeningKind::Window;
                window.start = Point::new(100., 72.);
                window.end = Point::new(100., 102.);
                page.openings.push(window);
            }
        }
        short::append(&mut page).unwrap();
        assert_eq!(page.walls.len(), 2, "case {case}");
        assert!(short::pairs(&page).is_empty());
    }
}

fn narrow_cell(id: &str, x0: f64, x1: f64, y0: f64, y1: f64) -> Primitive {
    let mut p = fill(id, y0, y1);
    let Shape::Polyline { points, .. } = &mut p.shape else {
        unreachable!()
    };
    for q in points {
        q.x = if q.x < 100. { x0 } else { x1 }
    }
    p
}

#[test]
fn short_pair_needs_both_visible_skins_at_both_tiny_returns() {
    let mut page = short_fixture();
    // This test starts after the signed-door pass. A two-leaf frame
    // authorizes looking for independent short returns on both sides.
    let mut other = page.openings[0].swing_observations[0].clone();
    other.hinge.y = 46.;
    other.closed_tip.y = 57.5;
    page.openings[0].swing_observations[0].closed_tip.y = 57.5;
    page.openings[0].swing_observations.push(other);
    page.placement_paint_ids.as_mut().unwrap().clear();
    for (side, y0, y1) in [("above", 44.2, 45.), ("below", 70., 70.8)] {
        for (name, a, b) in [
            ("left", 98., 98.4),
            ("right", 101.6, 102.),
            ("core", 98.4, 101.6),
        ] {
            let id = format!("{side} {name}");
            page.primitives.push(narrow_cell(&id, a, b, y0, y1));
            page.placement_paint_ids.as_mut().unwrap().push(id);
        }
    }
    let mut missing = page.clone();
    missing
        .placement_paint_ids
        .as_mut()
        .unwrap()
        .retain(|id| id != "above left");
    short::append(&mut missing).unwrap();
    assert!(short::pairs(&missing).is_empty());
    short::append(&mut page).unwrap();
    assert_eq!(short::pairs(&page).len(), 1);
    for w in &page.walls[2..] {
        assert!((w.thickness - 3.2).abs() < 1e-8);
        assert!((w.start.distance(w.end) - 0.8).abs() < 1e-8);
    }
}

#[test]
fn asymmetric_finish_only_reuses_an_independently_matching_core_axis() {
    for delta in [0., 0.00002] {
        let mut page = short_fixture();
        let ids = page.placement_paint_ids.as_mut().unwrap();
        ids.clear();
        for (side, y0, y1, offset) in [
            ("above", 10., 45., 0.00001),
            ("below", 70., 105., 0.00001 + delta),
        ] {
            for (name, a, b) in [
                ("left", 98., 98.4 + offset),
                ("right", 101.6 + offset, 102.),
                ("core", 98.4 + offset, 101.6 + offset),
            ] {
                let id = format!("{side} {name}");
                if id == "above left" {
                    continue;
                }
                page.primitives.push(narrow_cell(&id, a, b, y0, y1));
                ids.push(id);
            }
        }
        short::append(&mut page).unwrap();
        if delta == 0. {
            let [a, b] = short::pairs(&page)[0].1;
            assert!((a.start.x - b.start.x).abs() < 1e-8);
            assert!(a.thickness < 4. && b.thickness < 4.);
        } else {
            assert!(short::pairs(&page).is_empty());
        }
    }
}
