use serde_json::Value;
use std::{fs, path::Path, process::Command};

#[test]
fn saved_scan_material_view_matches_scan_export_and_rejects_invalid_archives() {
    let root = std::env::temp_dir().join(format!(
        "opt-material-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fs::create_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../samples/golden/semantic-smoke.dxf");
    let cli = env!("CARGO_BIN_EXE_openplantrace-rs");
    let bundle = root.join("scan");
    let first = Command::new(cli)
        .arg("scan")
        .arg(fixture)
        .arg("--out")
        .arg(&bundle)
        .arg("--material-json")
        .arg(root.join("first.json"))
        .arg("--material-svg")
        .arg(root.join("first.svg"))
        .output()
        .unwrap();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(String::from_utf8_lossy(&first.stdout).contains("ready for placement"));
    let second = Command::new(cli)
        .arg("material-view")
        .arg(bundle.join("scan.json.gz"))
        .arg("--material-json")
        .arg(root.join("saved.json"))
        .arg("--material-svg")
        .arg(root.join("saved.svg"))
        .output()
        .unwrap();
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        fs::read(root.join("first.json")).unwrap(),
        fs::read(root.join("saved.json")).unwrap()
    );
    assert_eq!(
        fs::read(root.join("first.svg")).unwrap(),
        fs::read(root.join("saved.svg")).unwrap()
    );
    let view: Value = serde_json::from_slice(&fs::read(root.join("saved.json")).unwrap()).unwrap();
    assert_eq!(view["schemaVersion"], "openplantrace.rust.material-view.v1");
    assert_eq!(view["pages"][0]["readyWallCount"], 4);
    let verify = |file: &str| {
        Command::new(cli)
            .arg("validate")
            .arg(root.join(file))
            .args(["--deep", "--source-scan"])
            .arg(bundle.join("scan.json"))
            .output()
            .unwrap()
    };
    assert!(verify("saved.json").status.success());
    let mut altered = view.clone();
    altered["pages"][0]["readyWallCount"] = Value::from(5);
    fs::write(
        root.join("edited.json"),
        serde_json::to_vec(&altered).unwrap(),
    )
    .unwrap();
    let rejected = verify("edited.json");
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("differs from the source scan"));
    // This fixture supplies centerlines without measured thickness. Rendering
    // must not turn them into invented filled strips.
    assert!(view["pages"][0]["materials"].as_array().unwrap().is_empty());
    assert!(
        view["pages"][0]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w
                .as_str()
                .is_some_and(|s| s.contains("no measured thickness")))
    );
    assert!(
        fs::read_to_string(root.join("saved.svg"))
            .unwrap()
            .contains("id=\"placement-material\"")
    );
    let mut raw: Value =
        serde_json::from_slice(&fs::read(bundle.join("scan.json")).unwrap()).unwrap();
    raw["schemaVersion"] = "openplantrace.rust.scan.v999".into();
    fs::write(root.join("invalid.json"), serde_json::to_vec(&raw).unwrap()).unwrap();
    let bad = Command::new(cli)
        .arg("material-view")
        .arg(root.join("invalid.json"))
        .arg("--material-svg")
        .arg(root.join("bad.svg"))
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(!root.join("bad.svg").exists());
    let missing_page = Command::new(cli)
        .arg("material-view")
        .arg(bundle.join("scan.json"))
        .arg("--material-svg")
        .arg(root.join("missing.svg"))
        .args(["--page", "3"])
        .output()
        .unwrap();
    assert!(!missing_page.status.success());
    assert!(!root.join("missing.svg").exists());
}
