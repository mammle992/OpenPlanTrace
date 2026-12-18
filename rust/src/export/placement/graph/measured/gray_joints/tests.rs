use super::super::super::{measured::measured_with_returns, tests::fixture};
use super::*;
use crate::finish_visibility::FinishVisibility;
use crate::model::{Opening, OpeningEvidence, OpeningKind, Primitive};
use serde_json::{Value, json};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn tile(id: &str, x: f64, y: f64, right: f64, bottom: f64) -> Primitive {
    Primitive {
        id: id.into(),
        layer: None,
        layer_category_override: None,
        stroke_width: None,
        shape: Shape::Polyline {
            points: vec![p(x, y), p(right, y), p(right, bottom), p(x, bottom)],
            filled: true,
            closed: true,
        },
    }
}

fn drawing() -> PageScan {
    let mut page = fixture(&[
        ("stem", p(50., 4.), p(50., 20.)),
        ("host", p(10., 22.), p(110., 22.)),
    ]);
    page.primitives = vec![
        tile("src-stem", 48., 4., 52., 20.),
        tile("src-host", 10., 20., 110., 24.),
    ];
    page.finish_visibility = Some(FinishVisibility {
        status: VisibilityStatus::Available,
        neutral_strip_ids: vec!["src-host".into(), "src-stem".into()],
        ..FinishVisibility::unavailable()
    });
    for (d, id) in page
        .placement_decisions
        .as_mut()
        .unwrap()
        .iter_mut()
        .zip(["src-host", "src-stem"])
    {
        d.reason = WallReason::SourceBoundedGrayStrip;
        d.support_source_ids = vec![id.into()];
    }
    page
}

fn project(page: &PageScan, enabled: bool) -> Value {
    measured_with_returns(
        page,
        &HashSet::from(["stem", "host"]),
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
        enabled,
        false,
    )
}

#[test]
fn visible_face_splits_only_the_host_and_adds_no_material() {
    let mut page = drawing();
    for _ in 0..2 {
        assert_eq!(project(&page, false)["edges"].as_array().unwrap().len(), 2);
        let graph = project(&page, true);
        let edges = graph["edges"].as_array().unwrap();
        assert_eq!(edges.len(), 4);
        let link = &edges[3];
        assert_eq!(link["connectionKind"], "SourceBackedLiningContact");
        assert_eq!(link["connectionId"], "p1:gray-through:1");
        assert_eq!(link["materialWallIds"], json!(["stem", "host"]));
        assert_eq!(link["sourceIds"], json!(["src-stem", "src-host"]));
        assert_eq!(link["wallIds"], json!([]));
        assert_eq!(link["openingIds"], json!([]));
        assert_eq!(link["contributesWallMaterial"], false);
        assert!(
            graph["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["position"] == json!(p(50., 22.)) && n["degree"] == 3)
        );
        for w in &mut page.walls {
            std::mem::swap(&mut w.start, &mut w.end);
        }
    }
}

#[test]
fn partial_terminations_gaps_and_one_sided_proof_never_link() {
    let page = drawing();
    for bad in [
        tile("src-host", 48.001, 20., 110., 24.),
        tile("src-host", 10., 20.0001, 110., 24.),
        tile("src-stem", 48., 4., 51.99, 20.),
        tile("src-stem", 48., 4., 52., 19.9999),
    ] {
        let mut q = page.clone();
        let i = usize::from(bad.id == "src-host");
        q.primitives[i] = bad;
        assert_eq!(project(&q, true)["edges"].as_array().unwrap().len(), 2);
    }
    for i in 0..2 {
        let mut q = page.clone();
        q.placement_decisions.as_mut().unwrap()[i]
            .support_source_ids
            .clear();
        assert_eq!(project(&q, true)["edges"].as_array().unwrap().len(), 2);
        let mut q = page.clone();
        q.finish_visibility
            .as_mut()
            .unwrap()
            .neutral_strip_ids
            .remove(i);
        assert_eq!(project(&q, true)["edges"].as_array().unwrap().len(), 2);
        let mut q = page.clone();
        q.primitives[i].layer = Some("Furniture".into());
        assert_eq!(project(&q, true)["edges"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn even_an_unhosted_aperture_vetoes_the_contact() {
    for kind in [OpeningKind::Door, OpeningKind::Window] {
        let mut page = drawing();
        page.openings.push(Opening {
            id: "cut".into(),
            page: 1,
            kind,
            operation: "test".into(),
            host_wall_id: "unplaced".into(),
            host_wall_ids: vec![],
            start: p(51.5, 21.),
            end: p(62., 21.),
            hinge: None,
            swing_observations: vec![],
            source_ids: vec![],
            evidence: OpeningEvidence::WallGapSwing,
            requires_review: true,
            physical_jambs: None,
        });
        assert_eq!(project(&page, true)["edges"].as_array().unwrap().len(), 2);
    }
}
