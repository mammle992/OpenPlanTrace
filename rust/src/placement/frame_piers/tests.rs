use super::*;
use crate::{
    finish_visibility::FinishVisibility,
    model::{Opening, OpeningKind},
};

fn select(page: &PageScan) -> Option<Vec<Row>> {
    super::select(page, false)
}

fn fixture(vertical: bool, scale: f64) -> PageScan {
    let (mut page, _) = super::super::painted_junctions::tests::fixture(0., 1., false);
    page.rooms.clear();
    page.objects.clear();
    page.openings.clear();
    page.primitives.clear();
    let mut source = FinishVisibility::unavailable();
    source.status = VisibilityStatus::Available;
    page.finish_visibility = Some(source);
    let pos = |x, y| orient(Point::new(x * scale, y * scale), vertical);
    let id = |i| format!("pdf:p1:path:{i}:subpath:1");
    let mark = |i, kind: &str, shape| Primitive {
        id: id(i),
        layer: Some(format!("Sheet|A-{kind}")),
        shape,
        stroke_width: Some(if kind == "Stud" {
            0.24 * scale
        } else {
            1.08 * scale
        }),
        layer_category_override: None,
    };
    let line = |i, kind: &str, x, y, z, w| {
        mark(
            i,
            kind,
            Shape::Line {
                start: pos(x, y),
                end: pos(z, w),
            },
        )
    };
    page.primitives.extend([
        line(1, "Wall", 0., 0., 150., 0.),
        line(2, "Wall", 150., 10., 0., 10.),
        line(3, "Stud", 65., 1.5, 75., 1.5),
        line(4, "Stud", 75., 8.5, 65., 8.5),
    ]);
    let host = Wall {
        id: "host".into(),
        page: 1,
        start: pos(0., 5.),
        end: pos(150., 5.),
        thickness: 10. * scale,
        body: BodyEvidence::ParallelFaces,
        curve: None,
        source_ids: vec![id(1), id(2)],
        requires_review: true,
    };
    page.placement_decisions = Some(vec![WallDecision {
        wall_id: host.id.clone(),
        status: WallStatus::Review,
        reason: WallReason::OverlappingWallAxes,
        component_id: "host".into(),
        component_wall_count: 1,
        junction_node_ids: vec![],
        support_wall_ids: vec![],
        support_source_ids: vec![],
        opening_ids: vec![],
        room_ids: vec![],
        placement_extent: None,
    }]);
    for (base, l, r) in [(10, 25., 65.), (20, 75., 115.)] {
        for (i, y) in [2.5, 4., 6., 7.5].into_iter().enumerate() {
            page.primitives
                .push(line(base + i, "Window", l + 3., y, r - 3., y));
        }
        for (i, (x, y)) in [(l, l + 3.), (r, r - 3.)].into_iter().enumerate() {
            page.primitives.push(mark(
                base + 4 + i,
                "Window",
                Shape::Polyline {
                    closed: false,
                    filled: false,
                    points: vec![
                        pos(x, 2.5),
                        pos(y, 2.5),
                        pos(y, 7.5),
                        pos(x, 7.5),
                        pos(x, 2.5),
                    ],
                },
            ));
            page.primitives
                .push(line(base + 6 + i, "Stud", x, 1.5, x, 8.5));
        }
        page.openings.push(Opening {
            id: format!("win-{base}"),
            page: 1,
            kind: OpeningKind::Window,
            evidence: OpeningEvidence::ExplicitWindowFrame,
            start: pos(l, 5.),
            end: pos(r, 5.),
            operation: "Unknown".into(),
            host_wall_id: host.id.clone(),
            host_wall_ids: vec![host.id.clone()],
            source_ids: (base..base + 8).map(id).collect(),
            physical_jambs: None,
            hinge: None,
            swing_observations: vec![],
            requires_review: true,
        });
    }
    page.walls = vec![host];
    page.pdf_input=Some(serde_json::from_value(serde_json::json!({
        "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),"sourceImageIds":[],
        "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
    })).unwrap());
    page
}

