//! Hand-derived checks, independent of wall selection. The same asymmetric
//! source points must survive extraction, displayed pixels and page selection.
use lopdf::{Document, Stream, dictionary};
use openplantrace_rs::{
    export,
    input::{self, DrawingFormat, raster::render::Renderer},
    model::{Options, Point, Shape},
    pipeline,
};
use std::{fs, path::PathBuf};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn scratch(ext: &str, bytes: &[u8]) -> Scratch {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Windows can return the same clock tick to multiple tests and even
    // consecutive calls in one test. Keep create_new's no-overwrite guard.
    let path = std::env::temp_dir().join(format!(
        "opt-scale-{}-{}-{}.{ext}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut file = fs::File::create_new(&path).unwrap();
    let guard = Scratch(path);
    file.write_all(bytes).unwrap();
    guard
}

fn sheets(turn: i64) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"
    });
    let form = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form",
        "BBox"=>vec![0.into(),0.into(),40.into(),50.into()],
        "Matrix"=>vec![(-1).into(),0.into(),0.into(),1.into(),110.into(),10.into()]},
        b"5 8 m 35 48 l S".to_vec(),
    ));
    let stamp = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>1,"Height"=>1,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        vec![0],
    ));
    let mut kids = vec![];
    for (second, k) in [(false, 2), (true, 10)] {
        let mut content = format!(
            "0 G 0 g 0.5 w -15 -5 m 85 -5 l S -15 -10 m -15 0 l S 85 -10 m 85 0 l S
             BT /F 4 Tf 33 -2 Td ({} mm) Tj ET
             0 28 m 0 68 l S -5 28 m 5 28 l S -5 68 m 5 68 l S
             BT /F 4 Tf 3 48 Td ({} mm) Tj ET\n",
            100 * k,
            40 * k
        );
        if second {
            content.push_str("q 1 0 0 1 10 15 cm /Mirror Do Q q 8 0 0 10 -22 82 cm /Stamp Do Q");
        }
        let stream = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let crop = if second {
            [-40, -30, 160, 110]
        } else {
            [-60, -50, 160, 110]
        };
        let page = doc.add_object(dictionary! {
            "Type"=>"Page","Parent"=>pages,"Contents"=>stream,"Rotate"=>if second {turn} else {0},
            "MediaBox"=>vec![(-72).into(),(-60).into(),180.into(),122.into()],
            "CropBox"=>crop.into_iter().map(lopdf::Object::from).collect::<Vec<_>>(),
            "Resources"=>dictionary!{"Font"=>dictionary!{"F"=>font},
                "XObject"=>dictionary!{"Mirror"=>form,"Stamp"=>stamp}}
        });
        kids.push(page.into());
    }
    doc.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>2,"Kids"=>kids}.into(),
    );
    let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", root);
    let mut bytes = vec![];
    doc.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn page_selects_the_display_while_scan_page_limits_extraction() {
    use std::process::Command;
    let file = scratch("pdf", &sheets(90));
    let run = |flag: &str| {
        let json = Scratch(file.0.with_extension(format!("{flag}.json")));
        let svg = Scratch(file.0.with_extension(format!("{flag}.svg")));
        let output = Command::new(env!("CARGO_BIN_EXE_openplantrace-rs"))
            .arg("scan")
            .arg(&file.0)
            .args([flag, "2", "--json"])
            .arg(&json.0)
            .arg("--svg")
            .arg(&svg.0)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            fs::read_to_string(&svg.0)
                .unwrap()
                .contains("viewBox=\"0 0 140 200\"")
        );
        serde_json::from_slice::<serde_json::Value>(&fs::read(&json.0).unwrap()).unwrap()
    };
    let all = run("--page");
    let one = run("--scan-page");
    assert_eq!(all["pages"].as_array().unwrap().len(), 2);
    assert_eq!(one["pages"].as_array().unwrap().len(), 1);
    assert_eq!(one["pages"][0]["pageNumber"], 2);
    assert_eq!(all["pages"][1], one["pages"][0]);
}

