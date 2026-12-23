<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/opt-header-dark.svg">
  <img src="docs/brand/opt-header.svg" alt="OPT" width="100%">
</picture>

# OpenPlanTrace

**Turn a floor plan into editable walls, openings and room outlines.** OpenPlanTrace (OPT) scans vector, raster and mixed PDFs and ASCII DXF files. A local browser viewer shows the original PDF beside the proposed geometry. You can correct a doorway, join wall ends and export the result as JSON or vector SVG.

**0.76.0-dev.3 | Rust source preview | Windows x64**

Use the results for review. Check the scale, wall thickness, missing partitions and every opening against the drawing before using measurements.

## Run OPT on Windows

**The current GitHub download contains source code.** There is no public Windows ZIP for this preview. [Download the source ZIP](https://github.com/mammle992/OpenPlanTrace/archive/refs/heads/main.zip), right-click it in File Explorer and choose **Extract All**. Open the inner `OpenPlanTrace-main` folder.

| What you see in the extracted folder | Where to start |
| --- | --- |
| `README.md`, `rust`, `samples` and `docs` | [Build from GitHub](#build-from-github) |
| `openplantrace-viewer.exe` from a local build | [Run the Windows build](#run-the-windows-build) |
| A working build on another computer | [Copy it to a second Windows PC](#use-a-second-windows-pc) |

The [older Windows releases](https://github.com/mammle992/OpenPlanTrace/releases) have different features and instructions.

### Build from GitHub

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

1. For later runs, open `rust\viewer\target\release` in File Explorer. If you copied the viewer from another PC, open its destination folder instead.
2. Double-click **openplantrace-viewer.exe**. Keep the console open. The viewer starts your browser on port 5077 or another free port. Each launch starts a separate review. Use the address in that console if the browser doesn't open.
3. [Try the practice drawing](#try-the-practice-drawing). If the console closes or a DLL is missing, see [Troubleshooting](#troubleshooting).

For the scanner CLI, other operating systems and running the compiled programs again, see the [build and command-line guide](rust/README.md).

## Use a second Windows PC

The viewer runs on the PC that starts it. The address from a work computer only works on that computer. To try the viewer at home without installing Rust there, make a new folder and copy the following from your Windows x64 build.

| Copy from the project folder | Purpose |
| --- | --- |
| `rust\viewer\target\release\openplantrace-viewer.exe` | Required for browser review. Includes the practice plan. |
| `samples` | Original practice PDF for restoring a scan, plus other test drawings. |
| `rust\target\release\openplantrace-rs.exe` | Optional terminal program. [Build the scanner separately](rust/README.md#build-once) if you need it. |

Transfer that folder to the second Windows x64 PC, extract it first if zipped, then [start the viewer there](#run-the-windows-build). Leave private plans and scan outputs out of the folder. A standard MSVC build may need the Microsoft runtime listed below.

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
| No program in the ZIP | The source ZIP contains Rust code. Follow [Build from GitHub](#build-from-github). |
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

All 81 development PDFs produced at least one ready wall. The scanner covered 76.44% of the wall length marked on 60 of those plans. A drawing may still have missing walls, openings and room boundaries. [Test results and limitations](docs/validation.md)

[CLI and tests](rust/README.md) · [Integration example](rust/INTEGRATION.md) · [History](docs/history.md) · [BSD 2-Clause license](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
