//! Faithful presentation of the placement export. This module selects no walls,
//! repairs no gaps and makes no new material decisions. Validate a source scan
//! before using this projection to review an imported archive.

use crate::{
    model::{ArcGeometry, OpeningKind, Point, Scan},
    placement::WallStatus,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fmt::Write};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialView {
    pub schema_version: &'static str,
    pub source_scan_schema_version: String,
    pub engine_version: String,
    pub warnings: Vec<String>,
    pub pages: Vec<MaterialPage>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialPage {
    pub page_number: u32,
    pub width: f64,
    pub height: f64,
    pub units_to_millimeters: Option<f64>,
    pub scale_source: Option<String>,
    pub ready_wall_count: usize,
    pub review_wall_count: usize,
    pub evidence_only_wall_count: usize,
    pub materials: Vec<MaterialPart>,
    pub openings: Vec<MaterialOpening>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialKind {
    SolidSpan,
    MaterialLayer,
    JunctionMaterial,
    CornerJunction,
}

impl MaterialKind {
    fn name(self) -> &'static str {
        match self {
            Self::SolidSpan => "solidSpan",
            Self::MaterialLayer => "materialLayer",
            Self::JunctionMaterial => "junctionMaterial",
            Self::CornerJunction => "cornerJunction",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialPart {
    pub id: String,
    pub kind: MaterialKind,
    pub wall_ids: Vec<String>,
    pub source_ids: Vec<String>,
    pub observed_wall_id: Option<String>,
    pub touching_wall_id: Option<String>,
    pub source_paint_id: Option<String>,
    pub geometry: MaterialGeometry,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MaterialGeometry {
    Polygon {
        points: Vec<Point>,
    },
    CircularStrip {
        start: Point,
        end: Point,
        curve: ArcGeometry,
        thickness: f64,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialOpening {
    pub id: String,
    pub kind: OpeningKind,
    pub start: Point,
    pub end: Point,
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub placement_host_wall_ids: Vec<String>,
    /// Measured placement cut from the placement packet. The opening record's
    /// start/end and source IDs remain separate and unchanged for inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_threshold: Option<MaterialThreshold>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialThreshold {
    pub start: Point,
    pub end: Point,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Packet {
    pages: Vec<PacketPage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PacketPage {
    page_number: u32,
    barriers: Vec<Barrier>,
    openings: Vec<MaterialOpening>,
    #[serde(default)]
    corner_junctions: Vec<Corner>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Barrier {
    wall_id: String,
    thickness: f64,
    requires_review: bool,
    spans: Vec<SourceSpan>,
    #[serde(default)]
    source_ids: Vec<String>,
    #[serde(default)]
    material_layers: Vec<SourcePolygon>,
    #[serde(default)]
    junction_material: Vec<SourcePolygon>,
}

#[derive(Deserialize)]
struct SourceSpan {
    start: Point,
    end: Point,
    curve: Option<ArcGeometry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourcePolygon {
    outline: Vec<Point>,
    #[serde(default)]
    source_ids: Vec<String>,
    observed_wall_id: Option<String>,
    touching_wall_id: Option<String>,
    source_paint_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Corner {
    id: String,
    wall_ids: Vec<String>,
    source_ids: Vec<String>,
    polygon: Vec<Point>,
    requires_review: bool,
    material_added: Option<bool>,
}

/// Build a display from the same version-aware placement packet used for JSON
/// exports. No display-derived field is fed back into scan or placement output.
pub fn project(scan: &Scan) -> Result<MaterialView, String> {
    let packet: Packet = serde_json::from_value(super::placement_projection(
        scan,
        super::placement::Projection::MaterialOnly,
    ))
    .map_err(|e| format!("invalid placement presentation: {e}"))?;
    project_packet(scan, packet)
}

#[cfg(test)]
mod projection_tests;

/// Return the canonical placement and its material view from one calculation.
/// Like `project`, callers must validate imported source scans first. The packet
/// is derived here, never accepted as an externally supplied readiness claim.
pub fn project_with_placement(scan: &Scan) -> Result<(serde_json::Value, MaterialView), String> {
    let placement = super::placement(scan);
    let packet = Packet::deserialize(&placement)
        .map_err(|e| format!("invalid placement presentation: {e}"))?;
    let view = project_packet(scan, packet)?;
    Ok((placement, view))
}

/// Display a separately replayed correction. It carries no scan readiness.
pub(crate) fn project_corrected(
    scan: &Scan,
    reviewed: &serde_json::Value,
) -> Result<MaterialView, String> {
    let packet =
        Packet::deserialize(reviewed).map_err(|e| format!("invalid reviewed geometry: {e}"))?;
    let mut view = project_packet(scan, packet)?;
    view.schema_version = "openplantrace.reviewed.material-view.v1";
    view.warnings
        .push("Manual review copy. Check scale, gaps and room boundaries before use.".into());
    for (i, p) in view.pages.iter_mut().enumerate() {
        let r = &reviewed["pages"][i];
        p.units_to_millimeters = r["unitsToMillimeters"].as_f64();
        p.scale_source = r["scaleSource"].as_str().map(String::from);
        p.ready_wall_count = r["barriers"].as_array().map_or(0, Vec::len);
    }
    Ok(view)
}

fn project_packet(scan: &Scan, packet: Packet) -> Result<MaterialView, String> {
    if packet.pages.len() != scan.pages.len() {
        return Err("placement presentation page inventory differs from scan".into());
    }
    let mut pages = Vec::with_capacity(packet.pages.len());
    for (source, packet) in scan.pages.iter().zip(packet.pages) {
        if source.page_number != packet.page_number
            || !source.width.is_finite()
            || !source.height.is_finite()
            || source.width <= 0.
            || source.height <= 0.
        {
            return Err("invalid placement presentation page coordinates".into());
        }
        let mut page = MaterialPage {
            page_number: source.page_number,
            width: source.width,
            height: source.height,
            units_to_millimeters: source.units_to_millimeters,
            scale_source: source.scale_source.clone(),
            ready_wall_count: 0,
            review_wall_count: 0,
            evidence_only_wall_count: 0,
            materials: Vec::new(),
            openings: packet.openings,
            warnings: source.warnings.clone(),
        };
        if let Some(decisions) = &source.placement_decisions {
            for decision in decisions {
                match decision.status {
                    WallStatus::Ready => page.ready_wall_count += 1,
                    WallStatus::Review => page.review_wall_count += 1,
                    WallStatus::EvidenceOnly => page.evidence_only_wall_count += 1,
                }
            }
        } else {
            page.review_wall_count = source.walls.len();
        }
        page.append(packet.barriers, packet.corner_junctions)?;
        pages.push(page);
    }
    Ok(MaterialView {
        schema_version: "openplantrace.rust.material-view.v1",
        source_scan_schema_version: scan.schema_version.clone(),
        engine_version: scan.engine_version.clone(),
        warnings: scan.warnings.clone(),
        pages,
    })
}

fn valid_polygon(points: &[Point]) -> bool {
    if points.len() < 3 || !points.iter().all(|p| p.finite()) {
        return false;
    }
    let origin = points[0];
    let area = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(&a, &b)| (a - origin).cross(b - origin))
        .sum::<f64>();
    area.is_finite() && area != 0.
}

impl MaterialPage {
    fn append(&mut self, barriers: Vec<Barrier>, corners: Vec<Corner>) -> Result<(), String> {
        let ready: HashSet<_> = barriers
            .iter()
            .filter(|b| !b.requires_review)
            .map(|b| b.wall_id.clone())
            .collect();
        for barrier in barriers.into_iter().filter(|b| !b.requires_review) {
            if !barrier.thickness.is_finite() || barrier.thickness < 0. {
                return Err("invalid material presentation thickness".into());
            }
            if barrier.thickness == 0. {
                self.warnings.push(format!(
                    "Wall {} has no measured thickness; no filled material is displayed for its axis.",
                    barrier.wall_id
                ));
            }
            for (index, span) in barrier.spans.iter().enumerate() {
                if !span.start.finite() || !span.end.finite() {
                    return Err("invalid material presentation span".into());
                }
                if barrier.thickness == 0. {
                    continue;
                }
                let geometry = if let Some(curve) = span.curve {
                    if !curve.center.finite()
                        || !curve.radius.is_finite()
                        || curve.radius <= 0.
                        || !curve.start_angle.is_finite()
                        || !curve.sweep.is_finite()
                        || curve.sweep == 0.
                        || curve.sweep.abs() > std::f64::consts::TAU + 1e-8
                    {
                        return Err("invalid circular material presentation".into());
                    }
                    MaterialGeometry::CircularStrip {
                        start: span.start,
                        end: span.end,
                        curve,
                        thickness: barrier.thickness,
                    }
                } else {
                    let along = span.end - span.start;
                    if along.norm() <= 0. || !along.norm().is_finite() {
                        return Err("empty material presentation span".into());
                    }
                    let axis = along.unit();
                    let normal = Point::new(-axis.y, axis.x) * (barrier.thickness * 0.5);
                    let points = vec![
                        span.start + normal,
                        span.end + normal,
                        span.end - normal,
                        span.start - normal,
                    ];
                    if !valid_polygon(&points) {
                        return Err("invalid material presentation footprint".into());
                    }
                    MaterialGeometry::Polygon { points }
                };
                self.materials.push(MaterialPart {
                    id: format!("{}:solid:{}", barrier.wall_id, index + 1),
                    kind: MaterialKind::SolidSpan,
                    wall_ids: vec![barrier.wall_id.clone()],
                    source_ids: barrier.source_ids.clone(),
                    observed_wall_id: None,
                    touching_wall_id: None,
                    source_paint_id: None,
                    geometry,
                });
            }
            for (kind, records) in [
                (MaterialKind::MaterialLayer, barrier.material_layers),
                (MaterialKind::JunctionMaterial, barrier.junction_material),
            ] {
                for (index, record) in records.into_iter().enumerate() {
                    if !valid_polygon(&record.outline) {
                        return Err("invalid supplemental material presentation polygon".into());
                    }
                    self.materials.push(MaterialPart {
                        id: format!("{}:{}:{}", barrier.wall_id, kind.name(), index + 1),
                        kind,
                        wall_ids: vec![barrier.wall_id.clone()],
                        source_ids: record.source_ids,
                        observed_wall_id: record.observed_wall_id,
                        touching_wall_id: record.touching_wall_id,
                        source_paint_id: record.source_paint_id,
                        geometry: MaterialGeometry::Polygon {
                            points: record.outline,
                        },
                    });
                }
            }
        }
        for corner in corners {
            if corner.requires_review
                || corner.material_added == Some(false)
                || corner.wall_ids.is_empty()
                || !corner.wall_ids.iter().all(|id| ready.contains(id))
            {
                continue;
            }
            if !valid_polygon(&corner.polygon) {
                return Err("invalid corner material presentation polygon".into());
            }
            self.materials.push(MaterialPart {
                id: corner.id,
                kind: MaterialKind::CornerJunction,
                wall_ids: corner.wall_ids,
                source_ids: corner.source_ids,
                observed_wall_id: None,
                touching_wall_id: None,
                source_paint_id: None,
                geometry: MaterialGeometry::Polygon {
                    points: corner.polygon,
                },
            });
        }
        if self.openings.iter().any(|o| {
            !o.start.finite()
                || !o.end.finite()
                || o.placement_threshold
                    .as_ref()
                    .is_some_and(|cut| !cut.start.finite() || !cut.end.finite())
        }) {
            return Err("invalid opening presentation coordinates".into());
        }
        Ok(())
    }

    /// Render the exact displayed placement parts. Opening lines annotate cuts
    /// and are never filled wall material. The background remains transparent.
    pub fn svg(&self, with_openings: bool) -> String {
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"Placement material, page {}\"><title>OpenPlanTrace placement material — page {}</title><desc>Blue polygons are exported ready wall material, including layers and junction patches. Green lines mark doors and orange lines mark windows. Opening lines add no wall material. Whole-drawing completeness and measurement scale require review.</desc><g id=\"placement-material\" fill=\"#235b84\" stroke=\"none\">",
            self.width, self.height, self.page_number, self.page_number
        );
        for part in &self.materials {
            let id = super::esc(&part.id);
            let wall_ids = super::esc(&part.wall_ids.join(", "));
            let title = format!("{} · {}", part.kind.name(), wall_ids);
            match &part.geometry {
                MaterialGeometry::Polygon { points } => {
                    let points = points
                        .iter()
                        .map(|p| format!("{},{}", p.x, p.y))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let _ = write!(
                        out,
                        "<polygon data-material-id=\"{id}\" data-material-kind=\"{}\" data-wall-ids=\"{wall_ids}\" points=\"{points}\"><title>{title}</title></polygon>",
                        part.kind.name()
                    );
                }
                MaterialGeometry::CircularStrip {
                    start,
                    end,
                    curve,
                    thickness,
                } => {
                    let middle = curve.at(0.5);
                    let flag = usize::from(curve.sweep > 0.);
                    let radius = curve.radius;
                    let _ = write!(
                        out,
                        "<path data-material-id=\"{id}\" data-material-kind=\"{}\" data-wall-ids=\"{wall_ids}\" fill=\"none\" stroke=\"#235b84\" stroke-width=\"{thickness}\" stroke-linecap=\"butt\" d=\"M {} {} A {radius} {radius} 0 0 {flag} {} {} A {radius} {radius} 0 0 {flag} {} {}\"><title>{title}</title></path>",
                        part.kind.name(),
                        start.x,
                        start.y,
                        middle.x,
                        middle.y,
                        end.x,
                        end.y
                    );
                }
            }
        }
        out.push_str("</g>");
        if with_openings {
            out.push_str("<g id=\"opening-annotations\" fill=\"none\" stroke-width=\"1.5\">");
            for opening in &self.openings {
                let (kind, color) = match opening.kind {
                    OpeningKind::Door => ("Door", "#00855a"),
                    OpeningKind::Window => ("Window", "#b35e00"),
                };
                let id = super::esc(&opening.id);
                let (start, end, basis) = opening
                    .placement_threshold
                    .as_ref()
                    .map_or((opening.start, opening.end, "openingRecord"), |cut| {
                        (cut.start, cut.end, "placementThreshold")
                    });
                let _ = write!(
                    out,
                    "<line data-opening-id=\"{id}\" data-opening-kind=\"{kind}\" data-geometry-basis=\"{basis}\" stroke=\"{color}\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"><title>{kind} · {id} · {basis} · no wall material</title></line>",
                    start.x, start.y, end.x, end.y
                );
            }
            out.push_str("</g>");
        }
        out.push_str("</svg>");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn p(x: f64, y: f64) -> Value {
        json!({ "x": x, "y": y })
    }

    fn fixture() -> MaterialPage {
        let barrier = json!({
            "wallId":"wall & <one>", "thickness":2., "requiresReview":false,
            "sourceIds":["body"],
            "spans":[
                {"start":p(1.,5.), "end":p(4.,5.), "curve":null},
                {"start":p(7.,5.), "end":p(10.,5.), "curve":null}
            ],
            "materialLayers":[{
                "observedWallId":"facing", "sourcePaintId":"fill", "sourceIds":["paint"],
                "outline":[p(1.,6.),p(4.,6.),p(4.,6.5),p(1.,6.5)]
            }],
            "junctionMaterial":[{
                "touchingWallId":"return", "sourceIds":["junction"],
                "outline":[p(9.,6.),p(10.,6.),p(10.,7.),p(9.,7.)]
            }]
        });
        let mut page = MaterialPage {
            page_number: 3,
            width: 12.,
            height: 10.,
            units_to_millimeters: None,
            scale_source: None,
            ready_wall_count: 1,
            review_wall_count: 0,
            evidence_only_wall_count: 0,
            materials: vec![],
            openings: vec![MaterialOpening {
                id: "opening & <gap>".into(),
                kind: OpeningKind::Door,
                start: Point::new(4., 5.),
                end: Point::new(7., 5.),
                source_ids: vec!["jamb".into()],
                placement_host_wall_ids: vec!["wall & <one>".into()],
                placement_threshold: None,
            }],
            warnings: vec![],
        };
        page.append(vec![serde_json::from_value(barrier).unwrap()], vec![])
            .unwrap();
        page
    }

    #[test]
    fn all_exported_material_parts_are_visible_with_distinct_provenance() {
        let page = fixture();
        assert_eq!(page.materials.len(), 4);
        assert_eq!(page.materials[2].kind, MaterialKind::MaterialLayer);
        assert_eq!(page.materials[2].source_paint_id.as_deref(), Some("fill"));
        assert_eq!(page.materials[2].source_ids, ["paint"]);
        assert_eq!(page.materials[3].kind, MaterialKind::JunctionMaterial);
        assert_eq!(
            page.materials[3].touching_wall_id.as_deref(),
            Some("return")
        );
        let image = page.svg(true);
        assert_eq!(image.matches("<polygon ").count(), 4);
        assert!(image.contains("data-material-kind=\"materialLayer\""));
        assert!(image.contains("data-material-kind=\"junctionMaterial\""));
        assert!(image.contains("points=\"1,6 4,6 4,6.5 1,6.5\""));
        assert!(!image.contains("<one>"));
        assert!(!image.contains("<gap>"));
        assert!(image.contains("wall &amp; &lt;one&gt;"));
    }

    #[test]
    fn opening_is_not_filled_and_annotation_toggle_does_not_change_material() {
        let page = fixture();
        for part in &page.materials {
            let MaterialGeometry::Polygon { points } = &part.geometry else {
                panic!("fixture has no curved material")
            };
            let low = points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
            let high = points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
            assert!(high <= 4. || low >= 7., "material entered the drawn gap");
        }
        let with = page.svg(true);
        let without = page.svg(false);
        assert_eq!(
            with.matches("<polygon ").count(),
            without.matches("<polygon ").count()
        );
        assert!(with.contains("data-opening-kind=\"Door\""));
        assert!(!without.contains("<line "));
        assert_eq!(with.split("</g>").next(), without.split("</g>").next());
    }

    #[test]
    fn physical_threshold_is_displayed_without_overwriting_recorded_opening() {
        let mut page = fixture();
        let material_before = page.svg(false);
        let opening: MaterialOpening = serde_json::from_value(json!({
            "id":"physical cut", "kind":"Door",
            "start":p(3.8, 5.), "end":p(7.2, 5.),
            "sourceIds":["observed-jamb"], "placementHostWallIds":["physical-owner"],
            "placementThreshold":{"start":p(4.,5.),"end":p(7.,5.)}
        }))
        .unwrap();
        page.openings = vec![opening];
        let record = serde_json::to_value(&page.openings[0]).unwrap();
        assert_eq!(record["start"], p(3.8, 5.));
        assert_eq!(record["end"], p(7.2, 5.));
        assert_eq!(record["sourceIds"], json!(["observed-jamb"]));
        assert_eq!(record["placementHostWallIds"], json!(["physical-owner"]));
        assert_eq!(record["placementThreshold"]["start"], p(4., 5.));
        let image = page.svg(true);
        assert!(image.contains("data-geometry-basis=\"placementThreshold\""));
        assert!(image.contains("x1=\"4\" y1=\"5\" x2=\"7\" y2=\"5\""));
        assert!(!image.contains("x1=\"3.8\""));
        assert_eq!(page.svg(false), material_before);
    }

    #[test]
    fn threshold_contacts_and_review_corners_add_no_material() {
        let mut page = fixture();
        let count = page.materials.len();
        let host: Barrier = serde_json::from_value(json!({
            "wallId":"wall & <one>", "thickness":2., "requiresReview":false,
            "spans":[]
        }))
        .unwrap();
        let corners: Vec<Corner> = serde_json::from_value(json!([
            {"id":"touch", "wallIds":["wall & <one>"], "sourceIds":[],
             "polygon":[], "requiresReview":false,"materialAdded":false},
            {"id":"uncertain", "wallIds":["wall & <one>"], "sourceIds":[],
             "polygon":[p(4.,4.),p(7.,4.),p(7.,6.),p(4.,6.)], "requiresReview":true},
            {"id":"material", "wallIds":["wall & <one>"], "sourceIds":["cap"],
             "polygon":[p(0.,4.),p(1.,4.),p(1.,6.),p(0.,6.)], "requiresReview":false}
        ]))
        .unwrap();
        page.append(vec![host], corners).unwrap();
        assert_eq!(page.materials.len(), count + 1);
        assert_eq!(
            page.materials.last().unwrap().kind,
            MaterialKind::CornerJunction
        );
        assert_eq!(page.materials.last().unwrap().source_ids, ["cap"]);
        assert!(!page.svg(false).contains("data-material-id=\"touch\""));
        assert!(!page.svg(false).contains("data-material-id=\"uncertain\""));
    }

    #[test]
    fn unknown_thickness_remains_unfilled_and_reports_the_limitation() {
        let mut page = fixture();
        let count = page.materials.len();
        let zero = serde_json::from_value(json!({
            "wallId":"unknown", "thickness":0., "requiresReview":false,
            "spans":[{"start":p(4.,5.),"end":p(7.,5.),"curve":null}]
        }))
        .unwrap();
        page.append(vec![zero], vec![]).unwrap();
        assert_eq!(page.materials.len(), count);
        assert!(
            page.warnings
                .iter()
                .any(|w| w.contains("no measured thickness"))
        );
    }

    #[test]
    fn malformed_extra_material_is_an_error_instead_of_disappearing() {
        let mut page = fixture();
        let malformed = serde_json::from_value(json!({
            "wallId":"invalid", "thickness":2., "requiresReview":false, "spans":[],
            "materialLayers":[{"outline":[p(1.,1.),p(2.,2.)]}]
        }))
        .unwrap();
        assert!(page.append(vec![malformed], vec![]).is_err());
    }

    #[test]
    fn projecting_a_public_source_preserves_native_and_placement_geometry() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../samples/golden/semantic-smoke.dxf");
        let scan =
            crate::pipeline::scan_file(&source, &crate::model::Options::default(), None).unwrap();
        super::super::validate(&scan).unwrap();
        let native_before = serde_json::to_vec(&scan).unwrap();
        let placement_before = super::super::placement(&scan);
        let view = project(&scan).unwrap();
        let (shared_placement, shared_view) = project_with_placement(&scan).unwrap();
        assert_eq!(shared_placement, placement_before);
        assert_eq!(
            serde_json::to_vec(&shared_view).unwrap(),
            serde_json::to_vec(&view).unwrap()
        );
        for (separate, shared) in view.pages.iter().zip(&shared_view.pages) {
            assert_eq!(separate.svg(true), shared.svg(true));
        }
        assert_eq!(view.pages.len(), scan.pages.len());
        assert_eq!(view.engine_version, scan.engine_version);
        assert_eq!(view.source_scan_schema_version, scan.schema_version);
        for (page, exported) in view
            .pages
            .iter()
            .zip(placement_before["pages"].as_array().unwrap())
        {
            assert_eq!(
                page.ready_wall_count,
                exported["barriers"].as_array().unwrap().len()
            );
            assert_eq!(
                page.openings.len(),
                exported["openings"].as_array().unwrap().len()
            );
        }
        assert_eq!(serde_json::to_vec(&scan).unwrap(), native_before);
        assert_eq!(super::super::placement(&scan), placement_before);
    }
}
