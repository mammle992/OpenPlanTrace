# Local drawing review

**OpenPlanTrace 0.76.0-dev.2** runs a viewer in your browser on this PC. Each launch starts a separate review session. Keep the terminal open while working.

- **Source from GitHub** — Follow the Windows setup in the top-level README. In PowerShell, open the folder containing `rust` and `samples`. Run `cargo run --release --locked --manifest-path rust/viewer/Cargo.toml -- --port 0 --open`.
- **Locally built Windows viewer** — Double-click **openplantrace-viewer.exe**. Windows opens the viewer in your browser. If the console closes, open PowerShell in the folder containing the program and run `.\openplantrace-viewer.exe --port 0 --no-browser`.

If no tab appears, copy the full address printed in the terminal into a browser on the same PC. Use a browser with a PDF reader. If the embedded original is missing, open the PDF separately and check the page number and orientation.

## Try a practice edit

Select **Try practice plan**. Look for 11 ready spans and two orange windows. Its original is `samples\framed-walls.pdf`. The additional 11 walls needing review are candidates. They can overlap the ready spans, so don't add those two counts together. Compare the short wall between the windows with the PDF. This build misses that part of the top wall.

Choose **Edit plan**, then **Add door or window**. Click twice inside the thick left wall above the short partition, once for each end of a hypothetical door. Select **Door** and **Add opening**. Verify a green mark spans the new gap. Try **Undo last change**. The practice PDF stays unchanged.

## Review your drawing

1. In **Drawing or native scan**, choose the PDF, ASCII DXF or saved native scan JSON. Expand **Restoring a saved scan?** only to attach the original PDF to a saved native scan. Select **Open and review**. Each upload has a 128 MiB limit. Use **Show page** to select an original page from the scan.
2. Compare the solid material and opening marks to the original. Inspect every jamb, corner, fixture and omitted partition. Use **Locate** to highlight one issue. Zoom with the radio controls, then focus the drawing and use the arrow keys to pan. The original and vector drawing have independent zoom and page controls. The vector printout is for review only. Confirm dimensions independently.
3. Choose **Investigate**, **Reject** or **Checked**. **Save decision** stores that item in memory. Saving another decision for the same item replaces the previous one. **Clear this decision and note** removes just that item when saved. These actions leave geometry, exports, scale and source files unchanged. Retain a copy of prior notes if you need history.
4. Select **Download native scan** and **Download local notes**. Check your Downloads folder before replacing the review or pressing Ctrl+C in the terminal. To return later, open the saved native scan and optionally attach the original PDF. Under **Restore notes for this scan**, choose your notes and click **Restore** before entering new ones. Older v1 notes open as a read-only list if the scan and identifiers match. New v2 notes carry a checksum to detect accidental edits. It does not authenticate the author.

The viewer reads native v85 and previous scan versions. Older scans without a source fingerprint open alone for unverified review. To edit those, rescan the drawing. If the generated native JSON exceeds 128 MiB, use the scanner CLI with `--scan-page 1` before starting corrections. Change the page number as needed. Check the resulting JSON fits the limit.

### Change drawings safely

Choose **Open another drawing**. Download any changed files and refresh the page if prompted. Check that your files are saved before you confirm replacement. Select **Replace and review**. An invalid upload keeps the existing review available. Once replaced, old download links expire.

### Startup options

An interactive Windows launch without arguments requests a browser tab. Arguments or redirected input or output leave the browser closed unless you specify `--open`. Use `--no-browser` for scripts. A specific nonzero port must be free. Use `--port 0` to let the OS choose one.

## Correct a plan

Open **Edit plan** from a scan with a source fingerprint. Keep the original PDF open for comparison. The editor works on a separate copy. **Reject** in the review notes leaves geometry intact. Use **Remove** in the editor to exclude an item from the corrected copy.

When you add a door near a corner, check the remaining wall between the opening and the turn. On new v85 scans, OPT can retain the original corner when the full end of the wall still meets it. A cut through that end removes its support. Older saved scans keep their original correction rules. To use the new rules on an older project, scan the original again and review your changes on that copy.

1. Under **Calibrate this page**, enter a known dimension and its length in drawing units, or supply millimetres per drawing unit. Check the scale on each page.
2. Select a wall or opening in the drawing or list. Edit its coordinates, thickness or opening type. For a straight wall, **Connect to another endpoint** moves one end to the selected end of another wall. Confirm the join on the original and inspect any change to a doorway.
3. **Add wall** and **Add door or window** accept two clicks or typed coordinates. The first click marks A and the second marks B. For a new opening, pick both ends inside the same straight wall. A nearby endpoint takes priority. Otherwise the picker can use the full wall width to find a single centerline. Adjust the proposed coordinates before saving. All coordinates use the page's drawing units, with the origin at the top left. A change to an opening may leave a source gap. Inspect the result before filling any space.
4. Check reconstructed rooms and possible voids in **Select and edit**. Axis-based areas need review. **Undo last change** reverses the most recent edit, even on a different page. **History and reset** can discard the whole edit history.
5. Select **Save native scan** and **Download corrected JSON** before changing drawings or closing the viewer. The corrected JSON contains all pages, the edit history and the recalculated geometry. **Page SVG** shows the current page's material and opening marks. The original placement, host wall export and triage notes remain separate.

To continue, reopen the matching native scan. Choose **Edit plan**, expand **Restore saved corrections**, select the corrected JSON and click **Verify and restore**. The viewer checks the scan fingerprint, replays the corrections and verifies a checksum covering the result and revision. This detects accidental changes. It does not authenticate the author. Keep the original native scan even if you also keep the PDF. Rescanning with another build may produce different geometry. The editor accepts up to 256 changes and restores files up to 128 MiB.

## File access

By default the viewer reads only uploaded drawings and embedded assets. Legacy path requests for PDFs, JSON and crop files are disabled, including files inside the working folder. Native review requires no local path access. The optional legacy comparison interface is outside the offline review workflow.

If a legacy workflow requires local paths, place only its intended files in a dedicated directory. Start the viewer with `--legacy-files --root <directory>`. This lets local clients read supported files inside that directory using relative paths. Stop the viewer and restart without `--legacy-files` to return to upload-only mode.
