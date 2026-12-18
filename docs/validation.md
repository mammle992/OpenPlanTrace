# Validation for 0.74.0-dev.9

18 December 2026 · Experimental Windows x64 build · Rust 1.99.1

**The improvement is concentrated in clean vector plans with paired wall strokes.** On 80 existing PDF controls, all placement exports were identical to the preceding development build. No claim about accuracy on arbitrary PDFs follows from these results.

## Paired-wall reconstruction

The 16 [roomgraph example drawings](https://github.com/aec-platform/roomgraph/blob/772f0954a33d7930c5a9c5e3a48335831cc06ba7/examples/make_fixtures.py) share a generator. We used them during development. We traced wall spans between the original cuts, compared thickness and endpoints, and checked polygon boundaries, room captions and the two sides of each door. The reference polygons follow wall axes.

| Check | OPT dev.8 | OPT dev.9 |
|---|---:|---:|
| Real spans detected | 133/133 | 133/133 |
| Real spans ready for placement | 1/133 | 133/133 |
| Unsupported ready spans | 1 | 0 |
| Openings matching the original jambs and type | 18/47 | 47/47 |
| Matching openings associated with placed walls | 0/47 | 47/47 |
| Verified placement room polygons | 0/37 | 37/37 |

The earlier scanner withheld 141 of 143 candidates. Of those, 132 matched actual wall spans. The other nine were details such as parking lines, fittings, benches and a scale bar. Another scale bar had been marked ready. The new result retains the original correct partition, recovers all 132 genuine misses and excludes all ten false candidates.

The roomgraph reference run also matched all 37 room polygons. OPT matched 24 interior doors, 17 doors to the outside and six glazing runs. Counts include two shutters as doors and two arms of a corner window as separate glazing runs. One bay window has two graph edges meeting a drawn partition at the window chord. No extra wall material crossed an opening.

All 16 plans had connected exterior axis cycles. This is a graph result. The scanner did not issue separate physical enclosure records for these plans. Eighteen single doors still have uncertain swing direction. Five rooms on two pages had enough dimension and printed-area evidence for metric wall-axis areas. The remaining rooms retain drawing units. These checks do not establish net floor area.

Rotating each drawing by 90°, 180° and 270° produced 48 further scans with equivalent spans, opening incidence, room polygons and captions. Rotations reuse the same source geometry.

## Additional synthetic controls

Twenty-five generated development drawings test scale, layers, erased faces, interruptions, shelving, dimension marks, page borders and unmarked shells. Some are variations of one plan. A wall match required the correct axis and thickness with at least 95% of its marked length covered.

| Check | OPT dev.8 | OPT dev.9 |
|---|---:|---:|
| Ready intervals | 3/195 | 175/195 |
| Verified junctions | 1/160 | 138/160 |
| Door matches | 33/36 | 35/36 |
| Window matches | 0/18 | 17/18 |
| False placements | 12 | 0 |

All 21 intentionally open gaps stayed clear. Two opposing shelf controls were added after an intermediate build accepted shelves as walls. Both now retain the ten structural spans and two rooms. The remaining 20 misses consist of ten shell spans without an opening reference, seven filled-body spans and three partially obscured or damaged spans.

## Existing PDF controls

One frozen page selection from each of 80 distinct PDFs was scanned again. The set comprised 26 vector, 39 mixed and 15 raster pages. The same source marks and page selectors were used across versions. Native scan and placement validation passed for all 80 new outputs and all 80 previous pairs. The exported SVG and JSON material agreed on 1,949 polygons and 509 opening records.

| Check | Both versions |
|---|---:|
| Pages with ready wall material | 73/80 |
| Ready wall sections | 1,810 |
| Wall marks detected with at least 80% coverage | 165/199 |
| Wall marks placed with at least 80% coverage | 101/199 |
| Clear areas without material | 101/101 |
| Marked door gaps clear | 99/99 |
| Door symbols recognized at marked positions | 19/99 |
| Marked window gaps clear | 105/106 |
| Window symbols recognized at marked positions | 18/106 |
| Placement room candidates | 68 |
| Closed exterior cycles | 11 |

One existing window mark overlaps a drawn pier. We retained it in the score. A gap can stay clear without the scanner identifying the opening. Earlier results on this set are saved dev.8 comparisons, unrelated to the alpha 50 Windows download. Drawings, annotations, screenshots and scan exports stay local.

## Repeatable checks

The public source passed 940 scanner tests with two development diagnostics ignored, ten viewer tests and 84 Python QA tests with the default build features. The five [self-test PDFs](../samples/self-test/README.md) passed deep checks on their scan, placement and material outputs. See the [build and test instructions](../rust/README.md). The repository contains a generated in-memory paired-wall regression test. Repeating the full PDF evaluation requires the local corpus.
