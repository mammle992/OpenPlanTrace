use super::*;
use crate::semantics::{Dimension, Span, Unit};
fn dim(name: &str, y: f64, scale: f64) -> Dimension {
    Dimension {
        id: name.into(),
        text: "100 mm".into(),
        unit: Unit::Millimeter,
        measured_mm: 100.,
        orientation: None,
        line: Some(Span {
            start: Point::new(0., y),
            end: Point::new(20., y),
        }),
        line_source: Some(format!("{name}-line")),
        text_sources: vec![format!("{name}-text")],
        start_witness: Some(format!("{name}-a")),
        end_witness: Some(format!("{name}-b")),
        drawing_length: Some(20.),
        observed_mm_per_unit: Some(scale),
        calibrated_length_mm: None,
        calibration_relative_error: None,
        evidence: DimensionEvidence::TwoFiniteWitnesses,
        requires_review: true,
    }
}
fn page() -> Page {
    Page {
        finish_history: None,
        pdf_input: None,
        number: 1,
        placement_paint_ids: None,
        placement_polygon_paint_ids: None,
        placement_paint_remainders: vec![],
        white_nested_walls: vec![],
        exterior_white_stock: vec![],
        partition_batt_fragments: vec![],
        terminal_stock: vec![],
        local_stock: vec![],
        stepped_stock: vec![],
        capped_stock: vec![],
        recessed_stock: vec![],
        masked_junction_stock: vec![],
        masked_facade_ends: vec![],
        masked_facade_corners: vec![],
        pocket_door_cuts: vec![],
        short_pocket_cuts: vec![],
        pocket_stock: vec![],
        placement_contact_paint: vec![],
        material_tiles: vec![],
        width: 200.,
        height: 200.,
        units_to_mm: None,
        primitives: vec![],
    }
}
fn go(d: Vec<Dimension>) -> Option<f64> {
    let page = page();
    let s = PageSemantics {
        dimensions: d,
        ..Default::default()
    };
    dimensions(&page.primitives, &s).map(|v| v.0)
}
#[test]
fn corroborating_independent_finite_dimensions_establish_scale() {
    assert_eq!(go(vec![dim("a", 0., 5.), dim("b", 30., 5.)]), Some(5.));
}
#[test]
fn repeated_paint_or_mixed_viewport_scales_do_not_calibrate_page() {
    assert_eq!(go(vec![dim("a", 0., 5.), dim("b", 0., 5.)]), None);
    assert_eq!(go(vec![dim("a", 0., 5.), dim("b", 30., 15.)]), None);
}
const PERMUTATIONS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

#[test]
fn dimension_order_must_not_change_scale_eligibility() {
    let observations = PERMUTATIONS.map(|order| {
        order
            .into_iter()
            .map(|i| dim(["a", "b", "c"][i], i as f64, 5.))
            .collect::<Vec<_>>()
    });
    let old = observations.clone().map(|d| {
        for_revision(
            &[],
            &PageSemantics {
                dimensions: d,
                ..Default::default()
            },
            false,
        )
        .map(|v| v.0)
    });
    assert_eq!(old, [Some(5.), Some(5.), None, None, Some(5.), Some(5.)]);
    assert_eq!(observations.map(go), [None; 6]);
}

fn ink(id: String, shape: Shape) -> Primitive {
    Primitive {
        id,
        layer: Some("A-DIM".into()),
        layer_category_override: None,
        stroke_width: None,
        shape,
    }
}

