use super::*;

mod topology;

#[test]
fn loose_divider_near_an_opposite_wall_is_not_an_open_room() {
    let at = Point::new;
    let face = Face {
        walk: vec![],
        area: 400.,
        simple: true,
        polygon: vec![at(0., 0.), at(20., 0.), at(20., 20.), at(0., 20.)],
    };
    let widths = HashMap::from([("wall", 1.)]);
    let mut g = Graph {
        nodes: vec![at(10., 0.), at(10., 19.)],
        edges: vec![Edge {
            ends: [0, 1],
            evidence: Evidence {
                solid: true,
                walls: BTreeSet::from(["wall"]),
                ..Evidence::default()
            },
        }],
    };
    assert_eq!(face.unresolved_divider(&g, &widths, &mut 1000), Some(true));
    let step = Face {
        walk: vec![],
        area: 432.25,
        simple: true,
        polygon: vec![
            at(0., 0.),
            at(20., 0.),
            at(20., 20.),
            at(10.75, 20.),
            at(10.75, 23.),
            at(0., 23.),
        ],
    };
    assert_eq!(step.unresolved_divider(&g, &widths, &mut 1000), Some(true));
    g.nodes[1].y = 8.;
    assert_eq!(step.unresolved_divider(&g, &widths, &mut 1000), Some(false));
    assert_eq!(face.unresolved_divider(&g, &widths, &mut 1000), Some(false));
    g.edges[0].evidence.portals.insert("door");
    assert_eq!(face.unresolved_divider(&g, &widths, &mut 1000), Some(true));
    assert_eq!(face.unresolved_divider(&g, &widths, &mut 1), None);
}

#[test]
fn an_interior_capped_pair_requires_partition_review_even_without_a_swing() {
    let poly = [
        Point::new(0., 0.),
        Point::new(20., 0.),
        Point::new(20., 20.),
        Point::new(0., 20.),
    ];
    let rows = [
        json!({"id":"s","kind":"Door","operation":"Sliding","evidence":"CappedBypassDoor",
        "hostWallId":"","hostWallIds":[],"sourceIds":["a","b","c","d","e","f"],
        "placementHostWallIds":[],"start":{"x":5,"y":10},"end":{"x":15,"y":10}}),
    ];
    let boundary = BTreeSet::new();
    assert_eq!(
        interior_swings(&rows, &boundary, &poly, true, &mut 1000),
        Some(vec!["s"])
    );
    assert_eq!(
        interior_swings(&rows, &boundary, &poly, false, &mut 1000),
        Some(vec![])
    );
    assert_eq!(
        interior_swings(&rows, &BTreeSet::from(["s"]), &poly, true, &mut 1000),
        Some(vec![])
    );
}

#[test]
fn only_internal_unhosted_swings_put_a_shell_in_question() {
    let at = Point::new;
    let boundary = BTreeSet::from(["outer"]);
    let poly = [at(0., 0.), at(20., 0.), at(20., 20.), at(0., 20.)];
    let door = |id: &str, y: f64| {
        json!({"id":id,"kind":"Door","operation":"Hinged","evidence":"WallGapSwing",
        "swingObservations":[{}],"placementHostWallIds":[],"start":at(1.,y),"end":at(10.,y)})
    };
    let mut rows = [
        door("inside", 4.),
        door("outside", -1.),
        door("outer", 2.),
        door("hosted", 12.),
        door("inside", 4.),
        door("second", 19.),
    ];
    rows[3]["placementHostWallIds"] = json!(["wall"]);
    assert_eq!(
        interior_swings(&rows, &boundary, &poly, false, &mut 1000),
        Some(vec!["inside", "second"])
    );
    assert!(interior_swings(&rows, &boundary, &poly, false, &mut 1).is_none());
    rows[0]["evidence"] = json!("CappedLayeredSwing");
    assert_eq!(
        interior_swings(&rows[..4], &boundary, &poly, true, &mut 1000),
        Some(vec!["inside"])
    );
    assert_eq!(
        interior_swings(&rows[..4], &boundary, &poly, false, &mut 1000),
        Some(vec![])
    );
    rows[3]["placementHostWallIds"] = json!(["left", "right"]);
    rows[3]["placementThreshold"] = json!({"start":at(1.,12.),"end":at(10.,12.)});
    assert_eq!(
        interior_swings(&rows[..4], &boundary, &poly, true, &mut 1000),
        Some(vec!["hosted", "inside"])
    );
    let physical = BTreeSet::from(["outer", "hosted"]);
    assert_eq!(
        interior_swings(&rows[..4], &physical, &poly, true, &mut 1000),
        Some(vec!["inside"])
    );
}

