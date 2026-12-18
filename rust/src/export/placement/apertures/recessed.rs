//! A recessed batt edge links core ends. Neither the rebate nor a fixed
//! side panel should increase the usable width of a swinging leaf.
use super::*;
use crate::{
    layers::named_exterior_wall,
    model::{Opening, Shape},
};

#[derive(Clone, Copy)]
struct Rail<'a> {
    at: f64,
    lo: f64,
    hi: f64,
    id: &'a String,
}

pub(super) fn assembly(
    page: &PageScan,
    o: &Opening,
    sources: &HashSet<&String>,
    a: Point,
    b: Point,
    remaining: &mut usize,
) -> Option<Value> {
    let [swing] = o.swing_observations.as_slice() else {
        return None;
    };
    *remaining = remaining.checked_sub(page.primitives.len().saturating_mul(2))?;
    let arc = page
        .primitives
        .iter()
        .find(|p| p.id == swing.arc_source_id)?;
    let layer = named_exterior_wall(arc)?;
    let axis = (b - a).unit();
    let normal = Point::new(-axis.y, axis.x);
    let length = a.distance(b);
    let eps = length * 1e-7;
    let eq = |x: f64, y: f64| (x - y).abs() <= eps;
    let station = |p: Point| (p - a).dot(axis);
    let local = |p: Point| Point::new(station(p), (p - a).dot(normal));
    let tip = station(o.end);
    let hinge = station(o.start);
    if tip - hinge <= length * 0.4 || tip >= length - eps {
        return None;
    }
    let mut casing = vec![];
    let mut faces = vec![];
    let mut bars = vec![];
    for p in &page.primitives {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let [u, v] = [local(start), local(end)];
        if u.x.min(v.x) <= eps
            || u.x.max(v.x) > length + eps
            || u.y.abs().max(v.y.abs()) > length * 0.3
            || p.id.contains(":clip:")
            || named_exterior_wall(p) != Some(layer)
        {
            continue;
        }
        let painted = p.stroke_width.is_some_and(|w| w > 0.);
        if eq(u.y, v.y) {
            let r = Rail {
                at: u.y,
                lo: u.x.min(v.x),
                hi: u.x.max(v.x),
                id: &p.id,
            };
            if eq(r.hi, length) && r.lo < hinge && sources.contains(r.id) {
                casing.push(r);
            } else if painted
                && r.lo > tip
                && r.hi < length - eps
                && r.hi - r.lo > (length - tip) * 0.5
            {
                faces.push(r);
            }
        } else if eq(u.x, v.x) && painted && u.x > tip && u.x < length - eps {
            bars.push(Rail {
                at: u.x,
                lo: u.y.min(v.y),
                hi: u.y.max(v.y),
                id: &p.id,
            });
        }
    }
    let [left, right] = casing.as_slice() else {
        return None;
    };
    if !eq(left.lo, right.lo) || left.at * right.at >= 0.0 || faces.len() > 64 || bars.len() > 128 {
        return None;
    }
    let mid = left.at.midpoint(right.at);
    if !eq(mid, local(o.start).y) {
        return None;
    }
    faces.sort_by(|u, v| u.at.total_cmp(&v.at));
    faces.dedup_by(|u, v| eq(u.at, v.at) && eq(u.lo, v.lo) && eq(u.hi, v.hi));
    let [lo, center, hi] = faces.as_slice() else {
        return None;
    };
    let depth = hi.at - lo.at;
    if !faces.iter().all(|r| eq(r.lo, lo.lo) && eq(r.hi, lo.hi))
        || lo.at <= left.at.min(right.at)
        || hi.at >= left.at.max(right.at)
        || depth <= eps
        || (center.at - lo.at.midpoint(hi.at)).abs() > depth * 0.1
    {
        return None;
    }
    let cap = |x: f64| {
        bars.iter()
            .find(|r| eq(r.at, x) && eq(r.lo, lo.at) && eq(r.hi, hi.at))
    };
    let near = cap(lo.lo)?;
    let far = cap(lo.hi)?;
    // Require a shared observation with the signed leaf at the panel's near end.
    if !sources.contains(near.id) {
        return None;
    }
    let at = |s, t| a + axis * s + normal * t;
    let mut ids: Vec<_> = sources
        .iter()
        .copied()
        .chain([near.id, far.id, lo.id, center.id, hi.id])
        .collect();
    ids.sort_unstable();
    ids.dedup();
    Some(json!({
        "start":at(left.lo,mid), "end":at(length,mid),
        "includesSidePanel":true, "isClearPassage":false, "requiresReview":true,
        "sidePanel":{"start":at(lo.lo,center.at),"end":at(lo.hi,center.at)},
        "sourceIds":ids,
    }))
}
