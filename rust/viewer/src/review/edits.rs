//! Corrections are replayed against the immutable placement every time.
//! A download contains both the explicit edits and their recomputed result.
use super::{
    Bytes, Error, MaterialPage, MaterialView, Review, Scan, Viewer, error, escape, find, html,
    source_digest,
};
use axum::{
    extract::{Multipart, Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use openplantrace_rs::{corrections, model::Point};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write, sync::Arc};
use tokio::sync::RwLock;

mod controls;

const LIMIT: usize = 128 * 1024 * 1024;
type Fields = BTreeMap<String, Bytes>;

struct Feature {
    id: String,
    start: Point,
    end: Point,
    thickness: Option<f64>,
    kind: &'static str,
    curved: bool,
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn point(v: &Value) -> Option<Point> {
    Some(Point::new(v["x"].as_f64()?, v["y"].as_f64()?))
}

struct Sheet {
    features: Vec<Feature>,
    rooms: (String, String),
}
type Sheets = BTreeMap<u32, Sheet>;

fn sheets(packet: &Value, corrected: bool) -> Sheets {
    rows(&packet["pages"])
        .iter()
        .filter_map(|p| {
            let page = u32::try_from(p["pageNumber"].as_u64()?).ok()?;
            let walls = rows(&p["barriers"]).iter().filter_map(|b| {
                let spans = rows(&b["spans"]);
                Some(Feature {
                    id: b["wallId"].as_str()?.to_owned(),
                    start: point(&spans.first()?["start"])?,
                    end: point(&spans.last()?["end"])?,
                    thickness: b["thickness"].as_f64(),
                    kind: "Wall",
                    curved: spans.iter().any(|s| !s["curve"].is_null()),
                })
            });
            let openings = rows(&p["openings"]).iter().filter_map(|o| {
                let line = o
                    .get("placementThreshold")
                    .filter(|t| t.is_object())
                    .unwrap_or(o);
                Some(Feature {
                    id: o["id"].as_str()?.to_owned(),
                    start: point(&line["start"])?,
                    end: point(&line["end"])?,
                    thickness: None,
                    kind: if o["kind"] == "Window" {
                        "Window"
                    } else {
                        "Door"
                    },
                    curved: false,
                })
            });
            let rooms = if corrected {
                super::room_layer(
                    &p["placementRoomReconstruction"],
                    p["width"].as_f64()?,
                    p["height"].as_f64()?,
                )
            } else {
                Default::default()
            };
            Some((
                page,
                Sheet {
                    features: walls.chain(openings).collect(),
                    rooms,
                },
            ))
        })
        .collect()
}

struct ResultView {
    packet: Bytes,
    view: MaterialView,
    sheets: Sheets,
}

#[derive(Default)]
struct History {
    revision: u64,
    downloaded: u64,
    edits: Vec<Value>,
    result: Option<Arc<ResultView>>,
}

pub(super) struct Session {
    original: Sheets,
    history: RwLock<History>,
}

fn conflict() -> Error {
    error(
        StatusCode::CONFLICT,
        "This edit revision is out of date. Reload Edit plan to see the current changes.",
    )
}

impl Session {
    pub(super) fn new(original: &Value) -> Self {
        Self {
            original: sheets(original, false),
            history: RwLock::new(History::default()),
        }
    }
    pub(super) async fn saved_copy_state(&self) -> (u64, bool) {
        let h = self.history.read().await;
        (h.revision, h.result.is_some())
    }
    pub(super) async fn revision(&self) -> u64 {
        self.history.read().await.revision
    }
    pub(super) async fn dirty(&self) -> bool {
        let h = self.history.read().await;
        h.result.is_some() && h.downloaded != h.revision
    }
    pub(super) async fn download(&self, rev: Option<u64>, requested: bool) -> Result<Bytes, Error> {
        let mut h = self.history.write().await;
        if rev != Some(h.revision) {
            return Err(conflict());
        }
        let bytes = h.result.as_ref().ok_or_else(conflict)?.packet.clone();
        if requested {
            h.downloaded = h.revision;
        }
        Ok(bytes)
    }
    pub(super) async fn svg(
        &self,
        review: &Review,
        page: Option<u32>,
        rev: Option<u64>,
    ) -> Result<Bytes, Error> {
        let h = self.history.read().await;
        if rev != Some(h.revision) {
            return Err(conflict());
        }
        let view = h.result.as_ref().map_or(&review.view, |r| &r.view);
        let p = view
            .pages
            .iter()
            .find(|p| Some(p.page_number) == page)
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "Select an original page."))?;
        Ok(p.svg(true).into())
    }
}

