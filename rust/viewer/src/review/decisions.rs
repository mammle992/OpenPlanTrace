//! Local triage only. No path here mutates a scan, scale, host or room.
use super::{Error, Review, Viewer, error, escape, find, html, input, source_digest};
use axum::{
    extract::{Multipart, Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use openplantrace_rs::model::{OpeningKind, PageScan, Point, Scan};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};
use tokio::sync::RwLock;

const LEGACY: &str = "openplantrace.review-notes.v1";
const SCHEMA: &str = "openplantrace.review-notes.v2";
const LIMIT: usize = 2048;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    page_number: u32,
    entity: String,
    action: Action,
    note: String,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
enum Action {
    Checked,
    Investigate,
    Reject,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: String,
    source_sha256: String,
    scan_sha256: String,
    scan_schema: String,
    revision: u64,
    entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_sha256: Option<String>,
}

// A checksum of the canonical record without its checksum field. This catches
// accidental edits even when two sheets share an issue ID such as page-scale.
// It provides no authentication of the reviewer or of their decisions.
impl Record {
    fn checksum(&self) -> Result<String, Error> {
        debug_assert!(self.content_sha256.is_none());
        let bytes =
            serde_json::to_vec(self).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        Ok(source_digest(&bytes))
    }
}

enum Restored {
    Verified(StateData),
    LegacyPreview(String),
}
#[derive(Default)]
struct StateData {
    revision: u64,
    downloaded: u64,
    entries: BTreeMap<(u32, String), Entry>,
}
pub(super) struct Notebook {
    digest: Option<String>,
    scan_hash: String,
    schema: String,
    pages: BTreeMap<u32, Vec<Issue>>,
    data: RwLock<StateData>,
}
struct Issue {
    id: String,
    reason: String,
    points: Vec<Point>,
}

/// Re-read original page geometry, including image footprints and raster
/// observations, before aligning a supplied PDF. Old digests alone cannot
/// establish that a saved page actually came from that sheet.
// The digest and the saved scan have already been checked. Only the
// *freshly imported* inventory may contain additional revision-specific
// measurements. Keep the complete older inventory, its order and its shapes.
fn in_source_revision(id: &str, revision: u8) -> bool {
    revision >= 86
        || !(id.starts_with("raster:divider:")
            || id.starts_with("pdf:") && id.contains(":opt:sampled-rgb:"))
}

pub(super) fn check_frames(scan: &Scan, bytes: &[u8]) -> Result<(), String> {
    let revision = openplantrace_rs::model::native_scan_revision(&scan.schema_version)
        .ok_or("Unknown native scan revision")?;
    let selected = (scan.pages.len() == 1).then(|| scan.pages[0].page_number);
    let doc = input::load_bytes_selected(input::DrawingFormat::Pdf, bytes, selected)?;
    for page in &scan.pages {
        let source = doc
            .pages
            .iter()
            .find(|p| p.number == page.page_number)
            .ok_or("Original PDF page missing")?;
        let imported = source
            .primitives
            .iter()
            .filter(|p| in_source_revision(&p.id, revision));
        if page.pdf_input.is_none()
            || source.width != page.width
            || source.height != page.height
            || imported.clone().count() != page.primitives.len()
        {
            return Err("The selected page or frame does not match the source PDF.".into());
        }
        // IDs for text/image operators were document-relative before v76.
        for (a, b) in imported.zip(&page.primitives) {
            if a.layer != b.layer
                || a.stroke_width != b.stroke_width
                || serde_json::to_vec(&a.shape).map_err(|e| e.to_string())?
                    != serde_json::to_vec(&b.shape).map_err(|e| e.to_string())?
            {
                return Err("Source geometry does not match the selected scan page.".into());
            }
        }
    }
    Ok(())
}

fn point(v: &Value) -> Option<Point> {
    Some(Point::new(v["x"].as_f64()?, v["y"].as_f64()?))
}
fn linked_openings(placed: &Value) -> BTreeSet<&str> {
    placed["wallGraph"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["contributesWallMaterial"] == false)
        .flat_map(|e| e["openingIds"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect()
}
fn issues(p: &PageScan, placed: &Value) -> Vec<Issue> {
    use openplantrace_rs::placement::{WallReason, WallStatus};
    let mut issues = vec![];
    let mut add = |id: String, reason: String, points: Vec<Point>| {
        if issues.len() < 4096 {
            issues.push(Issue { id, reason, points });
        }
    };
    if p.units_to_millimeters.is_none() {
        add(
            "page-scale".into(),
            "Scale missing. Use a known dimension before any metric work.".into(),
            vec![],
        );
    }
    let openings = placed["openings"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let linked = linked_openings(placed);
    for (idx, o) in p.openings.iter().enumerate() {
        let a = openings.get(idx).filter(|a| a["id"] == o.id);
        let missing = a
            .and_then(|e| e["placementHostWallIds"].as_array())
            .is_none_or(|v| v.len() != 2);
        let swing = o.kind == OpeningKind::Door && o.operation == "SwingUnresolved";
        let unconnected = !missing
            && (!linked.contains(o.id.as_str())
                || a.is_none_or(|item| !item["placementThreshold"].is_object()));
        if missing || swing || unconnected {
            let mut reason = format!("{:?}", o.kind);
            if missing {
                reason.push_str(
                    " · Check the clear gap and jambs. Two placement supports are unconfirmed.",
                );
            }
            if swing {
                reason.push_str(" Swing direction unresolved.");
            }
            if unconnected {
                reason.push_str(" · Two supports were identified. The placement threshold or graph connection is unconfirmed. Inspect both jambs and the gap.");
            }
            add(format!("opening/{}", o.id), reason, vec![o.start, o.end]);
        }
    }
    for room in placed["placementRoomReconstruction"]["rooms"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(id) = room["id"].as_str() {
            let mut points: Vec<_> = room["polygon"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(point)
                .take(2048)
                .collect();
            if let Some(a) = points.first().copied() {
                points.push(a)
            }
            add(
                format!("room/{id}"),
                "Proposed room · Check partitions, holes and net outline. Heated area unknown."
                    .into(),
                points,
            );
        }
    }
    let walls: BTreeMap<_, _> = p.walls.iter().map(|w| (&w.id, w)).collect();
    for d in p
        .placement_decisions
        .iter()
        .flatten()
        .filter(|d| d.status != WallStatus::Ready)
    {
        if let Some(w) = walls.get(&d.wall_id) {
            add(
                format!("wall/{}", d.wall_id),
                match d.reason {
                    WallReason::ConnectedWallNeedsReview => "Wall · Check both ends against the drawing. Look for a gap, a duplicate wall or a line from furniture before joining.".into(),
                    _ => format!("Wall · {:?} · {:?}", d.status, d.reason),
                },
                vec![w.start, w.end],
            );
        }
    }
    for item in p.withheld_walls.iter().flatten() {
        add(
            format!("withheld/{}", item.wall.id),
            format!("Excluded candidate · {:?}", item.reason),
            vec![item.wall.start, item.wall.end],
        );
    }
    add(
        "page-review".into(),
        "Check for omitted walls, misplaced furniture and open exterior ends.".into(),
        vec![],
    );
    issues
}

impl Notebook {
    pub(super) fn new(scan: &Scan, placement: &Value, bytes: &[u8]) -> Self {
        let pages = scan
            .pages
            .iter()
            .zip(placement["pages"].as_array().into_iter().flatten())
            .map(|(p, placed)| (p.page_number, issues(p, placed)))
            .collect();
        Self {
            digest: scan.source_sha256.clone(),
            scan_hash: source_digest(bytes),
            schema: scan.schema_version.clone(),
            pages,
            data: RwLock::new(StateData::default()),
        }
    }
    pub(super) async fn dirty(&self) -> bool {
        let s = self.data.read().await;
        s.downloaded != s.revision
    }
    pub(super) async fn revision(&self) -> u64 {
        self.data.read().await.revision
    }
    pub(super) async fn download(&self, requested: bool) -> Result<Vec<u8>, Error> {
        let mut s = self.data.write().await;
        let mut record = Record {
            schema_version: SCHEMA.into(),
            scan_schema: self.schema.clone(),
            source_sha256: self
                .digest
                .clone()
                .ok_or_else(|| error(StatusCode::CONFLICT, "Rescan to bind review notes."))?,
            scan_sha256: self.scan_hash.clone(),
            revision: s.revision,
            entries: s.entries.values().cloned().collect(),
            content_sha256: None,
        };
        record.content_sha256 = Some(record.checksum()?);
        let out = serde_json::to_vec_pretty(&record)
            .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        if requested {
            s.downloaded = s.revision;
        }
        Ok(out)
    }
    fn restore(&self, raw: &[u8]) -> Result<Restored, Error> {
        let invalid = || {
            error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Notes do not match this scan, page, issue or saved revision. Nothing was changed. Reopen the exact native scan and use the unedited notes file.",
            )
        };
        let mut record: Record = serde_json::from_slice(raw).map_err(|_| invalid())?;
        let legacy = record.schema_version == LEGACY && record.content_sha256.is_none();
        if (!legacy && record.schema_version != SCHEMA)
            || record.scan_schema != self.schema
            || self.digest.as_ref() != Some(&record.source_sha256)
            || record.scan_sha256 != self.scan_hash
            || record.entries.len() > LIMIT
            || record.revision < record.entries.len() as u64
            || record.revision > 1_000_000_000
        {
            return Err(invalid());
        }
        if !legacy {
            let checksum = record.content_sha256.take().ok_or_else(invalid)?;
            if checksum != record.checksum()? {
                return Err(invalid());
            }
        }
        let mut next = StateData {
            revision: record.revision,
            downloaded: record.revision,
            ..Default::default()
        };
        for entry in record.entries {
            if entry.note.len() > 1024
                || !self
                    .pages
                    .get(&entry.page_number)
                    .is_some_and(|v| v.iter().any(|i| i.id == entry.entity))
            {
                return Err(invalid());
            }
            if next
                .entries
                .insert((entry.page_number, entry.entity.clone()), entry)
                .is_some()
            {
                return Err(invalid());
            }
        }
        if legacy {
            let mut rows = String::new();
            for entry in next.entries.values() {
                let _ = write!(
                    rows,
                    "<li>Page {} · <code>{}</code> · {:?} · {}</li>",
                    entry.page_number,
                    escape(&entry.entity),
                    entry.action,
                    escape(&entry.note)
                );
            }
            return Ok(Restored::LegacyPreview(rows));
        }
        Ok(Restored::Verified(next))
    }
    pub(super) async fn render(
        &self,
        review: u64,
        page: u32,
        width: f64,
        height: f64,
        which: Option<usize>,
    ) -> (String, String) {
        let Some(list) = self.pages.get(&page) else {
            return Default::default();
        };
        let selected = which.unwrap_or(0);
        let Some(issue) = list.get(selected) else {
            return (
                "<p>Issue unavailable on this page.</p>".into(),
                String::new(),
            );
        };
        let state = self.data.read().await;
        let entry = state.entries.get(&(page, issue.id.clone()));
        let mut options = String::new();
        let begin = selected.saturating_sub(10);
        for (i, row) in list.iter().enumerate().skip(begin).take(24) {
            let checked = if i == selected { " selected" } else { "" };
            let status = if state.entries.contains_key(&(page, row.id.clone())) {
                "✓ "
            } else {
                ""
            };
            let _ = write!(
                options,
                r#"<option value="{i}"{checked}>{status}{}. {}</option>"#,
                i + 1,
                escape(&row.reason)
            );
        }
        let mut nav = String::new();
        for (label, i) in [
            ("Previous", selected.checked_sub(1)),
            ("Next", Some(selected + 1)),
        ] {
            if let Some(i) = i.filter(|i| *i < list.len()) {
                let _ = write!(
                    nav,
                    r##"<a href="/review/{review}?page={page}&amp;issue={i}#triage">{label}</a>"##
                );
            }
        }
        let total = if list.len() >= 4096 {
            "4096+ (list capped)".to_owned()
        } else {
            list.len().to_string()
        };
        let mut html = format!(
            r#"<section id="triage" class="card triage"><h2>Review item {} of {total}</h2><form method="get" action="/review/{review}"><input type="hidden" name="page" value="{page}"><label>Locate an issue<select name="issue">{options}</select></label><button type="submit">Locate</button>{nav}</form><p><strong>{}</strong> <code>{}</code></p>"#,
            selected + 1,
            escape(&issue.reason),
            escape(&issue.id)
        );
        if self.digest.is_some() {
            let (decision, note) = entry.map_or(("Unreviewed".to_string(), String::new()), |e| {
                (format!("{:?}", e.action), escape(&e.note))
            });
            let rev = state.revision;
            let clear = if entry.is_some() {
                "<option value=\"Clear\">Clear this decision and note</option>"
            } else {
                ""
            };
            let _ = write!(
                html,
                r#"<form method="post" action="/review/{review}/note" enctype="multipart/form-data"><input type="hidden" name="page" value="{page}"><input type="hidden" name="issue" value="{selected}"><input type="hidden" name="revision" value="{rev}"><label>Local triage · {decision}<select name="action" required><option value="">Choose a decision</option><option>Investigate</option><option>Reject</option><option>Checked</option>{clear}</select></label><label>Note<input type="text" name="note" maxlength="256" value="{note}"></label><button>Save decision</button></form><p class="muted">{} in memory · Revision {rev} · Decisions never approve a scale, change geometry or certify a room. Saving replaces this item's previous decision and note.</p><div class="actions"><a href="/review/{review}/notes.json">Download local notes</a>"#,
                state.entries.len()
            );
            if rev == 0 {
                let _ = write!(
                    html,
                    r#"<form method="post" action="/review/{review}/note" enctype="multipart/form-data"><label>Restore notes for this scan<input type="file" name="record" accept=".json" required></label><button>Restore</button></form>"#
                );
            }
            html.push_str("</div>");
            if rev != 0 {
                html.push_str(r#"<p class="warning">Keep both the native scan and local notes. Verify both downloads finished before replacing this review or stopping the viewer. To resume, reopen the saved scan and restore its notes.</p>"#);
            }
        } else {
            html.push_str("<p>Source identity unavailable. Rescan to save decisions.</p>");
        }
        html.push_str("</section>");
        let mut overlay = String::new();
        if !issue.points.is_empty() {
            let points = issue
                .points
                .iter()
                .map(|p| format!("{},{}", p.x, p.y))
                .collect::<Vec<_>>()
                .join(" ");
            overlay = format!(
                r##"<svg class="focus-layer" viewBox="0 0 {width} {height}" role="img" aria-label="Selected review geometry"><polyline points="{points}" vector-effect="non-scaling-stroke" stroke="#ffffff" stroke-width="6" fill="none"/><polyline points="{points}" vector-effect="non-scaling-stroke" stroke="#a41449" stroke-width="3" stroke-dasharray="7 4" fill="none"/></svg>"##
            );
        }
        (html, overlay)
    }
}

pub(crate) async fn update(
    State(state): State<Viewer>,
    Path(id): Path<u64>,
    mut form: Multipart,
) -> Result<Response, Error> {
    let _permit = state
        .scans
        .clone()
        .try_acquire_owned()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, "Review busy"))?;
    let review: std::sync::Arc<Review> = find(&state, id).await?;
    let book = &review.notes;
    let invalid = || {
        error(
            StatusCode::BAD_REQUEST,
            "Choose a valid review item and decision.",
        )
    };
    if book.digest.is_none() {
        return Err(invalid());
    }
    let mut fields = BTreeMap::new();
    while let Some(field) = form.next_field().await.map_err(|_| invalid())? {
        let key = field.name().ok_or_else(invalid)?.to_owned();
        if !matches!(
            key.as_str(),
            "page" | "issue" | "revision" | "action" | "note" | "record"
        ) {
            return Err(invalid());
        }
        let bytes = field.bytes().await.map_err(|_| invalid())?;
        if fields.insert(key, bytes).is_some() {
            return Err(invalid());
        }
    }
    let mut s = book.data.write().await;
    let stale = || {
        error(
            StatusCode::CONFLICT,
            "Review changed in another tab. Reload before saving.",
        )
    };
    if let Some(raw) = fields.get("record") {
        if s.revision != 0 || fields.len() != 1 {
            return Err(stale());
        }
        match book.restore(raw)? {
            Restored::Verified(data) => *s = data,
            Restored::LegacyPreview(rows) => {
                return Ok(html(
                    "Legacy notes",
                    &format!(
                        r#"<section class="card"><h2>Legacy notes · Read only</h2><p class="warning">Nothing was imported. These older notes have no decision checksum. Recheck each page and enter any decisions you still want to keep.</p><a href="/review/{id}">Return to this review</a><ol>{rows}</ol></section>"#
                    ),
                ));
            }
        }
        return Ok(Redirect::to(&format!("/review/{id}")).into_response());
    }
    let get = |key: &str| {
        fields
            .get(key)
            .and_then(|b| std::str::from_utf8(b).ok())
            .ok_or_else(invalid)
    };
    if get("revision")?.parse::<u64>().ok() != Some(s.revision) {
        return Err(stale());
    }
    let page = get("page")?.parse::<u32>().map_err(|_| invalid())?;
    let idx = get("issue")?.parse::<usize>().map_err(|_| invalid())?;
    let issue = book
        .pages
        .get(&page)
        .and_then(|p| p.get(idx))
        .ok_or_else(invalid)?;
    let key = (page, issue.id.clone());
    let destination = format!("/review/{id}?page={page}&issue={idx}#triage");
    let action = match get("action")? {
        "Checked" => Action::Checked,
        "Investigate" => Action::Investigate,
        "Reject" => Action::Reject,
        "Clear" => {
            s.entries.remove(&key).ok_or_else(invalid)?;
            s.revision += 1;
            return Ok(Redirect::to(&destination).into_response());
        }
        _ => return Err(invalid()),
    };
    let note = get("note")?;
    if note.len() > 1024 {
        return Err(invalid());
    }
    if s.entries.len() >= LIMIT && !s.entries.contains_key(&key) {
        return Err(error(StatusCode::CONFLICT, "Review limit reached."));
    }
    s.entries.insert(
        key,
        Entry {
            page_number: page,
            entity: issue.id.clone(),
            action,
            note: note.into(),
        },
    );
    s.revision += 1;
    Ok(Redirect::to(&destination).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archived_overlay_uses_only_the_original_evidence_types() {
        for id in [
            "pdf:p2:path:8:subpath:1:opt:sampled-rgb:0000",
            "raster:divider:5",
        ] {
            assert!(!in_source_revision(id, 84));
            assert!(!in_source_revision(id, 85));
            assert!(in_source_revision(id, 86));
        }
        for id in [
            "pdf:p2:path:8:subpath:1",
            "raster:face:5",
            "pdf:p1:image:1",
            "raster:divider-extra:1",
        ] {
            assert!(in_source_revision(id, 85));
            assert!(in_source_revision(id, 86));
        }
    }
    #[test]
    fn placement_supports_and_material_edges_are_not_opening_links() {
        let page = serde_json::json!({
            "openings":[{"id":"A","placementHostWallIds":["left","right"]}],
            "wallGraph":{"edges":[
                {"contributesWallMaterial":true,"openingIds":["A"]},
                {"contributesWallMaterial":false,"openingIds":["B"]},
                {"openingIds":["C"]}
            ]}
        });
        assert_eq!(linked_openings(&page), BTreeSet::from(["B"]));
    }
}
