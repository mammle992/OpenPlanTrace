//! A transverse, already placed door pier can divide one partition into
//! two visible parts. Require both sections and commit them atomically.
use super::*;
use std::borrow::Cow;

mod hinged_return;
mod pocket_stop;

const PREFIX: &str = "split-partition:";
const REASON: WallReason = WallReason::SourceBoundedInsulatedPartition;

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let Some(first) = page.walls.iter().position(is_stock) else {
        return Ok(false);
    };
    let ds = page
        .placement_decisions
        .as_ref()
        .ok_or("missing partition split decisions")?;
    if ds.len() != page.walls.len()
        || !page.walls[first..].iter().zip(&ds[first..]).all(|(w, d)| {
            is_stock(w) && d.wall_id == w.id && d.reason == REASON && d.status == WallStatus::Ready
        })
    {
        return Err("split partitions must be a signed suffix".into());
    }
    let p = page.to_mut();
    p.walls.truncate(first);
    p.placement_decisions.as_mut().unwrap().truncate(first);
    p.semantics
        .routing
        .retain(|r| !r.entity_id.starts_with(PREFIX));
    Ok(true)
}

struct Assembly {
    walls: Vec<Wall>,
    parents: Vec<String>,
    sources: Vec<String>,
    openings: Vec<String>,
}

fn recover(
    page: &PageScan,
    first: &MaterialTile,
    second: &MaterialTile,
    ink: &HashMap<&str, &Primitive>,
) -> Option<Assembly> {
    let layer = first.layer.as_deref()?;
    if !interior_layer(layer)
        || first.layer != second.layer
        || first.origin != second.origin
        || first.across != second.across
        || first.repeat != second.repeat
        || first.strokes != second.strokes
    {
        return None;
    }
    let mut parts = [
        body(first, page.page_number, 0)?,
        body(second, page.page_number, 1)?,
    ];
    let axis = (parts[0].end - parts[0].start).unit();
    parts.sort_by(|a, b| a.start.dot(axis).total_cmp(&b.start.dot(axis)));
    let [a, b] = &parts;
    let width = a.thickness;
    let eps = roundoff(a).max(roundoff(b));
    let local = |p: Point| Point::new((p - a.start).dot(axis), axis.cross(p - a.start));
    let len = local(b.end).x;
    let lo = local(a.end).x;
    let hi = local(b.start).x;
    if (width - b.thickness).abs() > eps
        || local(b.start).y.abs().max(local(b.end).y.abs()) > eps
        || !(0.65 * width..=1.8 * width).contains(&(hi - lo))
    {
        return None;
    }
    let ds = page.placement_decisions.as_ref()?;
    let mut observations = page.walls.iter().zip(ds).filter(|(w, d)| {
        if !competing(w, d) || (w.thickness - width).abs() > eps {
            return false;
        }
        let [p, q] = [local(w.start), local(w.end)];
        p.y.abs().max(q.y.abs()) <= eps
            && p.x.min(q.x).abs() <= eps
            && (p.x.max(q.x) - len).abs() <= eps
    });
    let (wall, _) = observations.next()?;
    if observations.next().is_some() {
        return None;
    }
    let mut crossings = page.walls.iter().zip(ds).filter(|(w, d)| {
        if d.status != WallStatus::Ready
            || d.reason != WallReason::SourceBoundedMeasuredFlank
            || d.opening_ids.is_empty()
            || d.placement_extent.is_some()
            || w.curve.is_some()
            || (w.thickness - (hi - lo)).abs() > eps
        {
            return false;
        }
        let [p, q] = [local(w.start), local(w.end)];
        (p.x - q.x).abs() <= eps
            && (p.x - (lo + hi) * 0.5).abs() <= eps
            && p.y.min(q.y) <= -width * 0.5 + eps
            && p.y.max(q.y) >= width * 0.5 - eps
    });
    let (crossing, _) = crossings.next()?;
    if crossings.next().is_some() {
        return None;
    }
    // Replay the measured pier core separately from the two newly exposed
    // ends. The crossing must have one continuous, perpendicular batt row,
    // inset by narrow finish layers on both sides, spanning the entire pier.
    let [pier_a, pier_b] = [local(crossing.start), local(crossing.end)];
    let mut anchors = page.material_tiles.iter().filter(|t| {
        if t.layer != first.layer || t.repeat.unit().dot(axis).abs() > 1e-6 {
            return false;
        }
        let pts = t.outline.map(local);
        let min = pts.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let max = pts.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
        let gauge = max - min;
        let finish = |v| v > eps && v <= gauge * 0.2;
        finish(min - lo)
            && finish(hi - max)
            && (gauge - t.across.norm()).abs() <= 3e-5 * gauge
            && [min, max].into_iter().all(|x| {
                [pier_a.y, pier_b.y].into_iter().all(|y| {
                    pts.iter()
                        .any(|p| (p.x - x).abs().max((p.y - y).abs()) <= eps)
                })
            })
    });
    let anchor = anchors.next()?;
    if anchors.next().is_some() {
        return None;
    }
    let mut faces = [None; 2];
    let mut ends = [None; 2];
    for (w, transverse) in [(wall, false), (crossing, true)] {
        for id in &w.source_ids {
            let Some(p) = ink.get(id.as_str()) else {
                continue;
            };
            if p.layer != first.layer {
                continue;
            }
            let Shape::Line { start, end } = p.shape else {
                continue;
            };
            let [u, v] = [local(start), local(end)];
            if transverse {
                if p.stroke_width.is_some()
                    && (u.x - v.x).abs() <= eps
                    && u.y.min(v.y) <= -width * 0.5 + eps
                    && u.y.max(v.y) >= width * 0.5 - eps
                {
                    for (i, x) in [lo, hi].into_iter().enumerate() {
                        if (u.x - x).abs() <= eps {
                            ends[i].get_or_insert(id);
                        }
                    }
                }
            } else if (u.y - v.y).abs() <= eps
                && (u.y.abs() - 0.5 * width).abs() <= eps
                && u.x.min(v.x).abs() <= eps
                && (u.x.max(v.x) - len).abs() <= eps
            {
                faces[usize::from(u.y > 0.)].get_or_insert(id);
            }
        }
    }
    let rails = [faces[0]?, faces[1]?, ends[0]?, ends[1]?];
    for (i, r) in rails.iter().enumerate() {
        if rails[..i].iter().any(|p| draw_path(p) == draw_path(r)) {
            return None;
        }
    }
    let mut sources: Vec<_> = rails.into_iter().cloned().collect();
    sources.extend([first.id.clone(), second.id.clone(), anchor.id.clone()]);
    sources.sort_unstable();
    for (i, w) in parts.iter_mut().enumerate() {
        w.id = format!("{PREFIX}{}:{i}", wall.id);
        w.source_ids = vec![rails[0].clone(), rails[1].clone()];
        w.source_ids.sort();
    }
    let mut parents = vec![wall.id.clone(), crossing.id.clone()];
    parents.sort();
    Some(Assembly {
        walls: parts.into(),
        parents,
        sources,
        openings: vec![],
    })
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    append_with_policy(page, true)
}

