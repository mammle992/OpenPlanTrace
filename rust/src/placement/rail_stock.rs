//! Layerless CAD walls drawn as a painted rectangle and two explicit pens.
//! A mitred corner is an independent certificate of a turn. Its triangles
//! and the return are evidence only, never extra material.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
    painted_rectangle,
};
use crate::model::{BodyEvidence, PageScan, Point, Primitive, Shape, Wall};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};
#[cfg(test)]
mod tests;

const PREFIX: &str = "rail-stock:";
const MAX_WORK: usize = 6_000_000;
type Row = (Wall, Vec<String>);

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

fn anonymous(p: &Primitive) -> bool {
    p.layer.is_none()
        && p.layer_category_override.is_none()
        && p.id.starts_with("pdf:")
        && !p.id.contains(":clip:")
}

// Find the two complementary half-squares and a same-width return that
// extends away from their shared outside edge. Never extrapolate the
// rectangle into this square, even when both halves are drawn.
fn mitre<'a>(
    tip: Point,
    axis: Point,
    t: f64,
    triangles: &[(&'a str, [Point; 3])],
    lines: &[(&'a str, [Point; 2])],
    visible: &HashSet<&str>,
) -> Option<Vec<&'a str>> {
    let n = Point::new(-axis.y, axis.x);
    let [a, b, c, d] = corners(tip, tip + axis * t, t);
    let eps = t * 0.001;
    let mut pieces = [None; 4];
    for &(id, pts) in triangles {
        let mask = pts.into_iter().fold(0u8, |mask, p| {
            [a, b, c, d]
                .iter()
                .position(|q| q.distance(p) <= eps)
                .map_or(mask, |i| mask | (1 << i))
        });
        if mask.count_ones() == 3 {
            let i = (!mask).trailing_zeros() as usize;
            if pieces[i].replace(id).is_some() {
                return None;
            }
        }
    }
    let mut ids = match pieces {
        [Some(l), None, Some(r), None] | [None, Some(l), None, Some(r)] => vec![l, r],
        _ => return None,
    };
    // A diagonal shared by the two halves can retire the first receipt.
    // Require an independently certified visible half of the corner.
    if !ids.iter().any(|id| visible.contains(id)) {
        return None;
    }
    for sign in [1., -1.] {
        let pen = |p: Point| {
            lines
                .iter()
                .filter_map(|&(id, [x, y])| {
                    let [x, y] = [x, y].map(|q| q - p);
                    let [l, r] = [x, y].map(|q| q.dot(n) * sign);
                    (x.dot(axis).abs().max(y.dot(axis).abs()) <= eps
                        && l.min(r) >= -0.5 * t - eps
                        && l.min(r) <= 0.5 * t + eps
                        && l.max(r) > 4.5 * t)
                        .then_some((id, l.max(r)))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
        };
        // An uninterrupted drawing guide may run past a jamb. Use the
        // nearest paired ends and their common stop, never a longer guide.
        if let (Some((left, l)), Some((right, r))) = (pen(tip), pen(tip + axis * t))
            && (l - r).abs() <= eps
            && let Some(end) = cap(
                lines,
                tip + n * (l * sign),
                tip + n * (r * sign) + axis * t,
                eps,
            )
        {
            ids.extend([left, right, end]);
            return Some(ids);
        }
    }
    None
}

fn cap<'a>(lines: &[(&'a str, [Point; 2])], a: Point, b: Point, eps: f64) -> Option<&'a str> {
    lines.iter().find_map(|&(id, ends)| {
        [a, b]
            .iter()
            .all(|q| ends.iter().any(|p| p.distance(*q) <= eps))
            .then_some(id)
    })
}

