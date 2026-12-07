# OpenPlanTrace Rust alpha

**Current source version 0.12.70-alpha.60. Review proposed placement against the original drawing.**

OpenPlanTrace reads vector, raster and mixed PDFs and ASCII DXF. It exports observed geometry, ready wall spans, doors, windows and supported connections. The earlier scanner is available on the [legacy C# branch](https://github.com/mammle992/OpenPlanTrace/tree/codex/legacy-csharp-before-rust).

## Build and scan

With Rust 1.99.1:

```sh
cargo test --locked --manifest-path rust/Cargo.toml --features onnx
cargo build --release --locked --manifest-path rust/Cargo.toml --features onnx
cargo check --locked --manifest-path rust/viewer/Cargo.toml
```

From the repository root in PowerShell:

```powershell
.\rust\target\release\openplantrace-rs.exe scan .\samples\self-test\01-insulated-wall.pdf --out .\first-scan
.\rust\target\release\openplantrace-rs.exe validate .\first-scan\scan.json --deep
.\rust\target\release\openplantrace-rs.exe validate .\first-scan\placement.json --deep
```

Use a fresh output directory for each scan. The five existing synthetic PDFs exercise specific vector paint and wall visibility cases. [Sample provenance](samples/self-test/README.md)

## Alpha 60

The scanner recovers both exposed ends of a short insulated exterior pier and links supported door and window jambs without adding wall material across the openings. The tested dwelling still has an open southwest corner. [Alpha 60 QA](docs/alpha/ALPHA-60-QA.md) · [Rust usage](rust/README.md)

The published Windows binary on the [Releases page](https://github.com/mammle992/OpenPlanTrace/releases) is from an earlier alpha. Build the current source with the commands above.

## License

OpenPlanTrace and the authored synthetic test drawings use the [BSD 2-Clause License](LICENSE). Dependencies and embedded assets retain their own notices.