#[test]
fn only_the_closed_bay_is_material_and_replay_is_strict() {
    for (v, k) in [(false, 1.), (true, 0.25), (true, 4.)] {
        let mut p = fixture(v, k);
        let openings = p.openings.clone();
        assert!(rewind(&mut Cow::Borrowed(&p), true, false).is_err());
        append(&mut p, false).unwrap();
        assert_eq!(p.walls.len(), 2);
        assert_eq!(p.openings, openings);
        assert_eq!(p.walls[1].start, orient(Point::new(65. * k, 5. * k), v));
        assert_eq!(p.walls[1].end, orient(Point::new(75. * k, 5. * k), v));
        assert!(rewind(&mut Cow::Borrowed(&p), false, false).is_err());
        assert!(rewind(&mut Cow::Borrowed(&p), true, false).is_ok());
        p.walls[1].end.x += 0.1;
        assert!(rewind(&mut Cow::Borrowed(&p), true, false).is_err());
    }
}

fn blocked(page: &PageScan) -> bool {
    select(page).is_none_or(|v| v.is_empty())
}

#[test]
fn all_four_faces_and_both_frames_must_be_verifiable() {
    let p = fixture(false, 1.);
    for i in 0..p.primitives.len() {
        let mut partial = p.clone();
        partial.primitives.remove(i);
        assert!(blocked(&partial), "absent source {i}");
    }
    let mut faded = p.clone();
    faded.primitives[2].stroke_width = None;
    assert!(blocked(&faded));
    let mut other = p.clone();
    other.primitives[2].layer = Some("Other|A-Stud".into());
    assert!(blocked(&other));
    let mut adjacent = p.clone();
    adjacent.openings[1].start.x += 0.01;
    assert!(blocked(&adjacent));
}

#[test]
fn keepout_for_physical_overlap_hidden_material_and_portals() {
    let mut p = fixture(false, 1.);
    for shape in [
        Shape::Line {
            start: Point::new(70., -2.),
            end: Point::new(70., 12.),
        },
        Shape::Image {
            min: Point::new(69., -2.),
            max: Point::new(80., 11.),
        },
    ] {
        p.primitives.push(Primitive {
            id: "blocker".into(),
            layer: Some("Doors".into()),
            stroke_width: None,
            layer_category_override: None,
            shape,
        });
        assert!(blocked(&p));
        p.primitives.pop();
    }
    p.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Ready;
    assert!(blocked(&p));
}

#[test]
fn a_single_window_end_requires_a_paired_turn() {
    let mut p = fixture(false, 1.);
    let add = |i, kind: &str, x, y, z, w| Primitive {
        id: format!("pdf:p1:path:{i}:subpath:1"),
        layer: Some(format!("Sheet|A-{kind}")),
        shape: Shape::Line {
            start: Point::new(x, y),
            end: Point::new(z, w),
        },
        stroke_width: Some(if kind == "Stud" { 0.24 } else { 1.08 }),
        layer_category_override: None,
    };
    p.primitives.extend([
        add(31, "Stud", -1.5, 1.5, 25., 1.5),
        add(32, "Stud", -8.5, 8.5, 25., 8.5),
        add(33, "Wall", 0., 0., 0., -24.),
    ]);
    assert_eq!(select(&p).unwrap().len(), 1);
    p.primitives.push(add(34, "Stud", -1.5, 1.5, -1.5, -24.));
    let out = select(&p).unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].0.start, Point::new(0., 5.));
    assert_eq!(out[0].0.end, Point::new(25., 5.));

    // One stud pen overruns its cap behind the glazing. Exact cap and
    // independent corner evidence must still bound the whole solid.
    let pen = p.primitives.len() - 4;
    p.primitives[pen] = add(31, "Stud", -1.5, 1.5, 31., 1.5);
    assert_eq!(select(&p).unwrap(), out);
    let mut both = p.clone();
    both.primitives[pen + 1] = add(32, "Stud", -8.5, 8.5, 30., 8.5);
    assert_eq!(select(&both).unwrap().len(), 1);
    let mut masked = p.clone();
    masked.primitives[8].stroke_width = None;
    assert_eq!(select(&masked).unwrap().len(), 1);
    p.primitives[pen] = add(31, "Stud", -1.5, 1.5, 36., 1.5);
    assert_eq!(select(&p).unwrap().len(), 1);
    p.primitives[pen] = add(31, "Stud", -1.5, 1.5, 25., 1.5);
    check_leader(p, out);
}