pub(super) async fn entry(review: &Review, page: u32) -> String {
    if !review.has_digest {
        return "<p class=\"warning\">Rescan the original to enable corrections for this older scan.</p>".into();
    }
    let h = review.edits.history.read().await;
    let text = if h.result.is_some() {
        format!(
            "Viewing the original scan. The edited copy has {} changes. Download it from the editor.",
            h.edits.len()
        )
    } else {
        "Correct walls, connect endpoints, adjust door and window positions, and check the scale in a separate copy.".into()
    };
    format!(
        r#"<section class="card"><a class="button" href="/review/{}/edit?page={page}">Edit plan</a> <p>{text}</p></section>"#,
        review.id
    )
}

#[derive(Deserialize, Default)]
pub(crate) struct Selection {
    page: Option<u32>,
    revision: Option<u64>,
    focus: Option<usize>,
    tool: Option<String>,
    // The HTML image submit button reports a pixel relative to its rendered box.
    x: Option<u32>,
    y: Option<u32>,
    ax: Option<f64>,
    ay: Option<f64>,
}

pub(crate) async fn show(
    State(state): State<Viewer>,
    Path(id): Path<u64>,
    Query(q): Query<Selection>,
) -> Result<Response, Error> {
    let review = find(&state, id).await?;
    if !review.has_digest {
        return Err(error(
            StatusCode::CONFLICT,
            "Rescan the original drawing to enable corrections.",
        ));
    }
    let number = super::page(
        &review,
        &super::PageQuery {
            page: q.page,
            issue: None,
        },
    )?
    .page_number;
    let (revision, result, edits) = {
        let h = review.edits.history.read().await;
        (h.revision, h.result.clone(), h.edits.clone())
    };
    if (q.focus.is_some() || q.x.is_some() || q.ax.is_some() || q.revision.is_some())
        && q.revision != Some(revision)
    {
        return Err(conflict());
    }
    let (view, sheets) = result
        .as_ref()
        .map_or((&review.view, &review.edits.original), |r| {
            (&r.view, &r.sheets)
        });
    let sheet = sheets.get(&number).ok_or_else(conflict)?;
    let p = view
        .pages
        .iter()
        .find(|p| p.page_number == number)
        .ok_or_else(conflict)?;
    let body = controls::render(&review, &q, revision, &edits, p, sheet)?;
    let warning = super::reopen_warning(review.scan.len());
    Ok(html("Edit plan", &format!("{warning}{body}")))
}

fn invalid() -> Error {
    error(
        StatusCode::BAD_REQUEST,
        "Check the selected item, coordinates and values. No changes were made.",
    )
}
fn read<'a>(data: &'a Fields, key: &str) -> Result<&'a str, Error> {
    data.get(key)
        .and_then(|b| std::str::from_utf8(b).ok())
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)
}
fn number(fields: &Fields, key: &str) -> Result<f64, Error> {
    read(fields, key)?
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(invalid)
}

