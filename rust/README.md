# Build the scanner and viewer

The [Windows quick start](../README.md) covers the browser workflow. This page covers building **0.76.0-dev.3** from source and running the command line. Use the full checkout, including `docs/`, `samples/` and `tools/`. The Rust build embeds schemas and viewer assets. Run these commands from the folder containing the top-level README. The two Rust crates have separate Cargo manifests.

## Build once

Install [Rust with Cargo](https://rust-lang.org/tools/install/) 1.99 or newer. On Windows, use the MSVC toolchain with Visual Studio C++ Build Tools and a Windows SDK. Close and reopen PowerShell after installation. The first build needs internet access for crates.

```sh
cargo build --release --locked --manifest-path rust/viewer/Cargo.toml
cargo build --release --locked --manifest-path rust/Cargo.toml --bin openplantrace-rs
```

With Cargo's default output directories, these are the PowerShell commands to run the two programs. The first command runs until you stop it with Ctrl+C. Run the other commands after stopping it or in a second terminal opened in the same folder.

```powershell
.\rust\viewer\target\release\openplantrace-viewer.exe --port 0
```

Open the full address the viewer prints. The [review guide](viewer/README.md) covers corrections and saving. The viewer binds to the local computer. The native viewer works offline after the build. The optional legacy browser interface can fetch PDF.js.

```powershell
.\rust\target\release\openplantrace-rs.exe --version
.\rust\target\release\openplantrace-rs.exe scan .\samples\self-test\01-insulated-wall.pdf --out first-scan
.\rust\target\release\openplantrace-rs.exe validate .\first-scan\placement.json --deep
```

If you [copied the programs to a second Windows PC](../README.md#use-a-second-windows-pc), open PowerShell in the folder containing `openplantrace-rs.exe` and `samples` and run these commands instead.

```powershell
.\openplantrace-rs.exe --version
.\openplantrace-rs.exe scan .\samples\self-test\01-insulated-wall.pdf --out first-scan
.\openplantrace-rs.exe validate .\first-scan\placement.json --deep
```

On Linux or macOS, the equivalent source-build commands use forward slashes and omit `.exe`. The 0.76 test results here were collected on Windows x64.

```sh
./rust/viewer/target/release/openplantrace-viewer --port 0
./rust/target/release/openplantrace-rs scan samples/self-test/01-insulated-wall.pdf --out first-scan
./rust/target/release/openplantrace-rs validate first-scan/placement.json --deep
```

If you set `CARGO_TARGET_DIR`, both executables go under its `release` subfolder instead. For a repeat scan, choose an unused output directory.

## Scan one page

Use this if you only need one floor, or if the native scan for the whole document exceeds the viewer's 128 MiB upload limit. From the project folder, substitute your PDF path and keep the quotes around paths containing spaces.

```powershell
.\rust\target\release\openplantrace-rs.exe scan ".\My floor plan.pdf" --scan-page 1 --out second-scan
```

The first page is 1. Omit `--scan-page` to scan the whole document. OPT selects vector, raster or mixed processing per page. Keep large jobs on a writable local disk. Supply `--units-to-mm` only if you know how many real millimetres each drawing unit represents. Verify the scale independently.

## Read the output

| File | Contents |
| --- | --- |
| `scan.json` and `scan.json.gz` | Native v86 source evidence and decisions. In the viewer, open the uncompressed JSON. Optionally attach the exact original PDF for comparison. |
| `placement.json` | Proposed wall spans, openings, connection graph and reconstructed rooms. |
| `connections.svg` | Zoomable graph when exterior connection data is available. Graph links across openings add no wall material. |
| `walls.svg`, `openings.svg` | Separate inspection views. Use **Placement material** in the viewer to check the solid wall shape. |

The first scanned page uses the SVG names above. Later pages add a prefix such as `page-2-`. OPT still reads earlier native scan versions through v85. Open scans without a source fingerprint alone for unverified review. Rescan the original drawing to edit it.

Keep the exact native JSON with any corrections. The original placement remains distinct from a corrected copy. For applications consuming proposed walls and openings, see the [integration example](INTEGRATION.md). Successful validation checks file consistency. Compare the result against the original drawing before applying it.

## Test this checkout

```sh
cargo test --release --locked --manifest-path rust/Cargo.toml
cargo test --release --locked --manifest-path rust/viewer/Cargo.toml
```

Optional scoring tests require Python 3.11 or newer. The scanner itself runs in Rust.

```sh
python -B -m unittest discover -s rust/qa -p "test_score*.py"
```

[Validation results](../docs/validation.md) · [Synthetic examples](../samples/self-test/README.md) · [Raster runtime notices](THIRD-PARTY-RASTER-NOTICES.md)

Optional model commands require the `onnx` feature and your own suitable model weights. Training drawings and trained models are excluded.
