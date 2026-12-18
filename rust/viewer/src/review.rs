//! Native material review. Geometry and downloads come from the Rust export contract.
use super::{Error, MIB, Viewer, error};
use axum::{
    body::{Body, Bytes},
    extract::{Multipart, Path, Query, State},
    http::{StatusCode, header},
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

mod panels;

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
        let caution = room["areaConsistency"] == "ReviewAreaOutlier";
        flagged += usize::from(caution);
        let color = if caution {
            "#bd4208"
        } else {
            ["#087f79", "#6251b1", "#2876bc"][i % 3]
        };
        let note = if caution {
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
    let recent = state
        .reviews
        .current
        .read()
        .await
        .as_ref()
        .map(|r| {
            format!(
                "<p><a href=\"/review/{}\">Continue reviewing {}</a></p>",
                r.id,
                escape(&r.name)
            )
        })
        .unwrap_or_default();
    html(
        "OpenPlanTrace native review",
        &format!(
            r#"<section class="card"><h2>Review the material OPT will place</h2><p>Open a PDF or ASCII DXF to scan, or a native scan JSON to review a saved result. Walls are drawn from the actual placement material, including finishes and junctions.</p>
<form method="post" action="/review/upload" enctype="multipart/form-data"><label>Drawing or native scan<input type="file" name="file" accept=".pdf,.dxf,.json" required></label><label>Original PDF for a saved scan (optional)<input type="file" name="source" accept=".pdf"></label><button type="submit">Open and review</button></form>
<p class="muted">Files stay on this computer. One result is retained in memory; opening another replaces it. Download the scan archive to keep its source evidence. Uploads are limited to 128 MiB per file.</p>{recent}</section>
<section class="card"><h2>Check against the original drawing</h2><p>Inspect missing or duplicated walls, furniture mistaken for material, blocked doors and windows, and unsupported connections. A supported wall is not a guarantee that the whole drawing is complete.</p><p><a href="/legacy">Open the legacy detailed viewer</a> for annotations and comparison tools. Its wall display omits some exported finish and junction material; use native review for placement material.</p></section>"#
        ),
    )
}

fn decode_scan(bytes: &[u8]) -> Result<Scan, String> {
    if let Ok(scan) = serde_json::from_slice::<Scan>(bytes) {
        return Ok(scan);
    }
    let encoded: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if encoded["schemaVersion"].as_str() != Some(openplantrace_rs::compact::NATIVE) {
        return Err("Open a native scan.json or native compact scan. A placement file or viewer snapshot does not contain the full source evidence.".into());
    }
    serde_json::from_value(openplantrace_rs::compact::decode(&encoded)?).map_err(|e| e.to_string())
}

pub(super) async fn upload(
    State(state): State<Viewer>,
    mut form: Multipart,
) -> Result<Response, Error> {
    let permit = state
        .scans
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, "a scan is already running"))?;
    let (mut file, mut source) = (None, None);
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| error(StatusCode::BAD_REQUEST, e))?
    {
        let field_name = field.name().unwrap_or("").to_owned();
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
    let (name, bytes) =
        file.ok_or_else(|| error(StatusCode::BAD_REQUEST, "Missing drawing or native scan."))?;
    let id = state.reviews.next.fetch_add(1, Ordering::Relaxed);
    let (review, _permit) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let ext = FilePath::new(&name).extension().and_then(|v|v.to_str()).unwrap_or("");
        let (scan,source,supplied_underlay) = if ext.eq_ignore_ascii_case("json") {
            (decode_scan(&bytes)?,source.clone(),source.is_some())
        } else {
            if source.is_some() { return Err("An optional original PDF is only used with a saved scan. Fresh PDF scans already include their original.".to_string()); }
            let format=input::DrawingFormat::of(FilePath::new(&name)).ok_or("Supply a PDF, ASCII DXF, or native scan JSON.")?;
            let doc=input::load_bytes(format,&bytes)?;
            let scan=pipeline::scan_document(doc,&Options::default(),None,format==input::DrawingFormat::Pdf)?;
            (scan,(format==input::DrawingFormat::Pdf).then_some(bytes),false)
        };
        export::validate(&scan)?;
        let (placement,view)=export::material_view::project_with_placement(&scan)?;
        let layers = placement["pages"].as_array().into_iter().flatten()
            .zip(&view.pages)
            .map(|(page, material)| (material.page_number,review_layer(page,material.width,material.height)))
            .collect();
        let scan_bytes=serde_json::to_vec(&scan).map_err(|e|e.to_string())?;
        let placement=serde_json::to_vec(&placement).map_err(|e|e.to_string())?;
        let materials=serde_json::to_vec(&view).map_err(|e|e.to_string())?;
        Ok::<_,String>((Review{id,name,view,layers,scan:scan_bytes.into(),placement:placement.into(),materials:materials.into(),source,supplied_underlay}, _permit))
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
            r#"<section class="sheet"><h2>Original PDF · page {}</h2><object data="/review/{id}/source.pdf#page={}" type="application/pdf"><a href="/review/{id}/source.pdf">Open the original PDF</a></object><p><a target="_blank" rel="noopener" href="/review/{id}/source.pdf#page={}">Open original at full size</a></p>{}</section>"#,
            p.page_number,
            p.page_number,
            p.page_number,
            if review.supplied_underlay {
                "<p class=\"warning\">This PDF was supplied with a saved scan. Confirm that it is the matching revision and page.</p>"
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
    let inventory = if layer.panels {
        format!("<span>{} ready panels</span>", p.ready_wall_count)
    } else {
        format!(
            "<span>{} ready walls</span><span>{} walls needing review</span><span>{} evidence-only walls</span><span>{} opening observations</span>",
            p.ready_wall_count,
            p.review_wall_count,
            p.evidence_only_wall_count,
            p.openings.len()
        )
    };
    let legend = if layer.panels {
        r#"<span class="blue">Blue panels</span>"#
    } else {
        r#"<span class="blue">Blue walls</span> · <span class="green">Green doors</span> · <span class="orange">Orange windows</span>. Opening lines are reference marks, not wall material."#
    };
    let body = format!(
        r#"<section class="card"><p><a href="/">Open another drawing</a></p><h2>{}</h2><p>Scan loaded · Review required · Engine {}</p><div class="counts">{inventory}</div><p>{}</p><form method="get" action="/review/{id}"><label>Page<select name="page">{options}</select></label><button type="submit">Show page</button></form><div class="actions"><a href="/review/{id}/scan.json">Download native scan</a><a href="/review/{id}/placement.json">Download placement</a><a href="/review/{id}/materials.json">Download displayed material geometry</a><a href="/review/{id}/material.svg?page={}">Download vector SVG</a></div>{warnings}</section><div class="panels{}">{source}<section class="sheet"><h2>Placement material · original page {}</h2><p class="legend">{legend}</p>{summary}<div class="drawing">{}{overlay}</div><p><a target="_blank" rel="noopener" href="/review/{id}/material.svg?page={}&inline=true">Open vector view at full size</a></p><p class="muted">Only supported placement material is drawn. A missing wall can still require review. The original drawing remains the reference.</p></section></div>"#,
        escape(&review.name),
        escape(&review.view.engine_version),
        escape(&scale),
        p.page_number,
        if source.is_empty() { " single" } else { "" },
        p.page_number,
        p.svg(true),
        p.page_number
    );
    Ok(html(&review.name, &body))
}

#[derive(Default, Deserialize)]
pub(super) struct DownloadQuery {
    page: Option<u32>,
    #[serde(default)]
    inline: bool,
}

pub(super) async fn download(
    State(state): State<Viewer>,
    Path((id, kind)): Path<(u64, String)>,
    Query(query): Query<DownloadQuery>,
) -> Result<Response, Error> {
    let review = find(&state, id).await?;
    let (mime, bytes, attachment) = match kind.as_str() {
        "scan.json" => ("application/json", review.scan.clone(), true),
        "placement.json" => ("application/json", review.placement.clone(), true),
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
            let p = page(&review, &PageQuery { page: query.page })?;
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
            420., 210.,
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
