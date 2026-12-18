use super::*;
use crate::model::Primitive;

#[test]
fn textured_partition_requires_four_faces_and_hatching_on_both_sides() {
    for scale in [0.02, 1., 3.7] {
        for vertical in [false, true] {
            let at = |x: f64, y: f64| {
                if vertical {
                    Point::new(100. + scale * y, 200. + scale * x)
                } else {
                    Point::new(100. + scale * x, 200. + scale * y)
                }
            };
            let mut lines = Vec::new();
            for (i, (y, id)) in [
                (-6., "lower"),
                (6., "upper"),
                (-4.5, "lower core"),
                (4.5, "upper core"),
            ]
            .into_iter()
            .enumerate()
            {
                lines.push(Line {
                    id,
                    a: at(if i == 0 { 2. } else { 0. }, y),
                    b: at(120., y),
                });
            }
            for i in 0..12 {
                let t = 5. + 10. * i as f64;
                for (y, id) in [(-5.5, "neg"), (5., "pos")] {
                    lines.push(Line {
                        id,
                        a: at(t, y),
                        b: at(t + 1., y + 0.75),
                    });
                }
            }
            let detect = |lines: &[Line<'static>]| texture("tex", at(0., -5.), at(120., 5.), lines);
            let body = detect(&lines).unwrap();
            assert!(body.a.distance(at(2., 0.)) < 1e-7);
            assert!(body.b.distance(at(120., 0.)) < 1e-7);
            assert!((body.t - scale * 9.).abs() < 1e-7);
            assert!(detect(&lines[1..]).is_none());
            assert!(detect(&lines[..4]).is_none());
            lines.retain(|x| x.id != "pos");
            assert!(detect(&lines).is_none());
        }
    }
}

#[test]
fn broad_wall_obeys_the_erased_gap_and_rejects_changed_receipts() {
    use crate::finish_visibility::{FinishVisibility, VisibilityStatus, VisibleStroke};
    let (mut page, _) = crate::placement::painted_junctions::tests::fixture(0., 1., false);
    page.walls.clear();
    page.placement_decisions = Some(vec![]);
    page.primitives.clear();
    page.placement_paint_ids = Some(vec![]);
    page.pdf_input = Some(
        serde_json::from_value(serde_json::json!({
            "route":"vector","vectorPrimitiveCount":5,"sourceImageIds":[],"imageCoverage":0.,
            "renderWidth":1000,"renderHeight":1000,"threshold":128,"rasterSourceIds":[],"bands":[]
        }))
        .unwrap(),
    );
    let mut view = FinishVisibility::unavailable();
    view.status = VisibilityStatus::Available;
    let p = Point::new;
    let rect = [p(20., 20.), p(240., 20.), p(240., 150.), p(20., 150.)];
    let source = |i, shape| Primitive {
        id: format!("pdf:p1:path:{i}:subpath:1"),
        shape,
        layer: None,
        stroke_width: None,
        layer_category_override: None,
    };
    page.primitives.push(source(
        1,
        Shape::Polyline {
            points: rect.to_vec(),
            closed: true,
            filled: true,
        },
    ));
    for (i, (start, end)) in [
        (rect[0], rect[1]),
        (rect[1], p(240., 300.)),
        (rect[2], rect[3]),
        (rect[0], p(20., 300.)),
    ]
    .into_iter()
    .enumerate()
    {
        let line = source(i + 2, Shape::Line { start, end });
        let mut visible = |a, b| {
            view.broad_strokes.push(VisibleStroke {
                source_id: line.id.clone(),
                start: a,
                end: b,
                width: 4.,
            })
        };
        if i == 2 {
            visible(start, p(160., 150.));
            visible(p(100., 150.), end);
        } else {
            visible(start, end)
        }
        page.primitives.push(line);
    }
    page.finish_visibility = Some(view);
    append(&mut page).unwrap();
    assert_eq!(page.walls.len(), 5);
    assert!(!page.walls.iter().any(|w| {
        let d = (w.end - w.start).unit();
        let q = p(130., 150.) - w.start;
        d.cross(q).abs() <= 2. && (0.0..=w.start.distance(w.end)).contains(&q.dot(d))
    }));
    let mut replay = Cow::Borrowed(&page);
    rewind(&mut replay, 65).unwrap();
    assert!(rewind(&mut Cow::Borrowed(&page), 64).is_ok());
    assert!(replay.walls.is_empty());
    assert!(rewind(&mut Cow::Borrowed(&page), 63).is_err());
    page.finish_visibility.as_mut().unwrap().broad_strokes[2]
        .end
        .x -= 1.;
    assert!(rewind(&mut Cow::Borrowed(&page), 65).is_err());
}

#[test]
fn broad_strokes_require_through_walls_not_a_closed_box() {
    let p = Point::new;
    let q = [p(0., 0.), p(200., 0.), p(200., 100.), p(0., 100.)];
    let mut lines: [Line<'_>; 4] = std::array::from_fn(|i| Line {
        id: ["a", "b", "c", "d"][i],
        a: q[i],
        b: q[(i + 1) % 4],
    });
    assert!(broad::proof(q, &lines, 4.).is_none());
    lines[1].b.y += 100.;
    assert!(broad::proof(q, &lines, 4.).is_none());
    lines[3].a.y += 100.;
    assert!(broad::proof(q, &lines, 4.).is_some());
    lines[0].b.x -= 0.1;
    assert!(broad::proof(q, &lines, 4.).is_none());
}
