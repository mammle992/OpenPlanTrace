//! A section can be exported as two thick leaves with a narrow filled
//! middle. The three native rectangles must tile a single uninterrupted
//! cross-section. Pairing two nearby axes alone would close real cavities.
use super::{Core, Point, Wall, overlaps};
use crate::finish_visibility::VisibleStroke;
use crate::placement::{exterior_piers::corners, masked_junction_stock::Obstacle};
use std::collections::HashMap;

type Addition = (Wall, Vec<String>);
type Trim<'a> = (&'a str, &'a str, [Point; 4], &'a VisibleStroke);
const SECTION: &str = "dark-stock:section:";
const SHOULDER: &str = "dark-stock:shoulder:";

#[derive(Clone, Copy)]
struct Middle<'a> {
    id: &'a str,
    layer: &'a str,
    rect: [Point; 4],
    trim: Option<&'a VisibleStroke>,
}

struct Join<'a> {
    middle: Middle<'a>,
    sides: [usize; 2],
    start: Point,
    end: Point,
    width: f64,
    // At most one extended side on each cap, never two new parallel stubs.
    extensions: [Option<usize>; 2],
}

fn propose<'a>(
    middle: Middle<'a>,
    sides: &[Addition],
    stock: &HashMap<&str, &Core<'_>>,
) -> Option<Join<'a>> {
    let [a, _, b, _] = middle.rect;
    let vertical = b.y - a.y > b.x - a.x;
    let local = |p: Point| if vertical { Point::new(p.y, p.x) } else { p };
    let (a, b) = (local(a), local(b));
    let gauge = b.y - a.y;
    if b.x - a.x < 3. * gauge {
        return None;
    }
    // Compare original transverse coordinates, never rounded wall axes.
    let mut indices = [None; 2];
    for (i, (wall, _)) in sides.iter().enumerate() {
        let core = stock.get(wall.source_ids.first()?.as_str())?;
        if core.layer != middle.layer
            || core.vertical != vertical
            || core.square()
            || core.gauge < gauge
            || core.gauge > 5. * gauge
        {
            continue;
        }
        let [lo, hi] = [local(core.rect[0]), local(core.rect[2])];
        if lo.x >= b.x || hi.x <= a.x {
            continue;
        }
        let axis = if hi.y == a.y {
            0
        } else if lo.y == b.y {
            1
        } else {
            continue;
        };
        // A divided leaf may be two jambs, an interrupted course or a turn.
        // Never choose by longest overlap when the pairing is ambiguous.
        if indices[axis].replace(i).is_some() {
            return None;
        }
    }
    let [Some(left), Some(right)] = indices else {
        return None;
    };
    let leaves = [&sides[left].0, &sides[right].0];
    let [p, q] = leaves.map(|w| stock[w.source_ids[0].as_str()]);
    if !p.same(q) {
        return None;
    }
    let low = local(p.rect[0]).y;
    let high = local(q.rect[2]).y;
    let width = high - low;
    let center = (low + high) * 0.5;
    let tips = leaves.map(|wall| [local(wall.start).x, local(wall.end).x]);
    let mut run = [tips[0][0].max(tips[1][0]), tips[0][1].min(tips[1][1])];
    let mut extensions = [None; 2];
    let visible = middle
        .trim
        .map_or([a.x, b.x], |s| [local(s.start).x, local(s.end).x]);
    for (i, sign) in [(0, -1.), (1, 1.)] {
        let delta = (tips[0][i] - tips[1][i]) * sign;
        let cap = [a.x, b.x][i];
        // The native middle must reach the complete shared end. A shorter
        // visible interval is permitted solely where a later jamb mask
        // trims the same cap of an otherwise exactly aligned section.
        if (cap - run[i]) * sign < 0. || delta.abs() > width + 1e-7 {
            return None;
        }
        if (run[i] - visible[i]) * sign > 0. {
            if delta != 0. || run[i] != cap || (run[i] - visible[i]).abs() > gauge {
                return None;
            }
            run[i] = visible[i];
        } else if delta.abs() > 1e-7 {
            if delta.abs() < 0.5 * gauge {
                return None;
            }
            extensions[i] = Some(if delta > 0. { left } else { right });
        }
    }
    if run[1] - run[0] < width {
        return None;
    }
    Some(Join {
        middle,
        sides: [left, right],
        start: local(Point::new(run[0], center)),
        end: local(Point::new(run[1], center)),
        width,
        extensions,
    })
}