fn operation(fields: &Fields, page: u32, action: &str) -> Result<Value, Error> {
    let mut edit = json!({"op":action,"page":page});
    let mut allowed = vec!["page", "revision", "action"];
    match action {
        "addWall" | "editWall" | "removeWall" | "addOpening" | "editOpening" | "removeOpening"
        | "connect" => {
            if !action.starts_with("add") {
                allowed.push("id");
                edit["id"] = json!(read(fields, "id")?);
            }
            if action == "connect" {
                for field in ["side", "target", "targetSide"] {
                    allowed.push(field);
                    edit[field] = json!(read(fields, field)?);
                }
                if edit["id"] == edit["target"]
                    || ["side", "targetSide"]
                        .iter()
                        .any(|&s| !matches!(edit[s].as_str(), Some("start" | "end")))
                {
                    return Err(invalid());
                }
            } else if !action.starts_with("remove") {
                allowed.extend(["x1", "y1", "x2", "y2"]);
                edit["start"] = json!({"x":number(fields,"x1")?,"y":number(fields,"y1")?});
                edit["end"] = json!({"x":number(fields,"x2")?,"y":number(fields,"y2")?});
                if edit["start"] == edit["end"] {
                    return Err(invalid());
                }
                if action.ends_with("Wall") {
                    allowed.push("thickness");
                    let width = number(fields, "thickness")?;
                    if width <= 0. {
                        return Err(invalid());
                    }
                    edit["thickness"] = json!(width);
                } else {
                    allowed.push("kind");
                    let kind = read(fields, "kind")?;
                    if !matches!(kind, "Door" | "Window") {
                        return Err(invalid());
                    }
                    edit["kind"] = json!(kind);
                }
            }
        }
        "setScale" | "measureScale" => {
            let factor = if action == "setScale" {
                allowed.push("unitsToMillimeters");
                number(fields, "unitsToMillimeters")?
            } else {
                allowed.extend(["drawingLength", "millimeters"]);
                let length = number(fields, "drawingLength")?;
                if length <= 0. {
                    return Err(invalid());
                }
                number(fields, "millimeters")? / length
            };
            if !factor.is_finite() || factor <= 0. {
                return Err(invalid());
            }
            edit = json!({"op":"setScale","page":page,"unitsToMillimeters":factor});
        }
        _ => return Err(invalid()),
    }
    if fields.len() != allowed.len() || fields.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(invalid());
    }
    Ok(edit)
}

