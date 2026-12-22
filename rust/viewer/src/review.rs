//! Native material review. Geometry and downloads come from the Rust export contract.
use super::{Error, MIB, Viewer, error};
use axum::{
    body::{Body, Bytes},
    extract::{Multipart, Path, Query, State},
    http::{Method, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use openplantrace_rs::{
    export::{
        self,
        material_view::{MaterialPage, MaterialView},
    },
    input,
    model::{Options, Scan},
    pipeline,
};
use serde::Deserialize;
use std::{
    fmt::Write,
    path::Path as FilePath,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::RwLock;

pub(super) mod decisions;
pub(super) mod edits;
mod panels;
mod welcome;

#[derive(Default)]
struct ReviewLayer {
    summary: String,
    overlay: String,
    panels: bool,
}

fn review_layer(page: &serde_json::Value, width: f64, height: f64) -> ReviewLayer {
    panels::layer(&page["wallGraph"], width, height).unwrap_or_else(|| {
        let (summary, overlay) = room_layer(&page["placementRoomReconstruction"], width, height);
        ReviewLayer {
            summary,
            overlay,
            panels: false,
        }
    })
}

pub(super) struct Store {
    next: AtomicU64,
    current: RwLock<Option<Arc<Review>>>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_micros() as u64,
            ),
            current: RwLock::new(None),
        }
    }
}

