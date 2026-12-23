# Reviewing a drawing with another application

OpenPlanTrace 0.76 can export a local review packet. The scanner does not write to a design project. An importer must offer a preview, scale confirmation and a way to reject or edit suggestions before applying them.

## Try the read-only example

From the checkout, choose a fresh output name. Only the synthetic example below uses an independently supplied factor of 10 mm per drawing unit.

```powershell
cargo run --release --locked --manifest-path rust/Cargo.toml --bin openplantrace-rs -- scan samples/self-test/01-insulated-wall.pdf --scan-page 1 --units-to-mm 10 --integration-json demo.json
cargo run --release --locked --manifest-path rust/Cargo.toml --example review_boundary -- samples/self-test/01-insulated-wall.pdf demo.json 1 10
cargo run --release --locked --manifest-path rust/Cargo.toml --example review_boundary -- samples/self-test/01-insulated-wall.pdf demo.json 1
```

The second command shows a review proposal. The last command should refuse it because the independently known factor was omitted. [The example](examples/review_boundary.rs) replays the selected page with default recognition and checks the original bytes and complete projection. It checks scale contradictions including corroborated room evidence. Unsupported configurations can therefore be refused. Use an independently measured factor, never one copied from an untrusted packet.

Keep printed area, axis measurement, traced net floor and any subsequent design area distinct. Interior barriers, uncertain boundaries and missing hole evidence require inspection. No command here writes to another product, accepts a placement or derives a heated region. Separate triage records are outside the integration packet.

## Generate and verify a packet

In the local viewer, open a PDF or DXF. Choose **Download host walls for review** and **Download native scan**. The viewer also offers the export when you reopen a saved scan with a source digest. If you supply a PDF alongside a saved scan with a digest, it must match the original file.

For the command line, run these commands in a directory with unused output names. The first command selects page 2 of a PDF. Omit `--scan-page 2` to scan all pages.

```sh
openplantrace-rs scan plan.pdf --scan-page 2 --json scan.json --placement placement.json --integration-json review.json --compact-json
openplantrace-rs validate review.json --deep --source-scan scan.json
```

Keep the native scan with the packet. Validation checks the scan and compares the complete packet with a fresh projection. Compare `sourceSha256` with the original file bytes independently before matching a packet to a drawing. The digest identifies the input. It does not authenticate the sender. A rescan is required for archives that lack a source digest.

## Read the page in its own frame

1. Require `schemaVersion` equal to `openplantrace.integration.v1`. The producer also records `engineVersion`, `scanSchema` and `placementSchema`. Version 0.76.0-dev.3 emits native v86 and placement v3. Older scans retain their original revision when reopened. Reject unsupported schemas. Surface warnings from both the document and the selected page.
2. Select the original page via one-based `pageNumber` or zero-based `pageIndex`. Array position is unreliable on selected-page scans. Treat IDs as local to a scan and page. Rescans with other settings or engine versions can change them.
3. PDF coordinates in `CroppedRotatedPdfPoints` follow the displayed crop with rotation already applied. DXF coordinates in `DrawingUnits` follow the scanner's normalized drawing canvas. The origin is top left with X to the right and Y down. Use `width` and `height` for the preview. Do not apply PDF rotation again.
4. Confirm a known dimension. Missing `unitsToMillimeters` means `requiresCalibration` is true. A paper point is not a real-world millimeter. For a known distance in millimeters divided by its length in this frame, pass the resulting factor as `--units-to-mm` when scanning. Check `scaleSource` even for inferred scales. For a bottom-left metric frame, map each point to `(x * factor, (height - y) * factor)` and account for the reflection when interpreting winding and swing sides.

In native v86, the wall decision reason `source_bounded_coincident_core` identifies a single physical wall supported by a visible body and two independently drawn faces. Count the ready span once. Its supporting lines can still appear among review candidates.

## Review paired jambs

Check `hostWalls.attachments` for openings that resolve on a single host axis. From v84, a second collection, `hostWalls.pairedJambAttachments`, can associate two measured wall ends of different thicknesses with a door or window. Each record names both jambs and the threshold connection. Keep both wall axes. Do not bridge the opening with material.

A paired opening still appears in `hostWalls.unresolved` with `pairedAttachmentId` and reason `paired_jambs_no_single_axis`. Match by `openingId` and count it once. If a consumer needs a single host, keep the pair in review. When neither kind of attachment is available, inspect the source.

From v85, the optional `hostWalls.reviewJambLinks` array suggests where to look when an observed door or window has no placement hosts. Match `openingId` to the existing unresolved opening. Each suggestion gives the original `start`, `end`, `width` and two `jambs` in that order. Each jamb identifies its material node, wall and host. Its measured `tip` may differ slightly from the observation. The shared depth across the wall faces is `commonDepth`.

Draw these suggestions as review hints only. Every suggestion has `requiresReview: true` and `contributesWallMaterial: false`. It adds no threshold, cut, room boundary or extra opening. When the field is absent, leave the unresolved observations available for inspection.

The viewer's corrected JSON has schema `openplantrace.reviewed.v1`. It is a separate review record. Corrections do not update this integration packet. Never treat an original attachment as proof for edited material.

## Keep the openings open

- Use `physicalBarriers` and their material outlines, layers and spans for solid geometry. Respect `cornerJunctions[].materialAdded`. Logical graph edges and panel joints never authorize filling a physical gap.
- A record in `hostWalls.hosts` describes a straight axis with its own ordered `spans`, `joins` and `cuts`. A span identifies its source wall. One host may carry several cuts. A host with `addsWallMaterial: false` must never be drawn as an additional solid wall.
- `hostWalls.attachments` indexes the same cuts by opening and host. Count each cut once. Its `start`, `end` and `width` describe the measured wall opening. `centerFraction` measures its midpoint along the host from start to end. Preserve opening kind, operation and source IDs. When `reversedFromThreshold` is true, the host runs opposite the placement threshold or original opening direction. Reverse any direction-relative side assignment exactly once. A swing arc or classifier box cannot supply the wall cut.
- The original `openings` remain available, including observations with unresolved hosts. Review `hostWalls.unresolved` and `unresolvedWalls` with their reasons. An offset, thickness change, unsupported jamb, competing threshold or intervening material can prevent attachment. A nearby wall ID alone is insufficient.
- A window against a perpendicular return can have a verified threshold and two placement hosts while remaining unresolved in the straight host list. Follow `LayerTurn` edges in the placement graph to inspect the return. Never extend the straight wall through the window to resolve the discrepancy.
- Review `wallGraph`, `roomReconstruction` and exterior results separately. In placement v3, `exteriorConnections` can describe an earlier pass, before recovery adds wall sections. Consult `barriers` for the final material and `wallGraph` for its recorded connections. Two wall faces can touch without a graph link. A graph connection may span air. Room axes, net floor outlines and printed area captions have different meanings. A component count does not establish room completeness.

Both document and page require review. `readyForUnattendedPlacement` is false even after successful validation. A valid export can contain no ready walls or no attachable openings. Keep the source visible and require an explicit decision before using the geometry.
