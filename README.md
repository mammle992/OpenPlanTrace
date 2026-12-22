<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/opt-header-dark.svg">
  <img src="docs/brand/opt-header.svg" alt="OPT" width="100%">
</picture>

# OpenPlanTrace

**Turn a floor plan into editable walls, openings and room outlines.** OpenPlanTrace (OPT) scans vector, raster and mixed PDFs and ASCII DXF files. A local browser viewer shows the original PDF beside the proposed geometry. You can correct a doorway, join wall ends and export the result as JSON or vector SVG.

**0.76.0-dev.1 · Experimental · Rust**

Use the results for review. Check the scale, wall thickness, missing partitions and every opening against the drawing before using measurements.

## Run OPT on Windows

Choose the row that matches the files you have. In File Explorer, right-click the ZIP and choose **Extract All** first.

| What you see in the extracted folder | Where to start |
| --- | --- |
| `openplantrace-viewer.exe` and `openplantrace-rs.exe` | [Run the Windows build](#run-the-windows-build) |
| `README.md`, `rust`, `samples` and `docs` | [Build from GitHub](#build-from-github) |
| Only a folder called `OpenPlanTrace-main` | Open that folder first, then follow [Build from GitHub](#build-from-github) |

**GitHub's green Code button downloads source code.** [Download the source ZIP](https://github.com/mammle992/OpenPlanTrace/archive/refs/heads/main.zip) to build 0.76, or [copy a working build to another PC](#use-a-second-windows-pc). The [older Windows releases](https://github.com/mammle992/OpenPlanTrace/releases) have different features and instructions.

### Run the Windows build

1. Open the extracted folder on your Windows x64 PC. Double-click **openplantrace-viewer.exe**. No Rust installation is needed for a prebuilt package. The other program, `openplantrace-rs.exe`, is for terminal commands.
2. Leave the terminal open. Copy the full address printed after **OpenPlanTrace Viewer at** into your browser on **this same PC**. It usually looks like `http://127.0.0.1:5077`. The port may differ.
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

1. In **Drawing or native scan**, choose [samples/self-test/01-insulated-wall.pdf](samples/self-test/01-insulated-wall.pdf). Leave **Original PDF for a saved scan** empty. Click **Open and review**.
2. Look for **one ready wall** and a separate door symbol. This small detail has no enclosed room. Blue shows wall material, green marks doors and orange marks windows. [All five sample results](samples/self-test/README.md)
3. Save any work you want to keep first. Choose **Open another drawing** and check the confirmation box before opening your own PDF or ASCII DXF. The viewer accepts up to 128 MiB per file. Check the page number, units and openings. Use **Edit plan** to adjust a wall or add a door or window by clicking its two ends. **Undo** reverses the last change.
4. Choose **Download native scan** and **Download local notes** on the review page. In **Edit plan**, choose **Save native scan** and, after making changes, **Download corrected JSON**. Keep your original PDF. Opening another drawing replaces the current review. Press **Ctrl+C** in the terminal when you finish.

To resume on another PC, transfer those files privately. Put the native scan JSON in the **first** field and its matching PDF in the **second**. Choose **Open and review**, then **Edit plan**, expand **Restore saved corrections**, choose your corrected JSON and click **Verify and restore**. [Editing, downloads and recovery](rust/viewer/README.md)

## Troubleshooting

| Symptom | What to do |
| --- | --- |
| No program in the ZIP | The source ZIP contains Rust code. Follow [Build from GitHub](#build-from-github). |
| A black window flashes and closes | Open PowerShell in the folder with both programs and run `.\openplantrace-viewer.exe --port 0`. Read the message there. |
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