#[test]
fn mirrored_form_negative_crop_and_stamp_agree_with_rotated_pixels() {
    for turn in [0, 90, 180, 270] {
        let bytes = sheets(turn);
        let pdf = input::load_bytes(DrawingFormat::Pdf, &bytes).unwrap();
        let page = &pdf.pages[1];
        let display = |u: f64, v: f64| match turn {
            0 => Point::new(u, 140. - v),
            90 => Point::new(v, u),
            180 => Point::new(200. - u, v),
            _ => Point::new(140. - v, 200. - u),
        };
        // Form flips X, then translates by (110,10). Parent adds (10,15).
        // Relative to the crop the points are (155,63) and (125,103).
        let start = display(155., 63.);
        let end = display(125., 103.);
        assert!(
            page.primitives
                .iter()
                .any(|p| matches!(p.shape, Shape::Line{start:a,end:b} if a==start && b==end)),
            "wrong nested line, turn {turn}"
        );
        assert_eq!(start.distance(end), 50.);
        let center = display(22., 117.);
        assert!(
            page.primitives
                .iter()
                .any(|p| matches!(p.shape,Shape::Image{min,max} if (min+max)*0.5==center)),
            "wrong image placement, turn {turn}"
        );
        let renderer = Renderer::new(&bytes).unwrap();
        let image = renderer.render(1, 400).unwrap();
        assert_eq!(
            (page.width, page.height),
            renderer.page_dimensions(1).unwrap()
        );
        assert_eq!(
            (image.width, image.height),
            ((page.width * 2.) as usize, (page.height * 2.) as usize)
        );
        let gray =
            |p: Point| image.rgba[((p.y * 2.) as usize * image.width + (p.x * 2.) as usize) * 4];
        assert_eq!(gray(center), 0);
        assert_eq!(gray(display(33., 117.)), 255);
        // Invert actual pixel center without using the forward mapping.
        let Shape::Image { min, max } = page
            .primitives
            .iter()
            .find(|p| matches!(p.shape, Shape::Image { .. }))
            .unwrap()
            .shape
        else {
            unreachable!()
        };
        let p = (min + max) * 0.5;
        let source_center = match turn {
            0 => Point::new(p.x - 40., 110. - p.y),
            90 => Point::new(p.y - 40., p.x - 30.),
            180 => Point::new(160. - p.x, p.y - 30.),
            _ => Point::new(160. - p.y, 110. - p.x),
        };
        assert_eq!(source_center, Point::new(-18., 87.));
    }
}

#[test]
fn pure_raster_page_keeps_unknown_scale_until_explicit_override() {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let image = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>2,"Height"=>2,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        vec![255, 0, 255, 255],
    ));
    let stream = doc.add_object(Stream::new(
        dictionary! {},
        b"q 160 0 0 90 0 0 cm /Im Do Q".to_vec(),
    ));
    let page = doc.add_object(dictionary! {
        "Type"=>"Page", "Parent"=>pages, "Contents"=>stream,
        "MediaBox"=>vec![0.into(),0.into(),160.into(),90.into()],
        "Resources"=>dictionary!{"XObject"=>dictionary!{"Im"=>image}}
    });
    doc.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![page.into()]}.into(),
    );
    let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", root);
    let mut bytes = vec![];
    doc.save_to(&mut bytes).unwrap();
    let raw = input::load_bytes(DrawingFormat::Pdf, &bytes).unwrap();
    assert_eq!(
        raw.pages[0].pdf_input.as_ref().unwrap().route,
        input::raster::PdfRoute::Raster
    );
    let opts = Options::default();
    let unknown = pipeline::scan_document(raw.clone(), &opts, None, true).unwrap();
    let manual = pipeline::scan_document(raw, &opts, Some(3.), true).unwrap();
    assert_eq!(unknown.pages[0].units_to_millimeters, None);
    assert_eq!(manual.pages[0].units_to_millimeters, Some(3.));
    assert_eq!(
        manual.pages[0].scale_source.as_deref(),
        Some("ExplicitOverride")
    );
    assert_eq!(
        manual.pages[0].primitives.len(),
        unknown.pages[0].primitives.len()
    );
    export::validate(&unknown).unwrap();
    export::validate(&manual).unwrap();
}