#[test]
fn empty_pocket_with_two_rails_is_not_a_room_or_an_unresolved_void() {
    let (page, _, _) = fixture();
    let points = [
        (0., 0.),
        (50., 0.),
        (50., 2.),
        (50., 4.),
        (0., 4.),
        (0., 2.),
    ];
    let nodes: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| json!({"id":i.to_string(),"position":Point::new(x,y)}))
        .collect();
    let edges:Vec<_>=(0..6).map(|i|{
        let mut row=json!({"startNodeId":i.to_string(),"endNodeId":((i+1)%6).to_string(),"openingIds":[],"wallIds":[]});
        if i==0 || i==3 {
            row["wallIds"]=json!([format!("rail{i}")]);
        }else{
            row["connectionId"]=json!(format!("end{i}"));
            row["connectionKind"]=json!("PocketJambContact");
        }
        row
    }).collect();
    let packet = reconstruct_current(
        &page,
        &json!({"nodes":nodes,"edges":edges}),
        &[],
        true,
        false,
    );
    assert_eq!(packet["rooms"], json!([]));
    assert_eq!(packet["uncertainBoundaries"], json!([]));
    assert_eq!(packet["excludedSliverCount"], 1);
}

#[test]
fn measured_floor_gap_is_reported_for_review_without_synthesizing_a_room() {
    let (mut page, _, _) = fixture();
    let p = Point::new;
    let floor = [p(2., 2.), p(58., 2.), p(58., 58.), p(2., 58.)];
    page.room_annotations.push(
        serde_json::from_value(json!({
            "label":"Room","areaSourceIds":["area"],"anchor":p(30.,30.),"areaSquareMeters":7.,
            "floorFootprint":{"sourceId":"floor","witnessSourceIds":["floor"],"polygon":floor}
        }))
        .unwrap(),
    );
    let points = [p(0., 0.), p(60., 0.), p(60., 60.), p(0., 60.)];
    let nodes: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(i, p)| json!({"id":i.to_string(),"position":p}))
        .collect();
    let mut edges = vec![];
    for i in 0..3 {
        let id = format!("w{i}");
        page.walls.push(crate::model::Wall {
            id: id.clone(),
            page: 1,
            start: points[i],
            end: points[i + 1],
            thickness: 4.,
            source_ids: vec![],
            curve: None,
            requires_review: false,
            body: crate::model::BodyEvidence::FilledBody,
        });
        edges.push(json!({"wallIds":[id],"openingIds":[],"startNodeId":i.to_string(),"endNodeId":(i+1).to_string()}));
    }
    let mut graph = json!({"nodes":nodes,"edges":edges});
    let packet = reconstruct_current(&page, &graph, &[], true, false);
    assert_eq!(packet["rooms"], json!([]));
    assert_eq!(packet["unresolvedFloorEdges"][0]["start"], json!(floor[3]));
    assert_eq!(packet["unresolvedFloorEdges"][0]["end"], json!(floor[0]));
    assert!(
        reconstruct(&page, &graph, &[])
            .get("unresolvedFloorEdges")
            .is_none()
    );
    graph["edges"].as_array_mut().unwrap().pop();
    assert!(
        reconstruct_current(&page, &graph, &[], true, false)
            .get("unresolvedFloorEdges")
            .is_none()
    );
}

