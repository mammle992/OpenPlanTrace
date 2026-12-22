use super::*;

fn scene(window: bool, angle: f64, scale: f64) -> PageScan {
    let mut page = crate::pipeline::scan_document(
        Document {
            pages: vec![super::super::tests::page(vec![])],
            warnings: vec![],
        },
        &Options::default(),
        None,
        false,
    )
    .unwrap()
    .pages
    .remove(0);
    let u = Point::new(angle.cos(), angle.sin()) * scale.abs();
    let v = Point::new(-angle.sin(), angle.cos()) * scale;
    let point = |x, y| Point::new(180., 170.) + u * x + v * y;
    let mut add = |shape, pen| {
        page.primitives.push(Primitive {
            id: format!("pdf:p1:path:{}:subpath:1", page.primitives.len() + 1),
            shape,
            stroke_width: pen,
            layer: None,
            layer_category_override: None,
        });
    };
    let box_at = |a, b, c, d, filled| Shape::Polyline {
        points: vec![point(a, b), point(c, b), point(c, d), point(a, d)],
        filled,
        closed: true,
    };
    let len = if window { 5. } else { 9. };
    add(box_at(-6., -0.5, 0., 0.5, true), None);
    add(box_at(len, -0.5, len + 8., 0.5, true), None);
    if window {
        add(box_at(-0.08, -0.1, 0.08, 0.1, false), None);
        add(box_at(4.92, -0.1, 5.08, 0.1, false), None);
        add(
            Shape::Polyline {
                points: vec![
                    point(0., 0.),
                    point(0., 0.7),
                    point(5., 0.7),
                    point(5., 0.),
                    point(5.1, 0.),
                    point(5.1, -0.6),
                    point(-0.1, -0.6),
                    point(-0.1, 0.),
                ],
                closed: true,
                filled: false,
            },
            None,
        );
        for (a, b, c, d) in [
            (0.08, 0.05, 4.92, 0.05),
            (0.08, -0.05, 4.92, -0.05),
            (0.16, 0., 4.84, 0.),
            (0.16, 0.05, 0.16, -0.05),
            (4.84, 0.05, 4.84, -0.05),
        ] {
            add(
                Shape::Line {
                    start: point(a, b),
                    end: point(c, d),
                },
                Some(scale.abs() * 0.015),
            );
        }
    } else {
        add(box_at(0., -0.5, 0.4, 0.5, false), None);
        add(box_at(8.6, -0.5, 9., 0.5, false), None);
        add(box_at(0.4, 0.5, 0.7, 8.7, false), Some(scale.abs() * 0.06));
        let points = (0..=12)
            .map(|i| {
                let a = std::f64::consts::FRAC_PI_2 * i as f64 / 12.;
                point(0.7 + 7.9 * a.sin(), 0.5 + 8.2 * a.cos())
            })
            .collect();
        add(
            Shape::Polyline {
                points,
                closed: false,
                filled: false,
            },
            Some(scale.abs() * 0.06),
        );
    }
    page.pdf_input = Some(
        serde_json::from_value(serde_json::json!({
            "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),
            "sourceImageIds":[],"imageCoverage":0.,"renderWidth":0,"renderHeight":0,
            "threshold":0,"rasterSourceIds":[],"bands":[]
        }))
        .unwrap(),
    );
    let mut v = crate::finish_visibility::FinishVisibility::unavailable();
    v.status = crate::finish_visibility::VisibilityStatus::Available;
    v.visible_core_ids = page.primitives[..2].iter().map(|p| p.id.clone()).collect();
    page.finish_visibility = Some(v);
    page
}
#[test]
fn transformed_symbols_are_measured_once_without_inventing_incidence_or_swing() {
    for (angle, scale) in [(0., 1.), (0.72, -3.), (std::f64::consts::FRAC_PI_2, 6.)] {
        for window in [false, true] {
            let mut page = scene(window, angle, scale);
            append(&mut page).unwrap();
            append(&mut page).unwrap();
            assert_eq!(page.openings.len(), 1);
            let o = &page.openings[0];
            assert_eq!(
                o.kind,
                if window {
                    OpeningKind::Window
                } else {
                    OpeningKind::Door
                }
            );
            assert_eq!(
                o.operation,
                if window { "Unknown" } else { "SwingUnresolved" }
            );
            assert!(
                (o.start.distance(o.end) - scale.abs() * if window { 5. } else { 9. }).abs() < 1e-6
            );
            assert!(o.host_wall_ids.is_empty() && o.hinge.is_none() && o.requires_review);
            assert!(page.walls.is_empty());
            assert!(!page.semantics.routing.last().unwrap().usable_for_routing);
            assert!(rewind(&mut Cow::Borrowed(&page), false).is_err());
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_ok());
            page.openings[0].end.x += 0.1;
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
        }
    }
}
#[test]
fn a_filled_pier_inside_an_apparent_gap_outweighs_a_complete_symbol() {
    for window in [true, false] {
        for angle in [0., 0.79, 2.2] {
            let mut p = scene(window, angle, -2.);
            let mut pier = p.primitives[0].clone();
            pier.id = "pdf:p1:path:111:subpath:1".to_owned();
            let Shape::Polyline { points, .. } = &mut pier.shape else {
                unreachable!()
            };
            let axis = (points[1] - points[0]).unit();
            for v in points.iter_mut() {
                *v = *v + axis * 3.;
            }
            p.primitives.push(pier);
            assert!(inferred(&p).unwrap_or_default().is_empty());
        }
    }
}

