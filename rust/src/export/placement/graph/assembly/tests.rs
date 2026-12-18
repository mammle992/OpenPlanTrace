use super::*;
use crate::{
    model::{BodyEvidence, Primitive},
    placement::{WallDecision, WallStatus},
};
use serde_json::json;

#[test]
fn lining_requires_opaque_full_seam_cap_rails_and_matching_batt() {
    let mut page = fixture();
    let p = Point::new;
    let layer = Some("Exterior Walls".to_owned());
    let outline = |a, b| [p(0., a), p(90., a), p(90., b), p(0., b)];
    page.walls[0].start = p(0., 28.1);
    page.walls[0].end = p(90., 28.1);
    let mut liner = page.material_tiles[0].clone();
    liner.id = "liner".into();
    liner.layer = layer.clone();
    liner.outline = outline(20., 23.);
    liner.across = p(0., 3.);
    page.material_tiles[0].layer = layer.clone();
    page.material_tiles[0].outline = outline(23.1, 33.1);
    page.material_tiles.push(liner);
    page.material_tiles[2].origin = p(40., 19.);
    page.material_tiles[2].repeat = p(0., 1.);
    page.material_tiles[2].across = p(10., 0.);
    page.primitives.clear();
    let mut line = |id: String, start, end, layer| {
        page.primitives.push(Primitive {
            id,
            layer,
            stroke_width: Some(0.2),
            layer_category_override: None,
            shape: Shape::Line { start, end },
        })
    };
    for (i, [a, b]) in page.material_tiles[2].strokes.iter().enumerate() {
        let at = |q: Point| p(40. + 10. * q.y, 19. + q.x);
        line(format!("h{i}"), at(*a), at(*b), Some("Walls".into()));
    }
    line("left".into(), p(40., 19.), p(40., 20.), layer.clone());
    line("right".into(), p(50., 19.), p(50., 20.), layer.clone());
    line("face".into(), p(40., 20.), p(50., 20.), layer.clone());
    page.primitives.push(Primitive {
        id: "seam".into(),
        layer,
        stroke_width: None,
        layer_category_override: None,
        shape: Shape::Polyline {
            points: outline(23., 23.1).to_vec(),
            filled: true,
            closed: true,
        },
    });
    let ready = HashSet::from(["s", "w"]);
    assert!(lining_contacts(&page, &ready).is_empty());
    page.placement_paint_ids = Some(vec!["seam".into()]);
    let results = lining_contacts(&page, &ready);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].walls, ["s", "w"]);
    assert_eq!(results[0].ends, [p(45., 19.), p(45., 28.1)]);
    page.primitives.remove(4);
    assert!(lining_contacts(&page, &ready).is_empty());
}

pub(super) fn fixture() -> PageScan {
    let mut page: PageScan = serde_json::from_value(json!({
        "pageNumber":1,"width":120.,"height":60.,"unitsToMillimeters":null,
        "scaleSource":null,"calibrationSourceIds":[],"primitives":[],"walls":[],
        "openings":[],"nodes":[],"edges":[],"rooms":[],"objects":[],"objectGroups":[],
        "roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
        "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],"gridAxes":[],
            "gridBays":[],"titleFields":[],"annotationBlocks":[],"roomClusters":[],
            "routing":[],"diagnostics":[]},"warnings":[]
    }))
    .unwrap();
    let p = Point::new;
    let layer = Some("Walls".into());
    let cell = [p(0., 0.), p(0.3, 1.), p(0.65, 0.), p(1., 1.)];
    let strokes: Vec<_> = cell.windows(2).map(|s| [s[0], s[1]]).collect();
    let mut decisions = Vec::new();
    for (id, start, end) in [
        ("w", p(0., 25.), p(40., 25.)),
        ("e", p(50., 25.), p(90., 25.)),
        ("s", p(45., 0.), p(45., 19.)),
    ] {
        let tile = format!("tile{id}");
        page.walls.push(Wall {
            id: id.into(),
            page: 1,
            start,
            end,
            thickness: 10.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec![tile.clone()],
            requires_review: false,
        });
        decisions.push(WallDecision {
            wall_id: id.into(),
            status: WallStatus::Ready,
            reason: WallReason::TiledInsulationBetweenFaces,
            component_id: "main".into(),
            component_wall_count: 3,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: vec![tile.clone()],
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
        let axis = (end - start).unit();
        let n = p(-axis.y, axis.x) * 5.;
        page.material_tiles.push(MaterialTile {
            id: tile,
            layer: layer.clone(),
            origin: start - n,
            repeat: axis * 10.,
            across: n * 2.,
            outline: [start - n, end - n, end + n, start + n],
            strokes: strokes.clone(),
        });
    }
    page.placement_decisions = Some(decisions);
    let lines = [
        [p(40., 30.), p(50., 30.)],
        [p(40., 19.), p(40., 20.)],
        [p(50., 20.), p(50., 19.)],
    ];
    let hatch = strokes
        .into_iter()
        .map(|s| s.map(|v| p(40., 20.) + v * 10.));
    for (i, [start, end]) in lines.into_iter().chain(hatch).enumerate() {
        page.primitives.push(Primitive {
            id: format!("line{i}"),
            layer: layer.clone(),
            stroke_width: Some(0.2),
            layer_category_override: None,
            shape: Shape::Line { start, end },
        });
    }
    page
}

#[test]
fn only_three_verified_arm_contacts_and_no_physical_extension() {
    let page = fixture();
    let ready = HashSet::from(["w", "e", "s"]);
    let contacts = contacts(&page, &ready);
    assert_eq!(contacts.len(), 1);
    assert!(
        contacts[0]
            .iter()
            .all(|c| c.ends[1] == Point::new(45., 25.) && c.sources.len() == 9)
    );
    let graph = super::super::measured(&page, &ready, &[], &HashMap::new(), true, true, true, true);
    let edges = graph["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 6);
    let joined: Vec<_> = edges
        .iter()
        .filter(|e| e["connectionKind"] == "SourceBackedPartitionT")
        .collect();
    assert_eq!(joined.len(), 3);
    assert!(joined.iter().all(|e| e["wallIds"] == json!([])
        && e["openingIds"] == json!([])
        && e["contributesWallMaterial"] == false));
}

#[test]
fn no_unproven_or_broken_partition_and_no_join_through_opening() {
    let ready = HashSet::from(["w", "e", "s"]);
    let mut page = fixture();
    assert!(contacts(&page, &HashSet::from(["w", "s"])).is_empty());
    for line in 0..page.primitives.len() {
        let mut broken = page.clone();
        broken.primitives.remove(line);
        assert!(contacts(&broken, &ready).is_empty());
    }
    let mut shifted = page.clone();
    shifted.material_tiles[0].origin.x += 0.2;
    assert!(contacts(&shifted, &ready).is_empty());
    page.openings.push(
        serde_json::from_value(json!({
            "id":"opening","page":1,"kind":"Door","operation":"Hinged",
            "hostWallId":"w","hostWallIds":["w","e"],"start":Point::new(40.,25.),
            "end":Point::new(50.,25.),"hinge":null,"sourceIds":[],
            "evidence":"WallGapSwing","requiresReview":true
        }))
        .unwrap(),
    );
    assert!(contacts(&page, &ready).is_empty());
    // The aperture lies strictly between the cap and stem end. It misses
    // the core rectangle but still crosses the proposed logical link.
    page.openings[0].start.y = 19.5;
    page.openings[0].end.y = 19.5;
    assert!(contacts(&page, &ready).is_empty());
}
