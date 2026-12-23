<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/opt-header-dark.svg">
  <img src="docs/brand/opt-header.svg" alt="OPT" width="100%">
</picture>

# OpenPlanTrace

**Turn a floor plan into editable walls, openings and room outlines.** OpenPlanTrace (OPT) scans vector, raster and mixed PDFs and ASCII DXF files. A local browser viewer shows the original PDF beside the proposed geometry. You can correct a doorway, join wall ends and export the result as JSON or vector SVG.

**[Download OPT 0.76.0-dev.3 for Windows x64](https://github.com/mammle992/OpenPlanTrace/releases/download/v0.76.0-dev.3/OpenPlanTrace-0.76.0-dev.3-Windows-x64.zip)** | [Release notes](https://github.com/mammle992/OpenPlanTrace/releases/tag/v0.76.0-dev.3) | [SHA-256](https://github.com/mammle992/OpenPlanTrace/releases/download/v0.76.0-dev.3/SHA256SUMS.txt)

This experimental preview is unsigned. Check the scale, wall thickness, missing partitions and every opening against the drawing before using measurements.

## How much does OPT find?

OPT produced at least one ready wall on **81 of 81 development PDFs**. We tested one page per PDF. A ready wall is a proposed span you can review and edit.

| Measured against the drawings | 0.76.0-dev.3 |
| --- | ---: |
| Marked wall length ready for placement | **76.44%**, up from 70.92% |
| Vector / mixed / raster wall length ready | 87.87% / 70.76% / 55.42% |
| Marked doors matched | 27.27% (27 of 99) |
| Marked windows matched | 23.58% (25 of 106) |

Wall coverage measures the length recovered along 199 marked sections on 60 plans. These figures describe the development set. They do not measure false positives or predict accuracy on a new project. **Check doors, windows and room boundaries manually.** [Full results and limitations](docs/validation.md)

## Run OPT on Windows

1. [Download the Windows x64 ZIP](https://github.com/mammle992/OpenPlanTrace/releases/download/v0.76.0-dev.3/OpenPlanTrace-0.76.0-dev.3-Windows-x64.zip). No Rust installation is needed.
2. Right-click the ZIP in File Explorer and choose **Extract All**. Open the extracted folder and double-click **openplantrace-viewer.exe**. Keep the console open.
3. Choose **Try practice plan** in the browser. Look for **12 ready wall spans and two orange windows**. [Follow the walkthrough](#try-the-practice-drawing) to make and save your first correction.

If your ZIP contains `rust` and `docs` but no executable, you downloaded the source. Use the Windows ZIP above or [build from GitHub](#build-from-github).

[Startup help](#run-the-windows-build) | [Another Windows PC](#use-a-second-windows-pc) | [Troubleshooting](#troubleshooting)

### Build from GitHub

[Download the source ZIP](https://github.com/mammle992/OpenPlanTrace/archive/refs/heads/main.zip), choose **Extract All** and open the inner `OpenPlanTrace-main` folder.

1. Install [Rust with rustup](https://rust-lang.org/tools/install/). On Windows, accept the C++ build tools prompt. If installing separately, choose **Desktop development with C++**, the MSVC x64 build tools and a Windows SDK. [Windows build prerequisites](https://rust-lang.github.io/rustup/installation/windows-msvc.html)
2. Close old terminals. In File Explorer open the folder that contains **both** `rust` and `samples`. Click the address bar, type `powershell`, then press Enter. Check the folder and toolchain.

   ```powershell
   Test-Path .\rust\viewer\Cargo.toml
   rustc --version
   cargo --version
   ```

   Expect `True` and Rust 1.99 or newer. OPT 0.76 was tested with Rust 1.99.1. If the first result is `False`, open the inner project folder before continuing.

3. Build and launch the viewer. The first build downloads dependencies and can spend several minutes printing `Compiling`.

   ```powershell
   cargo run --release --locked --manifest-path rust/viewer/Cargo.toml -- --port 0 --open
   ```

4. Leave PowerShell open. Windows picks a free port and opens the viewer in your browser. If no tab appears, copy the **full** address printed after **OpenPlanTrace Viewer at** into your browser on this PC. [Try the practice drawing](#try-the-practice-drawing).

### Run the Windows build

1. Open the extracted Windows ZIP folder in File Explorer. If you built from source, open `rust\viewer\target\release` instead.
2. Double-click **openplantrace-viewer.exe**. Keep the console open. The viewer starts your browser on port 5077 or another free port. Each launch starts a separate review. Use the address in that console if the browser doesn't open.
3. [Try the practice drawing](#try-the-practice-drawing). If the console closes or a DLL is missing, see [Troubleshooting](#troubleshooting).

For the scanner CLI, other operating systems and running the compiled programs again, see the [build and command-line guide](rust/README.md).

## Use a second Windows PC

On the second PC, download and extract the [Windows ZIP](https://github.com/mammle992/OpenPlanTrace/releases/download/v0.76.0-dev.3/OpenPlanTrace-0.76.0-dev.3-Windows-x64.zip), then double-click **openplantrace-viewer.exe**. The viewer runs locally, so its browser address works only on the PC where you start it.

If you built OPT from source, copy the following files and folders from your Windows x64 build into a new folder.

| Copy from the project folder | Purpose |
| --- | --- |
| `rust\viewer\target\release\openplantrace-viewer.exe` | Required for browser review. Includes the practice plan. |
| `samples` | Original practice PDF for restoring a scan, plus other test drawings. |
| `rust\target\release\openplantrace-rs.exe` | Optional terminal program. [Build the scanner separately](rust/README.md#build-once) if you need it. |

Exclude private plans and scan outputs before transferring the folder to the second PC. If you compressed the folder, extract it before you [start the viewer](#run-the-windows-build). A standard MSVC build may require the Microsoft runtime listed under [Troubleshooting](#troubleshooting).

## Try the practice drawing

1. Select **Try practice plan**. The viewer scans a built-in copy of [framed-walls.pdf](samples/framed-walls.pdf). Look for 12 ready wall spans and two orange window marks. Blue shows solid material. This sample has no enclosed room.
2. Compare the top wall to the PDF. The short blue section between the windows should meet the thin partition and stop at both window frames. The walls needing review can overlap ready spans. Keep the counts separate.
3. To try a hypothetical door, choose **Edit plan** and **Add door or window**. Click two distinct points inside the thick left wall above the short partition. Leave some blue wall above the door. Check both coordinates, select **Door** and click **Add opening**. A green mark should span a clear gap. Check that the upper corners and both orange windows remain. Try **Undo last change**. Add the door again before saving.
4. In **Edit plan**, choose **Save native scan** and **Download corrected JSON**. Use **Original scan and notes** to return. For a practice note, select **Investigate** on the scale item, enter a note and click **Save decision**. Use **Download local notes**. Verify the files in Downloads and keep your PDF alongside them.
5. To switch drawings, select **Open another drawing**. If prompted, download changes and refresh. Under **Drawing or native scan**, choose a PDF or ASCII DXF. Confirm replacement and click **Replace and review**. A fresh session uses **Open and review**. File limit is 128 MiB each.
6. When finished, press **Ctrl+C** in the terminal to stop. To practice restoring your work, start the viewer again.

### Reopen saved work

1. In **Drawing or native scan**, select the **native scan JSON**. Expand **Restoring a saved scan?** and attach the exact original PDF. For the practice plan, use `samples/framed-walls.pdf`. Click **Open and review**.
2. Under **Restore notes for this scan**, choose the notes JSON and click **Restore** before entering new notes.
3. Choose **Edit plan**, expand **Restore saved corrections**, select your corrected JSON and click **Verify and restore**. Check that the practice door is still open and both windows remain.

[Five smaller examples](samples/self-test/README.md) | [Editing and recovery](rust/viewer/README.md)

## Troubleshooting

| Symptom | What to do |
| --- | --- |
| No program in the ZIP | [Download the Windows build](#run-opt-on-windows) or [build from source](#build-from-github). |
| The viewer does not start | In File Explorer, open the folder containing the viewer, type `powershell` in the address bar and press Enter. Run `.\openplantrace-viewer.exe --port 0 --no-browser`. Read the message there. |
| `VCRUNTIME140.dll` missing | Install or repair the [Microsoft Visual C++ v14 Redistributable for x64](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170), then reopen the viewer. |
| `cargo` is unknown or Rust is too old | Install rustup, open a new PowerShell window and run `rustup update stable`. Check `rustc --version`. |
| `link.exe` or `kernel32.lib` missing | In Visual Studio Installer, add the MSVC tools and Windows SDK listed above. Reopen PowerShell. |
| Browser cannot connect | Keep the terminal running and use its printed address on the same PC. If the port is busy, restart with `--port 0`. |
| The PDF pane is empty | Choose **Open original at full size** or use a browser with a PDF reader. Confirm the page and orientation. |
| Native scan exceeds 128 MiB | Before editing, [scan one page at a time](rust/README.md#scan-one-page). The limit also applies to the optional PDF. |
| The viewer asks for a matching scan | Reopen the saved native JSON first. Attach the exact PDF that produced it. [Restore notes and corrections](#reopen-saved-work) separately. |
| Output already exists | The CLI protects existing files. Give the next scan a new output folder name. |

## What 0.76 changes

The Rust viewer adds editable walls and openings, undo, saved corrections and room reconstruction after edits. The scanner checks scale against dimension marks, recognizes more door and window symbols and improves wall continuity on some raster and mixed plans. The integration export can now flag openings with a supported wall end on each side for review. These links leave the physical gap clear.

Version 0.76.0-dev.3 adds 38 ready spans on four mixed drawings while retaining the earlier placements. More wall material also left more disconnected ends. Check joins against the original before accepting a room outline.

[CLI and tests](rust/README.md) · [Integration example](rust/INTEGRATION.md) · [History](docs/history.md) · [BSD 2-Clause license](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
