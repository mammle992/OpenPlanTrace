use super::super::{attach, tests::fixture};
use super::*;
use crate::model::{OpeningKind, PageScan, SwingObservation};
use serde_json::{Value, json};

fn door() -> (PageScan, Vec<Value>, Vec<Value>) {
    let (mut page, mut bars, mut rows) = fixture();
    let p = Point::new;
    let center = p(100., 100.);
    let sweep = 40.0f64.atan2(2.);
    let arc = Primitive {
        id: "arc".into(),
        layer: Some("Plan|Door".into()),
        layer_category_override: None,
        stroke_width: Some(0.25),
        shape: Shape::Arc {
            center,
            radius: 40.,
            start_angle: 0.,
            sweep,
        },
    };
    page.primitives = vec![
        arc.clone(),
        Primitive {
            id: "panel".into(),
            shape: Shape::Polyline {
                points: vec![p(100., 100.), p(102., 100.), p(102., 140.), p(100., 140.)],
                closed: true,
                filled: false,
            },
            ..arc
        },
    ];
    let o = &mut page.openings[0];
    o.kind = OpeningKind::Door;
    o.evidence = OpeningEvidence::WallGapSwing;
    o.operation = "Hinged".into();
    o.id = "swing".into();
    o.start = p(100., 97.);
    o.end = p(140., 97.05);
    o.hinge = Some(center);
    o.swing_observations = vec![SwingObservation {
        arc_source_id: "arc".into(),
        segment_source_ids: vec![],
        hinge: center,
        closed_tip: p(140., 100.),
        open_tip: center + p(sweep.cos(), sweep.sin()) * 40.,
        leaf_tolerance: 2.5,
        open_leaf_source_ids: vec!["panel".into()],
        closed_leaf_source_ids: vec![],
    }];
    o.source_ids = vec!["panel".into(), "arc".into()];
    for (i, (id, x, far, top, trim)) in [
        ("frame-turn:1:1", 100., 80., 94., -0.01),
        ("frame-pier:1:1", 140., 155., 94.1, 0.01),
    ]
    .into_iter()
    .enumerate()
    {
        let w = &mut page.walls[i];
        w.id = id.into();
        w.start = p(x + trim, (top + 100.) / 2.);
        w.end = p(far, w.start.y);
        w.thickness = 100. - top;
        w.source_ids = vec![format!("outer{i}"), format!("inner{i}")];
        let proof = &mut page.placement_decisions.as_mut().unwrap()[i];
        proof.status = crate::placement::WallStatus::Ready;
        proof.reason = WallReason::SourceBoundedFramedStock;
        proof.wall_id = w.id.clone();
        proof.support_source_ids = vec![format!("cap{i}")];
        for (k, from, to) in [
            ("cap", p(x, top), p(x, 100.)),
            ("outer", p(x, top), p(far, top)),
            ("inner", p(x, 100.), p(far, 100.)),
        ] {
            let id = format!("{k}{i}");
            o.source_ids.push(id.clone());
            page.primitives.push(Primitive {
                id,
                layer: Some("Plan|Wall".into()),
                layer_category_override: None,
                stroke_width: Some(0.75),
                shape: Shape::Line {
                    start: from,
                    end: to,
                },
            });
        }
        bars[i] =
            json!({"wallId":w.id,"thickness":w.thickness,"spans":[{"start":w.start,"end":w.end}]});
    }
    o.host_wall_ids = page.walls.iter().map(|w| w.id.clone()).collect();
    o.host_wall_id = o.host_wall_ids[0].clone();
    rows[0] = json!({"id":o.id,"start":o.start,"end":o.end,"placementHostWallIds":[]});
    (page, bars, rows)
}

#[test]
fn signed_door_uses_real_jambs_and_never_moves_the_observation() {
    let (page, bars, mut rows) = door();
    assert!(attach(&page, true, false, &bars, &[], &mut rows).is_empty());
    let mut reversed = bars.clone();
    reversed.reverse();
    let proof = attach(&page, true, true, &reversed, &[], &mut rows);
    assert_eq!(proof.len(), 1);
    let ends = [page.walls[0].start, page.walls[1].start];
    assert_eq!(proof[0].ends, ends);
    assert_eq!(
        rows[0]["placementThreshold"],
        json!({"start":ends[0],"end":ends[1]})
    );
    assert_eq!(rows[0]["start"], json!(page.openings[0].start));
    assert_eq!(rows[0]["end"], json!(page.openings[0].end));
}

