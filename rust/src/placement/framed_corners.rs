//! Logical connections between the physical termini of already verified
//! framed walls. Never extend a wall, cut a new opening or add material.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::overlaps,
    framed_stock::{self, guards, role},
    masked_junction_stock::occupied,
    stud_returns,
};
use crate::model::{BodyEvidence, PageScan, Point, Primitive, Shape, Wall};
use std::collections::{HashMap, HashSet};

mod returns;

pub(crate) struct Contact<'a> {
    pub ends: [Point; 2],
    pub elbow: Point,
    pub walls: [&'a str; 2],
    pub sources: Vec<&'a str>,
}

#[derive(Clone, Copy)]
struct Tip<'a> {
    wall: &'a Wall,
    decision: &'a WallDecision,
    at: Point,
    direction: Point,
}

#[derive(Clone, Copy)]
struct Rail<'a> {
    id: &'a str,
    group: &'a str,
    stud: bool,
    a: Point,
    b: Point,
}

fn rails<'a>(p: &'a Primitive, mut visit: impl FnMut(Rail<'a>)) {
    if p.layer_category_override.is_some() || !p.id.starts_with("pdf:") || p.id.contains(":clip:") {
        return;
    }
    let Some((group, stud)) = p.layer.as_deref().and_then(role) else {
        return;
    };
    let mut add = |a, b| {
        visit(Rail {
            id: &p.id,
            group,
            stud,
            a,
            b,
        })
    };
    match &p.shape {
        Shape::Line { start, end } => add(*start, *end),
        Shape::Polyline {
            points,
            closed: false,
            filled: false,
        } if points.len() <= 64 => {
            for e in points.windows(2) {
                add(e[0], e[1])
            }
        }
        _ => {}
    }
}

type Sources<'a> = HashMap<&'a str, Vec<Rail<'a>>>;
#[derive(Clone, Copy)]
struct Section<'a> {
    // From the far continuous face towards the returning face.
    lines: [Rail<'a>; 4],
}
impl<'a> Section<'a> {
    fn read(tip: Tip<'a>, side: Point, src: &Sources<'a>) -> Option<Self> {
        let t = tip.wall.thickness;
        let min_length = if super::frame_piers::is_stock(tip.wall)
            && tip.wall.start.distance(tip.wall.end) <= t
        {
            0.64 * t
        } else {
            t
        };
        let mut list = vec![];
        for id in &tip.wall.source_ids {
            let mut segments = src.get(id.as_str())?.iter().copied().filter_map(|mut r| {
                if (r.b - r.a).dot(tip.direction) < 0. {
                    std::mem::swap(&mut r.a, &mut r.b)
                }
                let axis = (r.b - r.a).unit();
                let depth = (r.b - tip.at).dot(tip.direction);
                let lateral = (r.b - tip.at - axis * depth).dot(side) / t;
                (axis.dot(tip.direction) > 0.99998
                    && (tip.at - r.a).dot(tip.direction) > min_length
                    && depth >= -0.01 * t
                    && lateral.abs() < 0.54)
                    .then_some((lateral, r))
            });
            list.push(segments.next()?);
            if segments.next().is_some() {
                return None;
            }
        }
        list.sort_by(|x, y| x.0.total_cmp(&y.0));
        let [(a, i), (b, j), (c, k), (d, l)] = *list.as_slice() else {
            return None;
        };
        if i.stud
            || !j.stud
            || !k.stud
            || l.stud
            || [j, k, l].iter().any(|r| r.group != i.group)
            || (a + 0.5).abs() > 0.025
            || (d - 0.5).abs() > 0.025
            || !(0.07..0.23).contains(&(b - a))
            || !(0.07..0.23).contains(&(d - c))
        {
            return None;
        }
        Some(Self {
            lines: [i, j, k, l],
        })
    }
    fn backs(self, tip: Tip<'a>, opposite: f64) -> bool {
        let [face, stud, _, _] = self.lines;
        (face.b - tip.at).dot(tip.direction) >= 0.975 * opposite
            && (stud.b - tip.at).dot(tip.direction) >= 0.76 * opposite
    }
}

