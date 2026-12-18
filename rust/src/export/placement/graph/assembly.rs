//! A three-way partition contact must be supported by the source facing
//! lines and insulation. These logical links never extend a placement solid.
use crate::{
    model::{LayerKind, PageScan, Point, Shape, Wall},
    placement::{WallReason, connections::ConnectionKind, insulation::MaterialTile, wall_layers},
};
use std::collections::{HashMap, HashSet};

mod staggered;
#[cfg(test)]
mod tests;

pub(super) struct Contact<'a> {
    pub(super) ends: [Point; 2],
    pub(super) walls: [&'a str; 3],
    pub(super) sources: Vec<&'a str>,
}

pub(super) struct LiningContact<'a> {
    pub(super) ends: [Point; 2],
    pub(super) walls: [&'a str; 2],
    pub(super) sources: Vec<&'a str>,
}

/// The source can end an interior wall at a service lining instead of
/// continuing it through to the exterior core. Require a complete chain:
/// matching drawn cap, inboard batt tile, visible opaque separator strip,
/// independently supported core tile. None is an implied distance snap.
pub(super) fn lining_contacts<'a>(
    page: &'a PageScan,
    ready: &HashSet<&str>,
) -> Vec<LiningContact<'a>> {
    let Some(paint) = &page.placement_paint_ids else {
        return vec![];
    };
    if paint.is_empty() || page.material_tiles.is_empty() {
        return vec![];
    }
    let paint: HashSet<_> = paint.iter().collect();
    let walls: HashMap<_, _> = page
        .walls
        .iter()
        .filter(|w| ready.contains(w.id.as_str()) && w.curve.is_none())
        .map(|w| (&w.id, w))
        .collect();
    let tiles: HashMap<_, _> = page.material_tiles.iter().map(|t| (&t.id, t)).collect();
    let mut stems = Vec::new();
    let mut hosts = Vec::new();
    for d in page.placement_decisions.iter().flatten() {
        let Some(&w) = walls.get(&d.wall_id) else {
            continue;
        };
        for tile in d
            .support_source_ids
            .iter()
            .filter_map(|id| tiles.get(id).copied())
        {
            if tile
                .layer
                .as_deref()
                .is_some_and(crate::layers::is_named_exterior_wall)
            {
                hosts.push((w, tile));
            } else {
                for (tip, other) in [(w.start, w.end), (w.end, w.start)] {
                    if let Some(arm) = arm(w, tile, false, tip, other) {
                        stems.push(arm);
                    }
                }
            }
        }
    }
    let Some(mut work) = 4_000_000usize.checked_sub(stems.len().saturating_mul(hosts.len())) else {
        return vec![];
    };
    let apertures = apertures(page);
    let mut out = Vec::new();
    for stem in stems {
        let mut found = None;
        for &(host, core) in &hosts {
            let (hit, t) = crate::model::on_segment(stem.tip, host.start, host.end);
            let axis = (host.end - host.start).unit();
            let depth = (hit - stem.tip).dot(stem.outward);
            if !((0.0..1.0).contains(&t)
                && axis.dot(stem.outward).abs() < 1e-6
                && depth > 0.5 * host.thickness
                && depth < 1.5 * host.thickness)
            {
                continue;
            }
            let Some(remaining) = work.checked_sub(
                page.primitives
                    .len()
                    .saturating_mul(3)
                    .saturating_add(tiles.len())
                    .saturating_add(apertures.len()),
            ) else {
                return vec![];
            };
            work = remaining;
            let Some(link) = lining_contact(page, &paint, &apertures, stem, host, core, hit) else {
                continue;
            };
            if found.replace(link).is_some() {
                found = None;
                break;
            }
        }
        out.extend(found);
    }
    out
}

