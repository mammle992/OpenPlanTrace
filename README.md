<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/opt-header-dark.svg">
  <img src="docs/brand/opt-header.svg" alt="OPT" width="100%">
</picture>

# OpenPlanTrace

OpenPlanTrace reads PDF floor plans and ASCII DXF files and turns them into proposed geometry for review. The Rust scanner works locally. It detects walls, doorways and windows, then uses supported connections to propose room outlines.

**Experimental · 0.74.0-dev.9**

Check every proposed placement against the drawing. Incomplete walls, furniture, symbols and uncertain scale can change a room boundary. The [Windows downloads](https://github.com/mammle992/OpenPlanTrace/releases) are older alphas. Build this checkout to try the latest scanner.

## Try the viewer

Install [Rust and Cargo](https://www.rust-lang.org/tools/install) 1.99 or newer. From the repository root, run

```sh
cargo run --release --locked --manifest-path rust/viewer/Cargo.toml -- --root . --port 5077
```

Open [127.0.0.1:5077](http://127.0.0.1:5077) on the same computer. Select a PDF or DXF, run the scan and compare the proposed wall material with the original. Review the room outlines and download the native scan, placement JSON or vector SVG. Starting another review replaces the current one in memory.

To try a small example first, use [01-insulated-wall.pdf](samples/self-test/01-insulated-wall.pdf). Expect one placed wall segment and a separate door symbol. It is a detail drawing, so it has no room to close. [All five sample drawings and expected results](samples/self-test/README.md)

## Scan from the terminal

Use a new output directory for each run. These commands build the CLI, scan the sample and check the saved placement against its source evidence.

```sh
cargo run --release --locked --manifest-path rust/Cargo.toml -- scan samples/self-test/01-insulated-wall.pdf --out first-scan
cargo run --release --locked --manifest-path rust/Cargo.toml -- validate first-scan/placement.json --deep
```

| File | What to use it for |
|---|---|
| `scan.json` | Source evidence, drawing scale and decisions on which walls to place or withhold |
| `placement.json` | Physical wall spans, openings, the wall graph and proposed rooms |
| `connections.svg` | Inspection of connected ends and gaps at any zoom |

## What changed

On vector sheets drawn with consistent double lines, OPT can use wall faces, jambs and opening symbols together. A doorway can form part of a room boundary while remaining physically open. Repeated shelf divisions and isolated drawing marks need independent structural support. Raster and mixed pages retain their existing scan paths.

On 16 generated plans, the latest scanner recovered 132 previously withheld real wall spans and reconstructed all 37 reference room shapes. On 80 existing PDF controls the placement output was unchanged. These sets cover specific drawing styles. [Results, limits and test method](docs/validation.md)

[CLI and contributor guide](rust/README.md) · [Earlier versions](docs/history.md) · [BSD 2-Clause license](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