struct Review {
    id: u64,
    name: String,
    view: MaterialView,
    scan: Bytes,
    placement: Bytes,
    has_digest: bool,
    native_schema: String,
    notes: decisions::Notebook,
    edits: edits::Session,
    fresh: bool,
    materials: Bytes,
    layers: std::collections::BTreeMap<u32, ReviewLayer>,
    source: Option<Bytes>,
    supplied_underlay: bool,
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

// Retain only the compact review layer. The full placement tree can be
// released immediately after encoding the download.
fn room_layer(result: &serde_json::Value, width: f64, height: f64) -> (String, String) {
    let Some(rooms) = result["rooms"].as_array() else {
        return Default::default();
    };
    let uncertain = result["uncertainBoundaries"].as_array().map_or(0, Vec::len);
    if result["status"] == "Withheld" {
        return ("<p class=\"warning\">Room reconstruction was withheld for this page. Check the wall boundaries manually.</p>".to_string(),String::new());
    }
    let floors = result["sourceNetAreas"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if rooms.is_empty() && floors.is_empty() {
        return (
            format!(
                "<p class=\"muted\">No resolved room outlines · {uncertain} uncertain boundaries</p>"
            ),
            String::new(),
        );
    }
    let mut shapes = String::new();
    let mut names = String::new();
    let mut flagged = 0;
    for (i, room) in rooms.iter().enumerate() {
        let label = match (room["label"].as_str(), room["sourceCaption"].as_str()) {
            (Some(name), _) => escape(name),
            (None, Some(text)) => format!("{} · drawing caption", escape(text)),
            _ => "Unlabelled room".to_owned(),
        };
        let points: String = room["polygon"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| Some(format!("{},{} ", p["x"].as_f64()?, p["y"].as_f64()?)))
            .collect();
        let possible_void = room["reviewReason"] == "PossibleVoid";
        let caution = possible_void || room["areaConsistency"] == "ReviewAreaOutlier";
        flagged += usize::from(caution);
        let color = if caution {
            "#bd4208"
        } else {
            ["#087f79", "#6251b1", "#2876bc"][i % 3]
        };
        let note = if possible_void {
            " · Possible void, check access"
        } else if caution {
            " · Check area against drawing"
        } else {
            ""
        };
        let mut area = room["printedAreaSquareMeters"]
            .as_f64()
            .map(|v| format!(" · {v} m² printed"))
            .unwrap_or_default();
        if let Some(m2) = room["axisAreaSquareMeters"].as_f64() {
            let _ = write!(area, " · {m2:.2} m² to wall axes");
        } else if room["areaBasis"] == "WallCenterlines"
            && let Some(m2) = room["areaSquareMeters"].as_f64()
        {
            let _ = write!(area, " · {m2:.2} m² to edited wall axes");
        }
        if let Some(m2) = room["netAreaSquareMeters"].as_f64() {
            let _ = write!(area, " · {m2:.2} m² measured net");
        }
        let _ = write!(
            shapes,
            "<polygon fill=\"{color}\" fill-opacity=\"0.26\" stroke=\"{color}\" stroke-width=\"1.25\" vector-effect=\"non-scaling-stroke\" points=\"{points}\"><title>{label}{area}{note}</title></polygon>"
        );
        let _ = write!(
            names,
            "<li style=\"border-left:5px solid {color};padding-left:8px\">{label}{area}{note}</li>"
        );
    }
    let mut measurements = String::new();
    if !floors.is_empty() {
        let mut separate = String::new();
        for f in floors {
            let Some(area) = f["netAreaSquareMeters"].as_f64() else {
                continue;
            };
            let label = escape(f["label"].as_str().unwrap_or("Unlabelled floor"));
            let points: String = f["polygon"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| Some(format!("{},{} ", p["x"].as_f64()?, p["y"].as_f64()?)))
                .collect();
            let _ = write!(
                shapes,
                r##"<polygon fill="none" stroke="#08714d" stroke-dasharray="5 3" stroke-width="1.5" vector-effect="non-scaling-stroke" points="{points}"><title>{label} · {area:.2} m² measured net</title></polygon>"##
            );
            if f["roomId"].is_null() {
                let _ = write!(separate, "<li>{label} · {area:.2} m²</li>");
            }
        }
        let _ = write!(
            measurements,
            "<p>Dashed green outlines show {} net floor areas measured from the drawing. Review the scale and check for voids before using these measurements.</p>",
            floors.len()
        );
        if !separate.is_empty() {
            let _ = write!(
                measurements,
                "<p>Measured floors without a matching closed room</p><ul>{separate}</ul>"
            );
        }
    }
    (
        format!(
            "<details class=\"room-review\"><summary>Review {} room outlines · {flagged} area warnings · {uncertain} uncertain boundaries</summary><p>Solid outlines follow wall axes. Printed areas come from the plan. Check stair voids and missing partitions before using measurements.</p><ul>{names}</ul>{measurements}</details>",
            rooms.len()
        ),
        format!(
            "<svg class=\"room-layer\" xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\" role=\"img\" aria-label=\"Candidate rooms\">{shapes}</svg>"
        ),
    )
}

fn html(title: &str, content: &str) -> Response {
    let text = format!(
        r#"<!doctype html><html lang="en" data-engine="rust"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{}</title>
<style>
:root{{font-family:system-ui,sans-serif;color:#183049;background:#edf2f7}}*{{box-sizing:border-box}}body{{margin:0}}header{{padding:20px 28px;background:#102b43;color:white}}header a{{color:#d7edff}}header h1{{font-size:23px;margin:0 0 6px}}main{{padding:22px 28px;max-width:1700px;margin:auto}}h2{{font-size:19px}}a{{color:#175b8b}}.card{{background:white;border:1px solid #d9e2ea;border-radius:10px;padding:20px;margin:0 0 18px}}form{{display:flex;flex-wrap:wrap;gap:14px;align-items:end}}label{{display:grid;gap:7px;font-weight:600}}input,select,button{{font:inherit;padding:9px}}input{{max-width:100%}}button,.button{{border:0;border-radius:6px;background:#155f8a;color:white;padding:10px 16px;text-decoration:none;cursor:pointer}}.actions{{display:flex;flex-wrap:wrap;gap:12px;margin:16px 0}}.counts{{display:flex;flex-wrap:wrap;gap:12px}}.counts span{{padding:9px 14px;background:#edf3f8;border-radius:6px}}.muted{{color:#52677b}}.warning{{padding:12px 16px;background:#fff4d5;border-left:4px solid #c28a18}}.panels{{display:grid;grid-template-columns:1fr 1fr;gap:16px}}.panels.single{{grid-template-columns:1fr}}.sheet{{background:white;border:1px solid #d9e2ea;border-radius:8px;padding:14px;min-width:0}}.drawing{{height:70vh;overflow:auto;border:1px solid #e4eaf0}}.drawing svg{{display:block;width:100%;height:100%}}object{{width:100%;height:70vh;border:1px solid #e4eaf0}}.legend{{font-size:14px}}.blue{{color:#235b84}}.green{{color:#16815b}}.orange{{color:#b86612}}li{{margin:6px 0}}@media(max-width:850px){{.panels{{grid-template-columns:1fr}}main{{padding:16px}}}}
.drawing{{position:relative}}.room-layer{{display:none!important;position:absolute;inset:0}}.room-review[open] ~ .drawing .room-layer{{display:block!important}}.room-review summary{{cursor:pointer;color:#175b8b;font-weight:600;padding:8px 0}}.room-review ul{{display:flex;gap:6px 18px;flex-wrap:wrap;list-style:none;padding:0}}
.drawing .panel-joints{{display:none;position:absolute;inset:0;pointer-events:none}}#show-joints:checked ~ .drawing .panel-joints{{display:block}}#show-joints{{accent-color:#a31676}}label[for="show-joints"]{{display:inline;color:#8b155e;cursor:pointer;margin-left:6px}}
.focus-layer{{position:absolute;inset:0;pointer-events:none}}#focus-issue:not(:checked) ~ .drawing .focus-layer{{display:none}}label[for="focus-issue"]{{display:inline}}.triage select{{width:min(560px,76vw)}}.triage label,.card form>*{{min-width:0;max-width:100%}}.triage code{{overflow-wrap:anywhere}}.triage form+form{{margin-top:12px}}.triage h2{{margin-top:0}}button:hover{{background:#0f4264}}:focus-visible{{outline:3px solid #ad4419;outline-offset:3px}}.card{{overflow-wrap:anywhere}}.drawing{{background:#fff}}@media print{{form,.actions,header,object{{display:none}}.panels{{display:block}}.drawing{{height:65vh;page-break-inside:avoid}}}}
.sheet label{{display:inline}}.sheet input{{accent-color:#155f8a}}.canvas{{position:relative;height:100%;width:100%}}#bands:not(:checked) ~ .drawing #placement-material,#marks:not(:checked) ~ .drawing #opening-annotations{{display:none}}.triage select{{max-width:100%}}.sheet,.card{{overflow-wrap:anywhere}}.drawing:focus-visible{{outline-offset:0}}.print-note{{display:none}}
@media screen{{#double:checked ~ .drawing .canvas{{width:200%;height:200%}}#detail:checked ~ .drawing .canvas{{width:400%;height:400%}}}}
@media print{{body{{background:white}}main{{padding:0}}.sheet input,.sheet label,.sheet a,.sheet:has(object),.triage form,.zoom-help{{display:none}}.sheet{{border:0;padding:0}}.print-note{{display:block;margin:0 0 1em;font-weight:600}}.print-note,.sheet h2,.legend{{break-after:avoid}}.drawing{{overflow:visible;height:58vh}}.drawing #placement-material,.drawing #opening-annotations{{display:inline!important}}}}
</style></head><body><header><h1>OpenPlanTrace</h1><div>Native placement review · Rust {}</div></header><main>{}</main></body></html>"#,
        escape(title),
        env!("CARGO_PKG_VERSION"),
        content
    );
    let mut response = Html(text).into_response();
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; object-src 'self'; frame-src 'self'; form-action 'self'; base-uri 'none'".parse().unwrap());
    response
}

pub(super) async fn home(State(state): State<Viewer>) -> Response {
    let current = state.reviews.current.read().await.clone();
    welcome::screen(current).await
}

fn reopen_warning(length: usize) -> &'static str {
    if length as u64 > 128 * MIB {
        r#"<p class="warning" role="alert">This native scan exceeds the 128 MiB upload limit. You cannot reopen it here to restore edits. Before editing, use the CLI with <code>--scan-page 1</code> to scan a single PDF page. Change the page number as needed.</p>"#
    } else {
        ""
    }
}

fn source_digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn decode_scan(bytes: &[u8]) -> Result<Scan, String> {
    if let Ok(scan) = serde_json::from_slice::<Scan>(bytes) {
        return Ok(scan);
    }
    let encoded: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    match encoded["schemaVersion"].as_str() {
        Some("openplantrace.reviewed.v1") => return Err("This is a corrected copy. Open its matching native scan JSON first, then choose Edit plan and Restore saved corrections.".into()),
        Some("openplantrace.review-notes.v1" | "openplantrace.review-notes.v2") => return Err("This file contains notes. Open the matching native scan JSON first, then restore your notes on the review page.".into()),
        _ => {}
    }
    if encoded["schemaVersion"].as_str() != Some(openplantrace_rs::compact::NATIVE) {
        return Err("Open a native scan.json or native compact scan. A placement file or viewer snapshot does not contain the full source evidence.".into());
    }
    serde_json::from_value(openplantrace_rs::compact::decode(&encoded)?).map_err(|e| e.to_string())
}

pub(super) async fn upload(
    State(state): State<Viewer>,
    headers: axum::http::HeaderMap,
    form: Multipart,
) -> Response {
    let browser = headers
        .get(header::ACCEPT)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|s| {
            s.split(',')
                .any(|t| t.trim().split(';').next() == Some("text/html"))
        });
    match open_review(state, form, browser).await {
        Ok(redirect) => redirect,
        Err((status, message)) if browser => {
            let detail = escape(
                message.0["error"]
                    .as_str()
                    .unwrap_or("Check your drawing and try again."),
            );
            let mut page = html(
                "OpenPlanTrace · Could not open drawing",
                &format!(
                    r#"<section class="card"><h2>Could not open this drawing</h2><p class="warning">{detail}</p>
<p>Your current review has not been replaced.</p>
<a class="button" href="/">Return to the start screen</a></section>"#
                ),
            );
            *page.status_mut() = status;
            page
        }
        Err(err) => err.into_response(),
    }
}

async fn open_review(state: Viewer, mut form: Multipart, browser: bool) -> Result<Response, Error> {
    let permit = state
        .scans
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, "a scan is already running"))?;
    let (expected, require_confirmation) = if let Some(old) =
        state.reviews.current.read().await.clone()
    {
        if old.notes.dirty().await {
            return Err(error(
                StatusCode::CONFLICT,
                "Download the current notes before replacing this review. Return to the viewer and choose Download local notes.",
            ));
        }
        let rev = old.notes.revision().await;
        if old.edits.dirty().await {
            return Err(error(
                StatusCode::CONFLICT,
                "Download the corrected plan before replacing this review. Return to Edit plan and choose Download corrected JSON.",
            ));
        }
        let edited = old.edits.revision().await;
        if edited == 0 {
            (format!("{}-{rev}", old.id), browser || rev > 0)
        } else {
            (format!("{}-{rev}-{edited}", old.id), true)
        }
    } else {
        ("none".to_owned(), false)
    };
    let mut confirmed = false;
    let mut practice = false;
    let (mut file, mut source) = (None, None);
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| error(StatusCode::BAD_REQUEST, e))?
    {
        let field_name = field.name().unwrap_or("").to_owned();
        if field_name == "replace" {
            if confirmed
                || field
                    .text()
                    .await
                    .map_err(|e| error(StatusCode::BAD_REQUEST, e))?
                    != expected
            {
                return Err(error(
                    StatusCode::CONFLICT,
                    "The active review changed. Reload the home page and check your downloads before replacing it.",
                ));
            }
            confirmed = true;
            continue;
        }
        if field_name == "practice" {
            if practice
                || field
                    .bytes()
                    .await
                    .map_err(|e| error(StatusCode::BAD_REQUEST, e))?
                    .as_ref()
                    != b"framed"
            {
                return Err(error(
                    StatusCode::BAD_REQUEST,
                    "Unknown or duplicate practice plan.",
                ));
            }
            practice = true;
            continue;
        }
        if field_name != "file" && field_name != "source" {
            continue;
        }
        let name = field
            .file_name()
            .and_then(|n| FilePath::new(n).file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let bytes = field
            .bytes()
            .await
            .map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
        if field_name == "source" && bytes.is_empty() && name.is_empty() {
            continue;
        }
        if name.is_empty() || bytes.is_empty() || bytes.len() as u64 > 128 * MIB {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "Supply a nonempty file no larger than 128 MiB.",
            ));
        }
        if field_name == "file" {
            if file.replace((name, bytes)).is_some() {
                return Err(error(
                    StatusCode::BAD_REQUEST,
                    "Supply one drawing or native scan.",
                ));
            }
        } else {
            if FilePath::new(&name)
                .extension()
                .and_then(|v| v.to_str())
                .is_none_or(|v| !v.eq_ignore_ascii_case("pdf"))
                || !bytes.starts_with(b"%PDF-")
            {
                return Err(error(
                    StatusCode::BAD_REQUEST,
                    "The original source must be a PDF.",
                ));
            }
            if source.replace(bytes).is_some() {
                return Err(error(
                    StatusCode::BAD_REQUEST,
                    "Supply at most one source PDF.",
                ));
            }
        }
    }
    if practice {
        // The practice button is only available on an empty start screen.
        // Reject stale forms and mixed payloads, even for an unedited scan.
        if expected != "none" || !confirmed {
            return Err(error(
                StatusCode::CONFLICT,
                "Return to your current review before opening a practice plan.",
            ));
        }
        if file.is_some() || source.is_some() {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "Choose the practice plan or a drawing.",
            ));
        }
        file = Some(welcome::practice());
    }
    if require_confirmation && !confirmed {
        return Err(error(
            StatusCode::CONFLICT,
            "Verify your downloads before replacing this review. Return to the home page and confirm the saved revision.",
        ));
    }
    let (name, bytes) =
        file.ok_or_else(|| error(StatusCode::BAD_REQUEST, "Missing drawing or native scan."))?;
    let id = state.reviews.next.fetch_add(1, Ordering::Relaxed);
    let (review, _permit) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let ext = FilePath::new(&name).extension().and_then(|v|v.to_str()).unwrap_or("");
        let (scan,source,supplied_underlay) = if ext.eq_ignore_ascii_case("json") {
            let saved = decode_scan(&bytes)?;
            drop(bytes);
            if let (Some(expected), Some(pdf)) = (&saved.source_sha256, &source) {
                if source_digest(pdf) != *expected {
                    return Err("This PDF does not match the saved scan. Select the original file or open the scan alone.".to_string());
                }
            }
            if let (Some(_), Some(pdf)) = (&saved.source_sha256,&source){
                export::validate(&saved)?;
                decisions::check_frames(&saved,pdf)?;
            } else if source.is_some(){
                return Err("Legacy scan has no source fingerprint. Open it alone for unverified review or rescan the PDF.".into());
            }
            (saved,source.clone(),source.is_some())
        } else {
            if source.is_some() { return Err("An optional original PDF is only used with a saved scan. Fresh PDF scans already include their original.".to_string()); }
            let format=input::DrawingFormat::of(FilePath::new(&name)).ok_or("Supply a PDF, ASCII DXF, or native scan JSON.")?;
            let doc=input::load_bytes(format,&bytes)?;
            let mut scan=pipeline::scan_document(doc,&Options::default(),None,format==input::DrawingFormat::Pdf)?;
            scan.source_sha256 = Some(source_digest(&bytes));
            (scan,(format==input::DrawingFormat::Pdf).then_some(bytes),false)
        };
        if !supplied_underlay { export::validate(&scan)?; }
        let (placement,view)=export::material_view::project_with_placement(&scan)?;
        let layers = placement["pages"].as_array().into_iter().flatten()
            .zip(&view.pages)
            .map(|(page, material)| (material.page_number,review_layer(page,material.width,material.height)))
            .collect();
        let scan_bytes=serde_json::to_vec(&scan).map_err(|e|e.to_string())?;
        let notes=decisions::Notebook::new(&scan,&placement,&scan_bytes);
        let edits=edits::Session::new(&placement);
        let fresh=!ext.eq_ignore_ascii_case("json");
        let has_digest=scan.source_sha256.is_some();
        let native_schema=scan.schema_version.clone();
        drop(scan);
        let placement_bytes=serde_json::to_vec(&placement).map_err(|e|e.to_string())?;
        drop(placement);
        let materials=serde_json::to_vec(&view).map_err(|e|e.to_string())?;
        Ok::<_,String>((Review{id,name,notes,edits,fresh,view,layers,has_digest,native_schema,scan:scan_bytes.into(),placement:placement_bytes.into(),materials:materials.into(),source,supplied_underlay}, _permit))
    }).await.map_err(|e|error(StatusCode::INTERNAL_SERVER_ERROR,e))?
        .map_err(|e|error(StatusCode::UNPROCESSABLE_ENTITY,e))?;
    *state.reviews.current.write().await = Some(Arc::new(review));
    Ok(Redirect::to(&format!("/review/{id}")).into_response())
}

async fn find(state: &Viewer, id: u64) -> Result<Arc<Review>, Error> {
    state
        .reviews
        .current
        .read()
        .await
        .as_ref()
        .filter(|r| r.id == id)
        .cloned()
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                "This review is no longer retained. Open the drawing or saved scan again.",
            )
        })
}