fn lining_contact<'a>(
    page: &'a PageScan,
    paint: &HashSet<&String>,
    openings: &[[Point; 2]],
    stem: Arm<'a>,
    host: &'a Wall,
    core: &'a MaterialTile,
    hit: Point,
) -> Option<LiningContact<'a>> {
    let layer = core.layer.as_deref()?;
    let dir = stem.outward;
    let axis = Point::new(-dir.y, dir.x);
    let half = stem.width * 0.5;
    let eps = stem.width * 3e-5;
    let depth = (hit - stem.tip).dot(dir);
    if intersects_aperture(
        openings,
        (hit + stem.tip) * 0.5,
        axis,
        dir,
        half + eps,
        depth * 0.5 + eps,
    ) {
        return None;
    }
    let band = |pts: &[Point]| -> Option<(f64, f64)> {
        let mut x = [f64::INFINITY, f64::NEG_INFINITY];
        let mut y = x;
        for p in pts {
            let delta = *p - stem.tip;
            let (u, v) = (delta.dot(axis), delta.dot(dir));
            x = [x[0].min(u), x[1].max(u)];
            y = [y[0].min(v), y[1].max(v)];
        }
        if x[0] > -half + eps || x[1] < half - eps || y[1] - y[0] <= eps {
            return None;
        }
        let mut corners = 0u8;
        for p in pts {
            let delta = *p - stem.tip;
            let (u, v) = (delta.dot(axis), delta.dot(dir));
            let i = usize::from((x[1] - u).abs() <= eps);
            let j = usize::from((y[1] - v).abs() <= eps);
            if (x[i] - u).abs() > eps || (y[j] - v).abs() > eps {
                return None;
            }
            corners |= 1 << (2 * i + j);
        }
        (corners == 15).then_some((y[0], y[1]))
    };
    let (face, back) = band(&core.outline)?;
    if face <= eps || face >= depth || back <= depth || core.repeat.unit().dot(dir).abs() > 1e-6 {
        return None;
    }
    let mut liners = page.material_tiles.iter().filter_map(|tile| {
        if tile.layer != core.layer || tile.repeat.unit().dot(dir).abs() > 1e-6 {
            return None;
        }
        let (lo, hi) = band(&tile.outline)?;
        ((eps..=half * 0.3).contains(&lo)
            && hi < face - eps
            && (hi - lo - tile.across.norm()).abs() <= eps
            && face - hi < (hi - lo) * 0.1)
            .then_some((lo, hi, tile))
    });
    let (length, lining_face, liner) = liners.next()?;
    if liners.next().is_some() {
        return None;
    }
    let seam = page.primitives.iter().find(|p| {
        if p.layer.as_deref() != Some(layer)
            || !paint.contains(&p.id)
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
        {
            return false;
        }
        let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
        else {
            return false;
        };
        (points.len() == 4 || (points.len() == 5 && points.first() == points.last()))
            && band(points)
                .is_some_and(|(a, b)| (a - lining_face).abs() <= eps && (b - face).abs() <= eps)
    })?;
    let cap = Wall {
        start: stem.tip,
        end: stem.tip + dir * length,
        ..stem.wall.clone()
    };
    let mut sources = wall_layers::lined_cap_contact(page, &cap, stem.tile, layer)?;
    sources.extend([
        stem.tile.id.as_str(),
        liner.id.as_str(),
        seam.id.as_str(),
        core.id.as_str(),
    ]);
    sources.sort_unstable();
    sources.dedup();
    Some(LiningContact {
        ends: [stem.tip, hit],
        walls: [&stem.wall.id, &host.id],
        sources,
    })
}

#[derive(Clone, Copy)]
struct Arm<'a> {
    wall: &'a Wall,
    tile: &'a MaterialTile,
    tip: Point,
    core: Point,
    outward: Point,
    width: f64,
}

