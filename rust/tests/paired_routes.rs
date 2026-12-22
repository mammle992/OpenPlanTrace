//! End-to-end route witnesses. The second apartment and the framed inset
//! use the same ink as the first, so a pen or layer shortcut cannot pass.
use lopdf::{Document, Stream, dictionary};
use openplantrace_rs::{
    compact, export, input,
    model::{OpeningKind, Options, Scan},
    pipeline,
    placement::{WallReason, WallStatus},
};
use std::fmt::Write as _;

#[derive(Clone, Copy)]
enum Detail {
    None,
    Signed,
    Unsigned,
    Inset,
    Benches,
    AttachedBenches,
    Crossing,
    Logo,
    Touching,
    Inside,
}

fn plan(x: usize, door: bool) -> String {
    let mut s = format!("q 1 0 0 1 {x} 0 cm 0.62 w 0 G\n");
    for (y, a, b) in [
        (41, 50, 148),
        (41, 218, 357),
        (257, 50, 251),
        (257, 298, 357),
    ] {
        for v in [y, y + 12] {
            writeln!(s, "{a} {v} m {b} {v} l S").unwrap();
        }
    }
    for q in [44, 56, 351, 363] {
        writeln!(s, "{q} 47 m {q} 263 l S").unwrap();
    }
    for (q, y) in [(148, 41), (218, 41), (251, 257), (298, 257)] {
        writeln!(s, "{q} {y} m {q} {} l S", y + 12).unwrap();
    }
    s.push_str("0.23 w\n");
    for y in [260, 263, 266] {
        writeln!(s, "251 {y} m 298 {y} l S").unwrap();
    }
    if door {
        s.push_str("148 47 m 165.5 67 l 183 47 l 200.5 67 l 218 47 l S\n");
    }
    s.push_str("Q\n");
    s
}

fn scan(detail: Detail, turn: i32, scale: f64, total: Option<usize>) -> Scan {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let mut ink = format!("q {scale} 0 0 {scale} 0 0 cm\n");
    ink.push_str(&plan(0, true));
    let mut resources = dictionary! {};
    match detail {
        Detail::Signed | Detail::Unsigned | Detail::Crossing => {
            ink.push_str(&plan(413, !matches!(detail, Detail::Unsigned)));
            if matches!(detail, Detail::Crossing) {
                // A dimension line prevents proof of an empty separator.
                ink.push_str("0.16 w 100 20 m 763 20 l S\n");
            }
        }
        Detail::Inset | Detail::Benches | Detail::AttachedBenches => {
            ink.push_str("0.62 w\n");
            let n = if matches!(detail, Detail::Inset) {
                1
            } else {
                3
            };
            for i in 0..n {
                writeln!(ink, "q 1 0 0 1 0 {} cm", i * 73).unwrap();
                for x in [548, 556, 668, 676] {
                    writeln!(ink, "{x} 50 m {x} 103 l S").unwrap();
                }
                for y in [46, 54, 99, 107] {
                    writeln!(ink, "552 {y} m 672 {y} l S").unwrap();
                }
                ink.push_str("Q\n");
            }
            if matches!(detail, Detail::AttachedBenches) {
                ink.push_str("0.16 w 357 50 m 548 50 l S\n");
            }
        }
        Detail::Logo | Detail::Touching | Detail::Inside => {
            let image = doc.add_object(Stream::new(
                dictionary! {
                    "Type"=>"XObject","Subtype"=>"Image","Width"=>4,"Height"=>4,
                    "ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8
                },
                vec![241; 4 * 4 * 3],
            ));
            resources.set("XObject", dictionary! {"Stamp"=>image});
            let x = match detail {
                Detail::Logo => 570,
                Detail::Touching => 24, // right edge at x=44, the printed face
                _ => 90,
            };
            writeln!(ink, "q 20 0 0 20 {x} 125 cm /Stamp Do Q").unwrap();
        }
        Detail::None => (),
    }
    if let Some(n) = total {
        // Very short strokes stay below the independent face budget.
        ink.push_str("0.2 w\n");
        for i in 0..n - 20 {
            let x = 2 + i % 200;
            let y = (20 + i / 200) as f64 / 10.;
            writeln!(ink, "{x} {y} m {x}.1 {y} l").unwrap();
        }
        ink.push_str("S\n");
    }
    ink.push_str("Q");
    let stream = doc.add_object(Stream::new(dictionary! {}, ink.into_bytes()));
    let page = doc.add_object(dictionary! {
        "Type"=>"Page","Parent"=>tree,"Contents"=>stream,"Resources"=>resources,
        "Rotate"=>turn,"MediaBox"=>vec![0.into(),0.into(),(816.*scale).into(),(326.*scale).into()]
    });
    doc.objects.insert(
        tree,
        dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}.into(),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
    doc.trailer.set("Root", catalog);
    let mut bytes = vec![];
    doc.save_to(&mut bytes).unwrap();
    let doc = input::load_bytes(input::DrawingFormat::Pdf, &bytes).unwrap();
    if let Some(n) = total {
        assert_eq!(doc.pages[0].primitives.len(), n);
    }
    let scan = pipeline::scan_document(doc, &Options::default(), None, true).unwrap();
    export::validate(&scan).unwrap();
    scan
}