#[test]
fn printed_area_comparison_needs_independent_evidence_and_is_scale_invariant() {
    for scale in [0.1, 1000.] {
        let mut rooms: Vec<_> = [10., 11., 10.1, 32.]
            .into_iter()
            .enumerate()
            .map(|(i, area)| {
                json!({"areaDrawingUnitsSquared":area*scale,"printedAreaSquareMeters":10.,
                   "areaSourceIds":[format!("a{i}")]})
            })
            .collect();
        rooms[3]["areaSourceIds"] = json!(["a1"]);
        mark_area_consistency(&mut rooms);
        assert!(rooms.iter().all(|r| r.get("areaConsistency").is_none()));
        rooms[3]["areaSourceIds"] = json!(["distinct"]);
        mark_area_consistency(&mut rooms);
        assert_eq!(rooms[3]["areaConsistency"], "ReviewAreaOutlier");
        assert!(
            rooms[..3]
                .iter()
                .all(|r| r["areaConsistency"] == "WithinPageRange")
        );
    }
}

#[test]
fn long_floor_label_needs_one_matching_source_row_inside_both_polygons() {
    let (mut page, graph, openings) = fixture();
    let p = Point::new;
    let anchor = p(42., 30.);
    let floor = [p(2., 2.), p(58., 2.), p(58., 58.), p(2., 58.)];
    page.room_annotations.push(
        serde_json::from_value(json!({
            "label":null, "labelSourceId":null, "areaSquareMeters":8.,
            "areaSourceIds":["area"], "anchor":anchor, "roomId":null,
            "floorFootprint":{"sourceId":"floor","witnessSourceIds":["floor"],"polygon":floor}
        }))
        .unwrap(),
    );
    let text = |id, value, at| {
        serde_json::from_value(json!({
            "id":id, "layer":"Rooms", "shape":{"kind":"text","value":value,"at":at,"height":4.}
        }))
        .unwrap()
    };
    page.primitives.push(text("area", "8 m²", anchor));
    page.primitives
        .push(text("label", "Shared meeting room", p(20., 25.)));
    let packet = reconstruct(&page, &graph, &openings);
    let first = &packet["rooms"][0];
    assert_eq!(first["label"], "Shared meeting room");
    assert_eq!(first["labelSourceId"], "label");
    assert!(page.room_annotations[0].label.is_none());
    page.primitives
        .push(text("ambiguous", "Meeting room", p(48., 25.)));
    assert!(reconstruct(&page, &graph, &openings)["rooms"][0]["label"].is_null());
}

fn fixture() -> (PageScan, Value, Vec<Value>) {
    let page: PageScan = serde_json::from_value(json!({
        "pageNumber":1,"width":120.,"height":60.,"unitsToMillimeters":null,
        "scaleSource":null,"calibrationSourceIds":[],"primitives":[],"walls":[],
        "openings":[],"nodes":[],"edges":[],"rooms":[],"objects":[],"objectGroups":[],
        "roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
        "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],"gridAxes":[],
            "gridBays":[],"titleFields":[],"annotationBlocks":[],"roomClusters":[],
            "routing":[],"diagnostics":[]},"warnings":[]
    }))
    .unwrap();
    // Two rooms, one shared threshold split at node 7, an outside window,
    // a loose branch in the west room and an unplaced door.
    let points = [
        (0., 0.),
        (60., 0.),
        (120., 0.),
        (120., 60.),
        (60., 60.),
        (0., 60.),
        (60., 20.),
        (60., 30.),
        (60., 40.),
        (15., 0.),
        (35., 0.),
        (15., 8.),
    ];
    let name = |n: usize| format!("n{n}");
    let nodes: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| json!({"id":name(i),"position":Point::new(x,y)}))
        .collect();
    let mut edges: Vec<_> = [
        (0, 9),
        (10, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 5),
        (5, 0),
        (1, 6),
        (8, 4),
        (9, 11),
    ]
    .iter()
    .enumerate()
    .map(|(i, &(a, b))| {
        json!({"startNodeId":name(a),
            "endNodeId":name(b),"wallIds":[format!("w{i}")],"openingIds":[]})
    })
    .collect();
    for (a, b, id) in [(6, 7, "door"), (8, 7, "door"), (9, 10, "window")] {
        edges.push(
            json!({"startNodeId":name(a),"endNodeId":name(b),"wallIds":[],
            "openingIds":[id], "connectionId":id}),
        );
    }
    let openings = vec![
        json!({"id":"door","kind":"Door","start":Point::new(60.,20.),"end":Point::new(60.,40.)}),
        json!({"id":"other","kind":"Door","start":Point::new(20.,15.),"end":Point::new(20.,30.)}),
        json!({"id":"window","kind":"Window","start":Point::new(15.,0.),"end":Point::new(35.,0.)}),
    ];
    (page, json!({"nodes":nodes,"edges":edges}), openings)
}

