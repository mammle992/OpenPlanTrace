//! Reproduce a composite fill, two framed gaps and short branches without
//! relying on private drawings or a particular PDF producer.
use lopdf::{Document, Stream, dictionary};
use openplantrace_rs::{
    export,
    finish_visibility::VisibleStroke,
    input,
    model::{Options, Scan},
    pipeline,
};
use serde_json::Value;

fn scan(later: &str) -> Scan {
    painted("", later, false)
}

fn painted(rail: &str, later: &str, wide: bool) -> Scan {
    layout(rail, later, wide, false)
}

fn layout(rail: &str, later: &str, wide: bool, thin_return: bool) -> Scan {
    let profiles = [
        "30 55 m 70 55 l 70 65 l 40 65 l 40 113 l 90 113 l 90 116 l 40 116 l 40 180 l 30 180 l h",
        "105 55 m 145 55 l 145 65 l 128 65 l 128 102 l 125 102 l 125 65 l 105 65 l h",
        "180 55 m 220 55 l 220 180 l 210 180 l 210 116 l 160 116 l 160 113 l 210 113 l 210 65 l 180 65 l h",
    ];
    let paint = format!(
        "q 1 0 0 -1 0 230 cm 0 G 0.22 w 0.08 g\n{} S\n\
        70 58 35 4 re S 71.5 58 m 71.5 62 l S 103.5 58 m 103.5 62 l S q {rail} 71.5 60 m 103.5 60 l S Q\n\
        145 58 35 4 re S 146.5 58 m 146.5 62 l S 178.5 58 m 178.5 62 l S 146.5 60 m 178.5 60 l S\n\
        {} f\n{later}\nQ",
        profiles.join(" S\n"),
        profiles.join(" f\n")
    );
    // The original center section has returns of 20 and 17, too short
    // to qualify as walls of width 10. Move both frames with their jambs.
    let paint = if wide {
        paint
            .replace("105 ", "99 ")
            .replace("145 ", "151 ")
            .replace("103.5 ", "97.5 ")
            .replace("146.5 ", "152.5 ")
            .replace("35 4 re S", "29 4 re S")
    } else {
        paint
    };
    let paint = if thin_return {
        paint.replace(
            "90 116 l 40 116 l 40 180 l 30 180 l h",
            "90 116 l 30 116 l h",
        )
    } else {
        paint
    };
    let mut pdf = Document::with_version("1.7");
    let tree = pdf.new_object_id();
    let stream = pdf.add_object(Stream::new(dictionary! {}, paint.into_bytes()));
    let page = pdf.add_object(dictionary! {
        "Type" => "Page", "Parent" => tree,
        "Resources" => dictionary! {"ExtGState" => dictionary! {
            "NormalInk" => dictionary! {"BM"=>"Normal", "CA"=>1},
            "ScreenInk" => dictionary! {"BM"=>"Screen", "CA"=>1},
            "TransparentInk" => dictionary! {"CA"=>0.1},
        }},
        "MediaBox" => vec![0.into(),0.into(),280.into(),230.into()], "Contents" => stream
    });
    pdf.objects.insert(
        tree,
        dictionary! {"Type"=>"Pages", "Kids"=>vec![page.into()], "Count"=>1}.into(),
    );
    let root = pdf.add_object(dictionary! {"Type"=>"Catalog", "Pages"=>tree});
    pdf.trailer.set("Root", root);
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    let doc = input::load_bytes(input::DrawingFormat::Pdf, &bytes).unwrap();
    let scan = pipeline::scan_document(doc, &Options::default(), None, true).unwrap();
    export::validate(&scan).unwrap();
    scan
}

fn sections(scan: &Scan) -> &[VisibleStroke] {
    &scan.pages[0]
        .finish_visibility
        .as_ref()
        .unwrap()
        .profile_sections
}

fn joints(scan: &Scan) -> &[VisibleStroke] {
    scan.pages[0]
        .finish_visibility
        .as_ref()
        .unwrap()
        .profile_junctions
        .as_deref()
        .unwrap()
}

fn empty(scan: &Scan) {
    assert!(sections(scan).is_empty());
    let page = &export::placement(scan)["pages"][0];
    assert_eq!(page["barriers"].as_array().unwrap().len(), 0);
    assert!(page["cornerJunctions"].as_array().is_none_or(Vec::is_empty));
}

