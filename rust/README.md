# Rust scanner and viewer

The [quick start](../README.md) uses Rust 1.99 or newer. This development version is **0.74.0-dev.9**. Run these commands from the repository root.

## Review a plan

```sh
cargo run --release --locked --manifest-path rust/viewer/Cargo.toml -- --root . --port 5077
```

Open the loopback address printed by the viewer. The review uses server-rendered Rust and SVG. Upload a drawing or an existing native scan. When attaching a PDF to a saved scan, check that its revision and page numbers match. Download the results before replacing the review. The older interface at `/legacy` uses JavaScript and may fetch PDF.js.

## Save and validate a scan

```sh
cargo build --release --locked --manifest-path rust/Cargo.toml --bin openplantrace-rs
```

The executable is `rust/target/release/openplantrace-rs` (append `.exe` on Windows). With that directory on your PATH, try

```sh
openplantrace-rs scan samples/self-test/01-insulated-wall.pdf --out wall-demo
openplantrace-rs validate wall-demo/scan.json --deep
openplantrace-rs validate wall-demo/placement.json --deep
openplantrace-rs material-view wall-demo/scan.json.gz --material-svg wall-demo/material.svg --material-json wall-demo/material.json
```

Use a new directory for each run. Existing output paths are protected from overwrites. For a long PDF, use `--scan-page N` with a one-based page number. The scanner selects its input route per page. It retains native vector coordinates and can also use local raster evidence on mixed pages. Supply `--units-to-mm N` only when you know how many real millimetres one drawing unit represents.

## Interpret the result

- **Native scan v74** holds the source primitives and wall decisions. `scan.json.gz` contains the same scan compressed. Earlier revisions replay with their own rules. A successful deep check verifies the stored evidence and derived geometry. It cannot verify that a particular stroke is a wall in the real building.
- **Placement v3** contains `pages[].barriers` for physical wall spans. Use the material export for the full painted result. `wallGraph` also includes nonmaterial connections. A threshold at an opening and a joint between precast panels must stay clear.
- **Openings** retain measured endpoints, supporting walls and symbol evidence. `SwingUnresolved` means the door is located but the swing direction needs review. A corner window can have two arms. A bay window can share a graph vertex with a partition along its chord.
- **Rooms** are in `pages[].placementRoomReconstruction`. Compare each polygon and its door connections against the original. A drawing caption is a review hint. Printed areas, area measured to wall axes and net floor area have separate fields. Unknown scale leaves geometry in drawing units. A closed wall cycle can still contain missing partitions.
- **Structure v2** is a derived view. Older public JSON Schema contracts under `docs/schemas` use independent version numbers.

## Run the tests

```sh
cargo test --locked --manifest-path rust/Cargo.toml
cargo test --release --locked --manifest-path rust/viewer/Cargo.toml
python -B -m unittest discover -s rust/qa -p "test_score*.py"
```

The Python checks are optional QA tools. Scanning runs in Rust. The Rust integration test [paired_network.rs](tests/paired_network.rs) creates a PDF in memory and tests rotations, scale, competing furniture marks, opening protection and replay of altered data. [Current QA report](../docs/validation.md)

Optional model commands use `--features onnx`. Model weights and training drawings are excluded from this repository. See the [runtime notices](THIRD-PARTY-RASTER-NOTICES.md) before distributing a binary.
