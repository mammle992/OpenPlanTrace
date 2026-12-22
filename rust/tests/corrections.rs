use openplantrace_rs::corrections::{MAX_EDITS, apply, apply_for_scan};
use serde_json::{Value, json};

fn sample() -> Value {
    json!({"schemaVersion":"openplantrace.rust.placement.v3","pages":[{"pageNumber":3,
       "width":200.,"height":200.,"barriers":[],"openings":[],
       "wallGraph":{"edges":[],"nodes":[]},"placementRoomReconstruction":{"rooms":[]}}]})
}
fn add(a: [i32; 2], b: [i32; 2]) -> Value {
    json!({"op":"addWall","page":3,"start":{"x":a[0],"y":a[1]},"end":{"x":b[0],"y":b[1]},"thickness":2.})
}
fn opening(a: [i32; 2], b: [i32; 2]) -> Value {
    json!({"op":"addOpening","page":3,"start":{"x":a[0],"y":a[1]},"end":{"x":b[0],"y":b[1]},"kind":"Door"})
}

#[test]
fn exact_replay_preserves_an_open_room_threshold_but_removing_a_wall_breaks_the_face() {
    let p = sample();
    let mut commands = vec![
        add([5, 5], [55, 5]),
        add([55, 5], [55, 55]),
        add([55, 55], [5, 55]),
        add([5, 55], [5, 7]),
        json!({"op":"connect","page":3,"id":"manual:p3:wall:4","side":"end","target":"manual:p3:wall:1","targetSide":"start"}),
        opening([35, 5], [25, 5]),
        json!({"op":"setScale","page":3,"unitsToMillimeters":20.}),
    ];
    let out = apply(&p, &commands).unwrap();
    assert_eq!(out["sourcePlacementSha256"].as_str().unwrap().len(), 64);
    assert_eq!(out["readyForUnattendedPlacement"], false);
    let page = &out["pages"][0];
    let spans = page["barriers"][0]["spans"].as_array().unwrap();
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0]["end"]["x"], 25.);
    assert_eq!(spans[1]["start"]["x"], 35.);
    let room = &page["placementRoomReconstruction"]["rooms"][0];
    assert_eq!(room["areaSquareMeters"], 1.);
    assert_eq!(room["openingIds"][0], "manual:p3:opening:6");
    commands.push(json!({"op":"removeWall","id":"manual:p3:wall:2","page":3}));
    let broken = apply(&p, &commands).unwrap();
    assert_eq!(
        broken["pages"][0]["placementRoomReconstruction"]["rooms"],
        json!([])
    );
    commands.pop();
    assert_eq!(apply(&p, &commands).unwrap(), out);
    assert!(apply(&out, &commands).is_err());
    assert_eq!(p, sample());
}