#[test]
fn an_invisible_rail_never_certifies_an_opening() {
    assert_eq!(sections(&painted("/NormalInk gs", "", false)).len(), 10);
    for rail in ["/ScreenInk gs", "/TransparentInk gs", "0.97 G"] {
        empty(&painted(rail, "", false));
    }
}

#[test]
fn painted_profiles_distinguish_dark_ink_from_a_local_eraser() {
    let original = scan("");
    assert_eq!(sections(&original).len(), 10);
    let dark = scan("0 G 1 w 25 105 m 50 105 l S");
    assert_eq!(sections(&dark), sections(&original));
    assert_eq!(joints(&dark), joints(&original));
    let mut intact = sections(&original).to_vec();
    intact.retain(|s| !(s.start.x == 35. && s.start.y == 65.));
    assert_eq!(intact.len(), 9);
    for mask in [
        "1 G 1 w 25 105 m 50 105 l S",
        "0.97 G 1 w 25 105 m 50 105 l S",
        "1 g 32 90 4 5 re f",
    ] {
        let erased = scan(mask);
        assert_eq!(sections(&erased), intact, "{mask}");
        let page = &export::placement(&erased)["pages"][0];
        assert_eq!(material_count(page, [35., 105.]), 0, "{mask}");
        for s in &intact {
            assert_eq!(
                material_count(
                    page,
                    [(s.start.x + s.end.x) / 2., (s.start.y + s.end.y) / 2.]
                ),
                1,
                "{mask}"
            );
        }
    }
}

#[test]
fn a_remote_interior_knockout_keeps_the_frame_but_never_its_erased_stock() {
    let original = scan("");
    assert_eq!(original.pages[0].openings.len(), 2);
    for (mask, sample) in [
        ("1 g 32 90 4 5 re f", [35., 92.]),
        ("1 g 212 83 2 3 re f", [213., 85.]),
    ] {
        let erased = scan(mask);
        let openings = &erased.pages[0].openings;
        assert_eq!(openings, &original.pages[0].openings, "{mask}");
        assert!(
            openings
                .iter()
                .all(|o| o.requires_review && o.host_wall_ids.is_empty())
        );
        let page = &export::placement(&erased)["pages"][0];
        assert_eq!(material_count(page, sample), 0, "{mask}");
        assert_eq!(sections(&erased).len() + 1, sections(&original).len());
    }
}

#[test]
fn a_mask_on_a_face_or_reveal_still_withholds_the_affected_frame() {
    for mask in [
        "1 g 30 83 2 3 re f",
        "1 g 30 84 10 3 re f",
        "1 g 67 58 2 4 re f",
        "1 g 32 88 2 3 re f 32 95 2 3 re f",
    ] {
        let erased = scan(mask);
        assert!(
            erased.pages[0].openings.iter().all(|o| o.start.x > 105.),
            "{mask}"
        );
    }
}

#[test]
fn an_erased_window_rail_cannot_support_the_chain() {
    for mask in [
        "1 g 85 58 4 4 re f",
        "q 85 58 4 4 re W n /Shade sh Q",
        "1 G 0 w 88 54 m 88 70 l S",
        "1 G 1 w 88 54 m 88 70 l S",
    ] {
        empty(&scan(mask));
    }
    let remote = scan("q 85 145 4 4 re W n /Shade sh Q");
    assert_eq!(sections(&remote).len(), 10);
    assert_eq!(remote.pages[0].openings.len(), 2);
}

fn xy(p: &Value) -> [f64; 2] {
    [p["x"].as_f64().unwrap(), p["y"].as_f64().unwrap()]
}

// Probe the exported physical solids independently from the paint ledger.
// Axis-aligned span footprints have square, flush ends.
fn material_count(page: &Value, [x, y]: [f64; 2]) -> usize {
    let mut count = 0;
    for b in page["barriers"].as_array().unwrap() {
        let half = b["thickness"].as_f64().unwrap() * 0.5;
        for span in b["spans"].as_array().unwrap() {
            let [l, t] = xy(&span["start"]);
            let [r, d] = xy(&span["end"]);
            let (dx, dy) = if l == r {
                (half, 0.)
            } else {
                assert_eq!(t, d);
                (0., half)
            };
            count += usize::from(
                l.min(r) - dx < x && x < l.max(r) + dx && t.min(d) - dy < y && y < t.max(d) + dy,
            );
        }
    }
    for joint in page["cornerJunctions"].as_array().into_iter().flatten() {
        let vertices = joint["polygon"].as_array().unwrap();
        if vertices.is_empty() {
            continue;
        }
        assert_eq!(vertices.len(), 4);
        let [l, t] = xy(&vertices[0]);
        let [r, d] = xy(&vertices[2]);
        count += usize::from(l.min(r) < x && x < l.max(r) && t.min(d) < y && y < t.max(d));
    }
    count
}

