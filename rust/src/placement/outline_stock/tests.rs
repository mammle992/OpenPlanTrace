use super::*;

fn sample(scale: f64, rotate: bool) -> PageScan {
    let (mut page, _) = crate::placement::opening_flanks::tests::fixture();
    let at = |x: f64, y: f64| xy(rotate, scale * x, scale * y);
    page.width = 200. * scale;
    page.height = 200. * scale;
    page.primitives.clear();
    page.walls.clear();
    page.openings.clear();
    page.placement_paint_ids = Some(vec![]);
    page.placement_polygon_paint_ids = Some(vec![]);
    page.placement_decisions = Some(vec![]);
    page.pdf_input = Some(
        serde_json::from_value(serde_json::json!({
            "route":"vector","vectorPrimitiveCount":17,"sourceImageIds":[],"imageCoverage":0.,
            "renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
        }))
        .unwrap(),
    );
    for (i, (lo, hi)) in [(15., 60.), (100., 175.)].into_iter().enumerate() {
        for (layer, width, inset) in [("17", 1.2, 0.), ("09", 0.15, 1.2)] {
            let (l, h, y, z) = (lo + inset, hi - inset, 85. + inset, 95. - inset);
            for (j, (start, end)) in [
                (at(l, y), at(h, y)),
                (at(h, z), at(l, z)),
                (at(l, y), at(l, z)),
                (at(h, y), at(h, z)),
            ]
            .into_iter()
            .enumerate()
            {
                page.primitives.push(Primitive {
                    id: format!("rail-{i}-{layer}-{j}"),
                    layer: Some(layer.into()),
                    stroke_width: Some(scale * width),
                    layer_category_override: None,
                    shape: Shape::Line { start, end },
                });
            }
        }
        let id = format!("observed-{i}");
        page.walls.push(Wall {
            id: id.clone(),
            page: 1,
            start: at(lo, 90.),
            end: at(hi, 90.),
            thickness: scale * 10.,
            source_ids: vec![format!("rail-{i}-17-0"), format!("rail-{i}-17-1")],
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: true,
        });
        page.placement_decisions
            .as_mut()
            .unwrap()
            .push(WallDecision {
                wall_id: id.clone(),
                status: WallStatus::Review,
                reason: WallReason::OverlappingWallAxes,
                component_id: id,
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![],
                support_source_ids: vec![],
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            })
    }
    page.primitives.push(Primitive {
        id: "swing".into(),
        layer: Some("09".into()),
        stroke_width: Some(0.15 * scale),
        layer_category_override: None,
        shape: Shape::Arc {
            center: at(60., 85.),
            radius: 40. * scale,
            start_angle: if rotate {
                std::f64::consts::FRAC_PI_2
            } else {
                0.
            },
            sweep: 0.75,
        },
    });
    page
}

#[test]
fn nested_returns_stop_at_jamb_and_replay_exactly() {
    for (scale, rotate) in [(1., false), (0.42, true), (2.5, true)] {
        let mut page = sample(scale, rotate);
        assert!(rewind(&mut Cow::Borrowed(&page), true, true).is_err());
        append(&mut page).unwrap();
        assert_eq!(page.walls.len(), 4);
        assert!(
            page.walls[2]
                .end
                .distance(xy(rotate, 60. * scale, 90. * scale))
                < 1e-8
        );
        assert!(
            page.walls[3]
                .start
                .distance(xy(rotate, 100. * scale, 90. * scale))
                < 1e-8
        );
        let mut restored = Cow::Borrowed(&page);
        rewind(&mut restored, true, true).unwrap();
        assert_eq!(restored.walls.len(), 2);
        assert!(rewind(&mut Cow::Borrowed(&page), false, false).is_err());
        page.primitives.pop();
        assert!(rewind(&mut Cow::Borrowed(&page), true, true).is_err());
    }
}

