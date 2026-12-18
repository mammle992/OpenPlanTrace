use super::*;
use crate::model::{OpeningEvidence, OpeningKind, Primitive};

fn line(id: &str, layer: &str, start: Point, end: Point) -> Primitive {
    Primitive {
        id: id.into(),
        layer: Some(layer.into()),
        layer_category_override: None,
        stroke_width: None,
        shape: Shape::Line { start, end },
    }
}

fn fixture() -> PageScan {
    let p = Point::new;
    let mut page = super::super::super::tests::fixture(&[
        ("outside", p(0., 30.), p(50., 30.)),
        ("inside", p(48., 2.), p(48., 26.)),
    ]);
    let wall = "Walls";
    let outer = "Exterior Walls";
    page.walls[1].source_ids = vec!["L".into(), "R".into()];
    page.walls[0].source_ids = vec!["edge".into()];
    let decisions = page.placement_decisions.as_mut().unwrap();
    decisions[0].reason = WallReason::SourceBoundedExteriorCore;
    decisions[0].support_source_ids = vec!["stock".into(), "liner".into()];
    decisions[1].reason = WallReason::SourceBoundedInsulatedPartition;
    page.primitives = vec![
        line("L", wall, p(46., 2.), p(46., 26.)),
        line("R", wall, p(50., 2.), p(50., 26.)),
        line("cap-left", wall, p(46., 26.), p(47., 26.)),
        line("cap-right", wall, p(50., 26.), p(47., 26.)),
        line("finish", outer, p(0., 26.), p(50., 26.)),
        line("rail", outer, p(0., 26.5), p(50., 26.5)),
        line("edge", outer, p(0., 28.), p(50., 28.)),
    ];
    for (name, y, h) in [("stock", 28., 4.), ("liner", 26.5, 1.5)] {
        page.material_tiles.push(MaterialTile {
            id: name.into(),
            layer: Some(outer.into()),
            origin: p(0., y),
            across: p(0., h),
            repeat: p(h, 0.),
            outline: [p(0., y), p(50., y), p(50., y + h), p(0., y + h)],
            strokes: vec![[p(0., 0.), p(0.5, 1.)], [p(0.5, 1.), p(1., 0.)]],
        });
    }
    page
}

fn project(page: &PageScan, active: bool) -> Value {
    let ready = page.walls.iter().map(|w| w.id.as_str()).collect();
    measured_with_returns(
        page,
        &ready,
        &[],
        &HashMap::new(),
        false,
        false,
        false,
        false,
        &[],
        active,
        false,
        false,
        false,
        false,
        false,
    )
}

#[test]
fn exact_outer_face_is_a_logical_tee_only_in_new_graphs() {
    let page = fixture();
    assert_eq!(project(&page, false)["edges"].as_array().unwrap().len(), 2);
    let packet = project(&page, true);
    let rows = packet["edges"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[3]["connectionKind"], "SourceBackedLiningContact");
    assert_eq!(rows[3]["materialWallIds"], json!(["inside", "outside"]));
    assert_eq!(rows[3]["contributesWallMaterial"], false);
    assert_eq!(rows[3]["sourceIds"].as_array().unwrap().len(), 9);
    assert_eq!(
        packet["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["degree"] == 3)
            .count(),
        1
    );
    let mut rotated = page.clone();
    let turn = |p: Point| Point::new(-p.y, p.x);
    for w in &mut rotated.walls {
        w.start = turn(w.start);
        w.end = turn(w.end);
    }
    for t in &mut rotated.material_tiles {
        t.outline = t.outline.map(turn);
        t.origin = turn(t.origin);
        t.across = turn(t.across);
        t.repeat = turn(t.repeat);
    }
    for s in &mut rotated.primitives {
        if let Shape::Line { start, end } = &mut s.shape {
            *start = turn(*start);
            *end = turn(*end);
        }
    }
    assert_eq!(project(&rotated, true)["edges"], packet["edges"]);
}

#[test]
fn broken_or_competing_layers_and_crossing_openings_withhold_the_join() {
    let page = fixture();
    let reject = |p: &PageScan| assert_eq!(project(p, true), project(p, false));
    for index in 0..page.primitives.len() {
        let mut p = page.clone();
        p.primitives[index].layer = Some("Furniture".into());
        reject(&p);
    }
    let mut p = page.clone();
    if let Shape::Line { end, .. } = &mut p.primitives[2].shape {
        end.x -= 0.00001;
    }
    reject(&p);
    let mut p = page.clone();
    p.walls[0].source_ids.clear();
    reject(&p);
    let mut p = page.clone();
    p.material_tiles[1].outline[1].x -= 0.00001;
    reject(&p);
    let mut p = page.clone();
    p.walls[0].end.x -= 0.00001;
    reject(&p);
    let mut p = page.clone();
    let mut other = p.walls[0].clone();
    other.id = "second".into();
    p.walls.push(other);
    let d = p.placement_decisions.as_mut().unwrap();
    let mut copy = d[0].clone();
    copy.wall_id = "second".into();
    d.push(copy);
    reject(&p);
    for kind in [OpeningKind::Door, OpeningKind::Window] {
        let mut p = page.clone();
        p.openings.push(Opening {
            id: "crossing".into(),
            page: 1,
            kind,
            operation: "fixed".into(),
            host_wall_id: "outside".into(),
            host_wall_ids: vec!["outside".into()],
            start: Point::new(40., 30.),
            end: Point::new(46.1, 30.),
            hinge: None,
            swing_observations: vec![],
            source_ids: vec![],
            evidence: OpeningEvidence::FiniteJambSwing,
            requires_review: true,
            physical_jambs: None,
        });
        reject(&p);
    }
}

#[test]
fn patterned_rail_needs_one_whole_repeat_from_the_measured_template() {
    let p = Point::new;
    let mut tile = fixture().material_tiles.pop().unwrap();
    let points = [
        p(0., 0.),
        p(0.1, 0.3),
        p(0.15, 0.6),
        p(0.5, 1.),
        p(0.76, 0.72),
        p(0.8, 0.4),
        p(1., 0.),
    ];
    tile.strokes = points.windows(2).map(|w| [w[0], w[1]]).collect();
    let mut lines: Vec<_> = tile
        .strokes
        .iter()
        .map(|pair| {
            let [a, b] = pair.map(|q| p(1.5 * (q.x - 0.5), 2. - 1.5 * q.y));
            Stroke {
                id: "hatch",
                layer: "Exterior Walls",
                a,
                b,
            }
        })
        .collect();
    let matches = |lines: &[Stroke]| expanded(lines, &tile, 0.5, 2., 2., &mut 20000).is_some();
    assert!(matches(&lines));
    lines.pop();
    assert!(!matches(&lines));
}
