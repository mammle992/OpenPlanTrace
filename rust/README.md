# OpenPlanTrace Rust 0.12.70-alpha.60

Experimental floor-plan scanning for vector, raster and mixed PDF and ASCII DXF. Native scan schema **v55** keeps observed geometry, ready wall material and source-supported connections separate. Structure v2 and placement v3 remain derived projections.

```sh
cargo test --locked --manifest-path rust/Cargo.toml --features onnx
cargo run --release --locked --manifest-path rust/Cargo.toml --features onnx -- scan samples/self-test/01-insulated-wall.pdf --out scan-output
cargo run --release --locked --manifest-path rust/Cargo.toml -- validate scan-output/placement.json --deep
```

Rust 1.99.1 is the tested compiler. Coordinates remain in drawing units unless a supported scale or explicit units are available. Review proposed placements against the original drawing, including furniture, duplicate strips, actual door and window openings, and exterior gaps.

The optional local viewer can be started with:

```sh
cargo run --release --locked --manifest-path rust/viewer/Cargo.toml -- --root . --port 5077
```

Open the local address printed by the viewer. PDF preview in the browser can fetch PDF.js. The production scan path runs in Rust. The optional `onnx` feature builds advisory model commands. Trained model weights and client drawings are not part of the public tree.

Run the source-scoring unit checks with:

```sh
python -B -m unittest discover -s rust/qa -p "test_score*.py"
```

The [scoring CLI](qa/score_scans.py) compares native Rust export JSON from a paired replay against independently annotated source regions. The included tests use synthetic geometry. [Alpha 60 QA](../docs/alpha/ALPHA-60-QA.md)