// Hash the entire derivative, including the revision, without allocating a
// second full JSON buffer. This detects accidental edits, not authorship.
fn checksum(packet: &Value) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    struct Sink(Sha256);
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut sink = Sink(Sha256::new());
    serde_json::to_writer(&mut sink, packet).map_err(|e| e.to_string())?;
    Ok(sink
        .0
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn replay(
    review: &Review,
    mut edits: Vec<Value>,
    mut revision: u64,
    record: Option<Bytes>,
) -> Result<History, String> {
    let digest = source_digest(&review.scan);
    let saved = if let Some(bytes) = record {
        let raw: Value = serde_json::from_slice(&bytes)
            .map_err(|_| "Select an unmodified corrected JSON file.")?;
        if raw["scanSha256"] != digest || raw["schemaVersion"] != "openplantrace.reviewed.v1" {
            return Err("This correction file belongs to a different scan. Reopen the matching native scan.".into());
        }
        let commands = rows(&raw["edits"]);
        revision = raw["reviewRevision"].as_u64().ok_or("Missing revision.")?;
        if commands.is_empty()
            || commands.len() > corrections::MAX_EDITS
            || revision < commands.len() as u64
            || revision > 1_000_000_000
        {
            return Err("Invalid correction count or revision.".into());
        }
        edits = commands.to_vec();
        Some(raw)
    } else {
        None
    };
    if edits.is_empty() {
        return Ok(History {
            revision,
            ..History::default()
        });
    }
    let placement: Value = serde_json::from_slice(&review.placement).map_err(|e| e.to_string())?;
    let mut packet = corrections::apply_for_scan(&placement, &edits, &review.native_schema)?;
    drop(placement);
    packet["scanSha256"] = json!(digest);
    packet["reviewRevision"] = json!(revision);
    packet["contentSha256"] = json!(checksum(&packet)?);
    if saved.as_ref().is_some_and(|v| *v != packet) {
        return Err(
            "This correction file has changed or cannot be reproduced from the saved scan.".into(),
        );
    }
    let restored = saved.is_some();
    drop(saved);
    let scan: Scan = serde_json::from_slice(&review.scan).map_err(|e| e.to_string())?;
    let mut view = corrections::material_view(&scan, &packet)?;
    for (page, data) in view.pages.iter_mut().zip(rows(&packet["pages"])) {
        page.warnings.extend(
            rows(&data["warnings"])
                .iter()
                .filter_map(|w| w.as_str().map(str::to_owned)),
        );
    }
    drop(scan);
    let sheets = sheets(&packet, true);
    let bytes = serde_json::to_vec(&packet).map_err(|e| e.to_string())?;
    if bytes.len() > LIMIT {
        return Err(
            "The corrected drawing exceeds the 128 MiB restore limit. Scan one page at a time."
                .into(),
        );
    }
    Ok(History {
        revision,
        downloaded: if restored { revision } else { 0 },
        edits,
        result: Some(Arc::new(ResultView {
            packet: bytes.into(),
            view,
            sheets,
        })),
    })
}

pub(crate) async fn update(
    State(state): State<Viewer>,
    Path(id): Path<u64>,
    mut form: Multipart,
) -> Result<Response, Error> {
    // Share the scan permit so an upload, edit and note update cannot replace
    // each other's review during a replay, even if the HTTP client goes away.
    let permit = state.scans.clone().try_acquire_owned().map_err(|_| {
        error(
            StatusCode::TOO_MANY_REQUESTS,
            "The viewer is busy. Try again.",
        )
    })?;
    let review = find(&state, id).await?;
    if !review.has_digest {
        return Err(error(
            StatusCode::CONFLICT,
            "Rescan the original drawing to enable corrections.",
        ));
    }
    let mut fields = Fields::new();
    while let Some(field) = form.next_field().await.map_err(|_| invalid())? {
        let key = field.name().ok_or_else(invalid)?.to_owned();
        if key.len() > 32 || fields.len() >= 12 || fields.contains_key(&key) {
            return Err(invalid());
        }
        let bytes = field.bytes().await.map_err(|_| invalid())?;
        if bytes.len() > if key == "record" { LIMIT } else { 4096 } {
            return Err(invalid());
        }
        fields.insert(key, bytes);
    }
    let revision = read(&fields, "revision")?
        .parse::<u64>()
        .map_err(|_| invalid())?;
    let page = read(&fields, "page")?
        .parse::<u32>()
        .map_err(|_| invalid())?;
    if !review.edits.original.contains_key(&page) {
        return Err(invalid());
    }
    let mut edits = {
        let h = review.edits.history.read().await;
        if revision != h.revision {
            return Err(conflict());
        }
        h.edits.clone()
    };
    let mut record = None;
    match read(&fields, "action")? {
        "undo" if fields.len() == 3 => {
            edits.pop().ok_or_else(invalid)?;
        }
        "reset" if fields.len() == 4 && read(&fields, "confirm")? == "yes" => {
            edits.clear();
        }
        "restore" if fields.len() == 4 && revision == 0 => {
            record = Some(fields.get("record").ok_or_else(invalid)?.clone());
        }
        "undo" | "reset" | "restore" => return Err(conflict()),
        _ if edits.len() >= corrections::MAX_EDITS => {
            return Err(error(
                StatusCode::CONFLICT,
                "The correction limit was reached. Undo an edit or save this version.",
            ));
        }
        action => edits.push(operation(&fields, page, action)?),
    }
    let source = review.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let result = replay(&source, edits, revision + 1, record);
        (permit, result)
    })
    .await
    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let (_permit, result) = outcome;
    let dest = format!("/review/{id}/edit?page={page}");
    match result {
        Ok(next)=>{
            *review.edits.history.write().await=next;
            Ok(Redirect::to(&dest).into_response())
        }
        Err(message)=>Ok((StatusCode::UNPROCESSABLE_ENTITY,html("Check this correction",&format!(
            r#"<section class="card"><h2>Correction could not be applied</h2><p>{}</p><p>No changes were saved. Use Back to adjust the values or <a href="{dest}">reopen the plan</a>.</p></section>"#,escape(&message)
        ))).into_response())
    }
}
