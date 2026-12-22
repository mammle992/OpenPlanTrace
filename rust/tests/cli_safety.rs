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
fn original_drawing_and_single_page_require_independent_matches_on_replay() {
    let s = Scratch::new();
    s.run(
        &[
            "scan",
            "test.dxf",
            "--json",
            "scan.json",
            "--compact-scan-gzip",
            "scan.json.gz",
            "--integration-json",
            "packet.json",
            "--placement",
            "placement.json",
            "--compact-json",
        ],
        true,
    );
    let mut altered = fs::read(s.0.join("test.dxf")).unwrap();
    altered.push(b'\n');
    fs::write(s.0.join("revision.dxf"), altered).unwrap();
    for artifact in ["scan.json", "scan.json.gz", "packet.json", "placement.json"] {
        for (drawing, page, valid) in [
            ("test.dxf", "1", true),
            ("test.dxf", "2", false),
            ("test.dxf", "0", false),
            ("revision.dxf", "1", false),
            ("missing.dxf", "1", false),
        ] {
            s.run(
                &[
                    "validate",
                    artifact,
                    "--deep",
                    "--source-scan",
                    "scan.json.gz",
                    "--source-file",
                    drawing,
                    "--source-page",
                    page,
                ],
                valid,
            );
        }
    }
}

#[test]
fn conflicting_properties_cannot_be_hidden_by_last_key_wins() {
    let s = Scratch::new();
    s.run(
        &[
            "scan",
            "test.dxf",
            "--json",
            "scan.json",
            "--placement",
            "placement.json",
            "--compact-json",
        ],
        true,
    );
    for name in ["scan.json", "placement.json"] {
        let value = fs::read_to_string(s.0.join(name)).unwrap();
        let duplicate = value.replacen(
            r#""pageNumber":"#,
            r#""page\u004eumber":42,"pageNumber":"#,
            1,
        );
        assert_ne!(value, duplicate);
        fs::write(s.0.join("conflict.json"), duplicate).unwrap();
        s.run(
            &[
                "validate",
                "conflict.json",
                "--deep",
                "--source-scan",
                "scan.json",
            ],
            false,
        );
        if name == "scan.json" {
            s.run(&["validate", "conflict.json", "--deep"], false);
            s.run(
                &[
                    "material-view",
                    "conflict.json",
                    "--material-json",
                    "unsafe.json",
                ],
                false,
            );
            assert!(!s.0.join("unsafe.json").exists());
        }
    }
}

#[test]
fn validation_diagnostics_cannot_be_written_into_missing_inputs() {
    let s = Scratch::new();
    for path in ["missing.json", "./missing.json", "missing.json/error.json"] {
        s.run(&["validate", "missing.json", "--json", path], false);
        assert!(!s.0.join("missing.json").exists());
    }
    s.run(&["scan", "test.dxf", "--json", "scan.json"], true);
    s.run(
        &[
            "validate",
            "scan.json",
            "--source-scan",
            "missing.json",
            "--json",
            "./missing.json",
        ],
        false,
    );
    assert!(!s.0.join("missing.json").exists());
    s.run(
        &[
            "validate",
            "scan.json",
            "--json",
            "first.json",
            "--json",
            "second.json",
        ],
        false,
    );
    assert!(!s.0.join("first.json").exists() && !s.0.join("second.json").exists());
    s.run(
        &["scan", "test.dxf", "--placement", "orphan/placement.json"],
        true,
    );
    s.run(
        &[
            "validate",
            "orphan/placement.json",
            "--json",
            "orphan/scan.json",
        ],
        false,
    );
    assert!(!s.0.join("orphan/scan.json").exists());
    s.run(&["validate", "missing.json", "--json", "error.json"], false);
    let error: Value = serde_json::from_slice(&fs::read(s.0.join("error.json")).unwrap()).unwrap();
    assert_eq!(error["valid"], false);
}

#[cfg(windows)]
#[test]
fn ambiguous_windows_destinations_are_rejected_before_publication() {
    let s = Scratch::new();
    for path in [
        "alias.json.",
        "alias.json ",
        "alias.json:hidden",
        "NUL.json",
        "COM1.txt",
    ] {
        s.run(
            &[
                "scan",
                "test.dxf",
                "--json",
                path,
                "--stage-profile",
                "time.json",
            ],
            false,
        );
        assert!(!s.0.join("alias.json").exists());
        assert!(!s.0.join("time.json").exists());
    }
    s.run(&["scan", "test.dxf", "--out", "bundle."], false);
    assert!(!s.0.join("bundle").exists());
    s.run(
        &[
            "scan",
            "test.dxf",
            "--json",
            "company.json",
            "--stage-profile",
            "time.json",
        ],
        true,
    );
}

#[test]
fn batch_reports_preserve_missing_sources_and_cannot_hide_conflicting_scale() {
    let s = Scratch::new();
    for args in [
        vec!["--json", "missing.pdf"],
        vec!["--markdown", "./missing.pdf"],
        vec!["--json", "missing.pdf/error.json"],
        vec!["--units-to-mm", "10", "--units-to-mm", "9"],
    ] {
        let mut command = vec!["batch", "test.dxf", "missing.pdf", "--out-dir", "out"];
        command.extend(args);
        s.run(&command, false);
        assert!(!s.0.join("missing.pdf").exists());
        assert!(!s.0.join("out").exists());
    }
    s.run(&["batch", "missing.pdf", "--out-dir", "missing.pdf"], false);
    assert!(!s.0.join("missing.pdf").exists());
    s.run(
        &["batch", "test.dxf", "missing.pdf", "--out-dir", "out"],
        false,
    );
    let result: Value =
        serde_json::from_slice(&fs::read(s.0.join("out/batch.json")).unwrap()).unwrap();
    assert_eq!(result["scanned"], 1);
    assert_eq!(result["total"], 2);
    assert_eq!(result["passed"], false);
    assert!(!s.0.join("missing.pdf").exists());
}

#[test]
fn source_scan_must_match_native_and_both_compact_representations() {
    let s = Scratch::new();
    s.run(
        &[
            "scan",
            "test.dxf",
            "--json",
            "native.json",
            "--compact-scan",
            "compact.json",
            "--compact-scan-gzip",
            "compact.json.gz",
            "--placement",
            "placement.json",
        ],
        true,
    );
    // Both are valid native scans of the same bytes. Explicit scale is part
    // of their semantics, even when the input digest and source IDs agree.
    s.run(
        &[
            "scan",
            "test.dxf",
            "--units-to-mm",
            "3.125",
            "--json",
            "rescaled.json",
        ],
        true,
    );
    s.run(&["validate", "rescaled.json", "--deep"], true);
    for artifact in [
        "native.json",
        "compact.json",
        "compact.json.gz",
        "placement.json",
    ] {
        for source in ["native.json", "compact.json.gz"] {
            s.run(
                &["validate", artifact, "--deep", "--source-scan", source],
                true,
            );
        }
        s.run(
            &[
                "validate",
                artifact,
                "--source-scan",
                "rescaled.json",
                "--deep",
            ],
            false,
        );
        s.run(
            &["validate", artifact, "--source-scan", "missing.json"],
            false,
        );
    }
    s.run(
        &[
            "validate",
            "compact.json",
            "--source-scan",
            "rescaled.json",
            "--source-scan",
            "native.json",
        ],
        false,
    );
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
