use super::*;
use crate::finish_visibility::{FinishVisibility, VisibilityStatus};

fn example(vertical: bool, length: f64, scale: f64) -> PageScan {
    // A confirmed perpendicular leg and its host with a split face.
    let (mut p, decisions) = crate::placement::painted_junctions::tests::fixture(0., scale, false);
    p.placement_decisions = Some(decisions);
    p.pdf_input = Some(serde_json::from_value(serde_json::json!({
        "analysisRevision":2,"route":"vector","vectorPrimitiveCount":24,"sourceImageIds":[],
        "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
    })).unwrap());
    let at = |x, y| Point::new(1000., 1000.) + orient(Point::new(x, y), vertical) * scale;
    let line = |x, y, u, v| Shape::Line {
        start: at(u, v),
        end: at(x, y),
    };
    let fill = |x, y, u, v| Shape::Polyline {
        points: vec![at(x, y), at(u, y), at(u, v), at(x, v)],
        closed: true,
        filled: true,
    };
    let mut shapes = vec![
        ("template left", fill(-5., 5., -4., 100.)),
        ("template core", fill(-4., 5., 4., 100.)),
        ("template right", fill(4., 5., 5., 100.)),
        ("template west", line(-5., 5., -5., 100.)),
        ("template east", line(5., 5., 5., 100.)),
        ("first skin", fill(-length, -5., length, -4.)),
        ("core left", fill(-length, -4., -4., 4.)),
        ("core middle", fill(-4., -4., 4., 4.)),
        ("core right", fill(4., -4., length, 4.)),
        ("second skin", fill(-length, 4., -4., 5.)),
        ("continuous", line(-length, -5., length, -5.)),
        ("split left", line(-length, 5., -5., 5.)),
        ("split right", line(5., 5., length, 5.)),
        ("cross core", fill(-4., 4., 4., 5.)),
        ("second skin far", fill(4., 4., length, 5.)),
    ];
    for x in [-length, length] {
        for (a, b) in [(-5., -4.), (-4., 4.), (4., 5.)] {
            shapes.push(("cap", line(x, a, x, b)));
        }
    }
    p.primitives = shapes
        .into_iter()
        .enumerate()
        .map(|(i, (name, shape))| Primitive {
            id: format!("{name}:{i}"),
            layer: Some("Masonry".into()),
            layer_category_override: None,
            shape,
            stroke_width: matches!(i, 3 | 4 | 15..).then_some(scale * 2.5),
        })
        .collect();
    let mut visibility = FinishVisibility::unavailable();
    visibility.status = VisibilityStatus::Available;
    visibility.composite_paint_ids = p
        .primitives
        .iter()
        .filter(|p| matches!(p.shape, Shape::Polyline { .. }))
        .map(|p| p.id.clone())
        .collect();
    visibility.composite_paint_ids.sort_unstable();
    p.finish_visibility = Some(visibility);
    p.walls[0].source_ids = vec![p.primitives[1].id.clone()];
    p.walls[0].start = at(0., 5.);
    p.walls[0].end = at(0., 100.);
    p.walls[0].thickness = scale * 8.;
    if length > 30. {
        let mut w = p.walls[0].clone();
        w.id = "additional core".into();
        w.source_ids = vec![p.primitives[6].id.clone()];
        w.start = at(-length, 0.);
        w.end = at(-4., 0.);
        let decisions = p.placement_decisions.as_mut().unwrap();
        let mut d = decisions[0].clone();
        d.wall_id = w.id.clone();
        decisions.push(d);
        p.walls.push(w);
    }
    p
}

fn extensions(page: &PageScan) -> Vec<Addition> {
    derive(page)
        .into_iter()
        .filter(|(w, _)| w.id.starts_with("composite-stock:extension:"))
        .collect()
}

#[test]
fn exact_tee_with_two_jambs_replays_and_scales() {
    for (vertical, length, scale) in [(false, 80., 1.), (true, 15., 0.25), (true, 80., 2.)] {
        let mut p = example(vertical, length, scale);
        let extra = extensions(&p);
        assert_eq!(extra.len(), 1);
        let (w, proof) = &extra[0];
        assert_eq!(w.thickness, 10. * scale);
        assert_eq!(w.start.distance(w.end), 2. * length * scale);
        assert_eq!(w.source_ids.len(), 10);
        assert!(proof.contains(&p.primitives[3].id));
        assert!(proof.contains(&p.primitives[4].id));
        assert_eq!(select(&p, false).unwrap().len(), 1);
        let mut old = p.clone();
        previous(&mut old).unwrap();
        rewind(&mut Cow::Borrowed(&old), 67).unwrap();
        append(&mut p).unwrap();
        rewind(&mut Cow::Borrowed(&p), 68).unwrap();
        assert!(rewind(&mut Cow::Borrowed(&p), 67).is_err());
        p.walls.last_mut().unwrap().end.x += 1.;
        assert!(rewind(&mut Cow::Borrowed(&p), 68).is_err());
    }
}