// Two placed arms can also meet at a crossing whose other two branches
// are short, capped jambs. Require both layers on all four sides, with
// unambiguous endpoints. No part of the two jambs becomes a placement.
fn capped_cross<'a>(
    tips: [Tip<'a>; 2],
    sections: [Section<'a>; 2],
    extra: &[Rail<'a>],
    work: &mut usize,
    sources: &mut Vec<&'a str>,
) -> Option<()> {
    if extra.len() > 8192 {
        return None;
    }
    *work = work.checked_sub(extra.len().saturating_mul(12))?;
    let eps = 0.02 * tips[0].wall.thickness.min(tips[1].wall.thickness);
    for k in 0..2 {
        let tip = tips[k];
        let axis = tip.direction;
        let face = sections[k].lines;
        let across = sections[1 - k].lines;
        let mut ends = [tip.at; 4];
        for (i, f) in face.into_iter().enumerate() {
            let role = usize::from(f.stud);
            if (f.b - across[3 - role].b).dot(axis).abs() > eps {
                return None;
            }
            let corner = f.b + axis * (across[role].b - f.b).dot(axis);
            let mut matches = extra.iter().filter_map(|r| {
                if r.group != f.group || r.stud != f.stud {
                    return None;
                }
                let (start, end) = if (r.b - r.a).dot(axis) > 0. {
                    (r.a, r.b)
                } else {
                    (r.b, r.a)
                };
                (start.distance(corner) <= eps && (end - start).unit().dot(axis) > 0.999)
                    .then_some((r.id, end))
            });
            let (id, end) = matches.next()?;
            let span = (end - across[0].b).dot(axis);
            if matches.next().is_some()
                || sources.contains(&id)
                || !(0.2..1.3).contains(&(span / tip.wall.thickness))
                || (i != 0 && (end - ends[0]).dot(axis).abs() > eps)
            {
                return None;
            }
            ends[i] = end;
            sources.push(id);
        }
        for i in 0..2 {
            let mut caps = extra.iter().filter(|r| {
                r.group == face[i].group
                    && r.stud == face[i].stud
                    && [(r.a, r.b), (r.b, r.a)]
                        .iter()
                        .any(|&(a, b)| a.distance(ends[i]) <= eps && b.distance(ends[3 - i]) <= eps)
            });
            let id = caps.next()?.id;
            if caps.next().is_some() || sources.contains(&id) {
                return None;
            }
            sources.push(id);
        }
    }
    Some(())
}

fn perpendicular<'a>(
    page: &'a PageScan,
    tips: [Tip<'a>; 2],
    src: &Sources<'a>,
    extra: &[Rail<'a>],
    work: &mut usize,
    turns: bool,
) -> Option<Contact<'a>> {
    let [p, q] = tips;
    let [w, h] = tips.map(|v| v.wall.thickness);
    let eps = 0.02 * w.min(h);
    let d = q.at - p.at;
    let x = d.dot(p.direction);
    let y = -d.dot(q.direction);
    if (x - h * 0.5).abs() > eps || (y - w * 0.5).abs() > eps {
        return None;
    }
    let a = Section::read(p, q.direction * (-1.), src)?;
    let b = Section::read(q, p.direction * (-1.), src)?;
    if a.lines[0].group != b.lines[0].group {
        return None;
    }
    let corner = p.at - q.direction * (w * 0.5);
    let joined = |i: usize| a.lines[i].b.distance(b.lines[i].b) <= eps;
    // Both inside returns must terminate at the same corner. Matching
    // only one finish, or guessing from two nearby axes, is insufficient.
    if !joined(2) {
        return None;
    }
    let exact =
        joined(3) && a.lines[3].b.distance(corner) <= eps && b.lines[3].b.distance(corner) <= eps;
    // In some CAD drawings both finish pens cross exactly at the tip
    // planes and then stop on the opposite stud. Require the complete
    // rectangle, including an independent backing on at least one arm.
    if !exact
        && !(turns
            && (a.backs(p, h) || b.backs(q, w))
            && [(a, p, b, q), (b, q, a, p)]
                .into_iter()
                .all(|(side, tip, other, cross)| {
                    let face = side.lines[3].b;
                    let extension = (other.lines[2].b - corner).dot(tip.direction);
                    (0.07..0.23).contains(&(extension / cross.wall.thickness))
                        && face.distance(corner + tip.direction * extension) <= eps
                        && (face - other.lines[2].b).dot(tip.direction).abs() <= eps
                }))
    {
        return None;
    }
    // At a corner both outside pairs turn. At a T one outside face
    // and stud instead continue across the entire junction.
    let mut sources = a.lines.into_iter().chain(b.lines).map(|e| e.id).collect();
    if !a.backs(p, h)
        && !b.backs(q, w)
        && capped_cross(tips, [a, b], extra, work, &mut sources).is_none()
    {
        if !turns {
            return None;
        }
        sources.truncate(8);
        sources.extend(returns::stepped(page, tips, [a, b], work)?);
    }
    Some(Contact {
        walls: tips.map(|t| t.wall.id.as_str()),
        ends: tips.map(|t| t.at),
        elbow: p.at + p.direction * x,
        sources,
    })
}

// A split at a perpendicular partition is only eligible if the same
// two backing strokes run through it. Both cut faces must independently
// turn into the partition on separate wall and stud layers.
fn inline<'a>(tips: [Tip<'a>; 2], src: &Sources<'a>, turns: bool) -> Option<Contact<'a>> {
    let [p, q] = tips;
    let [w, h] = tips.map(|v| v.wall.thickness);
    let eps = 0.018 * w.min(h);
    let d = q.at - p.at;
    let len = d.dot(p.direction);
    if (w - h).abs() > eps || d.cross(p.direction).abs() > eps || !(0.65..1.55).contains(&(len / w))
    {
        return None;
    }
    let n = Point::new(-p.direction.y, p.direction.x);
    for side in [n, n * (-1.)] {
        let a = Section::read(p, side, src)?;
        let b = Section::read(q, side, src)?;
        if ![0, 1].iter().all(|&i| {
            let x = a.lines[i];
            let y = b.lines[i];
            x.id == y.id && x.a == y.b && x.b == y.a
        }) {
            continue;
        }
        let mut sources: Vec<_> = a.lines.into_iter().chain(b.lines).map(|v| v.id).collect();
        let mut valid = true;
        for (s, tip) in [(a, p), (b, q)] {
            let [_, _, core, outer] = s.lines;
            if outer.b.distance(tip.at + side * (tip.wall.thickness * 0.5)) > eps
                || !(0.06..0.22).contains(&((core.b - tip.at).dot(tip.direction) / len))
            {
                valid = false;
                break;
            }
            for r in [core, outer] {
                let turn = tip
                    .decision
                    .support_source_ids
                    .iter()
                    .filter_map(|id| src.get(id.as_str()))
                    .flatten()
                    .find(|e| {
                        e.group == r.group
                            && e.stud == r.stud
                            && [(e.a, e.b), (e.b, e.a)].iter().any(|&(start, end)| {
                                start.distance(r.b) < eps
                                    && (end - start).dot(side) >= 0.15 * w
                                    && (end - start).unit().dot(side) > 0.998
                            })
                    });
                // A continuous CAD polyline may turn into the partition
                // itself. In that case the return already belongs to the
                // placed body, so it need not appear as a separate witness.
                // Accept only a unique perpendicular leg incident exactly
                // on the measured rail end. Never jump to a nearby stroke.
                let embedded = || {
                    if !turns {
                        return None;
                    }
                    let mut legs = src.get(r.id)?.iter().filter(|e| {
                        [(e.a, e.b), (e.b, e.a)].iter().any(|&(start, end)| {
                            start == r.b
                                && (end - start).dot(side) >= 0.5 * w
                                && (end - start).unit().dot(side) > 0.99998
                        })
                    });
                    let leg = legs.next()?;
                    legs.next().is_none().then_some(leg)
                };
                if let Some(e) = turn.or_else(embedded) {
                    sources.push(e.id)
                } else {
                    valid = false
                }
            }
        }
        if valid {
            return Some(Contact {
                walls: tips.map(|t| t.wall.id.as_str()),
                ends: tips.map(|t| t.at),
                elbow: (p.at + q.at) * 0.5,
                sources,
            });
        }
    }
    None
}

fn selected(w: &Wall, d: &WallDecision) -> bool {
    d.status == WallStatus::Ready
        && d.placement_extent.is_none()
        && d.wall_id == w.id
        && ((d.reason == WallReason::SourceBoundedStudReturn && stud_returns::is_stock(w))
            || (d.reason == WallReason::SourceBoundedFramedStock && framed_stock::is_stock(w)))
        && w.body == BodyEvidence::ParallelFaces
        && w.curve.is_none()
        && w.source_ids.len() == 4
        && (w.start.x == w.end.x || w.start.y == w.end.y)
        && w.thickness > 0.
        && w.start.distance(w.end) > 3. * w.thickness
}

struct Candidate<'a> {
    link: Contact<'a>,
    radius: f64,
    half: Point,
    inline: bool,
    original: bool,
    outer_elbow: bool,
}