#[test]
fn no_association_through_occupied_stock_or_incomplete_receipts() {
    for bad in 0..9 {
        let (mut page, mut bars, mut rows) = door();
        match bad {
            0 => page.primitives[2].layer = Some("Furniture|Wall".into()),
            1 => page.primitives[5].stroke_width = None,
            2 => page.placement_decisions.as_mut().unwrap()[1]
                .support_source_ids
                .clear(),
            3 => {
                page.walls[1].source_ids.pop();
            }
            4 => {
                page.openings[0].source_ids.retain(|id| id != "cap0");
            }
            5 => {
                page.walls[0].start.x = 100.001;
                bars[0]["spans"][0]["start"] = json!(page.walls[0].start);
            }
            6 => {
                bars.push(json!({"wallId":"blocking","thickness":1.,"spans":[{"start":{"x":118.,"y":99.},"end":{"x":118.,"y":108.}}]}));
            }
            7 => {
                page.walls[0].start.x = 99.;
                bars[0]["spans"][0]["start"] = json!(page.walls[0].start);
            }
            _ => page.primitives[0].stroke_width = None,
        }
        let before = rows.clone();
        assert!(
            attach(&page, true, true, &bars, &[], &mut rows).is_empty(),
            "{bad}"
        );
        assert_eq!(rows, before);
    }
}

fn window() -> (PageScan, Vec<Value>, Vec<Value>) {
    let (mut page, mut bars, mut rows) = fixture();
    let p = Point::new;
    let mut host = page.walls[0].clone();
    host.start = p(15., 5.);
    host.end = p(115., 5.);
    host.source_ids = vec!["inner".into(), "outer".into()];
    let mark = |id: &str, layer: &str, pen, shape| Primitive {
        id: id.into(),
        layer: Some(format!("Plan|{layer}")),
        layer_category_override: None,
        stroke_width: Some(pen),
        shape,
    };
    let line = |x, y, z, w| Shape::Line {
        start: p(x, y),
        end: p(z, w),
    };
    page.primitives = vec![
        mark("inner", "Wall", 1., line(15., 0., 115., 0.)),
        mark("outer", "Wall", 1., line(15., 10., 115., 10.)),
        mark("sill0", "Window", 0.2, line(43., 2.5, 87., 2.5)),
        mark("sill1", "Window", 0.2, line(43., 4., 87., 4.)),
        mark("sill2", "Window", 0.2, line(43., 6., 87., 6.)),
        mark("sill3", "Window", 0.2, line(43., 7.5, 87., 7.5)),
        mark("stud0", "Stud", 0.2, line(39.83, 1.5, 39.83, 8.5)),
        mark("stud1", "Stud", 0.2, line(90., 1.5, 90., 8.5)),
    ];
    for (i, (x, inner, start, end, y, t)) in [
        (40., 43., 15., 39.83, 5., 10.),
        (90., 87., 90., 115., 5.04, 9.85),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("jamb{i}");
        page.primitives.push(mark(
            &id,
            "Window",
            0.75,
            Shape::Polyline {
                points: vec![
                    p(x, 2.5),
                    p(inner, 2.5),
                    p(inner, 7.5),
                    p(x, 7.5),
                    p(x, 2.5),
                ],
                closed: false,
                filled: false,
            },
        ));
        let w = &mut page.walls[i];
        w.id = format!("frame-pier:1:{}", i + 1);
        w.source_ids = host.source_ids.clone();
        w.thickness = t;
        w.start = p(start, y);
        w.end = p(end, y);
        let d = &mut page.placement_decisions.as_mut().unwrap()[i];
        d.wall_id = w.id.clone();
        d.reason = WallReason::SourceBoundedFramedStock;
        d.support_source_ids = vec![id, format!("stud{i}")];
        bars[i] =
            json!({"wallId":w.id,"thickness":w.thickness,"spans":[{"start":w.start,"end":w.end}]});
    }
    let o = &mut page.openings[0];
    o.host_wall_id = host.id.clone();
    o.host_wall_ids = vec![host.id.clone()];
    o.evidence = OpeningEvidence::ExplicitWindowFrame;
    o.start = p(40., 5.);
    o.end = p(90., 5.);
    o.source_ids = [
        "sill0", "sill1", "sill2", "sill3", "jamb0", "jamb1", "stud0", "stud1",
    ]
    .map(String::from)
    .to_vec();
    rows[0] = json!({"id":o.id,"start":o.start,"end":o.end,"placementHostWallIds":[]});
    page.walls.push(host);
    (page, bars, rows)
}

#[test]
fn visible_stud_termination_can_sit_just_beyond_the_casing() {
    let (page, bars, mut rows) = window();
    assert!(attach(&page, true, false, &bars, &[], &mut rows).is_empty());
    assert_eq!(attach(&page, true, true, &bars, &[], &mut rows).len(), 1);
    for bad in 0..5 {
        let (mut page, bars, mut rows) = window();
        match bad {
            0 => page.primitives[6].stroke_width = None,
            1 => page.placement_decisions.as_mut().unwrap()[1]
                .support_source_ids
                .clear(),
            2 => page.walls[0].source_ids.pop().map(|_| ()).unwrap(),
            3 => page.primitives[8].layer = Some("Plan|Furniture".into()),
            _ => page.primitives[4].layer = Some("Plan|Stud".into()),
        }
        assert!(
            attach(&page, true, true, &bars, &[], &mut rows).is_empty(),
            "{bad}"
        );
    }
}