#[derive(Default, Deserialize)]
pub(super) struct PageQuery {
    page: Option<u32>,
    issue: Option<usize>,
}

fn page<'a>(review: &'a Review, query: &PageQuery) -> Result<&'a MaterialPage, Error> {
    let number = query
        .page
        .or_else(|| review.view.pages.first().map(|p| p.page_number));
    review
        .view
        .pages
        .iter()
        .find(|p| Some(p.page_number) == number)
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                "The requested original page is not present in this scan.",
            )
        })
}

pub(super) async fn show(
    State(state): State<Viewer>,
    Path(id): Path<u64>,
    Query(query): Query<PageQuery>,
) -> Result<Response, Error> {
    let review = find(&state, id).await?;
    let p = page(&review, &query)?;
    let (triage, highlight) = review
        .notes
        .render(id, p.page_number, p.width, p.height, query.issue)
        .await;
    let source_state = if review.fresh {
        "Original drawing loaded"
    } else if review.supplied_underlay {
        "Source bytes and page geometry matched"
    } else if review.has_digest {
        "Original missing · Saved scan only"
    } else {
        "Legacy scan · Source unverified"
    };
    let basis = escape(
        p.scale_source
            .as_deref()
            .unwrap_or("No calibration evidence"),
    );
    let mut options = String::new();
    for available in &review.view.pages {
        let _ = write!(
            options,
            "<option value=\"{}\"{}>Original page {}</option>",
            available.page_number,
            if available.page_number == p.page_number {
                " selected"
            } else {
                ""
            },
            available.page_number
        );
    }
    let scale = match p.units_to_millimeters {
        Some(k) => format!("{k:.6} mm per drawing unit"),
        None => "Scale unresolved; coordinates are drawing units".to_owned(),
    };
    let mut warnings = String::new();
    if p.ready_wall_count == 0 {
        warnings.push_str("<li>No wall material qualified on this page. Verify the page number and inspect the source for missing or faint walls, furniture and gaps. An empty result does not prove there are no walls.</li>");
    }
    for w in review.view.warnings.iter().chain(&p.warnings) {
        let _ = write!(warnings, "<li>{}</li>", escape(w));
    }
    if !warnings.is_empty() {
        warnings = format!(
            "<details class=\"warning\" open><summary>Review notes</summary><ul>{warnings}</ul></details>"
        );
    }
    let source = if review.source.is_some() {
        format!(
            r#"<section class="sheet"><h2>Original PDF · page {}</h2><object data="/review/{id}/source.pdf#page={}" type="application/pdf" aria-label="Original drawing"><a href="/review/{id}/source.pdf">Open the original PDF</a></object><p><a target="_blank" rel="noopener" href="/review/{id}/source.pdf#page={}">Open original at full size</a></p><p>Confirm that the PDF reader shows the selected page. Its zoom and page controls are independent.</p>{}</section>"#,
            p.page_number,
            p.page_number,
            p.page_number,
            if review.supplied_underlay {
                "<p class=\"muted\">Page frame and source ink checked. Verify placement and dimensions separately.</p>"
            } else {
                ""
            }
        )
    } else {
        String::new()
    };
    let fallback = ReviewLayer::default();
    let layer = review.layers.get(&p.page_number).unwrap_or(&fallback);
    let (summary, overlay) = (&layer.summary, &layer.overlay);
    let suffix = |count: usize| if count == 1 { "" } else { "s" };
    let inventory = if layer.panels {
        format!(
            "<span>{} ready panel{}</span>",
            p.ready_wall_count,
            suffix(p.ready_wall_count)
        )
    } else {
        format!(
            "<span>{} ready wall{}</span><span>{} wall{} needing review</span><span>{} evidence-only wall{}</span><span>{} opening observation{}</span>",
            p.ready_wall_count,
            suffix(p.ready_wall_count),
            p.review_wall_count,
            suffix(p.review_wall_count),
            p.evidence_only_wall_count,
            suffix(p.evidence_only_wall_count),
            p.openings.len(),
            suffix(p.openings.len())
        )
    };
    let legend = if layer.panels {
        r#"<span class="blue">Blue panels</span>"#
    } else {
        r#"<span class="blue">Blue walls</span> · <span class="green">Green doors</span> · <span class="orange">Orange windows</span>. Opening lines are reference marks, not wall material."#
    };
    let integration = if review.has_digest {
        format!(r#"<a href="/review/{id}/integration.json">Download host walls for review</a>"#)
    } else {
        "<span>Rescan the original drawing to export host walls.</span>".to_owned()
    };
    let body = format!(
        r#"<section class="card"><p><a href="/">Open another drawing</a></p><h2>{}</h2><p>Scan loaded · Review required · Engine {}</p><p><strong>{source_state}</strong> · Scale basis {basis}</p><div class="counts">{inventory}</div><p>{}</p><form method="get" action="/review/{id}"><label>Page<select name="page">{options}</select></label><button type="submit">Show page</button></form><p class="warning"><strong>Check before export.</strong> Confirm the physical scale and compare every opening with the original. Reject and Checked are notes only. All geometry exports keep the original proposals, including rejected items. JSON covers the scan. SVG covers this page.</p><div class="actions"><a href="/review/{id}/scan.json">Download native scan</a><a href="/review/{id}/placement.json">Download placement</a>{integration}<a href="/review/{id}/materials.json">Download displayed material geometry</a><a href="/review/{id}/material.svg?page={}">Download vector SVG</a></div>{warnings}</section>{triage}<div class="panels{}">{source}<section class="sheet"><h2>Placement material · original page {}</h2><p class="legend">{legend}</p>{summary}<p class="muted">Compare with the original drawing. Solid bands show material. Opening lines mark gaps. The dashed red outline locates a review item. Room outlines and dotted graph links add no material.</p><input type="checkbox" id="focus-issue" checked><label for="focus-issue">Show selected issue</label><input type="checkbox" id="bands" checked><label for="bands">Material</label><input type="checkbox" id="marks" checked><label for="marks">Openings</label>
<p class="zoom-help">Zoom the vector view. Focus the drawing and use the arrow keys to pan.</p>
<input type="radio" name="zoom" id="fit" checked><label for="fit">Fit page</label>
<input type="radio" name="zoom" id="double"><label for="double">2×</label>
<input type="radio" name="zoom" id="detail"><label for="detail">4×</label>
<p class="print-note">Page {printed_page} · Review only. Printed size is not calibrated. All placement material and opening marks are shown.</p>
<div class="drawing" role="region" tabindex="0" aria-label="Zoomable placement drawing"><div class="canvas">{}{overlay}{highlight}</div></div><p><a target="_blank" rel="noopener" href="/review/{id}/material.svg?page={}&inline=true">Open vector view at full size</a></p><p class="muted">Only supported placement material is drawn. A missing wall can still require review. The original drawing remains the reference.</p></section></div>"#,
        escape(&review.name),
        escape(&review.view.engine_version),
        escape(&scale),
        p.page_number,
        if source.is_empty() { " single" } else { "" },
        p.page_number,
        p.svg(true),
        p.page_number,
        printed_page = p.page_number
    );
    let editor = edits::entry(&review, p.page_number).await;
    Ok(html(
        &review.name,
        &format!("{}{editor}{body}", reopen_warning(review.scan.len())),
    ))
}

#[derive(Default, Deserialize)]
pub(super) struct DownloadQuery {
    page: Option<u32>,
    revision: Option<u64>,
    #[serde(default)]
    inline: bool,
}

pub(super) async fn download(
    State(state): State<Viewer>,
    method: Method,
    Path((id, kind)): Path<(u64, String)>,
    Query(query): Query<DownloadQuery>,
) -> Result<Response, Error> {
    let review = find(&state, id).await?;
    let (mime, bytes, attachment) = match kind.as_str() {
        "corrected.json" => (
            "application/json",
            review
                .edits
                .download(query.revision, method == Method::GET)
                .await?,
            true,
        ),
        "corrected.svg" => (
            "image/svg+xml",
            review
                .edits
                .svg(&review, query.page, query.revision)
                .await?,
            !query.inline,
        ),
        "notes.json" => (
            "application/json",
            Bytes::from(review.notes.download(method == Method::GET).await?),
            true,
        ),
        "scan.json" => ("application/json", review.scan.clone(), true),
        "placement.json" => ("application/json", review.placement.clone(), true),
        "integration.json" if review.has_digest => {
            // Build this projection only when requested. Keep a single review in
            // memory and share the scan slot with concurrent uploads.
            let permit = state.scans.clone().try_acquire_owned().map_err(|_| {
                error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "A scan or export is already running.",
                )
            })?;
            let archive = review.scan.clone();
            let data = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                // This exact archive was validated before the review was installed.
                let scan: Scan = serde_json::from_slice(&archive).map_err(|e| e.to_string())?;
                let packet = export::integration::project(&scan)?;
                serde_json::to_vec(&packet).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, e))?
            .map_err(|e| error(StatusCode::UNPROCESSABLE_ENTITY, e))?;
            ("application/json", Bytes::from(data), true)
        }
        "materials.json" => ("application/json", review.materials.clone(), true),
        "source.pdf" => (
            "application/pdf",
            review
                .source
                .clone()
                .ok_or_else(|| error(StatusCode::NOT_FOUND, "No source PDF was supplied."))?,
            false,
        ),
        "material.svg" => {
            let p = page(
                &review,
                &PageQuery {
                    page: query.page,
                    issue: None,
                },
            )?;
            ("image/svg+xml", Bytes::from(p.svg(true)), !query.inline)
        }
        _ => return Err(error(StatusCode::NOT_FOUND, "Unknown review download.")),
    };
    let mut response = ([(header::CONTENT_TYPE, mime)], Body::from(bytes)).into_response();
    if attachment {
        response.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{kind}\"").parse().unwrap(),
        );
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn restore_guidance_points_to_the_right_files_and_size_limit() {
        let limit = 128 * MIB as usize;
        assert_eq!(reopen_warning(limit), "");
        assert!(reopen_warning(limit + 1).contains("--scan-page"));
        for (schema, guide) in [
            ("openplantrace.reviewed.v1", "Restore saved corrections"),
            ("openplantrace.review-notes.v2", "restore your notes"),
        ] {
            let file = json!({"schemaVersion":schema}).to_string();
            assert!(decode_scan(file.as_bytes()).err().unwrap().contains(guide));
        }
    }

    #[test]
    fn net_areas_are_separate_from_wall_rings_and_escaped() {
        let (text, svg) = room_layer(
            &json!({"rooms":[{"label":"Bedroom","netAreaSquareMeters":6.786,"printedAreaSquareMeters":6.8}],
            "sourceNetAreas":[{"roomId":null,"label":"<Store>","netAreaSquareMeters":1.695,"polygon":[{"x":1.,"y":2.},{"x":3.,"y":4.},{"x":2.,"y":5.}]}]}),
            222.,
            111.,
        );
        assert!(text.contains("6.79 m² measured net") && text.contains("6.8 m² printed"));
        assert!(text.contains("without a matching closed room") && text.contains("&lt;Store&gt;"));
        assert!(svg.contains("stroke-dasharray") && !svg.contains("<Store>"));
    }
    #[test]
    fn source_captions_are_reviewable_and_axis_area_is_distinct_from_net() {
        let (summary, layer) = room_layer(
            &json!({"rooms":[{"sourceCaption":"<Hall>", "printedAreaSquareMeters":11.5,
                "axisAreaSquareMeters":11.463, "polygon":[{"x":1,"y":2},{"x":0,"y":8},{"x":1,"y":5}]}]}),
            420.,
            210.,
        );
        for view in [summary, layer] {
            assert!(view.contains("&lt;Hall&gt; · drawing caption"));
            assert!(view.contains("11.46 m² to wall axes") && view.contains("11.5 m² printed"));
            assert!(!view.contains("measured net") && !view.contains("<Hall>"));
        }
    }
    #[test]
    fn optional_room_review_escapes_labels_and_separates_the_download() {
        let (summary, layer) = room_layer(
            &json!({"rooms":[{"label":"<Kitchen>","printedAreaSquareMeters":12.5,"areaConsistency":"ReviewAreaOutlier","polygon":[{"x":1,"y":2},{"x":0,"y":8},{"x":1,"y":5}]}]}),
            420.,
            210.,
        );
        assert!(summary.contains("1 area warnings") && summary.contains("12.5 m² printed"));
        assert!(layer.contains("0 0 420 210") && layer.contains("1,2 0,8 1,5"));
        assert!(!layer.contains("<Kitchen>") && layer.contains("&lt;Kitchen&gt;"));
        assert!(room_layer(&json!(null), 1., 1.) == Default::default());
        assert!(
            room_layer(&json!({"rooms":[],"status":"Withheld"}), 1., 1.)
                .0
                .contains("withheld")
        );
    }
}
