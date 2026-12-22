use super::super::super::tests::fixture;
use super::super::measured_with_returns;
use super::*;
use crate::model::{Opening, OpeningEvidence, OpeningKind};
use serde_json::Value;
use std::collections::HashSet;

const A: &str = "measured-section:p1:1";
const B: &str = "measured-section:p1:2";
fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
fn drawing(corner: bool) -> PageScan {
    let mut page = fixture(&[
        (A, p(20., 4.), p(20., 20.)),
        (B, p(if corner { 22. } else { 5. }, 22.), p(50., 22.)),
    ]);
    for (w, d) in page
        .walls
        .iter_mut()
        .zip(page.placement_decisions.as_mut().unwrap())
    {
        w.source_ids = vec!["outline".into()];
        d.reason = WallReason::SourceBoundedWallSection;
    }
    page.primitives = vec![Primitive {
        id: "outline".into(),
        layer: None,
        layer_category_override: None,
        stroke_width: Some(0.5),
        shape: Shape::Polyline {
            closed: true,
            filled: true,
            points: vec![
                p(18., 4.),
                p(22., 4.),
                p(22., 20.),
                p(50., 20.),
                p(50., 24.),
                p(if corner { 18. } else { 5. }, 24.),
                p(if corner { 18. } else { 5. }, 20.),
                p(18., 20.),
            ],
        },
    }];
    page
}
fn project(page: &PageScan, enabled: bool) -> Vec<Value> {
    measured_with_returns(
        page,
        &page
            .walls
            .iter()
            .map(|w| w.id.as_str())
            .collect::<HashSet<_>>(),
        &[],
        &HashMap::new(),
        true,
        true,
        true,
        true,
        &[],
        true,
        true,
        true,
        true,
        true,
        enabled,
    )["edges"]
        .as_array()
        .unwrap()
        .clone()
}
#[test]
fn recovered_sections_require_correct_receipt_and_exact_face_contact() {
    for (prefix, reason, body) in [
        (
            "sparse-body:",
            WallReason::SparseWallSection,
            BodyEvidence::FilledBody,
        ),
        (
            "overprinted-core:",
            WallReason::OverprintedCore,
            BodyEvidence::FilledBody,
        ),
        (
            "verified-body:",
            WallReason::VerifiedWallSection,
            BodyEvidence::FilledBody,
        ),
        (
            "verified-body:",
            WallReason::VerifiedWallSection,
            BodyEvidence::ParallelFaces,
        ),
        (
            "outlined-raster:",
            WallReason::OutlinedRasterSection,
            BodyEvidence::ParallelFaces,
        ),
        (
            "compound-body:",
            WallReason::CompoundWallSection,
            BodyEvidence::ParallelFaces,
        ),
    ] {
        let mut page = drawing(false);
        let id = format!("{prefix}p1:1");
        page.walls[0].id = id.clone();
        page.walls[0].body = body;
        let d = &mut page.placement_decisions.as_mut().unwrap()[0];
        d.wall_id = id.clone();
        d.reason = reason;
        let key = "pdf:p1:path:3:subpath:1";
        page.primitives[0].id = key.into();
        for w in &mut page.walls {
            w.source_ids = vec![key.into()];
        }
        let pens = reason == WallReason::VerifiedWallSection && body == BodyEvidence::ParallelFaces;
        if reason == WallReason::CompoundWallSection || pens {
            assert_eq!(project(&page, true).len(), 2);
            let mut second = page.primitives[0].clone();
            second.id = "second".into();
            page.walls[0].source_ids.push(second.id.clone());
            page.primitives.push(second);
            if pens {
                page.primitives[1].stroke_width = None;
                assert_eq!(project(&page, true).len(), 2);
                page.primitives[1].stroke_width = Some(0.5);
            }
        }
        let edges = project(&page, true);
        assert_eq!(edges.len(), 4);
        assert_eq!(edges[3]["materialWallIds"], json!([id, B]));
        assert_eq!(edges[3]["contributesWallMaterial"], false);
        assert_eq!(project(&page, false).len(), 2);
        page.walls[0].end.y = 20. - 1e-7;
        assert_eq!(project(&page, true).len(), 2);
        page.walls[0].end.y = 20.;
        page.placement_decisions.as_mut().unwrap()[0].reason = WallReason::SourceBoundedWallSection;
        assert_eq!(project(&page, true).len(), 2);
    }
}
#[test]
fn exact_tee_splits_existing_host_without_adding_material() {
    let mut page = drawing(false);
    for _ in 0..2 {
        let edges = project(&page, true);
        assert_eq!(edges.len(), 4);
        assert_eq!(
            edges.iter().filter(|e| e["wallIds"] == json!([B])).count(),
            2
        );
        let link = &edges[3];
        assert_eq!(link["connectionId"], "p1:section-through:1");
        assert_eq!(link["materialWallIds"], json!([A, B]));
        assert_eq!(link["sourceIds"], json!(["outline"]));
        assert_eq!(link["contributesWallMaterial"], false);
        assert_eq!(project(&page, false).len(), 2);
        for w in &mut page.walls {
            std::mem::swap(&mut w.start, &mut w.end);
        }
    }
}
#[test]
fn transformed_native_tee_uses_host_axis_and_never_bridges_a_real_gap() {
    let mut page = drawing(false);
    let key = "pdf:p1:path:3:subpath:1".to_owned();
    page.primitives[0].id = key.clone();
    for w in &mut page.walls {
        w.source_ids[0] = key.clone();
    }
    page.walls[0].end.y -= 1e-6;
    let edges = project(&page, true);
    assert_eq!(edges.len(), 4);
    assert_eq!(edges[3]["connectionId"], "p1:section-through:1");
    assert_eq!(edges[3]["contributesWallMaterial"], false);
    page.walls[0].end.y -= 0.0001;
    assert_eq!(project(&page, true).len(), 2);
}

