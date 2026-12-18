use super::*;
use crate::finish_visibility::{FinishVisibility, VisibilityStatus};

// The first rectangle represents a previously measured, uninterrupted
// template. Only the second rectangle is eligible for this pass.
fn scene(shell: bool, vertical: bool, scale: f64) -> PageScan {
    let (mut page, mut decisions) =
        crate::placement::painted_junctions::tests::fixture(0., scale, false);
    page.pdf_input=Some(serde_json::from_value(serde_json::json!({
        "analysisRevision":2,"route":"vector","vectorPrimitiveCount":15,"sourceImageIds":[],
        "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
    })).unwrap());
    let at = |x, y| Point::new(1000., 1000.) + orient(Point::new(x, y), vertical) * scale;
    let line = |x, y, u, v| Shape::Line {
        start: at(u, v),
        end: at(x, y),
    };
    let fill = |x, y, u, v| Shape::Polyline {
        points: vec![at(x, y), at(u, y), at(u, v), at(x, v)],
        filled: true,
        closed: true,
    };
    let layers = if shell {
        vec![-5., -3., 1., 2., 5.]
    } else {
        vec![-5., -4., 4., 5.]
    };
    let pen = if shell { 1. } else { 2.5 };
    let end = if shell { 80. } else { 5. };
    let mut source: Vec<(Shape, Option<f64>)> = vec![
        (line(200., -5., 300., -5.), Some(pen)),
        (line(200., 5., 300., 5.), Some(pen)),
    ];
    for pair in layers.windows(2) {
        source.push((fill(200., pair[0], 300., pair[1]), None));
    }
    let n = source.len();
    for pair in layers.windows(2) {
        source.push((fill(0., pair[0], end, pair[1]), None));
        source.push((line(0., pair[0], 0., pair[1]), Some(pen)));
    }
    source.push((
        line(0., -5., if shell { end + 10. } else { end }, -5.),
        None,
    ));
    source.push((line(0., 5., end, 5.), None));
    if shell {
        source.push((line(end + 10., -5., end + 10., 45.), None));
        source.push((line(end, 5., end, 45.), None));
    } else {
        source.push((line(end, -35., end, -5.), None));
        source.push((line(end, 5., end, 35.), None));
        source.push((fill(end, -4., end + 2., 4.), None));
    }
    page.primitives = source
        .into_iter()
        .enumerate()
        .map(|(i, (shape, pen))| Primitive {
            id: format!("pdf:p1:path:{}:subpath:1", i + 1),
            layer: Some("Masonry".into()),
            shape,
            stroke_width: pen.map(|w| w * scale),
            layer_category_override: None,
        })
        .collect();
    let mut inv = FinishVisibility::unavailable();
    inv.status = VisibilityStatus::Available;
    inv.composite_paint_ids = page
        .primitives
        .iter()
        .filter(|q| matches!(q.shape, Shape::Polyline { .. }))
        .map(|q| q.id.clone())
        .collect();
    inv.composite_paint_ids.sort_unstable();
    page.finish_visibility = Some(inv);
    let w = &mut page.walls[0];
    w.body = BodyEvidence::ParallelFaces;
    w.start = at(200., 0.);
    w.end = at(300., 0.);
    w.thickness = 10. * scale;
    w.id = "composite-stock:1:1".into();
    w.source_ids = page.primitives[..n].iter().map(|q| q.id.clone()).collect();
    decisions[0].status = WallStatus::Ready;
    decisions[0].reason = WallReason::SourceBoundedCompositeStock;
    decisions[0].wall_id = w.id.clone();
    page.placement_decisions = Some(decisions);
    let mut door = crate::openings::physical_jambs::tests::fixture().2;
    door.evidence = OpeningEvidence::CompositeJambSwing;
    door.start = at(0., 0.);
    door.end = at(-50., 0.);
    door.host_wall_ids.clear();
    if shell {
        door.evidence = OpeningEvidence::CompositeWindowFrame;
        door.kind = OpeningKind::Window;
        door.swing_observations.clear();
    }
    page.openings.push(door);
    page
}

