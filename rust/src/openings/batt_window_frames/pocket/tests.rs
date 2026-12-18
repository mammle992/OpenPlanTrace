use super::*;
use serde_json::json;

fn sample() -> PageScan {
    let mut page: PageScan = serde_json::from_value(json!({
        "pageNumber":1,"width":200.,"height":120.,"calibrationSourceIds":[],
        "primitives":[],"walls":[],"openings":[],"nodes":[],"edges":[],
        "rooms":[],"objects":[],"objectGroups":[],"roomConnections":[],
        "drawingFeatures":[],"roomAnnotations":[],"warnings":[],
        "semantics":crate::semantics::PageSemantics::default()
    }))
    .unwrap();
    let at = |x, y| Point::new(50. + x, 60. + y);
    let mut add = |shape, width| {
        page.primitives.push(Primitive {
            id: format!("pdf:ink:{}", page.primitives.len()),
            layer: Some("Interior Walls".into()),
            layer_category_override: Some(crate::layers::LayerCategory::Wall),
            stroke_width: width,
            shape,
        });
    };
    for (x, y, u, v, w) in [
        (4., 1., 35., 1., 0.1),
        (4., -1., 35., -1., 0.1),
        (4., 0., 35., 0., 0.1),
        (4., -1., 4., 1., 0.1),
        (35., 1., 35., -1., 0.1),
        (37., 1.25, 74., 1.25, 0.1),
        (37., -1.25, 74., -1.25, 0.1),
        (74., 1.25, 74., -1.25, 0.1),
        (37., 2.5, 76., 2.5, 0.1),
        (37., -2.5, 76., -2.5, 0.1),
        (76., 2.5, 76., -2.5, 0.1),
        (-6., -4., -6., 4., 0.5),
        (38., -4., 38., -2.5, 0.5),
        (38., 2.5, 38., 4., 0.5),
    ] {
        add(
            Shape::Line {
                start: at(x, y),
                end: at(u, v),
            },
            Some(w),
        );
    }
    for (text, y) in [("ID-2", 8.), ("17x21", 12.)] {
        add(
            Shape::Text {
                at: at(18., y),
                height: 2.,
                value: text.into(),
            },
            None,
        );
    }
    let o = Opening {
        id: "glass".into(),
        page: 1,
        kind: OpeningKind::Window,
        operation: "Fixed".into(),
        host_wall_id: "review".into(),
        host_wall_ids: vec!["review".into()],
        start: at(40., -4.),
        end: at(0., -4.),
        hinge: None,
        swing_observations: vec![],
        source_ids: page.primitives[..5].iter().map(|p| p.id.clone()).collect(),
        evidence: OpeningEvidence::FiniteWindowAssembly,
        requires_review: true,
        physical_jambs: None,
    };
    page.semantics.routing.push(routing(&o));
    page.openings.push(o);
    page
}

#[test]
fn nested_tracks_recover_the_passage_only_and_replay_the_original_glass() {
    let mut p = sample();
    let before = p.openings[0].clone();
    apply(&mut p).unwrap();
    let door = &p.openings[0];
    assert_eq!(door.kind, OpeningKind::Door);
    assert_eq!(door.start, Point::new(44., 60.));
    assert_eq!(door.end, Point::new(88., 60.));
    assert!(exact(&p.semantics.routing[0], door));
    assert_eq!(p.pocket_glazing_observations, [before.clone()]);
    let mut page = Cow::Borrowed(&p);
    assert!(rewind(&mut page, false).is_err());
    rewind(&mut page, true).unwrap();
    assert_eq!(page.openings[0], before);
    assert!(exact(&page.semantics.routing[0], &before));
    assert!(page.pocket_glazing_observations.is_empty());
    p.openings[0].end.x += 1.;
    p.semantics.routing[0] = routing(&p.openings[0]);
    assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
}

#[test]
fn incomplete_track_split_jamb_or_signage_cannot_turn_glazing_into_a_door() {
    let before = sample();
    for i in 0..before.primitives.len() {
        let mut p = before.clone();
        p.primitives.remove(i);
        apply(&mut p).unwrap();
        assert_eq!(before.openings, p.openings, "missing ink {i}");
    }
    let mut p = before.clone();
    p.primitives.push(Primitive {
        id: "pdf:image".into(),
        layer: None,
        layer_category_override: None,
        stroke_width: None,
        shape: Shape::Image {
            min: Point::new(55., 62.),
            max: Point::new(61., 65.),
        },
    });
    apply(&mut p).unwrap();
    assert_eq!(before.openings, p.openings);
}