#[test]
fn native_corner_consensus_is_symmetric_under_quarter_turns_and_arm_order() {
    let mut page = drawing(true);
    let key = "pdf:p1:path:3:subpath:1".to_owned();
    page.primitives[0].id = key.clone();
    let Shape::Polyline { points, .. } = &mut page.primitives[0].shape else {
        unreachable!()
    };
    points.truncate(6);
    for w in &mut page.walls {
        w.source_ids[0] = key.clone();
    }
    // A tiny transverse shift in one rail still admits a common center
    // within the precision of both arms and the native outer corner.
    for shift in [1.5e-7, 2.5e-7] {
        let mut q = page.clone();
        q.walls[0].start.x += shift;
        q.walls[0].end.x += shift;
        for _ in 0..4 {
            for _ in 0..2 {
                let edges = project(&q, true);
                if shift < 2e-7 {
                    assert_eq!(edges.len(), 4);
                    assert_eq!(edges[2]["connectionId"], "p1:section-corner:1");
                    assert_eq!(edges[2]["endNodeId"], edges[3]["endNodeId"]);
                    assert_eq!(edges[2]["contributesWallMaterial"], false);
                } else {
                    assert_eq!(edges.len(), 2);
                }
                q.placement_decisions.as_mut().unwrap().reverse();
            }
            let turn = |r: Point| p(60. - r.y, r.x);
            for w in &mut q.walls {
                w.start = turn(w.start);
                w.end = turn(w.end);
            }
            let Shape::Polyline { points, .. } = &mut q.primitives[0].shape else {
                unreachable!()
            };
            for v in points {
                *v = turn(*v);
            }
        }
    }
}

#[test]
fn two_arm_corner_needs_complete_cell_and_both_exterior_returns() {
    let mut page = drawing(true);
    // Exact shared L with no repeated intermediate vertices.
    let Shape::Polyline { points, .. } = &mut page.primitives[0].shape else {
        unreachable!()
    };
    points.truncate(6);
    for filled in [true, false] {
        let mut q = page.clone();
        let Shape::Polyline { filled: f, .. } = &mut q.primitives[0].shape else {
            unreachable!()
        };
        *f = filled;
        if !filled {
            for w in &mut q.walls {
                w.body = BodyEvidence::ParallelFaces;
            }
        }
        let edges = project(&q, true);
        assert_eq!(edges.len(), 4);
        assert_eq!(edges[2]["endNodeId"], edges[3]["endNodeId"]);
        for link in &edges[2..] {
            assert_eq!(link["connectionId"], "p1:section-corner:1");
            assert_eq!(link["materialWallIds"], json!([A, B]));
            assert_eq!(link["contributesWallMaterial"], false);
        }
        assert_eq!(project(&q, false).len(), 2);
        let Shape::Polyline { points, .. } = &mut q.primitives[0].shape else {
            unreachable!()
        };
        points[5] = p(18.5, 24.);
        assert_eq!(project(&q, true).len(), 2);
    }
    page.primitives.push(Primitive {
        id: "opaque".into(),
        layer: None,
        layer_category_override: None,
        stroke_width: None,
        shape: Shape::Image {
            min: p(19., 21.),
            max: p(21., 22.),
        },
    });
    assert_eq!(project(&page, true).len(), 2);
}
#[test]
fn physical_gaps_other_reasons_and_unhosted_openings_all_veto_a_join() {
    for corner in [true, false] {
        let mut page = drawing(corner);
        if corner {
            let Shape::Polyline { points, .. } = &mut page.primitives[0].shape else {
                unreachable!()
            };
            points.truncate(6);
        }
        let mut q = page.clone();
        q.walls[0].end.y -= 0.0001;
        assert_eq!(project(&q, true).len(), 2);
        let mut q = page.clone();
        q.placement_decisions.as_mut().unwrap()[1].reason = WallReason::SupportedRoomBoundary;
        assert_eq!(project(&q, true).len(), 2);
        for kind in [OpeningKind::Door, OpeningKind::Window] {
            let mut q = page.clone();
            q.openings.push(Opening {
                id: "aperture".into(),
                page: 1,
                kind,
                operation: "review".into(),
                host_wall_id: "unplaced".into(),
                host_wall_ids: vec![],
                start: p(19., 21.),
                end: p(21., 21.),
                hinge: None,
                swing_observations: vec![],
                source_ids: vec![],
                evidence: OpeningEvidence::WallGapSwing,
                requires_review: true,
                physical_jambs: None,
            });
            assert_eq!(project(&q, true).len(), 2);
        }
    }
}
