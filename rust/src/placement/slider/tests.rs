use super::*;
use crate::model::{OpeningKind, Scan};
use crate::placement::insulation::MaterialTile;

fn signed(vertical: bool) -> PageScan {
    let mut p: PageScan = serde_json::from_value(json!({
        "pageNumber":1,"width":200.,"height":200.,"calibrationSourceIds":[],
        "primitives":[],"walls":[],"openings":[],"nodes":[],"edges":[],
        "rooms":[],"objects":[],"objectGroups":[],"roomConnections":[],
        "drawingFeatures":[],"roomAnnotations":[],"warnings":[],
        "semantics":crate::semantics::PageSemantics::default()
    }))
    .unwrap();
    let at = |x, y| {
        if vertical {
            Point::new(50. - y, 50. + x)
        } else {
            Point::new(120. - x, 50. - y)
        }
    };
    let mut add = |name: &str, x, y, u, v, w| {
        let id = format!("pdf:{name}");
        p.primitives.push(Primitive {
            id: id.clone(),
            layer: Some("Interior Walls".into()),
            layer_category_override: Some(crate::layers::LayerCategory::Wall),
            stroke_width: Some(w),
            shape: Shape::Line {
                start: at(x, y),
                end: at(u, v),
            },
        });
        id
    };
    let ids = vec![
        add("cap", 0., 4., 0., -4., 0.5),
        add("mouth-a", 40., -4., 40., -2., 0.5),
        add("mouth-b", 40., 2., 40., 4., 0.5),
        add("a", 39., -2., 75., -2., 0.15),
        add("b", 39., 2., 75., 2., 0.15),
        add("track", 75., -2., 75., 2., 0.15),
    ];
    add("outer-a", 40., -4., 78., -4., 0.5);
    add("outer-b", 40., 4., 78., 4., 0.5);
    add("rear", 78., -4., 78., 4., 0.5);
    // A competing return face cannot steal the end of the two rails.
    add("next", 79., -4., 79., 4., 0.5);
    let stop = Wall {
        id: "stop".into(),
        page: 1,
        start: at(0., 0.),
        end: at(-12., 0.),
        thickness: 8.,
        curve: None,
        body: BodyEvidence::ParallelFaces,
        requires_review: false,
        source_ids: vec![
            add("stop-a", 0., -4., -12., -4., 0.5),
            add("stop-b", 0., 4., -12., 4., 0.5),
        ],
    };
    let door = Opening {
        id: "leaf".into(),
        page: 1,
        kind: OpeningKind::Door,
        operation: "Sliding".into(),
        host_wall_id: "review".into(),
        host_wall_ids: vec!["review".into()],
        start: at(0., 0.),
        end: at(40., 0.),
        hinge: None,
        swing_observations: vec![],
        source_ids: ids,
        evidence: OpeningEvidence::SignedGlazedPocketDoor,
        requires_review: true,
        physical_jambs: None,
    };
    p.placement_decisions = Some(vec![WallDecision {
        wall_id: stop.id.clone(),
        status: WallStatus::Ready,
        reason: WallReason::SourceBoundedInsulatedPartition,
        component_id: "host".into(),
        component_wall_count: 1,
        junction_node_ids: vec![],
        support_wall_ids: vec![],
        support_source_ids: vec![door.source_ids[0].clone()],
        opening_ids: vec![door.id.clone()],
        room_ids: vec![],
        placement_extent: None,
    }]);
    p.walls.push(stop);
    p.openings.push(door);
    p
}

