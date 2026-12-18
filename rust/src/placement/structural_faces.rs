//! Resolve overlapping partition axes using a finite batt row. A wall can be
//! observed from one core face and one finish face, or extend past the actual
//! paint into a junction. Never copy that full observation into placement.
use super::{
    PlacementExtent, WallDecision, WallReason, WallStatus, authored_scope, effective_wall,
    exterior_cores::{body, draw_path, interior::interior_layer},
    exterior_piers::{beside_ready_wall, corners, overlaps},
    insulation::MaterialTile,
    masked_junction_stock::occupied,
    roundoff,
};
use crate::model::{BodyEvidence, LayerKind, PageScan, Point, Primitive, Shape, Wall};
use std::collections::HashMap;

pub(crate) mod split;
mod terminal;

const MAX_WORK: usize = 2_000_000;

struct Proposal {
    owner: usize,
    other: usize,
    extent: PlacementExtent,
    area: [Point; 4],
    eps: f64,
}

struct Pair<'a> {
    index: usize,
    // Signed outwards from each of the two painted faces.
    offsets: [f64; 2],
    sources: [&'a str; 2],
}

fn competing(w: &Wall, d: &WallDecision) -> bool {
    w.curve.is_none()
        && w.body == BodyEvidence::ParallelFaces
        && d.status == WallStatus::Review
        && d.reason == WallReason::OverlappingWallAxes
        && d.opening_ids.is_empty()
        && d.placement_extent.is_none()
}

/// Each of the two observations must be supported by its own pair of
/// independent partition strokes, terminated at the finite paint limits.
/// A coincident cabinet, room boundary or dimension is never a witness.
fn pair<'a>(
    index: usize,
    w: &'a Wall,
    core: &Wall,
    tile: &MaterialTile,
    ink: &HashMap<&str, &Primitive>,
) -> Option<Pair<'a>> {
    let axis = (core.end - core.start).unit();
    let len = core.start.distance(core.end);
    let width = core.thickness;
    let eps = roundoff(core);
    let local = |p: Point| {
        let v = p - core.start;
        Point::new(axis.dot(v), axis.cross(v))
    };
    let [a, b] = [local(w.start), local(w.end)];
    let extra = 0.5 * (w.thickness - width);
    let offsets = [extra - a.y, extra + a.y];
    if (a.y - b.y).abs() > eps
        || a.x.min(b.x) > eps
        || a.x.max(b.x) < len - eps
        || a.x.min(b.x) < -2. * width
        || a.x.max(b.x) > len + 2. * width
        || offsets.iter().any(|&d| d < -eps || d > width * 0.2)
    {
        return None;
    }
    let mut rails = [None; 2];
    for id in &w.source_ids {
        let Some(p) = ink.get(id.as_str()) else {
            continue;
        };
        if p.layer != tile.layer || draw_path(id) == draw_path(&tile.id) {
            continue;
        }
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let [s, e] = [local(start), local(end)];
        let side = usize::from(s.y > 0.);
        if s.x.min(e.x).abs() > eps
            || (s.x.max(e.x) - len).abs() > eps
            || (s.y - e.y).abs() > eps
            || (s.y.abs() - width * 0.5 - offsets[side]).abs() > eps
            || (offsets[side].abs() <= eps && p.stroke_width.is_none())
        {
            continue;
        }
        rails[side].get_or_insert(id.as_str());
    }
    let sources = [rails[0]?, rails[1]?];
    (draw_path(sources[0]) != draw_path(sources[1])).then_some(Pair {
        index,
        offsets,
        sources,
    })
}

