use super::*;
fn rail(v: bool, c: f64, lo: f64, hi: f64) -> Rail {
    Rail { v, c, lo, hi }
}

#[test]
fn corner_requires_a_measured_return_and_overlapping_backing() {
    let mut info: crate::input::raster::PdfInput = serde_json::from_value(serde_json::json!({
        "analysisRevision":1,"route":"raster","vectorPrimitiveCount":0,
        "sourceImageIds":["img"],"imageCoverage":1.0,"renderWidth":600,"renderHeight":600,
        "threshold":174,"rasterSourceIds":[],"bands":[]
    }))
    .unwrap();
    let p = [
        ("outer", rail(true, 100., 100., 219.)),
        ("inner", rail(true, 110., 80., 210.)),
    ];
    let lines = [
        ("return", rail(false, 208., 110., 214.)),
        ("extra", rail(true, 112., -80., 200.)),
        ("anchor", rail(false, -80., 112., 168.)),
    ];
    assert!(
        corner(p, &lines, 1., &info).is_none(),
        "unpaired annotation"
    );
    info.bands.push(crate::input::raster::RasterBand {
        start: Point::new(140., 214.),
        end: Point::new(175., 214.),
        face_source_ids: ["return".into(), "face".into()],
        thickness: 12.,
        width_pixels: 12.,
        dark_fraction: 0.72,
        mean_luma: 69.,
        boundary_coverage: [1., 1.],
        hatch: None,
    });
    let (r, _) = corner(p, &lines, 1., &info).unwrap();
    assert_eq!((r.lo, r.hi), (100., 207.));
    for i in 0..lines.len() {
        let mut missing = lines.to_vec();
        missing.remove(i);
        assert!(
            corner(p, &missing, 1., &info).is_none(),
            "missing source {i}"
        );
    }
    info.bands[0].boundary_coverage[1] = 0.85;
    assert!(corner(p, &lines, 1., &info).is_none(), "erased outer face");
}

#[test]
fn tee_needs_both_inner_edges_outer_face_and_branch() {
    let p = [
        ("a", rail(true, 10., 0., 135.)),
        ("b", rail(true, 20., 0., 110.)),
    ];
    let lines = [
        ("left", rail(false, 0., -50., 10.)),
        ("right", rail(false, 0., 20., 100.)),
        ("rear", rail(false, -10., -30., 100.)),
        ("branch", rail(false, 110., 20., 90.)),
    ];
    let (r, ids) = tee(p, &lines, 1.).unwrap();
    assert_eq!((r.lo, r.hi, ids.len()), (2., 108., 4));
    for i in 0..lines.len() {
        let mut missing = lines.to_vec();
        missing.remove(i);
        assert!(tee(p, &missing, 1.).is_none());
    }
    let mut glazing = lines.to_vec();
    glazing.push(("jamb", rail(true, 25., 3., 100.)));
    assert!(tee(p, &glazing, 1.).is_none(), "elevation mullion");
}

#[test]
fn split_face_only_places_the_first_common_section() {
    let p = [
        ("a", rail(false, 10., 0., 260.)),
        ("b", rail(false, 20., -15., 200.)),
    ];
    let lines = [
        ("step", rail(false, 22., 140., 260.)),
        ("near", rail(true, 260., -50., 10.)),
        ("far", rail(true, 260., 22., 80.)),
        ("jamb", rail(false, 9., -3., 40.)),
        ("plate", rail(false, 19., -15., 25.)),
    ];
    let (r, ids) = split(p, &lines, 1.).unwrap();
    assert_eq!((r.lo, r.hi, ids.len()), (30., 200., 5));
    for i in 0..lines.len() {
        let mut missing = lines.to_vec();
        missing.remove(i);
        assert!(split(p, &missing, 1.).is_none(), "witness {i}");
    }
    let mut broken = lines;
    broken[0].1.lo = 170.;
    assert!(split(p, &broken, 1.).is_none(), "insufficient shared rail");
}
#[test]
fn band_elbow_requires_outer_extensions() {
    let make = |start: Point, end: Point| crate::input::raster::RasterBand {
        start,
        end,
        face_source_ids: ["a".into(), "b".into()],
        hatch: None,
        width_pixels: 16.,
        dark_fraction: 0.45,
        mean_luma: 140.,
        thickness: 10.,
        boundary_coverage: [1., 1.],
    };
    let a = make(Point::new(95., 10.), Point::new(95., 110.));
    let b = make(Point::new(25., 5.), Point::new(90., 5.));
    let p = [
        ("inner", rail(true, 90., 10., 110.)),
        ("outer", rail(true, 100., 0., 130.)),
    ];
    let q = [
        ("outer", rail(false, 0., 0., 100.)),
        ("inner", rail(false, 10., 25., 90.)),
    ];
    let [r, s] = elbow(p, &a, q, &b, 0.5).unwrap();
    assert_eq!((r.lo, r.hi, s.lo, s.hi), (10., 104., 31., 90.));
    let mut open = p;
    open[1].1.hi = 110.;
    assert!(
        elbow(open, &a, q, &b, 0.5).is_none(),
        "frame without rear extension"
    );
    let mut misaligned = q;
    misaligned[0].1.hi = 90.;
    assert!(elbow(p, &a, misaligned, &b, 0.5).is_none(), "corner gap");
}
