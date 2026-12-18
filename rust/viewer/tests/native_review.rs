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
    let expected = saved_scan(&[1], false);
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
    let html = server.get(&url);
    assert_eq!(html.status, 200);
    assert!(html.body.contains("0 ready walls"));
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
