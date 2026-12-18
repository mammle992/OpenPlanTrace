//! An interior partition can lose all four longitudinal pen receipts under
//! annotation. Only recover an existing pair of concentric observations with
//! a complete set of outward returns and a positively stroked callout.
use super::*;
use crate::{finish_visibility::VisibilityStatus, model::Primitive};
use std::collections::HashMap;

type Guard<'a> = ((Point, Point), Option<&'a Primitive>);

fn leader<'a>(page: &'a PageScan, w: &Wall, tip: &'a Primitive) -> Option<&'a str> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: true,
    } = &tip.shape
    else {
        return None;
    };
    let [a, b, c] = points.as_slice() else {
        return None;
    };
    let vertical = w.start.x == w.end.x;
    let [l, r] = [w.start, w.end].map(|p| orient(p, vertical));
    let t = w.thickness;
    let (lo, hi) = bounds(points)?;
    let [lo, hi] = [lo, hi].map(|p| orient(p, vertical));
    if lo.x < l.x + 2. * t
        || hi.x > r.x - 2. * t
        || lo.y < l.y - 0.29 * t
        || hi.y > l.y + 0.29 * t
        || !(0.5..1.5).contains(&((hi.x - lo.x) / t))
        || !(0.1..0.5).contains(&((hi.y - lo.y) / t))
        || a.distance(*c) > 0.5 * t
        || b.distance(*a) < 0.5 * t
    {
        return None;
    }
    let base = (*a + *c) * 0.5;
    page.primitives.iter().find_map(|p| {
        if p.layer != tip.layer
            || !p.stroke_width.is_some_and(|k| k > 0. && k < 0.12 * t)
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            return None;
        }
        let Shape::Polyline {
            points,
            closed: false,
            filled: false,
        } = &p.shape
        else {
            return None;
        };
        let [start, end, ..] = points.as_slice() else {
            return None;
        };
        if base.distance(*start) > 0.025 * t || start.distance(*end) < 3. * t {
            return None;
        }
        let u = orient(*end, vertical);
        let forward = (*end - *start).x * (base - *b).x + (*end - *start).y * (base - *b).y;
        (forward > 0.98 * start.distance(*end) * base.distance(*b)
            && (u.x < l.x || u.x > r.x)
            && (u.y - l.y).abs() > 0.5 * t)
            .then_some(p.id.as_str())
    })
}

fn returns(all: &[Rail<'_>], faces: [Rail<'_>; 4], t: f64) -> Option<Vec<String>> {
    let mut proof = vec![];
    let mut positive = [false; 2];
    for left in [true, false] {
        let mut visible = false;
        for (i, r) in faces.iter().enumerate() {
            let low = i % 2 == 0;
            let corner = r.end(left);
            let branch = all
                .iter()
                .filter(|q| {
                    q.vertical != r.vertical
                        && q.stud == r.stud
                        && q.group == r.group
                        && q.to.x - q.from.x >= t
                        && orient(q.end(!low), true).distance(corner) < 0.005 * t
                })
                .max_by(|a, b| a.pen.total_cmp(&b.pen))?;
            if branch.pen > 0. {
                let weight = if r.stud { 0.01..0.06 } else { 0.065..0.2 };
                if !weight.contains(&(branch.pen / t)) {
                    return None;
                }
                visible = true;
                positive[r.stud as usize] = true;
            }
            proof.push(branch.id.to_owned());
        }
        if !visible {
            return None;
        }
    }
    proof.sort_unstable();
    proof.dedup();
    (proof.len() == 8 && positive == [true, true]).then_some(proof)
}

