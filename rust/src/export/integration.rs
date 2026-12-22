//! Versioned review packet. The importer can propose walls using logical axes,
//! but only physical spans are material. Unknown drawing scale is never metric.
use super::{host_walls, placement};
use crate::model::Scan;
use serde_json::{Value, json};

pub const SCHEMA: &str = "openplantrace.integration.v1";
pub(super) fn valid_digest(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Project the native placement after native scan validation. Require the
/// digest captured from the input buffer, not a subsequent read of a path.
pub fn project(scan: &Scan) -> Result<Value, String> {
    project_placement(scan, placement(scan))
}

// Consume an internally derived projection. A caller cannot substitute a
// user-edited placement packet for validated native evidence.
fn project_placement(scan: &Scan, mut result: Value) -> Result<Value, String> {
    let hash = scan
        .source_sha256
        .as_deref()
        .filter(|s| valid_digest(s))
        .ok_or("integration export requires a scan with a source digest")?;
    let schema = result["schemaVersion"].take();
    let mut pages = Vec::new();
    for page in result["pages"]
        .as_array_mut()
        .ok_or("missing placement pages")?
    {
        let number = page["pageNumber"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("missing placement page")?;
        let source = scan
            .pages
            .get(pages.len())
            .filter(|p| p.page_number as u64 == number)
            .ok_or("placement does not match source page")?;
        let pdf = source.pdf_input.is_some();
        let revision = crate::model::native_scan_revision(&scan.schema_version).unwrap_or_default();
        let hosts = if revision >= 84 {
            host_walls::reconstruct_with_source(page, source, revision)
        } else {
            host_walls::reconstruct(page)
        };
        let mut packet = json!({
            "pageNumber":number, "pageIndex":number-1,
            "width":source.width, "height":source.height,
            "frame":if pdf {"CroppedRotatedPdfPoints"} else {"DrawingUnits"},
            "origin":"TopLeft", "xAxis":"Right", "yAxis":"Down",
            "unitsToMillimeters":source.units_to_millimeters,
            "scaleSource":source.scale_source,
            "requiresCalibration":source.units_to_millimeters.is_none(),
            "requiresReview":true, "readyForUnattendedPlacement":false
        });
        packet["hostWalls"] = hosts;
        packet["physicalBarriers"] = page["barriers"].take();
        packet["openings"] = page["openings"].take();
        packet["roomReconstruction"] = page["placementRoomReconstruction"].take();
        packet["wallGraph"] = page["wallGraph"].take();
        for key in [
            "cornerJunctions",
            "placementExteriorReconstruction",
            "exteriorConnections",
            "exteriorEnclosures",
            "objects",
            "objectGroups",
            "windowPanes",
            "materialTiles",
        ] {
            if let Some(value) = page.get_mut(key) {
                packet[key] = value.take();
            }
        }
        packet["warnings"] = json!(source.warnings);
        pages.push(packet);
    }
    let mut packet = json!({
        "schemaVersion":SCHEMA, "engineVersion":scan.engine_version,
        "sourceSha256":hash,"scanSchema":scan.schema_version,"placementSchema":schema,
        "requiresReview":true, "readyForUnattendedPlacement":false,
        "warnings":scan.warnings
    });
    packet["pages"] = Value::Array(pages);
    Ok(packet)
}

/// A single validated scan can serve several destinations. Derive the
/// expensive graph and rooms once and consume the JSON only on the final
/// integration export. No global cache or cross-request state.
pub struct Outputs<'a> {
    scan: &'a Scan,
    placement: Value,
    pub material: Option<super::material_view::MaterialView>,
}
impl<'a> Outputs<'a> {
    pub fn new(scan: &'a Scan, material: bool) -> Result<Self, String> {
        let (placement, view) = if material {
            let (p, v) = super::material_view::project_with_placement(scan)?;
            (p, Some(v))
        } else {
            (placement(scan), None)
        };
        Ok(Self {
            scan,
            placement,
            material: view,
        })
    }
    pub fn placement(&self) -> &Value {
        &self.placement
    }
    pub fn into_integration(self) -> Result<Value, String> {
        project_placement(self.scan, self.placement)
    }
}
