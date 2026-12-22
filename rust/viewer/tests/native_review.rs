//! Independent HTTP contracts for the Rust-owned material review and downloads.
use openplantrace_rs::{
    export, input,
    model::{Options, Point, Primitive, Scan, Shape},
    pipeline,
    placement::WallReason,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Server {
    process: Child,
    address: String,
}

impl Server {
    fn start() -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_openplantrace-viewer"))
            .args(["--port", "0", "--root"])
            .arg(fixtures())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut announcement = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut announcement)
            .unwrap();
        let address = announcement
            .trim()
            .strip_prefix("OpenPlanTrace Viewer at http://")
            .expect("viewer announces its ephemeral loopback address")
            .to_owned();
        Self { process, address }
    }

    fn request(&self, method: &str, path: &str, headers: &str, body: &[u8]) -> Response {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n",
            self.address,
            body.len()
        )
        .unwrap();
        stream.write_all(body).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        let mut lines = head.lines();
        let status = lines.next().unwrap().split_whitespace().nth(1).unwrap();
        let headers = lines
            .map(|line| {
                let (key, value) = line.split_once(':').unwrap();
                (key.to_ascii_lowercase(), value.trim().to_owned())
            })
            .collect();
        Response {
            status: status.parse().unwrap(),
            headers,
            body: body.to_owned(),
        }
    }

    fn get(&self, path: &str) -> Response {
        self.request("GET", path, "", &[])
    }

    fn upload(&self, name: &str, bytes: &[u8]) -> Response {
        let mut body = format!(
            "--native-review-test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n--native-review-test--\r\n");
        self.request(
            "POST",
            "/review/upload",
            "Content-Type: multipart/form-data; boundary=native-review-test\r\n",
            &body,
        )
    }

    fn open(&self, name: &str, bytes: &[u8]) -> String {
        let response = self.upload(name, bytes);
        assert_eq!(response.status, 303, "{}", response.body);
        let location = response.header("location");
        assert!(location.starts_with("/review/"));
        location.to_owned()
    }

    fn json(&self, path: &str) -> Value {
        let response = self.get(path);
        assert_eq!(response.status, 200, "{}", response.body);
        assert_eq!(response.header("content-type"), "application/json");
        serde_json::from_str(&response.body).unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct Response {
    status: u16,
    headers: BTreeMap<String, String>,
    body: String,
}

impl Response {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", String::as_str)
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/golden")
}

fn drawing() -> Vec<u8> {
    std::fs::read(fixtures().join("semantic-smoke.dxf")).unwrap()
}

fn saved_scan(page_numbers: &[u32], empty: bool) -> Scan {
    let mut document = input::load_bytes(input::DrawingFormat::Dxf, &drawing()).unwrap();
    let template = document.pages.remove(0);
    document.pages = page_numbers
        .iter()
        .map(|&number| {
            let mut page = template.clone();
            page.number = number;
            if empty {
                page.primitives.clear();
                page.placement_paint_ids = None;
                page.units_to_mm = None;
            }
            page
        })
        .collect();
    if empty {
        document
            .warnings
            .push("<script>warning & \"quoted\"</script>".into());
    }
    let scan = pipeline::scan_document(document, &Options::default(), None, false).unwrap();
    export::validate(&scan).unwrap();
    scan
}

fn painted_scan() -> Scan {
    // The independent placement fixture supplies a finite painted body, both
    // outlines and a cap, with separate door context; no private PDF is used.
    let mut document = input::load_bytes(input::DrawingFormat::Dxf, &drawing()).unwrap();
    let at = |x, y| Point::new(300. + x, 300. + y);
    let primitive = |id: &str, layer: Option<&str>, shape| Primitive {
        id: id.into(),
        layer: layer.map(str::to_owned),
        layer_category_override: None,
        stroke_width: None,
        shape,
    };
    let line = |id, layer, start, end| primitive(id, layer, Shape::Line { start, end });
    let page = &mut document.pages[0];
    page.width = 1000.;
    page.height = 1000.;
    page.units_to_mm = None;
    page.placement_paint_ids = Some(vec!["paint".into()]);
    page.primitives = vec![
        primitive(
            "paint",
            Some("A-WALL"),
            Shape::Polyline {
                points: vec![at(0., 0.), at(80., 0.), at(80., 10.), at(0., 10.)],
                closed: true,
                filled: true,
            },
        ),
        line("face-a", Some("A-WALL"), at(0., 0.), at(80., 0.)),
        line("face-b", Some("A-WALL"), at(-10., 10.), at(80., 10.)),
        line("cap", Some("A-WALL"), at(80., 0.), at(80., 10.)),
        line("long-reference-a", None, at(-20., 0.), at(100., 0.)),
        line("long-reference-b", None, at(-20., 10.), at(100., 10.)),
        line("door-host", Some("A-WALL"), at(100., 40.), at(170., 40.)),
        primitive(
            "swing",
            Some("A-DOOR"),
            Shape::Arc {
                center: at(120., 40.),
                radius: 20.,
                start_angle: std::f64::consts::FRAC_PI_2,
                sweep: -std::f64::consts::FRAC_PI_2,
            },
        ),
        line("open-leaf", Some("A-DOOR"), at(120., 40.), at(120., 60.)),
        line("jamb-a", Some("A-DOOR"), at(120., 38.), at(120., 42.)),
        line("jamb-b", Some("A-DOOR"), at(140., 38.), at(140., 42.)),
    ];
    let scan = pipeline::scan_document(document, &Options::default(), None, true).unwrap();
    export::validate(&scan).unwrap();
    assert!(
        scan.pages[0]
            .placement_decisions
            .as_ref()
            .unwrap()
            .iter()
            .any(|decision| decision.reason == WallReason::IndependentlyOutlinedPaintedBody)
    );
    scan
}

#[test]
fn wrong_pdf_for_saved_scan_does_not_replace_the_validated_export() {
    let server = Server::start();
    let url = server.open("test.dxf", &drawing());
    let saved = server.get(&format!("{url}/scan.json")).body;
    let packet = server.json(&format!("{url}/integration.json"));
    let body = format!(
        "--pair\r\nContent-Disposition: form-data; name=\"file\"; filename=\"scan.json\"\r\n\r\n{saved}\r\n--pair\r\nContent-Disposition: form-data; name=\"source\"; filename=\"other.pdf\"\r\n\r\n%PDF-1.7\n%%EOF\r\n--pair--\r\n"
    );
    let response = server.request(
        "POST",
        "/review/upload",
        "Content-Type: multipart/form-data; boundary=pair\r\n",
        body.as_bytes(),
    );
    assert_eq!(response.status, 422, "{}", response.body);
    assert!(response.body.contains("does not match"));
    assert_eq!(server.json(&format!("{url}/integration.json")), packet);
    let reopened = server.open("scan.json", saved.as_bytes());
    assert_eq!(server.json(&format!("{reopened}/integration.json")), packet);
}

#[test]
fn native_upload_displays_material_and_downloads_a_replayable_archive() {
    let server = Server::start();
    let home = server.get("/");
    assert_eq!(home.status, 200);
    assert!(home.body.contains("action=\"/review/upload\""));
    assert!(home.body.contains("href=\"/legacy\""));
    let url = server.open("<script>&'scan.dxf", &drawing());
    let html = server.get(&url);
    assert_eq!(html.status, 200);
    assert!(html.body.contains("&lt;script&gt;&amp;&#39;scan.dxf"));
    assert!(!html.body.contains("<script>"));
    assert!(html.body.contains("Review required"));
    assert!(
        html.header("content-security-policy")
            .contains("default-src 'none'")
    );
    assert_eq!(html.header("cache-control"), "no-store");

    let archive = server.get(&format!("{url}/scan.json"));
    assert_eq!(archive.status, 200);
    assert_eq!(
        archive.header("content-disposition"),
        "attachment; filename=\"scan.json\""
    );
    let scan: Scan = serde_json::from_str(&archive.body).unwrap();
    export::validate(&scan).unwrap();
    assert!(!scan.pages[0].primitives.is_empty());
    let expected = pipeline::scan_file(
        &fixtures().join("semantic-smoke.dxf"),
        &Options::default(),
        None,
    )
    .unwrap();
    assert!(html.body.contains("Download host walls for review"));
    assert_eq!(
        server.json(&format!("{url}/integration.json")),
        export::integration::project(&expected).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&scan).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
    assert_eq!(
        server.json(&format!("{url}/placement.json")),
        export::placement(&scan)
    );

    let material = server.json(&format!("{url}/materials.json"));
    assert_eq!(
        material["schemaVersion"],
        "openplantrace.rust.material-view.v1"
    );
    assert_eq!(material["sourceScanSchemaVersion"], scan.schema_version);
    assert_eq!(material["engineVersion"], scan.engine_version);
    let page = &material["pages"][0];
    assert_eq!(page["readyWallCount"], 4);
    assert_eq!(page["evidenceOnlyWallCount"], 2);
    let parts = page["materials"].as_array().unwrap();
    assert!(
        parts.is_empty(),
        "zero-thickness centerlines cannot supply material"
    );
    assert!(
        page["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("no measured thickness"))
    );
    assert!(html.body.contains("no measured thickness"));
    let svg = server.get(&format!("{url}/material.svg"));
    assert_eq!(svg.status, 200);
    assert_eq!(svg.header("content-type"), "image/svg+xml");
    assert_eq!(
        svg.header("content-disposition"),
        "attachment; filename=\"material.svg\""
    );
    assert_eq!(svg.body.matches("data-material-id=").count(), parts.len());
    assert_eq!(
        svg.body.matches("data-opening-id=").count(),
        page["openings"].as_array().unwrap().len()
    );
    assert!(html.body.contains(&svg.body));
    let inline = server.get(&format!("{url}/material.svg?inline=true"));
    assert_eq!(inline.body, svg.body);
    assert_eq!(inline.header("content-disposition"), "");
    assert_eq!(server.get(&format!("{url}/source.pdf")).status, 404);
}

#[test]
fn supported_painted_body_is_present_in_material_json_svg_and_html() {
    let server = Server::start();
    let expected = painted_scan();
    let url = server.open("painted.json", &serde_json::to_vec(&expected).unwrap());
    let restored: Scan = serde_json::from_value(server.json(&format!("{url}/scan.json"))).unwrap();
    export::validate(&restored).unwrap();
    assert_eq!(
        serde_json::to_value(&restored).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
    assert_eq!(
        server.json(&format!("{url}/placement.json")),
        export::placement(&expected)
    );
    let material = server.json(&format!("{url}/materials.json"));
    let page = &material["pages"][0];
    let parts = page["materials"].as_array().unwrap();
    assert!(!parts.is_empty());
    let painted_id = &expected.pages[0]
        .placement_decisions
        .as_ref()
        .unwrap()
        .iter()
        .find(|decision| decision.reason == WallReason::IndependentlyOutlinedPaintedBody)
        .unwrap()
        .wall_id;
    assert!(parts.iter().any(|part| {
        part["wallIds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id == painted_id)
    }));
    let svg = server.get(&format!("{url}/material.svg"));
    assert_eq!(svg.status, 200);
    assert_eq!(svg.body.matches("data-material-id=").count(), parts.len());
    assert_eq!(
        svg.body.matches("data-opening-id=").count(),
        page["openings"].as_array().unwrap().len()
    );
    let html = server.get(&url);
    assert_eq!(html.status, 200);
    assert!(html.body.contains(&svg.body));
}

#[test]
fn saved_scans_keep_their_original_sparse_page_inventory() {
    let server = Server::start();
    for numbers in [vec![3], vec![2, 5]] {
        let scan = saved_scan(&numbers, false);
        let url = server.open("sparse.json", &serde_json::to_vec(&scan).unwrap());
        let archive = server.json(&format!("{url}/scan.json"));
        assert_eq!(archive, serde_json::to_value(&scan).unwrap());
        let material = server.json(&format!("{url}/materials.json"));
        let actual: Vec<_> = material["pages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["pageNumber"].as_u64().unwrap() as u32)
            .collect();
        assert_eq!(actual, numbers);
        for &number in &numbers {
            let html = server.get(&format!("{url}?page={number}"));
            assert_eq!(html.status, 200);
            assert!(html.body.contains(&format!(
                "<option value=\"{number}\" selected>Original page {number}</option>"
            )));
            assert!(
                html.body
                    .contains(&format!("Placement material · original page {number}"))
            );
            let svg = server.get(&format!("{url}/material.svg?page={number}"));
            assert_eq!(svg.status, 200);
            assert!(
                svg.body
                    .contains(&format!("aria-label=\"Placement material, page {number}\""))
            );
            assert!(html.body.contains(&svg.body));
        }
        assert_eq!(server.get(&format!("{url}?page=1")).status, 404);
        assert_eq!(
            server.get(&format!("{url}/material.svg?page=1")).status,
            404
        );
        let default_page = server.get(&url);
        assert!(default_page.body.contains(&format!(
            "Placement material · original page {}",
            numbers[0]
        )));
    }
}

#[test]
fn failed_upload_preserves_current_review_and_replacement_expires_old_downloads() {
    let server = Server::start();
    let old = server.open("first.dxf", &drawing());
    let saved = server.get(&format!("{old}/scan.json")).body;
    let failed = server.upload(
        "view.json",
        br#"{"schemaVersion":"openplantrace.rust.viewer.v1","pages":[]}"#,
    );
    assert_eq!(failed.status, 422);
    assert!(failed.body.contains("full source evidence"));
    assert_eq!(server.get(&old).status, 200);
    assert_eq!(server.get(&format!("{old}/scan.json")).body, saved);
    let new = server.open("second.dxf", &drawing());
    assert_ne!(new, old);
    assert_eq!(server.get(&old).status, 404);
    assert_eq!(server.get(&format!("{old}/scan.json")).status, 404);
    assert_eq!(server.get(&new).status, 200);
    let home = server.get("/");
    assert!(home.body.contains("second.dxf"));
    assert!(!home.body.contains("first.dxf"));
}

#[test]
fn zero_ready_and_unresolved_scale_remain_explicit_review_states() {
    let server = Server::start();
    let scan = saved_scan(&[3], true);
    let url = server.open("empty.json", &serde_json::to_vec(&scan).unwrap());
    assert_eq!(server.get(&format!("{url}/integration.json")).status, 404);
    assert!(
        !server
            .get(&url)
            .body
            .contains("Download host walls for review")
    );
    let html = server.get(&url);
    assert_eq!(html.status, 200);
    assert!(html.body.contains("0 ready walls"));
    assert!(html.body.contains("No wall material qualified"));
    assert!(html.body.contains("Reject and Checked are notes only"));
    assert!(html.body.contains("Zoomable placement drawing"));
    assert!(html.body.contains("Review required"));
    assert!(html.body.contains("Scale unresolved"));
    assert!(!html.body.contains("Placement ready"));
    assert!(
        html.body
            .contains("&lt;script&gt;warning &amp; &quot;quoted&quot;&lt;/script&gt;")
    );
    assert!(!html.body.contains("<script>"));
    let material = server.json(&format!("{url}/materials.json"));
    assert_eq!(material["pages"][0]["readyWallCount"], 0);
    assert!(
        material["pages"][0]["materials"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let placement = server.json(&format!("{url}/placement.json"));
    assert_eq!(placement["pages"][0]["readyForUnattendedPlacement"], false);
    let restored: Scan = serde_json::from_value(server.json(&format!("{url}/scan.json"))).unwrap();
    export::validate(&restored).unwrap();
    assert_eq!(restored.warnings, scan.warnings);
}

fn send_form(server: &Server, url: &str, params: &[(&str, &[u8])]) -> Response {
    let mut payload = vec![];
    for (key, bytes) in params {
        let filename = match *key {
            "file" => "; filename=\"archive.json\"",
            "source" => "; filename=\"renamed.pdf\"",
            "record" => "; filename=\"notes.json\"",
            _ => "",
        };
        payload.extend_from_slice(
            format!(
                "--opt-note\r\nContent-Disposition: form-data; name=\"{key}\"{filename}\r\n\r\n"
            )
            .as_bytes(),
        );
        payload.extend_from_slice(bytes);
        payload.extend_from_slice(b"\r\n");
    }
    payload.extend_from_slice(b"--opt-note--\r\n");
    server.request(
        "POST",
        url,
        "Content-Type: multipart/form-data; boundary=opt-note\r\n",
        &payload,
    )
}
#[test]
fn practice_plan_runs_the_real_scanner_and_cannot_replace_an_active_review() {
    let server = Server::start();
    let home = server.get("/");
    assert!(home.body.contains("Try practice plan"));
    assert!(home.body.contains("Restoring a saved scan?"));
    let route = "/review/upload";
    let practice: [(&str, &[u8]); 2] = [("replace", b"none"), ("practice", b"framed")];
    let mixed = [practice[0], practice[1], ("file", b"also.json".as_slice())];
    assert_eq!(send_form(&server, route, &mixed).status, 400);
    let sample = send_form(&server, route, &practice);
    assert_eq!(sample.status, 303, "{}", sample.body);
    let url = sample.header("location");
    let page = server.get(url);
    assert!(page.body.contains("11 ready walls") && page.body.contains("2 opening observations"));
    let before = server.json(&format!("{url}/placement.json"));
    assert_eq!(before["pages"][0]["barriers"].as_array().unwrap().len(), 11);
    assert!(
        before["pages"][0]["openings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["kind"] == "Window")
    );
    let next = server.get("/");
    assert!(next.body.contains("Replace and review") && next.body.contains("Download native scan"));
    assert!(!next.body.contains("Try practice plan"));
    assert_eq!(send_form(&server, route, &practice).status, 409);
    assert_eq!(before, server.json(&format!("{url}/placement.json")));
}

#[test]
fn browser_upload_errors_have_a_route_back_to_the_active_review() {
    let server = Server::start();
    let current = server.open("current.dxf", &drawing());
    let bad = b"--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"bad.json\"\r\n\r\n{\r\n--test--\r\n";
    let headers = "Accept: text/html,application/xhtml+xml\r\nContent-Type: multipart/form-data; boundary=test\r\n";
    assert_eq!(
        server
            .request("POST", "/review/upload", headers, bad)
            .status,
        409
    );
    let id = current.trim_start_matches("/review/");
    let mut payload =
        format!("--test\r\nContent-Disposition: form-data; name=\"replace\"\r\n\r\n{id}-0\r\n")
            .into_bytes();
    payload.extend_from_slice(bad);
    let error = server.request("POST", "/review/upload", headers, &payload);
    assert_eq!(error.status, 422);
    assert!(error.header("content-type").starts_with("text/html"));
    assert!(error.body.contains("Return to the start screen"));
    assert_eq!(server.get(&current).status, 200);
    assert!(
        server
            .upload("bad.json", b"{")
            .header("content-type")
            .starts_with("application/json")
    );
}

#[test]
fn corrected_copy_is_revisioned_replayable_and_separate_from_the_original() {
    let server = Server::start();
    let url = server.open("source.dxf", &drawing());
    let editor = format!("{url}/edit");
    let original = server.get(&format!("{url}/scan.json")).body;
    let placement = server.get(&format!("{url}/placement.json")).body;
    assert!(server.get(&url).body.contains("Edit plan"));
    let picker = server.get(&format!("{editor}?page=1&revision=0&tool=addWall&x=18&y=9"));
    assert_eq!(picker.status, 200, "{}", picker.body);
    assert!(picker.body.contains("Pick the end point"));
    assert!(!picker.body.contains("<script"));
    let scale: [(&str, &[u8]); 5] = [
        ("revision", b"0"),
        ("page", b"1"),
        ("action", b"measureScale"),
        ("millimeters", b"1000"),
        ("drawingLength", b"20"),
    ];
    let edit = send_form(&server, &editor, &scale);
    assert_eq!(edit.status, 303, "{}", edit.body);
    assert_eq!(send_form(&server, &editor, &scale).status, 409);
    assert_eq!(
        server
            .get(&format!("{editor}?page=1&revision=0&focus=0"))
            .status,
        409
    );
    assert_eq!(
        server
            .get(&format!("{url}/corrected.json?revision=0"))
            .status,
        409
    );
    let corrected = format!("{url}/corrected.json?revision=1");
    assert_eq!(server.request("HEAD", &corrected, "", &[]).status, 200);
    assert_eq!(server.upload("replacement.dxf", &drawing()).status, 409);
    let pending = server.get("/");
    assert!(pending.body.contains("Download corrected JSON"));
    assert!(!pending.body.contains("Replace and review"));
    let exported = server.json(&corrected);
    assert!(server.get("/").body.contains("Replace and review"));
    assert_eq!(exported["reviewRevision"], 1);
    assert_eq!(exported["pages"][0]["unitsToMillimeters"], 50.);
    assert!(exported["pages"][0]["placementRoomReconstruction"]["rooms"].is_array());
    assert!(server.get(&editor).body.contains("50.000000 mm"));
    assert_eq!(server.get(&format!("{url}/scan.json")).body, original);
    assert_eq!(server.get(&format!("{url}/placement.json")).body, placement);
    let token = format!("{}-0-1", url.trim_start_matches("/review/"));
    let next = send_form(
        &server,
        "/review/upload",
        &[("replace", token.as_bytes()), ("file", original.as_bytes())],
    );
    assert_eq!(next.status, 303, "{}", next.body);
    let resume = format!("{}/edit", next.header("location"));
    let restore = |v: &Value| {
        send_form(
            &server,
            &resume,
            &[
                ("action", b"restore"),
                ("page", b"1"),
                ("revision", b"0"),
                ("record", &serde_json::to_vec(v).unwrap()),
            ],
        )
    };
    let mut altered = exported.clone();
    altered["pages"][0]["unitsToMillimeters"] = serde_json::json!(999.);
    assert_eq!(restore(&altered).status, 422);
    let mut wrong_revision = exported.clone();
    wrong_revision["reviewRevision"] = serde_json::json!(2);
    assert_eq!(restore(&wrong_revision).status, 422);
    assert_eq!(exported["contentSha256"].as_str().unwrap().len(), 64);
    let restored = restore(&exported);
    assert_eq!(restored.status, 303, "{}", restored.body);
    assert_eq!(restore(&exported).status, 409);
    assert_eq!(
        server.json(&format!(
            "{}/corrected.json?revision=1",
            next.header("location")
        )),
        exported
    );
    let undo = send_form(
        &server,
        &resume,
        &[("action", b"undo"), ("page", b"1"), ("revision", b"1")],
    );
    assert_eq!(undo.status, 303);
    assert!(server.get(&resume).body.contains("Revision 2 · 0"));
}

#[test]
fn practice_door_close_to_the_corner_preserves_both_original_junctions() {
    let server = Server::start();
    let response = send_form(
        &server,
        "/review/upload",
        &[("replace", b"none"), ("practice", b"framed")],
    );
    let url = response.header("location");
    let before = server.json(&format!("{url}/placement.json"));
    let corners = &before["pages"][0]["cornerJunctions"];
    assert_eq!(corners.as_array().unwrap().len(), 2);
    let change = send_form(
        &server,
        &format!("{url}/edit"),
        &[
            ("page", b"1"),
            ("revision", b"0"),
            ("action", b"addOpening"),
            ("x1", b"35"),
            ("x2", b"35"),
            ("y1", b"71.67"),
            ("y2", b"98.15"),
            ("kind", b"Door"),
        ],
    );
    assert_eq!(change.status, 303, "{}", change.body);
    let updated = server.json(&format!("{url}/corrected.json?revision=1"));
    let page = &updated["pages"][0];
    assert_eq!(&page["cornerJunctions"], corners);
    assert_eq!(page["openings"].as_array().unwrap().len(), 3);
    assert_eq!(before, server.json(&format!("{url}/placement.json")));
}

#[test]
fn manual_wall_and_window_edits_can_be_revised_or_reset() {
    let server = Server::start();
    let mut scan = saved_scan(&[3], true);
    scan.source_sha256 = Some("a".repeat(64));
    let archive = serde_json::to_vec(&scan).unwrap();
    let url = server.open("sample.json", &archive);
    let editor = format!("{url}/edit");
    let apply = |revision: &str, action: &str, args: &[(&str, &[u8])]| {
        let mut fields = vec![
            ("page", b"3".as_slice()),
            ("revision", revision.as_bytes()),
            ("action", action.as_bytes()),
        ];
        fields.extend_from_slice(args);
        let req = send_form(&server, &editor, &fields);
        assert_eq!(req.status, 303, "{action} / {}", req.body);
    };
    let straight: [(&str, &[u8]); 5] = [
        ("x1", b"2"),
        ("y1", b"8"),
        ("x2", b"30"),
        ("y2", b"8"),
        ("thickness", b"1"),
    ];
    apply("0", "addWall", &straight);
    let selected = server.get(&format!("{editor}?page=3&revision=1&focus=0"));
    assert!(selected.body.contains("Update wall"));
    let second: [(&str, &[u8]); 5] = [
        ("x1", b"30"),
        ("y1", b"9"),
        ("x2", b"30"),
        ("y2", b"25"),
        ("thickness", b"1"),
    ];
    apply("1", "addWall", &second);
    let current = server.json(&format!("{url}/corrected.json?revision=2"));
    let walls = &current["pages"][0]["barriers"];
    let first = walls[0]["wallId"].as_str().unwrap().as_bytes();
    let other = walls[1]["wallId"].as_str().unwrap().as_bytes();
    apply(
        "2",
        "connect",
        &[
            ("id", other),
            ("side", b"start"),
            ("target", first),
            ("targetSide", b"end"),
        ],
    );
    let opening: [(&str, &[u8]); 5] = [
        ("x1", b"9"),
        ("y1", b"8"),
        ("x2", b"16"),
        ("y2", b"8"),
        ("kind", b"Window"),
    ];
    apply("3", "addOpening", &opening);
    let current = server.json(&format!("{url}/corrected.json?revision=4"));
    let page = &current["pages"][0];
    assert_eq!(page["barriers"][0]["spans"].as_array().unwrap().len(), 2);
    assert_eq!(page["barriers"][1]["spans"][0]["start"]["y"], 8.);
    let op = page["openings"][0]["id"].as_str().unwrap().as_bytes();
    let mut replacement = opening.to_vec();
    replacement[4] = ("kind", b"Door");
    replacement.push(("id", op));
    apply("4", "editOpening", &replacement);
    assert!(
        server
            .get(&format!("{url}/corrected.svg?page=3&revision=5"))
            .body
            .contains("data-opening-kind=\"Door\"")
    );
    apply("5", "removeOpening", &[("id", op)]);
    apply("6", "removeWall", &[("id", other)]);
    let mut tweak = straight.to_vec();
    tweak.push(("id", first));
    tweak[4] = ("thickness", b"1.5");
    apply("7", "editWall", &tweak);
    let current = server.json(&format!("{url}/corrected.json?revision=8"));
    assert_eq!(current["pages"][0]["barriers"][0]["thickness"], 1.5);
    apply("8", "reset", &[("confirm", b"yes")]);
    assert_eq!(
        server
            .get(&format!("{url}/corrected.json?revision=8"))
            .status,
        409
    );
    assert!(server.get(&editor).body.contains("Revision 9 · 0"));
}

#[test]
fn notes_are_separate_bound_and_cannot_replace_unexported_decisions() {
    let server = Server::start();
    let url = server.open("source.dxf", &drawing());
    let before = server.json(&format!("{url}/integration.json"));
    let archive = server.get(&format!("{url}/scan.json")).body;
    let note = "ÆØÅ <script>project</script>";
    let fields: [(&str, &[u8]); 5] = [
        ("revision", b"0"),
        ("page", b"1"),
        ("issue", b"0"),
        ("action", b"Investigate"),
        ("note", note.as_bytes()),
    ];
    let edit = format!("{url}/note");
    assert_eq!(send_form(&server, &edit, &fields).status, 303);
    assert_eq!(send_form(&server, &edit, &fields).status, 409);
    assert_eq!(
        server
            .request("HEAD", &format!("{url}/notes.json"), "", &[])
            .status,
        200
    );
    assert_eq!(server.upload("other.dxf", &drawing()).status, 409);
    let pending = server.get("/");
    assert!(pending.body.contains("Download local notes"));
    assert!(!pending.body.contains("Replace and review"));
    assert!(server.get(&url).body.contains("&lt;script&gt;"));
    let record = server.json(&format!("{url}/notes.json"));
    assert_eq!(record["schemaVersion"], "openplantrace.review-notes.v2");
    assert!(
        server
            .get("/")
            .body
            .contains("I verified the scan and notes")
    );
    assert_eq!(
        send_form(
            &server,
            "/review/upload",
            &[("replace", b"none"), ("file", archive.as_bytes())]
        )
        .status,
        409
    );
    assert_eq!(record["entries"][0]["note"], note);
    assert_eq!(before, server.json(&format!("{url}/integration.json")));
    assert_eq!(server.upload("copy.json", archive.as_bytes()).status, 409);
    let token = format!("{}-1", url.trim_start_matches("/review/"));
    let replace = ("replace", token.as_bytes());
    let file = ("file", archive.as_bytes());
    assert_eq!(
        send_form(&server, "/review/upload", &[replace, replace, file]).status,
        409
    );
    let replaced = send_form(&server, "/review/upload", &[replace, file]);
    assert_eq!(replaced.status, 303);
    let next = replaced.header("location");
    assert_eq!(send_form(&server, &edit, &fields).status, 404);
    for (key, changed) in [
        ("/sourceSha256", serde_json::json!("e".repeat(64))),
        ("/scanSha256", serde_json::json!("1".repeat(64))),
        ("/entries/0/pageNumber", serde_json::json!(8)),
        ("/entries/0/entity", serde_json::json!("unknown")),
        ("/entries/0/action", serde_json::json!("Checked")),
        ("/revision", serde_json::json!(2)),
        ("/contentSha256", serde_json::Value::Null),
    ] {
        let mut wrong = record.clone();
        *wrong.pointer_mut(key).unwrap() = changed;
        assert_eq!(
            send_form(
                &server,
                &format!("{next}/note"),
                &[("record", wrong.to_string().as_bytes())]
            )
            .status,
            422
        );
    }
    let mut legacy = record.clone();
    legacy["schemaVersion"] = serde_json::json!("openplantrace.review-notes.v1");
    legacy.as_object_mut().unwrap().remove("contentSha256");
    let preview = send_form(
        &server,
        &format!("{next}/note"),
        &[("record", legacy.to_string().as_bytes())],
    );
    assert_eq!(preview.status, 200);
    assert!(
        preview.body.contains("Nothing was imported") && preview.body.contains("&lt;script&gt;")
    );
    assert_eq!(server.json(&format!("{next}/notes.json"))["revision"], 0);
    assert_eq!(
        send_form(
            &server,
            &format!("{next}/note"),
            &[("record", record.to_string().as_bytes())]
        )
        .status,
        303
    );
    assert_eq!(server.json(&format!("{next}/notes.json")), record);
    let mut clear = fields;
    clear[0] = ("revision", b"1");
    clear[3] = ("action", b"Clear");
    assert_eq!(
        send_form(&server, &format!("{next}/note"), &clear).status,
        303
    );
    let empty = server.json(&format!("{next}/notes.json"));
    assert_eq!(empty["revision"], 2);
    assert_eq!(empty["entries"], serde_json::json!([]));
    assert_eq!(before, server.json(&format!("{next}/integration.json")));
}

#[test]
fn same_bytes_different_filename_requires_the_same_page_geometry() {
    let server = Server::start();
    let bytes = std::fs::read(fixtures().join("../self-test/01-insulated-wall.pdf")).unwrap();
    let url = server.open("original.pdf", &bytes);
    let inventory = server.get(&url).body;
    assert!(inventory.contains(">1 ready wall<"));
    assert!(inventory.contains(">1 opening observation<"));
    let archive = server.get(&format!("{url}/scan.json")).body;
    let upload = |scan: &str, source: &[u8]| {
        send_form(
            &server,
            "/review/upload",
            &[("file", scan.as_bytes()), ("source", source)],
        )
    };
    let linked = upload(&archive, &bytes);
    assert_eq!(linked.status, 303, "{}", linked.body);
    let path = linked.header("location");
    assert!(
        server
            .get(path)
            .body
            .contains("Source bytes and page geometry matched")
    );
    let other = std::fs::read(fixtures().join("../self-test/03-erased-finish.pdf")).unwrap();
    assert_eq!(upload(&archive, &other).status, 422);
    let mut changed: Value = serde_json::from_str(&archive).unwrap();
    changed["pages"][0]["width"] = serde_json::json!(500.);
    assert_eq!(upload(&changed.to_string(), &bytes).status, 422);
    assert_eq!(server.get(path).status, 200);
    let legacy = serde_json::to_vec(&saved_scan(&[1], false)).unwrap();
    let old = server.open("old.json", &legacy);
    assert!(server.get(&old).body.contains("Source unverified"));
    assert_eq!(server.get(&format!("{old}/notes.json")).status, 409);
}