fn marked_ink(name: &str, label: &str, start: Point, axis: Point, len: f64) -> Vec<Primitive> {
    let normal = Point::new(-axis.y, axis.x);
    let end = start + axis * len;
    let line =
        |suffix: &str, start, end| ink(format!("pdf:{name}:{suffix}"), Shape::Line { start, end });
    let mut paint = vec![
        line("base", start, end),
        ink(
            format!("pdf:{name}:label"),
            Shape::Text {
                at: (start + end) * 0.5 - axis * 8. + normal * 2.,
                value: label.into(),
                height: 8.,
            },
        ),
    ];
    let tick = (axis + normal) * 2.;
    for (i, p) in [start, end].into_iter().enumerate() {
        paint.push(line(
            &format!("witness-{i}"),
            p - normal * 5.,
            p + normal * 5.,
        ));
        paint.push(line(&format!("tick-{i}"), p + tick, p - tick));
    }
    paint
}
fn two_marks(second_ratio: f64) -> Vec<Primitive> {
    let mut ink = marked_ink(
        "a",
        "1 800",
        Point::new(5., 20.),
        Point::new(1., 0.),
        1800. * 72. / 25.4 / 80.,
    );
    ink.extend(marked_ink(
        "b",
        "280 cm",
        Point::new(15., 50.),
        Point::new(0.6, 0.8),
        2800. * 72. / 25.4 / second_ratio,
    ));
    ink
}
fn marked_scale(ink: &[Primitive]) -> Option<(f64, Vec<String>)> {
    let mut s = PageSemantics::default();
    bind_native_dimensions(1, ink, &mut s.dimensions);
    for_scan_revision(ink, &s, 84)
}

#[test]
fn marked_dimensions_displace_false_bindings_and_replay_rotated_evidence() {
    let mut paint = two_marks(80.001);
    let mut cabinet = dim("cabinet", 5., 87.);
    cabinet.text_sources = vec!["pdf:a:label".into()];
    let mut s = PageSemantics {
        dimensions: vec![cabinet],
        ..Default::default()
    };
    assert!(for_scan_revision(&paint, &s, 83).is_none());
    bind_native_dimensions(1, &paint, &mut s.dimensions);
    assert_eq!(s.dimensions.len(), 2);
    assert_eq!(s.dimensions[0].line_source.as_deref(), Some("pdf:a:base"));
    let (k, ids) = dimensions(&paint, &s).unwrap();
    assert_eq!(k, 80. * 25.4 / 72.);
    assert_eq!(ids.len(), 12);
    assert_eq!(ids.iter().filter(|id| id.contains("tick")).count(), 4);
    project_measurements(&mut s, k);
    assert!(
        s.dimensions
            .iter()
            .all(|d| d.calibration_relative_error.unwrap() < 0.00002)
    );
    assert_eq!(for_scan_revision(&paint, &s, 83).unwrap().1.len(), 8);
    paint.reverse();
    for p in &mut paint {
        if let Shape::Line { start, end } = &mut p.shape {
            std::mem::swap(start, end);
        }
    }
    assert_eq!(marked_scale(&paint), Some((k, ids)));
}

#[test]
fn ambiguous_or_incomplete_native_symbols_do_not_supply_an_extra_vote() {
    let paint = two_marks(80.);
    for case in 0..4 {
        let mut bad = paint.clone();
        match case {
            0 => bad.retain(|p| p.id != "pdf:a:tick-1"),
            1 => bad.retain(|p| p.id != "pdf:a:witness-0"),
            2 => bad[3].id.push_str(":clip:1"),
            _ => bad[5].layer = None,
        }
        assert!(marked_scale(&bad).is_none());
    }
    let mut duplicate = paint.clone();
    let mut base = paint[0].clone();
    base.id.push_str(":copy");
    duplicate.push(base);
    assert!(marked_scale(&duplicate).is_none());
    let mut shared = paint;
    shared[7].id = "pdf:a:label".into();
    assert!(marked_scale(&shared).is_none());
}