#[test]
fn threshold_sides_follow_bounded_rooms_and_exclude_windows() {
    let (page, mut graph, openings) = fixture();
    let expected = reconstruct(&page, &graph, &openings);
    let rooms = expected["rooms"].as_array().unwrap();
    assert_eq!(rooms.len(), 2);
    assert!(rooms.iter().all(|r| r["areaDrawingUnitsSquared"] == 3600.));
    assert_eq!(expected["doorConnections"].as_array().unwrap().len(), 2);
    let door = &expected["doorConnections"][0];
    assert_eq!(door["status"], "BetweenRooms");
    assert_eq!(door["roomIds"].as_array().unwrap().len(), 2);
    assert_ne!(door["roomIds"][0], door["roomIds"][1]);
    assert_eq!(
        expected["doorConnections"][1]["status"],
        "NoSupportedThreshold"
    );
    let duplicate = graph["edges"][10].clone();
    let links = graph["edges"].as_array_mut().unwrap();
    links.push(duplicate);
    links.reverse();
    assert_eq!(reconstruct(&page, &graph, &openings), expected);
}

#[test]
fn missing_contact_and_unmeasured_curve_do_not_close_or_imply_exterior() {
    let (page, mut graph, openings) = fixture();
    graph["edges"][3]["curve"] = json!({"radius":80.});
    let packet = reconstruct(&page, &graph, &openings);
    assert_eq!(packet["rooms"].as_array().unwrap().len(), 1);
    assert_eq!(packet["doorConnections"][0]["status"], "OneSided");
    assert_eq!(
        packet["doorConnections"][0]["sides"][1]["kind"],
        "Unresolved"
    );
    graph["edges"].as_array_mut().unwrap().pop(); // window threshold missing
    let packet = reconstruct(&page, &graph, &openings);
    assert_eq!(packet["rooms"], json!([]));
    assert_eq!(packet["doorConnections"][0]["roomIds"], json!([]));
}

#[test]
fn merged_envelopes_and_unannotated_voids_are_not_rooms() {
    let (mut page, mut graph, openings) = fixture();
    graph["edges"].as_array_mut().unwrap().remove(7);
    let packet = reconstruct(&page, &graph, &openings);
    assert_eq!(packet["rooms"], json!([]));
    assert_eq!(packet["uncertainBoundaries"][0]["reason"], "PossibleVoid");
    for (x, name) in [(30., "west"), (90., "east")] {
        page.room_annotations.push(
            serde_json::from_value(json!({
                "label":name, "labelSourceId":name,"areaSquareMeters":10.,
                "areaSourceIds":[name], "anchor":Point::new(x,30.),"roomId":null
            }))
            .unwrap(),
        );
    }
    let packet = reconstruct(&page, &graph, &openings);
    assert_eq!(packet["rooms"], json!([]));
    assert_eq!(
        packet["uncertainBoundaries"][0]["reason"],
        "MultipleAreaAnnotations"
    );
    assert_eq!(packet["uncertainBoundaries"][0]["annotationCount"], 2);
}

#[test]
fn island_is_neither_a_second_room_nor_part_of_the_outer_floor() {
    let (page, mut graph, openings) = fixture();
    for (i, (x, y)) in [(10., 20.), (30., 20.), (30., 40.), (10., 40.)]
        .into_iter()
        .enumerate()
    {
        graph["nodes"].as_array_mut().unwrap().push(json!({
            "id":format!("i{i}"),"position":Point::new(x,y)
        }));
        graph["edges"].as_array_mut().unwrap().push(json!({
            "startNodeId":format!("i{i}"),"endNodeId":format!("i{}",(i+1)%4),
            "wallIds":[format!("island{i}")], "openingIds":[]
        }));
    }
    let packet = reconstruct(&page, &graph, &openings);
    assert_eq!(packet["rooms"].as_array().unwrap().len(), 1);
    assert_eq!(packet["doorConnections"][0]["status"], "OneSided");
    assert!(
        packet["uncertainBoundaries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["reason"] == "NestedBoundary")
    );
}
