use super::*;
use crate::finish_visibility::{FinishVisibility, VisibilityStatus};

fn fixture(vertical: bool, reverse: bool, scale: f64) -> PageScan {
    let (mut page, decisions) = super::super::painted_junctions::tests::fixture(0., scale, reverse);
    page.placement_decisions = Some(decisions);
    page.pdf_input=Some(serde_json::from_value(serde_json::json!({
        "analysisRevision":2,"route":"vector","vectorPrimitiveCount":10,"sourceImageIds":[],
        "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
    })).unwrap());
    let at = |x, y| Point::new(1000., 1000.) + orient(Point::new(x, y), vertical) * scale;
    let line = |x, y, u, v| {
        if reverse {
            Shape::Line {
                start: at(u, v),
                end: at(x, y),
            }
        } else {
            Shape::Line {
                start: at(x, y),
                end: at(u, v),
            }
        }
    };
    let fill = |x, y, u, v| Shape::Polyline {
        points: vec![at(x, y), at(u, y), at(u, v), at(x, v)],
        closed: true,
        filled: true,
    };
    let shapes = [
        ("masonry", fill(0., -5., 200., -4.)),
        ("masonry", fill(0., -4., 200., 4.)),
        ("masonry", fill(0., 4., 200., 5.)),
        ("masonry", line(0., -5., 200., -5.)),
        ("masonry", line(0., 5., 200., 5.)),
        ("frame", line(0., -35., 0., -5.)),
        ("frame", line(0., 5., 0., 30.)),
        ("frame", fill(-6., -4., 0., 4.)),
        // A coincident furniture edge with an unrecognised layer name.
        ("cabinets", line(0., -25., 0., -5.)),
        ("cabinets", line(0., 5., 0., 25.)),
    ];
    page.primitives = shapes
        .into_iter()
        .enumerate()
        .map(|(i, (layer, shape))| Primitive {
            id: format!("pdf:p1:path:{}:subpath:1", i + 1),
            layer: Some(layer.into()),
            shape,
            layer_category_override: None,
            stroke_width: (i == 3 || i == 4).then_some(2.5 * scale),
        })
        .collect();
    let mut visibility = FinishVisibility::unavailable();
    visibility.status = VisibilityStatus::Available;
    visibility.composite_paint_ids = [0, 1, 2, 7]
        .map(|i: usize| page.primitives[i].id.clone())
        .to_vec();
    page.finish_visibility = Some(visibility);
    page.walls[0].source_ids = vec![page.primitives[1].id.clone()];
    page.walls[0].start = at(0., 0.);
    page.walls[0].end = at(200., 0.);
    page.walls[0].thickness = 8. * scale;
    page
}

#[test]
fn recover_core_and_two_skins_with_verified_transverse_material() {
    for (vertical, reverse, scale) in [(true, true, 0.35), (false, true, 1.), (true, false, 2.)] {
        let mut page = fixture(vertical, reverse, scale);
        append(&mut page).unwrap();
        assert_eq!(page.walls.len(), 2);
        let wall = &page.walls[1];
        assert_eq!(wall.thickness, scale * 10.);
        assert_eq!(wall.start, page.walls[0].start);
        assert_eq!(wall.end, page.walls[0].end);
        let proof = &page.placement_decisions.as_ref().unwrap()[1].support_source_ids;
        assert_eq!(
            *proof,
            [5, 6, 7].map(|i: usize| page.primitives[i].id.clone())
        );
        rewind(&mut Cow::Borrowed(&page), 68).unwrap();
        page.walls[1].end.x += 0.1;
        assert!(rewind(&mut Cow::Borrowed(&page), 68).is_err());
    }
}

#[test]
fn no_furniture_anchors_hidden_or_overlapping_stock() {
    let base = fixture(false, false, 1.);
    for i in 0..8 {
        let mut p = base.clone();
        p.primitives.remove(i);
        assert!(derive(&p).is_empty(), "missing structural primitive {i}");
    }
    for i in 0..4 {
        let mut p = base.clone();
        p.finish_visibility
            .as_mut()
            .unwrap()
            .composite_paint_ids
            .remove(i);
        assert!(derive(&p).is_empty(), "covered band {i}");
    }
    let mut p = base.clone();
    p.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Ready;
    assert!(derive(&p).is_empty());
    let mut p = base.clone();
    let mut door = crate::openings::physical_jambs::tests::fixture().2;
    door.start = Point::new(1050., 1000.);
    door.end = Point::new(1100., 1000.);
    p.openings.push(door);
    assert!(derive(&p).is_empty());
    let mut p = base;
    if let Shape::Polyline { points, .. } = &mut p.primitives[1].shape {
        points[0].x += 1.;
    }
    assert!(derive(&p).is_empty());
}

#[test]
fn split_ply_must_tile_every_station_without_gap_or_overlap() {
    let p = fixture(false, false, 1.);
    let fill = |a, y, b, z| Shape::Polyline {
        points: vec![
            Point::new(a, y),
            Point::new(b, y),
            Point::new(b, z),
            Point::new(a, z),
        ],
        closed: true,
        filled: true,
    };
    for (split, expected) in [(1010., true), (1010.25, false), (1009.75, false)] {
        let mut fills = vec![];
        for (i, shape) in [
            fill(1000., 995., 1200., 997.),
            fill(1000., 997., 1010., 1001.),
            fill(split, 997., 1200., 1001.),
            fill(1000., 1001., 1200., 1002.),
            fill(1000., 1002., 1200., 1005.),
        ]
        .into_iter()
        .enumerate()
        {
            let mut s = p.primitives[0].clone();
            s.id = i.to_string();
            s.shape = shape;
            fills.push(s);
        }
        let r = Run {
            face: Rail::new(&p.primitives[3]).unwrap(),
            start: 1000.,
            end: 1200.,
            lo: 995.,
            hi: 1005.,
        };
        assert_eq!(
            r.plies(
                &fills.iter().collect::<Vec<_>>(),
                &HashSet::new(),
                true,
                0.02
            )
            .is_some(),
            expected
        );
    }
}
