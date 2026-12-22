use super::*;

fn unassigned() -> Value {
    let mut page = sample();
    page["wallGraph"]["edges"]
        .as_array_mut()
        .unwrap()
        .truncate(3);
    page["openings"] = json!([
        {"id":"d","kind":"Door","operation":"Hinged","evidence":"BoxedLeafSwing",
         "sourceIds":["body-a","leaf","body-b"],"start":p(10.),"end":p(15.),
         "hostWallId":"","hostWallIds":[],"placementHostWallIds":[]},
        {"id":"w","kind":"Window","operation":"Unknown","evidence":"RecessedGlazingFrame",
         "sourceIds":["body-c","frame","body-b"],"start":p(35.),"end":p(27.),
         "hostWallId":"","hostWallIds":[],"placementHostWallIds":[]}
    ]);
    page
}

fn links(page: &Value, work: usize) -> Vec<Value> {
    let original = reconstruct(page);
    let mut packet = original.clone();
    let data = Evidence::load(page, &mut vec![]);
    review_links::append(page, &data, &[], &mut packet, work);
    let found = packet.as_object_mut().unwrap().remove("reviewJambLinks");
    assert_eq!(packet, original);
    found
        .map(|v| v.as_array().unwrap().clone())
        .unwrap_or_default()
}

#[test]
fn free_jambs_work_in_both_directions_without_making_cuts() {
    let page = unassigned();
    let pair = links(&page, 10000);
    assert_eq!(pair.len(), 2);
    for (link, (a, b)) in pair.iter().zip([("a", "b"), ("c", "b")]) {
        assert_eq!(link["jambs"][0]["wallId"], a);
        assert_eq!(link["jambs"][1]["wallId"], b);
        assert_eq!(link["commonDepth"], 2.);
        assert_eq!(link["requiresReview"], true);
        assert_eq!(link["contributesWallMaterial"], false);
    }
    assert_eq!(pair, links(&page, 10000));
    assert!(links(&page, 0).is_empty());
}

#[test]
fn scale_rotation_translation_and_input_order_do_not_decide_the_pair() {
    for scale in [0.125, 1., 8.] {
        for degrees in [0.0_f64, 17., 90., 182.] {
            let (s, c) = degrees.to_radians().sin_cos();
            let transform = |v: &mut Value| {
                let x = v["x"].as_f64().unwrap() * scale;
                *v = json!(Point::new(c * x + 33., s * x - 73.));
            };
            let mut page = unassigned();
            for n in page["wallGraph"]["nodes"].as_array_mut().unwrap() {
                transform(&mut n["position"]);
            }
            for b in page["barriers"].as_array_mut().unwrap() {
                b["thickness"] = json!(2. * scale);
                for k in ["start", "end"] {
                    transform(&mut b["spans"][0][k]);
                }
            }
            for o in page["openings"].as_array_mut().unwrap() {
                for k in ["start", "end"] {
                    transform(&mut o[k]);
                }
            }
            for k in ["barriers", "openings"] {
                page[k].as_array_mut().unwrap().reverse();
            }
            let found = links(&page, 10000);
            assert_eq!(found.len(), 2, "scale {scale}, degrees {degrees}");
            for link in found {
                let owner = if link["openingId"] == "d" { "a" } else { "c" };
                assert_eq!(link["jambs"][0]["wallId"], owner);
                assert_eq!(link["jambs"][1]["wallId"], "b");
            }
        }
    }
}

#[test]
fn retain_the_original_axis_when_only_a_rounding_residual_separates_it_from_the_jamb() {
    let mut page = unassigned();
    for y in [0.0001, 0.05] {
        for k in ["start", "end"] {
            page["openings"][0][k]["y"] = json!(y);
        }
        let out = links(&page, 10000);
        if y < 0.001 {
            assert_eq!(out.len(), 2);
            assert_eq!(out[0]["start"]["y"], y);
            assert_eq!(out[0]["jambs"][0]["tip"]["y"], 0.);
        } else {
            assert_eq!(out.len(), 1);
            assert_eq!(out[0]["openingId"], "w");
        }
    }
}

#[test]
fn decline_nonmatching_owners_and_weak_or_ambiguous_observations() {
    for (key, replacement) in [
        ("/openings/0/sourceIds", json!(["body-b", "leaf"])),
        ("/openings/0/evidence", json!("Slab")),
        ("/openings/0/hostWallIds", json!(["a"])),
        ("/openings/0/placementHostWallIds", json!(["b"])),
        ("/openings/0/hostWallId", json!("a")),
        ("/barriers/0/thickness", json!(2.1)),
        ("/barriers/0/spans/0/start", json!(p(9.))),
        ("/barriers/0/spans/0/start", json!(Point::new(10., 10.))),
        ("/wallGraph/nodes/0/position", json!(p(10.))),
    ] {
        let mut page = unassigned();
        *page.pointer_mut(key).unwrap() = replacement;
        assert!(
            links(&page, 10000).iter().all(|v| v["openingId"] != "d"),
            "{key}"
        );
    }
}

#[test]
fn reject_an_occupied_terminal_or_a_competing_cut_even_when_threshold_was_moved() {
    let mut page = unassigned();
    page["wallGraph"]["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "startNodeId":"1","endNodeId":"0","contributesWallMaterial":false
        }));
    assert_eq!(links(&page, 10000)[0]["openingId"], "w");
    for (x, y) in [(12., 45.), (45., 12.)] {
        let mut page = unassigned();
        page["openings"].as_array_mut().unwrap().push(json!({
            "id":"other","kind":"Door","start":p(x),"end":p(x+1.),
            "placementThreshold":{"start":p(y),"end":p(y+1.)}
        }));
        assert!(links(&page, 10000).iter().all(|v| v["openingId"] != "d"));
    }
}

#[test]
fn full_aperture_includes_material_at_the_face_even_when_the_axis_is_clear() {
    let mut page = unassigned();
    let tile = json!([
        Point::new(12., 0.9),
        Point::new(13., 0.9),
        Point::new(13., 2.),
        Point::new(12., 2.)
    ]);
    page["materialTiles"] = json!([{"outline":tile}]);
    let out = links(&page, 10000);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0]["openingId"], "w");
}