pub(crate) fn append_with_policy(page: &mut PageScan, repeated_casing: bool) -> Result<(), String> {
    if page.material_tiles.is_empty() || !authored_scope::supports_local(page) {
        return Ok(());
    }
    select(page, repeated_casing)
}

fn select(page: &mut PageScan, repeated_casing: bool) -> Result<(), String> {
    // Classification is published later, after exterior connections. Reuse
    // its complete proof without mutating any opening at this earlier stage.
    let pocket_doors = crate::openings::batt_window_frames::pocket::measured_doors(page);
    let seeds: Vec<_> = page
        .material_tiles
        .iter()
        .filter_map(|t| Some((t, t.id.strip_suffix(":crossing-a")?)))
        .collect();
    if seeds.is_empty()
        && pocket_doors.is_empty()
        && !page.openings.iter().any(hinged_return::eligible)
    {
        return Ok(());
    }
    let ds = page
        .placement_decisions
        .as_ref()
        .ok_or("missing crossing decisions")?;
    if ds.len() != page.walls.len()
        || page
            .walls
            .iter()
            .zip(ds)
            .any(|(w, d)| w.id != d.wall_id || is_stock(w))
    {
        return Err("invalid partition crossing inventory".into());
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let occupied = occupied(page, &ready);
    let stops = pocket_doors.len();
    let stop_work = stops.saturating_mul(
        7 * page.primitives.len()
            + page.material_tiles.len()
            + occupied.len()
            + 4 * (seeds.len() + stops),
    );
    let returns = page
        .openings
        .iter()
        .filter(|o| hinged_return::eligible(o))
        .count();
    let return_work = returns.saturating_mul(
        page.primitives.len()
            + 2 * page.material_tiles.len()
            + page.walls.len()
            + occupied.len()
            + 4 * (seeds.len() + stops + returns),
    );
    if seeds
        .len()
        .saturating_mul(
            page.material_tiles.len() + page.walls.len() * 2 + 2 * occupied.len() + seeds.len() * 4,
        )
        .saturating_add(page.primitives.len())
        .saturating_add(stop_work)
        .saturating_add(return_work)
        > MAX_WORK
    {
        return Ok(());
    }
    let ink: HashMap<_, _> = page
        .primitives
        .iter()
        .filter(|p| {
            !p.id.contains(":clip:")
                && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall)
        })
        .map(|p| (p.id.as_str(), p))
        .collect();
    let mut found = vec![];
    let blocked = |w: &Wall| {
        let area = corners(w.start, w.end, w.thickness);
        occupied
            .iter()
            .any(|o| overlaps(area, o.outline, roundoff(w)) || beside_ready_wall(w, o.outline))
    };
    for (first, key) in seeds {
        let Some(second) = page
            .material_tiles
            .iter()
            .find(|t| t.id.strip_suffix(":crossing-b") == Some(key))
        else {
            continue;
        };
        if let Some(assembly) = recover(page, first, second, &ink)
            && !assembly.walls.iter().any(&blocked)
        {
            found.push(assembly);
        }
    }
    for o in pocket_doors.iter().filter(|o| pocket_stop::eligible(o)) {
        if let Some((wall, sources)) = pocket_stop::recover(page, o, &ink)
            && !blocked(&wall)
        {
            found.push(Assembly {
                walls: vec![wall],
                parents: vec![],
                sources,
                openings: vec![o.id.clone()],
            });
        }
    }
    for o in page.openings.iter().filter(|o| hinged_return::eligible(o)) {
        if let Some(assembly) = hinged_return::recover(page, o, &ink, repeated_casing)
            && !assembly.walls.iter().any(&blocked)
        {
            found.push(assembly);
        }
    }
    let mut disputed = vec![false; found.len()];
    for (i, a) in found.iter().enumerate() {
        for (j, b) in found.iter().enumerate().skip(i + 1) {
            if a.walls[0].id == b.walls[0].id
                || a.walls.iter().any(|u| {
                    b.walls.iter().any(|v| {
                        overlaps(
                            corners(u.start, u.end, u.thickness),
                            corners(v.start, v.end, v.thickness),
                            roundoff(u).max(roundoff(v)),
                        )
                    })
                })
            {
                disputed[i] = true;
                disputed[j] = true;
            }
        }
    }
    let ds = page.placement_decisions.as_mut().unwrap();
    for (assembly, conflict) in found.into_iter().zip(disputed) {
        if conflict {
            continue;
        }
        for w in assembly.walls {
            ds.push(WallDecision {
                wall_id: w.id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("p{}:{}", page.page_number, w.id),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: assembly.parents.clone(),
                support_source_ids: assembly.sources.clone(),
                opening_ids: assembly.openings.clone(),
                room_ids: vec![],
                placement_extent: None,
            });
            page.semantics
                .routing
                .push(crate::semantics::wall_route(&w));
            page.walls.push(w);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PageScan {
        let mut page = super::super::tests::sample(false, 0.);
        let p = Point::new;
        let mut second = page.material_tiles[0].clone();
        page.material_tiles[0].id.push_str(":crossing-a");
        page.material_tiles[0].outline[1].x = 300.;
        page.material_tiles[0].outline[2].x = 300.;
        second.id.push_str(":crossing-b");
        second.outline[0].x = 312.;
        second.outline[3].x = 312.;
        page.material_tiles.push(second);
        page.material_tiles.push(MaterialTile {
            id: "pier".into(),
            outline: [p(301., 130.), p(311., 130.), p(311., 145.), p(301., 145.)],
            origin: p(301., 130.),
            repeat: p(0., 11.),
            across: p(10., 0.),
            ..page.material_tiles[0].clone()
        });
        page.walls[1].end = p(220., 140.);
        page.walls[0].start = p(306., 130.);
        page.walls[0].end = p(306., 145.);
        for (i, x) in [300., 312.].into_iter().enumerate() {
            page.primitives[i].stroke_width = Some(0.2);
            page.primitives[i].shape = Shape::Line {
                start: p(x, 130.),
                end: p(x, 145.),
            };
        }
        let d = &mut page.placement_decisions.as_mut().unwrap()[0];
        d.status = WallStatus::Ready;
        d.reason = WallReason::SourceBoundedMeasuredFlank;
        d.opening_ids.push("door".into());
        page
    }

    #[test]
    fn crossing_publishes_both_or_neither_and_replays() {
        for case in 0..8 {
            let mut page = sample();
            match case {
                0 => (),
                1 => page.primitives[0].stroke_width = None,
                2 => page.primitives[2].layer = Some("A-DIM".into()),
                3 => page.walls[0].thickness = 11.,
                4 => page.material_tiles[1].origin.y += 0.01,
                5 => page.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Review,
                6 => {
                    page.material_tiles.pop();
                }
                _ => {
                    let mut door = crate::openings::physical_jambs::tests::fixture().2;
                    door.start = Point::new(340., 140.);
                    door.end = Point::new(350., 140.);
                    page.openings.push(door);
                }
            }
            let before = page.walls.clone();
            select(&mut page, true).unwrap();
            if case == 0 {
                assert_eq!(page.walls.len(), 4);
                assert_eq!(page.walls[2].end, Point::new(300., 140.));
                assert_eq!(page.walls[3].start, Point::new(312., 140.));
                let mut scratch = Cow::Borrowed(&page);
                assert!(rewind(&mut scratch).unwrap());
                assert_eq!(scratch.walls, before);
            } else {
                assert_eq!(page.walls, before, "case {case}");
            }
        }
    }
}
