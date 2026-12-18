use super::*;
use crate::{finish_visibility::FinishVisibility, model::Shape};

fn fixture(vertical: bool, scale: f64) -> PageScan {
    let (mut p, mut decisions) = crate::placement::painted_junctions::tests::fixture(0., 1., false);
    p.objects.clear();
    p.rooms.clear();
    p.openings.clear();
    let point = |x, y| orient(Point::new(x * scale, y * scale), vertical);
    let src = |n| format!("pdf:p1:path:{n}:subpath:1");
    let line = |n, k: &str, a, b, c, d| Primitive {
        id: src(n),
        layer: Some(format!("Floor|A-{k}")),
        layer_category_override: None,
        stroke_width: Some(if k == "Wall" { 1.08 } else { 0.24 } * scale),
        shape: Shape::Line {
            start: point(a, b),
            end: point(c, d),
        },
    };
    p.primitives = vec![
        line(1, "Wall", 0., 0., 130., 0.),
        line(2, "Wall", 100., 10., 20., 10.),
        line(3, "Stud", 0., 1.5, 130., 1.5),
        line(4, "Stud", 18.5, 8.5, 101.5, 8.5),
        line(5, "Wall", 20., 10., 20., 60.),
        line(6, "Stud", 18.5, 8.5, 18.5, 60.),
        line(7, "Wall", 100., 10., 100., 60.),
        line(8, "Stud", 101.5, 8.5, 101.5, 60.),
        line(9, "Wall", 10., 10., 10., 60.),
        line(10, "Stud", 11.5, 8.5, 11.5, 60.),
    ];
    let seed = &mut p.walls[0];
    seed.start = point(15., 10.);
    seed.end = point(15., 60.);
    seed.source_ids = vec![src(5), src(6), src(9), src(10)];
    seed.body = BodyEvidence::ParallelFaces;
    seed.thickness = 10. * scale;
    decisions[0].status = WallStatus::Ready;
    decisions[0].reason = WallReason::SourceBoundedFramedStock;
    p.placement_decisions = Some(decisions);
    let mut vis = FinishVisibility::unavailable();
    vis.status = VisibilityStatus::Available;
    p.finish_visibility = Some(vis);
    p.pdf_input=Some(serde_json::from_value(serde_json::json!({
       "analysisRevision":2,"route":"vector","vectorPrimitiveCount":p.primitives.len(),"sourceImageIds":[],
       "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
   })).unwrap());
    p
}

#[test]
fn a_small_dimension_dot_requires_its_exact_opaque_pen_receipt() {
    for vertical in [false, true] {
        let mut p = fixture(vertical, 1.);
        let at = |x, y| orient(Point::new(x, y), vertical);
        let bounds = (at(44., 1.45), at(44.1, 1.55));
        let mut dot = p.primitives[2].clone();
        p.primitives[2].stroke_width = None;
        dot.layer = Some("Floor|A-Dimensions".into());
        dot.id = "pdf:p1:path:20:subpath:1".into();
        dot.shape = Shape::Polyline {
            closed: true,
            filled: true,
            points: vec![bounds.0, at(44.1, 1.45), bounds.1, at(44., 1.55)],
        };
        p.primitives.push(dot);
        let receipt = serde_json::from_value(serde_json::json!({
            "sourceId":p.primitives[2].id,"start":at(0.,1.5),"end":at(130.,1.5),
            "width":0.24,"marks":[[44.,44.1]]
        }))
        .unwrap();
        p.finish_visibility
            .as_mut()
            .unwrap()
            .local_pens
            .push(receipt);
        let accepted = |page: &PageScan| {
            let rails = layers(page).unwrap();
            let run = Rails::read(rails[0], rails[1], &rails).unwrap();
            dimension_mark(page, &run, bounds).is_some()
        };
        assert!(accepted(&p));
        let mut wrong_layer = p.clone();
        wrong_layer.primitives.last_mut().unwrap().layer = Some("Floor|A-Furniture".into());
        assert!(!accepted(&wrong_layer));
        p.finish_visibility.as_mut().unwrap().local_pens[0].marks[0] = [44.001, 44.1];
        assert!(!accepted(&p));
        p.finish_visibility.as_mut().unwrap().local_pens.clear();
        assert!(!accepted(&p));
    }
}

#[test]
fn full_length_between_wall_and_stud_turns_replays_exactly() {
    for (vertical, scale) in [(false, 1.), (true, 0.25), (true, 4.)] {
        let mut p = fixture(vertical, scale);
        assert!(rewind(&mut Cow::Borrowed(&p), false).is_ok());
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
        append(&mut p).unwrap();
        assert_eq!(p.walls.len(), 2);
        assert_eq!(
            p.walls[1].start,
            orient(Point::new(20., 5.) * scale, vertical)
        );
        assert_eq!(
            p.walls[1].end,
            orient(Point::new(100., 5.) * scale, vertical)
        );
        assert_eq!(p.walls[1].thickness, 10. * scale);
        assert_eq!(p.walls[1].source_ids.len(), 4);
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_ok());
        assert!(rewind(&mut Cow::Borrowed(&p), false).is_err());
        p.walls[1].end.x += 0.001;
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
    }
}