/// The two hypotheses must describe exactly the same four boundaries.
/// Either core/finish or the two mirrored core-to-finish pairings qualify.
/// Prefer the actual core observation, otherwise keep a deterministic side.
fn resolve(core: &Wall, tile: &MaterialTile, pairs: &[Pair<'_>]) -> Option<Proposal> {
    let [a, b] = pairs else { return None };
    let eps = roundoff(core);
    let (a, b) = if a.offsets[0] < b.offsets[0] {
        (a, b)
    } else {
        (b, a)
    };
    let facing = b.offsets[0];
    if a.offsets[0].abs() > eps
        || facing < 0.04 * core.thickness
        || a.offsets[1].min(b.offsets[1]).abs() > eps
        || (a.offsets[1].max(b.offsets[1]) - facing).abs() > 3e-5 * core.thickness
    {
        return None;
    }
    let mut sources = [a.sources, b.sources].concat();
    sources.sort_unstable_by(|a, b| draw_path(a).cmp(draw_path(b)));
    if sources
        .windows(2)
        .any(|pair| draw_path(pair[0]) == draw_path(pair[1]))
    {
        return None;
    }
    sources.push(&tile.id);
    sources.sort_unstable();
    Some(Proposal {
        owner: a.index,
        other: b.index,
        extent: PlacementExtent {
            start: core.start,
            end: core.end,
            thickness: Some(core.thickness),
            source_ids: sources.into_iter().map(str::to_owned).collect(),
        },
        area: corners(core.start, core.end, core.thickness),
        eps,
    })
}

pub(crate) fn apply(page: &mut PageScan) -> Result<(), String> {
    if page.material_tiles.is_empty() || !authored_scope::supports_local(page) {
        return Ok(());
    }
    select(page)
}

fn select(page: &mut PageScan) -> Result<(), String> {
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing partition decisions")?;
    if page.walls.len() != decisions.len() {
        return Err("misaligned partition decisions".into());
    }
    let candidates: Vec<_> = page
        .walls
        .iter()
        .zip(decisions)
        .enumerate()
        .filter_map(|(i, (w, d))| competing(w, d).then_some((i, w)))
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let tiles: Vec<_> = page
        .material_tiles
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let layer = t.layer.as_deref()?;
            if !interior_layer(layer) {
                return None;
            }
            let core = body(t, page.page_number, i)?;
            (core.start.distance(core.end) >= 5. * core.thickness).then_some((t, core))
        })
        .collect();
    if tiles.is_empty() {
        return Ok(());
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(decisions)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let occupied = occupied(page, &ready);
    let per_tile = candidates
        .iter()
        .fold(occupied.len() + tiles.len(), |n, (_, w)| {
            n.saturating_add(1 + w.source_ids.len())
        });
    let end_count = tiles
        .iter()
        .filter(|(t, _)| t.id.ends_with(":visible-end"))
        .count();
    let end_work = end_count.saturating_mul(
        page.primitives
            .len()
            .saturating_add(page.walls.len())
            .saturating_add(page.openings.len()),
    );
    if per_tile
        .saturating_mul(tiles.len())
        .saturating_add(page.primitives.len())
        .saturating_add(end_work)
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
    let mut proposals = vec![];
    for (t, core) in tiles {
        let proposal = if t.id.ends_with(":visible-end") {
            terminal::propose(page, &core, t, &candidates, &ink)
        } else {
            let pairs: Vec<_> = candidates
                .iter()
                .filter_map(|&(i, w)| pair(i, w, &core, t, &ink))
                .take(3)
                .collect();
            resolve(&core, t, &pairs)
        };
        if let Some(p) = proposal
            && !occupied
                .iter()
                .any(|o| overlaps(p.area, o.outline, p.eps) || beside_ready_wall(&core, o.outline))
        {
            proposals.push(p);
        }
    }
    let decisions = page.placement_decisions.as_mut().expect("checked above");
    for (i, p) in proposals.iter().enumerate() {
        if proposals.iter().enumerate().any(|(j, q)| {
            i != j
                && (p.owner == q.owner
                    || p.owner == q.other
                    || p.other == q.owner
                    || p.other == q.other
                    || overlaps(p.area, q.area, p.eps.max(q.eps)))
        }) {
            continue;
        }
        let d = &mut decisions[p.owner];
        d.status = WallStatus::Ready;
        d.reason = WallReason::SourceBoundedInsulatedPartition;
        d.support_wall_ids = vec![page.walls[p.other].id.clone()];
        d.support_source_ids.clone_from(&p.extent.source_ids);
        d.placement_extent = Some(p.extent.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::placement::painted_junctions::tests::fixture;

    pub(super) fn sample(mirrored: bool, angle: f64) -> PageScan {
        let (mut page, decisions) = fixture(0., 1., false);
        let axis = Point::new(angle.cos(), angle.sin());
        let normal = Point::new(-axis.y, axis.x);
        let at = |x, y| Point::new(220., 140.) + axis * x + normal * y;
        let layer = Some("A-WALL-INTERIOR".to_string());
        let p = Point::new;
        let stroke = [
            p(0., 1.),
            p(0.2, 0.8),
            p(0.1, 0.2),
            p(0.5, 0.),
            p(0.9, 0.2),
            p(0.8, 0.8),
            p(1., 1.),
        ];
        let tile = MaterialTile {
            id: "batt".into(),
            layer: layer.clone(),
            outline: [at(0., -5.), at(160., -5.), at(160., 5.), at(0., 5.)],
            origin: at(0., -5.),
            repeat: axis * 11.,
            across: normal * 10.,
            strokes: stroke.windows(2).map(|s| [s[0], s[1]]).collect(),
        };
        assert!(crate::placement::insulation::batting(&tile.strokes));
        page.material_tiles = vec![tile];
        page.primitives.clear();
        page.walls.clear();
        page.placement_decisions = Some(vec![]);
        let limits: [[f64; 2]; 2] = if mirrored {
            [[-6., 5.], [-5., 6.]]
        } else {
            [[-6., 6.], [-5., 5.]]
        };
        for (i, [low, high]) in limits.into_iter().enumerate() {
            let mut ids = vec![];
            for (j, y) in [low, high].into_iter().enumerate() {
                let id = format!("face-{i}-{j}");
                page.primitives.push(Primitive {
                    id: id.clone(),
                    layer: layer.clone(),
                    layer_category_override: None,
                    stroke_width: (y.abs() == 5.).then_some(0.1),
                    shape: Shape::Line {
                        start: at(160., y),
                        end: at(0., y),
                    },
                });
                ids.push(id);
            }
            let mut d = decisions[0].clone();
            d.wall_id = format!("observation-{i}");
            page.walls.push(Wall {
                id: d.wall_id.clone(),
                page: 1,
                start: at(160., (low + high) * 0.5),
                end: at(-11., (low + high) * 0.5),
                thickness: high - low,
                body: BodyEvidence::ParallelFaces,
                curve: None,
                source_ids: ids,
                requires_review: true,
            });
            page.placement_decisions.as_mut().unwrap().push(d);
        }
        page
    }

    #[test]
    fn recovers_only_finite_batt_between_competing_faces() {
        for angle in [0., 0.6, 1.45] {
            for mirrored in [true, false] {
                let mut page = sample(mirrored, angle);
                let before = page.walls.clone();
                select(&mut page).unwrap();
                let d = page.placement_decisions.as_ref().unwrap();
                assert_eq!(d[0].status, WallStatus::Review);
                assert_eq!(d[1].reason, WallReason::SourceBoundedInsulatedPartition);
                assert_eq!(d[1].support_source_ids.len(), 5);
                let placed = effective_wall(&page.walls[1], Some(&d[1]));
                assert!((placed.thickness - 10.).abs() < 1e-9);
                assert!((placed.start.distance(placed.end) - 160.).abs() < 1e-9);
                assert!(placed.start.distance(Point::new(220., 140.)) < 1e-9);
                assert_eq!(before, page.walls);
            }
        }
    }

    #[test]
    fn clipped_flank_needs_the_matching_door_terminal_and_two_exterior_faces() {
        let p = Point::new;
        let mut page = sample(false, 0.);
        let tile = &mut page.material_tiles[0];
        tile.id.push_str(":visible-end");
        page.walls[0].start = p(382., 140.);
        page.walls[0].end = p(140., 140.);
        page.walls[1].start = p(382., 140.);
        page.walls[1].end = p(220., 140.);
        for (y, prim) in [135., 145.].into_iter().zip(&mut page.primitives[2..]) {
            prim.shape = Shape::Line {
                start: p(220., y),
                end: p(382., y),
            };
            prim.stroke_width = None;
        }
        for (id, layer, x, y0, y1) in [
            ("stop-a", "A-WALL-EXTERIOR", 380., 80., 145.),
            ("stop-b", "A-WALL-EXTERIOR", 382., 80., 145.),
            ("cap-a", "A-WALL-INTERIOR", 220., 135., 138.),
            ("cap-b", "A-WALL-INTERIOR", 220., 138., 145.),
        ] {
            page.primitives.push(Primitive {
                id: id.into(),
                layer: Some(layer.into()),
                stroke_width: Some(0.1),
                layer_category_override: None,
                shape: Shape::Line {
                    start: p(x, y0),
                    end: p(x, y1),
                },
            });
        }
        let mut door = crate::openings::physical_jambs::tests::fixture().2;
        door.start = p(170., 140.);
        door.end = p(217., 140.);
        door.host_wall_id = page.walls[0].id.clone();
        door.host_wall_ids = vec![door.host_wall_id.clone()];
        door.source_ids.push("cap-a".into());
        page.openings.push(door);
        for i in 0..6 {
            let mut candidate = page.clone();
            match i {
                0 => (),
                1 => candidate.openings[0].source_ids.clear(),
                2 => candidate.primitives[5].stroke_width = None,
                3 => candidate.primitives[6].layer = Some("A-FURNITURE".into()),
                4 => candidate.primitives[4].layer = Some("A-DIMENSION".into()),
                _ => {
                    candidate.primitives[7].shape = Shape::Line {
                        start: p(220., 138.1),
                        end: p(220., 145.),
                    }
                }
            }
            select(&mut candidate).unwrap();
            let decision = &candidate.placement_decisions.as_ref().unwrap()[1];
            assert_eq!(decision.status == WallStatus::Ready, i == 0, "case {i}");
            if i == 0 {
                let extent = decision.placement_extent.as_ref().unwrap();
                assert_eq!(extent.start, p(220., 140.));
                assert_eq!(extent.end, p(380., 140.));
            }
        }
    }

    #[test]
    fn ambiguous_axes_missing_wall_ink_and_blocked_openings_stay_unplaced() {
        for case in 0..8 {
            let mut page = sample(true, 0.);
            match case {
                0 => page.primitives[1].layer = Some("cabinet".into()),
                1 => page.primitives[1].stroke_width = None,
                2 => page.material_tiles[0].origin.y += 0.1,
                3 => {
                    let mut opening = crate::openings::physical_jambs::tests::fixture().2;
                    opening.start = Point::new(280., 140.);
                    opening.end = Point::new(340., 140.);
                    page.openings.push(opening);
                }
                4 => {
                    let mut extra = page.material_tiles[0].clone();
                    extra.id = "second tile".into();
                    page.material_tiles.push(extra);
                }
                5 => page.walls[1].source_ids.clear(),
                6 => page.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Ready,
                _ => {
                    page.primitives[2].shape = Shape::Line {
                        start: Point::new(220.2, 135.),
                        end: Point::new(380., 135.),
                    }
                }
            }
            let before = page.placement_decisions.clone();
            select(&mut page).unwrap();
            assert_eq!(before, page.placement_decisions, "case {case}");
        }
    }
}