#[test]
fn any_missing_material_furniture_or_threshold_vetoes_the_run() {
    let p = example(false, 80., 1.);
    for i in 0..p.primitives.len() {
        let mut copy = p.clone();
        copy.primitives.remove(i);
        assert!(extensions(&copy).is_empty(), "omitted {i}");
    }
    for x in [-4.5, -3.5] {
        let mut copy = p.clone();
        if let Shape::Polyline { points, .. } = &mut copy.primitives[6].shape {
            points[1].x = 1000. + x;
            points[2].x = 1000. + x;
        }
        assert!(extensions(&copy).is_empty(), "split {x}");
    }
    let mut copy = p.clone();
    copy.primitives[11].layer = Some("Cabinet".into());
    assert!(extensions(&copy).is_empty());
    let mut copy = p.clone();
    copy.primitives[10].stroke_width = Some(0.5);
    assert!(extensions(&copy).is_empty());
    let mut copy = p.clone();
    let masked = copy.primitives[6].id.clone();
    copy.finish_visibility
        .as_mut()
        .unwrap()
        .composite_paint_ids
        .retain(|id| id != &masked);
    assert!(extensions(&copy).is_empty());
    for kind in [OpeningKind::Door, OpeningKind::Window] {
        let mut copy = p.clone();
        let mut aperture = crate::openings::physical_jambs::tests::fixture().2;
        aperture.kind = kind;
        aperture.start = Point::new(1020., 1000.);
        aperture.end = Point::new(1040., 1000.);
        copy.openings.push(aperture);
        assert!(extensions(&copy).is_empty());
    }
}

#[test]
fn mitre_requires_both_rails_turning_together() {
    let r = Rail {
        id: "rail",
        layer: Some("partitions"),
        vertical: false,
        start: 0.,
        end: 100.,
        at: 0.,
        pen: 0.,
    };
    let inside = Rail {
        at: 10.,
        start: 10.,
        ..r
    };
    let outer = Rail {
        id: "outer",
        vertical: true,
        ..r
    };
    let inner = Rail {
        id: "inner",
        vertical: true,
        ..inside
    };
    assert_eq!(
        turn(r, inside, true, &[outer, inner], 0.02),
        Some(["outer", "inner"])
    );
    assert!(turn(r, inside, true, &[outer], 0.02).is_none());
    let reverse = Rail {
        start: -100.,
        end: 10.,
        ..inner
    };
    assert!(turn(r, inside, true, &[outer, reverse], 0.02).is_none());
}

