use super::*;
use crate::model::{Opening, OpeningEvidence, OpeningKind};

fn drawing(scale: f64, angle: f64, flip: f64) -> PageScan {
    let (mut page, mut ds) = crate::placement::painted_junctions::tests::fixture(0., 1., false);
    let axis = Point::new(angle.cos(), angle.sin());
    let normal = Point::new(-axis.y, axis.x) * flip;
    let at = |x, y| Point::new(134., -28.) + (axis * x + normal * y) * scale;
    page.primitives.clear();
    let mut draw = |start, end| {
        let id = format!("pdf:p1:path:{}:subpath:1", page.primitives.len() + 1);
        page.primitives.push(Primitive {
            id: id.clone(),
            layer: None,
            layer_category_override: None,
            stroke_width: Some(scale * 0.06),
            shape: Shape::Line { start, end },
        });
        id
    };
    let mut b = page.walls[0].clone();
    let a = &mut page.walls[0];
    a.id = "first".into();
    a.thickness = scale;
    a.body = BodyEvidence::ParallelFaces;
    a.start = at(-13., 0.5);
    a.end = at(0., 0.5);
    a.source_ids = vec![
        draw(at(-13., 0.), at(0., 0.)),
        draw(at(1., 1.), at(-13., 1.)),
    ];
    b.id = "second".into();
    b.thickness = scale;
    b.body = BodyEvidence::ParallelFaces;
    b.start = at(0.5, 0.);
    b.end = at(0.5, -9.);
    b.source_ids = vec![draw(at(0., 0.), at(0., -9.)), draw(at(1., -9.), at(1., 1.))];
    page.walls.push(b);
    draw(at(-0.40, 0.), at(0.60, 1.));
    draw(at(1., 0.60), at(0., -0.40));
    draw(at(1., -0.50), at(-0.50, 1.));
    draw(at(0.30, 1.), at(1., 0.30));
    ds.push(ds[0].clone());
    for (w, d) in page.walls.iter().zip(&mut ds) {
        d.status = WallStatus::Ready;
        d.reason = WallReason::SourceBoundedWallSection;
        d.wall_id = w.id.clone();
        d.support_source_ids = w.source_ids.clone();
    }
    page.placement_decisions = Some(ds);
    page
}

#[test]
fn one_measured_square_with_reciprocal_sources_and_no_extension() {
    for (scale, angle, flip) in [(1., 0., 1.), (0.2, 1.23, -1.), (24., -2.78, 1.)] {
        let mut page = drawing(scale, angle, flip);
        let before = page.walls.clone();
        let mut out = vec![];
        project(&page, &mut out);
        assert!(out.is_empty()); // legacy decisions
        record(&mut page);
        project(&page, &mut out);
        project(&page, &mut out);
        assert_eq!(page.walls, before);
        assert_eq!(out.len(), 1);
        let joint = out.pop().unwrap();
        assert_eq!(joint.ends, [1, 0]);
        assert!(joint.adds_material);
        assert_eq!(joint.source_ids.len(), 8);
        let [o, x, _, y] = joint.polygon;
        assert!(((x - o).cross(y - o).abs() - scale * scale).abs() < 1e-8);
        let ds = page.placement_decisions.as_mut().unwrap();
        assert_eq!(ds[1].support_wall_ids, vec!["first"]);
        ds[0].support_source_ids.pop();
        project(&page, &mut out);
        assert!(out.is_empty());
    }
}

#[test]
fn a_break_mask_extra_line_or_ambiguous_witness_vetoes_the_square() {
    for variant in 0..12 {
        let mut page = drawing(10., 0., 1.);
        let mut item = page.primitives[0].clone();
        let o = Point::new(134., -28.);
        let z = o + Point::new(10., 10.);
        match variant {
            0..=7 => {
                page.primitives.remove(variant);
            }
            8 => {
                item.shape = Shape::Image { min: o, max: z };
                page.primitives.push(item);
            }
            9 => {
                item.shape = Shape::Line {
                    start: o,
                    end: Point::new(o.x, z.y),
                };
                page.primitives.push(item);
            }
            10 => {
                page.walls[0].end.x -= 0.002;
            }
            _ => {
                page.primitives.push(item);
            }
        }
        assert!(candidates(&page, false).is_empty(), "variant {variant}");
    }
}

#[test]
fn missing_counterstroke_or_insufficient_work_cannot_complete_a_turn() {
    let mut page = drawing(10., 0., 1.);
    record(&mut page);
    let mut out = Vec::new();
    assert!(project_with_budget(&page, &mut out, 0).is_err());
    assert!(out.is_empty());
    // Preserve pitch between the two drawn strokes but leave one
    // expected counterstroke missing at the inner or outer vertex.
    for offset in [0.1, 0.9] {
        for i in 0..2 {
            let phase = (offset + i as f64 * 0.8 - 1.) * 10.;
            page.primitives[6 + i].shape = Shape::Line {
                start: Point::new(134. + phase, -18.),
                end: Point::new(144., -28. + phase),
            };
        }
        assert!(candidates(&page, false).is_empty());
    }
}

#[test]
fn final_door_and_window_footprints_take_precedence() {
    for kind in [OpeningKind::Door, OpeningKind::Window] {
        let mut page = drawing(10., 0., 1.);
        record(&mut page);
        assert_eq!(candidates(&page, true).len(), 1);
        page.openings.push(Opening {
            id: "opening".into(),
            page: 1,
            kind,
            operation: String::new(),
            host_wall_id: "first".into(),
            host_wall_ids: vec!["first".into()],
            start: page.walls[0].end,
            end: Point::new(180., -23.),
            hinge: None,
            swing_observations: vec![],
            source_ids: vec![],
            evidence: OpeningEvidence::AuthoredInteriorGap,
            requires_review: true,
            physical_jambs: None,
        });
        assert!(candidates(&page, true).is_empty());
    }
}
