//! Recover exact exterior batt stock inside a longer observed wall envelope.
use super::{Frame, Rail, body, draw_path, exterior_layer};
use crate::{
    model::{BodyEvidence, LayerKind, PageScan, Primitive, Shape, Wall},
    placement::{
        WallDecision, WallReason, WallStatus, authored_scope, effective_wall,
        exterior_piers::{corners, overlaps},
        masked_junction_stock::occupied,
        original_wall_observations, roundoff,
    },
    semantics::wall_route,
};
use std::{borrow::Cow, collections::HashMap};

mod outlined;
mod partition_fragments;

const PREFIX: &str = "finite-exterior-batt:";
const REASON: WallReason = WallReason::SourceBoundedExteriorCore;
const MAX_WORK: usize = 2_000_000;

pub(crate) fn is_finite_batt(wall: &Wall) -> bool {
    wall.id.starts_with(PREFIX)
}

fn structural_layer(line: &Primitive) -> Option<&str> {
    line.layer.as_deref().filter(|name| {
        exterior_layer(name)
            && (line.layer_category_override.is_none() || line.layer_kind() == LayerKind::Wall)
    })
}

struct Tile<'a> {
    id: &'a str,
    layer: &'a str,
    body: Wall,
}

fn close(a: f64, b: f64, eps: f64) -> bool {
    (a - b).abs() <= eps
}

fn lining_range(frame: &Frame, lining: &Wall, eps: f64) -> Option<(f64, f64)> {
    let [(a, u), (b, v)] = [frame.local(lining.start), frame.local(lining.end)];
    let half = lining.thickness * 0.5;
    ((0.35 * frame.half..1.5 * frame.half).contains(&lining.thickness)
        && close(a.min(b), 0., eps)
        && close(a.max(b), frame.length, eps)
        && close(u, v, eps)
        && close(u.abs() - half, frame.half, eps))
    .then_some((u - half, u + half))
}

fn envelope(frame: &Frame, observation: &Wall, lining: (f64, f64), eps: f64) -> Option<[f64; 2]> {
    if observation.body != BodyEvidence::ParallelFaces || observation.curve.is_some() {
        return None;
    }
    let [(a, u), (b, v)] = [frame.local(observation.start), frame.local(observation.end)];
    let half = observation.thickness * 0.5;
    let (lo, hi) = (u - half, u + half);
    let lining_depth = lining.1 - lining.0;
    let backing = if lining.0 < 0. {
        (close(hi, frame.half, eps), lining.0 - lo)
    } else {
        (close(lo, -frame.half, eps), hi - lining.1)
    };
    // The observation can continue past either cap. Its extra depth past
    // the lining must remain a narrow facing on that same side.
    (close(u, v, eps)
        && a.min(b) <= eps
        && a.max(b) >= frame.length - eps
        && (a.min(b) < -eps || a.max(b) > frame.length + eps)
        && backing.0
        && (-eps..=lining_depth * 0.5).contains(&backing.1))
    .then_some([lo, hi])
}

fn complete_rail<'a>(
    lines: &[Rail<'a>],
    frame: &Frame,
    offset: f64,
    eps: f64,
    eligible: impl Fn(&str) -> bool,
) -> Option<&'a str> {
    lines.iter().find_map(|line| {
        let [(a, u), (b, v)] = line.ends.map(|p| frame.local(p));
        (close(a.min(b), 0., eps)
            && close(a.max(b), frame.length, eps)
            && close(u, offset, eps)
            && close(v, offset, eps)
            && eligible(line.id))
        .then_some(line.id)
    })
}

fn cap_pair<'a>(
    mut parts: Vec<(f64, f64, &'a str)>,
    lo: f64,
    hi: f64,
    eps: f64,
) -> Option<[&'a str; 2]> {
    parts.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(a.1.total_cmp(&b.1))
            .then(a.2.cmp(b.2))
    });
    // Only count two separately authored pieces with a shared interior
    // endpoint. Neither a convenient crossing line nor a nearly closed gap
    // can serve as a material terminal.
    for &(start, joint, first) in &parts {
        if !close(start, lo, eps) || joint <= lo + eps || joint >= hi - eps {
            continue;
        }
        let index = parts.partition_point(|p| p.0 < joint - eps);
        if let Some(&(_, _, second)) = parts[index..]
            .iter()
            .take_while(|p| p.0 <= joint + eps)
            .find(|(_, end, id)| close(*end, hi, eps) && draw_path(id) != draw_path(first))
        {
            return Some([first, second]);
        }
    }
    None
}

fn cap<'a>(
    lines: &[Rail<'a>],
    frame: &Frame,
    station: f64,
    bounds: (f64, f64),
    eps: f64,
    eligible: impl Fn(&str) -> bool,
) -> Option<[&'a str; 2]> {
    let parts = lines
        .iter()
        .filter_map(|line| {
            let [(a, u), (b, v)] = line.ends.map(|p| frame.local(p));
            (close(a, station, eps) && close(b, station, eps) && eligible(line.id)).then_some((
                u.min(v),
                u.max(v),
                line.id,
            ))
        })
        .collect();
    cap_pair(parts, bounds.0, bounds.1, eps)
}