fn double_core() -> PageScan {
    let mut p = example(false, 80., 1.);
    let at = |x, y| Point::new(1400. + x, 1000. + y);
    let line = |x, y, u, v| Shape::Line {
        start: at(x, y),
        end: at(u, v),
    };
    let paint = |x, y, u, v| Shape::Polyline {
        points: vec![at(x, y), at(u, y), at(u, v), at(x, v)],
        closed: true,
        filled: true,
    };
    let mut extra = vec![
        paint(-80., -5., 80., -4.),
        paint(-80., -4., 80., 4.),
        paint(-80., 4., -8., 5.),
        paint(-8., 4., 0., 5.),
        paint(0., 4., 8., 5.),
        paint(8., 4., 80., 5.),
        line(-80., -5., 80., -5.),
        line(-80., 5., -10., 5.),
        line(10., 5., 80., 5.),
    ];
    for x in [-80., 80.] {
        for (a, b) in [(-5., -4.), (-4., 4.), (4., 5.)] {
            extra.push(line(x, a, x, b));
        }
    }
    extra.extend([
        line(-10., 5., -10., 160.),
        line(10., 5., 10., 160.),
        paint(-10., 5., -8., 160.),
        paint(-8., 5., 0., 160.),
        paint(0., 5., 8., 160.),
        paint(8., 5., 10., 160.),
        paint(-8., 160., 0., 164.),
        paint(0., 160., 8., 164.),
        line(-80., 160., -10., 160.),
        line(10., 160., 80., 160.),
    ]);
    for (i, shape) in extra.into_iter().enumerate() {
        let id = format!("paired:{i}");
        if matches!(shape, Shape::Polyline { .. }) {
            p.finish_visibility
                .as_mut()
                .unwrap()
                .composite_paint_ids
                .push(id.clone());
        }
        p.primitives.push(Primitive {
            id,
            layer: Some(if i < 15 { "Masonry" } else { "Bearing" }.into()),
            layer_category_override: None,
            shape,
            stroke_width: (6..15).contains(&i).then_some(2.5),
        });
    }
    p.finish_visibility
        .as_mut()
        .unwrap()
        .composite_paint_ids
        .sort_unstable();
    for (i, x, y, u, v) in [
        (1, -80., 0., 80., 0.),
        (18, -4., 5., -4., 160.),
        (19, 4., 5., 4., 160.),
    ] {
        let mut w = p.walls[0].clone();
        w.id = format!("paired-core:{i}");
        w.start = at(x, y);
        w.end = at(u, v);
        w.source_ids = vec![format!("paired:{i}")];
        let decisions = p.placement_decisions.as_mut().unwrap();
        let mut d = decisions[0].clone();
        d.wall_id = w.id.clone();
        decisions.push(d);
        p.walls.push(w);
    }
    p
}

#[test]
fn both_cores_have_to_continue_at_both_ends_or_the_pair_is_withheld() {
    let page = double_core();
    let pair = |p: &PageScan| {
        extensions(p)
            .into_iter()
            .filter(|(w, _)| w.start.x > 1250.)
            .collect::<Vec<_>>()
    };
    let new = pair(&page);
    assert_eq!(new.len(), 2);
    assert_eq!(new[1].0.start, Point::new(1400., 1005.));
    assert_eq!(new[1].0.end, Point::new(1400., 1160.));
    assert_eq!(new[1].0.thickness, 20.);
    assert_eq!(new[1].1.len(), 8);
    let mut copy = page.clone();
    let mut cabinet = copy
        .primitives
        .iter()
        .find(|q| q.id == "paired:15")
        .unwrap()
        .clone();
    cabinet.layer = Some("Built-in".into());
    cabinet.id = "built-in return".into();
    copy.primitives.insert(0, cabinet);
    let guarded = pair(&copy);
    assert_eq!(guarded.len(), 2);
    for ((w, proof), (original, original_proof)) in guarded.iter().zip(&new) {
        assert_eq!(w.source_ids, original.source_ids);
        assert_eq!(proof, original_proof);
    }
    copy.primitives.retain(|r| r.id != "paired:15");
    assert!(pair(&copy).is_empty());
    let mut competing = page.clone();
    for i in [18, 19] {
        let mut q = page
            .primitives
            .iter()
            .find(|r| r.id == format!("paired:{i}"))
            .unwrap()
            .clone();
        q.layer = Some("Secondary".into());
        q.id = format!("alternative:{i}");
        let mut w = page.walls[0].clone();
        w.id = q.id.clone();
        w.source_ids = vec![q.id.clone()];
        let d = competing.placement_decisions.as_mut().unwrap();
        let mut review = d[0].clone();
        review.wall_id = w.id.clone();
        d.push(review);
        competing.walls.push(w);
        competing
            .finish_visibility
            .as_mut()
            .unwrap()
            .composite_paint_ids
            .push(q.id.clone());
        competing.primitives.push(q);
    }
    competing
        .finish_visibility
        .as_mut()
        .unwrap()
        .composite_paint_ids
        .sort_unstable();
    assert!(pair(&competing).is_empty());
    for i in 0..25 {
        let mut p = page.clone();
        p.primitives.retain(|r| r.id != format!("paired:{i}"));
        assert!(pair(&p).is_empty(), "missing receipt {i}");
    }
    let mut p = page.clone();
    p.walls.pop();
    p.placement_decisions.as_mut().unwrap().pop();
    assert!(pair(&p).is_empty());
    let mut p = page;
    let mut door = crate::openings::physical_jambs::tests::fixture().2;
    door.start = Point::new(1400., 1050.);
    door.end = Point::new(1400., 1080.);
    p.openings.push(door);
    assert!(pair(&p).is_empty());
}