pub(crate) fn contacts(page: &PageScan) -> Vec<Contact<'_>> {
    collect(page, false, false)
}

pub(crate) fn contacts_v69(page: &PageScan) -> Vec<Contact<'_>> {
    collect(page, true, false)
}

pub(crate) fn contacts_v70(page: &PageScan) -> Vec<Contact<'_>> {
    collect(page, true, true)
}

fn collect(page: &PageScan, include_returns: bool, turns: bool) -> Vec<Contact<'_>> {
    let mut work = 4_000_000usize;
    let mut tips = vec![];
    let mut ids = HashSet::new();
    let mut swings = vec![];
    let mut short_budget = 500_000usize;
    for (w, d) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if include_returns && returns::swing(w, d) {
            swings.push(Tip {
                wall: w,
                decision: d,
                at: w.end,
                direction: (w.end - w.start).unit(),
            });
            continue;
        }
        let short = if turns && returns::pier(w, d, true) && w.start.distance(w.end) <= w.thickness
        {
            let Some(left) = short_budget.checked_sub(page.openings.len()) else {
                return vec![];
            };
            short_budget = left;
            returns::closed_end(page, w, d)
        } else {
            None
        };
        if !selected(w, d)
            && !(include_returns
                && returns::pier(w, d, turns)
                && (w.start.distance(w.end) > w.thickness || short.is_some()))
        {
            continue;
        }
        ids.extend(
            w.source_ids
                .iter()
                .chain(&d.support_source_ids)
                .map(String::as_str),
        );
        for (at, from) in [(w.start, w.end), (w.end, w.start)] {
            if short.is_some_and(|p| at != p) {
                continue;
            }
            tips.push(Tip {
                wall: w,
                decision: d,
                at,
                direction: (at - from).unit(),
            });
        }
    }
    if !(2..=512).contains(&tips.len())
        || (tips.len() < 4 && swings.is_empty())
        || page.primitives.len() > 40_000
        || ids.len() > 8192
    {
        return vec![];
    }
    let mut src = Sources::new();
    let mut extra = vec![];
    for p in &page.primitives {
        let known = ids.contains(p.id.as_str());
        let pen = extra.len() <= 8192
            && matches!(p.shape, Shape::Line { .. })
            && p.stroke_width.is_some_and(|w| w.is_finite() && w > 0.);
        if known || pen {
            rails(p, |r| {
                if known {
                    src.entry(r.id).or_default().push(r);
                }
                if pen {
                    extra.push(r);
                }
            });
        }
    }
    let mut proposals = vec![];
    for (i, &p) in tips.iter().enumerate() {
        for &q in &tips[i + 1..] {
            if p.wall.id == q.wall.id
                || p.at.distance(q.at) > 1.6 * p.wall.thickness.max(q.wall.thickness)
            {
                continue;
            }
            let cost = (p.wall.source_ids.len()
                + q.wall.source_ids.len()
                + p.decision.support_source_ids.len()
                + q.decision.support_source_ids.len())
            .saturating_mul(64);
            let Some(remaining) = work.checked_sub(cost) else {
                return vec![];
            };
            work = remaining;
            let aligned = p.direction.dot(q.direction);
            let Some(link) = (if aligned == 0. {
                perpendicular(page, [p, q], &src, &extra, &mut work, turns)
            } else if aligned < 0. {
                inline([p, q], &src, turns)
            } else {
                None
            }) else {
                continue;
            };
            let half = if aligned == 0. {
                Point::new((q.at.x - p.at.x).abs(), (q.at.y - p.at.y).abs())
            } else {
                let d = q.at - p.at;
                if p.direction.x == 0. {
                    Point::new(p.wall.thickness, d.y.abs()) * 0.5
                } else {
                    Point::new(d.x.abs(), p.wall.thickness) * 0.5
                }
            };
            let outer_elbow = turns
                && aligned == 0.
                && [p, q].iter().enumerate().all(|(i, &tip)| {
                    let across = if i == 0 { q } else { p };
                    Section::read(tip, across.direction * -1., &src)
                        .is_some_and(|section| section.backs(tip, across.wall.thickness))
                });
            proposals.push(Candidate {
                original: !include_returns
                    || (selected(p.wall, p.decision) && selected(q.wall, q.decision)),
                link,
                radius: half.x.min(half.y),
                half,
                inline: aligned != 0.,
                outer_elbow,
            });
            if proposals.len() > 512 {
                return vec![];
            }
        }
    }
    if !swings.is_empty() && swings.len() <= 128 {
        returns::attach(page, &src, &tips, &swings, &mut proposals, &mut work);
    }
    if proposals.is_empty() {
        return vec![];
    }
    let Some(mut guard) = guards(page, &mut work) else {
        return vec![];
    };
    if include_returns && !swings.is_empty() {
        returns::record_round_caps(page, &mut guard);
    }
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let obstacles = occupied(page, &ready);
    if proposals
        .len()
        .saturating_mul(guard.len() + obstacles.len() + proposals.len())
        > work
    {
        return vec![];
    }
    let mut arrow_budget = 500_000usize;
    // An asymmetric T can have an inside face a fraction of a pen
    // farther from the stem axis on one side. Bound the joint by the two
    // measured returns instead of reflecting the larger half width into
    // the opposite placed arm. Keep the full guard for paint and openings.
    let arms = if turns {
        proposals
            .iter()
            .filter(|p| !p.inline)
            .map(|p| (p.link.elbow, p.link.ends, p.link.walls))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    proposals.retain_mut(|q| {
        let a = q.link.elbow - q.half;
        let b = q.link.elbow + q.half;
        let mut note = None;
        let forbidden = guard.iter().any(|&((lo, hi), shape)| {
            hi.x > a.x + 1e-7
                && lo.x < b.x - 1e-7
                && hi.y > a.y + 1e-7
                && lo.y < b.y - 1e-7
                && !(include_returns
                    && q.link.sources.len() == 20
                    && shape.is_some_and(|p| returns::corner_cap(p, lo, hi, q, &src)))
                && !(q.outer_elbow
                    && note.is_none()
                    && shape.is_some_and(|p| {
                        note = returns::outside_leader(page, p, q, &mut arrow_budget);
                        note.is_some()
                    }))
        });
        if let Some(ids) = note {
            q.link.sources.extend(ids)
        }
        let mut a = a;
        let mut b = b;
        if !q.inline {
            for &(hub, ends, ids) in &arms {
                if hub.distance(q.link.elbow) > 1e-6 {
                    continue;
                }
                for i in 0..2 {
                    let Some(k) = q.link.walls.iter().position(|id| *id == ids[i]) else {
                        continue;
                    };
                    if q.link.ends[k] != ends[i] || q.link.walls.contains(&ids[1 - i]) {
                        continue;
                    }
                    let v = q.link.ends[1 - k] - hub;
                    let u = ends[1 - i] - hub;
                    if (v + u).norm() > 0.04 * q.radius || v.unit().dot(u.unit()) > -0.99999 {
                        continue;
                    }
                    if v.x.abs() > v.y.abs() {
                        if u.x > 0. {
                            b.x = b.x.min(ends[1 - i].x)
                        } else {
                            a.x = a.x.max(ends[1 - i].x)
                        }
                    } else if u.y > 0. {
                        b.y = b.y.min(ends[1 - i].y)
                    } else {
                        a.y = a.y.max(ends[1 - i].y)
                    }
                }
            }
        }
        let area = [a, Point::new(a.x, b.y), b, Point::new(b.x, a.y)];
        !forbidden && !obstacles.iter().any(|o| overlaps(area, o.outline, 1e-7))
    });
    groups(proposals)
}

