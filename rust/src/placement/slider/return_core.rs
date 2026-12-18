//! The insulated run immediately behind a stop may be split at a transverse
//! batt tile. Require the original batt phase to continue all the way across
//! the junction, bounded by the actual tile edge, return stroke and end cap.
use super::*;
use crate::placement::{insulation::MaterialTile, wall_layers::single_partition_batt};

type Body = (Wall, WallDecision);
fn tile_matches(tile: &MaterialTile, a: Point, b: Point, eps: f64) -> bool {
    (0..4).any(|i| {
        let [u, v] = [tile.outline[i], tile.outline[(i + 1) % 4]];
        (u.distance(a) <= eps && v.distance(b) <= eps)
            || (u.distance(b) <= eps && v.distance(a) <= eps)
    })
}

fn prove(
    page: &PageScan,
    stop: &Wall,
    other: &Wall,
    d: &WallDecision,
    work: &mut usize,
) -> Option<Body> {
    let u = (stop.end - stop.start).unit();
    let v = Point::new(-u.y, u.x);
    let width = stop.thickness;
    let eps = width * 1e-5;
    let delta = other.end - stop.end;
    if (width - other.thickness).abs() > eps
        || !(width..1.2 * width).contains(&delta.dot(u))
        || delta.cross(u).abs() > eps
        || (other.start - other.end).unit().dot(u) < 0.999999
    {
        return None;
    }
    *work = work.checked_sub(
        page.material_tiles.len().saturating_mul(3) + page.primitives.len().saturating_mul(8),
    )?;
    let offset = v * (width * 0.5);
    let a = other.end;
    let mut hosts = page.material_tiles.iter().filter(|t| {
        tile_matches(t, a - offset, a + offset, eps)
            && d.support_source_ids.contains(&t.id)
            && t.repeat.unit().cross(u).abs() < 1e-6
    });
    let tile = hosts.next()?;
    if hosts.next().is_some() {
        return None;
    }
    let layer = tile.layer.as_deref()?;
    // The junction depth comes from the actual edge of the transverse
    // insulation, independent of the incoming partition thickness.
    let mut edges = page
        .material_tiles
        .iter()
        .filter(|t| t.layer == tile.layer && t.repeat.unit().dot(u).abs() < 1e-6)
        .flat_map(|t| {
            (0..4).filter_map(move |i| {
                let [mut p, mut q] = [t.outline[i], t.outline[(i + 1) % 4]];
                if (p - q).dot(u) < 0. {
                    std::mem::swap(&mut p, &mut q)
                }
                let sign = (p - a).dot(v).signum();
                let depth = (p - q).dot(u);
                let finish = delta.dot(u) - depth;
                (p.distance(a + offset * sign) <= eps
                    && (p - q).cross(u).abs() <= eps
                    && (0.02 * width..=0.16 * width).contains(&finish))
                .then_some((t, sign, depth))
            })
        });
    let (transverse, sign, depth) = edges.next()?;
    if edges.next().is_some() {
        return None;
    }
    let b = a - u * depth;
    let face = |x: Point, y: Point, painted: bool| {
        page.primitives.iter().find(|p| {
            if p.layer.as_deref() != Some(layer)
                || !structural(p)
                || !p.id.starts_with("pdf:")
                || p.id.contains(":clip:")
                || painted && !p.stroke_width.is_some_and(|w| w > 0.)
            {
                return false;
            }
            let Shape::Line { start, end } = p.shape else {
                return false;
            };
            (x.distance(start) <= eps && y.distance(end) <= eps)
                || (x.distance(end) <= eps && y.distance(start) <= eps)
        })
    };
    let outside = face(a - offset * sign, b - offset * sign, false)?;
    let cap = face(b - offset, b + offset, false)?;
    let r1 = face(b - offset, stop.end - offset, true)?;
    let r2 = face(b + offset, stop.end + offset, true)?;
    let id = format!("{PREFIX}return:{}", stop.id);
    let mut w = Wall {
        id: id.clone(),
        page: stop.page,
        start: a,
        end: b,
        thickness: width,
        curve: None,
        body: BodyEvidence::ParallelFaces,
        source_ids: vec![],
        requires_review: false,
    };
    let mut proof = single_partition_batt(page, &w, tile)?;
    proof.sort_unstable();
    proof.dedup();
    if proof.len() < 6 {
        return None;
    }
    let painted: HashSet<_> = page
        .primitives
        .iter()
        .filter(|p| p.stroke_width.is_some_and(|x| x > 0.))
        .map(|p| p.id.as_str())
        .collect();
    if proof.iter().filter(|s| painted.contains(**s)).count() < 4 {
        return None;
    }
    proof.extend([&outside.id, &cap.id, &tile.id, &transverse.id].map(String::as_str));
    w.source_ids = proof.into_iter().map(str::to_owned).collect();
    let mut sources = w.source_ids.clone();
    sources.extend([r1.id.clone(), r2.id.clone()]);
    let decision = WallDecision {
        wall_id: id.clone(),
        status: WallStatus::Ready,
        reason: REASON,
        component_id: id,
        component_wall_count: 1,
        junction_node_ids: vec![],
        support_wall_ids: vec![stop.id.clone(), other.id.clone()],
        support_source_ids: sources,
        opening_ids: vec![],
        room_ids: vec![],
        placement_extent: None,
    };
    Some((w, decision))
}

pub(super) fn derive(page: &PageScan, bodies: &[Body]) -> Option<Vec<Body>> {
    let mut work = 4_000_000usize;
    let mut occupied = block_geometry(page);
    occupied.extend(aperture_guard(page));
    occupied.extend(
        bodies
            .iter()
            .map(|(w, _)| corners(w.start, w.end, w.thickness)),
    );
    let mut out = vec![];
    for group in bodies.chunks_exact(3) {
        work = work.checked_sub(page.walls.len() * 2 + occupied.len())?;
        let stop = page
            .walls
            .iter()
            .find(|w| w.id == group[0].1.support_wall_ids[0])?;
        let mut matches = page
            .walls
            .iter()
            .zip(page.placement_decisions.iter().flatten())
            .filter(|(w, d)| {
                d.reason == WallReason::SourceBoundedInsulatedPartition
                    && d.status == WallStatus::Ready
                    && w.curve.is_none()
                    && d.placement_extent.is_none()
            })
            .filter_map(|(w, d)| prove(page, stop, w, d, &mut work));
        let Some((w, d)) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            continue;
        }
        let envelope = corners(w.start, stop.end, w.thickness);
        if occupied
            .iter()
            .any(|&q| overlaps(q, envelope, w.thickness * 1e-6))
        {
            continue;
        }
        occupied.push(envelope);
        out.push((w, d));
    }
    Some(out)
}