#[test]
fn dual_rail_stock_leaves_both_the_sliding_channel_and_passage_empty() {
    for vertical in [true, false] {
        let mut p = signed(vertical);
        let original = p.clone();
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
        append(&mut p).unwrap();
        assert_eq!(p.walls.len(), 4);
        let v = pairs(&p);
        let [pair] = v.as_slice() else {
            panic!("missing pair")
        };
        let [a, b] = pair.threshold();
        let u = (b - a).unit();
        let channel = corners(b, b + u * 35., 4.);
        for w in &p.walls {
            let q = corners(w.start, w.end, w.thickness);
            assert!(!overlaps(channel, q, 1e-8));
            assert!(!overlaps(corners(a, b, 8.), q, 1e-8));
        }
        let scan = Scan {
            schema_version: "openplantrace.rust.scan.v62".into(),
            engine_version: "test".into(),
            layer_profile: None,
            object_label_profile: None,
            source_sha256: None,
            visual_classification: None,
            pages: vec![p.clone()],
            warnings: vec![],
        };
        let res = crate::export::placement(&scan);
        let pg = &res["pages"][0];
        assert_eq!(
            pg["openings"][0]["placementThreshold"],
            json!({"start":a,"end":b})
        );
        assert_eq!(
            pg["openings"][0]["placementHostWallIds"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let edges = pg["wallGraph"]["edges"].as_array().unwrap();
        assert_eq!(
            edges
                .iter()
                .filter(|e| e["connectionKind"] == "PocketJambContact"
                    && e["contributesWallMaterial"] == false)
                .count(),
            4
        );
        assert_eq!(
            edges
                .iter()
                .filter(
                    |e| e["openingIds"] == json!(["leaf"]) && e["contributesWallMaterial"] == false
                )
                .count(),
            1
        );
        let mut prior = Cow::Borrowed(&p);
        assert!(rewind(&mut prior, false).is_err());
        rewind(&mut prior, true).unwrap();
        assert_eq!(prior.walls, original.walls);
        p.walls[1].thickness += 0.01;
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
    }
}

#[test]
fn missing_stroke_moved_back_or_opaque_interruption_vetoes_the_entire_pocket() {
    let p = signed(true);
    for i in 0..p.primitives.len() {
        if p.primitives[i].id == "pdf:next" {
            continue;
        }
        let mut changed = p.clone();
        changed.primitives.remove(i);
        append(&mut changed).unwrap();
        assert_eq!(changed.walls, p.walls, "missing ink {}", p.primitives[i].id);
    }
    let mut changed = p.clone();
    changed.primitives.push(Primitive {
        id: "ras".into(),
        layer: None,
        stroke_width: None,
        layer_category_override: None,
        shape: Shape::Image {
            min: Point::new(48., 99.),
            max: Point::new(52., 100.),
        },
    });
    append(&mut changed).unwrap();
    assert_eq!(changed.walls, p.walls);
}

#[test]
fn junction_requires_matching_batt_phase_both_returns_and_the_transverse_tile() {
    let mut original = signed(true);
    let pt = Point::new;
    let mut host = original.walls[0].clone();
    host.start = pt(50., 9.);
    host.end = pt(50., 29.);
    host.id = "incoming".into();
    let mut d = original.placement_decisions.as_ref().unwrap()[0].clone();
    d.wall_id = host.id.clone();
    d.opening_ids.clear();
    d.support_source_ids = vec!["tile".into()];
    original.walls.push(host);
    original.placement_decisions.as_mut().unwrap().push(d);
    let shape = [
        pt(0., 0.),
        pt(0.3, 0.2),
        pt(0.2, 0.8),
        pt(0.5, 1.),
        pt(0.8, 0.8),
        pt(0.7, 0.2),
        pt(1., 0.),
    ];
    let tile = MaterialTile {
        id: "tile".into(),
        layer: Some("Interior Walls".into()),
        outline: [pt(46., 9.), pt(54., 9.), pt(54., 29.), pt(46., 29.)],
        origin: pt(46., 29.),
        repeat: pt(0., 8.),
        across: pt(8., 0.),
        strokes: shape.windows(2).map(|a| [a[0], a[1]]).collect(),
    };
    let transverse = MaterialTile {
        id: "transverse".into(),
        origin: pt(54., 29.),
        repeat: tile.across,
        across: tile.repeat,
        outline: [pt(54., 29.), pt(65., 29.), pt(65., 37.), pt(54., 37.)],
        ..tile.clone()
    };
    let mut add = |start, end| {
        original.primitives.push(Primitive {
            id: format!("pdf:fixture:{}", original.primitives.len()),
            layer: tile.layer.clone(),
            layer_category_override: None,
            stroke_width: Some(0.2),
            shape: Shape::Line { start, end },
        })
    };
    for s in &tile.strokes {
        let [a, b] = s.map(|p| tile.origin + tile.repeat * p.x + tile.across * p.y);
        add(a, b);
    }
    add(pt(46., 29.), pt(46., 37.));
    add(pt(46., 37.), pt(54., 37.));
    add(pt(46., 37.), pt(46., 38.));
    add(pt(54., 38.), pt(54., 37.));
    original.material_tiles = vec![tile, transverse];
    for change in 0..4 {
        let mut p = original.clone();
        match change {
            1 => p.material_tiles[0].origin.y += 0.5,
            2 => {
                p.primitives.pop();
            }
            3 => {
                p.material_tiles.pop();
            }
            _ => {}
        }
        append(&mut p).unwrap();
        assert_eq!(
            p.walls.len(),
            if change == 0 { 6 } else { 5 },
            "case {change}"
        );
        if change == 0 {
            let (body, stop, _) = returns(&p).next().unwrap();
            assert_eq!(body.start, pt(50., 29.));
            assert_eq!(body.end, pt(50., 37.));
            assert_eq!(stop.end, pt(50., 38.));
            let key = body.id.clone();
            for variant in 0..3 {
                let mut page = p.clone();
                let mut arm = page.walls[1].clone();
                arm.id = "arm".into();
                arm.start = pt(65., 33.);
                arm.end = pt(if variant == 1 { 54.1 } else { 54. }, 33.);
                let mut decision = page.placement_decisions.as_ref().unwrap()[1].clone();
                decision.wall_id = arm.id.clone();
                decision.support_source_ids = if variant == 2 {
                    vec![]
                } else {
                    vec!["transverse".into()]
                };
                page.walls.push(arm);
                page.placement_decisions.as_mut().unwrap().push(decision);
                let scan = Scan {
                    schema_version: "openplantrace.rust.scan.v62".into(),
                    engine_version: "test".into(),
                    pages: vec![page],
                    warnings: vec![],
                    layer_profile: None,
                    object_label_profile: None,
                    source_sha256: None,
                    visual_classification: None,
                };
                let result = crate::export::placement(&scan);
                let graph = &result["pages"][0]["wallGraph"];
                let edges = graph["edges"].as_array().unwrap();
                let link = edges
                    .iter()
                    .find(|e| e["materialWallIds"] == json!(["arm", key]));
                assert_eq!(link.is_some(), variant == 0, "arm case {variant}");
                if let Some(e) = link {
                    assert_eq!(e["contributesWallMaterial"], false);
                    assert_eq!(e["sourceIds"], json!(["transverse"]));
                    let n = graph["nodes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|n| n["id"] == e["endNodeId"])
                        .unwrap();
                    assert_eq!(n["degree"], 3);
                    assert_eq!(n["position"], json!(pt(50., 33.)));
                }
            }
        }
    }
}