fn check_leader(mut p: PageScan, clear: Vec<Row>) {
    let note = |n, points: Vec<(f64, f64)>, filled| Primitive {
        id: format!("pdf:p1:path:{n}:subpath:1"),
        layer: Some("Sheet|A-Notes".into()),
        shape: Shape::Polyline {
            points: points.into_iter().map(|(x, y)| Point::new(x, y)).collect(),
            filled,
            closed: filled,
        },
        stroke_width: (!filled).then_some(0.9),
        layer_category_override: None,
    };
    let both = |p: &PageScan| select(p).unwrap().len() == 2;
    p.primitives
        .push(note(41, vec![(10., -13.), (12.5, 3.), (15., -13.)], true));
    assert!(!both(&p));
    p.primitives
        .push(note(42, vec![(12.5, -13.), (7., -51.), (25., -51.)], false));
    assert!(!both(&p));
    let shaft = note(42, vec![(12.5, -13.), (12.5, -51.), (25., -51.)], false);
    *p.primitives.last_mut().unwrap() = shaft.clone();
    let measured = select(&p).unwrap();
    assert_eq!(measured.len(), 2);
    assert_eq!(measured[0].0, clear[0].0);
    assert_eq!(measured[0].1.len(), clear[0].1.len() + 2);
    let mut split = p.clone();
    *split.primitives.last_mut().unwrap() = note(
        42,
        vec![(12.5, -13.), (12.5, -31.), (18., -31.), (25., -31.)],
        false,
    );
    assert!(!both(&split));
    assert_eq!(super::select(&split, true).unwrap().len(), 2);
    *split.primitives.last_mut().unwrap() = note(
        42,
        vec![(12.5, -13.), (12.5, -31.), (18., -31.), (25., -28.)],
        false,
    );
    assert_eq!(super::select(&split, true).unwrap().len(), 1);
    split.primitives.pop();
    split.primitives.pop();
    let mut tick = note(
        44,
        vec![(11.93, 1.43), (12.07, 1.43), (12.07, 1.57), (11.93, 1.57)],
        true,
    );
    tick.layer = Some("Sheet|A-Dimensions".into());
    let mut line = tick.clone();
    line.id = "pdf:p1:path:45:subpath:1".into();
    line.shape = Shape::Line {
        start: Point::new(20., 9.5),
        end: Point::new(20., -72.),
    };
    split.primitives.push(tick);
    assert_eq!(super::select(&split, true).unwrap().len(), 1);
    split.primitives.push(line);
    assert_eq!(super::select(&split, true).unwrap().len(), 2);
    let mut hidden = p.clone();
    hidden.primitives[1].stroke_width = None;
    assert!(!both(&hidden));
    p.primitives.push(Primitive {
        id: "pdf:p1:path:43:subpath:1".into(),
        ..shaft
    });
    assert!(!both(&p));
}

#[test]
fn stop_at_a_fine_glazing_tip_but_never_trim_around_a_real_crossing() {
    let mut p = fixture(false, 1.);
    let tip = |end| Primitive {
        id: "seal".into(),
        layer: Some("Sheet|A-Window".into()),
        stroke_width: None,
        layer_category_override: None,
        shape: Shape::Polyline {
            points: vec![
                Point::new(64.95, 4.),
                Point::new(end, 4.),
                Point::new(65., 4.05),
            ],
            filled: true,
            closed: true,
        },
    };
    p.primitives.push(tip(65.06));
    let placed = select(&p).unwrap();
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].0.start.x, 65.06);
    *p.primitives.last_mut().unwrap() = tip(65.2);
    assert!(blocked(&p));
}

