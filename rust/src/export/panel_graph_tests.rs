//! From native PDF primitives to the two logical graphs and physical exports.
//! Panels are independently capped, including those on the same axis.
use super::{connections, material_view, placement, structure, validate};
use crate::model::{Document, Options, Page, Point, Primitive, Scan, Shape};
use crate::placement::{connections::ConnectionKind, panel_layout};
use serde_json::json;

const GAUGE: f64 = 12.5;
const SEAM: f64 = 0.5;
const BREAK: f64 = 91.5;

fn sheet(turns: usize, closed: bool) -> Scan {
    sheet_with_scale(turns, closed, None)
}

fn sheet_with_scale(turns: usize, closed: bool, scale: Option<f64>) -> Scan {
    let rotate = |mut p: Point| {
        for _ in 0..turns {
            p = Point::new(800. - p.y, p.x);
        }
        p
    };
    let mut primitives = vec![];
    let mut add = |shape: Shape| {
        let kind = if matches!(shape, Shape::Text { .. }) {
            "text"
        } else {
            "path"
        };
        primitives.push(Primitive {
            id: format!("pdf:p1:{kind}:{}", primitives.len() + 1),
            layer: None,
            layer_category_override: None,
            stroke_width: matches!(shape, Shape::Line { .. }).then_some(0.15),
            shape,
        });
    };
    let opening = if closed { SEAM } else { BREAK };
    let bodies = [
        (false, 100., 100., 250.),
        (false, 100., 250.5, 400.),
        (false, 100., 400.5, 550.5),
        (false, 413.5, 100., 220.),
        (false, 413.5, 220. + opening, 430.),
        (false, 413.5, 430.5, 550.5),
        (true, 100., 113., 262.75),
        (true, 100., 263.25, 413.),
        (true, 538., 113., 262.75),
        (true, 538., 263.25, 413.),
    ];
    for (i, (vertical, c, a, b)) in bodies.into_iter().enumerate() {
        let xy = |u, v| {
            if vertical {
                Point::new(c + v, u)
            } else {
                Point::new(u, c + v)
            }
        };
        let pt = |u, v| rotate(xy(u, v));
        for (lo, hi) in [(0., 2.5), (4.6875, GAUGE)] {
            add(Shape::Polyline {
                points: vec![pt(a, lo), pt(b, lo), pt(b, hi), pt(a, hi)],
                closed: true,
                filled: true,
            });
        }
        for v in [0., 2.5, 4.6875, GAUGE / 2., GAUGE] {
            add(Shape::Line {
                start: pt(a, v),
                end: pt(b, v),
            });
        }
        for u in [a, b] {
            add(Shape::Line {
                start: pt(u, 0.),
                end: pt(u, GAUGE),
            });
        }
        let anchor = xy((a + b) / 2., GAUGE + 6.);
        for (value, dx, dy, height) in [
            (format!("PC-{}", i + 1), 0., 0., 6.),
            ("+0.00".to_owned(), 7., 4.5, 4.),
            ((1200 + i).to_string(), 0., 9., 4.),
            ("kg".to_owned(), 16., 9., 4.),
        ] {
            add(Shape::Text {
                at: rotate(anchor + Point::new(dx, dy)),
                value,
                height,
            });
        }
    }
    for (value, x, y, height) in [
        ("Precast panel layout", 250., 470., 12.),
        ("1:75", 258., 480., 8.),
        ("A-A", 650., 210., 12.),
        ("1:10", 658., 220., 8.),
    ] {
        add(Shape::Text {
            at: rotate(Point::new(x, y)),
            value: value.into(),
            height,
        });
    }
    let vectors = primitives
        .iter()
        .filter(|p| !matches!(p.shape, Shape::Text { .. }))
        .count();
    let page = Page {
        number: 1,
        width: 800.,
        height: 800.,
        units_to_mm: None,
        primitives,
        pdf_input: Some(
            serde_json::from_value(json!({
                "analysisRevision":1,"route":"vector","vectorPrimitiveCount":vectors,
                "sourceImageIds":[],"imageCoverage":0.,"renderWidth":0,"renderHeight":0,
                "threshold":0,"rasterSourceIds":[],"bands":[]
            }))
            .unwrap(),
        ),
        finish_history: None,
        placement_paint_ids: None,
        placement_polygon_paint_ids: None,
        placement_paint_remainders: vec![],
        white_nested_walls: vec![],
        exterior_white_stock: vec![],
        partition_batt_fragments: vec![],
        terminal_stock: vec![],
        local_stock: vec![],
        stepped_stock: vec![],
        capped_stock: vec![],
        recessed_stock: vec![],
        masked_junction_stock: vec![],
        masked_facade_ends: vec![],
        masked_facade_corners: vec![],
        pocket_stock: vec![],
        pocket_door_cuts: vec![],
        short_pocket_cuts: vec![],
        placement_contact_paint: vec![],
        material_tiles: vec![],
    };
    let doc = Document {
        pages: vec![page],
        warnings: vec![],
    };
    crate::pipeline::scan_document(doc, &Options::default(), scale, true).unwrap()
}

