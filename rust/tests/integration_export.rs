use lopdf::{Document, Stream, dictionary};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, process::Command};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// The selected source page has a non-zero crop, a quarter turn and a different
// display size from the first page. Its identity must survive single-page export.
#[test]
fn integration_packet_is_bound_to_the_input_page_and_validated_projection() {
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "opt-integration-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    let dir = &scratch.0;
    fs::create_dir(dir).unwrap();
    let mut pdf = Document::with_version("1.7");
    let parent = pdf.new_object_id();
    let mut kids = Vec::new();
    for rotation in [0, 90] {
        let id = pdf.add_object(Stream::new(
            dictionary! {},
            b"0 G 1 w 30 50 m 210 50 l 210 110 l S".to_vec(),
        ));
        let page = pdf.add_object(dictionary! {
            "Type"=>"Page", "Parent"=>parent, "Contents"=>id, "Rotate"=>rotation,
            "Resources"=>dictionary!{},
            "MediaBox"=>vec![0.into(),0.into(),400.into(),350.into()],
            "CropBox"=>vec![20.into(),40.into(),320.into(),240.into()]
        });
        kids.push(page.into());
    }
    pdf.objects.insert(
        parent,
        dictionary! {
            "Type"=>"Pages","Kids"=>kids,"Count"=>2
        }
        .into(),
    );
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>parent});
    pdf.trailer.set("Root", catalog);
    let mut bytes = vec![];
    pdf.save_to(&mut bytes).unwrap();
    fs::write(dir.join("drawing.pdf"), &bytes).unwrap();
    let digest = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_openplantrace-rs"))
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap()
    };
    let scan = [
        "scan",
        "drawing.pdf",
        "--scan-page",
        "2",
        "--units-to-mm",
        "20",
        "--json",
        "scan.json",
        "--integration-json",
        "packet.json",
        "--compact-json",
    ];
    let output = run(&scan);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stored = fs::read(dir.join("packet.json")).unwrap();
    let packet: Value = serde_json::from_slice(&stored).unwrap();
    assert_eq!(packet["schemaVersion"], "openplantrace.integration.v1");
    assert_eq!(packet["sourceSha256"], digest);
    assert_eq!(packet["pages"].as_array().unwrap().len(), 1);
    let p = &packet["pages"][0];
    assert_eq!(p["pageIndex"], 1);
    assert_eq!(p["pageNumber"], 2);
    assert_eq!(p["frame"], "CroppedRotatedPdfPoints");
    assert_eq!(p["width"].as_f64(), Some(200.));
    assert_eq!(p["height"].as_f64(), Some(300.));
    assert_eq!(p["unitsToMillimeters"].as_f64(), Some(20.));
    assert_eq!(p["requiresCalibration"], false);
    assert_eq!(p["origin"], "TopLeft");
    assert_eq!(p["requiresReview"], true);
    assert_eq!(packet["readyForUnattendedPlacement"], false);
    let verify = |file: &str| run(&["validate", file, "--source-scan", "scan.json", "--deep"]);
    let result = verify("packet.json");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for (path, value) in [
        ("/sourceSha256", json!("f".repeat(64))),
        ("/pages/0/pageIndex", json!(0)),
        ("/pages/0/hostWalls/addsWallMaterial", json!(true)),
        ("/pages/0/unitsToMillimeters", json!(1.)),
        ("/readyForUnattendedPlacement", json!(true)),
    ] {
        let mut copy = packet.clone();
        *copy.pointer_mut(path).unwrap() = value;
        fs::write(dir.join("edited.json"), serde_json::to_vec(&copy).unwrap()).unwrap();
        assert!(!verify("edited.json").status.success(), "{path}");
    }
    let mut again = scan;
    again[7] = "other.json";
    assert!(!run(&again).status.success());
    assert!(!dir.join("other.json").exists());
    assert_eq!(fs::read(dir.join("packet.json")).unwrap(), stored);
}