#[test]
fn interval_receipts_are_required_for_each_masked_pen_and_replay() {
    for (vertical, scale) in [(true, 0.5), (false, 3.)] {
        let mut page = fixture(vertical, scale);
        let expected = select(&page).unwrap();
        for i in [2, 3] {
            let p = &mut page.primitives[i];
            let Shape::Line { start, end } = p.shape else {
                unreachable!()
            };
            let width = p.stroke_width.take().unwrap();
            page.finish_visibility.as_mut().unwrap().local_pens.push(
                crate::input::local_pen::Evidence {
                    pen: crate::finish_visibility::VisibleStroke {
                        source_id: p.id.clone(),
                        start,
                        end,
                        width,
                    },
                    marks: vec![[2. * scale, 2.6 * scale]],
                },
            );
        }
        assert!(blocked(&page));
        assert_eq!(super::select(&page, true).unwrap(), expected);
        let mut partial = page.clone();
        partial.finish_visibility.as_mut().unwrap().local_pens[0]
            .pen
            .end
            .x -= 0.01;
        assert!(super::select(&partial, true).unwrap().is_empty());
        let mut obscured = page.clone();
        obscured.finish_visibility.as_mut().unwrap().local_pens[0].marks =
            vec![[1. * scale, 4. * scale]];
        assert!(super::select(&obscured, true).unwrap().is_empty());
        append(&mut page, true).unwrap();
        assert!(rewind(&mut Cow::Borrowed(&page), true, true).is_ok());
        assert!(rewind(&mut Cow::Borrowed(&page), true, false).is_err());
        page.finish_visibility.as_mut().unwrap().local_pens.clear();
        assert!(rewind(&mut Cow::Borrowed(&page), true, true).is_err());
    }
}

#[test]
fn identical_overprints_are_one_solid_and_competing_parallel_faces_are_not_evidence() {
    let mut page = fixture(false, 1.);
    let mut copy = page.primitives[0].clone();
    copy.id = "pdf:p1:path:42:subpath:1".into();
    page.walls[0].source_ids.push(copy.id.clone());
    page.primitives.push(copy.clone());
    assert!(blocked(&page));
    let rows = super::select(&page, true).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].1.contains(&copy.id));
    let Shape::Line { start, end } = &mut page.primitives.last_mut().unwrap().shape else {
        unreachable!()
    };
    start.y += 0.05;
    end.y += 0.05;
    assert!(super::select(&page, true).unwrap().is_empty());
}

#[test]
fn padding_alone_can_touch_a_shared_exact_cap_but_never_the_leaf() {
    let page = fixture(false, 1.);
    let (wall, _) = &select(&page).unwrap()[0];
    let mut door = page.openings[0].clone();
    door.kind = OpeningKind::Door;
    door.evidence = OpeningEvidence::CappedLayeredSwing;
    let cap = Primitive {
        id: "pdf:p1:path:41:subpath:1".into(),
        layer: Some("Sheet|A-Wall".into()),
        shape: Shape::Line {
            start: Point::new(65., 0.),
            end: Point::new(65., 10.),
        },
        stroke_width: Some(1.08),
        layer_category_override: None,
    };
    door.source_ids.push(cap.id.clone());
    let proof = [cap.id.clone()];
    let index = HashMap::from([(cap.id.as_str(), &cap)]);
    door.swing_observations
        .push(crate::model::SwingObservation {
            arc_source_id: "arc".into(),
            segment_source_ids: vec![],
            hinge: Point::new(25., 9.5),
            closed_tip: Point::new(64.999, 9.95),
            open_tip: Point::new(25., 49.5),
            leaf_tolerance: 4.,
            open_leaf_source_ids: vec![],
            closed_leaf_source_ids: vec![],
        });
    let accepted = |d: &Opening, ids: &[String]| {
        let obs = &d.swing_observations[0];
        let rect = corners(obs.hinge, obs.closed_tip, 2. * obs.leaf_tolerance);
        assert!(overlaps(
            corners(wall.start, wall.end, wall.thickness),
            rect,
            1e-8
        ));
        local::clear_at_cap(wall, ids, d, rect, &index)
    };
    assert!(accepted(&door, &proof));
    assert!(!accepted(&door, &[]));
    door.end.x += 0.001;
    assert!(!accepted(&door, &proof));
    door.end.x = 65.;
    door.swing_observations[0].closed_tip.x = 65.001;
    assert!(!accepted(&door, &proof));
}