#[test]
fn mixed_scale_detail_captions_never_calibrate_panel_sheet() {
    let unknown = sheet(1, false);
    let forced = sheet_with_scale(1, false, Some(10.));
    validate(&unknown).unwrap();
    validate(&forced).unwrap();
    let p = &unknown.pages[0];
    let q = &forced.pages[0];
    assert_eq!(p.units_to_millimeters, None);
    assert_eq!(q.units_to_millimeters, Some(10.));
    assert_eq!(q.scale_source.as_deref(), Some("ExplicitOverride"));
    assert!(p.calibration_source_ids.is_empty() && q.calibration_source_ids.is_empty());
    assert!(
        q.warnings
            .iter()
            .any(|s| s.contains("printed scale evidence"))
    );
    assert_eq!(p.walls.len(), 10);
    assert_eq!(
        serde_json::to_value(&p.walls).unwrap(),
        serde_json::to_value(&q.walls).unwrap()
    );
}

#[test]
fn panel_seams_connect_both_graphs_but_never_add_physical_material_or_rooms() {
    for turns in 0..4 {
        for closed in [false, true] {
            let scan = sheet(turns, closed);
            validate(&scan).unwrap();
            let page = &scan.pages[0];
            let report = page.exterior_connections.as_ref().unwrap();
            assert_eq!(page.walls.len(), 10);
            assert_eq!((page.nodes.len(), page.edges.len()), (20, 10));
            assert!(page.nodes.iter().all(|n| n.wall_ids.len() == 1));
            assert_eq!(report.components.len(), 1);
            assert!(report.boundary_candidates.is_empty());
            // The overhanging ends of the through panels are measured caps.
            // Only the two cuts of the real break should need review.
            assert_eq!(report.uncertain_gaps.len(), if closed { 0 } else { 2 });
            for gap in &report.uncertain_gaps {
                assert!(!gap.connected);
                assert!((gap.distance.unwrap() - BREAK).abs() < 1e-8);
            }
            let (packet, view) = material_view::project_with_placement(&scan).unwrap();
            let data = &packet["pages"][0];
            assert_eq!(
                &connections(&scan)["pages"][0],
                &data["exteriorConnections"]
            );
            assert_eq!(
                &structure(&scan)["pages"][0]["exteriorConnections"],
                &data["exteriorConnections"]
            );
            assert!(data["placementExteriorReconstruction"].is_null());
            assert_eq!(data["exteriorEnclosures"], json!([]));
            assert_eq!(data["placementRoomReconstruction"]["rooms"], json!([]));
            assert_eq!(
                data["placementRoomReconstruction"]["uncertainBoundaries"],
                json!([])
            );
            assert_eq!(data["openings"], json!([]));
            let edges = data["wallGraph"]["edges"].as_array().unwrap();
            let vertices = data["wallGraph"]["nodes"].as_array().unwrap();
            // One connected component, optionally containing a single cycle.
            assert_eq!(edges.len() + usize::from(!closed), vertices.len());
            let joints: Vec<_> = edges
                .iter()
                .filter(|e| e["connectionKind"] == "PanelJoint")
                .collect();
            assert_eq!(joints.len(), if closed { 10 } else { 9 }, "turn {turns}");
            assert_eq!(
                report
                    .edges
                    .iter()
                    .filter(|e| e.kind == ConnectionKind::PanelJoint)
                    .count(),
                joints.len()
            );
            assert_eq!(
                edges
                    .iter()
                    .filter(|e| e["contributesWallMaterial"] == false)
                    .count(),
                joints.len()
            );
            let mut corners = 0;
            for edge in report
                .edges
                .iter()
                .filter(|e| e.kind == ConnectionKind::PanelJoint)
            {
                assert!(!edge.contributes_wall_material && !edge.adds_wall_material);
                assert!(edge.opening_ids.is_empty() && !edge.source_ids.is_empty());
                assert_eq!(edge.wall_ids.len(), 2);
                let mut matches = joints.iter().filter(|j| j["connectionId"] == edge.id);
                let row = matches.next().unwrap();
                assert!(matches.next().is_none());
                assert_eq!(row["materialWallIds"], json!(edge.wall_ids));
                assert_eq!(row["sourceIds"], json!(edge.source_ids));
                assert_eq!(row["contributesWallMaterial"], false);
                assert_eq!(row["wallIds"], json!([]));
                assert_eq!(row["openingIds"], json!([]));
                let at = |id: &str| report.nodes.iter().find(|n| n.id == id).unwrap().position;
                for (key, id) in [
                    ("startNodeId", &edge.start_node_id),
                    ("endNodeId", &edge.end_node_id),
                ] {
                    let node = vertices.iter().find(|n| n["id"] == row[key]).unwrap();
                    assert_eq!(node["position"], json!(at(id)));
                }
                let length = at(&edge.start_node_id).distance(at(&edge.end_node_id));
                if (length - SEAM).abs() > 1e-8 {
                    assert!((length - SEAM - GAUGE / 2.).abs() < 1e-8);
                    corners += 1;
                }
            }
            assert_eq!(corners, 4);
            let svg = super::connections_svg(page);
            assert_eq!(svg.matches("data-panel-joint=").count(), joints.len());
            let (_, rings) = svg.split_once(r#"<g id="panel-joints""#).unwrap();
            assert!(!rings.contains("data-node="));
            if turns == 0 {
                // Midpoint of a straight joint and split of a through-panel.
                assert!(rings.contains(r#"cx="250.25" cy="106.25""#));
                assert!(rings.contains(r#"cx="106.25" cy="106.25""#));
            }
            let parts = &view.pages[0].materials;
            assert_eq!(parts.len(), 10);
            assert!(
                parts
                    .iter()
                    .all(|m| m.kind == material_view::MaterialKind::SolidSpan)
            );
            assert_eq!(
                json!(parts),
                json!(material_view::project(&scan).unwrap().pages[0].materials)
            );
            let mut legacy = scan.clone();
            legacy.schema_version = "openplantrace.rust.scan.v72".into();
            legacy.pages[0].exterior_connections =
                Some(panel_layout::connections(page, 72).unwrap());
            validate(&legacy).unwrap();
            assert!(!super::connections_svg(&legacy.pages[0]).contains("panel-joints"));
            let old = placement(&legacy);
            assert_eq!(old["pages"][0]["barriers"], data["barriers"]);
            assert!(
                old["pages"][0]["wallGraph"]["edges"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|e| e["connectionKind"] != "PanelJoint")
            );
        }
    }
}

#[test]
fn panel_joint_proof_is_replayed_and_cannot_be_backported_or_relabelled_as_wall() {
    let scan = sheet(0, false);
    let saved = serde_json::to_vec(&scan).unwrap();
    let mut forged: Scan = serde_json::from_slice(&saved).unwrap();
    validate(&forged).unwrap();
    forged.schema_version = "openplantrace.rust.scan.v72".into();
    assert!(validate(&forged).is_err());
    // Even with unchanged support IDs, a different storey invalidates the
    // archived seam. The panel bodies themselves remain well-formed.
    let mut wrong_level = scan.clone();
    let Shape::Text { value, .. } = &mut wrong_level.pages[0]
        .primitives
        .iter_mut()
        .find(|p| matches!(&p.shape,Shape::Text{value,..} if value=="+0.00"))
        .unwrap()
        .shape
    else {
        unreachable!()
    };
    *value = "+1.00".into();
    assert!(validate(&wrong_level).is_err());
    for edit in 0..3 {
        let mut forged = scan.clone();
        let edge = forged.pages[0]
            .exterior_connections
            .as_mut()
            .unwrap()
            .edges
            .iter_mut()
            .find(|e| e.kind == ConnectionKind::PanelJoint)
            .unwrap();
        match edit {
            0 => edge.contributes_wall_material = true,
            1 => edge.source_ids.clear(),
            _ => edge.end_node_id = edge.start_node_id.clone(),
        }
        assert!(validate(&forged).is_err());
    }
}
