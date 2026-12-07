# Alpha 60 exterior connections

OpenPlanTrace Rust 0.12.70-alpha.60 compares with alpha 59 in five paired runs on four development inputs. Independent review completed 40 scans and 140 deep export checks. Eight source-aligned views were compared in each round. The Rust test selection passed 320 tests, with two ignored. The viewer compiled against the new native scan schema v55.

| Source check | Alpha 59 | Alpha 60 |
| --- | ---: | ---: |
| Supported length along the dwelling exterior | 81.9% | 93.7% |
| Matched dwelling and garage thresholds | 8/13 | 11/13 |
| Ready wall barriers on the development sheet | 24 | 26 |
| Marked openings free of wall material | 20/20 | 20/20 |
| Marked furniture and clear areas kept clear | 14/14 | 14/14 |
| Verified dwelling cycles | 0 | 0 |
| Verified detached garage cycles | 1 | 1 |

Two exposed fragments of an insulated exterior pier are now ready. The entry door and two neighboring windows connect at the source-supported rough jamb stations. These connections carry no wall material. Two southwest windows and their shared return still interrupt the dwelling exterior.

Both variants of the medium control, one native vector and one mixed PDF, preserved their 54 ready barriers, 11 doors, 8 windows and one verified closed exterior. Placement and connection geometry also matched on the large A0 control, whose 57 marked cuts remained clear. The local source-scoring gate flagged no regressions in the marked regions.

Median process wall time on the improved dwelling was 1.62 seconds in alpha 59 and 1.80 seconds in alpha 60. The unchanged medium examples took 0.67–0.74 seconds in alpha 60. The unchanged A0 control took 4.69 seconds, up from 4.33 seconds. These are five-run measurements on one Windows machine.

The coverage percentages are based on annotated development regions. They do not measure general wall recall. No client drawings, screenshots, scan exports or reserved inputs are included.