struct Proposal {
    wall: Wall,
    observed_index: usize,
    support_source_ids: Vec<String>,
}

fn propose(
    index: usize,
    tile: &Tile<'_>,
    tiles: &[(usize, Tile<'_>)],
    lines: &[Rail<'_>],
    observed: &[Wall],
    decisions: &[WallDecision],
) -> Option<Proposal> {
    let frame = Frame::new(&tile.body);
    let eps = roundoff(&tile.body);
    if frame.length < 5. * tile.body.thickness {
        return None;
    }
    let mut linings = tiles
        .iter()
        .filter(|(_, other)| other.layer == tile.layer && other.id != tile.id)
        .filter_map(|(_, other)| Some((other, lining_range(&frame, &other.body, eps)?)));
    let (lining, range) = linings.next()?;
    if linings.next().is_some() {
        return None;
    }
    let independent =
        |id: &str| draw_path(id) != draw_path(tile.id) && draw_path(id) != draw_path(lining.id);
    let outer_lining = if range.0 < 0. { range.0 } else { range.1 };
    let rails = [
        complete_rail(lines, &frame, -frame.half, eps, independent)?,
        complete_rail(lines, &frame, frame.half, eps, independent)?,
        complete_rail(lines, &frame, outer_lining, eps, independent)?,
    ];
    if draw_path(rails[0]) == draw_path(rails[1]) {
        return None;
    }
    let mut witnesses = observed
        .iter()
        .zip(decisions)
        .enumerate()
        .filter(|(_, (_, d))| d.status == WallStatus::Review)
        .filter_map(|(i, (wall, _))| {
            let [lo, hi] = envelope(&frame, wall, range, eps)?;
            let source = |id: &str| wall.source_ids.iter().any(|source| source == id);
            Some((
                i,
                complete_rail(lines, &frame, lo, eps, source)?,
                complete_rail(lines, &frame, hi, eps, source)?,
            ))
        });
    let (observed_index, wall_lo, wall_hi) = witnesses.next()?;
    if witnesses.next().is_some() || draw_path(wall_lo) == draw_path(wall_hi) {
        return None;
    }
    let bounds = (range.0.min(-frame.half), range.1.max(frame.half));
    let first = cap(lines, &frame, 0., bounds, eps, independent)?;
    let last = cap(lines, &frame, frame.length, bounds, eps, independent)?;
    let mut wall = tile.body.clone();
    wall.id = format!("{PREFIX}{}:{}", wall.page, index + 1);
    wall.source_ids = rails[..2].iter().map(|id| (*id).to_owned()).collect();
    wall.source_ids.sort();
    let mut support_source_ids: Vec<_> = rails
        .into_iter()
        .chain(first)
        .chain(last)
        .chain([wall_lo, wall_hi, tile.id, lining.id])
        .map(str::to_owned)
        .collect();
    support_source_ids.sort();
    support_source_ids.dedup();
    Some(Proposal {
        wall,
        observed_index,
        support_source_ids,
    })
}

pub(crate) fn append_finite_batts(
    page: &mut PageScan,
    outlined_stock: bool,
    short_piers: bool,
) -> Result<(), String> {
    if page.material_tiles.is_empty()
        || page.material_tiles.len().saturating_mul(
            page.primitives
                .len()
                .saturating_add(page.walls.len())
                .saturating_add(page.material_tiles.len()),
        ) > MAX_WORK
        || !authored_scope::supports_local(page)
    {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing exterior batt decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("invalid exterior batt placement input".into());
    }
    let mut ink: HashMap<&str, Vec<Rail<'_>>> = HashMap::new();
    for line in &page.primitives {
        let Some(layer) = structural_layer(line) else {
            continue;
        };
        if line.stroke_width.is_none() || line.id.contains(":clip:") {
            continue;
        }
        if let Shape::Line { start, end } = line.shape {
            ink.entry(layer).or_default().push(Rail {
                id: &line.id,
                ends: [start, end],
                stroked: true,
            });
        }
    }
    let tiles: Vec<_> = page
        .material_tiles
        .iter()
        .enumerate()
        .filter_map(|(i, tile)| {
            let layer = tile
                .layer
                .as_deref()
                .filter(|layer| ink.contains_key(layer))?;
            Some((
                i,
                Tile {
                    id: &tile.id,
                    layer,
                    body: body(tile, page.page_number, i)?,
                },
            ))
        })
        .collect();
    let observed = original_wall_observations(page);
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(decisions)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let occupied = occupied(page, &ready);
    let mut proposals = Vec::new();
    for (i, tile) in &tiles {
        let w = &tile.body;
        let area = corners(w.start, w.end, w.thickness);
        let eps = roundoff(w);
        if occupied
            .iter()
            .any(|guard| overlaps(area, guard.outline, eps))
        {
            continue;
        }
        if let Some(proof) = propose(*i, tile, &tiles, &ink[tile.layer], observed, decisions) {
            proposals.push((proof, area));
        }
    }
    let mut disputed = vec![false; proposals.len()];
    let mut partners = Vec::new();
    for (i, (a, area)) in proposals.iter().enumerate() {
        let frame = Frame::new(&a.wall);
        let eps = roundoff(&a.wall);
        for (j, (b, other)) in proposals.iter().enumerate().skip(i + 1) {
            if overlaps(*area, *other, eps.max(roundoff(&b.wall))) {
                disputed[i] = true;
                disputed[j] = true;
            } else if a.observed_index == b.observed_index {
                let [(p, u), (q, v)] = [frame.local(b.wall.start), frame.local(b.wall.end)];
                if close(u, 0., eps)
                    && close(v, 0., eps)
                    && close(a.wall.thickness, b.wall.thickness, eps)
                    && (p.min(q) >= frame.length + a.wall.thickness
                        || p.max(q) <= -a.wall.thickness)
                {
                    partners.push((i, j));
                }
            }
        }
    }
    let mut repeated = vec![false; proposals.len()];
    for (i, j) in partners {
        if !disputed[i] && !disputed[j] {
            repeated[i] = true;
            repeated[j] = true;
        }
    }
    let admitted: Vec<_> = proposals
        .into_iter()
        .enumerate()
        .filter_map(|(i, (p, _))| {
            if disputed[i] || !repeated[i] {
                return None;
            }
            let wall = p.wall;
            let decision = WallDecision {
                wall_id: wall.id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("p{}:{}", page.page_number, wall.id),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![observed[p.observed_index].id.clone()],
                support_source_ids: p.support_source_ids,
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            };
            Some((wall, decision))
        })
        .collect();
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing exterior batt decisions")?;
    for (wall, decision) in admitted {
        page.semantics.routing.push(wall_route(&wall));
        page.walls.push(wall);
        decisions.push(decision);
    }
    if outlined_stock {
        outlined::append(page)?;
        partition_fragments::append(page, short_piers)?;
    }
    Ok(())
}

pub(crate) fn rewind_finite_batts(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let Some(first) = page.walls.iter().position(is_finite_batt) else {
        if page
            .semantics
            .routing
            .iter()
            .any(|row| row.entity_id.starts_with(PREFIX))
        {
            return Err("exterior batt route has no wall".into());
        }
        return Ok(false);
    };
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing exterior batt decisions")?;
    if decisions.len() != page.walls.len()
        || !page.walls[first..]
            .iter()
            .zip(&decisions[first..])
            .all(|(w, d)| {
                is_finite_batt(w)
                    && w.id == d.wall_id
                    && d.status == WallStatus::Ready
                    && d.reason == REASON
            })
    {
        return Err("invalid exterior batt placement suffix".into());
    }
    let base = page.to_mut();
    base.walls.truncate(first);
    base.placement_decisions
        .as_mut()
        .ok_or("missing exterior batt decisions")?
        .truncate(first);
    base.semantics
        .routing
        .retain(|row| !row.entity_id.starts_with(PREFIX));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{layers::LayerCategory, model::Point};

    #[test]
    fn localized_wall_layer_respects_explicit_non_wall_override() {
        let mut rail = Primitive {
            id: "native-rail".into(),
            layer: Some("Yttervegger".into()),
            stroke_width: Some(0.2),
            layer_category_override: None,
            shape: Shape::Line {
                start: Point::new(0., 0.),
                end: Point::new(20., 0.),
            },
        };
        assert_eq!(rail.layer_kind(), LayerKind::Unknown);
        assert_eq!(structural_layer(&rail), Some("Yttervegger"));
        rail.layer_category_override = Some(LayerCategory::Furniture);
        assert_eq!(structural_layer(&rail), None);
    }

    #[test]
    fn cap_needs_two_independent_connected_parts_inside_material() {
        let eps = 1e-10;
        let exact = vec![(2., 4., "b:subpath:1"), (0., 2., "a:subpath:1")];
        assert_eq!(
            cap_pair(exact, 0., 4., eps),
            Some(["a:subpath:1", "b:subpath:1"])
        );
        for invalid in [
            vec![(0., 2., "a"), (2.01, 4., "b")],
            vec![(0., 2., "a"), (2., 4.01, "b")],
            vec![(0., 4., "a")],
            vec![(0., 2., "a:subpath:1"), (2., 4., "a:subpath:2")],
        ] {
            assert!(cap_pair(invalid, 0., 4., eps).is_none());
        }
    }
}
