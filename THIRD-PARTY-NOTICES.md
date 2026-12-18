# Third-Party Notices

OpenPlanTrace is licensed under the BSD 2-Clause License. See [LICENSE](LICENSE).

## Rust dependencies

The direct dependencies of the Rust executables are listed below. The Cargo lockfiles in `rust`, `rust/viewer` and `rust/model-eval` record transitive versions. Each crate carries its upstream license.

| Rust dependency | Locked version | License | Used by |
|---|---|---|---|
| lopdf | 0.47.0 | MIT | PDF input |
| serde, serde_json | 1.0.229, 1.0.154 | MIT or Apache-2.0 | JSON contracts |
| flate2 | 1.1.11 | MIT or Apache-2.0 | Gzip import and export |
| jsonschema | 0.61.1 | MIT | Published JSON Schema validation |
| axum, tokio, tokio-util | 0.8.9, 1.54.1, 0.7.20 | MIT | Local viewer HTTP server |
| sha2 | 0.11.1 | MIT or Apache-2.0 | Binary, source and output fingerprints |
| tract-onnx | 0.23.10 | MIT or Apache-2.0 | Optional ONNX model inference |
| image | 0.25.10 | MIT or Apache-2.0 | Optional PNG input for visual models |

The [raster runtime notices](rust/THIRD-PARTY-RASTER-NOTICES.md) cover Hayro, its decoders and embedded fonts. Include those notices when redistributing Windows builds. The legacy browser interface uses PDF.js 4.10.38 (Apache-2.0) for source previews.

The optional Rust visual model tools use user-supplied model weights. Check the terms for any weights, labels or data you provide. The small ONNX files in the test fixtures are for interface tests.

Older Windows packages and the frozen .NET implementation have their own [historical dependency notices](https://github.com/mammle992/OpenPlanTrace/blob/cc630c4333cac1683373861aedfeac73de3fbe54/THIRD-PARTY-NOTICES.md).
