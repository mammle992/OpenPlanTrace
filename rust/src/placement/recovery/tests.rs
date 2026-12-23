use super::*;
use crate::finish_visibility::{FinishVisibility, VisibilityStatus, VisiblePanel};

fn drawing(scale: f64) -> PageScan {
    let (mut page, _) = crate::placement::painted_junctions::tests::fixture(0., 1., false);
    page.walls.clear();
    page.placement_decisions = Some(vec![]);
    page.primitives.clear();
    page.semantics.routing.clear();
    page.pdf_input = Some(
        serde_json::from_value(serde_json::json!({
            "route":"vector", "vectorPrimitiveCount":12, "sourceImageIds":[],
            "imageCoverage":0., "renderWidth":1000, "renderHeight":1000,
            "threshold":128, "rasterSourceIds":[], "bands":[]
        }))
        .unwrap(),
    );
    let mut cells = vec![];
    let mut rect = |x, y, u, v| {
        let pt = |a: f64, b: f64| Point::new(a * scale, b * scale);
        cells.push(VisiblePanel {
            source_ids: vec![format!("pdf:p1:path:{}:subpath:1", cells.len() + 1)],
            corners: [pt(x, y), pt(u, y), pt(u, v), pt(x, v)],
        });
    };
    rect(0., 0., 160., 6.);
    rect(0., 114., 160., 120.);
    rect(0., 6., 6., 114.);
    rect(154., 6., 160., 114.);
    rect(6., 30., 60., 32.);
    rect(80., 90., 154., 92.);
    rect(30., 6., 32., 30.);
    rect(120., 92., 122., 114.);
    // Four long strokes in a separate logo match the gauge ratio and
    // have real corners, but have no physical joint with the plan.
    rect(220., 0., 240., 0.6);
    rect(220., 19.4, 240., 20.);
    rect(220., 0.6, 220.6, 19.4);
    rect(239.4, 0.6, 240., 19.4);
    page.finish_visibility = Some(FinishVisibility {
        status: VisibilityStatus::Available,
        visible_panels: cells,
        ..FinishVisibility::unavailable()
    });
    page
}

#[test]
fn detached_graphic_does_not_borrow_the_plans_wall_gauge() {
    for scale in [0.1, 1., 3.25] {
        let page = drawing(scale);
        let rows = derive(&page);
        assert_eq!(rows.len(), 8);
        assert!(
            rows.iter()
                .all(|(w, _)| w.start.x.max(w.end.x) <= 160. * scale)
        );
    }
}

#[test]
fn only_empty_pages_recover_and_replay_requires_exact_sections() {
    let mut page = drawing(1.);
    assert!(rewind(&mut Cow::Borrowed(&page), false).is_ok());
    assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
    append(&mut page).unwrap();
    assert_eq!(page.walls.len(), 8);
    append(&mut page).unwrap();
    assert_eq!(page.walls.len(), 8);
    assert!(rewind(&mut Cow::Borrowed(&page), false).is_err());
    assert!(rewind(&mut Cow::Borrowed(&page), true).is_ok());
    page.walls[0].thickness += 0.01;
    assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
}

#[test]
fn a_first_tiled_junction_retains_disjoint_fallback_and_blocks_duplicates() {
    let mut page = drawing(1.);
    let baseline = derive(&page);
    let mut junction = baseline[..3].to_vec();
    let at = Point::new(300., 300.);
    for (i, (w, _)) in junction.iter_mut().enumerate() {
        w.id = format!("junction-arm-{i}");
        w.start = w.start + at;
        w.end = w.end + at;
    }
    axis_resolution::record(&mut page, junction, WallReason::SourceBoundedWallSection).unwrap();
    assert!(derive(&page).is_empty());
    let v = page.finish_visibility.as_mut().unwrap();
    v.visible_junction_tiles = v.visible_panels[..3].to_vec();
    assert!(derive_version(&page, 85).is_empty());
    assert_eq!(derive(&page), baseline);
    let mut replay = page.clone();
    append(&mut replay).unwrap();
    assert!(rewind(&mut Cow::Borrowed(&replay), true).is_ok());
    // Overlap one old body exactly. The other seven still qualify.
    page.walls[0].start = baseline[0].0.start;
    page.walls[0].end = baseline[0].0.end;
    let reduced = derive(&page);
    assert_eq!(reduced.len(), baseline.len() - 1);
    assert!(
        !reduced
            .iter()
            .any(|(w, _)| w.start == baseline[0].0.start && w.end == baseline[0].0.end)
    );
}

#[test]
fn masks_cannot_turn_two_facings_into_independent_walls() {
    let mut page = drawing(1.);
    let inventory = &mut page.finish_visibility.as_mut().unwrap().visible_panels;
    let mut outer = inventory[4].clone();
    outer.source_ids = vec!["pdf:p1:path:13:subpath:1".into()];
    for p in &mut outer.corners {
        p.y += 3.15;
    }
    inventory.push(outer);
    // Two 2-unit faces separated by a 1.15-unit invisible core.
    let rows = derive(&page);
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|(w, _)| !(30.0..=35.).contains(&w.start.y)));
}

#[test]
fn a_skew_divider_needs_both_fills_faces_and_transverse_supports() {
    use crate::model::{BodyEvidence, Primitive};
    for angle in [0.36_f64, 1.93, 3.5, 5.07] {
        let mut p = drawing(1.);
        let axis = Point::new(angle.cos(), angle.sin());
        let normal = Point::new(-axis.y, axis.x);
        let start = Point::new(250., 250.);
        let end = start + axis * 120.;
        let ids: Vec<_> = (1..=4)
            .map(|i| format!("pdf:p1:path:{i}:subpath:1"))
            .collect();
        let wall = Wall {
            id: "divider".into(),
            start,
            end,
            page: 1,
            thickness: 4.,
            curve: None,
            body: BodyEvidence::FilledBody,
            source_ids: ids.clone(),
            requires_review: true,
        };
        let [a, b, c, d] = corners(start, end, 4.);
        let shapes = [
            Shape::Polyline {
                points: vec![a, b, c, d, a],
                filled: true,
                closed: true,
            },
            Shape::Polyline {
                points: vec![a, d, c, b, a],
                filled: true,
                closed: true,
            },
            Shape::Line { start: a, end: b },
            Shape::Line { start: c, end: d },
        ];
        p.primitives = shapes
            .into_iter()
            .zip(ids)
            .map(|(shape, id)| Primitive {
                shape,
                id,
                layer: None,
                layer_category_override: None,
                stroke_width: None,
            })
            .collect();
        for (i, t) in [start - axis * 2., end + axis * 2.].into_iter().enumerate() {
            p.walls.push(Wall {
                id: format!("host-{i}"),
                start: t - normal * 25.,
                end: t + normal * 25.,
                source_ids: vec![format!("host-stock-{i}")],
                ..wall.clone()
            });
        }
        assert!(divider::proof(&p, &wall).is_some());
        p.walls[1].start = p.walls[1].start + axis * 2.;
        assert!(divider::proof(&p, &wall).is_none());
        p.walls[1].start = p.walls[1].start - axis * 2.;
        for i in 0..4 {
            let primitive = p.primitives.remove(i);
            assert!(divider::proof(&p, &wall).is_none());
            p.primitives.insert(i, primitive);
        }
    }
}