#[test]
fn selected_original_sheet_matches_full_scan_without_double_scaling() {
    let file = scratch("pdf", &sheets(90));
    let opts = Options::default();
    let full = pipeline::scan_file(&file.0, &opts, None).unwrap();
    let single =
        pipeline::scan_file_with_profiles_on_page(&file.0, &opts, None, &[], &[], Some(2)).unwrap();
    assert_eq!(full.pages.len(), 2);
    assert_eq!(single.pages.len(), 1);
    let page = &single.pages[0];
    assert_eq!(page.page_number, 2);
    assert_eq!((page.width, page.height), (140., 200.));
    assert_eq!(full.pages[0].units_to_millimeters, Some(2.));
    assert_eq!(page.units_to_millimeters, Some(10.));
    assert_eq!(page.calibration_source_ids.len(), 8);
    assert!(page.calibration_source_ids.windows(2).all(|w| w[0] < w[1]));
    for source in &page.calibration_source_ids {
        assert_eq!(
            page.primitives.iter().filter(|p| p.id == *source).count(),
            1
        );
    }
    assert_eq!(
        page.scale_source.as_deref(),
        Some("AgreeingFiniteDimensions")
    );
    assert_eq!(full.source_sha256, single.source_sha256);
    assert_eq!(
        serde_json::to_value(&full.pages[1]).unwrap(),
        serde_json::to_value(page).unwrap()
    );
    assert!(export::svg(page, false).contains("viewBox=\"0 0 140 200\""));
    let packet = export::integration::project(&single).unwrap();
    assert_eq!(packet["pages"][0]["pageIndex"], 1);
    assert_eq!(packet["pages"][0]["unitsToMillimeters"], 10.);
    export::validate(&full).unwrap();
    export::validate(&single).unwrap();
    let forced = pipeline::scan_file(&file.0, &opts, Some(50.)).unwrap();
    for p in &forced.pages {
        assert_eq!(p.units_to_millimeters, Some(50.));
        assert_eq!(p.scale_source.as_deref(), Some("ExplicitOverride"));
        assert!(
            p.warnings
                .iter()
                .any(|w| w.contains("conflicts with measured dimensions"))
        );
    }
    let mut tamper = single;
    let p = &mut tamper.pages[0];
    let label = &p.semantics.dimensions[0].text_sources[0];
    let primitive = p.primitives.iter_mut().find(|q| q.id == *label).unwrap();
    let Shape::Text { value, .. } = &mut primitive.shape else {
        panic!()
    };
    *value = "900 mm".into();
    assert!(export::validate(&tamper).is_err());
}

#[test]
fn dxf_model_units_explicit_conflict_and_unknown_handoff() {
    let lines = "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nA-WALL\n10\n-12\n20\n-34\n11\n18\n21\n6\n0\nENDSEC\n0\nEOF\n";
    let model = format!("0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n5\n0\nENDSEC\n{lines}");
    let opts = Options::default();
    let file = scratch("dxf", model.as_bytes());
    let scan = pipeline::scan_file(&file.0, &opts, None).unwrap();
    let page = &scan.pages[0];
    assert_eq!(page.scale_source.as_deref(), Some("InputModelUnits"));
    let k = page.units_to_millimeters.unwrap();
    assert_eq!(k, 10.);
    let Shape::Line { start, end } = page.primitives[0].shape else {
        panic!()
    };
    assert_eq!((start, end), (Point::new(20., 60.), Point::new(50., 20.)));
    assert_eq!(start.distance(end) * k, 500.);
    assert_eq!(
        ((end.x - start.x) * (start.y - end.y)) * k * k / 1_000_000.,
        0.12
    );
    let svg = export::svg(page, false);
    assert!(
        svg.contains("x1=\"20\" y1=\"60\" x2=\"50\" y2=\"20\"")
            || svg.contains("x1=\"50\" y1=\"20\" x2=\"20\" y2=\"60\""),
        "{svg}"
    );
    let overridden = pipeline::scan_file(&file.0, &opts, Some(1.)).unwrap();
    assert_eq!(overridden.pages[0].units_to_millimeters, Some(1.));
    assert!(
        overridden.pages[0]
            .warnings
            .iter()
            .any(|w| w.contains("declared input model units"))
    );
    for unsafe_k in [
        0.,
        -1.,
        f64::MAX,
        f64::MIN_POSITIVE,
        f64::INFINITY,
        f64::NAN,
    ] {
        assert!(pipeline::scan_file(&file.0, &opts, Some(unsafe_k)).is_err());
    }
    let unknown = scratch("dxf", lines.as_bytes());
    let scan = pipeline::scan_file(&unknown.0, &opts, None).unwrap();
    let packet = export::integration::project(&scan).unwrap();
    assert_eq!(packet["pages"][0]["requiresCalibration"], true);
    assert!(packet["pages"][0]["unitsToMillimeters"].is_null());
}
