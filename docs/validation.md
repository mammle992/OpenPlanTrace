# Validation for 0.76.0-dev.3

**Experimental Windows x64 preview.** OpenPlanTrace proposes geometry for review. A page with one ready wall counts as a nonempty scan. That measure says nothing about how much of the building was recovered.

## What changed in dev.3

The scanner now recognizes some walls drawn as paired triangles in a PDF spot colour. It also checks the visibility of dark wall cores behind text, requires a surviving jamb at a tiled T-junction and follows a solid raster partition when intersecting walls interrupt one of its edges. The built-in practice drawing now shows **12 ready spans and two windows**. Check the new pier between the two frames.

We ran dev.2 and dev.3 on the same selected page from each of 81 distinct PDFs. We also ran a mixed derivative and a negative control separately. The comparison covered 415 exports and 332 deep validation checks. All 38 additional wall spans were checked against their source drawings. The earlier placements were retained. The other 77 PDFs and both companion inputs matched after normalizing the engine version and native schema fields.

| Test | dev.2 | dev.3 |
| --- | ---: | ---: |
| Pages with at least one ready span | 80/81 | 81/81 |
| Ready wall spans | 2,103 | 2,141 |
| Marked wall length detected before placement | 88.56% | 92.13% |
| Marked wall length ready for placement | 70.92% | 76.44% |
| Wall marks at least 80% covered | 139/199 | 147/199 |
| Marked doors matched | 27/99 (27.27%) | 27/99 (27.27%) |
| Marked windows matched | 25/106 (23.58%) | 25/106 (23.58%) |
| Mixed pages, marked length ready | 60.81% | 70.76% |
| Vector pages, marked length ready | 87.87% | 87.87% |
| Raster pages, marked length ready | 55.42% | 55.42% |
| Separate groups in the wall graph | 893 | 926 |
| Unconnected ends | 2,090 | 2,162 |
| Room candidates / direct exterior rings | 76 / 7 | 76 / 7 |

The fixed score weights 199 reference lines on 60 plans by length in PDF points. A ready wall can match within five degrees and half its thickness plus 1.5 points. Nine marks improved and none declined. All gains came from four mixed drawings. Excluding the largest contributor, coverage rose from 71.92% to 75.58%. These drawings guided development. Performance on unseen projects remains unmeasured.

**Where to review the results.** The previously empty page now has 21 spans, but six full-edge contacts are still missing graph links. An earlier exterior analysis can still report no eligible material even though the final placement contains recovered walls. Use the final barriers and graph together. A short raster branch overshoots the printed edge by about 1.5 source pixels. One perpendicular crossing adds overlapping material at the joint. We found no new parallel duplicates.

The four improved pages have no classified openings. Across the complete set, 284 door and 298 window observations were retained. All 582 detected opening centre strips (up to 0.5 PDF points wide) stayed clear, with no new obstructions at the reference marks. These narrow checks cannot confirm clearance through the full wall thickness. The match rates above measure how many marked doors and windows the scanner found. The checks do not establish what fraction of all detections were correct. A previously flagged window reference over a pier and one clear mark clipped by 0.49 points remain unresolved. All 259 historical false-wall checks and 20 additional guards stayed clear.

The Windows x64 comparison ran once per selected page with alternating build order and two workers. Mean time including startup and exports went from 0.635 to 0.632 seconds. Median time went from 0.401 to 0.426 seconds. Concurrent local work adds timing noise. This run does not establish a speedup.

The Windows build passed 1,177 scanner tests, 26 viewer tests and 108 scoring tests. Two optional development diagnostics were skipped. We compared 114 downloads with the original files and CLI exports through the local viewer server. That check included archived scans and fresh uploads. The viewer also restored older practice edits and notes and rejected mismatched PDFs. We have not verified installation on a fresh computer.

## Earlier results for dev.2

The [integration export](../rust/INTEGRATION.md) can now suggest which two wall ends support an observed opening. On four development drawings, nine doors and four windows gained review links. All 13 matched the original drawings. Each full opening was clear of placed material across the wall depth. Seven suggestions came from the same two-floor drawing. These suggestions leave the openings unresolved until a reviewer checks them. The 220 existing single-axis cuts and eight previous paired attachments were unchanged.

We replayed the same page of 81 PDFs plus two companion cases against dev.1. All 166 placement JSON and material SVG files were byte-identical. Of the other 249 exports, 245 differed only in version fields and four also contained the new review links. All 332 deep validations passed. The wall, opening and room counts below still apply. Existing marks include a window reference over a pier and a clear region that clips a printed stroke by 0.49 PDF points. Neither changed.

Fresh scans can also retain a visible window when a small paint mark interrupts an adjacent wall section. The affected section stays out of placement. The synthetic paint checks improved from 58/62 to 62/62. In a separate set of 135 synthetic variants, placement remained byte-identical. We still miss some windows around erased corners. These are development tests. Accuracy on new projects remains unmeasured.

### Reproducing the dev.2 checks

Follow the [Windows guide](../README.md), then open the [five synthetic PDFs](../samples/self-test/README.md). The first two should each show one ready wall. The remaining three remove support for a finish and should show zero ready walls. Each has a separate door symbol and no enclosed room.

In the browser, we opened the practice drawing, added a door near a corner and used Undo. A separate automated check saved and restored the scan, correction and notes in a new viewer process. The original placement remained unchanged. The Windows test used a folder with spaces and a non-ASCII character and a PATH limited to Windows system directories. The test PC already had the Microsoft Visual C++ runtime installed. Startup on a clean second PC remains unverified.

The first test build lost a corner when a new opening left a short piece of wall next to it. The corrected build passed 28 corner scenarios, including nine where the edit should remove the corner. It also retained all 64 supported corners across 14 synthetic layouts with different scales and rotations. Nine of the 28 scenarios still had a manual opening without a confirmed graph link. Check room boundaries after an edit, particularly where a doorway meets a corner or another opening.

The dev.2 checkout passed 1,161 scanner tests, 25 viewer tests and 108 Python scoring tests. Two development diagnostics were skipped. The Rust tests used the default features. For the Rust and scoring suites, see [test commands](../rust/README.md#test-this-checkout). The [review example](../rust/INTEGRATION.md) demonstrates why an importer should verify scale separately. The [previous public report](https://github.com/mammle992/OpenPlanTrace/blob/16501c22ace2ee6993381cb1426195ad721ddced/docs/validation.md) covers version 0.74.

## Earlier comparison on the same development drawings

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

- **Mixed and raster pages.** Through dev.2 the remaining empty drawing used the mixed route. In dev.3 all 81 selected pages produced a ready wall using their respective scan routes. On an earlier generated test of 120 views, ordinary raster wall matches improved from 16 to 34 of 88. Severely degraded pages remained difficult. The stricter recovery target failed because door and window matches stayed at 45/156 and 46/150.
- **Opening symbols.** Page paint can obscure a door swing or suppress a real window. Inspect the original jambs and the full wall thickness before accepting a cut. A new scan can change an opening's ID, so reopen the original saved scan when restoring corrections.
- **Corrections.** On three drawings, unrelated edits preserved the 53 room candidates and 32 between-room door connections. Eight conflicting wall connections on one large drawing were withheld during reconstruction. Check each affected boundary.
- **Measurements.** Repeated or stacked dimension labels can conflict. Verify the scale against known dimensions and distinguish net floor area from area measured to wall axes.

Automatic placement remains disabled. A successful deep validation checks the evidence and exports for internal consistency.
