//! Disposable public DXF and CLI outputs only.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "safety-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../samples/golden/semantic-smoke.dxf");
        fs::copy(source, scratch.0.join("test.dxf")).unwrap();
        scratch
    }

    fn run(&self, args: &[&str], expected: bool) {
        let output = Command::new(env!("CARGO_BIN_EXE_openplantrace-rs"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            expected,
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!fs::read_dir(&self.0).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".openplantrace-")
        }));
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn draft_never_overwrites_a_scan_or_publishes_only_one_of_two_reports() {
    let s = Scratch::new();
    s.run(&["scan", "test.dxf", "--json", "scan.json"], true);
    let scan = s.0.join("scan.json");
    let bytes = fs::read(&scan).unwrap();
    let alias = s.0.join("alias.json");
    if fs::hard_link(&scan, &alias).is_err() {
        // Some sandboxed volumes forbid creating hard links.
        fs::copy(&scan, &alias).unwrap();
    }
    let draft = |output: &str, review: &str, ok| {
        s.run(
            &[
                "benchmark-draft",
                "scan.json",
                "--source-path",
                "test.dxf",
                "--json",
                output,
                "--review-markdown",
                review,
            ],
            ok,
        )
    };
    for path in [
        "scan.json",
        "./scan.json",
        "alias.json",
        "review.md",
        "./review.md",
    ] {
        draft(path, "review.md", false);
        assert_eq!(fs::read(&scan).unwrap(), bytes);
        assert!(!s.0.join("review.md").exists());
    }
    #[cfg(windows)]
    draft("REVIEW.MD", "review.md", false);
    draft("reports/manifest.json", "reports/review.md", true);
    assert!(s.0.join("reports/review.md").is_file());
    assert!(s.0.join("reports/manifest.json").is_file());
    s.run(
        &["schema", "benchmark-manifest", "--json", "scan.json"],
        false,
    );
    assert_eq!(fs::read(scan).unwrap(), bytes);
}

#[test]
fn scan_and_material_view_preflight_all_destinations_before_publication() {
    let s = Scratch::new();
    let original = fs::read(s.0.join("test.dxf")).unwrap();
    s.run(
        &[
            "scan",
            "test.dxf",
            "--out",
            "bundle",
            "--json",
            "./test.dxf",
        ],
        false,
    );
    assert_eq!(fs::read(s.0.join("test.dxf")).unwrap(), original);
    assert!(!s.0.join("bundle").exists());
    s.run(
        &[
            "scan",
            "test.dxf",
            "--out",
            "bundle",
            "--json",
            "bundle/scan.json",
            "--material-json",
            "bundle/material.json",
        ],
        true,
    );
    let scan = s.0.join("bundle/scan.json");
    let saved = fs::read(&scan).unwrap();
    s.run(
        &[
            "material-view",
            "bundle/scan.json",
            "--material-svg",
            "wall.svg",
            "--material-json",
            "bundle/scan.json",
        ],
        false,
    );
    assert_eq!(fs::read(&scan).unwrap(), saved);
    assert!(!s.0.join("wall.svg").exists());
    s.run(
        &[
            "material-view",
            "bundle/scan.json",
            "--material-svg",
            "wall.svg",
            "--material-json",
            "./wall.svg",
        ],
        false,
    );
    assert!(!s.0.join("wall.svg").exists());
    s.run(
        &[
            "material-view",
            "bundle/scan.json",
            "--material-svg",
            "wall.svg",
            "--material-json",
            "wall.json",
        ],
        true,
    );
    assert_eq!(
        fs::read(s.0.join("wall.json")).unwrap(),
        fs::read(s.0.join("bundle/material.json")).unwrap()
    );
    assert!(s.0.join("wall.svg").is_file());
}

#[test]
fn stage_profile_conflicts_cannot_publish_a_bundle() {
    let s = Scratch::new();
    for dest in [
        "bundle",
        "bundle/scan.json",
        "bundle/scan.json.gz",
        "bundle/connections.json",
        "bundle/walls.svg",
        "test.dxf",
        "explicit.json",
    ] {
        s.run(
            &[
                "scan",
                "test.dxf",
                "--out",
                "bundle",
                "--json",
                "explicit.json",
                "--stage-profile",
                dest,
            ],
            false,
        );
        assert!(!s.0.join("bundle").exists(), "{dest}");
        assert!(!s.0.join("explicit.json").exists(), "{dest}");
    }
    s.run(
        &["scan", "missing.dxf", "--stage-profile", "timing.json"],
        false,
    );
    assert!(!s.0.join("timing.json").exists());
    for (root, dest) in [
        ("bundle", "bundle/extra/timing.json"),
        ("bundle2", "other/timing.json"),
    ] {
        s.run(
            &["scan", "test.dxf", "--out", root, "--stage-profile", dest],
            true,
        );
        assert!(s.0.join(root).join("scan.json").is_file());
        let profile: Value = serde_json::from_slice(&fs::read(s.0.join(dest)).unwrap()).unwrap();
        assert_eq!(
            profile["schemaVersion"],
            "openplantrace.rust.stage-profile.v1"
        );
        let wall = profile["wallNs"].as_u64().unwrap();
        let spans = profile["spans"].as_array().unwrap();
        assert!(!spans.is_empty());
        for span in spans {
            let end = span["endNs"].as_u64().unwrap();
            assert!(span["startNs"].as_u64().unwrap() <= end && end <= wall);
        }
    }
}