#[test]
fn independent_glazing_requires_both_panes_and_old_receipts_stay_frozen() {
    for rotate in [false, true] {
        let mut base = sample(1., rotate);
        for i in 0..16 {
            let mut line = base.primitives[i].clone();
            line.id.push_str("-facade");
            let offset = xy(rotate, 0., -45.);
            if let Shape::Line { start, end } = &mut line.shape {
                *start = *start + offset;
                *end = *end + offset;
            }
            base.primitives.push(line);
        }
        for i in 0..2 {
            let mut w = base.walls[i].clone();
            w.id.push_str("-facade");
            w.start = w.start + xy(rotate, 0., -45.);
            w.end = w.end + xy(rotate, 0., -45.);
            for id in &mut w.source_ids {
                id.push_str("-facade")
            }
            let ds = base.placement_decisions.as_mut().unwrap();
            let mut d = ds[i].clone();
            d.wall_id = w.id.clone();
            ds.push(d);
            base.walls.push(w);
        }
        for y in [44., 46.] {
            base.primitives.push(Primitive {
                id: format!("glass-{y}"),
                layer: Some("03".into()),
                stroke_width: Some(0.6),
                layer_category_override: None,
                shape: Shape::Line {
                    start: xy(rotate, 60., y),
                    end: xy(rotate, 100., y),
                },
            });
        }
        let mut old = base.clone();
        append_version::<false>(&mut old).unwrap();
        assert_eq!(old.walls.len(), 6);
        rewind(&mut Cow::Borrowed(&old), true, false).unwrap();
        assert!(rewind(&mut Cow::Borrowed(&old), true, true).is_err());
        let mut current = base.clone();
        append(&mut current).unwrap();
        assert_eq!(current.walls.len(), 8);
        rewind(&mut Cow::Borrowed(&current), true, true).unwrap();
        assert!(rewind(&mut Cow::Borrowed(&current), true, false).is_err());
        for case in 0..4 {
            let mut p = base.clone();
            let glass = p.primitives.last_mut().unwrap();
            match case {
                0 => glass.stroke_width = None,
                1 => glass.layer = Some("FURNITURE".into()),
                2 => {
                    glass.shape = Shape::Line {
                        start: xy(rotate, 60., 46.),
                        end: xy(rotate, 99.9, 46.),
                    }
                }
                _ => p.primitives[20].stroke_width = None,
            }
            append(&mut p).unwrap();
            assert_eq!(p.walls.len(), 6, "case {case}");
        }
    }
}

#[test]
fn outward_step_requires_three_other_uninterrupted_lines_and_four_complete_returns() {
    let mut p = sample(1., false);
    let at = Point::new;
    p.primitives[8].shape = Shape::Line {
        start: at(100., 85.),
        end: at(140., 85.),
    };
    for (i, (start, end)) in [
        (at(140., 85.), at(140., 80.)),
        (at(140., 80.), at(150., 80.)),
        (at(150., 80.), at(150., 85.)),
        (at(150., 85.), at(175., 85.)),
    ]
    .into_iter()
    .enumerate()
    {
        let mut line = p.primitives[8].clone();
        line.id = format!("step-{i}");
        line.shape = Shape::Line { start, end };
        p.primitives.push(line);
    }
    let mut good = p.clone();
    append(&mut good).unwrap();
    assert_eq!(good.walls.len(), 4);
    assert_eq!(good.walls[3].start, at(100., 90.));
    assert_eq!(good.walls[3].end, at(175., 90.));
    assert_eq!(good.walls[3].thickness, 10.);
    assert_eq!(good.walls[3].source_ids.len(), 3);
    rewind(&mut Cow::Borrowed(&good), true, true).unwrap();
    assert!(rewind(&mut Cow::Borrowed(&good), true, false).is_err());
    for i in [9, 12, 13, 17, 18, 19, 20] {
        let mut bad = p.clone();
        bad.primitives[i].stroke_width = None;
        append(&mut bad).unwrap();
        assert_eq!(bad.walls.len(), 3, "missing stroke {i}");
    }
}

