//! The editor is usable without scripts. Each selection is a read-only GET.
//! Only the final form submits an edit, with the current revision and page.
use super::*;

fn submit(id: u64, page: u32, rev: u64, action: &str) -> String {
    format!(
        r#"<form method="post" enctype="multipart/form-data" action="/review/{id}/edit"><input type="hidden" name="page" value="{page}"><input type="hidden" name="revision" value="{rev}"><input type="hidden" name="action" value="{action}">"#
    )
}

fn numeric(name: &str, label: &str, value: Option<f64>) -> String {
    let text = value.map_or_else(String::new, |n| n.to_string());
    format!(
        r#"<label>{label}<input type="number" step="any" required name="{name}" value="{text}"></label>"#
    )
}

fn point_text(p: Point) -> String {
    format!("({:.2}, {:.2})", p.x, p.y)
}

fn wall_settings(wall: bool, item: Option<&Feature>) -> String {
    if wall {
        numeric("thickness", "Thickness", item.and_then(|w| w.thickness))
    } else {
        let window = if item.is_some_and(|s| s.kind == "Window") {
            " selected"
        } else {
            ""
        };
        format!(
            r#"<label>Opening<select name="kind"><option>Door</option><option{window}>Window</option></select></label>"#
        )
    }
}

fn endpoints(a: Option<Point>, b: Option<Point>) -> String {
    [
        numeric("x1", "Start X", a.map(|p| p.x)),
        numeric("y1", "Start Y", a.map(|p| p.y)),
        numeric("x2", "End X", b.map(|p| p.x)),
        numeric("y2", "End Y", b.map(|p| p.y)),
    ]
    .concat()
}

fn picker_size(p: &MaterialPage) -> (u32, u32) {
    let scale = (1120. / p.width).min(860. / p.height);
    (
        (scale * p.width).round().max(1.) as u32,
        (scale * p.height).round().max(1.) as u32,
    )
}

// Account for the SVG's default centered "meet" fit inside the image box.
fn click(q: &Selection, p: &MaterialPage) -> Result<Option<Point>, Error> {
    let (x, y) = match (q.x, q.y) {
        (None, None) => return Ok(None),
        (Some(x), Some(y)) => (f64::from(x), f64::from(y)),
        _ => return Err(invalid()),
    };
    let (w, h) = picker_size(p);
    let (w, h) = (f64::from(w), f64::from(h));
    if x > w || y > h {
        return Err(invalid());
    }
    let scale = (w / p.width).min(h / p.height);
    let point = Point::new(
        ((x - w * 0.5) / scale + p.width * 0.5).clamp(0., p.width),
        ((y - h * 0.5) / scale + p.height * 0.5).clamp(0., p.height),
    );
    Ok(Some(point))
}

fn options(sheet: &Sheet, focus: Option<usize>, target: bool) -> String {
    let mut list = String::new();
    for (index, item) in sheet.features.iter().enumerate() {
        if target && (Some(index) == focus || item.kind != "Wall" || item.curved) {
            continue;
        }
        let key = if target {
            escape(&item.id)
        } else {
            index.to_string()
        };
        let selected = if !target && focus == Some(index) {
            " selected"
        } else {
            ""
        };
        let _ = write!(
            list,
            r#"<option value="{key}"{selected}>{} {} · {} → {}</option>"#,
            item.kind,
            escape(&item.id),
            point_text(item.start),
            point_text(item.end)
        );
    }
    list
}

