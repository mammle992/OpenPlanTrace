use super::*;
use serde_json::json;

fn source(id: &str, shape: Shape) -> Primitive {
    Primitive {
        id: id.into(),
        shape,
        layer: None,
        stroke_width: None,
        layer_category_override: None,
    }
}

fn image(w: f64, h: f64) -> Primitive {
    source(
        "bitmap",
        Shape::Image {
            min: Point::new(0., 0.),
            max: Point::new(w, h),
        },
    )
}

fn line(id: &str, x: f64, y: f64, u: f64, v: f64) -> Primitive {
    source(
        id,
        Shape::Line {
            start: Point::new(x, y),
            end: Point::new(u, v),
        },
    )
}

fn metadata(w: usize, h: usize) -> PdfInput {
    serde_json::from_value(json!({
        "route":"mixed", "analysisRevision":2, "vectorPrimitiveCount":1,
        "sourceImageIds":["bitmap"], "imageCoverage":1.,
        "renderWidth":w,"renderHeight":h,"threshold":174,
        "rasterSourceIds":[], "bands":[]
    }))
    .unwrap()
}

#[test]
fn mixed_text_excludes_the_same_underlying_pixels_after_turning_the_page() {
    let mut original = vec![];
    for turn in 0..4 {
        let mut info = metadata(400, 400);
        info.mask_quarter_turns = turn;
        let mut at = Point::new(80., 105.);
        for _ in 0..turn {
            at = Point::new(400. - at.y, at.x);
        }
        let text = source(
            "caption",
            Shape::Text {
                at,
                height: 10.,
                value: "dimension".into(),
            },
        );
        let pixels = support::eligible(&info, &[image(400., 400.), text], 400., 400.).unwrap();
        if turn == 0 {
            assert!(!pixels[100 * 400 + 150]);
            assert!(pixels[150 * 400 + 100]);
            original = pixels;
        } else {
            for (i, &px) in original.iter().enumerate() {
                assert_eq!(px, pixels[rotation::index(i, 400, 400, turn as u8)]);
            }
        }
    }
}

#[test]
fn mixed_replay_requires_original_image_pixels_and_opposite_faces() {
    let mut info = metadata(300, 300);
    let mut sources = vec![
        image(300., 300.),
        line("native", 10., 5., 20., 5.),
        line("raster:a", 15., 100., 270., 100.),
        line("raster:b", 15., 110., 270., 110.),
    ];
    info.raster_source_ids = vec!["raster:a".into(), "raster:b".into()];
    info.bands.push(RasterBand {
        start: Point::new(15., 105.),
        end: Point::new(270., 105.),
        face_source_ids: ["raster:a".into(), "raster:b".into()],
        hatch: None,
        thickness: 10.,
        width_pixels: 10.,
        dark_fraction: 1.,
        mean_luma: 50.,
        boundary_coverage: [1., 1.],
    });
    let check = |info: &PdfInput, sources: &[Primitive]| validate(info, sources, 300., 300.);
    check(&info, &sources).unwrap();
    info.bands[0].start = Point::new(270., 105.);
    info.bands[0].end = Point::new(15., 105.);
    check(&info, &sources).unwrap();
    info.bands[0].face_source_ids.swap(0, 1);
    assert!(check(&info, &sources).is_err());
    info.bands[0].face_source_ids.swap(0, 1);
    let valid_second = sources[3].shape.clone();
    sources[3].shape = sources[2].shape.clone();
    assert!(check(&info, &sources).is_err());
    sources[3].shape = valid_second;
    sources[1] = line("native", 25., 105., 220., 105.);
    assert!(
        check(&info, &sources)
            .unwrap_err()
            .contains("local image support")
    );
    // An older scan cannot activate new recovery rules by keeping the mixed label.
    info.analysis_revision = 1;
    assert!(!info.allows_raster_recovery());
    check(&info, &sources).unwrap();
}

