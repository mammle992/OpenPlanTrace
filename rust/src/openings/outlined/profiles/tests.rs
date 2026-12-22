use super::*;
use crate::finish_visibility::{FinishVisibility, VisibleStroke};
use std::{
    borrow::Cow,
    f64::consts::{FRAC_PI_2, PI},
};

fn scene(op: &str, vertical: bool, scale: f64) -> PageScan {
    let mut page = crate::pipeline::scan_document(
        Document {
            pages: vec![crate::openings::tests::page(vec![])],
            warnings: vec![],
        },
        &Options::default(),
        None,
        false,
    )
    .unwrap()
    .pages
    .remove(0);
    let p = |x: f64, y: f64| xy(Point::new(x * scale, y * scale), vertical);
    let poly = |points: &[(f64, f64)], filled| Shape::Polyline {
        points: points.iter().map(|&(x, y)| p(x, y)).collect(),
        closed: true,
        filled,
    };
    let rect = |x, y, u, v| poly(&[(x, y), (u, y), (u, v), (x, v)], false);
    let mut add = |shape| {
        page.primitives.push(Primitive {
            id: format!("pdf:p1:path:{}:subpath:1", page.primitives.len() + 1),
            shape,
            layer: None,
            layer_category_override: None,
            stroke_width: None,
        });
    };
    for east in [false, true] {
        let pts = [
            (0., 0.),
            (40., 0.),
            (40., 10.),
            (10., 10.),
            (10., 40.),
            (25., 40.),
            (25., 43.),
            (10., 43.),
            (10., 80.),
            (0., 80.),
        ]
        .map(|(x, y)| (if east { 110. - x } else { x }, y));
        add(poly(&pts, true));
    }
    if op == "Unknown" {
        add(rect(40., 3., 70., 7.));
        for x in [41.5, 68.5] {
            add(Shape::Line {
                start: p(x, 3.),
                end: p(x, 7.),
            });
        }
        add(Shape::Line {
            start: p(41.5, 5.),
            end: p(68.5, 5.),
        });
    } else {
        add(rect(40., 3.5, 41.5, 6.5));
        add(rect(68.5, 3.5, 70., 6.5));
        let paired = op == "DoubleSwing";
        for right in [false, true] {
            if right && !paired {
                continue;
            }
            let x = if right { 68.5 } else { 41.5 };
            let r = if paired { 13.5 } else { 27. };
            let angle = if right { PI } else { 0. };
            add(Shape::Arc {
                center: p(x, 6.5),
                radius: r * scale,
                start_angle: if vertical { FRAC_PI_2 - angle } else { angle },
                sweep: if vertical == right {
                    FRAC_PI_2
                } else {
                    -FRAC_PI_2
                },
            });
            add(rect(x, 6.5, x + if right { -1. } else { 1. }, 6.5 + r));
        }
    }
    page.pdf_input = Some(
        serde_json::from_value(serde_json::json!({
            "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),
            "sourceImageIds":[],"imageCoverage":0.,"renderWidth":0,"renderHeight":0,
            "threshold":0,"rasterSourceIds":[],"bands":[]
        }))
        .unwrap(),
    );
    let mut v = FinishVisibility::unavailable();
    v.status = VisibilityStatus::Available;
    v.profile_sections = vec![VisibleStroke {
        source_id: page.primitives[0].id.clone(),
        start: p(10., 5.),
        end: p(40., 5.),
        width: 10. * scale,
    }];
    v.profile_fill_ids = page.primitives[..2].iter().map(|x| x.id.clone()).collect();
    v.profile_symbol_ids = page.primitives[2..].iter().map(|x| x.id.clone()).collect();
    page.finish_visibility = Some(v);
    page
}

#[test]
fn measure_one_aperture_between_reveals_and_replay_without_cut_authority() {
    for op in ["Unknown", "Hinged", "DoubleSwing"] {
        for (vertical, scale) in [(true, 0.125), (false, 3.5)] {
            let mut page = scene(op, vertical, scale);
            assert!(super::super::observations(&page, 83).is_empty());
            super::super::append(&mut page).unwrap();
            super::super::append(&mut page).unwrap();
            assert_eq!(page.openings.len(), 1, "{op}");
            let o = &page.openings[0];
            assert_eq!(o.operation, op);
            assert_eq!(o.start, xy(Point::new(40. * scale, 5. * scale), vertical));
            assert_eq!(o.end, xy(Point::new(70. * scale, 5. * scale), vertical));
            assert!(o.requires_review && o.host_wall_ids.is_empty() && page.walls.is_empty());
            assert!(!page.semantics.routing.last().unwrap().usable_for_routing);
            let replay =
                |p: &PageScan, rev| super::super::rewind_version(&mut Cow::Borrowed(p), true, rev);
            assert!(replay(&page, 84).is_ok());
            assert!(replay(&page, 83).is_err());
            let mut tampered = page.clone();
            tampered.openings[0].start.y += 0.1;
            assert!(replay(&tampered, 84).is_err());
            page.openings.clear();
            page.semantics.routing.clear();
            assert!(replay(&page, 84).is_err());
        }
    }
}

#[test]
fn sweep_can_finish_on_other_face_only_with_a_complete_narrow_leaf() {
    let mut page = scene("Hinged", false, 1.);
    let Shape::Arc { sweep, .. } = &mut page.primitives[4].shape else {
        unreachable!()
    };
    *sweep = FRAC_PI_2 - 1. / 27.;
    assert_eq!(observations(&page).unwrap().len(), 1);
    let Shape::Polyline { points, .. } = &mut page.primitives[5].shape else {
        unreachable!()
    };
    points[2].x += 1.;
    assert!(observations(&page).unwrap().is_empty());
}

#[test]
fn masks_missing_paint_and_partial_symbols_fail_closed() {
    for op in ["Unknown", "Hinged", "DoubleSwing"] {
        let p = scene(op, false, 1.);
        for i in 0..p.primitives.len() {
            let mut erased = p.clone();
            let v = erased.finish_visibility.as_mut().unwrap();
            if i < 2 {
                v.profile_fill_ids.remove(i);
            } else {
                v.profile_symbol_ids.remove(i - 2);
            }
            assert!(
                observations(&erased).unwrap_or_default().is_empty(),
                "{op} accepted missing paint {i}"
            );
            let mut missing = p.clone();
            missing.primitives.remove(i);
            assert!(
                observations(&missing).unwrap_or_default().is_empty(),
                "{op} accepted missing geometry {i}"
            );
        }
        let mut blocked = p;
        blocked.primitives.push(Primitive {
            id: "pdf:p1:path:100:subpath:1".into(),
            layer: None,
            layer_category_override: None,
            stroke_width: None,
            shape: Shape::Polyline {
                points: vec![
                    Point::new(54., 3.),
                    Point::new(55., 3.),
                    Point::new(55., 7.),
                    Point::new(54., 7.),
                ],
                closed: true,
                filled: true,
            },
        });
        assert!(observations(&blocked).unwrap_or_default().is_empty());
    }
}