#[test]
fn placed_profile_and_measured_opening_recover_mitres_and_short_jambs() {
    for (shell, vertical, scale) in [
        (true, true, 2.),
        (false, true, 0.4),
        (true, false, 0.5),
        (false, false, 1.),
    ] {
        let mut p = scene(shell, vertical, scale);
        let count = p.walls.len();
        assert!(rewind(&mut Cow::Borrowed(&p), false).is_ok());
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
        append(&mut p).unwrap();
        assert_eq!(p.walls.len(), count + 1);
        let expected = scale * if shell { 80. } else { 5. };
        let out = &p.walls[count];
        assert_eq!(out.start.distance(out.end), expected);
        assert_eq!(out.thickness, 10. * scale);
        assert_eq!(out.source_ids.len(), if shell { 6 } else { 5 });
        let mut q = Cow::Borrowed(&p);
        rewind(&mut q, true).unwrap();
        assert_eq!(q.walls.len(), count);
        assert!(rewind(&mut Cow::Borrowed(&p), false).is_err());
        p.walls[count].end.x += 0.1;
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
    }
}

#[test]
fn closure_needs_visible_paint_complete_end_caps_and_unobstructed_stock() {
    for shell in [true, false] {
        let p = scene(shell, false, 1.);
        for i in 0..p.primitives.len() {
            let mut changed = p.clone();
            changed.primitives.remove(i);
            assert!(
                select(&changed).unwrap_or_default().is_empty(),
                "missing {i}"
            );
        }
        let mut changed = p.clone();
        changed.primitives[if shell { 6 } else { 5 }].layer = Some("Cabinet".into());
        assert!(select(&changed).unwrap_or_default().is_empty());
        let mut masked = p.clone();
        let hidden = p.primitives[if shell { 6 } else { 5 }].id.as_str();
        masked
            .finish_visibility
            .as_mut()
            .unwrap()
            .composite_paint_ids
            .retain(|k| k != hidden);
        assert!(select(&masked).unwrap_or_default().is_empty());
        let mut blocked = p.clone();
        let mut door = blocked.openings[0].clone();
        door.start = Point::new(1002., 999.);
        door.end = Point::new(1002., 1001.);
        blocked.openings.push(door);
        assert!(select(&blocked).unwrap_or_default().is_empty());
        let mut moved = p;
        moved.openings[0].start.x += 0.5;
        assert!(select(&moved).unwrap_or_default().is_empty());
    }
}

#[test]
fn coincident_cabinet_rails_cannot_override_or_replace_a_measured_tee() {
    let a = Rail {
        id: "outside",
        layer: Some("Facade"),
        pen: 1.,
        vertical: false,
        at: 0.,
        start: 0.,
        end: 150.,
    };
    let b = Rail {
        id: "inner left",
        at: 10.,
        end: 60.,
        ..a
    };
    let c = Rail {
        id: "inner right",
        at: 10.,
        start: 64.,
        ..a
    };
    let left = Rail {
        id: "left",
        layer: Some("Stud"),
        vertical: true,
        at: 60.,
        start: 10.,
        end: 90.,
        ..a
    };
    let right = Rail {
        id: "right",
        at: 64.,
        ..left
    };
    let furniture = Rail {
        id: "wardrobe",
        layer: Some("Cabinet"),
        ..left
    };
    let panels = [
        left,
        right,
        furniture,
        Rail {
            id: "shelf",
            at: 64.,
            ..furniture
        },
    ];
    let placed = HashSet::from(["left", "right"]);
    assert_eq!(
        branch(a, b, c, &panels, &placed, 0.01),
        Some(["left", "right"])
    );
    assert!(branch(a, b, c, &panels, &HashSet::new(), 0.01).is_none());
    let tied = HashSet::from(["left", "right", "wardrobe", "shelf"]);
    assert!(branch(a, b, c, &panels, &tied, 0.01).is_none());
    let wrong_direction = Rail {
        start: -50.,
        end: 10.,
        ..right
    };
    assert!(branch(a, b, c, &[left, wrong_direction], &placed, 0.01).is_none());
}
