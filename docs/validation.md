# Validation for 0.76.0-dev.1

**Experimental Windows x64 preview.** OpenPlanTrace proposes geometry for review. A page with one ready wall counts as a nonempty scan. That measure says nothing about how much of the building was recovered.

## What you can reproduce

Follow the [Windows guide](../README.md), then open the [five synthetic PDFs](../samples/self-test/README.md). The first two should each show one ready wall. The remaining three remove support for a finish and should show zero ready walls. Each has a separate door symbol and no enclosed room.

We tested the local viewer with the practice drawings, opened and saved a scan, added an opening, used Undo, then restored the saved edits in a new viewer process. The original placement remained unchanged. A Windows test used a folder with spaces and a non-ASCII character and a PATH limited to Windows system directories. The test PC already had the Microsoft Visual C++ runtime installed.

The clean checkout passed 1,150 scanner tests, 19 viewer tests and 108 Python scoring tests. Two development diagnostics were skipped. The Rust tests used the default features. For the Rust and scoring suites, see [test commands](../rust/README.md#test-this-checkout). The [review example](../rust/INTEGRATION.md) demonstrates why an importer should verify scale separately. The [previous public report](https://github.com/mammle992/OpenPlanTrace/blob/16501c22ace2ee6993381cb1426195ad721ddced/docs/validation.md) covers version 0.74.

## Development drawings

We compared 0.76.0-dev.1 with an internal 0.75.1-dev.8 build on the same selected page of each of 81 distinct PDFs. The set contained 26 vector, 40 mixed and 15 raster inputs. Two additional checks used a mixed derivative and a drawing with erased finishes. Neither is part of the 81 totals. The clean source build reproduced all 415 reviewed 0.76 exports across these 83 inputs byte for byte and passed 332 deep validations. This confirms reproducibility of those outputs. It cannot establish whether every detected object is correct. Project drawings, annotations and per-file outputs stay private.

| Measure | 0.75.1-dev.8 | 0.76.0-dev.1 |
| --- | ---: | ---: |
| Pages with at least one ready wall | 80/81 | 80/81 |
| Ready wall spans | 2,095 | 2,103 |
| Door observations | 271 | 284 |
| Window observations | 292 | 298 |
| Openings with a confirmed single-axis wall attachment | 220 | 220 |
| Connected wall groups | 896 | 893 |
| Room candidates | 76 | 76 |
| Direct exterior rings | 7 | 7 |

All eight additional wall spans and 19 opening observations came from one two-floor drawing. The 19 proposed openings still lack confirmed wall attachments. Eight paired-jamb suggestions on another drawing remain review items. Every previous opening record was retained. All 582 sampled opening center strips remained clear. These narrow checks do not verify clearance across the full wall depth.

### Comparison with marks on the original 80 drawings

| Reference test | 0.75.1-dev.8 | 0.76.0-dev.1 |
| --- | ---: | ---: |
| Wall spans with at least 80% ready | 139/199 | 139/199 |
| Marked wall length covered | 70.92% | 70.92% |
| Matched door marks | 25/99 | 27/99 |
| Matched window marks | 23/106 | 25/106 |

One legacy window mark lies on the pier between two windows. We kept it in the denominator. The marked sections cover only part of each drawing. All 259 previous false placements and 20 supplemental control areas stayed clear in these checks. The drawings were used in development. Performance on unfamiliar projects remains unmeasured.

## Where to check carefully

- **Raster pages.** One real raster drawing still gave no ready walls. On a separate generated test of 120 views, ordinary raster wall matches improved from 16 to 34 of 88. Severely degraded pages remained difficult. The stricter recovery target failed because door and window matches stayed at 45/156 and 46/150.
- **Opening symbols.** Page paint can obscure a door swing or suppress a real window. Inspect the original jambs and the full wall thickness before accepting a cut. In a separate 62-case paint test, four variations missed a visible window.
- **Corrections.** On three drawings, unrelated edits preserved the 53 room candidates and 32 between-room door connections. Eight conflicting wall connections on one large drawing were withheld during reconstruction. Check each affected boundary.
- **Measurements.** Repeated or stacked dimension labels can conflict. Verify the scale against known dimensions and distinguish net floor area from area measured to wall axes.

Automatic placement remains disabled. A successful deep validation checks the evidence and exports for internal consistency.