// A very short pier looks like a post. Require a masked cap facing a
// matching jamb on the very same axis, and a certified split mitre on the
// opposite end. The intervening opening is never part of either rectangle.
fn short_jamb(j: &Join<'_>, other: &Join<'_>, rows: &[Addition]) -> bool {
    let axis = (j.end - j.start).unit();
    let eps = j.width * 0.001;
    let (Some(mask), Some(peer)) = (j.middle.trim, other.middle.trim) else {
        return false;
    };
    if other.start.distance(other.end) < 2. * j.width
        || [other.start, other.end]
            .iter()
            .any(|p| (*p - j.start).cross(axis).abs() > eps)
    {
        return false;
    }
    for (i, (tip, facing, cap, matching)) in [
        (j.start, other.end, mask.start, peer.end),
        (j.end, other.start, mask.end, peer.start),
    ]
    .into_iter()
    .enumerate()
    {
        let gap = (facing - tip).dot(axis) * if i == 0 { -1. } else { 1. };
        let Some(long) = j.extensions[1 - i] else {
            continue;
        };
        let Some(&short) = j.sides.iter().find(|&&s| s != long) else {
            continue;
        };
        let leaf = &rows[short].0;
        if (1.5..=8.).contains(&(gap / j.width))
            && (cap - tip).dot(axis).abs() <= eps
            && (matching - facing).dot(axis).abs() <= eps
            && ([leaf.start, leaf.end][i] - tip).dot(axis).abs() > eps
            && leaf.source_ids.len() >= 3
            && other.sides.iter().all(|&s| {
                let w = &rows[s].0;
                ([w.start, w.end][1 - i] - facing).dot(axis).abs() > eps
            })
        {
            return true;
        }
    }
    false
}