#[test]
fn skewed_opening_is_always_preserved_even_when_both_faces_are_visible() {
    let p = fixture(false, 1.);
    let mut accepted = super::select(&p, true).unwrap();
    assert_eq!(accepted.len(), 1);
    let rect = corners(Point::new(25., 5.12), Point::new(65., 5.), 10.);
    let run = Run {
        l: 65.,
        r: 75.,
        t: 10.,
        y: 5.,
        vertical: false,
        ends: [None, None],
    };
    let obs = super::super::masked_junction_stock::Obstacle {
        host: None,
        outline: rect,
    };
    let wall = &mut accepted[0].0;
    assert!(overlaps(
        corners(wall.start, wall.end, wall.thickness),
        rect,
        1e-8
    ));
    run.clear_thresholds(wall, &[obs]);
    assert!(!overlaps(
        corners(wall.start, wall.end, wall.thickness),
        rect,
        1e-8
    ));
    assert!(wall.start.x > 65. && wall.start.x < 65.02);
}

#[test]
fn inset_end_requires_four_visible_pen_tips_at_one_transverse_station() {
    let mark = |id, stud, vertical, x, y, u, z| Rail {
        id,
        group: "Shell",
        stud,
        vertical,
        pen: Some(if stud { 0.24 } else { 1.08 }),
        a: Point::new(x, y),
        b: Point::new(u, z),
    };
    let run = Run {
        l: 0.,
        r: 42.,
        t: 10.,
        y: 5.,
        vertical: false,
        ends: [None, None],
    };
    let wall = [
        mark("a", false, false, 0., 0., 42., 0.),
        mark("b", false, false, 0., 10., 42., 10.),
    ];
    let stud = [
        mark("c", true, false, 0., 1.5, 42., 1.5),
        mark("d", true, false, 0., 8.5, 42., 8.5),
    ];
    let mut caps = [
        mark("j", false, true, 0.22, 42., 10., 42.),
        mark("k", true, true, 1.5, 42., 8.5, 42.),
    ];
    assert!(run.inset_cap(&caps, wall, stud, false).is_some());
    let mut hidden = stud;
    hidden[0].pen = None;
    assert!(run.inset_cap(&caps, wall, hidden, false).is_none());
    assert!(run.inset_cap(&caps[..1], wall, stud, false).is_none());
    caps[0].a.x = 0.31;
    assert!(run.inset_cap(&caps, wall, stud, false).is_none());
}

#[test]
fn paired_overrun_stops_at_measured_cap_with_no_filling_inside_the_casing() {
    let mut page = fixture(false, 1.);
    let mut add = |i, kind: &str, x, y, z, w| {
        page.primitives.push(Primitive {
            id: format!("pdf:p1:path:{i}:subpath:1"),
            layer: Some(format!("Sheet|A-{kind}")),
            shape: Shape::Line {
                start: Point::new(x, y),
                end: Point::new(z, w),
            },
            stroke_width: Some(if kind == "Stud" { 0.24 } else { 1.08 }),
            layer_category_override: None,
        });
    };
    add(31, "Stud", -1.5, 1.5, 26., 1.5);
    add(32, "Stud", -8.5, 8.5, 26., 8.5);
    add(33, "Wall", 0., 0., 0., -24.);
    add(34, "Stud", -1.5, 1.5, -1.5, -24.);
    let before = select(&page).unwrap();
    let after = super::select(&page, true).unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(after.len(), 2);
    assert_eq!(before[0], after[0]);
    assert_eq!(after[1].0.end, Point::new(25., 5.));
    let mut corrupt = page.clone();
    corrupt.primitives[8].stroke_width = None;
    assert_eq!(super::select(&corrupt, true).unwrap().len(), 1);
    for q in page.primitives.iter_mut().rev().skip(2).take(2) {
        let Shape::Line { end, .. } = &mut q.shape else {
            unreachable!()
        };
        end.x = 28.;
    }
    assert_eq!(super::select(&page, true).unwrap().len(), 1);
}