#[test]
fn two_bays_sharing_one_pier_keep_separate_measured_pairs() {
    let mut p = scene(true, 0., 1.);
    let shifted = p.primitives.clone();
    for (i, mut prim) in shifted.into_iter().enumerate().skip(1) {
        prim.id = format!("pdf:p1:path:{}:subpath:1", 110 + i);
        match &mut prim.shape {
            Shape::Polyline { points, .. } => {
                for point in points {
                    point.x += 13.;
                }
            }
            Shape::Line { start, end } => {
                start.x += 13.;
                end.x += 13.;
            }
            _ => unreachable!(),
        }
        if i == 1 {
            p.finish_visibility
                .as_mut()
                .unwrap()
                .visible_core_ids
                .push(prim.id.clone());
        }
        p.primitives.push(prim);
    }
    p.finish_visibility
        .as_mut()
        .unwrap()
        .visible_core_ids
        .sort_unstable();
    let pairs = inferred(&p).unwrap();
    assert_eq!(pairs.len(), 2);
    assert_eq!(
        pairs[0]
            .source_ids
            .iter()
            .filter(|id| pairs[1].source_ids.contains(id))
            .count(),
        1
    );
    p.primitives.reverse();
    assert_eq!(inferred(&p).unwrap(), pairs);
}

#[test]
fn ordinary_gaps_furniture_curves_and_missing_ink_do_not_qualify() {
    for window in [true, false] {
        let p = scene(window, 0., 3.);
        for j in 2..p.primitives.len() {
            let mut absent = p.clone();
            absent.primitives.remove(j);
            assert!(inferred(&absent).unwrap_or_default().is_empty());
        }
        let mut hidden = p.clone();
        hidden
            .finish_visibility
            .as_mut()
            .unwrap()
            .visible_core_ids
            .pop();
        assert!(inferred(&hidden).unwrap_or_default().is_empty());
        let mut masked = p.clone();
        masked.primitives[5].stroke_width = None;
        assert!(inferred(&masked).unwrap_or_default().is_empty());
        let mut duplicate = p.clone();
        duplicate.primitives.push(p.primitives[2].clone());
        assert!(inferred(&duplicate).unwrap_or_default().is_empty());
        let mut crossed = p.clone();
        crossed.primitives.push(Primitive {
            id: "pdf:p1:image:1".into(),
            shape: Shape::Image {
                min: Point::new(181., 169.),
                max: Point::new(186., 171.),
            },
            layer: None,
            stroke_width: None,
            layer_category_override: None,
        });
        assert!(inferred(&crossed).unwrap_or_default().is_empty());
    }
    let mut p = scene(false, 0., 3.);
    let Shape::Polyline { points, .. } = &mut p.primitives[5].shape else {
        unreachable!()
    };
    points[6].x -= 3.;
    assert!(inferred(&p).unwrap_or_default().is_empty());
}