pub(super) fn combine(
    rows: &mut Vec<Addition>,
    cores: &[Core<'_>],
    trims: &[Trim<'_>],
    obstacles: &[Obstacle<'_>],
) {
    if rows.len() < 4 {
        return;
    }
    let stock = cores.iter().map(|q| (q.id, q)).collect::<HashMap<_, _>>();
    let candidates = cores
        .iter()
        .map(|q| Middle {
            id: q.id,
            layer: q.layer,
            rect: q.rect,
            trim: None,
        })
        .chain(trims.iter().map(|&(id, layer, rect, trim)| Middle {
            id,
            layer,
            rect,
            trim: Some(trim),
        }));
    let mut count = vec![0usize; rows.len()];
    let mut joins = vec![];
    for middle in candidates {
        if let Some(j) = propose(middle, rows, &stock) {
            for i in j.sides {
                count[i] += 1
            }
            joins.push(j);
        }
    }
    if joins.len() < 2
        || joins
            .len()
            .saturating_mul(joins.len() + cores.len() + rows.len() + obstacles.len())
            > 2_000_000
    {
        return;
    }
    let shapes = rows
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect::<Vec<_>>();
    let bodies = joins
        .iter()
        .map(|j| corners(j.start, j.end, j.width))
        .collect::<Vec<_>>();
    let mut consumed = vec![false; rows.len()];
    let mut replacements = vec![];
    for (k, j) in joins.iter().enumerate() {
        let [a, b] = j.sides;
        let [p, q] = [&rows[a].0, &rows[b].0];
        let outline = bodies[k];
        let blocked = |rect| overlaps(outline, rect, 1e-8);
        if count[a] != 1
            || count[b] != 1
            || obstacles.iter().any(|o| blocked(o.outline))
            || shapes
                .iter()
                .enumerate()
                .any(|(i, o)| i != a && i != b && blocked(*o))
            || bodies
                .iter()
                .enumerate()
                .any(|(i, o)| i != k && blocked(*o))
            || cores.iter().any(|c| {
                c.id != j.middle.id
                    && c.id != p.source_ids[0]
                    && c.id != q.source_ids[0]
                    && blocked(c.rect)
            })
        {
            continue;
        }
        // The section itself must recur in the same wall layer. A single
        // isolated box around a post or a cabinet is not a course family.
        let Some(peer) = joins.iter().find(|other| {
            other.middle.id != j.middle.id
                && other.middle.layer == j.middle.layer
                && (other.width - j.width).abs() <= 0.001 * j.width
                && (p.thickness - rows[other.sides[0]].0.thickness).abs() <= 0.001 * p.thickness
                && if j.start.distance(j.end) < 1.5 * j.width {
                    short_jamb(j, other, rows)
                } else {
                    j.start.distance(j.end).max(other.start.distance(other.end)) >= 3. * j.width
                }
                && other.sides.iter().all(|i| count[*i] == 1)
        }) else {
            continue;
        };
        let mut wall = p.clone();
        wall.id = format!("{SECTION}{}", j.middle.id);
        wall.start = j.start;
        wall.end = j.end;
        wall.thickness = j.width;
        wall.source_ids.extend(q.source_ids.iter().cloned());
        wall.source_ids.push(j.middle.id.to_owned());
        wall.source_ids.sort_unstable();
        wall.source_ids.dedup();
        let mut proof = rows[a].1.clone();
        proof.extend(rows[b].1.iter().cloned());
        proof.push(peer.middle.id.to_owned());
        proof.extend(peer.sides.map(|i| rows[i].0.source_ids[0].clone()));
        proof.sort_unstable();
        proof.dedup();
        proof.retain(|id| !wall.source_ids.contains(id));
        replacements.push((wall, proof));
        for (cap, ext) in j.extensions.iter().enumerate() {
            let Some(i) = *ext else { continue };
            let (mut arm, evidence) = rows[i].clone();
            let dir = (arm.end - arm.start).unit();
            if cap == 0 {
                arm.end = arm.start + dir * (j.start - arm.start).dot(dir);
            } else {
                arm.start = arm.end + dir * (j.end - arm.end).dot(dir);
            }
            arm.id = format!("{SHOULDER}{cap}:{}", arm.source_ids[0]);
            replacements.push((arm, evidence));
        }
        consumed[a] = true;
        consumed[b] = true;
    }
    let mut flags = consumed.into_iter();
    rows.retain(|_| !flags.next().unwrap());
    rows.append(&mut replacements);
}

/// A retained return meets a recombined wall across the shared end face.
/// This link is logical only and cannot reach across an axial gap.
pub(crate) fn shoulder_contact(arm: &Wall, tip: Point, host: &Wall, eps: f64) -> Option<Point> {
    if !arm.id.starts_with(SHOULDER)
        || !host.id.starts_with(SECTION)
        || !host.source_ids.contains(arm.source_ids.first()?)
    {
        return None;
    }
    let dir = (host.end - host.start).unit();
    if dir.cross((arm.end - arm.start).unit()).abs() > 1e-10 {
        return None;
    }
    let dest = if tip == arm.end {
        host.start
    } else if tip == arm.start {
        host.end
    } else {
        return None;
    };
    let d = dest - tip;
    (d.dot(dir).abs() <= eps
        && d.norm() > eps
        && (d.norm() * 2. + arm.thickness - host.thickness).abs() <= eps)
        .then_some(dest)
}