fn paired(s: &Scan) -> usize {
    s.pages[0]
        .placement_decisions
        .iter()
        .flatten()
        .filter(|d| d.reason == WallReason::PairedWallNetwork && d.status == WallStatus::Ready)
        .count()
}

#[test]
fn disjoint_thumbnail_keeps_native_proof_but_contact_or_inset_paint_does_not() {
    let base = scan(Detail::None, 0, 1., None);
    let mixed = scan(Detail::Logo, 0, 1., None);
    assert_eq!(paired(&base), 6);
    assert_eq!(paired(&mixed), 6);
    assert_eq!(base.pages[0].walls, mixed.pages[0].walls);
    assert_eq!(base.pages[0].openings, mixed.pages[0].openings);
    assert_eq!(base.pages[0].rooms, mixed.pages[0].rooms);
    for kind in [Detail::Touching, Detail::Inside] {
        assert_eq!(paired(&scan(kind, 0, 1., None)), 0);
    }
    let mut old = mixed;
    old.schema_version = "openplantrace.rust.scan.v75".into();
    assert!(export::validate(&old).is_err());
}

#[test]
fn unrelated_drawing_cannot_borrow_door_or_join_a_known_floor() {
    for detail in [Detail::Inset, Detail::Unsigned, Detail::Benches] {
        let s = scan(detail, 0, 1., None);
        assert_eq!(paired(&s), 6);
        assert!(
            s.pages[0]
                .walls
                .iter()
                .all(|w| w.start.x < 364. && w.end.x < 364.)
        );
        assert_eq!(s.pages[0].openings.len(), 2);
    }
    assert_eq!(paired(&scan(Detail::Crossing, 0, 1., None)), 0);
    assert_eq!(paired(&scan(Detail::AttachedBenches, 0, 1., None)), 0);
}

#[test]
fn separated_signed_plans_require_disjoint_hosts_and_component_local_counts() {
    for (turn, scale) in [(0, 1.), (90, 0.5), (180, 1.25), (270, 1.5)] {
        let s = scan(Detail::Signed, turn, scale, None);
        assert_eq!(paired(&s), 12);
        let p = &s.pages[0];
        assert_eq!(p.rooms.len(), 2);
        assert_eq!(p.openings.len(), 4);
        let decisions = p.placement_decisions.as_ref().unwrap();
        assert_eq!(
            decisions
                .iter()
                .map(|d| &d.component_id)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            2
        );
        assert!(decisions.iter().all(|d| d.component_wall_count == 6));
        assert_eq!(
            p.openings
                .iter()
                .filter(|o| o.kind == OpeningKind::Door)
                .count(),
            2
        );
        for o in &p.openings {
            let owners: Vec<_> = decisions
                .iter()
                .filter(|d| o.host_wall_ids.contains(&d.wall_id))
                .collect();
            assert_eq!(owners.len(), 2);
            assert_eq!(owners[0].component_id, owners[1].component_id);
            assert!(p.walls.iter().all(|w| o.interval_on(w).is_none()));
        }
        let restored: Scan =
            serde_json::from_value(compact::decode(&compact::encode(&s).unwrap()).unwrap())
                .unwrap();
        export::validate(&restored).unwrap();
        assert_eq!(export::placement(&s), export::placement(&restored));
        let mut edited = restored;
        edited.pages[0].placement_decisions.as_mut().unwrap()[0].component_wall_count = 12;
        assert!(export::validate(&edited).is_err());
    }
}

#[test]
fn native_primitive_cap_is_inclusive_and_independent_of_short_ink() {
    for (n, count) in [(23_999, 6), (24_000, 6), (24_001, 0)] {
        assert_eq!(paired(&scan(Detail::None, 0, 1., Some(n))), count);
    }
}