// Suggest a nearby endpoint or wall-axis projection while picking. The
// reviewer always sees the proposed coordinates before they are submitted.
fn snap(pt: Point, sheet: &Sheet, radius: f64, opening: bool) -> Point {
    let near = |p: &Point| p.distance(pt) <= radius;
    let cmp = |a: &Point, b: &Point| a.distance(pt).total_cmp(&b.distance(pt));
    let walls = sheet
        .features
        .iter()
        .filter(|f| f.kind == "Wall" && !f.curved);
    if let Some(tip) = walls
        .clone()
        .flat_map(|w| [w.start, w.end])
        .filter(near)
        .min_by(cmp)
    {
        return tip;
    }
    // A thick wall may be many times wider than the normal pick tolerance.
    // For an opening, the whole wall width is a target. Don't extrapolate
    // past a tip or choose between two overlapping wall bodies.
    if opening {
        let mut inside = walls.clone().filter_map(|w| {
            let (axis, t) = openplantrace_rs::model::on_segment(pt, w.start, w.end);
            (t > 0. && t < 1. && pt.distance(axis) <= w.thickness? * 0.5).then_some(axis)
        });
        if let Some(axis) = inside.next() {
            return if inside.next().is_none() { axis } else { pt };
        }
    }
    walls
        .map(|w| openplantrace_rs::model::on_segment(pt, w.start, w.end).0)
        .filter(near)
        .min_by(cmp)
        .unwrap_or(pt)
}

fn point_choice(
    q: &Selection,
    p: &MaterialPage,
    sheet: &Sheet,
) -> Result<(Option<Point>, Option<Point>), Error> {
    let (w, h) = picker_size(p);
    let radius = 6. * (p.width / f64::from(w)).max(p.height / f64::from(h));
    let opening = q.tool.as_deref() == Some("addOpening");
    let latest = click(q, p)?.map(|pt| snap(pt, sheet, radius, opening));
    match (q.ax, q.ay) {
        (Some(x), Some(y)) if (0.0..=p.width).contains(&x) && (0.0..=p.height).contains(&y) => {
            Ok((Some(Point::new(x, y)), latest))
        }
        (None, None) => Ok((latest, None)),
        _ => Err(invalid()),
    }
}

fn marker(pt: Point, rad: f64, text: &str) -> String {
    let (x, y) = (pt.x, pt.y);
    format!(
        r##"<circle cx="{x}" cy="{y}" r="{rad}" fill="#a41449" stroke="white" stroke-width="1.5" vector-effect="non-scaling-stroke"/><text x="{x}" y="{y}" fill="white" font-size="{rad}" text-anchor="middle" dominant-baseline="central">{text}</text>"##
    )
}

fn selected_form(
    item: &Feature,
    focus: usize,
    id: u64,
    page: u32,
    rev: u64,
    sheet: &Sheet,
) -> String {
    let wid = escape(&item.id);
    let wall = item.kind == "Wall";
    let class = if wall { "wall" } else { "opening" };
    let hidden = format!(r#"<input type="hidden" name="id" value="{wid}">"#);
    let mut out = format!("<h2>{} · {wid}</h2>", item.kind);
    if item.curved {
        out.push_str("<p class=\"warning\">This wall is curved. Only straight walls support endpoint editing.</p>");
    } else {
        let act = if wall { "editWall" } else { "editOpening" };
        let _ = write!(
            out,
            r#"<p>Marker A is the start. B is the end. The values below apply to the entire {class}.</p>{}{hidden}{}{}<button>Update {class}</button></form>"#,
            submit(id, page, rev, act),
            endpoints(Some(item.start), Some(item.end)),
            wall_settings(wall, Some(item))
        );
        if wall {
            let targets = options(sheet, Some(focus), true);
            if !targets.is_empty() {
                let _ = write!(
                    out,
                    r#"<details><summary>Connect to another endpoint</summary><p>Choose the other wall by its ID and coordinates. Check the result against the source. Leave real openings clear.</p>{}{hidden}<label>This endpoint<select name="side"><option value="start">A · Start</option><option value="end">B · End</option></select></label><label>Target wall<select name="target" required><option value="">Choose a wall</option>{targets}</select></label><label>Target endpoint<select name="targetSide"><option value="start">Start</option><option value="end">End</option></select></label><button>Connect endpoints</button></form></details>"#,
                    submit(id, page, rev, "connect")
                );
            }
        }
    }
    let remove = if wall { "removeWall" } else { "removeOpening" };
    let _ = write!(
        out,
        r#"<details><summary>Remove this {class}</summary>{}{hidden}<button class="danger">Remove {class} from edited copy</button></form></details>"#,
        submit(id, page, rev, remove)
    );
    out
}

fn label(action: &str) -> &'static str {
    match action {
        "addWall" => "Add wall",
        "editWall" => "Update wall",
        "removeWall" => "Remove wall",
        "addOpening" => "Add opening",
        "editOpening" => "Update opening",
        "removeOpening" => "Remove opening",
        "setScale" => "Set scale",
        "connect" => "Connect endpoints",
        _ => "Correction",
    }
}

