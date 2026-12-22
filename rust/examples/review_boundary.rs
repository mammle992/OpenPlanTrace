//! Read-only, single-page example for openplantrace.integration.v1.
//!
//! Run from the checkout with an unused packet filename. This PDF is an
//! authored diagram. The illustrative scale of 10 is supplied independently
//! to both programs. Never read the expected scale from the packet itself.
//!
//! ```sh
//! openplantrace-rs scan samples/self-test/01-insulated-wall.pdf --scan-page 1 --units-to-mm 10 --integration-json demo.json
//! cargo run --locked --manifest-path rust/Cargo.toml --example review_boundary -- samples/self-test/01-insulated-wall.pdf demo.json 1 10
//! ```
//!
//! Omit the last 10 to see a refusal. The consumer replays the selected page
//! using default recognition options. It requires exact projection parity
//! with this build and either independent scale evidence or a known factor.
//! This deliberately small example refuses warnings and packets over 32 MiB.
//! No file is modified. Exit success means a proposal can be displayed for
//! manual review. This program cannot approve geometry or calculate heating.

use openplantrace_rs::{export, model, pipeline};
use serde_json::Value;
use std::path::Path;

#[cfg(not(test))]
#[path = "../src/cli/validate/unique.rs"]
mod unique;

// The whole page can lack a calibration while independently corroborated
// room measurements exist. These can veto a conflicting user override but
// can never authorize assigning that scale to the entire sheet.
pub fn check_room_scales(rooms: &Value, factor: f64) -> Result<(), String> {
    for row in rooms["rooms"]
        .as_array()
        .ok_or("room check unavailable")?
        .iter()
        .chain(rooms["sourceNetAreas"].as_array().into_iter().flatten())
    {
        if let Some(value) = row.get("millimetersPerDrawingUnit") {
            let k = value.as_f64().ok_or("invalid local scale")?;
            if !k.is_finite() || k <= 0. || (factor - k).abs() > 0.03 * factor.max(k) {
                return Err("expected scale conflicts with local room measurements".into());
            }
        }
    }
    Ok(())
}

// A closed walk may enclose a loose partition. This one-sided diagnostic
// never certifies a room, even if no interior midpoint was found.
fn check_branches(sheet: &Value, room: &Value, budget: &mut usize) -> Result<String, String> {
    let ring: Vec<model::Point> =
        serde_json::from_value(room["polygon"].clone()).map_err(|_| "invalid ring")?;
    let owners: std::collections::BTreeSet<&str> = room["wallIds"]
        .as_array()
        .ok_or("missing owners")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for body in sheet["physicalBarriers"]
        .as_array()
        .ok_or("missing barriers")?
    {
        let id = body["wallId"].as_str().ok_or("missing wall ID")?;
        for span in body["spans"].as_array().ok_or("missing spans")? {
            if *budget < ring.len() {
                return Ok("Review interior partitions manually. Check limit reached.\n".into());
            }
            *budget -= ring.len();
            if owners.contains(id) || !span["curve"].is_null() {
                continue;
            }
            let [a, b]: [model::Point; 2] =
                serde_json::from_value(serde_json::json!([span["start"], span["end"]]))
                    .map_err(|_| "invalid span")?;
            if model::inside((a + b) * 0.5, &ring) {
                return Ok(format!(
                    "Check interior barrier {id} before interpreting this outline.\n"
                ));
            }
        }
    }
    Ok(String::new())
}

