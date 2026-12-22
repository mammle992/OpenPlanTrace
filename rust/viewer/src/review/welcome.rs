//! First-use screen. Keep practice and file uploads separate. All forms use
//! the same server-side validation, revision checks and one-review store.
use super::*;

const SAMPLE: &[u8] = include_bytes!("../../../../samples/framed-walls.pdf");

pub(super) fn practice() -> (String, Bytes) {
    ("framed-walls.pdf".to_owned(), Bytes::from_static(SAMPLE))
}

const INTRO: &str = r##"<aside class="practice">
<svg viewBox="0 0 244 148" role="img" aria-label="Practice drawing with two window openings">
<path fill="#21577d" fill-rule="evenodd" d="M27 12H67V22H37V70H87V73H37V137H27ZM102 12H142V22H125V59H122V22H102ZM177 12H217V137H207V73H157V70H207V22H177Z"/>
<path fill="none" stroke="#bb610e" stroke-width="2" d="M67 17H102M142 17H177M68 14V20M101 14V20M143 14V20M176 14V20"/></svg>
<h3>First time here?</h3>
<p>Scan a built-in example. Look for 11 ready wall spans and two orange window marks.</p>
<form method="post" action="/review/upload" enctype="multipart/form-data">
<input type="hidden" name="replace" value="none">
<button name="practice" value="framed" type="submit">Try practice plan</button></form>
</aside>"##;

pub(super) async fn screen(current: Option<Arc<Review>>) -> Response {
    let mut active = String::new();
    let mut replacement = r#"<input type="hidden" name="replace" value="none">"#.to_owned();
    let mut example = INTRO;
    let mut action = "Open and review";
    let mut needs_save = false;
    if let Some(r) = current {
        example = "";
        action = "Replace and review";
        let id = r.id;
        let rev = r.notes.revision().await;
        let (edited, has_copy) = r.edits.saved_copy_state().await;
        let token = if edited == 0 {
            format!("{id}-{rev}")
        } else {
            format!("{id}-{rev}-{edited}")
        };
        let label = match (rev > 0, has_copy) {
            (true, true) => "I verified the scan and notes and saved my corrected JSON.",
            (true, false) => "I verified the scan and notes downloads.",
            (false, true) => "I saved the native scan and corrected JSON.",
            (false, false) => "I am ready to replace the current review.",
        };
        let _ = write!(
            active,
            r#"<section class="current"><h3>Current review</h3>
<a class="continue" href="/review/{id}">Continue reviewing {}</a>
<p>Opening another file replaces this review. Keep the original drawing and save the files you need first.</p>
<div class="saves"><a href="/review/{id}/scan.json">Download native scan</a>"#,
            escape(&r.name)
        );
        if rev > 0 {
            let _ = write!(
                active,
                r#"<a href="/review/{id}/notes.json">Download local notes</a>"#
            );
        }
        if has_copy {
            let _ = write!(
                active,
                r#"<a href="/review/{id}/corrected.json?revision={edited}">Download corrected JSON</a>"#
            );
        }
        active.push_str("</div>");
        needs_save = r.notes.dirty().await || r.edits.dirty().await;
        if needs_save {
            active.push_str(r#"<p class="warning">Download your changed notes or corrections above. Check your downloads, then <a href="/">refresh this page</a> to open another file.</p>"#);
        }
        active.push_str(reopen_warning(r.scan.len()));
        active.push_str("</section>");
        replacement = format!(
            r#"<label class="confirm"><input type="checkbox" name="replace" value="{token}" required>{label}</label>"#
        );
    }
    let upload = if needs_save {
        String::new()
    } else {
        format!(
            r#"<form class="upload" method="post" action="/review/upload" enctype="multipart/form-data">
<label for="drawing">Drawing or native scan</label>
<input id="drawing" type="file" name="file" accept=".pdf,.dxf,.json" aria-describedby="formats" required>
<p class="muted" id="formats">PDF, ASCII DXF or saved native JSON · Up to 128 MiB per file</p>
<details><summary>Restoring a saved scan?</summary>
<p>Select your native scan JSON above. Attach its original PDF below to compare the drawing. Leave this field empty for a new scan.</p>
<label for="underlay">Original PDF for a saved scan (optional)</label>
<input id="underlay" type="file" name="source" accept=".pdf">
<p>After opening, choose <strong>Edit plan</strong> to restore corrected JSON. Restore notes on the review page.</p></details>
{replacement}<button type="submit">{action}</button></form>"#
        )
    };
    html(
        "OpenPlanTrace · Open a floor plan",
        &format!(
            r#"{style}<div class="welcome"><section class="card"><div class="start">
<h2>Open a floor plan</h2>
<p>Review walls, doors, windows and room outlines on this computer.</p>
{active}{upload}</div>{example}</section>
<p class="muted">Keep the viewer window open. Save your work before pressing Ctrl+C in that window to stop.</p>
<details><summary>About this preview</summary>
<p>Compare wall faces, openings and measurements with the original. Look for missing walls and furniture mistaken for walls. Check each suggested room before using its area.</p>
<a href="/legacy">Legacy comparison tools</a></details></div>"#,
            style = include_str!("welcome.html")
        ),
    )
}