#[test]
fn mixed_frame_survey_must_be_entirely_clear_of_native_ink() {
    let mut info = metadata(500, 400);
    let mut sources = vec![image(500., 400.), line("native", 5., 8., 60., 8.)];
    for (x, y, u, v) in [
        (42., 35., 130., 35.),
        (210., 35., 442., 35.),
        (42., 320., 300., 320.),
        (380., 320., 442., 320.),
        (41., 36., 41., 319.),
        (443., 36., 443., 319.),
    ] {
        let a = Point::new(x, y);
        let b = Point::new(u, v);
        let face_source_ids = [-5., 5.].map(|d| {
            let id = format!("raster:trace:outline:{}", sources.len());
            let normal = if x == u {
                Point::new(d, 0.)
            } else {
                Point::new(0., d)
            };
            sources.push(source(
                &id,
                Shape::Line {
                    start: a + normal,
                    end: b + normal,
                },
            ));
            id
        });
        info.bands.push(RasterBand {
            start: a,
            end: b,
            face_source_ids,
            thickness: 10.,
            width_pixels: 10.,
            dark_fraction: 0.,
            mean_luma: 255.,
            boundary_coverage: [1., 1.],
            hatch: None,
        });
    }
    for (id, y) in FRAME_RAILS.into_iter().zip([32., 35.]) {
        sources.push(line(id, 136.4, y, 203.6, y));
    }
    info.raster_source_ids = sources[2..].iter().map(|p| p.id.clone()).collect();
    info.raster_source_ids.sort();
    let check = |info: &PdfInput, sources: &[Primitive], version| {
        validate_for_revision(info, sources, 500., 400., version)
    };
    check(&info, &sources, 84).unwrap();
    assert!(check(&info, &sources, 83).is_err());
    // Neither wall face is covered. This native stroke crosses the gap.
    sources[1] = line("native", 170., 25., 170., 45.);
    assert!(
        check(&info, &sources, 84)
            .unwrap_err()
            .contains("mixed raster survey")
    );
    // A separate line within the enclosure must not be used to imply an
    // unoccluded plan either.
    sources[1] = line("native", 260., 110., 300., 110.);
    assert!(check(&info, &sources, 84).is_err());
}

#[test]
fn image_scaling_uses_short_axis_roundoff_in_both_directions() {
    for (w, h, x, y) in [
        (2200., 200., 3200, 290),
        (500., 101., 1024, 206),
        (842., 1191., 2262, 3200),
    ] {
        assert!(render_scale_matches(w, h, x, y));
        assert!(render_scale_matches(h, w, y, x));
        if w > h {
            assert!(!render_scale_matches(w, h, x, y - 2));
            assert!(!render_scale_matches(h, w, y - 2, x));
        }
    }
    assert!(!render_scale_matches(0., 10., 1, 10));
}

fn receipt(w: usize, h: usize) -> RasterHingedDoorReceipt {
    RasterHingedDoorReceipt {
        vertical: false,
        rough_jambs: [0, 1],
        cross: [0, 1],
        leaf: [1, 1],
        hinge_at_high: false,
        opens_high: false,
        patch: RasterCoursePatch {
            bounds: [0, 0, w as u32, h as u32],
            luma: vec![234; w * h],
            neutral_ink: vec![false; w * h],
        },
    }
}

#[test]
fn cumulative_door_and_course_payloads_never_evict_earlier_pages() {
    let mut sheet = metadata(600, 600);
    sheet.raster_hinged_doors.push(receipt(120, 116));
    sheet
        .raster_interrupted_courses
        .push(RasterInterruptedCourseReceipt {
            turn_band_index: 0,
            near_band_index: 1,
            far_band_index: 2,
            core_patches: vec![receipt(57, 57).patch; 3],
            stop_patch: receipt(55, 60).patch,
        });
    let original = sheet.clone();
    let samples = 120 * 116 + 3 * 57 * 57 + 55 * 60;
    let mut remaining = DOCUMENT_SAMPLE_LIMIT;
    for page in 1..=20 {
        charge_evidence(&mut remaining, page, &sheet).unwrap();
        assert_eq!(remaining, DOCUMENT_SAMPLE_LIMIT - (page as usize) * samples);
        let mut single = DOCUMENT_SAMPLE_LIMIT;
        charge_evidence(&mut single, page, &sheet).unwrap();
        assert_eq!(single, DOCUMENT_SAMPLE_LIMIT - samples);
        assert_eq!(sheet, original);
    }
    let mut remaining = samples - 1;
    let message = charge_evidence(&mut remaining, 21, &sheet).unwrap_err();
    assert!(
        message.contains("21")
            && message.contains("interrupted course")
            && message.contains("--scan-page")
    );
    assert_eq!(remaining, samples - 1);
    assert_eq!(sheet, original);
    let mut remaining = samples;
    charge_evidence(&mut remaining, 1, &sheet).unwrap();
    assert_eq!(remaining, 0);
    let mut changed = sheet;
    changed.raster_hinged_doors[0].patch.neutral_ink.pop();
    assert!(charge_evidence(&mut remaining, 1, &changed).is_err());
}