// A single long edge can cross a missing joint without any node inside it.
fn graph_at(page: &Value, [x, y]: [f64; 2]) -> bool {
    let graph = &page["wallGraph"];
    let at = |id: &Value| {
        let node = graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| &n["id"] == id)
            .unwrap();
        xy(&node["position"])
    };
    graph["edges"].as_array().unwrap().iter().any(|e| {
        let [a, b] = at(&e["startNodeId"]);
        let [c, d] = at(&e["endNodeId"]);
        let cross = (c - a) * (y - b) - (d - b) * (x - a);
        cross.abs() < 1e-8
            && (a.min(c)..=a.max(c)).contains(&x)
            && (b.min(d)..=b.max(d)).contains(&y)
    })
}

fn check_cells(scan: &Scan, erased: Option<[f64; 2]>, wide: bool) {
    let mut centers = vec![[35., 60.], [215., 60.], [35., 114.5], [215., 114.5]];
    if wide {
        centers.push([126.5, 60.]);
    }
    let page = &export::placement(scan)["pages"][0];
    assert_eq!(sections(scan).len(), if wide { 11 } else { 10 });
    assert_eq!(
        joints(scan).len(),
        centers.len() - usize::from(erased.is_some())
    );
    for pos in centers {
        let present = Some(pos) != erased;
        let in_ledger = joints(scan)
            .iter()
            .filter(|s| [(s.start.x + s.end.x) * 0.5, (s.start.y + s.end.y) * 0.5] == pos)
            .count();
        assert_eq!(in_ledger, usize::from(present), "ledger at {pos:?}");
        assert_eq!(
            material_count(page, pos),
            usize::from(present),
            "coverage at {pos:?}"
        );
        assert_eq!(graph_at(page, pos), present, "topology at {pos:?}");
    }
    for x in [85., 165.] {
        assert_eq!(material_count(page, [x, 60.]), 0);
    }
}

#[test]
fn short_stock_is_one_solid_between_frames_and_never_spans_a_knockout() {
    let intact = scan("");
    let placement = export::placement(&intact);
    let page = &placement["pages"][0];
    assert_eq!(intact.pages[0].openings.len(), 2);
    for x in [105.01, 124., 126.5, 128.5, 144.99] {
        assert_eq!(material_count(page, [x, 60.]), 1);
        assert!(graph_at(page, [x, 60.]));
    }
    for x in [70.01, 85., 104.99, 145.01, 160., 179.99] {
        assert_eq!(material_count(page, [x, 60.]), 0);
    }
    for mask in [
        "1 g 111 56 2 1 re f",
        "1 g 126 58 1 4 re f",
        "1 G 0 w 134 58 m 134 61 l S",
        "/ScreenInk gs 0 G 1 w 134 58 m 134 61 l S",
        "1 g 126 74 1 3 re f",
    ] {
        let masked = scan(mask);
        let placement = export::placement(&masked);
        let page = &placement["pages"][0];
        for x in [111., 126.5, 134.] {
            assert_eq!(material_count(page, [x, 60.]), 0, "{mask}");
        }
    }
}

#[test]
fn framed_profile_gaps_are_grounded_in_each_visible_joint() {
    let original = scan("");
    check_cells(&original, None, false);
    for (pos, mask) in [
        ([35., 114.5], "1 g 32 114 6 1 re f"),
        ([35., 114.5], "1 G 0.5 w 32 114.5 m 38 114.5 l S"),
        ([35., 60.], "1 g 33 58 4 4 re f"),
        ([35., 60.], "1 G 1 w 32 60 m 38 60 l S"),
    ] {
        let erased = scan(mask);
        assert_eq!(
            sections(&erased),
            sections(&original),
            "mask touched an arm: {mask}"
        );
        check_cells(&erased, Some(pos), false);
    }
}