#[test]
fn two_outline_bends_share_a_corner_only_when_all_four_rail_pairs_meet() {
    let mut p = sample(1., false);
    let at = Point::new;
    p.primitives[9].shape = Shape::Line {
        start: at(165., 95.),
        end: at(100., 95.),
    };
    p.primitives[13].shape = Shape::Line {
        start: at(166.2, 93.8),
        end: at(101.2, 93.8),
    };
    for (j, d) in [(11, 0.), (15, 1.2)] {
        p.primitives[j].shape = Shape::Line {
            start: at(175. - d, 85. + d),
            end: at(175. - d, 160. - d),
        };
        for (k, (start, end)) in [
            (at(165. + d, 95. - d), at(165. + d, 160. - d)),
            (at(165. + d, 160. - d), at(175. - d, 160. - d)),
        ]
        .into_iter()
        .enumerate()
        {
            let mut q = p.primitives[j].clone();
            q.id = format!("elbow-{j}-{k}");
            q.shape = Shape::Line { start, end };
            p.primitives.push(q);
        }
    }
    let mut w = p.walls[1].clone();
    w.id = "elbow".into();
    w.start = at(170., 95.);
    w.end = at(170., 160.);
    w.source_ids = vec!["elbow-11-0".into(), p.primitives[11].id.clone()];
    let ds = p.placement_decisions.as_mut().unwrap();
    let mut d = ds[1].clone();
    d.wall_id = w.id.clone();
    ds.push(d);
    p.walls.push(w);
    append(&mut p).unwrap();
    assert_eq!(p.walls.len(), 6);
    let turns = elbows(&p);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].0, at(170., 90.));
    assert_eq!(turns[0].2.len(), 8);
    for i in [8, 9, 11, 12, 13, 15, 17, 19] {
        let mut bad = p.clone();
        bad.primitives[i].stroke_width = None;
        assert!(elbows(&bad).is_empty(), "missing rail {i}");
    }
    let mut cap = p.primitives[8].clone();
    cap.id = "interruption".into();
    cap.shape = Shape::Line {
        start: at(165., 90.),
        end: at(175., 90.),
    };
    p.primitives.push(cap);
    assert!(elbows(&p).is_empty());
}

#[test]
fn unrelated_nested_cabinet_is_ignored_after_rotation() {
    for angle in [0_f64, 0.417, 1.779, 3.2, 4.7] {
        let mut page = sample(1., false);
        let mut decoy = page.walls[0].clone();
        decoy.id = "cabinet".into();
        let offset = Point::new(0., -45.);
        decoy.start = decoy.start + offset;
        decoy.end = decoy.end + offset;
        for id in &mut decoy.source_ids {
            id.push_str("-copy")
        }
        let decisions = page.placement_decisions.as_mut().unwrap();
        let mut next = decisions[0].clone();
        next.wall_id = decoy.id.clone();
        decisions.push(next);
        page.walls.push(decoy);
        for i in 0..8 {
            let mut line = page.primitives[i].clone();
            line.id.push_str("-copy");
            if let Shape::Line { start, end } = &mut line.shape {
                *start = *start + offset;
                *end = *end + offset;
            }
            page.primitives.push(line);
        }
        let basis = Basis(Point::new(angle.cos(), angle.sin()));
        let transform = |p| basis.world(p) + Point::new(250., 250.);
        page.width = 500.;
        page.height = 500.;
        for prim in &mut page.primitives {
            match &mut prim.shape {
                Shape::Line { start, end } => {
                    *start = transform(*start);
                    *end = transform(*end);
                }
                Shape::Arc {
                    center,
                    start_angle,
                    ..
                } => {
                    *center = transform(*center);
                    *start_angle += angle;
                }
                _ => unreachable!(),
            }
        }
        for w in &mut page.walls {
            w.start = transform(w.start);
            w.end = transform(w.end)
        }
        append(&mut page).unwrap();
        assert_eq!(page.walls.len(), 5, "angle {angle}");
        assert!(
            page.walls[3..]
                .iter()
                .all(|w| w.source_ids.iter().all(|id| !id.contains("copy")))
        );
    }
}