/// An asymmetric visible facing may stop short of the measured insulation
/// end plane. Only the original, independently supported core can supply
/// that plane. The physical endpoint is still retained in `tip`.
fn arm<'a>(
    wall: &'a Wall,
    tile: &'a MaterialTile,
    facing: bool,
    tip: Point,
    other: Point,
) -> Option<Arm<'a>> {
    let outward = (tip - other).unit();
    let normal = Point::new(-outward.y, outward.x);
    let eps = wall.thickness * 3e-5;
    if wall.curve.is_some()
        || wall.thickness <= 0.
        || outward.norm() == 0.
        || tile.repeat.unit().cross(outward).abs() > 1e-6
        || !tile
            .layer
            .as_deref()
            .is_some_and(crate::layers::is_named_wall)
    {
        return None;
    }
    let offset = tile.outline.map(|p| (p - tip).dot(normal));
    let lo = offset.into_iter().fold(f64::INFINITY, f64::min);
    let hi = offset.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let width = hi - lo;
    if (width - tile.across.norm()).abs() > eps
        || lo < -0.5 * wall.thickness - eps
        || hi > 0.5 * wall.thickness + eps
    {
        return None;
    }
    let core = if facing {
        let end = tile
            .outline
            .into_iter()
            .map(|p| (p - tip).dot(outward))
            .fold(f64::NEG_INFINITY, f64::max);
        if !(-eps..=0.15 * wall.thickness).contains(&end) || width < 0.85 * wall.thickness {
            return None;
        }
        tip + normal * lo.midpoint(hi) + outward * end
    } else {
        if (width - wall.thickness).abs() > eps {
            return None;
        }
        tip
    };
    Some(Arm {
        wall,
        tile,
        tip,
        core,
        outward,
        width,
    })
}

/// Verify a full-width opposite rail and both short return strokes. They
/// meet the two stem faces exactly, even where a separately drawn facing
/// reaches the course before the underlying stem core.
fn rails<'a>(
    page: &'a PageScan,
    stem: Arm,
    a: Point,
    b: Point,
    half: f64,
    depth: f64,
) -> Option<[&'a str; 3]> {
    let eps = half * 6e-5;
    let dir = stem.outward;
    let [u, v] = [a, b].map(|p| p - dir * half);
    let [c, d] = [a, b].map(|p| p + dir * half);
    let mut far = None;
    let mut returns = [None, None];
    for p in &page.primitives {
        if p.layer != stem.tile.layer
            || !p.stroke_width.is_some_and(|w| w > 0.)
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
        {
            continue;
        }
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        for (x, y) in [(start, end), (end, start)] {
            if x.distance(c) <= eps && y.distance(d) <= eps {
                far = Some(p.id.as_str());
            }
            for (i, target) in [u, v].into_iter().enumerate() {
                let step = (x - y).dot(dir);
                if x.distance(target) <= eps
                    && (x - y).cross(dir).abs() <= eps
                    && (eps..=half * 0.3).contains(&step)
                    && (depth <= eps || (step - depth).abs() <= eps)
                {
                    returns[i] = Some((p.id.as_str(), step));
                }
            }
        }
    }
    let [Some((l, dl)), Some((r, dr))] = returns else {
        return None;
    };
    ((dl - dr).abs() <= eps).then_some([far?, l, r])
}

fn assemble<'a>(
    page: &'a PageScan,
    arms: &[Arm<'a>],
    stem: Arm<'a>,
    openings: &[[Point; 2]],
    work: &mut usize,
) -> Option<[Contact<'a>; 3]> {
    let mut sides = [None, None];
    let eps = stem.width * 3e-5;
    for &arm in arms {
        if arm.tile.layer != stem.tile.layer || arm.outward.dot(stem.outward).abs() > 1e-6 {
            continue;
        }
        let delta = arm.core - stem.core;
        let axial = delta.dot(stem.outward);
        let across = delta.dot(arm.outward);
        if (across + stem.width * 0.5).abs() > eps
            || !(arm.width * 0.5 - eps..=arm.width * 0.65 + eps).contains(&axial)
        {
            continue;
        }
        let side = usize::from(stem.outward.cross(arm.outward) > 0.);
        if sides[side].replace(arm).is_some() {
            return None;
        }
    }
    let [Some(a), Some(b)] = sides else {
        return None;
    };
    if a.wall.id == b.wall.id
        || a.tile.id == b.tile.id
        || (a.width - b.width).abs() > eps
        || (a.core - b.core).dot(stem.outward).abs() > eps
    {
        return None;
    }
    *work = work.checked_sub(
        page.primitives
            .len()
            .checked_mul(3)?
            .checked_add(openings.len())?,
    )?;
    let center = (a.core + b.core) * 0.5;
    let half = a.width * 0.5;
    let depth = (center - stem.core).dot(stem.outward) - half;
    // Veto the entire union envelope of arms and returns. Include the
    // measured threshold, which may be wider than the original door leaf.
    let x = (b.core - a.core).unit();
    let y = stem.outward;
    let extent = |axis: Point, initial: f64| {
        [a.tip, b.tip, stem.tip]
            .into_iter()
            .map(|p| (p - center).dot(axis).abs())
            .fold(initial, f64::max)
            + eps
    };
    let dx = extent(x, a.core.distance(b.core) * 0.5);
    let dy = extent(y, half);
    if intersects_aperture(openings, center, x, y, dx, dy) {
        return None;
    }
    let rails = rails(page, stem, a.core, b.core, half, depth)?;
    let bridge = Wall {
        start: a.core,
        end: b.core,
        thickness: a.width,
        ..a.wall.clone()
    };
    let mut sources = wall_layers::partition_batt_contact(page, &bridge, [a.tile, b.tile])?;
    sources.extend(rails);
    sources.extend([
        a.tile.id.as_str(),
        b.tile.id.as_str(),
        stem.tile.id.as_str(),
    ]);
    sources.sort_unstable();
    sources.dedup();
    let tips = [a, b, stem];
    Some([0, 1, 2].map(|i| Contact {
        ends: [tips[i].tip, center],
        walls: [0, 1, 2].map(|k| tips[(i + k) % 3].wall.id.as_str()),
        sources: sources.clone(),
    }))
}

