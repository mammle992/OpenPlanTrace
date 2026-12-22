use super::*;

// Independent binary source, in page rather than door coordinates.
fn read(angle: f64, right_jamb: bool, symbol: impl Fn(f64, f64) -> bool) -> Option<Symbol> {
    sheet(360, angle, right_jamb, symbol)
}
fn sheet(
    height: u32,
    angle: f64,
    right_jamb: bool,
    symbol: impl Fn(f64, f64) -> bool,
) -> Option<Symbol> {
    let (s, c) = angle.sin_cos();
    let axis = Point::new(c, s);
    let normal = Point::new(-s, c);
    let center = Point::new(180., 180.);
    let gap = Gap {
        start: center - axis * 60.,
        end: center + axis * 60.,
        axis,
        normal,
        width: 20.,
        length: 120.,
    };
    let neutral_ink = (0..360 * height)
        .map(|i| {
            let delta = Point::new((i % 360) as f64 + 0.5, (i / 360) as f64 + 0.5) - gap.start;
            let (x, y) = (delta.dot(axis), delta.dot(normal));
            (y.abs() <= 10. && (x < 0. || (x > 120. && right_jamb))) || symbol(x, y)
        })
        .collect::<Vec<_>>();
    let patch = RasterCoursePatch {
        bounds: [0, 0, 360, height],
        luma: neutral_ink
            .iter()
            .map(|v| if *v { 0 } else { 255 })
            .collect(),
        neutral_ink,
    };
    Ink {
        gap,
        patch: &patch,
        scale: [1., 1.],
    }
    .evidence()
}

#[test]
fn page_clipped_leaf_must_reach_last_row_without_invented_tip() {
    let hinged = |x, y| arc(x, y, 120.) || leaf(x, y, 120.);
    let Some(Symbol::Hinged(v)) = sheet(292, 0., true, hinged) else {
        panic!("source arc and terminal visible")
    };
    assert_eq!(v.len(), 1);
    assert!(v[0].clipped && (291.0..292.).contains(&v[0].open.y));
    assert!(
        sheet(292, 0., true, |x, y| arc(x, y, 120.)
            || (y < 105. && leaf(x, y, 120.)))
        .is_none()
    );
    assert!(sheet(266, 0., true, hinged).is_none());
}

fn arc(x: f64, y: f64, r: f64) -> bool {
    x >= 0. && y >= 0. && (x.hypot(y) - r).abs() < 1.25
}
fn leaf(x: f64, y: f64, r: f64) -> bool {
    x.abs() <= 1.25 && (0.0..=r).contains(&y)
}

#[test]
fn curved_door_requires_matching_jambs_swing_and_leaf() {
    for angle in [0., 0.053, -1.504] {
        for sign in [-1., 1.] {
            let single =
                |x: f64, y: f64| arc(120. - x, y * sign, 120.) || leaf(120. - x, y * sign, 120.);
            assert!(matches!(read(angle,true,single),Some(Symbol::Hinged(v)) if v.len()==1));
            assert!(read(angle, false, single).is_none());
        }
        assert!(read(angle, true, |x, y| arc(x, y, 120.)).is_none());
        assert!(read(angle, true, |x, y| leaf(x, y, 120.)).is_none());
        assert!(read(angle, true, |x, y| leaf(x, y, 120.) || arc(x, y, 95.)).is_none());
    }
}

#[test]
fn two_swings_must_share_the_midpoint() {
    let double = |x: f64, y: f64| {
        let dx = x.min(120. - x);
        arc(dx, y, 60.) || leaf(dx, y, 60.)
    };
    assert!(matches!(read(0.024,true,double),Some(Symbol::Hinged(v)) if v.len()==2));
    assert!(read(0., true, |x, y| arc(x, y, 60.) || leaf(x, y, 60.)).is_none());
}

#[test]
fn connected_folds_and_opposed_slider_tracks() {
    let fold = |x: f64, y: f64| {
        (0.0..=120.).contains(&x) && (y - (30. - ((x % 60.) - 30.).abs())).abs() < 1.75
    };
    assert!(matches!(
        read(-0.053, true, fold),
        Some(Symbol::Folding { .. })
    ));
    assert!(read(0., true, |x, y| x < 86. && fold(x, y)).is_none());
    let slide =
        |x: f64, y: f64| (x < 68. && (y - 4.).abs() < 1.1) || (x > 52. && (y + 4.).abs() < 1.1);
    assert!(matches!(
        read(0.042, true, slide),
        Some(Symbol::Sliding { .. })
    ));
}

#[test]
fn ordinary_passage_glass_and_furniture_are_not_doors() {
    for angle in [0., 0.042] {
        assert!(read(angle, true, |_, _| false).is_none());
        assert!(read(angle, true, |_, y| (y.abs() - 4.7).abs() < 1.).is_none());
        assert!(
            read(angle, true, |_, y| (y.abs() - 6.).abs() < 1.
                || y.abs() < 1.)
            .is_none()
        );
        assert!(
            read(angle, true, |x, y| {
                (0.0..=120.).contains(&x) && (y - 56.).abs() < 1.
                    || (0.0..56.).contains(&y) && (x.abs() < 1. || (120. - x).abs() < 1.)
            })
            .is_none()
        );
    }
}

#[test]
fn opposed_rails_without_an_overlap_cannot_be_a_slider() {
    for angle in [0., -0.051, 0.039] {
        for span in [58., 60., 61.] {
            let staggered = |x: f64, y: f64| {
                (x < span && (y - 4.).abs() < 1.1) || (x > 120. - span && (y + 4.).abs() < 1.1)
            };
            assert!(read(angle, true, staggered).is_none());
        }
    }
}

#[test]
fn angular_caps_reduce_only_the_measured_opening_and_never_enter_material() {
    let make = |start: Point, end: Point| RasterBand {
        start,
        end,
        thickness: 10.,
        width_pixels: 50.,
        hatch: None,
        face_source_ids: Default::default(),
        mean_luma: 0.,
        dark_fraction: 1.,
        boundary_coverage: [1., 1.],
    };
    for dy in [0., 0.10, -0.1, 0.75] {
        let bands = [
            make(Point::new(10., 40. + dy), Point::new(110., 40.)),
            make(Point::new(180., 40.), Point::new(280., 40. - dy)),
        ];
        let gap = Gap::between(&bands, [0, 1]).unwrap();
        let result = gap.clear_interval([&bands[0], &bands[1]], 0.2);
        if dy > 0.5 {
            assert!(result.is_none());
            continue;
        }
        let [a, b] = result.unwrap();
        assert!(a.x >= 110. && b.x <= 180.);
        assert_eq!(gap.start, bands[0].end);
        assert_eq!(gap.end, bands[1].start);
        for wall in bands {
            let material = strip(wall.start, wall.end, wall.thickness);
            assert_eq!(
                overlaps(strip(gap.start, gap.end, gap.width), material),
                dy != 0.
            );
            assert!(!overlaps(strip(a, b, gap.width), material));
        }
    }
}
