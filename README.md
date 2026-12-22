<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/opt-header-dark.svg">
  <img src="docs/brand/opt-header.svg" alt="OPT" width="100%">
</picture>

# OpenPlanTrace

**Turn a floor plan into editable walls, openings and room outlines.** OpenPlanTrace (OPT) scans vector, raster and mixed PDFs and ASCII DXF files. A local browser viewer shows the original PDF beside the proposed geometry. You can correct a doorway, join wall ends and export the result as JSON or vector SVG.

**0.76.0-dev.1 | Windows preview candidate | Rust**

Use the results for review. Check the scale, wall thickness, missing partitions and every opening against the drawing before using measurements.

## Run OPT on Windows

Choose the row that matches the files you have. In File Explorer, right-click the ZIP and choose **Extract All** first.

| What you see in the extracted folder | Where to start |
| --- | --- |
| `openplantrace-viewer.exe` and `openplantrace-rs.exe` | [Run the Windows build](#run-the-windows-build) |
| `README.md`, `rust`, `samples` and `docs` | [Build from GitHub](#build-from-github) |
| Only a folder called `OpenPlanTrace-main` | Open that folder first, then follow [Build from GitHub](#build-from-github) |

**GitHub's green Code button downloads source code.** [Download the source ZIP](https://github.com/mammle992/OpenPlanTrace/archive/refs/heads/main.zip) for the published source, or [copy a working build to another PC](#use-a-second-windows-pc). The new startup and practice flow described here is included in this local candidate. The [older Windows releases](https://github.com/mammle992/OpenPlanTrace/releases) have different features and instructions.

### Run the Windows build

1. Open the extracted folder on your Windows x64 PC. Double-click **openplantrace-viewer.exe**. No Rust installation is needed for a prebuilt package. The other program, `openplantrace-rs.exe`, is for terminal commands.
2. Keep the terminal open. On Windows, double-clicking opens your default browser. If no tab appears, copy the full address printed after **OpenPlanTrace Viewer at** into a browser on this PC. The viewer uses port 5077 when available and chooses a free port if needed. A second launch has its own review.
3. [Try the practice drawing](#try-the-practice-drawing). If the terminal closes or a DLL is missing, see [Troubleshooting](#troubleshooting).

### Build from GitHub

1. Install [Rust with rustup](https://rust-lang.org/tools/install/). On Windows, accept the C++ build tools prompt. If installing separately, choose **Desktop development with C++**, the MSVC x64 build tools and a Windows SDK. [Windows build prerequisites](https://rust-lang.github.io/rustup/installation/windows-msvc.html)
2. Close old terminals. In File Explorer open the folder that contains **both** `rust` and `samples`. Click the address bar, type `powershell`, then press Enter. Check the folder and toolchain.

   ```powershell
   Test-Path .\rust\viewer\Cargo.toml
   rustc --version
   cargo --version
   ```

   Expect `True` and Rust 1.99 or newer. OPT 0.76 was tested with Rust 1.99.1. If the first result is `False`, open the inner project folder before continuing.

3. Run the following command. The first build downloads dependencies and can spend several minutes printing `Compiling`. Wait for the local address.

   ```powershell
   cargo run --release --locked --manifest-path rust/viewer/Cargo.toml -- --port 0
   ```

4. Copy the **full** local address the viewer prints into your browser. Port zero asks Windows to pick a free port. Keep PowerShell open. You can reuse the same command next time.

For the scanner CLI, other operating systems and running the compiled programs again, see the [build and command-line guide](rust/README.md).

## Use a second Windows PC

If you already have the tested Windows package, transfer the **whole ZIP** and extract it on the second PC. The address printed by a viewer running at work only works on the work computer.

If you built from source on one Windows x64 PC, you can run that build on another Windows x64 PC. With the [default build commands](rust/README.md#build-once), copy `rust\viewer\target\release\openplantrace-viewer.exe` and `rust\target\release\openplantrace-rs.exe` into a new folder alongside the `samples` folder. You only need the viewer executable for browser review. Leave your private drawings and previous scan outputs out of this folder. Start the viewer on the second PC and open the new address it prints.

## Try the practice drawing

1. Select **Try practice plan**. The viewer scans a built-in copy of [framed-walls.pdf](samples/framed-walls.pdf). Look for 11 ready wall spans and two orange window marks. Blue shows solid material. This sample has no enclosed room.
2. Compare the top wall to the PDF. This preview misses the short section between the windows. The 11 walls needing review can overlap ready spans. Keep the counts separate.
3. To try a hypothetical door, choose **Edit plan** and **Add door or window**. Click two distinct points inside the thick left wall above the short partition. Check both coordinates, select **Door** and click **Add opening**. A green mark should span a clear gap. Try **Undo last change**. Add the door again before saving.
4. In **Edit plan**, choose **Save native scan** and **Download corrected JSON**. Use **Original scan and notes** to return. For a practice note, select **Investigate** on the scale item, enter a note and click **Save decision**. Use **Download local notes**. Verify the files in Downloads and keep your PDF alongside them.
5. To switch drawings, select **Open another drawing**. If prompted, download changes and refresh. Under **Drawing or native scan**, choose a PDF or ASCII DXF. Confirm replacement and click **Replace and review**. A fresh session uses **Open and review**. File limit is 128 MiB each.
6. When finished, press **Ctrl+C** in the terminal to stop. To practice restoring your work, start the viewer again.

To resume, select the saved native JSON in **Drawing or native scan**. Expand **Restoring a saved scan?** and select the exact original PDF. For the practice plan, use `samples/framed-walls.pdf`. Open the scan, choose **Edit plan**, expand **Restore saved corrections**, select your corrected JSON and click **Verify and restore**. Restore notes separately on the review page.

[Five smaller examples](samples/self-test/README.md) | [Editing and recovery](rust/viewer/README.md)

## Troubleshooting

| Symptom | What to do |
| --- | --- |
| No program in the ZIP | The source ZIP contains Rust code. Follow [Build from GitHub](#build-from-github). |
| The viewer does not start | Open PowerShell in the folder with both programs and run `.\openplantrace-viewer.exe --port 0 --no-browser`. Read the message there. |
| `VCRUNTIME140.dll` missing | Install or repair the [Microsoft Visual C++ v14 Redistributable for x64](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170), then reopen the viewer. |
| `cargo` is unknown or Rust is too old | Install rustup, open a new PowerShell window and run `rustup update stable`. Check `rustc --version`. |
| `link.exe` or `kernel32.lib` missing | In Visual Studio Installer, add the MSVC tools and Windows SDK listed above. Reopen PowerShell. |
| Browser cannot connect | Keep the terminal running and use its printed address on the same PC. If the port is busy, restart with `--port 0`. |
| The PDF pane is empty | Choose **Open original at full size** or use a browser with a PDF reader. Confirm the page and orientation. |
| Output already exists | The CLI protects existing files. Give the next scan a new output folder name. |

## What 0.76 changes

The Rust viewer adds editable walls and openings, undo, saved corrections and room reconstruction after edits. The scanner checks scale against dimension marks, recognizes more door and window symbols and improves wall continuity on some raster and mixed plans.

On 81 development PDFs, 80 produced at least one ready wall. The additional eight wall spans and 19 opening observations came from one drawing. Detection alone does not confirm that an opening belongs to a particular wall. [Test results and limitations](docs/validation.md)

[CLI and tests](rust/README.md) · [Integration example](rust/INTEGRATION.md) · [History](docs/history.md) · [BSD 2-Clause license](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