pub(super) fn intersects_aperture(
    openings: &[[Point; 2]],
    center: Point,
    x: Point,
    y: Point,
    dx: f64,
    dy: f64,
) -> bool {
    openings.iter().any(|edge| {
        let [u, v] = edge.map(|p| p - center);
        // Separating axes of the box and the finite portal segment.
        for (axis, r) in [(x, dx), (y, dy)] {
            if u.dot(axis).min(v.dot(axis)) > r || u.dot(axis).max(v.dot(axis)) < -r {
                return false;
            }
        }
        let d = v - u;
        d.cross(u).abs() <= d.cross(x).abs() * dx + d.cross(y).abs() * dy
    })
}

pub(super) fn contacts<'a>(page: &'a PageScan, ready: &HashSet<&str>) -> Vec<[Contact<'a>; 3]> {
    if page.material_tiles.is_empty() {
        return vec![];
    }
    let tiles: HashMap<_, _> = page
        .material_tiles
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    let decisions: HashMap<_, _> = page
        .placement_decisions
        .iter()
        .flatten()
        .map(|d| (d.wall_id.as_str(), d))
        .collect();
    let mut arms = Vec::new();
    for wall in page.walls.iter().filter(|w| ready.contains(w.id.as_str())) {
        let Some(d) = decisions.get(wall.id.as_str()) else {
            continue;
        };
        let mut selected = d
            .support_source_ids
            .iter()
            .filter_map(|id| tiles.get(id.as_str()));
        let Some(tile) = selected.next() else {
            continue;
        };
        if selected.next().is_some() {
            continue;
        }
        for (tip, other) in [(wall.start, wall.end), (wall.end, wall.start)] {
            let facing = d.reason == WallReason::SourceBoundedVisibleInsulationAssembly;
            if let Some(arm) = arm(wall, tile, facing, tip, other) {
                arms.push(arm);
            }
        }
    }
    let Some(mut work) = 4_000_000usize.checked_sub(arms.len().saturating_pow(2).saturating_mul(2))
    else {
        return vec![];
    };
    let openings = apertures(page);
    arms.iter()
        .filter_map(|&stem| {
            assemble(page, &arms, stem, &openings, &mut work)
                .or_else(|| staggered::contact(page, &arms, stem, &openings, &mut work))
        })
        .collect()
}

pub(super) fn apertures(page: &PageScan) -> Vec<[Point; 2]> {
    let mut openings: Vec<_> = page.opening_evidence().map(|o| [o.start, o.end]).collect();
    if let Some(pass) = &page.exterior_connections {
        let nodes: HashMap<_, _> = pass.nodes.iter().map(|n| (&n.id, n.position)).collect();
        for edge in &pass.edges {
            if matches!(
                edge.kind,
                ConnectionKind::DoorThreshold | ConnectionKind::WindowThreshold
            ) && let (Some(&a), Some(&b)) =
                (nodes.get(&edge.start_node_id), nodes.get(&edge.end_node_id))
            {
                openings.push([a, b]);
            }
        }
    }
    openings
}