#[test]
fn four_lines_do_not_override_role_visibility_or_an_actual_opening() {
    for case in 0..8 {
        let mut page = sample(1., false);
        match case {
            0 => page.primitives[4].stroke_width = None,
            1 => page.primitives[0].layer = Some("FURNITURE".into()),
            2 => {
                page.primitives[0].layer_category_override =
                    Some(crate::layers::LayerCategory::Text)
            }
            3 => page.primitives[3].stroke_width = None,
            4 => {
                page.primitives.last_mut().unwrap().shape = Shape::Arc {
                    center: Point::new(58., 85.),
                    radius: 40.,
                    start_angle: 0.,
                    sweep: 0.75,
                }
            }
            5 => {
                let mut door = crate::placement::opening_flanks::tests::fixture()
                    .0
                    .openings
                    .remove(0);
                door.start = Point::new(20., 90.);
                door.end = Point::new(40., 90.);
                door.host_wall_ids = vec!["observed-0".into()];
                page.openings.push(door);
            }
            6 => {
                let mut other = page.primitives[4].clone();
                other.id = "extra-core".into();
                other.shape = Shape::Line {
                    start: Point::new(20., 89.),
                    end: Point::new(59., 89.),
                };
                page.primitives.push(other);
            }
            _ => page.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Ready,
        }
        append(&mut page).unwrap();
        assert!(
            !page.walls[2..].iter().any(|w| w.start.x < 60.),
            "case {case}"
        );
    }
}

// Split the inside face of the second run at a real partition. Its two
// far-side lines remain continuous through the entire junction rectangle.
#[test]
fn tee_requires_both_core_bends_and_a_continuous_back() {
    let mut page = sample(1., false);
    let p = Point::new;
    for (i, x) in [(9, 135.), (13, 136.2)] {
        if let Shape::Line { start, .. } = &mut page.primitives[i].shape {
            start.x = x
        }
    }
    for (layer, pen, d) in [("17", 1.2, 0.), ("09", 0.15, 1.2)] {
        let (l, h, y, z) = (135. + d, 145. - d, 95. - d, 170. - d);
        for (i, (start, end)) in [
            (p(h, y), p(175. - d, y)),
            (p(l, y), p(l, z)),
            (p(h, y), p(h, z)),
            (p(l, z), p(h, z)),
        ]
        .into_iter()
        .enumerate()
        {
            page.primitives.push(Primitive {
                id: format!("branch-{layer}-{i}"),
                layer: Some(layer.into()),
                stroke_width: Some(pen),
                layer_category_override: None,
                shape: Shape::Line { start, end },
            });
        }
    }
    page.walls[1].end = p(135., 90.);
    for (id, start, end, ids) in [
        (
            "right",
            p(145., 90.),
            p(175., 90.),
            ["rail-1-17-0", "branch-17-0"],
        ),
        (
            "stem",
            p(140., 95.),
            p(140., 170.),
            ["branch-17-1", "branch-17-2"],
        ),
    ] {
        let mut w = page.walls[1].clone();
        w.id = id.into();
        w.start = start;
        w.end = end;
        w.source_ids = ids.map(str::to_owned).to_vec();
        page.walls.push(w);
        let ds = page.placement_decisions.as_mut().unwrap();
        let mut d = ds[1].clone();
        d.wall_id = id.into();
        ds.push(d);
    }
    append(&mut page).unwrap();
    assert_eq!(page.walls.len(), 8);
    let links = contacts(&page);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].0, p(140., 90.));
    assert_eq!(links[0].1.len(), 3);
    assert_eq!(links[0].2.len(), 10);
    for case in 0..5 {
        let mut altered = page.clone();
        match case {
            0 => altered.primitives[12].stroke_width = None,
            1 => altered.primitives[13].stroke_width = None,
            2 => {
                let mut barrier = altered.primitives[8].clone();
                barrier.id = "cap".into();
                barrier.shape = Shape::Line {
                    start: p(140., 85.),
                    end: p(140., 95.),
                };
                altered.primitives.push(barrier);
            }
            _ => {
                let mut door = crate::placement::opening_flanks::tests::fixture()
                    .0
                    .openings
                    .remove(0);
                door.start = p(135., 90.);
                door.end = p(145., 90.);
                door.host_wall_ids = vec!["right".into()];
                if case == 3 {
                    altered.openings.push(door)
                } else {
                    altered
                        .frame_axis
                        .push(crate::placement::frame_axis::Correction {
                            original_opening_ids: vec![door.id.clone()],
                            opening: door,
                            depth: 10.,
                        });
                }
            }
        }
        assert!(contacts(&altered).is_empty(), "case {case}");
    }
}