pub(super) fn partitions(
    page: &PageScan,
    excluded: &HashSet<&String>,
    guards: &[Guard<'_>],
    offset: usize,
) -> Vec<Row> {
    if !page
        .finish_visibility
        .as_ref()
        .is_some_and(|v| v.revision == 1 && v.status == VisibilityStatus::Available)
        || page.primitives.len() > 16_384
        || page.walls.len() > 2048
    {
        return vec![];
    }
    let mut rails = vec![];
    let mut by_id = HashMap::new();
    for p in &page.primitives {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let Some((group, stud)) = p.layer.as_deref().and_then(role) else {
            continue;
        };
        if p.layer_category_override.is_some()
            || excluded.contains(&p.id)
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        // Missing pens are confined to these geometric joins. They must
        // never participate in the normal positive-pen candidate pool.
        let pen = p.stroke_width.unwrap_or(0.);
        if let Some(r) = Rail::new(
            &p.id,
            group,
            stud,
            pen.max(start.distance(end) * 0.008),
            start,
            end,
        ) {
            let r = Rail { pen, ..r };
            by_id.insert(r.id, r);
            rails.push(r);
        }
    }
    let mut pairs = vec![];
    for (w, d) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if d.status != WallStatus::Review
            || d.reason != WallReason::OverlappingWallAxes
            || d.placement_extent.is_some()
            || !d.opening_ids.is_empty()
            || w.curve.is_some()
            || w.body != BodyEvidence::ParallelFaces
            || w.source_ids.len() != 2
        {
            continue;
        }
        let [Some(a), Some(b)] = [0, 1].map(|i| by_id.get(w.source_ids[i].as_str()).copied())
        else {
            continue;
        };
        if a.stud != b.stud
            || a.vertical != b.vertical
            || a.group != b.group
            || a.pen != 0.
            || b.pen != 0.
        {
            continue;
        }
        let [a, b] = if a.low() < b.low() { [a, b] } else { [b, a] };
        pairs.push((w, a, b));
    }
    let mut out = vec![];
    let mut budget = MAX_WORK;
    for &(w, a, b) in pairs.iter().filter(|(_, a, _)| !a.stud) {
        let t = w.thickness;
        let [l, r] = [w.start, w.end].map(|v| orient(v, a.vertical));
        let eps = 0.001 * t;
        if t <= 0.
            || r.x - l.x < 8. * t
            || r.y != l.y
            || a.high() != a.low()
            || b.high() != b.low()
            || (a.low() - l.y + 0.5 * t).abs() > eps
            || (b.low() - l.y - 0.5 * t).abs() > eps
            || [a, b]
                .iter()
                .any(|q| (q.from.x - l.x).abs() > eps || (q.to.x - r.x).abs() > eps)
        {
            continue;
        }
        let mut near = pairs.iter().filter(|(_, c, d)| {
            c.group == a.group
                && c.vertical == a.vertical
                && c.from.x < r.x
                && c.to.x > l.x
                && c.low() < b.high()
                && d.high() > a.low()
        });
        let Some(&(_, c, d)) = near.find(|(v, _, _)| v.id != w.id) else {
            continue;
        };
        if !c.stud
            || near.any(|(v, _, _)| v.id != w.id)
            || [c, d].iter().any(|q| {
                !(0.05..0.16).contains(&((l.x - q.from.x) / t))
                    || !(0.05..0.16).contains(&((q.to.x - r.x) / t))
            })
        {
            continue;
        }
        if [true, false].iter().any(|&left| {
            let x = (c.end(left).y - a.low()) / t;
            let y = (b.high() - d.end(left).y) / t;
            !(0.08..0.16).contains(&x) || !(0.08..0.16).contains(&y) || (x - y).abs() > 0.025
        }) {
            continue;
        }
        let Some(rest) = budget.checked_sub(rails.len() * 8 + guards.len() + page.primitives.len())
        else {
            return vec![];
        };
        budget = rest;
        let mut blockers = guards
            .iter()
            .filter(|(bounds, _)| obstructs(w, *bounds, false));
        let Some(&(_, Some(tip))) = blockers.next() else {
            continue;
        };
        if blockers.next().is_some() {
            continue;
        }
        let Some(shaft) = leader(page, w, tip) else {
            continue;
        };
        let Some(mut proof) = returns(&rails, [a, b, c, d], t) else {
            continue;
        };
        proof.extend([tip.id.clone(), shaft.to_owned()]);
        let mut wall = w.clone();
        wall.id = format!("{PREFIX}{}:{}", page.page_number, offset + out.len() + 1);
        wall.source_ids.extend([c.id.to_owned(), d.id.to_owned()]);
        wall.source_ids.sort_unstable();
        out.push((wall, proof));
    }
    out
}