#[test]
fn reject_crossings_duplicates_and_detached_cuts_even_on_oblique_axes() {
    let w = add([1, 1], [51, 51]);
    for invalid in [
        add([40, 40], [25, 25]),
        opening([30, 10], [10, 30]),
        opening([20, 21], [30, 31]),
        opening([0, 0], [55, 55]),
    ] {
        assert!(
            apply(&sample(), &[w.clone(), invalid.clone()]).is_err(),
            "{invalid}"
        );
    }
    let o = opening([15, 15], [22, 22]);
    let cut = apply(&sample(), &[w.clone(), o.clone()]).unwrap();
    assert_eq!(
        cut["pages"][0]["barriers"][0]["spans"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(apply(&sample(), &[o.clone(), o]).is_err());
}

#[test]
fn input_validation_and_pagination() {
    for edit in [
        json!({"op":"setScale","page":3,"unitsToMillimeters":-5}),
        json!({"op":"setScale","page":1,"unitsToMillimeters":2}),
        json!({"op":"removeWall","page":3,"id":"arbitrary"}),
        json!({"op":"setScale","page":3,"unitsToMillimeters":1,"ready":true}),
        add([0, 5], [0, 5]),
        add([-1, 0], [0, 0]),
    ] {
        assert!(apply(&sample(), &[edit]).is_err());
    }
    assert!(apply(&sample(), &vec![Value::Null; MAX_EDITS + 1]).is_err());
    let mut src = sample();
    let mut q = src["pages"][0].clone();
    q["pageNumber"] = json!(8);
    src["pages"].as_array_mut().unwrap().push(q);
    let out = apply(&src, &[add([10, 10], [20, 20])]).unwrap();
    assert_eq!(out["pages"][1]["barriers"], json!([]));
}

#[test]
fn removing_a_native_door_keeps_the_original_physical_void() {
    let mut src = sample();
    let p = &mut src["pages"][0];
    p["barriers"] = json!([{"wallId":"abc","thickness":2.,"spans":[
        {"start":{"x":0,"y":5},"end":{"x":15,"y":5}},
        {"start":{"x":22,"y":5},"end":{"x":42,"y":5}}]}]);
    p["openings"] =
        json!([{"id":"door","kind":"Door","start":{"x":15,"y":5},"end":{"x":22,"y":5}}]);
    let out = apply(&src, &[json!({"op":"removeOpening","id":"door","page":3})]).unwrap();
    assert_eq!(out["pages"][0]["openings"], json!([]));
    assert_eq!(out["pages"][0]["barriers"], src["pages"][0]["barriers"]);
}

#[test]
fn parallel_stock_may_touch_but_not_overlap() {
    let a = add([10, 10], [90, 10]);
    assert!(apply(&sample(), &[a.clone(), add([90, 11], [10, 11])]).is_err());
    assert!(apply(&sample(), &[a, add([90, 12], [10, 12])]).is_ok());
}

fn measured_turn() -> Value {
    let mut src = sample();
    let p = &mut src["pages"][0];
    let pt = |x, y| json!({"x":x,"y":y});
    let nodes = [pt(90, 10), pt(92, 10), pt(92, 12)];
    let leg = |id, node| json!({"contributesWallMaterial":false,"openingIds":[],"startNodeId":node,"endNodeId":"hub","junctionId":"joint","materialWallIds":[id]});
    let wall = |id, start: Value, end: Value| json!({"wallId":id,"thickness":4.,"requiresReview":false,"spans":[{"start":start,"end":end}]});
    p["barriers"] = json!([
        wall("left", pt(10, 10), nodes[0].clone()),
        wall("down", nodes[2].clone(), pt(92, 80))
    ]);
    p["cornerJunctions"] = json!([{"id":"joint","requiresReview":false,"wallIds":["left","down"],
        "polygon":[pt(90,8),pt(94,8),pt(94,12),pt(90,12)]}]);
    p["wallGraph"] = json!({"nodes":[{"id":"a","position":nodes[0]},{"id":"hub","position":nodes[1]},{"id":"b","position":nodes[2]}],
        "edges":[leg("left","a"),leg("down","b")]});
    src
}

fn assert_turn(src: &Value, result: &Value, retained: bool) {
    let p = &result["pages"][0];
    let legs = p["wallGraph"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["connectionId"] == "joint")
        .count();
    if retained {
        assert_eq!(p["cornerJunctions"], src["pages"][0]["cornerJunctions"]);
        assert_eq!(legs, 2);
    } else {
        assert_eq!(p["cornerJunctions"], json!([]));
        assert_eq!(legs, 0);
    }
}

#[test]
fn internal_cut_keeps_a_measured_bend_but_removing_an_owner_invalidates_both_legs() {
    let src = measured_turn();
    let door = opening([40, 10], [50, 10]);
    let result = apply(&src, std::slice::from_ref(&door)).unwrap();
    assert_turn(&src, &result, true);
    let remove = json!({"op":"removeWall","id":"down","page":3});
    for edits in [vec![door, remove], vec![opening([80, 10], [90, 10])]] {
        assert_turn(&src, &apply(&src, &edits).unwrap(), false);
    }
}

#[test]
fn close_cuts_preserve_the_seated_tip_without_changing_older_replays() {
    let src = measured_turn();
    // The wall is four units thick. A one-unit remnant still seats the whole end face.
    for (end, old, current) in [(86, true, true), (89, false, true), (90, false, false)] {
        let edits = [opening([80, 10], [end, 10])];
        let legacy = apply_for_scan(&src, &edits, "openplantrace.rust.scan.v84").unwrap();
        let result = apply_for_scan(&src, &edits, "openplantrace.rust.scan.v85").unwrap();
        assert_turn(&src, &legacy, old);
        assert_turn(&src, &result, current);
        assert_eq!(apply(&src, &edits).unwrap(), result);
        let p = &result["pages"][0];
        assert_eq!(p["openings"], legacy["pages"][0]["openings"]);
        assert_eq!(p["barriers"], legacy["pages"][0]["barriers"]);
        let spans = p["barriers"][0]["spans"].as_array().unwrap();
        assert_eq!(spans[0]["end"]["x"], 80.);
        assert_eq!(spans.len(), if current { 2 } else { 1 });
        if current {
            assert_eq!(spans[1]["start"]["x"], f64::from(end));
            assert_eq!(spans[1]["end"]["x"], 90.);
        }
    }
}

#[test]
fn the_opposite_end_can_be_cut_even_with_reversed_wall_and_opening_directions() {
    let mut src = measured_turn();
    let p = &mut src["pages"][0];
    let span = &mut p["barriers"][0]["spans"][0];
    *span = json!({"start":span["end"],"end":span["start"]});
    p["cornerJunctions"][0]["polygon"]
        .as_array_mut()
        .unwrap()
        .reverse();
    let mut edits = [opening([89, 10], [80, 10]), opening([25, 10], [10, 10])];
    for _ in 0..2 {
        let result = apply(&src, &edits).unwrap();
        assert_turn(&src, &result, true);
        let spans = &result["pages"][0]["barriers"][0]["spans"];
        assert_eq!(spans[0]["start"]["x"], 90.);
        assert_eq!(spans[0]["end"]["x"], 89.);
        assert_eq!(spans[1]["end"]["x"], 25.);
        edits.reverse();
    }
}

#[test]
fn a_short_remnant_requires_the_full_perpendicular_end_face_and_both_owners() {
    let door = opening([80, 10], [89, 10]);
    for (index, x, y) in [
        (0, 90, 9), // only part of the end face is seated
        (0, 91, 8), // skewed edge
        (1, 89, 8), // polygon folds back into the wall
    ] {
        let mut src = measured_turn();
        src["pages"][0]["cornerJunctions"][0]["polygon"][index] = json!({"x":x,"y":y});
        let result = apply(&src, std::slice::from_ref(&door)).unwrap();
        assert_turn(&src, &result, false);
    }
    let src = measured_turn();
    for change in [
        json!({"op":"removeWall","page":3,"id":"down"}),
        json!({"op":"editWall","page":3,"id":"down","thickness":4.,
               "start":{"x":102,"y":12},"end":{"x":102,"y":80}}),
    ] {
        let result = apply(&src, &[door.clone(), change]).unwrap();
        assert_turn(&src, &result, false);
    }
}

#[test]
fn threshold_must_clear_retained_corner_and_auxiliary_stock() {
    let mut src = measured_turn();
    let door = opening([91, 10], [93, 10]);
    assert!(apply(&src, std::slice::from_ref(&door)).is_err());
    let polygon = src["pages"][0]["cornerJunctions"][0]["polygon"].clone();
    src["pages"][0]["cornerJunctions"] = json!([]);
    for key in ["materialLayers", "junctionMaterial"] {
        let mut placement = src.clone();
        placement["pages"][0]["barriers"][0][key] = json!([{"outline":polygon}]);
        assert!(apply(&placement, std::slice::from_ref(&door)).is_err());
        assert!(apply(&placement, &[opening([91, 9], [91, 1])]).is_err());
        assert!(apply(&placement, &[opening([91, 8], [93, 8])]).is_ok());
    }
}