#[test]
fn manual_warning_uses_independent_marked_scale_without_changing_projection() {
    let mut p = page();
    p.primitives = two_marks(80.);
    let reference = 80. * 25.4 / 72.;
    for (ratio, should_warn) in [
        (1., false),
        (1.005, false),
        (0.995, false),
        (1.0051, true),
        (0.9949, true),
        (1.02, true),
        (2., true),
    ] {
        let manual = reference * ratio;
        let mut s = PageSemantics::default();
        bind_native_dimensions(1, &p.primitives, &mut s.dimensions);
        project_measurements(&mut s, manual);
        let mut warnings = Vec::new();
        check_override(&p, &s, Some(manual), true, &mut warnings, &[]).unwrap();
        assert_eq!(
            warnings.len(),
            usize::from(should_warn),
            "{ratio}: {warnings:?}"
        );
        assert!(
            s.dimensions.iter().all(|d| {
                d.calibrated_length_mm == d.drawing_length.map(|length| length * manual)
            })
        );
    }
}

#[test]
fn unmarked_or_inconsistent_native_readings_keep_ordinary_override_tolerance() {
    let mut p = page();
    let manual = 81. * 25.4 / 72.;
    // Two baselines, but only one still has diagonal ticks.
    let mut incomplete = two_marks(80.);
    incomplete.retain(|p| !p.id.starts_with("pdf:a:tick"));
    for paint in [incomplete, two_marks(81.)] {
        p.primitives = paint;
        let mut warnings = Vec::new();
        check_override(
            &p,
            &PageSemantics::default(),
            Some(manual),
            true,
            &mut warnings,
            &[],
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

#[test]
fn neighboring_ratios_and_conflicting_captions_veto_marked_scale_but_manual_wins() {
    assert!(marked_scale(&two_marks(81.)).is_none());
    let mut p = page();
    p.primitives = two_marks(80.);
    p.primitives.push(ink(
        "ratio".into(),
        Shape::Text {
            at: Point::new(30., 5.),
            value: "Scale 1:81".into(),
            height: 8.,
        },
    ));
    assert!(marked_scale(&p.primitives).is_none());
    let mut s = PageSemantics::default();
    bind_native_dimensions(1, &p.primitives, &mut s.dimensions);
    let manual = 100. * 25.4 / 72.;
    project_measurements(&mut s, manual);
    let mut warnings = Vec::new();
    check_override(&p, &s, Some(manual), true, &mut warnings, &[]).unwrap();
    assert!(
        warnings
            .iter()
            .any(|msg| msg.contains("conflicts with measured dimensions"))
    );
    assert_eq!(
        s.dimensions[0].calibrated_length_mm,
        Some(s.dimensions[0].drawing_length.unwrap() * manual)
    );
}

#[test]
fn actual_extractor_chain_is_stable_under_reordered_paint_and_shifted_labels() {
    // The extractor sorts labels vertically. Moving a label *along* its
    // vertical baseline changes the old first vote without changing a length.
    for first in 0..3 {
        for order in PERMUTATIONS {
            let mut page = page();
            for i in order {
                let x = 20. + i as f64;
                let start = Point::new(x, 20.);
                let end = Point::new(x, 120.);
                let line = if i == 1 {
                    Shape::Line {
                        start: end,
                        end: start,
                    }
                } else {
                    Shape::Line { start, end }
                };
                page.primitives.push(ink(format!("line-{i}"), line));
                page.primitives.push(ink(
                    format!("text-{i}"),
                    Shape::Text {
                        at: Point::new(x, if i == first { 50. } else { 70. }),
                        height: 3.,
                        value: "500 mm".into(),
                    },
                ));
            }
            for y in [20., 120.] {
                page.primitives.push(ink(
                    format!("end-{y}"),
                    Shape::Line {
                        start: Point::new(10., y),
                        end: Point::new(32., y),
                    },
                ));
            }
            let s = crate::semantics::interpret(&page, &[], &[], &[], &[], &[], None);
            assert_eq!(s.dimensions.len(), 3);
            assert!(
                s.dimensions
                    .iter()
                    .all(|d| d.evidence == DimensionEvidence::TwoFiniteWitnesses)
            );
            assert_eq!(
                for_revision(&page.primitives, &s, false).is_some(),
                first != 1
            );
            assert!(dimensions(&page.primitives, &s).is_none());
        }
    }
}

#[test]
fn distinct_sources_and_geometry_are_both_required() {
    let a = dim("a", 0., 5.);
    let b = dim("b", 30., 5.);
    let mut repeated = dim("c", 0., 5.);
    let line = repeated.line.as_mut().unwrap();
    std::mem::swap(&mut line.start, &mut line.end);
    assert_eq!(go(vec![a.clone(), repeated.clone()]), None);
    assert_eq!(go(vec![a.clone(), b.clone(), repeated.clone()]), Some(5.));
    repeated.observed_mm_per_unit = Some(5.01);
    assert_eq!(go(vec![a.clone(), b.clone(), repeated]), None);
    let mut shared = b.clone();
    shared.text_sources = a.text_sources.clone();
    assert_eq!(go(vec![shared, a.clone()]), None);
    let mut chain = b.clone();
    chain.start_witness = a.end_witness.clone();
    assert_eq!(go(vec![chain, a.clone()]), None);
    let mut duplicate = a.clone();
    duplicate.observed_mm_per_unit = Some(5.01);
    for order in PERMUTATIONS {
        let all = [&a, &b, &duplicate];
        assert_eq!(go(order.map(|i| all[i].clone()).to_vec()), None);
    }
    let mut perpendicular = b;
    perpendicular.line = Some(Span {
        start: Point::new(30., 20.),
        end: Point::new(30., 0.),
    });
    assert_eq!(go(vec![perpendicular, a]), Some(5.));
}

#[test]
fn ratio_is_only_a_corroborated_adjustment_and_must_match_every_reading() {
    let scale = 50. * 25.4 / 72.;
    let s = PageSemantics {
        dimensions: vec![dim("a", 0., scale * 0.99), dim("b", 30., scale * 1.005)],
        ..Default::default()
    };
    let title = |id: &str, t: &str| {
        ink(
            id.into(),
            Shape::Text {
                at: Point::new(70., 20.),
                height: 5.,
                value: t.into(),
            },
        )
    };
    for value in ["1:50", "SCALE 1 : 50", "MÅLESTOKK: 1:50", "Skala 1:50"] {
        let labels = [title("ratio", value)];
        assert_eq!(dimensions(&labels, &PageSemantics::default()), None);
        let (k, ids) = dimensions(&labels, &s).unwrap();
        assert_eq!(k, scale);
        assert_eq!(ids.len(), 9);
        assert!(ids.windows(2).all(|w| w[0] < w[1]));
    }
    for bad in [
        "SCALE 1:0",
        "1:5 0",
        "1:50.0.0",
        "MÅLESTOKK 1:NaN",
        "1:-50",
        "1:50 / 1:100",
        "1:5e1",
        "SKALA 1:100",
    ] {
        assert_eq!(dimensions(&[title("bad", bad)], &s), None, "{bad}");
    }
    assert_eq!(
        dimensions(&[title("a", "1:50"), title("b", "1:51")], &s),
        None
    );
    let outside = PageSemantics {
        dimensions: vec![dim("a", 0., scale * 0.969), dim("b", 30., scale * 0.99)],
        ..Default::default()
    };
    assert_eq!(dimensions(&[title("ratio", "1:50")], &outside), None);
}

#[test]
fn exact_three_percent_of_larger_is_inclusive_and_extreme_factors_are_unsafe() {
    for low in [97.0_f64.next_down(), 97., 97.0_f64.next_up()] {
        let ok = low >= 97.;
        assert_eq!(scales_agree(low, 100.), ok);
        assert_eq!(scales_agree(100., low), ok);
        assert_eq!(
            go(vec![dim("a", 0., low), dim("b", 20., 100.)]).is_some(),
            ok
        );
    }
    for k in [
        0.,
        -1.,
        f64::MAX,
        f64::MIN_POSITIVE,
        f64::INFINITY,
        f64::NAN,
    ] {
        assert!(!safe_factor(k, 100., 200.));
    }
}
