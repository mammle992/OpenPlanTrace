//! Consumer checks exercise the real selected-page importer and integration
//! export. The second sheet has a different axis direction and equal bounds.
#[path = "../examples/review_boundary.rs"]
mod review_boundary;

use lopdf::{Document, Stream, dictionary};
use openplantrace_rs::{export, model::Options, pipeline};
use review_boundary::review;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

#[test]
fn local_measurement_can_veto_a_conflicting_page_override() {
    // An override may hide an otherwise corroborated room scale. Compare
    // unscaled room evidence independently. Printed labels alone do not vote.
    let mut local = json!({"rooms":[{"printedAreaSquareMeters":34.6,
        "millimetersPerDrawingUnit":17.638888889,"scaleBasis":"DimensionAndPrintedAreas"}]});
    assert!(review_boundary::check_room_scales(&local, 10.).is_err());
    assert!(review_boundary::check_room_scales(&local, 17.64).is_ok());
    local["sourceNetAreas"] = json!([{"millimetersPerDrawingUnit":35.2778}]);
    assert!(review_boundary::check_room_scales(&local, 17.64).is_err());
}

struct Sample(PathBuf);
impl Drop for Sample {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Sample {
    fn new() -> Self {
        let mut doc = Document::with_version("1.7");
        let root = doc.new_object_id();
        let mut kids = vec![];
        // Six finite solids with a folded door and three glazing rails.
        let ink = b"0 G 0.6 w
            30 25 m 110 25 l S 30 35 m 110 35 l S 110 25 m 110 35 l S
            190 25 m 330 25 l S 190 35 m 330 35 l S 190 25 m 190 35 l S
            25 30 m 25 250 l S 35 30 m 35 250 l S
            325 30 m 325 250 l S 335 30 m 335 250 l S
            30 245 m 235 245 l S 30 255 m 235 255 l S 235 245 m 235 255 l S
            290 245 m 330 245 l S 290 255 m 330 255 l S 290 245 m 290 255 l S
            0.25 w 235 247 m 290 247 l S 235 250 m 290 250 l S 235 253 m 290 253 l S
            110 30 m 130 54 l 150 30 l 170 54 l 190 30 l S";
        for turn in [0, 180] {
            let contents = doc.add_object(Stream::new(dictionary! {}, ink.to_vec()));
            kids.push(doc.add_object(dictionary!{
                "Type"=>"Page", "Parent"=>root, "Rotate"=>turn, "Contents"=>contents,
                "Resources"=>dictionary!{}, "MediaBox"=>vec![0.into(),0.into(),360.into(),280.into()]
            }).into());
        }
        doc.objects.insert(
            root,
            dictionary! {"Type"=>"Pages","Kids"=>kids,"Count"=>2}.into(),
        );
        let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>root});
        doc.trailer.set("Root", catalog);
        let mut bytes = vec![];
        doc.save_to(&mut bytes).unwrap();
        // Parallel tests can share one clock tick on Windows.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "review-{}-{}-{}.pdf",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        use std::io::Write;
        fs::File::create_new(&path)
            .unwrap()
            .write_all(&bytes)
            .unwrap();
        Self(path)
    }
    fn packet(&self, factor: Option<f64>) -> Value {
        let scan = pipeline::scan_file_with_profiles_on_page(
            &self.0,
            &Options::default(),
            factor,
            &[],
            &[],
            Some(2),
        )
        .unwrap();
        export::validate(&scan).unwrap();
        export::integration::project(&scan).unwrap()
    }
}

#[test]
fn verified_axes_remain_proposals_without_holes_net_or_heated_area() {
    let sample = Sample::new();
    let packet = sample.packet(Some(10.));
    let p = &packet["pages"][0];
    assert_eq!(p["physicalBarriers"].as_array().unwrap().len(), 6);
    assert_eq!(p["hostWalls"]["attachments"].as_array().unwrap().len(), 2);
    assert_eq!(
        p["roomReconstruction"]["rooms"].as_array().unwrap().len(),
        1
    );
    let r = &p["roomReconstruction"]["rooms"][0];
    assert_eq!(r["areaDrawingUnitsSquared"], 66000.);
    for key in ["holes", "netAreaSquareMeters", "heatedAreaSquareMeters"] {
        assert!(r.get(key).is_none());
    }
    let proposal = review(&sample.0, &packet, 2, Some(10.)).unwrap();
    assert!(proposal.contains("Review only") && proposal.contains("Hole coverage unknown"));
    assert!(proposal.contains("No authority to cut walls"));
    assert!(proposal.contains("2 proposed gaps"));
    assert!(proposal.contains("6.6") && proposal.contains("source net m² null"));
    let unscaled = sample.packet(None);
    assert!(
        review(&sample.0, &unscaled, 2, None)
            .unwrap_err()
            .contains("calibration")
    );
    assert!(review(&sample.0, &packet, 2, Some(20.)).is_err());
    assert!(review(&sample.0, &packet, 2, Some(f64::MAX)).is_err());
}

#[test]
fn digest_alone_cannot_authorize_different_geometry_or_a_false_approval() {
    let sample = Sample::new();
    let packet = sample.packet(Some(10.));
    assert!(review(&sample.0, &packet, 1, Some(10.)).is_err());
    // A wrong page with the same dimensions and a genuine file digest.
    let mut wrong = packet.clone();
    wrong["pages"][0]["pageNumber"] = json!(1);
    wrong["pages"][0]["pageIndex"] = json!(0);
    assert!(review(&sample.0, &wrong, 1, Some(10.)).is_err());
    for (field, bad) in [
        ("/schemaVersion", json!("incompatible")),
        ("/sourceSha256", json!("0".repeat(64))),
        ("/pages/0/origin", json!("BottomLeft")),
        ("/pages/0/yAxis", json!("Up")),
        ("/pages/0/physicalBarriers/0/thickness", json!(-5.)),
        ("/pages/0/physicalBarriers/0/sourceIds", json!([])),
        ("/pages/0/hostWalls/attachments/0/width", json!(100.)),
        ("/pages/0/roomReconstruction/rooms/0/polygon", json!([])),
        (
            "/pages/0/roomReconstruction/rooms/0/requiresReview",
            json!(false),
        ),
        ("/readyForUnattendedPlacement", json!(true)),
    ] {
        let mut bad_packet = packet.clone();
        *bad_packet.pointer_mut(field).unwrap() = bad;
        assert!(
            review(&sample.0, &bad_packet, 2, Some(10.)).is_err(),
            "{field}"
        );
    }
    let mut forged = packet.clone();
    forged["pages"][0]["roomReconstruction"]["rooms"][0]["netAreaSquareMeters"] = json!(6.6);
    assert!(review(&sample.0, &forged, 2, Some(10.)).is_err());
}