#[test]
fn discontinuous_proof_unsafe_layer_and_unmeasured_opening_all_veto_turns() {
    let p = fixture(false, 1.);
    let empty = |q: &PageScan| select(q).is_none_or(|r| r.is_empty());
    for n in 0..8 {
        let mut q = p.clone();
        q.primitives.remove(n);
        assert!(empty(&q), "missing rail {n}");
    }
    for layer in ["Floor|A-Cabinet", "Other|A-Stud", "Furniture|A-Stud"] {
        let mut q = p.clone();
        q.primitives[3].layer = Some(layer.into());
        assert!(empty(&q));
    }
    for layer in ["Door", "Window"] {
        let mut q = p.clone();
        let mut gate = q.primitives[0].clone();
        gate.id = "pdf:p1:path:111:subpath:1".into();
        gate.layer = Some(format!("Floor|A-{layer}"));
        gate.shape = Shape::Line {
            start: Point::new(40., 0.),
            end: Point::new(40., 10.),
        };
        q.primitives.push(gate);
        assert!(empty(&q));
    }
    let mut hidden = p.clone();
    hidden.primitives[2].stroke_width = None;
    assert!(empty(&hidden));
    let mut duplicate = p.clone();
    duplicate.primitives.push(p.primitives[4].clone());
    assert!(empty(&duplicate));
}

#[test]
fn separate_bay_requires_exact_detected_axis_and_four_visible_lines() {
    for (vertical, scale) in [(false, 1.), (true, 0.55), (false, 5.)] {
        let page = fixture(vertical, scale);
        let pos = |x, y| orient(Point::new(x, y) * scale, vertical);
        let rails = layers(&page).unwrap();
        let run = Rails::read(rails[0], rails[1], &rails).unwrap();
        let ((wall, _), _) = run.measure(&page, &rails, &[]).unwrap();
        assert!(!bays::certified(&page, &run, &wall));
        let mut host = wall.clone();
        host.id = "source-bay".into();
        host.source_ids = vec![rails[0].id.into(), rails[1].id.into()];
        let mut check = page.clone();
        check.walls.push(host.clone());
        assert!(bays::certified(&check, &run, &wall));
        check.walls[1].end = pos(90., 5.);
        assert!(!bays::certified(&check, &run, &wall));
        check.walls[1] = host.clone();
        check.walls.push(host);
        assert!(!bays::certified(&check, &run, &wall));
        check.walls.pop();
        let mut run = run;
        run.wall[1].pen = None;
        assert!(!bays::certified(&check, &run, &wall));
    }
}

#[test]
fn leader_needs_collinear_matching_shaft_and_stays_away_from_jambs() {
    let mut page = fixture(false, 1.);
    let mut pointer = page.primitives[0].clone();
    pointer.layer = Some("A-Floor Notes".into());
    pointer.id = "pdf:p1:path:110:subpath:1".into();
    pointer.stroke_width = None;
    let p = Point::new;
    pointer.shape = Shape::Polyline {
        points: vec![p(57.5, -10.), p(60., 5.), p(62.5, -10.)],
        filled: true,
        closed: true,
    };
    let mut shaft = pointer.clone();
    shaft.id = "pdf:p1:path:111:subpath:1".into();
    shaft.stroke_width = Some(0.9);
    shaft.shape = Shape::Polyline {
        points: vec![p(60., -10.), p(60., -32.), p(80., -32.)],
        filled: false,
        closed: false,
    };
    page.primitives.push(pointer);
    assert!(select(&page).unwrap().is_empty());
    page.primitives.push(shaft);
    let rows = select(&page).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].1.contains(&page.primitives.last().unwrap().id));
    if let Shape::Polyline { points, .. } = &mut page.primitives.last_mut().unwrap().shape {
        points[0].x += 0.25;
    }
    assert!(select(&page).unwrap().is_empty());
}

#[test]
fn only_identical_fully_measured_overprints_collapse() {
    let rows = select(&fixture(false, 1.)).unwrap();
    let mut other = rows[0].clone();
    other.0.source_ids[0] = "redrawn".into();
    assert_eq!(
        bays::collapse(vec![rows[0].clone(), other.clone()]).len(),
        1
    );
    other.0.start.y += 1e-5;
    assert_eq!(bays::collapse(vec![rows[0].clone(), other]).len(), 2);
}