pub(super) fn render(
    review: &Review,
    q: &Selection,
    revision: u64,
    edits: &[Value],
    p: &MaterialPage,
    sheet: &Sheet,
) -> Result<String, Error> {
    let id = review.id;
    let page = p.page_number;
    let n = edits.len();
    let base = format!("/review/{id}/edit");
    let view = format!("{base}?page={page}&amp;revision={revision}");
    let mut out = String::from(include_str!("style.html"));
    let _ = write!(
        out,
        r#"<div class="editor"><section class="card"><div class="editor-head"><div><a href="/review/{id}?page={page}">← Original scan and notes</a><h2>Edit plan · {}</h2></div><div class="revision">Revision {revision} · {n} of {} changes</div></div>"#,
        escape(&review.name),
        corrections::MAX_EDITS
    );
    let _ = write!(
        out,
        r#"<div class="actions"><form action="{base}"><label>Original page<select name="page">"#
    );
    for m in &review.view.pages {
        let selected = if m.page_number == page {
            " selected"
        } else {
            ""
        };
        let _ = write!(out, r#"<option{selected}>{}</option>"#, m.page_number);
    }
    out.push_str(r#"</select></label><button>Show page</button></form>"#);
    if review.source.is_some() {
        let _ = write!(
            out,
            r#"<a href="/review/{id}/source.pdf#page={page}" target="_blank" rel="noopener">Original PDF ↗</a>"#
        );
    }
    let _ = write!(
        out,
        r#"<a href="/review/{id}/scan.json">Save native scan</a>"#
    );
    if let Some(last) = edits.last() {
        let _ = write!(
            out,
            r#"<a class="button" href="/review/{id}/corrected.json?revision={revision}">Download corrected JSON</a><a href="/review/{id}/corrected.svg?page={page}&amp;revision={revision}">Page SVG</a>{}<button>Undo last change · page {}</button></form></div><p class="warning">Save the corrected JSON and the native scan before closing. The JSON includes all pages, edits and reconstructed rooms. Check each room and opening before use. Original exports and review notes remain separate.</p>"#,
            submit(id, page, revision, "undo"),
            last["page"]
        );
        out.push_str("<details><summary>History and reset</summary><ol>");
        for cmd in edits {
            let _ = write!(
                out,
                "<li>Page {} · {} {}</li>",
                cmd["page"].as_u64().unwrap_or_default(),
                label(cmd["op"].as_str().unwrap_or("")),
                escape(cmd["id"].as_str().unwrap_or(""))
            );
        }
        let _ = write!(
            out,
            r#"</ol>{}<label><input type="checkbox" name="confirm" value="yes" required>Discard all edits on every page</label><button class="danger">Reset to original scan</button></form></details>"#,
            submit(id, page, revision, "reset")
        );
    } else {
        out.push_str("</div><p>Edits apply to a separate copy. The original scan and notes remain unchanged.</p>");
        if revision == 0 {
            let _ = write!(
                out,
                r#"<details><summary>Restore saved corrections</summary>{}<label>Corrected JSON for this scan<input type="file" name="record" accept=".json" required></label><button>Verify and restore</button></form></details>"#,
                submit(id, page, revision, "restore")
            );
        }
    }
    let scale = p.units_to_millimeters.map_or_else(
        || {
            "<span class=\"warning\">Uncalibrated. Confirm a dimension before metric use.</span>"
                .into()
        },
        |k| format!("{k:.6} mm per drawing unit · Check a known dimension."),
    );
    let _ = write!(
        out,
        r#"<p>Page {page} · {:.2} × {:.2} drawing units · {scale}</p><details><summary>Calibrate this page</summary><p>Use a dimension you can verify on the original. Calibration changes the conversion factor, keeping every coordinate in drawing units.</p>{}{}{}<button>Calculate and apply scale</button></form>{}{}<button>Set scale directly</button></form></details></section>"#,
        p.width,
        p.height,
        submit(id, page, revision, "measureScale"),
        numeric("drawingLength", "Length in drawing units", None),
        numeric("millimeters", "Actual length in mm", None),
        submit(id, page, revision, "setScale"),
        numeric(
            "unitsToMillimeters",
            "mm per drawing unit",
            p.units_to_millimeters
        )
    );

    let tool = q.tool.as_deref().unwrap_or("select");
    if !matches!(tool, "select" | "addWall" | "addOpening") {
        return Err(invalid());
    }
    let adding = tool != "select";
    let focus = q
        .focus
        .map(|i| sheet.features.get(i).ok_or_else(invalid))
        .transpose()?;
    let mut shapes = String::new();
    let mut controls = String::new();
    let (width, height) = (p.width, p.height);
    let rad = width.max(height) / 122.;
    let _ = write!(
        out,
        r##"<section class="card" id="work"><nav class="actions">"##
    );
    for (key, text) in [
        ("select", "Select and edit"),
        ("addWall", "Add wall"),
        ("addOpening", "Add door or window"),
    ] {
        let selected = if key == tool {
            " aria-current=\"page\""
        } else {
            ""
        };
        let _ = write!(
            out,
            r##"<a href="{view}&amp;tool={key}#work"{selected}>{text}</a>"##
        );
    }
    out.push_str("</nav><p class=\"muted\">Coordinates start at the top left. X increases to the right and Y down. Use drawing units for coordinates and thickness.</p>");
    let image = if adding {
        let (a, b) = point_choice(q, p, sheet)?;
        if let Some(pt) = a {
            shapes.push_str(&marker(pt, rad, "A"))
        }
        if let Some(pt) = b {
            shapes.push_str(&marker(pt, rad, "B"));
            let s = a.ok_or_else(invalid)?;
            let _ = write!(
                shapes,
                r##"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="#a41449" stroke-width="2" stroke-dasharray="6 4" vector-effect="non-scaling-stroke"/>"##,
                s.x, s.y, pt.x, pt.y
            );
        }
        let instruction = match (a, b) {
            (None, _) => "Pick the start point on the plan.",
            (Some(_), None) => "Pick the end point on the plan.",
            _ => "Check the two points. Pick again to adjust the end or restart to move the start.",
        };
        let _ = write!(
            controls,
            r##"<h2>{}</h2><p>{instruction} Clicks snap to a nearby wall endpoint or axis. Check the suggested coordinates or type exact values before saving.</p><a href="{view}&amp;tool={tool}#work">Restart points</a>{}{}{}<button>{}</button></form>"##,
            if tool == "addWall" {
                "New wall"
            } else {
                "New opening"
            },
            submit(id, page, revision, tool),
            endpoints(a, b),
            wall_settings(tool == "addWall", None),
            label(tool)
        );
        let previous=a.map_or_else(String::new,|p|format!(r#"<input type="hidden" name="ax" value="{}"><input type="hidden" name="ay" value="{}">"#,p.x,p.y));
        let (w, h) = picker_size(p);
        format!(
            r##"<form method="get" action="{base}#work" class="pick"><input type="hidden" name="page" value="{page}"><input type="hidden" name="revision" value="{revision}"><input type="hidden" name="tool" value="{tool}">{previous}<input type="image" src="/review/{id}/corrected.svg?page={page}&amp;revision={revision}&amp;inline=true" width="{w}" height="{h}" alt="Pick an endpoint on the plan"><svg viewBox="0 0 {width} {height}" width="{w}" height="{h}" aria-hidden="true">{shapes}</svg></form>"##
        )
    } else {
        let _ = write!(
            controls,
            r##"<form method="get" action="{base}#work"><input type="hidden" name="page" value="{page}"><input type="hidden" name="revision" value="{revision}"><label>Find a wall or opening<select name="focus" required><option value="">Select an item</option>{}</select></label><button>Locate</button></form>"##,
            options(sheet, q.focus, false)
        );
        for (i, item) in sheet.features.iter().enumerate() {
            if item.curved {
                continue;
            }
            let (a, b) = (item.start, item.end);
            let color = if Some(i) == q.focus {
                "#a41449"
            } else if item.thickness == Some(0.) {
                "#688498"
            } else {
                "transparent"
            };
            let _ = write!(
                shapes,
                r##"<a href="{view}&amp;focus={i}#work"><line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{color}" stroke-width="7" vector-effect="non-scaling-stroke"><title>{} · {}</title></line></a>"##,
                a.x,
                a.y,
                b.x,
                b.y,
                item.kind,
                escape(&item.id)
            );
        }
        if let (Some(item), Some(i)) = (focus, q.focus) {
            controls.push_str(&selected_form(item, i, id, page, revision, sheet));
            shapes.push_str(&marker(item.start, rad, "A"));
            shapes.push_str(&marker(item.end, rad, "B"));
        } else {
            controls.push_str("<p>Click a wall or opening on the plan to change or remove it. To join two walls, choose one wall and open Connect to another endpoint.</p>");
        }
        let mut svg = p.svg(true);
        if svg.ends_with("</svg>") {
            svg.truncate(svg.len() - 6);
        }
        format!("{svg}<g class=\"targets\">{shapes}</g></svg>")
    };
    let _ = write!(
        out,
        r#"<div class="bench"><aside>{controls}</aside><div class="stage"><p class="legend">Blue walls · Green doors · Orange windows · Red selection</p>"#
    );
    if !adding && n > 0 {
        out.push_str(&sheet.rooms.0);
    }
    for warning in &p.warnings {
        let _ = write!(out, "<p class=\"warning\">{}</p>", escape(warning));
    }
    let overlay = if adding { "" } else { sheet.rooms.1.as_str() };
    let _ = write!(
        out,
        r#"<div class="drawing" tabindex="0">{image}{overlay}</div></div></div></section></div>"#
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall(x: f64) -> Feature {
        Feature {
            id: x.to_string(),
            start: Point::new(x, 30.),
            end: Point::new(x, 150.),
            kind: "Wall",
            thickness: Some(10.),
            curved: false,
        }
    }

    #[test]
    fn opening_pick_uses_full_width_only_inside_the_wall() {
        let sheet = Sheet {
            features: vec![wall(35.)],
            rooms: Default::default(),
        };
        let pick = Point::new(33., 74.);
        assert_eq!(snap(pick, &sheet, 1.6, true), Point::new(35., 74.));
        assert_eq!(snap(pick, &sheet, 1.6, false), pick);
        for miss in [Point::new(29., 74.), Point::new(33., 152.)] {
            assert_eq!(snap(miss, &sheet, 1.6, true), miss);
        }
    }

    #[test]
    fn ambiguous_wall_bodies_do_not_choose_a_host_for_the_user() {
        let sheet = Sheet {
            features: vec![wall(35.), wall(31.)],
            rooms: Default::default(),
        };
        let pick = Point::new(33., 75.);
        assert_eq!(snap(pick, &sheet, 1.6, true), pick);
        assert_eq!(
            snap(Point::new(35.5, 30.5), &sheet, 1.6, true),
            Point::new(35., 30.)
        );
    }
}
