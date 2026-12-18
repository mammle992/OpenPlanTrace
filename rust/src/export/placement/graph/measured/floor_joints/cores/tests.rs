use super::super::super::super::tests::fixture;
use super::*;
use crate::model::{Primitive, Shape};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn paint(page: &mut PageScan, id: &str, x: f64, y: f64, r: f64, b: f64) {
    page.placement_paint_ids
        .get_or_insert_default()
        .push(id.into());
    page.primitives.push(Primitive {
        id: id.into(),
        layer: Some("Walls".into()),
        layer_category_override: None,
        stroke_width: None,
        shape: Shape::Polyline {
            points: vec![p(x, y), p(r, y), p(r, b), p(x, b)],
            closed: true,
            filled: true,
        },
    });
}

fn project(page: &PageScan, active: bool) -> Value {
    let ready = page.walls.iter().map(|w| w.id.as_str()).collect();
    measured(
        page,
        &ready,
        &[],
        &HashMap::new(),
        false,
        true,
        true,
        active,
    )
}

#[test]
fn core_and_flank_need_complete_support_and_no_crossing_aperture() {
    let mut page = fixture(&[
        ("core", p(0., 8.), p(20., 8.)),
        ("flank", p(40., 8.), p(20.5, 8.)),
    ]);
    paint(&mut page, "src-core", 0., 6., 20., 10.);
    paint(&mut page, "src-flank", 20., 6., 40., 10.);
    let old = project(&page, false);
    assert_eq!(old["edges"].as_array().unwrap().len(), 2);
    let current = project(&page, true);
    assert_eq!(current["edges"].as_array().unwrap().len(), 3);
    assert_eq!(
        current["edges"][2]["sourceIds"],
        json!(["src-core", "src-flank"])
    );
    assert_eq!(current["edges"][2]["contributesWallMaterial"], false);
    let a = Arm {
        at: 0,
        wall: &page.walls[0],
        tip: p(20., 8.),
        dir: p(-1., 0.),
    };
    let b = Arm {
        at: 1,
        wall: &page.walls[1],
        tip: p(20.5, 8.),
        dir: p(1., 0.),
    };
    let cells: Vec<_> = page
        .primitives
        .iter()
        .map(|p| (p.id.as_str(), painted_rectangle(&p.shape).unwrap()))
        .collect();
    assert!(contact(&cells, &[], a, b).is_some());
    assert!(contact(&cells, &[[p(20.25, 7.), p(20.25, 9.)]], a, b).is_none());
    page.primitives[1].layer = Some("Furniture".into());
    assert_eq!(project(&page, true), old);
    page.primitives[1].layer = Some("Walls".into());
    if let Shape::Polyline { points, .. } = &mut page.primitives[1].shape {
        points[0].x += 0.0001;
        points[3].x += 0.0001;
    }
    assert_eq!(project(&page, true), old);
}

#[test]
fn complete_tee_adds_one_hub_in_any_wall_order() {
    let mut page = fixture(&[
        ("l", p(0., 8.), p(18., 8.)),
        ("r", p(40., 8.), p(22., 8.)),
        ("v", p(20., 10.), p(20., 40.)),
    ]);
    paint(&mut page, "src-l", 0., 6., 18., 10.);
    paint(&mut page, "src-r", 22., 6., 40., 10.);
    paint(&mut page, "src-v", 18., 10., 22., 40.);
    paint(&mut page, "patch", 18., 6., 22., 10.);
    for _ in 0..3 {
        page.walls.rotate_left(1);
        let projected = project(&page, true);
        let edges = projected["edges"].as_array().unwrap();
        assert_eq!(edges.len(), 6);
        for edge in &edges[3..] {
            assert_eq!(edge["connectionKind"], "SourceBackedPartitionT");
            assert_eq!(edge["endNodeId"], edges[3]["endNodeId"]);
            assert_eq!(edge["contributesWallMaterial"], false);
        }
    }
    page.placement_paint_ids.as_mut().unwrap().pop();
    assert_eq!(project(&page, true), project(&page, false));
}

#[test]
fn layered_tee_needs_core_evidence_for_the_entire_stem() {
    let mut page = fixture(&[
        ("l", p(0., 8.), p(18., 8.)),
        ("r", p(40., 8.), p(22., 8.)),
        ("v", p(20., 10.), p(20., 40.)),
    ]);
    paint(&mut page, "src-l", 0., 6., 18., 10.);
    paint(&mut page, "src-r", 22., 6., 40., 10.);
    paint(&mut page, "patch", 18., 6., 22., 10.);
    paint(&mut page, "left-layer", 18., 10., 20., 40.);
    paint(&mut page, "right-layer", 20., 10., 22., 40.);
    let d = &mut page.placement_decisions.as_mut().unwrap()[2];
    d.reason = crate::placement::WallReason::PaintedWallLayersBetweenFaces;
    d.support_source_ids = vec!["left-layer".into(), "right-layer".into()];
    let edges = |page: &PageScan, active| {
        let ready = page.walls.iter().map(|w| w.id.as_str()).collect();
        measured_with_returns(
            page,
            &ready,
            &[],
            &HashMap::new(),
            false,
            true,
            true,
            true,
            &[],
            active,
            false,
            false,
            false,
            false,
            false,
        )["edges"]
            .clone()
    };
    let old = edges(&page, false);
    assert_eq!(old.as_array().unwrap().len(), 4);
    assert_eq!(old[3]["connectionKind"], "SourceBackedLiningContact");
    let split = edges(&page, true);
    assert_eq!(split.as_array().unwrap().len(), 6);
    assert_eq!(split[3]["connectionKind"], "SourceBackedPartitionT");
    page.placement_paint_ids.as_mut().unwrap().pop();
    assert_eq!(edges(&page, true), old);
}

#[test]
fn through_contact_without_label_needs_both_sides_of_cut() {
    let mut page = fixture(&[
        ("host", p(0., 20.), p(60., 20.)),
        ("v", p(20., 22.), p(20., 40.)),
    ]);
    paint(&mut page, "src-host", 0., 18., 60., 22.);
    let old = project(&page, false);
    assert_eq!(project(&page, true), old);
    paint(&mut page, "src-v", 18., 22., 22., 40.);
    let projected = project(&page, true);
    let edges = projected["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 4);
    assert_eq!(edges[3]["sourceIds"], json!(["src-host", "src-v"]));
    assert_eq!(edges[3]["contributesWallMaterial"], false);
}

#[test]
fn remote_chamfer_does_not_prove_missing_stock() {
    let outline = [
        p(2., 0.),
        p(20., 0.),
        p(20., 2.),
        p(20., 4.),
        p(0., 4.),
        p(2., 0.),
    ];
    let stock = [p(2., 0.), p(20., 0.), p(20., 4.), p(2., 4.)];
    assert!(contains_stock(&outline, stock, 1e-12));
    let mut reversed = outline;
    reversed.reverse();
    assert!(contains_stock(&reversed, stock, 1e-12));
    let mut overrun = stock;
    overrun[0].x -= 0.0001;
    assert!(!contains_stock(&outline, overrun, 1e-12));
}