#[test]
fn mixed_exclusion_is_local_to_ink_and_preserves_native_sources() {
    let (w, h) = (600, 400);
    let info = metadata(w, h);
    let mut sources = vec![image(600., 400.)];
    let mut pixels = vec![255u8; w * h * 4];
    let paint = |buf: &mut [u8], x0: usize, y0: usize, x1: usize, y1: usize| {
        for y in y0..y1 {
            for x in x0..x1 {
                buf[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(58);
            }
        }
    };
    paint(&mut pixels, 30, 80, 250, 92);
    paint(&mut pixels, 300, 80, 560, 92);
    paint(&mut pixels, 90, 180, 100, 365);
    let run = |sources: &[Primitive], pixels: &[u8]| {
        let m = support::eligible(&info, sources, 600., 400.).unwrap();
        extract::extract_with_residual_hatch(w, h, pixels, 600., 400., Some(&m), true, true, false)
            .unwrap()
    };
    let original = run(&sources, &pixels);
    assert!(original.bands.len() >= 3);
    let mut rule = line("dimension", 10., 10., 55., 10.);
    rule.stroke_width = Some(2.);
    sources.push(rule);
    // A hidden line remains in the native display list but has no painted pixels.
    assert_eq!(run(&sources, &pixels).bands, original.bands);
    paint(&mut pixels, 10, 9, 55, 11);
    sources.push(source(
        "title",
        Shape::Polyline {
            points: vec![
                Point::new(430., 310.),
                Point::new(580., 310.),
                Point::new(580., 376.),
                Point::new(430., 376.),
            ],
            closed: true,
            filled: false,
        },
    ));
    paint(&mut pixels, 430, 309, 580, 311);
    sources.push(source(
        "text",
        Shape::Text {
            at: Point::new(451., 333.),
            height: 11.,
            value: "A1".into(),
        },
    ));
    paint(&mut pixels, 452, 323, 467, 332);
    assert_eq!(run(&sources, &pixels).bands, original.bands);
    // A vector wall over an identical raster wall has only its vector owner.
    sources.push(source(
        "partition",
        Shape::Polyline {
            points: vec![
                Point::new(90., 180.),
                Point::new(100., 180.),
                Point::new(100., 365.),
                Point::new(90., 365.),
            ],
            closed: true,
            filled: true,
        },
    ));
    let covered = run(&sources, &pixels);
    assert!(!covered.bands.iter().any(|b| b.start.x == b.end.x));
    assert!(
        covered
            .bands
            .iter()
            .all(|b| b.end.x <= 250. || b.start.x >= 300.)
    );
    // A cross-plan annotation withholds only the affected interval.
    let mut cross = line("grid", 150., 10., 150., 355.);
    cross.stroke_width = Some(2.);
    sources.push(cross);
    paint(&mut pixels, 149, 10, 151, 355);
    let crossed = run(&sources, &pixels);
    assert!(
        crossed
            .bands
            .iter()
            .any(|b| b.start.x >= 300. && b.end.x > 550.)
    );
    assert!(
        crossed
            .bands
            .iter()
            .any(|b| b.start.x <= 31. && b.end.x > 130.)
    );
    assert!(
        crossed
            .bands
            .iter()
            .any(|b| b.start.x > 150. && b.end.x >= 245. && b.end.x <= 251.)
    );
    assert!(
        crossed
            .bands
            .iter()
            .all(|b| b.end.x <= 150. || b.start.x >= 150.)
    );
    assert_eq!(sources.last().unwrap().stroke_width, Some(2.));
}

#[test]
fn slanted_annotations_do_not_black_out_their_entire_bounding_box() {
    let info = metadata(500, 500);
    let mut sources = vec![image(500., 500.), line("diagonal", 5., 5., 495., 495.)];
    let forward = support::eligible(&info, &sources, 500., 500.).unwrap();
    assert!(forward[130 * 500 + 350] && forward[351 * 500 + 130]);
    assert!(!forward[130 * 500 + 130]);
    sources[1] = line("diagonal", 495., 495., 5., 5.);
    assert_eq!(
        forward,
        support::eligible(&info, &sources, 500., 500.).unwrap()
    );
    let mut proof = info;
    proof.raster_hinged_doors.push(receipt(120, 116));
    assert!(support::validate(&proof, &sources, 500., 500.).is_err());
}
