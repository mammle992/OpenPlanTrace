//! Independent, layerless in-memory vector drawing. The open doorway and
//! inset window share no wall stock, even after compact replay and rotation.
use lopdf::{Document, Stream, dictionary};
use openplantrace_rs::{
    compact, export, input,
    model::{OpeningEvidence, OpeningKind, Options, Scan},
    pipeline,
    placement::{WallReason, WallStatus, connections},
};
fn drawing(turn: i32, scale: f64, signed: bool, detail: bool) -> Scan {
    let mut pdf = Document::with_version("1.7");
    let tree = pdf.new_object_id();
    let mut ink = format!("q {scale} 0 0 {scale} 0 0 cm 0 G 0.6 w\n");
    for (x, y, u, v) in [
        (30, 25, 110, 25),
        (30, 35, 110, 35),
        (110, 25, 110, 35),
        (190, 25, 330, 25),
        (190, 35, 330, 35),
        (190, 25, 190, 35),
        (25, 30, 25, 250),
        (35, 30, 35, 250),
        (325, 30, 325, 250),
        (335, 30, 335, 250),
        (30, 245, 235, 245),
        (30, 255, 235, 255),
        (235, 245, 235, 255),
        (290, 245, 330, 245),
        (290, 255, 330, 255),
        (290, 245, 290, 255),
    ] {
        ink.push_str(&format!("{x} {y} m {u} {v} l S\n"));
    }
    if detail {
        // Aligned casework on opposing walls. Neither a matching gap nor
        // an end cap is independent evidence of a doorway here.
        ink.push_str("30 126 m 84 126 l S 30 134 m 84 134 l S 84 126 m 84 134 l S\n");
        ink.push_str("330 126 m 276 126 l S 330 134 m 276 134 l S 276 126 m 276 134 l S\n");
        ink.push_str("0.2 w 48 126 m 48 134 l S 66 126 m 66 134 l S 294 126 m 294 134 l S 312 126 m 312 134 l S\n");
    }
    ink.push_str("0.25 w 235 247 m 290 247 l S 235 250 m 290 250 l S 235 253 m 290 253 l S\n");
    if signed {
        ink.push_str("110 30 m 130 54 l 150 30 l 170 54 l 190 30 l S\n");
    }
    ink.push_str("Q");
    let stream = pdf.add_object(Stream::new(dictionary! {}, ink.into_bytes()));
    let page=pdf.add_object(dictionary!{
        "Type"=>"Page", "Parent"=>tree, "Rotate"=>turn, "Contents"=>stream, "Resources"=>dictionary!{},
        "MediaBox"=>vec![0.into(),0.into(),(360.*scale).into(),(280.*scale).into()]
    });
    pdf.objects.insert(
        tree,
        dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}.into(),
    );
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
    pdf.trailer.set("Root", catalog);
    let mut bytes = vec![];
    pdf.save_to(&mut bytes).unwrap();
    let doc = input::load_bytes(input::DrawingFormat::Pdf, &bytes).unwrap();
    pipeline::scan_document(doc, &Options::default(), None, true).unwrap()
}

#[test]
fn signed_cut_network_survives_rotation_and_scale_without_the_shelf() {
    for (turn, scale) in [(0, 1.), (90, 0.5), (180, 1.25), (270, 3.)] {
        let scan = drawing(turn, scale, true, true);
        export::validate(&scan).unwrap();
        let p = &scan.pages[0];
        assert_eq!(p.walls.len(), 6);
        assert!(p.placement_decisions.as_ref().unwrap().iter().all(|d|
            d.status==WallStatus::Ready && d.reason==WallReason::PairedWallNetwork));
        assert_eq!(p.openings.len(), 2);
        assert!(
            p.openings
                .iter()
                .any(|o| o.kind == OpeningKind::Window && o.operation == "Glazed")
        );
        assert!(
            p.openings
                .iter()
                .any(|o| o.kind == OpeningKind::Door && o.operation == "Folding")
        );
        for o in &p.openings {
            assert_eq!(o.evidence, OpeningEvidence::PairedWallGap);
            assert_eq!(o.host_wall_ids.len(), 2);
            assert!(p.walls.iter().all(|w| o.interval_on(w).is_none()));
        }
        assert_eq!(p.rooms.len(), 1);
        assert!((p.rooms[0].area - 300. * 220. * scale * scale).abs() < 0.05);
        let graph = connections::build(p).unwrap();
        assert_eq!(graph, *p.exterior_connections.as_ref().unwrap());
        assert!(graph.uncertain_gaps.is_empty());
        let v = export::placement(&scan);
        let page = &v["pages"][0];
        assert_eq!(page["barriers"].as_array().unwrap().len(), 6);
        assert_eq!(
            page["placementRoomReconstruction"]["rooms"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let restored: Scan =
            serde_json::from_value(compact::decode(&compact::encode(&scan).unwrap()).unwrap())
                .unwrap();
        export::validate(&restored).unwrap();
        assert_eq!(v, export::placement(&restored));
    }
}
#[test]
fn unsigned_geometry_cannot_authorize_the_network() {
    let scan = drawing(0, 1., false, false);
    export::validate(&scan).unwrap();
    assert!(
        !scan.pages[0]
            .placement_decisions
            .iter()
            .flatten()
            .any(|d| d.reason == WallReason::PairedWallNetwork)
    );
}

#[test]
fn replay_rejects_changed_sources_jambs_membership_and_room_boundaries() {
    let good = drawing(0, 1., true, false);
    export::validate(&good).unwrap();
    let edits: [fn(&mut Scan); 9] = [
        |s| s.pages[0].primitives[0].stroke_width = None,
        |s| s.pages[0].walls[0].end.x += 1.,
        |s| s.pages[0].openings[0].end.x += 1.,
        |s| s.pages[0].openings[0].host_wall_ids.clear(),
        |s| s.pages[0].rooms[0].polygon[0].y -= 0.01,
        |s| s.pages[0].room_connections.clear(),
        |s| s.pages[0].placement_decisions.as_mut().unwrap().clear(),
        |s| {
            s.pages[0]
                .exterior_connections
                .as_mut()
                .unwrap()
                .edges
                .clear()
        },
        |s| s.schema_version = "openplantrace.rust.scan.v73".into(),
    ];
    for (index, edit) in edits.into_iter().enumerate() {
        let mut bad = good.clone();
        edit(&mut bad);
        assert!(
            export::validate(&bad).is_err(),
            "alteration {index} was accepted"
        );
    }
}
