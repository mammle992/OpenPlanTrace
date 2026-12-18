//! Two independently measured end caps can also bound a doorway when
//! one flank was certified from a neighbouring window or corner. In that
//! case the arc is not itself part of the flank's stock certificate.
use super::{End, WallReason};
use crate::placement::frame_piers::opposite_jambs;
use crate::{
    model::{Opening, OpeningEvidence, Point, Primitive, Shape, segment_iter},
    placement::framed_stock::role,
};
use std::collections::HashMap;

type Sources<'a> = HashMap<&'a str, &'a Primitive>;
type Cap = (Point, Point, String);

// A casing can sit slightly inside the termination of the framing. Only
// accept the offset if the same stud cap is actually present in both
// certificates and crosses the exact end of the final solid. A host may
// include one duplicate trace, independently replayed by frame_piers.
pub(super) fn window_end(
    e: End<'_>,
    o: &Opening,
    host: &crate::model::Wall,
    sources: &Sources<'_>,
) -> bool {
    let stock = |id: &String| e.w.source_ids.contains(id) || e.proof.contains(id);
    if e.reason != WallReason::SourceBoundedFramedStock
        || !crate::placement::frame_piers::is_stock(e.w)
        || !(2..=3).contains(&host.source_ids.len())
        || !host.source_ids.iter().all(stock)
        || host
            .source_ids
            .iter()
            .filter(|id| e.w.source_ids.contains(id))
            .count()
            < 2
        || o.source_ids.len() != 8
    {
        return false;
    }
    (0..2).any(|i| {
        let id = &o.source_ids[i + 6];
        let Some(p) = sources.get(id.as_str()) else {
            return false;
        };
        let Shape::Line { start, end } = p.shape else {
            return false;
        };
        let [a, b] = [start - e.at, end - e.at];
        let Some(casing) = sources.get(o.source_ids[i + 4].as_str()) else {
            return false;
        };
        let marked = casing
            .stroke_width
            .is_some_and(|pen| (0.05..0.18).contains(&(pen / e.w.thickness)));
        let visible_cap = p
            .stroke_width
            .is_some_and(|pen| (0.01..0.06).contains(&(pen / e.w.thickness)));
        let local_casing = matches!(&casing.shape, Shape::Polyline{points,..} if
            marked && points.iter().map(|&q|(q-e.at).dot(e.away)).fold(f64::NEG_INFINITY,f64::max)
            .abs()<=0.0125*e.w.thickness);
        e.proof.contains(id)
            && e.proof.contains(&o.source_ids[i + 4])
            && p.layer
                .as_deref()
                .and_then(role)
                .is_some_and(|(_, stud)| stud)
            && (visible_cap && a.dot(e.away).abs().max(b.dot(e.away).abs()) < 1e-6
                || local_casing
                    && a.dot(e.away).abs().max(b.dot(e.away).abs()) <= 0.0125 * e.w.thickness)
            && a.cross(e.away) * b.cross(e.away) < 0.
    })
}

// The conservative common interior of slightly sloping long faces has
// different widths on opposite sides of a window. The two physical
// terminal planes are still parallel. Test their full common envelope.
pub(super) fn window_lane(
    a: End<'_>,
    b: End<'_>,
    o: &Opening,
    host: &crate::model::Wall,
    sources: &Sources<'_>,
) -> Option<[Point; 4]> {
    let width = a.w.thickness.max(b.w.thickness).max(host.thickness);
    let d = b.at - a.at;
    let axis = b.away;
    if a.w.id == b.w.id
        || a.away.dot(axis) > -0.999999999
        || a.away.cross(axis).abs() > 1e-9
        || d.dot(axis) < 1.5 * width
        || d.cross(axis).abs() > 0.01 * width
        || [a, b].into_iter().any(|e| {
            (width - e.w.thickness).abs() > 0.02 * width || !window_end(e, o, host, sources)
        })
    {
        return None;
    }
    let center = (a.at + b.at) * 0.5;
    let project = |p: Point| center + axis * (p - center).dot(axis);
    Some(super::strip(
        project(a.at),
        project(b.at),
        width + d.cross(axis).abs(),
    ))
}

fn unique<T>(mut hits: impl Iterator<Item = T>) -> Option<T> {
    let hit = hits.next()?;
    hits.next().is_none().then_some(hit)
}

fn wall(p: &Primitive) -> bool {
    p.layer_category_override.is_none()
        && p.layer
            .as_deref()
            .and_then(role)
            .is_some_and(|(_, stud)| !stud)
        && (matches!(p.shape, Shape::Line { .. })
            || matches!(&p.shape,Shape::Polyline{points,closed:false,filled:false} if points.len()<=64))
}

// For the original signed observations find both caps *among the
// observation's own sources*. A nearby stub on a different wall, finish
// or glazing layer must not contribute either plane.
fn signed_caps(o: &Opening, sources: &Sources<'_>) -> Option<[Cap; 2]> {
    let cap = |tip: Point| {
        let candidates = o
            .source_ids
            .iter()
            .filter_map(|id| sources.get(id.as_str()).copied())
            .filter(|p| wall(p))
            .flat_map(|p| segment_iter(&p.shape).map(move |(u, v)| (u, v, p)))
            .filter(|&(u, v, _)| ((u + v) * 0.5).distance(tip) < 1e-6);
        let (u, v, p) = unique(candidates)?;
        Some((u, v, p.id.clone()))
    };
    Some([cap(o.start)?, cap(o.end)?])
}

