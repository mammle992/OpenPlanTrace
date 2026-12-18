//! A door flank whose opposite end is under a perpendicular exterior lining.
use super::*;
use crate::model::{OpeningEvidence, OpeningKind};

pub(super) fn propose(
    page: &PageScan,
    core: &Wall,
    tile: &MaterialTile,
    candidates: &[(usize, &Wall)],
    ink: &HashMap<&str, &Primitive>,
) -> Option<Proposal> {
    let eps = roundoff(core);
    let axis = (core.end - core.start).unit();
    let length = core.start.distance(core.end);
    let width = core.thickness;
    let half = width * 0.5;
    let local = |p: Point| Point::new((p - core.start).dot(axis), axis.cross(p - core.start));
    let mut exact = candidates.iter().filter_map(|&(i, w)| {
        if (w.thickness - width).abs() > eps {
            return None;
        }
        let [a, b] = [local(w.start), local(w.end)];
        let lo = a.x.min(b.x);
        let hi = a.x.max(b.x);
        if a.y.abs().max(b.y.abs()) > eps
            || !((lo.abs() <= eps && hi > length + eps && hi <= length + 0.3 * width)
                || ((hi - length).abs() <= eps && lo < -eps && lo >= -0.3 * width))
        {
            return None;
        }
        let mut rails = [None; 2];
        for id in &w.source_ids {
            let Some(p) = ink.get(id.as_str()) else {
                continue;
            };
            let Shape::Line { start, end } = p.shape else {
                continue;
            };
            let [a, b] = [local(start), local(end)];
            if p.layer == tile.layer
                && (a.x.min(b.x) - lo).abs() <= eps
                && (a.x.max(b.x) - hi).abs() <= eps
                && (a.y - b.y).abs() <= eps
                && (a.y.abs() - half).abs() <= eps
            {
                rails[usize::from(a.y > 0.)].get_or_insert(id.as_str());
            }
        }
        Some((i, lo, hi, [rails[0]?, rails[1]?]))
    });
    let (owner, lo, hi, rails) = exact.next()?;
    if exact.next().is_some() || draw_path(rails[0]) == draw_path(rails[1]) {
        return None;
    }
    let (jamb, cut, end, sign) = if lo < -eps {
        (length, 0., lo, 1.)
    } else {
        (0., length, hi, -1.)
    };

    // The two independently drawn exterior rails must agree with the clipped
    // end and the hidden original end. A cropped wall alone cannot qualify.
    let mut stops = [None; 2];
    let mut caps = [Vec::new(), Vec::new()];
    for p in &page.primitives {
        if p.stroke_width.is_none() || !ink.contains_key(p.id.as_str()) {
            continue;
        }
        let Shape::Line { start, end: pt } = p.shape else {
            continue;
        };
        let [a, b] = [local(start), local(pt)];
        if (a.x - b.x).abs() > eps {
            continue;
        }
        let (u, v) = (a.y.min(b.y), a.y.max(b.y));
        if (a.x - jamb).abs() <= eps && p.layer == tile.layer && u >= -half - eps && v <= half + eps
        {
            if (u + half).abs() <= eps && v < half - eps {
                caps[0].push((v, p.id.as_str()));
            }
            if (v - half).abs() <= eps && u > -half + eps {
                caps[1].push((u, p.id.as_str()));
            }
        } else if u <= -half + eps
            && v >= half - eps
            && v - u >= 5. * width
            && let Some(layer) = crate::layers::named_exterior_wall(p)
        {
            for (k, x) in [cut, end].into_iter().enumerate() {
                if (a.x - x).abs() <= eps {
                    stops[k].get_or_insert((layer, p.id.as_str()));
                }
            }
        }
    }
    let [first, last] = [stops[0]?, stops[1]?];
    if first.0 != last.0
        || draw_path(first.1) == draw_path(last.1)
        || caps.iter().any(|c| c.len() > 16)
    {
        return None;
    }
    let mut doors = page.openings.iter().filter(|o| {
        if o.kind != OpeningKind::Door
            || o.evidence != OpeningEvidence::FiniteJambSwing
            || o.swing_observations.is_empty()
        {
            return false;
        }
        let [a, b] = [local(o.start), local(o.end)];
        let gap = ((a.x - jamb) * sign).min((b.x - jamb) * sign);
        (0.0..=half).contains(&gap) && (a.y - b.y).abs() <= eps && a.y.abs() < half
    });
    let door = doors.next()?;
    if doors.next().is_some() {
        return None;
    }
    let mut hosts = page.walls.iter().enumerate().filter(|(_, w)| {
        if !door.host_wall_ids.contains(&w.id)
            || w.curve.is_some()
            || w.thickness <= width
            || w.thickness > 1.5 * width
        {
            return false;
        }
        let [a, b] = [local(w.start), local(w.end)];
        (a.y - b.y).abs() <= eps
            && a.y.abs() + half <= w.thickness * 0.5 + eps
            && a.x.min(b.x) <= lo + eps
            && a.x.max(b.x) >= hi - eps
    });
    let (other, _) = hosts.next()?;
    if hosts.next().is_some() {
        return None;
    }
    let (a, b) = caps[0].iter().find_map(|&(v, id)| {
        caps[1].iter().find_map(|&(u, other)| {
            ((u - v).abs() <= eps
                && draw_path(id) != draw_path(other)
                && door.source_ids.iter().any(|s| s == id || s == other))
            .then_some((id, other))
        })
    })?;
    let mut ids = [rails[0], rails[1], first.1, last.1, a, b, &tile.id].map(str::to_owned);
    ids.sort();
    Some(Proposal {
        owner,
        other,
        extent: PlacementExtent {
            start: core.start,
            end: core.end,
            thickness: Some(width),
            source_ids: ids.into(),
        },
        area: corners(core.start, core.end, width),
        eps,
    })
}
