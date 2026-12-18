use super::*;
use crate::{
    input::raster::RasterHatch,
    model::{BodyEvidence, FurnitureFootprint, Object, Opening, OpeningEvidence, OpeningKind},
    semantics::PageSemantics,
};
use serde_json::json;

fn fixture() -> (PageScan, Vec<WallDecision>) {
    let mut page: PageScan = serde_json::from_value(json!({
        "pageNumber":1,"width":300.,"height":300.,"calibrationSourceIds":[],
        "primitives":[],"walls":[],"openings":[],"nodes":[],"edges":[],"rooms":[],
        "objects":[],"objectGroups":[],"roomConnections":[],"drawingFeatures":[],
        "roomAnnotations":[],"semantics":PageSemantics::default(),"warnings":[],
        "pdfInput":{"analysisRevision":2,"route":"mixed","vectorPrimitiveCount":1,
            "sourceImageIds":["img"],"imageCoverage":1., "renderWidth":600,"renderHeight":600,
            "threshold":140,"rasterSourceIds":[],"bands":[]},
        "placementPaintIds":["cover"]
    }))
    .unwrap();
    let input = page.pdf_input.as_mut().unwrap();
    let p = Point::new;
    let primitive = |id: &str, shape| Primitive {
        id: id.into(),
        layer: None,
        stroke_width: None,
        layer_category_override: None,
        shape,
    };
    let mut line = |id: &str, start, end| {
        page.primitives
            .push(primitive(id, Shape::Line { start, end }));
        input.raster_source_ids.push(id.into());
    };
    line("common", p(45., 0.), p(45., 160.));
    line("outer", p(48., 214.), p(100., 214.));
    line("inner", p(57., 206.), p(100., 206.));
    line("end", p(45., 209.), p(45., 216.));
    let mut decisions = vec![];
    // The third observation has only its last 3 points unclaimed.
    for (i, (lo, hi)) in [
        (10., 30.),
        (70., 90.),
        (74., 93.),
        (130., 150.),
        (57., 100.),
    ]
    .into_iter()
    .enumerate()
    {
        let turn = i == 4;
        let (start, end, thickness, sources) = if turn {
            (
                p(lo, 210.),
                p(hi, 210.),
                8.,
                ["inner".into(), "outer".into()],
            )
        } else {
            let id = format!("opposite-{i}");
            line(&id, p(55., lo), p(55., hi));
            (p(50., lo), p(50., hi), 10., ["common".into(), id])
        };
        input.bands.push(RasterBand {
            start,
            end,
            thickness,
            face_source_ids: sources.clone(),
            width_pixels: 2. * thickness,
            boundary_coverage: [1.; 2],
            dark_fraction: 0.3,
            mean_luma: 145.,
            hatch: Some(RasterHatch {
                crossing_count: 12,
                mean_pitch_pixels: 4.,
                pitch_cv: 0.1,
                diagonal_support: 0.8,
                stationary_correlation: -0.7,
                contrast: 120.,
                longitudinal_coverage: 0.95,
                face_ink_half_widths_pixels: [0.5; 2],
            }),
        });
        let wall_id = format!("pixel-band:1:{}", i + 1);
        page.walls.push(Wall {
            id: wall_id.clone(),
            page: 1,
            start: if i == 2 { p(50., 90.) } else { start },
            end,
            thickness,
            curve: None,
            body: BodyEvidence::ParallelFaces,
            source_ids: sources.to_vec(),
            requires_review: true,
        });
        decisions.push(WallDecision {
            wall_id,
            status: if turn {
                WallStatus::Ready
            } else {
                WallStatus::Review
            },
            reason: if turn {
                WallReason::ConnectedRasterMaterialFaces
            } else {
                WallReason::RasterFacesNeedReview
            },
            component_id: if turn { "return" } else { "piers" }.into(),
            component_wall_count: 4,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: vec![],
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
    }
    page.primitives.push(primitive(
        "cover",
        Shape::Polyline {
            points: vec![p(44., 180.), p(56., 180.), p(56., 208.), p(44., 208.)],
            closed: true,
            filled: true,
        },
    ));
    (page, decisions)
}

#[test]
fn intact_strips_alone_are_ready_without_a_bridge() {
    let (mut page, mut d) = fixture();
    let turn = d[4].clone();
    select(&page, &mut d);
    assert_eq!(d[4], turn);
    for part in &d[..4] {
        assert_eq!(part.status, WallStatus::Ready);
        assert_eq!(part.reason, WallReason::SourceBoundedRasterPartition);
        assert_eq!(part.support_wall_ids, [turn.wall_id.as_str()]);
        for id in ["cover", "outer", "end", "common"] {
            assert!(part.support_source_ids.iter().any(|s| s == id));
        }
        assert!(part.placement_extent.is_none());
    }
    page.placement_decisions = Some(d);
    assert!(
        super::super::corner_joints(&page)
            .iter()
            .all(|j| !j.adds_material && !j.wall_ids.contains(&turn.wall_id))
    );
}

fn unchanged(page: &PageScan, d: &[WallDecision]) {
    let mut result = d.to_vec();
    select(page, &mut result);
    assert_eq!(d, result);
}

#[test]
fn rejects_weak_or_incomplete_source_proof() {
    let (page, d) = fixture();
    for missing in ["end", "outer", "opposite-2", "common"] {
        let mut p = page.clone();
        p.primitives.retain(|s| s.id != missing);
        unchanged(&p, &d);
    }
    let mut weak = page.clone();
    weak.pdf_input.as_mut().unwrap().bands[1].hatch = None;
    unchanged(&weak, &d);
    let mut detached = page.clone();
    detached.walls[2].start.y += 1.;
    unchanged(&detached, &d);
    let mut unready = d.clone();
    unready[4].status = WallStatus::Review;
    unchanged(&page, &unready);
}

#[test]
fn rejects_ambiguous_shifted_or_unproven_paint() {
    let (page, d) = fixture();
    let mut p = page.clone();
    p.placement_paint_ids = None;
    unchanged(&p, &d);
    let mut p = page.clone();
    p.primitives.last_mut().unwrap().layer = Some("Furniture".into());
    unchanged(&p, &d);
    let mut p = page.clone();
    let Shape::Polyline { points, .. } = &mut p.primitives.last_mut().unwrap().shape else {
        unreachable!()
    };
    for q in points {
        q.x += 2.;
    }
    unchanged(&p, &d);
    let mut p = page.clone();
    let mut other = p.primitives.last().unwrap().clone();
    other.id = "other".into();
    p.placement_paint_ids
        .as_mut()
        .unwrap()
        .push(other.id.clone());
    p.primitives.push(other);
    unchanged(&p, &d);
}

#[test]
fn openings_veto_pier_and_mask() {
    let (page, d) = fixture();
    for y in [25., 190.] {
        let mut p = page.clone();
        p.openings.push(Opening {
            id: "door".into(),
            page: 1,
            kind: OpeningKind::Door,
            operation: "swing".into(),
            host_wall_id: d[0].wall_id.clone(),
            host_wall_ids: vec![d[0].wall_id.clone()],
            start: Point::new(50., y),
            end: Point::new(50., y + 10.),
            hinge: None,
            swing_observations: vec![],
            source_ids: vec![],
            evidence: OpeningEvidence::FiniteJambSwing,
            requires_review: true,
            physical_jambs: None,
        });
        unchanged(&p, &d);
    }
}

#[test]
fn furniture_and_ready_walls_veto_intact_piers() {
    let (mut page, mut d) = fixture();
    let w = page.walls[0].clone();
    page.objects.push(Object {
        id: "chair".into(),
        at: w.start,
        category: "Furniture".into(),
        name: "Chair".into(),
        room_id: None,
        geometry: None,
        profile_signature: None,
        source_ids: vec![],
        requires_review: false,
        footprint: Some(FurnitureFootprint {
            selection_id: "obj".into(),
            polygon: rect(w.start, w.end, w.thickness).unwrap(),
        }),
    });
    unchanged(&page, &d);
    page.objects.clear();
    let mut duplicate = w;
    duplicate.id = "existing".into();
    d.push(WallDecision {
        wall_id: duplicate.id.clone(),
        ..d[4].clone()
    });
    page.walls.push(duplicate);
    unchanged(&page, &d);
}