fn flank<'a>(
    ends: &[End<'a>],
    tip: Point,
    away: Point,
    cap: &Cap,
    sources: &Sources<'_>,
    swing: Option<&crate::model::SwingObservation>,
) -> Option<End<'a>> {
    let (u, v, id) = cap;
    let p = *sources.get(id.as_str())?;
    let t = u.distance(*v);
    if t <= 0.
        || !wall(p)
        || !p
            .stroke_width
            .is_some_and(|pen| (0.065..0.2).contains(&(pen / t)))
        || ((*u + *v) * 0.5).distance(tip) > 1e-6
        || (*v - *u).dot(away).abs() > 1e-6
    {
        return None;
    }
    // First require a unique final body at the cap. Do not resolve
    // duplicate stock by picking the body with the better provenance.
    let e = unique(ends.iter().copied().filter(|e| {
        let d = e.at - tip;
        e.away.dot(away) > 0.999999 && d.norm() <= 0.051 * t
    }))?;
    let d = e.at - tip;
    if e.reason == WallReason::SourceBoundedFramedStock
        && d.norm() < 1e-6
        && opposite_jambs::opposed(e.w, e.proof, tip, away, cap, sources)
    {
        return Some(e);
    }
    let fitted = swing.is_some_and(|s| {
        e.proof.contains(&s.arc_source_id)
            && s.open_leaf_source_ids.iter().all(|id| e.proof.contains(id))
            && (d.dot(away) - opposite_jambs::setback(away, tip, s)).abs() < 1e-6
            && d.dot(away) <= 0.05 * t
    });
    if e.reason != WallReason::SourceBoundedFramedStock
        || !(crate::placement::frame_piers::is_stock(e.w)
            || crate::placement::frame_turns::is_stock(e.w))
        || e.away.cross(away).abs() > 1e-8
        || !fitted && !(-1e-8..=0.0125 * t).contains(&d.dot(away))
        || d.cross(away).abs() > 0.005 * t
        || (t - e.w.thickness).abs() > 0.02 * t
        || !(e.proof.contains(id) || e.w.source_ids.contains(id))
        || e.w.source_ids.len() > 16
    {
        return None;
    }
    // A full-width terminal requires two *different* wall face strokes
    // leaving the corners of this cap and continuing along the stock.
    let face = |corner: Point| {
        let mut hits = e.w.source_ids.iter().filter(|s| {
            let Some(q) = sources.get(s.as_str()) else {
                return false;
            };
            q.layer == p.layer
                && wall(q)
                && *s != id
                && segment_iter(&q.shape).any(|(a, b)| {
                    let (near, far) = if a.distance(corner) < b.distance(corner) {
                        (a, b)
                    } else {
                        (b, a)
                    };
                    near.distance(corner) <= 1e-6
                        && (far - e.at).dot(away) + 1e-6 >= e.w.start.distance(e.w.end)
                        && (far - near).unit().cross(away).abs() <= 0.005
                })
        });
        hits.next()
    };
    (face(*u)? != face(*v)?).then_some(e)
}

pub(super) fn measured<'a>(
    o: &Opening,
    ends: &[End<'a>],
    sources: &Sources<'_>,
) -> Option<(End<'a>, End<'a>, [Point; 4])> {
    let [a, b] = match o.evidence {
        OpeningEvidence::WallGapSwing => signed_caps(o, sources)?,
        OpeningEvidence::CappedLayeredSwing => crate::openings::capped_layered::caps(o, sources)?,
        _ => return None,
    };
    if a.2 == b.2 || sources.get(a.2.as_str())?.layer != sources.get(b.2.as_str())?.layer {
        return None;
    }
    let mut axis = Point::new(a.1.y - a.0.y, a.0.x - a.1.x).unit();
    let delta = o.end - o.start;
    if delta.dot(axis) < 0. {
        axis = axis * (-1.);
    }
    let t = a.0.distance(a.1).max(b.0.distance(b.1));
    if !(3.5..=18.).contains(&(delta.dot(axis) / t))
        || delta.cross(axis).abs() > 0.02 * t
        || (a.0.distance(a.1) - b.0.distance(b.1)).abs() > 0.025 * t
    {
        return None;
    }
    let single = match o.swing_observations.as_slice() {
        [s] if o.evidence == OpeningEvidence::CappedLayeredSwing => Some(s),
        _ => None,
    };
    let left = flank(ends, o.start, axis * (-1.), &a, sources, single)?;
    let right = flank(ends, o.end, axis, &b, sources, None)?;
    if left.at.distance(o.start) > 0.0125 * t && !crate::placement::framed_stock::is_stock(right.w)
    {
        return None;
    }
    if left.w.id == right.w.id {
        return None;
    }
    // A slight difference in wall thickness shifts the cap midpoints.
    // Use the common direction of the two actual faces, not that skew
    // line, for the separating-axis collision test. Cover both ends and
    // the complete native width, including a conservative trim at a tip.
    let center = (o.start + o.end) * 0.5;
    let radius = [a.0, a.1, b.0, b.1]
        .iter()
        .map(|&q| (q - center).cross(axis).abs())
        .fold(0., f64::max);
    let projected = |e: End| center + axis * ((e.at - center).dot(axis));
    Some((
        left,
        right,
        super::strip(projected(left), projected(right), 2. * radius),
    ))
}

#[cfg(test)]
mod tests;