fn groups(mut proposals: Vec<Candidate<'_>>) -> Vec<Contact<'_>> {
    let mut keep = vec![true; proposals.len()];
    for (i, p) in proposals.iter().enumerate() {
        for (j, q) in proposals.iter().enumerate().skip(i + 1) {
            let dist = p.link.elbow.distance(q.link.elbow);
            let eps = p.radius.min(q.radius) * 0.04;
            // Endpoints shared between incompatible hubs are ambiguous.
            let shared = p.link.ends.iter().any(|e| q.link.ends.contains(e));
            let d = p.link.elbow - q.link.elbow;
            let duplicate_area =
                d.x.abs() + 1e-7 < p.half.x + q.half.x && d.y.abs() + 1e-7 < p.half.y + q.half.y;
            if (shared && dist > eps) || (!shared && duplicate_area) {
                keep[i] = false;
                keep[j] = false;
            }
        }
    }
    let mut out = vec![];
    for i in 0..proposals.len() {
        if !keep[i] {
            continue;
        }
        let center = proposals[i].link.elbow;
        let group: Vec<_> = (i..proposals.len())
            .filter(|&j| {
                keep[j]
                    && proposals[j].link.elbow.distance(center)
                        <= proposals[j].radius.min(proposals[i].radius) * 0.04
            })
            .collect();
        let mut arms = HashMap::new();
        let mut ok = true;
        let mut sum = Point::new(0., 0.);
        let mut original_sum = Point::new(0., 0.);
        let mut original_count = 0usize;
        for &j in &group {
            keep[j] = false;
            let p = &proposals[j].link;
            sum = sum + p.elbow;
            if proposals[j].original {
                original_sum = original_sum + p.elbow;
                original_count += 1;
            }
            for (&end, &id) in p.ends.iter().zip(&p.walls) {
                let d = end - center;
                let dir = if d.x.abs() > d.y.abs() {
                    if d.x > 0. { 0 } else { 1 }
                } else if d.y > 0. {
                    2
                } else {
                    3
                };
                if let Some((v, w)) = arms.insert(dir, (end, id))
                    && (v != end || w != id)
                {
                    ok = false
                }
            }
        }
        if !ok || arms.len() > 3 {
            continue;
        }
        // Adding a measured jamb or window pier must not pull an existing
        // corner off its established axes. Use that center if every added
        // arm still lands within the same original joint tolerance.
        let mut hub = sum * (1. / group.len() as f64);
        if original_count > 0 && original_count < group.len() {
            let prior = original_sum * (1. / original_count as f64);
            if group
                .iter()
                .all(|&j| proposals[j].link.elbow.distance(prior) <= 0.04 * proposals[j].radius)
            {
                hub = prior;
            }
        }
        for j in group {
            let q = &mut proposals[j];
            if arms.len() == 3 && q.inline {
                continue;
            }
            q.link.sources.sort_unstable();
            q.link.sources.dedup();
            out.push(Contact {
                elbow: hub,
                walls: q.link.walls,
                ends: q.link.ends,
                sources: std::mem::take(&mut q.link.sources),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corner(scale: f64, transpose: bool, tee: bool) -> PageScan {
        let (mut page, _) = super::super::painted_junctions::tests::fixture(0., 1., false);
        page.walls.clear();
        page.primitives.clear();
        page.rooms.clear();
        page.placement_decisions = Some(vec![]);
        let p = |x, y| framed_stock::orient(Point::new(x, y) * scale, transpose);
        let mut line = |stud, x, y, u, z| {
            let id = format!("pdf:p1:path:{}:subpath:1", page.primitives.len() + 1);
            page.primitives.push(Primitive {
                id: id.clone(),
                layer: Some(if stud {
                    "Design|S-Stud".into()
                } else {
                    "Design|S-Wall".into()
                }),
                layer_category_override: None,
                stroke_width: Some(if stud { 0.25 * scale } else { scale }),
                shape: Shape::Line {
                    start: p(x, y),
                    end: p(u, z),
                },
            });
            id
        };
        let outer = line(false, 5., 95., if tee { 195. } else { 105. }, 95.);
        let backup = line(true, 5., 96.3, if tee { 195. } else { 103.7 }, 96.3);
        let low = line(true, 5., 103.7, 96.3, 103.7);
        let inner = line(false, 5., 105., 95., 105.);
        let first = line(false, 95., 105., 95., 200.);
        let second = line(true, 96.3, 103.7, 96.3, 200.);
        let third = line(true, 103.7, if tee { 103.7 } else { 96.3 }, 103.7, 200.);
        let fourth = line(false, 105., if tee { 105. } else { 95. }, 105., 200.);
        let mut wall = |sources: Vec<String>, support: Vec<String>, start, end| {
            let id = format!("stud-return:1:{}", page.walls.len() + 1);
            page.walls.push(Wall {
                id: id.clone(),
                page: 1,
                start,
                end,
                curve: None,
                thickness: 10. * scale,
                source_ids: sources,
                body: BodyEvidence::ParallelFaces,
                requires_review: true,
            });
            page.placement_decisions
                .as_mut()
                .unwrap()
                .push(WallDecision {
                    wall_id: id,
                    reason: WallReason::SourceBoundedStudReturn,
                    status: WallStatus::Ready,
                    component_id: "p".into(),
                    component_wall_count: 1,
                    junction_node_ids: vec![],
                    room_ids: vec![],
                    support_wall_ids: vec![],
                    support_source_ids: support,
                    opening_ids: vec![],
                    placement_extent: None,
                });
        };
        wall(
            vec![outer.clone(), backup.clone(), low, inner],
            vec![first.clone(), second.clone()],
            p(5., 100.),
            p(95., 100.),
        );
        wall(
            vec![first, second, third.clone(), fourth.clone()],
            vec![],
            p(100., 105.),
            p(100., 200.),
        );
        if tee {
            wall(
                vec![
                    outer,
                    backup,
                    line(true, 103.7, 103.7, 195., 103.7),
                    line(false, 105., 105., 195., 105.),
                ],
                vec![third, fourth],
                p(105., 100.),
                p(195., 100.),
            );
        }
        page
    }

    #[test]
    fn thin_offset_return_needs_both_doors_and_all_measured_arms() {
        use crate::model::{OpeningEvidence, OpeningKind};
        let mut p = corner(1., false, true);
        let point = Point::new;
        p.walls[0].id = "frame-pier:1:1".into();
        p.walls[0].start.x = 88.;
        let d = &mut p.placement_decisions.as_mut().unwrap()[0];
        d.wall_id = p.walls[0].id.clone();
        d.reason = WallReason::SourceBoundedFramedStock;
        let line = |a, b, c, d| Shape::Line {
            start: point(a, b),
            end: point(c, d),
        };
        p.primitives[0].shape = line(88., 95., 96., 95.);
        p.primitives[1].shape = line(88., 96.3, 97., 96.3);
        p.primitives[2].shape = line(88., 103.7, 96.3, 103.7);
        p.primitives[3].shape = line(88., 105., 95., 105.);
        p.primitives[6].shape = line(103.7, 102., 103.7, 200.);
        p.primitives[7].shape = line(105., 103., 105., 200.);
        p.primitives[8].shape = line(103.7, 102., 195., 102.);
        p.primitives[9].shape = line(105., 103., 195., 103.);
        let mut add = |stud: bool, a, b, c, d| {
            let mut r = p.primitives[usize::from(stud)].clone();
            r.id = format!("pdf:p1:path:{}:subpath:1", p.primitives.len() + 1);
            r.shape = line(a, b, c, d);
            p.primitives.push(r.clone());
            r.id
        };
        let cap = add(false, 88., 95., 88., 105.);
        let inset = add(true, 88., 96.3, 88., 103.7);
        let turn = add(false, 96., 95., 96., 91.);
        let nested = add(true, 97., 96.3, 97., 91.);
        d.support_source_ids
            .extend([turn, nested, cap.clone(), inset.clone()]);
        let door = add(false, 96., 91., 103., 91.);
        add(true, 97., 91., 101.94, 91.);
        add(false, 103., 91., 103., 96.);
        add(true, 101.94, 91., 101.94, 97.);
        let stock = &mut p.walls[2];
        stock.source_ids[0] = add(false, 103., 96., 195., 96.);
        stock.source_ids[1] = add(true, 101.94, 97., 195., 97.);
        stock.start.y = 99.5;
        stock.end.y = 99.5;
        stock.thickness = 7.;
        let mut o = crate::openings::physical_jambs::tests::fixture().2;
        o.kind = OpeningKind::Door;
        o.evidence = OpeningEvidence::WallGapSwing;
        o.start = point(99.5, 91.);
        o.end = point(99.5, 40.);
        o.source_ids = vec![door];
        p.openings.push(o.clone());
        o.start = point(88., 100.);
        o.end = point(30., 100.);
        o.swing_observations.clear();
        o.id = "second opening".into();
        o.evidence = OpeningEvidence::CappedBypassDoor;
        o.source_ids = vec![
            cap,
            "opposite".into(),
            inset,
            "opposite stud".into(),
            "first".into(),
            "second".into(),
        ];
        p.openings.push(o);
        assert!(contacts_v69(&p).is_empty());
        let result = contacts_v70(&p);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].elbow, point(100., 100.));
        assert_eq!(result[0].sources.len(), 18);
        assert!(!result[0].walls.contains(&p.walls[2].id.as_str()));
        for i in 12..20 {
            let r = p.primitives.remove(i);
            assert!(contacts_v70(&p).is_empty(), "missing witness {i}");
            p.primitives.insert(i, r);
        }
        for i in 0..2 {
            let r = p.openings.remove(i);
            assert!(contacts_v70(&p).is_empty(), "missing opening {i}");
            p.openings.insert(i, r);
        }
    }

    #[test]
    fn slightly_tapered_tee_keeps_the_stem_axis_and_both_arms() {
        let mut p = corner(1., false, true);
        p.walls[0].end.x -= 0.15;
        if let Shape::Line { end, .. } = &mut p.primitives[3].shape {
            end.x -= 0.15;
        }
        if let Shape::Line { start, .. } = &mut p.primitives[4].shape {
            start.x -= 0.15;
        }
        p.walls[2].id = "frame-pier:1:3".into();
        let d = &mut p.placement_decisions.as_mut().unwrap()[2];
        d.wall_id = p.walls[2].id.clone();
        d.reason = WallReason::SourceBoundedFramedStock;
        let links = contacts_v70(&p);
        assert_eq!(links.len(), 2);
        assert!(links.iter().all(|l| l.elbow == Point::new(100., 100.)));
    }

    #[test]
    fn nested_corner_is_logical_and_invariant_to_scale_and_orientation() {
        for s in [0.1, 1., 4.] {
            for v in [true, false] {
                let page = corner(s, v, false);
                let original = page.walls.clone();
                let links = contacts(&page);
                assert_eq!(links.len(), 1);
                assert!(links[0].elbow.distance(Point::new(100., 100.) * s) < 1e-7);
                assert_eq!(links[0].sources.len(), 8);
                assert_eq!(page.walls, original);
            }
        }
    }

    fn crossing() -> PageScan {
        let mut page = corner(1., false, false);
        for (i, reach) in [(0, 95.), (1, 96.3)] {
            if let Shape::Line { end, .. } = &mut page.primitives[i].shape {
                end.x = reach;
            }
            if let Shape::Line { start, .. } = &mut page.primitives[7 - i].shape {
                start.y = 200. - reach;
            }
        }
        for (i, inset) in [(0, 5.), (1, 3.7)] {
            let low = 100. - inset;
            let high = 100. + inset;
            for (a, b, c, d) in [
                (high, low, 110., low),
                (110., high, high, high),
                (110., low, 110., high),
                (low, low, low, 90.),
                (high, 90., high, low),
                (high, 90., low, 90.),
            ] {
                let mut p = page.primitives[i].clone();
                p.id = format!("pdf:p1:path:{}:subpath:1", page.primitives.len() + 1);
                p.shape = Shape::Line {
                    start: Point::new(a, b),
                    end: Point::new(c, d),
                };
                page.primitives.push(p);
            }
        }
        page
    }

    #[test]
    fn crossing_requires_both_capped_jambs_and_no_cut_through_the_hub() {
        let mut page = crossing();
        let links = contacts(&page);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].sources.len(), 20);
        assert_eq!(links[0].elbow, Point::new(100., 100.));
        for i in 8..20 {
            let width = page.primitives[i].stroke_width.take();
            assert!(contacts(&page).is_empty(), "absent pen {i}");
            page.primitives[i].stroke_width = width;
            let line = page.primitives.remove(i);
            assert!(contacts(&page).is_empty(), "missing line {i}");
            page.primitives.insert(i, line);
        }
        let mut p = page.primitives[8].clone();
        p.id = "pdf:p1:path:21:subpath:1".into();
        page.primitives.push(p.clone());
        assert!(contacts(&page).is_empty());
        page.primitives.pop();
        p.layer = Some("A-Door".into());
        p.shape = Shape::Line {
            start: Point::new(98., 93.),
            end: Point::new(98., 102.),
        };
        page.primitives.push(p);
        assert!(contacts(&page).is_empty());
    }

    fn hosted_crossing() -> PageScan {
        let mut page = crossing();
        let mut w = page.walls[0].clone();
        let mut d = page.placement_decisions.as_ref().unwrap()[0].clone();
        let mut o = crate::openings::physical_jambs::tests::fixture().2;
        w.start = Point::new(110., 100.);
        w.end = Point::new(105., 100.);
        w.id = "short jamb".into();
        w.source_ids = page.primitives[8..11]
            .iter()
            .map(|p| p.id.clone())
            .collect();
        o.host_wall_ids = vec![w.id.clone(), "opposite jamb".into()];
        o.start = w.start;
        o.end = Point::new(170., 100.);
        o.swing_observations.clear();
        o.source_ids = w.source_ids.clone();
        o.evidence = crate::model::OpeningEvidence::WallGapSwing;
        d.reason = WallReason::PairedSwingReturns;
        d.wall_id = w.id.clone();
        d.opening_ids = vec![o.id.clone()];
        page.walls.push(w);
        page.placement_decisions.as_mut().unwrap().push(d);
        page.openings.push(o);
        page
    }

    #[test]
    fn verified_return_adds_one_arm_without_bypassing_its_door() {
        let mut page = hosted_crossing();
        assert_eq!(contacts(&page).len(), 1);
        let links = contacts_v69(&page);
        assert_eq!(links.len(), 2);
        assert!(
            links
                .iter()
                .all(|l| l.elbow == Point::new(100., 100.) && l.sources.len() == 20)
        );
        assert!(
            links
                .iter()
                .all(|l| !l.ends.contains(&page.openings[0].start))
        );
        assert!(links.iter().any(|l| l.ends.contains(&page.walls[2].end)));
        page.openings[0].host_wall_ids.reverse();
        assert_eq!(contacts_v69(&page).len(), 1);
        page.openings[0].host_wall_ids.reverse();
        page.openings[0].end.x = 80.;
        assert!(contacts_v69(&page).is_empty());
    }

    #[test]
    fn jamb_with_two_opposing_caps_needs_all_twenty_nested_strokes() {
        let mut page = hosted_crossing();
        page.walls.remove(0);
        page.placement_decisions.as_mut().unwrap().remove(0);
        for p in &mut page.primitives[..4] {
            if let Shape::Line { start, .. } = &mut p.shape {
                start.x = 90.;
            }
        }
        for i in [11, 12, 17, 18] {
            if let Shape::Line { start, end } = &mut page.primitives[i].shape {
                if start.y == 90. {
                    start.y = 5.;
                } else {
                    end.y = 5.;
                }
            }
        }
        for (i, inset) in [(13, 5.), (19, 3.7)] {
            page.primitives[i].shape = Shape::Line {
                start: Point::new(90., 100. - inset),
                end: Point::new(90., 100. + inset),
            };
        }
        page.primitives[0].stroke_width = None;
        assert!(contacts(&page).is_empty());
        let links = contacts_v69(&page);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].sources.len(), 20);
        for i in 0..20 {
            let p = page.primitives.remove(i);
            assert!(contacts_v69(&page).is_empty(), "missing limb {i}");
            page.primitives.insert(i, p);
        }
        let mut duplicate = page.primitives[3].clone();
        duplicate.id = "pdf:ambiguous".into();
        page.primitives.push(duplicate);
        assert!(contacts_v69(&page).is_empty());
        page.primitives.pop();
        let mut cap = page.primitives[3].clone();
        cap.id = "pdf:wall-cap".into();
        let mut pts = (0..12)
            .map(|i| {
                let angle = (i as f64) * std::f64::consts::TAU / 12.;
                Point::new(95., 95.) + Point::new(angle.cos(), angle.sin()) * 0.6
            })
            .collect::<Vec<_>>();
        pts.push(pts[0]);
        cap.shape = Shape::Polyline {
            points: pts,
            closed: true,
            filled: true,
        };
        page.primitives.push(cap);
        assert_eq!(contacts_v69(&page).len(), 1);
        page.primitives.last_mut().unwrap().layer = Some("Furniture".into());
        assert!(contacts_v69(&page).is_empty());
        page.primitives.pop();
        page.primitives[8].stroke_width = None;
        assert!(contacts_v69(&page).is_empty());
    }

    #[test]
    fn short_measured_pier_needs_both_faces_and_each_stud() {
        let mut page = corner(1., false, false);
        let p = &mut page.walls[0];
        p.id = "frame-pier:1:3".into();
        p.start.x = 74.;
        let d = &mut page.placement_decisions.as_mut().unwrap()[0];
        d.wall_id = p.id.clone();
        d.reason = WallReason::SourceBoundedFramedStock;
        assert!(contacts(&page).is_empty());
        assert_eq!(contacts_v69(&page).len(), 1);
        page.primitives.remove(2);
        assert!(contacts_v69(&page).is_empty());
    }

    #[test]
    fn inline_joint_can_use_the_next_leg_of_the_exact_same_face_and_stud() {
        for (scale, vertical) in [(0.25, false), (1., true), (8., false)] {
            let mut p = corner(scale, vertical, true);
            p.walls.remove(1);
            let ds = p.placement_decisions.as_mut().unwrap();
            ds.remove(1);
            ds[1].support_source_ids.clear();
            for (i, j) in [(6, 8), (7, 9)] {
                let Shape::Line { start: a, end: b } = p.primitives[i].shape else {
                    panic!()
                };
                let Shape::Line { start, end } = p.primitives[j].shape else {
                    panic!()
                };
                assert_eq!(start, a);
                p.primitives[j].shape = Shape::Polyline {
                    points: vec![b, a, end],
                    closed: false,
                    filled: false,
                };
            }
            p.primitives.drain(6..=7);
            assert!(contacts_v69(&p).is_empty());
            let links = contacts_v70(&p);
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].elbow, Point::new(100., 100.) * scale);
            assert_eq!(links[0].sources.len(), 8);
            for i in [6, 7] {
                let old = p.primitives[i].shape.clone();
                if let Shape::Polyline { points, .. } = &mut p.primitives[i].shape {
                    points.remove(0);
                }
                assert!(contacts_v70(&p).is_empty());
                p.primitives[i].shape = old;
            }
            let mut aperture = p.primitives[0].clone();
            aperture.id = "pdf:window".into();
            aperture.layer = Some("A-Window".into());
            aperture.shape = Shape::Line {
                start: Point::new(100., 100.) * scale,
                end: Point::new(120., 120.) * scale,
            };
            p.primitives.push(aperture);
            assert!(contacts_v70(&p).is_empty());
        }
    }

    #[test]
    fn measured_turns_are_eligible_only_after_legacy_replay() {
        let mut p = corner(1., false, false);
        for (i, id) in ["frame-turn:1:1", "frame-turn:1:2"].into_iter().enumerate() {
            p.walls[i].id = id.into();
            let d = &mut p.placement_decisions.as_mut().unwrap()[i];
            d.wall_id = id.into();
            d.reason = WallReason::SourceBoundedFramedStock;
        }
        assert!(contacts_v69(&p).is_empty());
        assert_eq!(contacts_v70(&p).len(), 1);
        p.primitives[1].layer = Some("Furniture".into());
        assert!(contacts_v70(&p).is_empty());
    }

    #[test]
    fn interleaved_finishes_must_both_reach_the_opposite_stud() {
        let mut p = corner(1., false, true);
        p.walls.pop();
        p.placement_decisions.as_mut().unwrap().pop();
        if let Shape::Line { end, .. } = &mut p.primitives[3].shape {
            end.x = 96.3;
        }
        assert!(contacts_v70(&p).is_empty());
        if let Shape::Line { start, .. } = &mut p.primitives[4].shape {
            start.y = 103.7;
        }
        assert!(contacts_v69(&p).is_empty());
        assert_eq!(contacts_v70(&p).len(), 1);
        if let Shape::Line { start, .. } = &mut p.primitives[4].shape {
            start.y = 102.;
        }
        assert!(contacts_v70(&p).is_empty());
    }

    #[test]
    fn an_outer_leader_needs_its_own_shaft_and_must_stay_off_the_arms() {
        let mut page = corner(1., false, false);
        let mut mark = page.primitives[0].clone();
        mark.id = "pdf:tip".into();
        mark.layer = Some("Sheet|A-Floor Notes".into());
        mark.stroke_width = None;
        mark.shape = Shape::Polyline {
            points: vec![
                Point::new(109., 92.),
                Point::new(104., 99.),
                Point::new(111., 94.),
            ],
            closed: true,
            filled: true,
        };
        page.primitives.push(mark.clone());
        assert!(contacts_v70(&page).is_empty());
        mark.id = "pdf:shaft".into();
        mark.stroke_width = Some(0.72);
        mark.shape = Shape::Polyline {
            points: vec![
                Point::new(110., 93.),
                Point::new(130., 73.),
                Point::new(141., 73.),
            ],
            closed: false,
            filled: false,
        };
        page.primitives.push(mark.clone());
        assert!(contacts_v69(&page).is_empty());
        let links = contacts_v70(&page);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].sources.len(), 10);
        page.primitives.last_mut().unwrap().stroke_width = None;
        assert!(contacts_v70(&page).is_empty());
        *page.primitives.last_mut().unwrap() = mark;
        if let Shape::Polyline { points, .. } = &mut page.primitives[8].shape {
            points[1] = Point::new(100., 103.);
        }
        assert!(contacts_v70(&page).is_empty());
    }

    #[test]
    fn tee_uses_one_hub_and_no_third_bypass_link() {
        let mut page = corner(1., false, true);
        let joins = contacts(&page);
        assert_eq!(joins.len(), 2);
        assert_eq!(joins[0].elbow, joins[1].elbow);
        assert_eq!(joins[0].elbow, Point::new(100., 100.));
        page.walls.remove(1);
        page.placement_decisions.as_mut().unwrap().remove(1);
        let split = contacts(&page);
        assert_eq!(split.len(), 1);
        assert_eq!(split[0].elbow, Point::new(100., 100.));
        page.primitives.remove(4);
        assert!(contacts(&page).is_empty());
    }

    #[test]
    fn missing_stud_or_displaced_core_cannot_be_inferred_from_nearby_tips() {
        let mut page = corner(1., false, false);
        page.primitives[2].shape = Shape::Line {
            start: Point::new(5., 103.7),
            end: Point::new(95., 103.7),
        };
        assert!(contacts(&page).is_empty());
        let mut page = corner(1., false, false);
        page.walls[1].start.y += 0.8;
        assert!(contacts(&page).is_empty());
        let mut page = corner(1., false, false);
        page.primitives[6].layer = Some("Cabinet|S-Stud".into());
        assert!(contacts(&page).is_empty());
    }

    #[test]
    fn crossing_opening_mask_or_competing_arm_blocks_the_hub() {
        for layer in ["A-Window", "A-Door", "Mask"] {
            let mut p = corner(1., false, false);
            let mut obs = p.primitives[0].clone();
            obs.id = "pdf:p1:path:10:subpath:1".into();
            obs.layer = Some(layer.into());
            obs.shape = if layer == "Mask" {
                Shape::Image {
                    min: Point::new(97., 99.),
                    max: Point::new(99., 101.),
                }
            } else {
                Shape::Line {
                    start: Point::new(97., 99.),
                    end: Point::new(97., 101.),
                }
            };
            p.primitives.push(obs);
            assert!(contacts(&p).is_empty(), "{layer}");
        }
        let mut page = corner(1., false, false);
        let mut door = crate::openings::physical_jambs::tests::fixture().2;
        door.start = Point::new(97., 80.);
        door.end = Point::new(97., 120.);
        page.openings.push(door);
        assert!(contacts(&page).is_empty());
        page.openings.clear();
        let mut arm = page.walls[0].clone();
        let mut decision = page.placement_decisions.as_ref().unwrap()[0].clone();
        arm.id = "stud-return:1:3".into();
        decision.wall_id = arm.id.clone();
        page.walls.push(arm);
        page.placement_decisions.as_mut().unwrap().push(decision);
        assert!(contacts(&page).is_empty());
        page.walls[2].start = Point::new(94., 101.);
        page.walls[2].end = Point::new(130., 101.);
        assert!(contacts(&page).is_empty());
    }
}
