# Local drawing review

On Windows, extract the whole package and double-click **openplantrace-viewer.exe**. Keep the console open. The viewer opens a browser on this PC. If needed, copy the full address printed in the console. The viewer uses an available port if its default port is busy. Each launch is a separate session.

Select **Try practice plan** to scan the built-in example. Look for 11 ready spans and two orange windows. Its original is `samples\framed-walls.pdf`. The additional 11 walls needing review are candidates. They can overlap the ready spans, so don't add those two counts together. Compare the short wall between the windows with the PDF. This build misses that part of the top wall. The door exercise in START-HERE.txt is a practice edit to a copy.

For manual startup, open PowerShell in the extracted folder and run `.\openplantrace-viewer.exe --port 0 --no-browser`. If you have the source checkout, run `cargo run --release --locked --manifest-path rust/viewer/Cargo.toml -- --port 0` from the folder containing `rust` and `samples`. Open the printed loopback address. Leave the terminal running during review. The browser handles PDF display, so use a browser with a built-in PDF reader. If the embedded original is missing, open the original separately and check its page number and orientation.

1. In **Drawing or native scan**, choose the PDF, ASCII DXF or saved native scan JSON. Expand **Restoring a saved scan?** only to attach the original PDF to a saved native scan. Select **Open and review**. Each upload has a 128 MiB limit. Use **Show page** to select an original page from the scan.
2. Compare the solid material and opening marks to the original. Inspect every jamb, corner, fixture and omitted partition. Use **Locate** to highlight one issue. Zoom with the radio controls, then focus the drawing and use the arrow keys to pan. The original and vector drawing have independent zoom and page controls. The vector printout is for review only. Confirm dimensions independently.
3. Choose **Investigate**, **Reject** or **Checked**. **Save decision** stores that item in memory. Saving another decision for the same item replaces the previous one. **Clear this decision and note** removes just that item when saved. These actions leave geometry, exports, scale and source files unchanged. Retain a copy of prior notes if you need history.
4. Download both the native scan and local notes. Verify the files have been saved before replacing the review or pressing Ctrl+C in the terminal. Reopen the saved scan together with the original PDF, then restore the matching notes. A new scan of the same drawing may have a different revision. Older v1 notes open as a read-only list if the scan and identifiers match. New v2 notes carry a checksum to detect accidental edits. It does not authenticate the author.

### Change drawings safely

Choose **Open another drawing**. Download any changed files and refresh the page if prompted. Check that your files are saved before you confirm replacement. Select **Replace and review**. An invalid upload keeps the existing review available. Once replaced, old download links expire.

### Startup options

An interactive Windows launch without arguments requests a browser tab. Arguments or redirected input or output leave the browser closed unless you specify `--open`. Use `--no-browser` for scripts. A specific nonzero port must be free. Use `--port 0` to let the OS choose one.

## Correct a plan

Open **Edit plan** from a scan with a source fingerprint. Keep the original PDF open for comparison. The editor works on a separate copy. **Reject** in the review notes leaves geometry intact. Use **Remove** in the editor to exclude an item from the corrected copy.

1. Under **Calibrate this page**, enter a known dimension and its length in drawing units, or supply millimetres per drawing unit. Check the scale on each page.
2. Select a wall or opening in the drawing or list. Edit its coordinates, thickness or opening type. For a straight wall, **Connect to another endpoint** moves one end to the selected end of another wall. Confirm the join on the original and inspect any change to a doorway.
3. **Add wall** and **Add door or window** accept two clicks or typed coordinates. The first click marks A and the second marks B. For a new opening, pick both ends inside the same straight wall. A nearby endpoint takes priority. Otherwise the picker can use the full wall width to find a single centerline. Adjust the proposed coordinates before saving. All coordinates use the page's drawing units, with the origin at the top left. A change to an opening may leave a source gap. Inspect the result before filling any space.
4. Check reconstructed rooms and possible voids in **Select and edit**. Axis-based areas need review. **Undo** reverses the last change across all pages. **History and reset** can discard the whole edit history.
5. Download **corrected JSON** and the **native scan** before changing drawings or closing the viewer. The corrected JSON contains all pages, the edit history and the recalculated geometry. **Page SVG** shows the current page's material and opening marks. The original placement, host wall export and triage notes remain separate.

To continue, reopen the matching native scan, choose **Edit plan**, then **Restore saved corrections**. The viewer checks the scan fingerprint, replays the corrections and verifies a checksum covering the result and revision. This detects accidental changes. It does not authenticate the author. Save the original native scan even if you also keep the PDF. Rescanning with another build may produce different geometry. The editor accepts up to 256 changes and restores files up to 128 MiB.

## File access

By default the viewer reads only uploaded drawings and embedded assets. Legacy path requests for PDFs, JSON and crop files are disabled, including files inside the working folder. Native review requires no local path access. The optional legacy comparison interface is outside the offline review workflow.

If a legacy workflow requires local paths, place only its intended files in a dedicated directory. Start the viewer with `--legacy-files --root <directory>`. This lets local clients read supported files inside that directory using relative paths. Stop the viewer and restart without `--legacy-files` to return to upload-only mode.