#[test]
fn both_short_flanks_must_qualify_before_filling_the_middle_tee() {
    let intact = painted("", "", true);
    check_cells(&intact, None, true);
    let erased = painted("", "1 g 126 58 1 4 re f", true);
    assert_eq!(sections(&erased), sections(&intact));
    check_cells(&erased, Some([126.5, 60.]), true);
}

#[test]
fn only_unambiguous_opaque_dark_insets_preserve_existing_material() {
    for paint in [
        "0.08 g 32 114 6 1 re f",
        "0.33 g 32 114 6 1 re f",
        "0.15 0.15 0.15 rg 32 114 6 1 re f",
    ] {
        check_cells(&scan(paint), None, false);
    }
    for paint in [
        "0.8 g 32 114 6 1 re f",
        "0.1 0.05 0.05 rg 32 114 6 1 re f",
        "/ScreenInk gs 0.08 g 32 114 6 1 re f",
        "1 g 32 114 6 1 re f 0.08 g 32 114 6 1 re f",
        "0.08 g 32 114 6 1 re f 1 g 34 114 2 1 re f",
    ] {
        check_cells(&scan(paint), Some([35., 114.5]), false);
    }
}

#[test]
fn an_unequal_return_has_one_rectangle_and_two_nonmaterial_legs() {
    let scan = layout("", "", false, true);
    let packet = export::placement(&scan);
    let page = &packet["pages"][0];
    let graph = &page["wallGraph"];
    let center = [35., 114.5];
    let turn = page["cornerJunctions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| {
            let [x, y] = xy(&c["polygon"][0]);
            let [r, b] = xy(&c["polygon"][2]);
            [(x + r) / 2., (y + b) / 2.] == center
        })
        .unwrap();
    let [x, y] = xy(&turn["polygon"][0]);
    let [r, b] = xy(&turn["polygon"][2]);
    assert_eq!([(x - r).abs(), (y - b).abs()], [10., 3.]);
    assert_eq!(material_count(page, center), 1);
    let pos = |id: &Value| {
        xy(&graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == *id)
            .unwrap()["position"])
    };
    let tips: Vec<_> = graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["junctionId"] == turn["id"])
        .map(|e| {
            assert_eq!(e["contributesWallMaterial"], false);
            let a = pos(&e["startNodeId"]);
            let b = pos(&e["endNodeId"]);
            if a == center {
                b
            } else {
                assert_eq!(b, center);
                a
            }
        })
        .collect();
    assert_eq!(tips.len(), 2);
    assert!(tips.contains(&[35., 113.]) && tips.contains(&[40., 114.5]));
    let erased = layout("", "1 g 34 114 2 1 re f", false, true);
    let page = &export::placement(&erased)["pages"][0];
    assert_eq!(material_count(page, center), 0);
    assert!(!graph_at(page, center));
}

#[test]
fn junction_ledger_cannot_be_downgraded_forged_or_detached_from_placement() {
    let original = scan("");
    let mut old = original.clone();
    old.schema_version = "openplantrace.rust.scan.v82".into();
    assert!(export::validate(&old).is_err());
    for change in 0..5 {
        let mut altered = original.clone();
        let ledger = &mut altered.pages[0]
            .finish_visibility
            .as_mut()
            .unwrap()
            .profile_junctions;
        let cells = ledger.as_mut().unwrap();
        match change {
            0 => cells[0].width += 0.25,
            1 => cells.push(cells[0].clone()),
            2 => cells.swap(0, 1),
            3 => cells.clear(),
            _ => *ledger = None,
        }
        assert!(
            export::validate(&altered).is_err(),
            "accepted alteration {change}"
        );
    }
}

#[test]
fn an_unsafe_later_pen_cannot_be_ignored_based_on_its_color() {
    // Keep the same dark stroke color, path and width. Only the PDF paint
    // state changes. An unverified overlay crossing one of the two required
    // rails must withhold the chain and its generated opening observations.
    for width in ["0", "1"] {
        let over = |state: &str| scan(&format!("q /{state} gs 0 G {width} w 88 54 m 88 70 l S Q"));
        let normal = over("NormalInk");
        assert_eq!(sections(&normal).len(), 10);
        assert_eq!(normal.pages[0].openings.len(), 2);
        for state in ["ScreenInk", "TransparentInk"] {
            let masked = over(state);
            empty(&masked);
            assert!(masked.pages[0].openings.is_empty(), "{state} {width}");
        }
    }
}