pub fn review(
    pdf: &Path,
    packet: &Value,
    page: u32,
    known_mm_per_unit: Option<f64>,
) -> Result<String, String> {
    if packet["schemaVersion"] != export::integration::SCHEMA
        || packet["scanSchema"] != model::CURRENT_NATIVE_SCAN
        || packet["placementSchema"] != "openplantrace.rust.placement.v3"
        || packet["engineVersion"] != env!("CARGO_PKG_VERSION")
    {
        return Err("unsupported packet, scan, placement or engine version".into());
    }
    let [sheet] = packet["pages"]
        .as_array()
        .ok_or("missing pages")?
        .as_slice()
    else {
        return Err("export exactly one PDF page with --scan-page".into());
    };
    if page == 0
        || sheet["pageNumber"] != page
        || sheet["pageIndex"] != page - 1
        || sheet["frame"] != "CroppedRotatedPdfPoints"
        || sheet["origin"] != "TopLeft"
        || sheet["xAxis"] != "Right"
        || sheet["yAxis"] != "Down"
    {
        return Err("wrong page or coordinate frame".into());
    }
    if known_mm_per_unit
        .is_some_and(|k| !k.is_finite() || k <= 0. || !(k / 1000.).powi(2).is_normal())
    {
        return Err("expected factor must be finite and positive".into());
    }
    // Reopen the original. The scanner binds its hash to the bytes it
    // actually decoded. A matching hash alone cannot prove the page or cuts.
    let scan = pipeline::scan_file_with_profiles_on_page(
        pdf,
        &model::Options::default(),
        known_mm_per_unit,
        &[],
        &[],
        Some(page),
    )?;
    if scan.source_sha256.as_deref() != packet["sourceSha256"].as_str() {
        return Err("source bytes do not match".into());
    }
    let [native] = scan.pages.as_slice() else {
        return Err("expected one source page".into());
    };
    let factor = native
        .units_to_millimeters
        .ok_or("page calibration required")?;
    let square = (factor / 1000.).powi(2);
    let extent = native.width * native.height * square;
    if !extent.is_finite() || extent <= 0. || sheet["requiresCalibration"] != false {
        return Err("invalid or missing metric scale".into());
    }
    // Avoid trusting an override which disagrees with drawing dimensions.
    // This consumer has no UI to resolve any source warning safely.
    if !scan.warnings.is_empty() || !native.warnings.is_empty() {
        return Err("inspect scan warnings before proposing metric geometry".into());
    }
    export::validate(&scan)?;
    if packet != &export::integration::project(&scan)? {
        return Err("packet differs from verified source geometry or scan settings".into());
    }
    let hosts = &sheet["hostWalls"];
    let rooms = &sheet["roomReconstruction"];
    check_room_scales(rooms, factor)?;
    if known_mm_per_unit.is_some() {
        // The override changes the available dimension and area evidence.
        // Recheck without it and reject file changes between reads.
        let unscaled = pipeline::scan_file_with_profiles_on_page(
            pdf,
            &model::Options::default(),
            None,
            &[],
            &[],
            Some(page),
        )?;
        if unscaled.source_sha256 != scan.source_sha256 {
            return Err("source changed during scale check".into());
        }
        export::validate(&unscaled)?;
        let original = export::placement(&unscaled);
        check_room_scales(&original["pages"][0]["placementRoomReconstruction"], factor)?;
    }
    let rows = |value: &Value| value.as_array().map_or(0, Vec::len);
    // Report the canonical evidence in place. A host is an axis and cuts.
    // Only the actual barriers and material junctions carry wall geometry.
    let mut summary = format!(
        "Review only. No automatic placement. No heating area. No authority to cut walls.\n\
         {} / {} / {} / engine {}\nSource SHA-256 {}\n\
         PDF page {page}, cropped and rotated points, top left, +x right, +y down.\n\
         {factor} mm/point from {}. Calibration sources {:?}.\n\
         {} physical barriers, {} corner records, {} opening observations, {} proposed gaps.\n\
         Review {} unresolved openings, {} unassigned walls, {} uncertain boundaries.\n\
         {} room proposals, basis {}. Hole coverage unknown.\n",
        packet["schemaVersion"],
        packet["scanSchema"],
        packet["placementSchema"],
        packet["engineVersion"],
        packet["sourceSha256"],
        sheet["scaleSource"],
        native.calibration_source_ids,
        rows(&sheet["physicalBarriers"]),
        rows(&sheet["cornerJunctions"]),
        rows(&sheet["openings"]),
        rows(&hosts["attachments"]),
        rows(&hosts["unresolved"]),
        rows(&hosts["unresolvedWalls"]),
        rows(&rooms["uncertainBoundaries"]),
        rows(&rooms["rooms"]),
        rooms["basis"],
    );
    for barrier in sheet["physicalBarriers"]
        .as_array()
        .ok_or("missing physical spans")?
    {
        summary.push_str(&format!(
            "Barrier {} uses source IDs {}.\n",
            barrier["wallId"], barrier["sourceIds"]
        ));
    }
    for cut in hosts["attachments"].as_array().ok_or("missing cuts")? {
        summary.push_str(&format!(
            "Review existing {} gap {} on {} from {} to {}.\n",
            cut["kind"], cut["openingId"], cut["hostId"], cut["start"], cut["end"]
        ));
    }
    let mut work = 2_000_000;
    for room in rooms["rooms"].as_array().ok_or("room list unavailable")? {
        if room["requiresReview"] != true || room.get("holes").is_some() {
            return Err("unrecognized room contract".into());
        }
        let area = room["areaDrawingUnitsSquared"]
            .as_f64()
            .ok_or("missing axis area")?;
        let gross = area * square;
        if !gross.is_finite() || gross <= 0. {
            return Err("invalid room area".into());
        }
        summary.push_str(&format!(
            "{} axis {area} pt² ({gross:.6} m² at page scale), printed m² {}, source net m² {}, net reference {}, wall sources via {}.\n",
            room["id"],room["printedAreaSquareMeters"], room["netAreaSquareMeters"],
            room["netAreaId"],room["wallIds"]
        ));
        summary.push_str(&check_branches(sheet, room, &mut work)?);
    }
    for opening in sheet["openings"]
        .as_array()
        .ok_or("opening list unavailable")?
    {
        if opening["operation"] == "SwingUnresolved" {
            summary.push_str(&format!("Review swing direction for {}.\n", opening["id"]));
        }
    }
    for item in hosts["unresolved"]
        .as_array()
        .ok_or("missing host review")?
    {
        summary.push_str(&format!(
            "Review {} for {}.\n",
            item["openingId"], item["reason"]
        ));
    }
    for item in rooms["uncertainBoundaries"]
        .as_array()
        .ok_or("missing boundary review")?
    {
        summary.push_str(&format!("Review room boundary for {}.\n", item["reason"]));
    }
    Ok(summary)
}

#[cfg(not(test))]
fn main() -> Result<(), String> {
    use std::io::Read;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !(3..=4).contains(&args.len()) {
        return Err("expected SOURCE.pdf INTEGRATION.json PAGE [KNOWN_MM_PER_UNIT]".into());
    }
    let page = args[2]
        .to_string_lossy()
        .parse()
        .map_err(|_| "invalid page")?;
    let factor = args
        .get(3)
        .map(|s| s.to_string_lossy().parse())
        .transpose()
        .map_err(|_| "invalid scale")?;
    const LIMIT: u64 = 32 << 20;
    let mut file = std::fs::File::open(&args[1])
        .map_err(|e| e.to_string())?
        .take(LIMIT + 1);
    let unique::Unique(value) = serde_json::from_reader(&mut file).map_err(|e| e.to_string())?;
    if file.limit() == 0 {
        return Err("example supports packets up to 32 MiB".into());
    }
    print!("{}", review(Path::new(&args[0]), &value, page, factor)?);
    Ok(())
}
