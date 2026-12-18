use super::*;
use crate::openings::tests::page;

fn mark(id: &str, layer: &str, shape: Shape) -> Primitive {
    Primitive {
        id: id.into(),
        layer: Some(layer.into()),
        layer_category_override: None,
        stroke_width: Some(0.32),
        shape,
    }
}
fn line(id: &str, a: Point, b: Point) -> Primitive {
    mark(id, "Plan|Wall", Shape::Line { start: a, end: b })
}

fn drawing(angle: f64, flip: f64) -> Page {
    let x = Point::new(angle.cos(), angle.sin());
    let y = Point::new(-x.y, x.x) * flip;
    let p = |a, b| Point::new(100., 100.) + x * a + y * b;
    let mut marks = vec![
        mark(
            "sweep",
            "Plan|Door",
            Shape::Arc {
                center: p(0., 0.),
                radius: 40.,
                start_angle: angle,
                sweep: (40.0_f64).atan2(2.) * flip,
            },
        ),
        mark(
            "panel",
            "Plan|Door",
            Shape::Polyline {
                points: vec![p(2., 40.), p(0., 40.), p(0., 0.), p(2., 0.), p(2., 40.)],
                closed: false,
                filled: false,
            },
        ),
    ];
    for (at, away, id) in [(0., -4., "left"), (40., 51., "right")] {
        marks.push(line(id, p(at, 0.), p(at, -6.)));
        for side in [0., -6.] {
            marks.push(line(&format!("{id} {side}"), p(away, side), p(at, side)));
        }
    }
    page(marks)
}

#[test]
fn measured_gap_uses_cap_midpoints_not_swing_radii() {
    for angle in [0., 1.4, 3.7] {
        for flip in [1., -1.] {
            let p = drawing(angle, flip);
            let (mut walls, mut doors) = (vec![], vec![]);
            append(&p, &mut walls, &mut doors, &Options::default());
            assert_eq!(walls.len(), 2);
            assert_eq!(doors.len(), 1);
            let d = &doors[0];
            let x = Point::new(angle.cos(), angle.sin());
            let y = Point::new(-x.y, x.x) * flip;
            let a = Point::new(100., 100.) - y * 3.;
            assert!(d.start.distance(a) < 1e-7);
            assert!(d.end.distance(a + x * 40.) < 1e-7);
            assert!(walls[0].end.distance(a - x * 4.) < 1e-7);
            assert!(walls[1].end.distance(a + x * 51.) < 1e-7);
            assert!(walls.iter().all(|w| d.interval_on(w).is_none()));
            let sources = p.primitives.iter().map(|s| (s.id.as_str(), s)).collect();
            assert!(super::super::validate_swing_sources(d, &sources));
            assert!(super::super::validate_short_swing_sources(d, &sources));
            append(&p, &mut walls, &mut doors, &Options::default());
            assert_eq!((walls.len(), doors.len()), (2, 1));
        }
    }
}

fn rejected(p: &Page) {
    let (mut walls, mut doors) = (vec![], vec![]);
    append(p, &mut walls, &mut doors, &Options::default());
    assert!(walls.is_empty() && doors.is_empty());
}

#[test]
fn all_eight_visible_strokes_are_required_before_any_host_is_added() {
    for i in 0..8 {
        let mut p = drawing(0., 1.);
        p.primitives[i].stroke_width = None;
        rejected(&p);
    }
    for layer in [
        "Door|Furniture",
        "Plan|Cabinet-Door",
        "Doors/Window",
        "FURN",
    ] {
        let mut p = drawing(0., 1.);
        for mark in &mut p.primitives[..2] {
            mark.layer = Some(layer.into())
        }
        rejected(&p);
    }
}

#[test]
fn a_real_wall_window_or_competing_swing_blocks_recovery() {
    for layer in ["Plan|Wall", "Plan|Window"] {
        let mut p = drawing(0., 1.);
        let mut blocked = line("rail", Point::new(103., 98.), Point::new(137., 98.));
        blocked.layer = Some(layer.into());
        p.primitives.push(blocked);
        rejected(&p);
    }
    let mut p = drawing(0., 1.);
    let mut duplicate = p.primitives[0].clone();
    duplicate.id = "coincident swing".into();
    p.primitives.push(duplicate);
    rejected(&p);
}

#[test]
fn nested_structural_axes_reuse_one_outer_host() {
    let p = drawing(0., 1.);
    let (mut walls, mut doors) = (vec![], vec![]);
    append(&p, &mut walls, &mut doors, &Options::default());
    let mut inner = walls[0].clone();
    let outer = inner.id.clone();
    inner.thickness = 4.;
    inner.id = "core".into();
    walls.insert(0, inner);
    doors.clear();
    append(&p, &mut walls, &mut doors, &Options::default());
    assert_eq!(walls.len(), 3);
    assert_eq!(doors.len(), 1);
    assert_eq!(doors[0].host_wall_id, outer);
    walls[0].start.y += 1.5;
    doors.clear();
    append(&p, &mut walls, &mut doors, &Options::default());
    assert!(doors.is_empty());
    // Both rotated (above) and displaced parallel bodies must be refused.
    walls[0].end.y += 1.5;
    append(&p, &mut walls, &mut doors, &Options::default());
    assert!(doors.is_empty());
}

#[test]
fn a_nested_core_requires_its_own_cap_and_two_visible_faces() {
    let mut p = drawing(0., 1.);
    p.primitives[3].stroke_width = None;
    let top = Point::new(100., 99.);
    let bottom = Point::new(100., 95.);
    let delta = Point::new(4., 0.);
    for mut pen in [
        line("core", top, bottom),
        line("a", top, top - delta),
        line("b", bottom, bottom - delta),
    ] {
        rejected(&p);
        pen.layer = Some("Plan|Stud".into());
        p.primitives.push(pen);
    }
    let (mut walls, mut doors) = (vec![], vec![]);
    append(&p, &mut walls, &mut doors, &Options::default());
    assert_eq!(doors.len(), 1);
    assert_eq!(walls[0].thickness, 4.);
    assert_eq!(walls[0].source_ids, ["a", "b", "core"]);
    assert!(doors[0].source_ids.iter().any(|s| s == "left"));
    p.primitives[2].stroke_width = None;
    rejected(&p);
}

#[test]
fn existing_glazing_cannot_be_replaced_by_a_new_jamb() {
    let p = drawing(0., 1.);
    let (mut walls, mut doors) = (vec![], vec![]);
    append(&p, &mut walls, &mut doors, &Options::default());
    let mut window = doors.remove(0);
    window.kind = OpeningKind::Window;
    window.id = "glazing".into();
    window.source_ids = vec!["glass".into()];
    window.start = Point::new(143., 97.);
    window.end = Point::new(170., 97.);
    doors.push(window);
    walls.clear();
    append(&p, &mut walls, &mut doors, &Options::default());
    assert_eq!(doors.len(), 1);
    assert!(walls.is_empty());
}
