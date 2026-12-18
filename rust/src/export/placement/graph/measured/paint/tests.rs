use super::super::super::{measured, tests::fixture};
use super::*;
use crate::{
    model::{Opening, OpeningEvidence, OpeningKind, Primitive},
    placement::connections,
};
use serde_json::json;

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
fn strip(id: &str, l: f64, r: f64, a: f64, b: f64) -> Primitive {
    Primitive {
        id: id.into(),
        layer: Some("Walls".into()),
        layer_category_override: None,
        stroke_width: None,
        shape: Shape::Polyline {
            points: vec![p(l, a), p(r, a), p(r, b), p(l, b)],
            closed: true,
            filled: true,
        },
    }
}

fn drawing() -> PageScan {
    let mut page = fixture(&[
        ("stem", p(50., 5.), p(50., 20.)),
        ("host", p(10., 23.), p(110., 23.)),
    ]);
    page.primitives = vec![
        strip("src-stem", 48., 52., 5., 20.),
        strip("src-host", 10., 110., 21., 25.),
        strip("facing", 10., 110., 20., 21.),
    ];
    page.placement_paint_ids = Some(page.primitives.iter().map(|v| v.id.clone()).collect());
    page.placement_decisions.as_mut().unwrap()[1]
        .support_source_ids
        .push("facing".into());
    page.exterior_connections = Some(connections::build(&page).unwrap());
    page
}

#[test]
fn continuous_opaque_facing_is_topology_only_and_is_gated_for_archives() {
    let page = drawing();
    let ready = HashSet::from(["stem", "host"]);
    let links = contacts(&page, &ready);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].ends, [p(50., 20.), p(50., 23.)]);
    let old = measured(
        &page,
        &ready,
        &[],
        &HashMap::new(),
        false,
        false,
        false,
        false,
    );
    let new = measured(&page, &ready, &[], &HashMap::new(), true, true, true, true);
    assert_eq!(old["edges"].as_array().unwrap().len(), 2);
    assert_eq!(new["edges"].as_array().unwrap().len(), 4);
    let contact = &new["edges"][3];
    assert_eq!(contact["connectionKind"], "SourceBackedPaintContact");
    assert_eq!(contact["materialWallIds"], json!(["stem", "host"]));
    assert_eq!(
        contact["sourceIds"],
        json!(["facing", "src-host", "src-stem"])
    );
    assert_eq!(contact["contributesWallMaterial"], false);
    assert_eq!(contact["wallIds"], json!([]));
    assert_eq!(contact["openingIds"], json!([]));
    assert!(
        new["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["position"] == json!(p(50., 23.)) && v["degree"] == 3)
    );
}

#[test]
fn hairline_blank_partial_coverage_furniture_occlusion_and_apertures_veto_contact() {
    let page = drawing();
    let ready = HashSet::from(["stem", "host"]);
    for broken in [
        strip("facing", 10., 110., 20.00001, 21.),
        strip("facing", 48.001, 110., 20., 21.),
        strip("facing", 10., 110., 20., 20.9999),
    ] {
        let mut p = page.clone();
        p.primitives[2] = broken;
        assert!(contacts(&p, &ready).is_empty());
    }
    let mut furniture = page.clone();
    furniture.primitives[2].layer = Some("Furniture".into());
    assert!(contacts(&furniture, &ready).is_empty());
    let mut hidden = page.clone();
    hidden.placement_paint_ids.as_mut().unwrap().pop();
    assert!(contacts(&hidden, &ready).is_empty());
    for kind in [OpeningKind::Door, OpeningKind::Window] {
        let mut blocked = page.clone();
        blocked.openings.push(Opening {
            id: "aperture".into(),
            page: 1,
            kind,
            operation: "test".into(),
            host_wall_id: "host".into(),
            host_wall_ids: vec!["host".into()],
            start: p(47., 20.2),
            end: p(54., 20.2),
            hinge: None,
            swing_observations: vec![],
            source_ids: vec![],
            evidence: OpeningEvidence::WallGapSwing,
            requires_review: true,
            physical_jambs: None,
        });
        assert!(contacts(&blocked, &ready).is_empty());
    }
}

#[test]
fn overlap_requires_an_exact_full_width_cap_and_facing_chain_must_be_complete() {
    let mut page = drawing();
    let ready = HashSet::from(["stem", "host"]);
    page.primitives[2] = strip("facing", 10., 110., 19.5, 21.);
    assert!(contacts(&page, &ready).is_empty());
    page.primitives.push(Primitive {
        id: "cap".into(),
        layer: Some("Walls".into()),
        stroke_width: Some(0.2),
        layer_category_override: None,
        shape: Shape::Line {
            start: p(48., 20.),
            end: p(52., 20.),
        },
    });
    assert_eq!(contacts(&page, &ready).len(), 1);
    page.primitives[2] = strip("facing", 48., 52., 20., 20.5);
    page.primitives[3] = strip("other", 48., 52., 20.5, 21.);
    page.placement_paint_ids
        .as_mut()
        .unwrap()
        .push("other".into());
    assert!(contacts(&page, &ready).is_empty());
    page.placement_decisions.as_mut().unwrap()[1]
        .support_source_ids
        .push("other".into());
    assert_eq!(contacts(&page, &ready).len(), 1);
}

#[test]
fn a_competing_connection_through_the_contact_rectangle_vetoes_the_t() {
    let mut page = drawing();
    let ready = HashSet::from(["stem", "host"]);
    let pass = page.exterior_connections.as_mut().unwrap();
    let mut edge = pass.edges[0].clone();
    edge.kind = ConnectionKind::MaterialContact;
    edge.id = "proven contact".into();
    edge.wall_ids = vec!["other".into()];
    let mut a = pass.nodes[0].clone();
    a.id = "west".into();
    a.position = p(43., 20.5);
    let mut b = a.clone();
    b.id = "east".into();
    b.position = p(60., 20.5);
    edge.start_node_id = a.id.clone();
    edge.end_node_id = b.id.clone();
    pass.nodes.extend([a, b]);
    pass.edges.push(edge);
    assert!(contacts(&page, &ready).is_empty());
}
