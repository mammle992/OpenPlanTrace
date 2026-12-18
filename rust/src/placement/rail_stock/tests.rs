use super::*;

fn fixture(angle: f64, reverse: bool) -> PageScan {
    let (mut page, decisions) = super::super::painted_junctions::tests::fixture(angle, 1., reverse);
    page.placement_decisions = Some(decisions);
    page.pdf_input=Some(serde_json::from_value(serde_json::json!({
        "analysisRevision":2,"route":"vector","vectorPrimitiveCount":9,"sourceImageIds":[],
        "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
    })).unwrap());
    let u = Point::new(angle.cos(), angle.sin());
    let n = Point::new(-u.y, u.x);
    let at = |x: f64, y: f64| Point::new(1000., 1000.) + u * x + n * y;
    let line = |x, y, a, b| Shape::Line {
        start: at(x, y),
        end: at(a, b),
    };
    let fill = |points: Vec<Point>| Shape::Polyline {
        points,
        closed: true,
        filled: true,
    };
    page.primitives = [
        page.primitives[0].shape.clone(),
        line(0., -5., 210., -5.),
        line(200., 5., 0., 5.),
        line(0., -5., 0., 5.),
        fill(vec![
            at(200., -5.),
            at(200., 5.),
            at(210., -5.),
            at(200., -5.),
        ]),
        fill(vec![at(210., -5.), at(200., 5.), at(210., 5.)]),
        line(200., 5., 200., 65.),
        line(210., -5., 210., 65.),
        line(200., 65., 210., 65.),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, shape)| Primitive {
        id: format!("pdf:p1:path:{}:subpath:1", i + 1),
        layer: None,
        layer_category_override: None,
        stroke_width: None,
        shape,
    })
    .collect();
    let paint = page.primitives[0].id.clone();
    page.placement_paint_ids = Some(vec![paint.clone()]);
    page.placement_polygon_paint_ids = Some(vec![page.primitives[5].id.clone()]);
    page.walls[0].source_ids = vec![paint];
    page
}

#[test]
fn certify_only_material_between_stops_and_require_exact_replay() {
    for angle in [0., 0.62, std::f64::consts::FRAC_PI_2] {
        for reversed in [true, false] {
            let mut page = fixture(angle, reversed);
            append(&mut page).unwrap();
            assert_eq!(page.walls.len(), 2);
            assert_eq!(page.walls[1].start, page.walls[0].start);
            assert_eq!(page.walls[1].end, page.walls[0].end);
            assert_eq!(
                page.placement_decisions.as_ref().unwrap()[1]
                    .support_source_ids
                    .len(),
                8
            );
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_ok());
            assert!(rewind(&mut Cow::Borrowed(&page), false).is_err());
            page.walls[1].end.x += 0.1;
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
        }
    }
}

#[test]
fn missing_mitre_or_face_obscured_fill_and_objects_all_block_placement() {
    for i in 0..9 {
        let mut p = fixture(0., false);
        p.primitives.remove(i);
        append(&mut p).unwrap();
        assert_eq!(p.walls.len(), 1, "missing item {i}");
    }
    let mut p = fixture(0., false);
    p.placement_polygon_paint_ids = Some(vec!["other".into()]);
    append(&mut p).unwrap();
    assert_eq!(p.walls.len(), 1);
    let mut p = fixture(0., false);
    p.placement_paint_ids = Some(vec![]);
    append(&mut p).unwrap();
    assert_eq!(p.walls.len(), 1);
    let mut p = fixture(0., false);
    p.primitives[2].layer = Some("A-FURN".into());
    append(&mut p).unwrap();
    assert_eq!(p.walls.len(), 1);
    let mut p = fixture(0., false);
    p.primitives[5].shape = p.primitives[4].shape.clone();
    append(&mut p).unwrap();
    assert_eq!(p.walls.len(), 1);
}

#[test]
fn protect_unhosted_opening_and_existing_placements() {
    let mut p = fixture(0., false);
    let mut door = crate::openings::physical_jambs::tests::fixture().2;
    door.start = Point::new(1100., 1000.);
    door.end = Point::new(1150., 1000.);
    p.openings.push(door);
    append(&mut p).unwrap();
    assert_eq!(p.walls.len(), 1);
    p.openings.clear();
    let mut placed = p.walls[0].clone();
    placed.id = "previous".into();
    p.walls.push(placed);
    let ds = p.placement_decisions.as_mut().unwrap();
    let mut d = ds[0].clone();
    d.wall_id = "previous".into();
    d.status = WallStatus::Ready;
    ds.push(d);
    append(&mut p).unwrap();
    assert_eq!(p.walls.len(), 2);
}