fn select(page: &PageScan) -> Option<Vec<Row>> {
    page.pdf_input.as_ref()?;
    let decisions = page.placement_decisions.as_ref()?;
    let paints: HashSet<_> = page.placement_paint_ids.as_ref()?.iter().collect();
    let visible: HashSet<_> = page
        .placement_polygon_paint_ids
        .as_ref()?
        .iter()
        .map(String::as_str)
        .collect();
    if paints.is_empty()
        || visible.is_empty()
        || !page
            .walls
            .iter()
            .any(|w| w.body == BodyEvidence::FilledBody)
    {
        return None;
    }
    let mut work = MAX_WORK;
    let mut lines = vec![];
    let mut triangles = vec![];
    let mut solids = HashMap::new();
    let excluded: HashSet<_> = page
        .objects
        .iter()
        .flat_map(|o| &o.source_ids)
        .chain(
            page.withheld_walls
                .iter()
                .flatten()
                .flat_map(|w| &w.wall.source_ids),
        )
        .collect();
    for p in &page.primitives {
        if !anonymous(p) || excluded.contains(&p.id) {
            continue;
        }
        let id = p.id.as_str();
        match &p.shape {
            Shape::Line { start, end } => lines.push((id, [*start, *end])),
            Shape::Polyline {
                points,
                closed: true,
                filled: true,
            } => {
                if let Some(rect) = painted_rectangle(&p.shape)
                    && paints.contains(&p.id)
                {
                    solids.insert(id, rect);
                } else {
                    match points.as_slice() {
                        [a, b, c] => triangles.push((id, [*a, *b, *c])),
                        [a, b, c, d] if a == d => triangles.push((id, [*a, *b, *c])),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if triangles.len() < 2 || solids.is_empty() {
        return None;
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(decisions)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let obstacles = occupied(page, &ready);
    let mut proposals = vec![];
    for (wall, d) in page.walls.iter().zip(decisions) {
        if d.status != WallStatus::Review
            || wall.body != BodyEvidence::FilledBody
            || wall.curve.is_some()
            || !d.opening_ids.is_empty()
        {
            continue;
        }
        let [paint] = wall.source_ids.as_slice() else {
            continue;
        };
        let Some(rect) = solids.get(paint.as_str()) else {
            continue;
        };
        let t = wall.thickness;
        let len = wall.start.distance(wall.end);
        if t <= 0. || len < 8. * t {
            continue;
        }
        let eps = t * 0.001;
        let area = corners(wall.start, wall.end, t);
        if !area
            .iter()
            .all(|p| rect.iter().any(|q| p.distance(*q) <= eps))
        {
            continue;
        }
        let axis = (wall.end - wall.start).unit();
        let norm = Point::new(-axis.y, axis.x);
        work = work.checked_sub(16 * lines.len() + 2 * triangles.len() + obstacles.len())?;
        let collides = |r| overlaps(area, r, 1e-8) || beside_ready_wall(wall, r);
        if obstacles.iter().any(|o| collides(o.outline)) {
            continue;
        }
        let face = |offset: f64| {
            lines.iter().find_map(|&(id, p)| {
                let [x, y] = p.map(|p| p - wall.start);
                let [l, r] = [x.dot(axis), y.dot(axis)];
                ((x.dot(norm) - offset)
                    .abs()
                    .max((y.dot(norm) - offset).abs())
                    <= eps
                    && l.min(r) >= -t - eps
                    && l.min(r) <= eps
                    && l.max(r) >= len - eps
                    && l.max(r) <= len + t + eps)
                    .then_some(id)
            })
        };
        let (Some(a), Some(b)) = (face(-0.5 * t), face(0.5 * t)) else {
            continue;
        };
        let mut ids = vec![a, b];
        let mut turned = false;
        let mut closed = true;
        for (tip, dir) in [(wall.start, axis * (-1.)), (wall.end, axis)] {
            if let Some(evidence) = mitre(tip, dir, t, &triangles, &lines, &visible) {
                ids.extend(evidence);
                turned = true;
            } else if let Some(id) =
                cap(&lines, tip + norm * (0.5 * t), tip - norm * (0.5 * t), eps)
            {
                ids.push(id);
            } else {
                closed = false;
            }
        }
        if !closed || !turned {
            continue;
        }
        ids.sort_unstable();
        ids.dedup();
        let mut stock = wall.clone();
        stock.id = format!("{PREFIX}{}:{}", page.page_number, proposals.len() + 1);
        stock.requires_review = true;
        proposals.push((stock, ids.into_iter().map(str::to_owned).collect()));
    }
    work.checked_sub(proposals.len().saturating_mul(proposals.len()))?;
    let areas: Vec<_> = proposals
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect();
    Some(
        proposals
            .into_iter()
            .enumerate()
            .filter_map(|(i, row)| {
                (!areas.iter().enumerate().any(|(j, &b)| {
                    i != j && (overlaps(areas[i], b, 1e-8) || beside_ready_wall(&row.0, b))
                }))
                .then_some(row)
            })
            .collect(),
    )
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let additions = select(page).unwrap_or_default();
    if additions.is_empty() {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing rail stock decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("misaligned rail stock decisions".into());
    }
    for (wall, sources) in additions {
        decisions.push(WallDecision {
            wall_id: wall.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedRailStock,
            component_id: format!("p{}:{}", page.page_number, wall.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: sources,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
        page.semantics
            .routing
            .push(crate::semantics::wall_route(&wall));
        page.walls.push(wall);
    }
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| select(p).is_some_and(|v| !v.is_empty()),
        append,
        "rail stock disagrees with source material",
    )
}
