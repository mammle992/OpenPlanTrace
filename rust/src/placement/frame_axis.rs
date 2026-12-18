//! A leaf drawn at 90° can look like two wall faces. Likewise two panes
//! can have independent short sills inside one casing. Measure the enclosing
//! frame before publishing an aperture. The scanner's observations remain
//! untouched, including their original order, hosts, and swing evidence.
use super::WallStatus;
use crate::{
    export::placement::insulated_returns::Passage,
    model::{Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape, Wall},
    windows::rough_glazing::rectangles_overlap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Correction {
    pub original_opening_ids: Vec<String>,
    pub opening: Opening,
    pub depth: f64,
}

pub(crate) fn apply(page: &mut PageScan) -> Result<(), String> {
    page.frame_axis = derive(page);
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    if (!enabled && !page.frame_axis.is_empty()) || (enabled && derive(page) != page.frame_axis) {
        return Err("opening frames failed physical source replay".into());
    }
    if !page.frame_axis.is_empty() {
        page.to_mut().frame_axis.clear();
    }
    Ok(())
}

fn normal(d: Point) -> Point {
    Point::new(-d.y, d.x)
}
fn oriented(d: Point, reference: Point) -> Point {
    if d.dot(reference) < 0. { d * -1. } else { d }
}

struct Cap<'a> {
    source: &'a str,
    station: f64,
    near: f64,
    far: f64,
}

/// Accept split collinear sides of a rectilinear fill, including small
/// native print rounding. A bounding box alone cannot certify either cap.
fn stock<'a>(
    p: &'a Primitive,
    origin: Point,
    axis: Point,
    into: Point,
    radius: f64,
) -> Option<Cap<'a>> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: true,
    } = &p.shape
    else {
        return None;
    };
    if !(4..=16).contains(&points.len()) {
        return None;
    }
    let project = |p: Point| ((p - origin).dot(axis), (p - origin).dot(into));
    let (mut x, mut y) = project(points[0]);
    let (mut u, mut z) = (x, y);
    for &p in &points[1..] {
        let (a, b) = project(p);
        x = x.min(a);
        u = u.max(a);
        y = y.min(b);
        z = z.max(b);
    }
    let eps = radius * 0.0001;
    if y.abs() > radius * 0.003
        || !(0.08..=0.42).contains(&((z - y) / radius))
        || u - x < 0.8 * (z - y)
    {
        return None;
    }
    let station = if (-0.12 * radius..-eps).contains(&u) {
        u
    } else if (radius + eps..=1.12 * radius).contains(&x) {
        x
    } else {
        return None;
    };
    let mut area = 0.;
    let (mut a, mut b) = project(*points.last()?);
    for &p in points {
        let (c, d) = project(p);
        if !(((a - x).abs().min((a - u).abs()) <= eps && (a - c).abs() <= eps)
            || ((b - y).abs().min((b - z).abs()) <= eps && (b - d).abs() <= eps))
        {
            return None;
        }
        area += (a - c) * (b + d - y * 2.);
        (a, b) = (c, d);
    }
    ((area.abs() * 0.5 - (u - x) * (z - y)).abs() <= eps * ((u - x) + (z - y))).then_some(Cap {
        source: &p.id,
        station,
        near: y,
        far: z,
    })
}

/// Renderers sometimes repeat identical arcs on the same leaf. Every
/// repeated witness must agree. Distinct hands are handled separately.
fn leaf_axis(
    o: &Opening,
    leaf: &Wall,
    sources: &HashMap<&str, &Primitive>,
) -> Option<(Point, Point, f64)> {
    let s = o.swing_observations.first()?;
    let radius = s.closed_tip.distance(s.hinge);
    let into = oriented((leaf.end - leaf.start).unit(), s.hinge - s.closed_tip);
    let axis = oriented(normal(into), s.open_tip - s.hinge);
    if radius <= 0.
        || s.closed_leaf_source_ids.is_empty()
        || !s.open_leaf_source_ids.is_empty()
        || !s
            .closed_leaf_source_ids
            .iter()
            .any(|id| leaf.source_ids.contains(id))
        || (leaf.start.distance(leaf.end) / radius - 1.).abs() > 0.01
        || !(0.01..=0.09).contains(&(leaf.thickness / radius))
        || (s.open_tip - s.hinge).cross(axis).abs() > radius * 0.003
        || (s.closed_tip - s.hinge).cross(into).abs() > radius * 0.003
        || o.swing_observations.iter().skip(1).any(|t| {
            t.hinge != s.hinge
                || t.closed_tip != s.closed_tip
                || t.open_tip != s.open_tip
                || !t.open_leaf_source_ids.is_empty()
                || t.closed_leaf_source_ids.is_empty()
        })
        || !crate::openings::validate_swing_sources(o, sources)
    {
        return None;
    }
    Some((axis, into, radius))
}

fn swing(
    o: &Opening,
    leaf: &Wall,
    primitives: &[Primitive],
    sources: &HashMap<&str, &Primitive>,
    mate: Option<&Opening>,
) -> Option<Correction> {
    let (axis, into, radius) = leaf_axis(o, leaf, sources)?;
    let s = &o.swing_observations[0];
    let layer = &sources.get(s.arc_source_id.as_str())?.layer;
    let mut caps = [None, None];
    let mut rails = vec![];
    let mut cross = vec![];
    let eps = radius * 0.00001;
    let width = mate.map_or(radius, |m| {
        (m.swing_observations[0].hinge - s.hinge).dot(axis)
    });
    for p in primitives.iter().filter(|p| &p.layer == layer) {
        if let Shape::Line { start, end } = p.shape {
            let ((x, y), (u, v)) = (
                ((start - s.hinge).dot(axis), (start - s.hinge).dot(into)),
                ((end - s.hinge).dot(axis), (end - s.hinge).dot(into)),
            );
            if y.min(v) < -eps || y.max(v) > radius * 0.4 {
                continue;
            }
            if (y - v).abs() <= eps && (x - u).abs() > radius * 0.15 {
                if (-0.12 * radius..-eps).contains(&x.max(u))
                    || (width + eps..=width + 0.12 * radius).contains(&x.min(u))
                {
                    rails.push(Stroke {
                        id: &p.id,
                        at: (y + v) * 0.5,
                        lo: x.min(u),
                        hi: x.max(u),
                    });
                }
            } else if (x - u).abs() <= eps
                && (x.abs().min((x - width).abs()) < radius * 0.12 || (0.0..width).contains(&x))
            {
                cross.push(Stroke {
                    id: &p.id,
                    at: (x + u) * 0.5,
                    lo: y.min(v),
                    hi: y.max(v),
                });
            }
            continue;
        }
        if mate.is_some() {
            continue;
        }
        let Some(cap) = stock(p, s.hinge, axis, into, radius) else {
            continue;
        };
        if caps[usize::from(cap.station > 0.)].replace(cap).is_some() {
            return None;
        }
    }
    let mut evidence = vec![];
    let [a, b] = match caps {
        [Some(a), Some(b)] => [a, b],
        [None, None] => rail_jambs(&rails, &cross, radius, width, &mut evidence)?,
        _ => return None,
    };
    if (a.near - b.near).abs() > radius * 0.0001
        || (a.far - b.far).abs() > radius * 0.0001
        || (a.station + b.station - width).abs() > radius * 0.003
    {
        return None;
    }
    let mut corrected = o.clone();
    let mut original_opening_ids = vec![o.id.clone()];
    if let Some(m) = mate {
        corrected
            .swing_observations
            .extend(m.swing_observations.iter().cloned());
        corrected.source_ids.extend(m.source_ids.iter().cloned());
        original_opening_ids.push(m.id.clone());
    }
    for sw in &mut corrected.swing_observations {
        std::mem::swap(&mut sw.closed_tip, &mut sw.open_tip);
        std::mem::swap(&mut sw.closed_leaf_source_ids, &mut sw.open_leaf_source_ids);
    }
    let at = |c: &Cap<'_>| s.hinge + axis * c.station + into * ((c.near + c.far) * 0.5);
    corrected.start = at(&a);
    corrected.end = at(&b);
    corrected
        .source_ids
        .extend([a.source.to_owned(), b.source.to_owned()]);
    corrected.source_ids.extend(evidence);
    corrected.source_ids.sort();
    corrected.source_ids.dedup();
    corrected.host_wall_id.clear();
    corrected.host_wall_ids.clear();
    corrected.evidence = OpeningEvidence::WallGapSwing;
    crate::openings::validate_swing_sources(&corrected, sources).then(|| Correction {
        opening: corrected,
        original_opening_ids,
        depth: a.far - a.near,
    })
}

/// A filled cap is optional only where both cut planes terminate a pair
/// of uninterrupted rails each. A frame outline crossing the doorway
/// cannot witness these rails, nor can another full-depth divider inside.
fn rail_jambs<'a>(
    rails: &[Stroke<'a>],
    cross: &[Stroke<'a>],
    radius: f64,
    width: f64,
    evidence: &mut Vec<String>,
) -> Option<[Cap<'a>; 2]> {
    if rails.len() > 48 || cross.len() > 128 {
        return None;
    }
    let eps = radius * 0.00001;
    let mut ends: [Option<Cap<'a>>; 2] = [None, None];
    for (i, slot) in ends.iter_mut().enumerate() {
        let cut = |s: &Stroke<'_>| if i == 0 { s.hi } else { s.lo };
        for near in rails
            .iter()
            .filter(|s| s.at < radius * 0.03 && (cut(s) - i as f64 * width).abs() <= 0.12 * radius)
        {
            for far in rails.iter().filter(|r| {
                ((cut(r) - cut(near)).abs() <= eps)
                    && (0.08..=0.36).contains(&((r.at - near.at) / radius))
            }) {
                let Some(cap) = chain(cross, cut(near), near.at, far.at, eps) else {
                    continue;
                };
                // Finishes can terminate at precisely the same cut as the
                // core. Use the common inner faces only when both jambs
                // independently agree. Competing cut planes remain ambiguous.
                if let Some(prior) = slot.as_mut() {
                    if (prior.station - cut(near)).abs() > eps {
                        return None;
                    }
                    prior.near = prior.near.max(near.at);
                    prior.far = prior.far.min(far.at);
                    evidence.push(near.id.to_owned());
                } else {
                    *slot = Some(Cap {
                        source: near.id,
                        station: cut(near),
                        near: near.at,
                        far: far.at,
                    });
                }
                evidence.push(far.id.to_owned());
                evidence.extend(cap.into_iter().map(str::to_owned));
            }
        }
    }
    let [Some(a), Some(b)] = ends else {
        return None;
    };
    if [&a, &b].iter().any(|cap| {
        cap.far - cap.near < 0.08 * radius
            || chain(cross, cap.station, cap.near, cap.far, eps).is_none()
    }) {
        return None;
    }
    if cross.iter().any(|s| {
        s.at > eps
            && s.at < width - eps
            && (s.lo - a.near).abs() <= eps
            && chain(cross, s.at, a.near, a.far, eps).is_some()
    }) {
        return None;
    }
    Some([a, b])
}

#[derive(Clone, Copy)]
struct Stroke<'a> {
    id: &'a str,
    at: f64,
    lo: f64,
    hi: f64,
}

/// Only true contiguous strokes can prove a jamb or the centre stile.
/// A run protruding beyond the requested extent is a different feature.
fn chain<'a>(lines: &[Stroke<'a>], at: f64, lo: f64, hi: f64, eps: f64) -> Option<Vec<&'a str>> {
    let mut parts = lines
        .iter()
        .filter(|s| (s.at - at).abs() <= eps && s.lo >= lo - eps && s.hi <= hi + eps)
        .collect::<Vec<_>>();
    parts.sort_by(|a, b| a.lo.total_cmp(&b.lo));
    let mut cursor = lo;
    let mut result = vec![];
    for s in parts {
        if s.lo > cursor + eps {
            return None;
        }
        if s.hi > cursor + eps {
            cursor = s.hi;
            result.push(s.id);
            if cursor >= hi - eps {
                return Some(result);
            }
        }
    }
    None
}

/// Where a common sidelight abuts a door, one outer reveal can be missing.
/// Verify the complete glazing rectangle independently. Both glazing rails
/// have to reach *both* outer terminal planes through the inset jambs.
fn inset<'a>(
    rails: &[Stroke<'a>],
    caps: &[Stroke<'a>],
    low: &Stroke<'_>,
    high: &Stroke<'_>,
    a: f64,
    d: f64,
    eps: f64,
) -> Option<Vec<&'a str>> {
    let mut seen = None;
    for left in caps.iter().filter(|s| {
        s.at > low.lo + eps
            && s.at < a - eps
            && s.lo > low.at + eps
            && s.hi < high.at - eps
            && s.hi - s.lo > (high.at - low.at) * 0.22
    }) {
        for right in caps.iter().filter(|s| {
            s.at > d + eps
                && s.at < low.hi - eps
                && (s.lo - left.lo).abs() < eps
                && (s.hi - left.hi).abs() < eps
                && ((s.at + left.at) - (low.lo + low.hi)).abs() < eps
        }) {
            let Some(mut witnesses) = chain(rails, left.lo, low.lo, low.hi, eps) else {
                continue;
            };
            let Some(far) = chain(rails, left.hi, low.lo, low.hi, eps) else {
                continue;
            };
            if seen.is_some() {
                return None;
            }
            witnesses.extend(far);
            witnesses.extend([left.id, right.id]);
            seen = Some(witnesses);
        }
    }
    seen
}

/// A single common rail is insufficient. Demand a closed perimeter on the
/// glazing layer, a joined centre stile and no complete divider between panes.
fn casing(
    rails: &[Stroke<'_>],
    caps: &[Stroke<'_>],
    [a, b, c, d]: [f64; 4],
    eps: f64,
) -> Option<([f64; 4], Vec<String>)> {
    let full: Vec<_> = rails
        .iter()
        .filter(|s| s.lo < a - eps && s.hi > d + eps)
        .collect();
    if full.len() > 16 || caps.len() > 512 || rails.len() > 512 {
        return None;
    }
    let mut frame = None;
    for &low in full.iter().filter(|s| s.at < -eps) {
        for &high in full.iter().filter(|s| s.at > eps) {
            let depth = high.at - low.at;
            if (low.lo - high.lo).abs() > eps
                || (low.hi - high.hi).abs() > eps
                || !(0.07..=0.4).contains(&(depth / (low.hi - low.lo)))
            {
                continue;
            }
            let mut left = match (
                chain(caps, low.lo, low.at, high.at, eps),
                chain(caps, low.hi, low.at, high.at, eps),
            ) {
                (Some(mut a), Some(b)) => {
                    a.extend(b);
                    a
                }
                (Some(mut end), None) | (None, Some(mut end)) => {
                    let Some(inner) = inset(rails, caps, low, high, a, d, eps) else {
                        continue;
                    };
                    end.extend(inner);
                    end
                }
                (None, None) => continue,
            };
            if caps.iter().any(|s| {
                s.at >= b - eps
                    && s.at <= c + eps
                    && (s.lo - low.at).abs() <= eps
                    && chain(caps, s.at, low.at, high.at, eps).is_some()
            }) {
                continue;
            }
            let Some(bridge) = rails
                .iter()
                .filter(|s| s.at > low.at + eps && s.at < high.at - eps && (s.lo - b).abs() <= eps)
                .find_map(|s| chain(rails, s.at, b, c, eps))
            else {
                continue;
            };
            let bounds = [low.lo, low.hi, low.at, high.at];
            if let Some((prior, _)) = frame.as_ref() {
                if *prior != bounds {
                    return None;
                }
                continue;
            }
            left.extend(bridge);
            left.extend([low.id, high.id]);
            frame = Some((bounds, left.into_iter().map(str::to_owned).collect()));
        }
    }
    frame
}

fn panes(
    o: &Opening,
    q: &Opening,
    primitives: &[Primitive],
    sources: &HashMap<&str, &Primitive>,
    work: &mut usize,
) -> Option<Correction> {
    let layer = &sources.get(o.source_ids.first()?.as_str())?.layer;
    if &sources.get(q.source_ids.first()?.as_str())?.layer != layer {
        return None;
    }
    let axis = (o.end - o.start).unit();
    let n = normal(axis);
    let mut span = [o.start, o.end, q.start, q.end].map(|p| (p - o.start).dot(axis));
    span.sort_by(f64::total_cmp);
    let [a, b, c, d] = span;
    let length = d - a;
    let eps = length * 1e-5;
    if length <= 0.
        || (b - a).min(d - c) < length * 0.15
        || !(0.005..=0.16).contains(&((c - b) / length))
        || [q.start, q.end]
            .iter()
            .any(|&p| (p - o.start).dot(n).abs() > eps)
        || (b - a - o.start.distance(o.end))
            .abs()
            .min((d - c - o.start.distance(o.end)).abs())
            > eps
        || (c - b + o.start.distance(o.end) + q.start.distance(q.end) - length).abs() > eps
    {
        return None;
    }
    *work = work.checked_sub(primitives.len())?;
    let mut rails = Vec::new();
    let mut caps = Vec::new();
    let range = length * 0.15;
    for p in primitives {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        if &p.layer != layer {
            continue;
        }
        let u = start - o.start;
        let v = end - o.start;
        let (x, y) = (u.dot(axis), v.dot(axis));
        if x.min(y) < a - range || x.max(y) > d + range {
            continue;
        }
        let (i, j) = (u.dot(n), v.dot(n));
        if i.abs().max(j.abs()) > length * 0.5 {
            continue;
        }
        if (i - j).abs() <= eps && (x - y).abs() > eps {
            rails.push(Stroke {
                id: &p.id,
                at: (i + j) * 0.5,
                lo: x.min(y),
                hi: x.max(y),
            });
        } else if (x - y).abs() <= eps && (i - j).abs() > eps {
            caps.push(Stroke {
                id: &p.id,
                at: (x + y) * 0.5,
                lo: i.min(j),
                hi: i.max(j),
            });
        }
    }
    let ([lo, hi, u, v], evidence) = casing(&rails, &caps, span, eps)?;
    let mut opening = o.clone();
    let mid = o.start + n * ((u + v) * 0.5);
    opening.start = mid + axis * lo;
    opening.end = mid + axis * hi;
    opening.host_wall_id.clear();
    opening.host_wall_ids.clear();
    opening.evidence = OpeningEvidence::CompositeWindowFrame;
    opening.source_ids.extend(q.source_ids.iter().cloned());
    opening.source_ids.extend(evidence);
    Some(Correction {
        original_opening_ids: vec![o.id.clone(), q.id.clone()],
        opening,
        depth: v - u,
    })
}

fn lane(a: Point, b: Point, width: f64) -> [Point; 4] {
    let n = normal((b - a).unit()) * (width * 0.5);
    [a + n, b + n, b - n, a - n]
}

/// A finite pane can describe only the glass. Place its rough opening when
/// both solid jambs, two complete reveal rails and both end caps agree.
fn rough_window(
    o: &Opening,
    piers: &[&Wall],
    primitives: &[Primitive],
    sources: &HashMap<&str, &Primitive>,
    work: &mut usize,
) -> Option<Correction> {
    if piers.len() < 2 {
        return None;
    }
    let length = o.start.distance(o.end);
    let axis = (o.end - o.start).unit();
    let eps = length * 1e-6;
    let layer = &sources.get(o.source_ids.first()?.as_str())?.layer;
    let mut sides = [None, None];
    for &wall in piers {
        let id = wall.source_ids.first()?;
        if &sources.get(id.as_str())?.layer != layer || wall.curve.is_some() {
            continue;
        }
        let mut ends = [wall.start, wall.end];
        if ends.iter().any(|p| axis.cross(*p - o.start).abs() > eps) {
            continue;
        }
        ends.sort_by(|a, b| axis.dot(*a - *b).total_cmp(&0.));
        for (i, p) in [ends[1], ends[0]].into_iter().enumerate() {
            let extension = if i == 0 {
                axis.dot(o.start - p)
            } else {
                axis.dot(p - o.end)
            };
            if (0.05..=0.45).contains(&(extension / length))
                && sides[i].replace((p, wall.thickness, id)).is_some()
            {
                return None;
            }
        }
    }
    let [Some((a, depth, left)), Some((b, other, right))] = sides else {
        return None;
    };
    if (depth - other).abs() > eps
        || (a.distance(o.start) - b.distance(o.end)).abs() > eps
        || !(0.08..=0.45).contains(&(depth / a.distance(b)))
    {
        return None;
    }
    *work = work.checked_sub(primitives.len())?;
    let half = depth * 0.5;
    let mut rails = vec![];
    let mut caps = vec![];
    let width = a.distance(b);
    for p in primitives {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        if &p.layer != layer {
            continue;
        }
        let ((x, y), (u, v)) = (
            (axis.dot(start - a), axis.cross(start - a)),
            (axis.dot(end - a), axis.cross(end - a)),
        );
        if y.abs().max(v.abs()) > half + eps || x.min(u) < -eps || x.max(u) > width + eps {
            continue;
        }
        if (x - u).abs() <= eps {
            caps.push(Stroke {
                id: &p.id,
                at: x,
                lo: y.min(v),
                hi: y.max(v),
            });
        } else if (y - v).abs() <= eps {
            rails.push(Stroke {
                id: &p.id,
                at: y,
                lo: x.min(u),
                hi: x.max(u),
            });
        }
    }
    if caps.len() > 256
        || rails.len() > 256
        || caps.iter().any(|s| {
            s.at > eps
                && s.at < width - eps
                && (s.lo + half).abs() <= eps
                && chain(&caps, s.at, -half, half, eps).is_some()
        })
    {
        return None;
    }
    let mut opening = o.clone();
    opening.source_ids.extend([left.clone(), right.clone()]);
    for x in [0., width] {
        opening.source_ids.extend(
            chain(&caps, x, -half, half, eps)?
                .into_iter()
                .map(str::to_owned),
        );
    }
    for y in [-half, half] {
        opening.source_ids.extend(
            chain(&rails, y, 0., width, eps)?
                .into_iter()
                .map(str::to_owned),
        );
    }
    opening.start = a;
    opening.end = b;
    opening.host_wall_id.clear();
    opening.host_wall_ids.clear();
    opening.evidence = OpeningEvidence::CompositeWindowFrame;
    Some(Correction {
        opening,
        original_opening_ids: vec![o.id.clone()],
        depth,
    })
}

fn derive(page: &PageScan) -> Vec<Correction> {
    // An already correctly oriented swing may have gained two independently
    // proven piers. Never change its geometry or replace an existing host.
    let new_piers: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter_map(|(w, d)| {
            (d.status == WallStatus::Ready && super::dark_stock::is_stock(w)).then_some(w)
        })
        .collect();
    let anchored = |o: &Opening| {
        !new_piers.is_empty()
            && o.kind == OpeningKind::Door
            && o.evidence == OpeningEvidence::WallGapSwing
            && o.requires_review
            && o.physical_jambs.is_none()
    };
    let eligible = |o: &Opening| {
        o.requires_review
            && o.host_wall_ids.len() == 1
            && o.physical_jambs.is_none()
            && matches!(
                (o.kind, o.evidence),
                (OpeningKind::Door, OpeningEvidence::FiniteJambSwing)
                    | (OpeningKind::Window, OpeningEvidence::FiniteWindowAssembly)
            )
    };
    if !page.openings.iter().any(|o| eligible(o) || anchored(o)) {
        return vec![];
    }
    let review: HashMap<_, _> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Review)
        .map(|(w, _)| (w.id.as_str(), w))
        .collect();
    let sources: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut work = 6_000_000usize;
    let mut results: Vec<Correction> = vec![];
    for o in page.openings.iter().filter(|o| anchored(o)) {
        if o.host_wall_ids.iter().any(|id| {
            !page
                .placement_decisions
                .iter()
                .flatten()
                .any(|d| d.wall_id == *id && d.status != WallStatus::Ready)
        }) || !crate::openings::validate_swing_sources(o, &sources)
        {
            continue;
        }
        let matched = [o.start, o.end].map(|at| {
            new_piers.iter().find(|w| {
                w.start.distance(at).min(w.end.distance(at)) <= w.thickness * 1e-6
                    && w.source_ids.iter().any(|id| o.source_ids.contains(id))
            })
        });
        if let [Some(a), Some(b)] = matched
            && a.id != b.id
            && (a.thickness - b.thickness).abs() <= a.thickness * 1e-6
        {
            results.push(Correction {
                original_opening_ids: vec![o.id.clone()],
                opening: o.clone(),
                depth: a.thickness,
            });
        }
    }
    let mut previous = HashMap::<&str, &Opening>::new();
    let mut paired = HashSet::new();
    for o in page.openings.iter().filter(|o| eligible(o)) {
        let Some(&host) = review.get(o.host_wall_id.as_str()) else {
            continue;
        };
        if host.curve.is_some() {
            continue;
        }
        if o.kind == OpeningKind::Door {
            if paired.contains(o.id.as_str()) || o.swing_observations.is_empty() {
                continue;
            }
            let Some(left) = work.checked_sub(page.primitives.len() + page.openings.len()) else {
                break;
            };
            work = left;
            let s = &o.swing_observations[0];
            let radius = s.closed_tip.distance(s.hinge);
            let mut opposite = page.openings.iter().filter(|m| {
                if !eligible(m)
                    || o.id == m.id
                    || m.kind != OpeningKind::Door
                    || paired.contains(m.id.as_str())
                {
                    return false;
                }
                let Some(t) = m.swing_observations.first() else {
                    return false;
                };
                let Some(&other) = review.get(m.host_wall_id.as_str()) else {
                    return false;
                };
                t.open_tip.distance(s.open_tip) < radius * 0.0001
                    && (s.hinge.distance(t.hinge) - 2. * radius).abs() < radius * 0.002
                    && ((s.closed_tip - s.hinge) - (t.closed_tip - t.hinge)).norm() < radius * 0.002
                    && sources.get(s.arc_source_id.as_str()).map(|p| &p.layer)
                        == sources.get(t.arc_source_id.as_str()).map(|p| &p.layer)
                    && other.curve.is_none()
                    && leaf_axis(m, other, &sources).is_some()
            });
            let mate = opposite.next();
            if opposite.next().is_some() {
                continue;
            }
            if let Some(c) = swing(o, host, &page.primitives, &sources, mate) {
                if let Some(m) = mate {
                    paired.insert(m.id.as_str());
                    paired.insert(o.id.as_str());
                }
                results.push(c)
            }
            continue;
        }
        if let Some(c) = rough_window(o, &new_piers, &page.primitives, &sources, &mut work) {
            results.push(c);
            continue;
        }
        let Some(q) = previous.insert(&o.host_wall_id, o) else {
            continue;
        };
        let Some(mut c) = panes(q, o, &page.primitives, &sources, &mut work) else {
            continue;
        };
        let width = c.depth;
        // Two independent observation depths can describe the same glazing
        // unit. Merge only if the four outer frame corners coincide.
        if let Some(prior) = results.iter_mut().find(|p| {
            p.opening.kind == OpeningKind::Window
                && (p.depth - width).abs() < width * 1e-6
                && [p.opening.start, p.opening.end].iter().all(|&pt| {
                    pt.distance(c.opening.start).min(pt.distance(c.opening.end)) < width * 1e-6
                })
        }) {
            prior
                .original_opening_ids
                .append(&mut c.original_opening_ids);
            prior.opening.source_ids.append(&mut c.opening.source_ids);
        } else {
            results.push(c)
        }
    }
    for c in &mut results {
        c.opening.source_ids.sort();
        c.opening.source_ids.dedup();
    }
    results.retain(|c| {
        let cut = lane(c.opening.start, c.opening.end, c.depth);
        !page.opening_evidence().any(|other| {
            !c.original_opening_ids.contains(&other.id)
                && rectangles_overlap(cut, lane(other.start, other.end, 1e-6))
        })
    });
    results
}

struct Solid<'a> {
    id: &'a str,
    shape: [Point; 4],
    ends: Option<[Point; 2]>,
    depth: f64,
}

fn solids(barriers: &[Value]) -> Option<Vec<Solid<'_>>> {
    let point = |v: &Value| Some(Point::new(v["x"].as_f64()?, v["y"].as_f64()?));
    let mut all = vec![];
    for b in barriers {
        let id = b["wallId"].as_str()?;
        let depth = b["thickness"].as_f64()?;
        for s in b["spans"].as_array()? {
            if !s["curve"].is_null() {
                return None;
            }
            let a = point(&s["start"])?;
            let z = point(&s["end"])?;
            all.push(Solid {
                id,
                shape: lane(a, z, depth),
                ends: Some([a, z]),
                depth,
            });
        }
        for field in ["materialLayers", "junctionMaterial"] {
            if let Some(rows) = b.get(field) {
                for row in rows.as_array()? {
                    let [a, b, c, d] = row["outline"].as_array()?.as_slice() else {
                        return None;
                    };
                    all.push(Solid {
                        id,
                        shape: [point(a)?, point(b)?, point(c)?, point(d)?],
                        ends: None,
                        depth,
                    });
                }
            }
        }
    }
    Some(all)
}

fn terminals<'a>(
    page: &'a PageScan,
    c: &'a Correction,
    stock: &[Solid<'_>],
) -> Option<Passage<'a>> {
    let o = &c.opening;
    let eps = c.depth * 1e-6;
    let axis = (o.end - o.start).unit();
    let mut hosts = [""; 2];
    let mut ends = [o.start, o.end];
    for (i, at) in ends.iter_mut().enumerate() {
        let mut matches = stock.iter().filter_map(|s| {
            let [a, b] = s.ends?;
            // A tapered source fill is placed at its narrowest extent.
            // Its cut station and one face must coincide exactly; at most
            // 0.025% of the transverse depth may be absent on the other.
            let loss = c.depth - s.depth;
            if loss < -eps || loss > c.depth * 0.00025 || axis.cross((b - a).unit()).abs() > 1e-6 {
                return None;
            }
            [a, b]
                .into_iter()
                .find(|p| {
                    axis.dot(*p - *at).abs() <= eps
                        && (2. * axis.cross(*p - *at).abs() - loss).abs() <= 2. * eps
                })
                .map(|p| (s.id, p))
        });
        let (id, p) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let w = page.walls.iter().find(|w| w.id == id)?;
        if !w.source_ids.iter().any(|sid| o.source_ids.contains(sid)) {
            return None;
        }
        hosts[i] = &w.id;
        *at = p;
    }
    (hosts[0] != hosts[1]).then_some(Passage {
        id: &o.id,
        hosts,
        ends,
    })
}

/// A double pane can sit off the core axis inside a deeper reveal. Keep the
/// surveyed frame intact and link the two pier centers only when the frame
/// cap closes between the actual face endpoints on both sides.
fn recessed_terminals<'a>(
    page: &'a PageScan,
    c: &'a Correction,
    stock: &[Solid<'_>],
    sources: &HashMap<&str, &Primitive>,
) -> Option<Passage<'a>> {
    let o = &c.opening;
    if c.original_opening_ids.len() != 2 || o.evidence != OpeningEvidence::CompositeWindowFrame {
        return None;
    }
    let axis = (o.end - o.start).unit();
    let eps = c.depth * 1e-6;
    let layer = sources
        .get(o.source_ids.first()?.as_str())?
        .layer
        .as_deref()?;
    let mut hosts = [""; 2];
    let mut ends = [o.start, o.end];
    let mut depths = [0.; 2];
    for i in 0..2 {
        let at = ends[i];
        let away = if i == 0 { axis * -1. } else { axis };
        let mut matches = stock.iter().filter_map(|s| {
            let [a, b] = s.ends?;
            let (p, q) = if (a - at).dot(away) < (b - at).dot(away) {
                (a, b)
            } else {
                (b, a)
            };
            (axis.dot(p - at).abs() <= eps
                && axis.cross(q - p).abs() <= eps
                && (q - p).dot(away) > eps
                && 2. * axis.cross(p - at).abs() + s.depth < c.depth - eps)
                .then_some((s, p))
        });
        let (solid, p) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let wall = page.walls.iter().find(|w| w.id == solid.id)?;
        if wall.body != crate::model::BodyEvidence::ParallelFaces || wall.curve.is_some() {
            return None;
        }
        let half = solid.depth * 0.5;
        for corner in [p - normal(axis) * half, p + normal(axis) * half] {
            if !wall
                .source_ids
                .iter()
                .filter_map(|id| sources.get(id.as_str()))
                .any(|src| {
                    let Shape::Line { start, end } = src.shape else {
                        return false;
                    };
                    src.layer.as_deref() == Some(layer)
                        && axis.cross(end - start).abs() <= eps
                        && [(start, end), (end, start)]
                            .into_iter()
                            .any(|(a, b)| a.distance(corner) <= eps && (b - a).dot(away) > eps)
                })
            {
                return None;
            }
        }
        let caps: Vec<_> = o
            .source_ids
            .iter()
            .filter_map(|id| {
                let src = sources.get(id.as_str())?;
                let Shape::Line { start, end } = src.shape else {
                    return None;
                };
                let (u, v) = (axis.cross(start - p), axis.cross(end - p));
                (src.layer.as_deref() == Some(layer)
                    && axis.dot(start - p).abs().max(axis.dot(end - p).abs()) <= eps)
                    .then_some(Stroke {
                        id,
                        at: 0.,
                        lo: u.min(v),
                        hi: u.max(v),
                    })
            })
            .collect();
        chain(&caps, 0., -half, half, eps)?;
        hosts[i] = &wall.id;
        ends[i] = p;
        depths[i] = solid.depth;
    }
    (hosts[0] != hosts[1]
        && (depths[0] - depths[1]).abs() <= eps
        && axis.cross(ends[1] - ends[0]).abs() <= eps)
        .then_some(Passage {
            id: &o.id,
            hosts,
            ends,
        })
}

pub(crate) fn attach<'a>(
    page: &'a PageScan,
    barriers: &[Value],
    rows: &mut Vec<Value>,
    verified_contacts: bool,
) -> Vec<Passage<'a>> {
    let Some(stock) = solids(barriers) else {
        return vec![];
    };
    let index: HashMap<_, _> = page
        .openings
        .iter()
        .enumerate()
        .map(|(i, o)| (o.id.as_str(), i))
        .collect();
    let mut discard = HashSet::new();
    let mut passages = vec![];
    let mut sources = None;
    for c in &page.frame_axis {
        let o = &c.opening;
        let Some(&slot) = index.get(o.id.as_str()) else {
            continue;
        };
        if !c.original_opening_ids.iter().all(|id| {
            index
                .get(id.as_str())
                .and_then(|&i| rows.get(i))
                .is_some_and(|r| {
                    r["id"] == *id
                        && r.get("placementThreshold").is_none()
                        && r["placementHostWallIds"]
                            .as_array()
                            .is_some_and(Vec::is_empty)
                })
        }) {
            continue;
        }
        let clearance = lane(o.start, o.end, c.depth);
        if stock.iter().any(|s| rectangles_overlap(clearance, s.shape)) {
            continue;
        }
        let mut row = json!(o);
        row["frameAxisSourceOpeningIds"] = json!(c.original_opening_ids);
        row["placementHostWallIds"] = json!([]);
        let passage = if o.kind == OpeningKind::Door || c.original_opening_ids.len() == 1 {
            terminals(page, c, &stock)
        } else if verified_contacts {
            let ink = sources.get_or_insert_with(|| {
                page.primitives.iter().map(|p| (p.id.as_str(), p)).collect()
            });
            recessed_terminals(page, c, &stock, ink)
        } else {
            None
        };
        if let Some(p) = passage {
            row["placementThreshold"] = json!({"start":p.ends[0],"end":p.ends[1]});
            row["placementHostWallIds"] = json!(p.hosts);
            passages.push(p);
        }
        rows[slot] = row;
        discard.extend(c.original_opening_ids.iter().skip(1).map(String::as_str));
    }
    rows.retain(|r| !r["id"].as_str().is_some_and(|id| discard.contains(id)));
    passages
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openings::physical_jambs::tests::{fixture, line};

    fn page() -> PageScan {
        let (mut p, mut decisions) =
            crate::placement::painted_junctions::tests::fixture(0., 1., false);
        let (mut source, mut leaf, mut o) = fixture();
        source.retain(|s| s.id == "swing" || s.id == "closed leaf");
        o.source_ids.retain(|id| id != "open leaf");
        o.swing_observations[0].open_leaf_source_ids.clear();
        leaf.source_ids = vec!["closed leaf".into()];
        leaf.start = o.start;
        leaf.end = o.end;
        leaf.thickness = 1.;
        for (id, x, u) in [("start pier", 80., 99.), ("end pier", 121., 140.)] {
            let mut a = source[1].clone();
            a.id = id.into();
            a.shape = Shape::Polyline {
                points: vec![
                    Point::new(x, 68.),
                    Point::new(u, 68.),
                    Point::new(u, 70.),
                    Point::new(u, 72.),
                    Point::new(x, 72.),
                ],
                closed: true,
                filled: true,
            };
            source.push(a);
        }
        decisions[0].wall_id = leaf.id.clone();
        p.placement_decisions = Some(decisions);
        p.primitives = source;
        p.walls = vec![leaf];
        p.openings = vec![o];
        p
    }

    #[test]
    fn rotated_leaf_requires_an_unambiguous_pair_and_replays_the_original() {
        let mut p = page();
        let observed = p.openings.clone();
        apply(&mut p).unwrap();
        assert_eq!(p.openings, observed);
        assert_eq!(p.frame_axis.len(), 1);
        let c = &p.frame_axis[0];
        assert_eq!(
            [c.opening.start, c.opening.end],
            [Point::new(99., 70.), Point::new(121., 70.)]
        );
        assert_eq!(c.opening.swing_observations[0].open_tip, observed[0].end);
        assert!(rewind(&mut Cow::Borrowed(&p), false).is_err());
        let mut replay = Cow::Borrowed(&p);
        rewind(&mut replay, true).unwrap();
        assert!(replay.frame_axis.is_empty());
        p.frame_axis[0].opening.end.x += 0.1;
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
        p.frame_axis.clear();
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
        p.primitives.push(p.primitives[2].clone());
        assert!(derive(&p).is_empty());
        p.primitives.truncate(3);
        assert!(derive(&p).is_empty());
    }

    #[test]
    fn never_overwrite_a_linked_door_or_cross_final_stock() {
        let mut p = page();
        apply(&mut p).unwrap();
        let mut obs = json!(p.openings[0]);
        obs["placementHostWallIds"] = json!([]);
        let mut rows = vec![obs.clone()];
        let stock = json!({"wallId":"other","thickness":4.,"spans":[{"start":{"x":110.,"y":68.},"end":{"x":110.,"y":72.}}]});
        assert!(attach(&p, &[stock], &mut rows, true).is_empty());
        assert_eq!(rows[0], obs);
        rows[0]["placementHostWallIds"] = json!(["other"]);
        assert!(attach(&p, &[], &mut rows, true).is_empty());
        assert_eq!(rows[0]["start"], obs["start"]);
        rows[0] = obs;
        assert!(attach(&p, &[], &mut rows, true).is_empty());
        assert_eq!(rows[0]["start"], json!({"x":99.,"y":70.}));
    }

    #[test]
    fn glazing_rough_cut_must_share_the_precise_ends_of_two_piers() {
        let mut p = page();
        let mut pane = p.openings.pop().unwrap();
        pane.start = Point::new(8., 4.);
        pane.end = Point::new(32., 4.);
        pane.source_ids = vec!["inner".into()];
        let mut left = p.walls.pop().unwrap();
        left.start = Point::new(-30., 4.);
        left.end = Point::new(0., 4.);
        left.thickness = 8.;
        left.source_ids = vec!["a".into()];
        let mut right = left.clone();
        right.start = Point::new(40., 4.);
        right.end = Point::new(76., 4.);
        right.source_ids = vec!["b".into()];
        let mut parts = vec![
            line("a", (-30., 0.), (0., 0.)),
            line("b", (40., 0.), (76., 0.)),
            line("inner", (8., 4.), (32., 4.)),
            line("left", (0., 0.), (0., 8.)),
            line("right", (40., 8.), (40., 0.)),
            line("low", (0., 0.), (40., 0.)),
            line("high", (40., 8.), (0., 8.)),
        ];
        let check = |parts: &[Primitive]| {
            let map = parts.iter().map(|p| (p.id.as_str(), p)).collect();
            rough_window(&pane, &[&left, &right], parts, &map, &mut 200)
        };
        let c = check(&parts).unwrap();
        assert_eq!([c.opening.start, c.opening.end], [left.end, right.start]);
        parts.push(line("divider", (9., 0.), (9., 8.)));
        assert!(check(&parts).is_none());
        parts.pop();
        parts.pop();
        assert!(check(&parts).is_none());
    }

    #[test]
    fn layered_jamb_requires_matching_core_and_both_adjacent_faces() {
        let mut p = page();
        p.primitives.truncate(2);
        let mut rails = vec![
            line("a", (70., 68.), (99., 68.)),
            line("b", (70., 72.), (99., 72.)),
            line("c", (121., 68.), (150., 68.)),
            line("d", (121., 72.), (150., 72.)),
            line("finish", (121., 73.), (150., 73.)),
            line("jamb", (99., 68.), (99., 72.)),
            line("other", (121., 68.), (121., 72.)),
            line("finish end", (121., 72.), (121., 73.)),
        ];
        for r in &mut rails {
            r.layer = p.primitives[1].layer.clone()
        }
        p.primitives.extend(rails);
        let hits = derive(&p);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].depth, 4.);
        p.primitives.remove(5);
        assert!(derive(&p).is_empty());
    }

    #[test]
    fn recessed_frame_requires_two_measured_caps_on_same_layer_as_the_piers() {
        let mut p = page();
        let mut o = p.openings[0].clone();
        o.kind = OpeningKind::Window;
        o.evidence = OpeningEvidence::CompositeWindowFrame;
        o.start = Point::new(0., 0.);
        o.end = Point::new(44., 0.);
        o.source_ids = vec!["left".into(), "right".into()];
        p.frame_axis = vec![Correction {
            opening: o.clone(),
            original_opening_ids: vec![o.id.clone(), "other".into()],
            depth: 10.,
        }];
        let mut other = o.clone();
        other.id = "other".into();
        p.openings = vec![o, other];
        p.primitives = vec![
            line("left", (0., -2.), (0., 4.)),
            line("right", (44., 4.), (44., -2.)),
            line("a", (-20., -2.), (0., -2.)),
            line("b", (0., 4.), (-20., 4.)),
            line("c", (44., -2.), (66., -2.)),
            line("d", (66., 4.), (44., 4.)),
        ];
        let mut stock = vec![];
        let mut w = p.walls.pop().unwrap();
        w.body = crate::model::BodyEvidence::ParallelFaces;
        w.thickness = 6.;
        for (id, x, y, ids) in [
            ("west", -20., 0., ["a", "b"]),
            ("east", 44., 66., ["c", "d"]),
        ] {
            w.id = id.into();
            w.start = Point::new(x, 1.);
            w.end = Point::new(y, 1.);
            w.source_ids = ids.map(str::to_owned).to_vec();
            stock.push(json!({"wallId":id,"thickness":6.,"spans":[{"start":w.start,"end":w.end}]}));
            p.walls.push(w.clone());
        }
        let check = |p: &PageScan, enabled| {
            let mut rows = p
                .openings
                .iter()
                .map(|o| json!({"id":o.id,"placementHostWallIds":[]}))
                .collect();
            let n = attach(p, &stock, &mut rows, enabled).len();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["start"], json!(Point::new(0., 0.)));
            if n != 0 {
                assert_eq!(
                    rows[0]["placementThreshold"]["start"],
                    json!(Point::new(0., 1.))
                );
            }
            n
        };
        assert_eq!(check(&p, false), 0);
        assert_eq!(check(&p, true), 1);
        p.primitives[5].layer = None;
        assert_eq!(check(&p, true), 0);
        p.primitives[5].layer = Some("A-WALL".into());
        p.primitives[0] = line("left", (0., -2.), (0., 3.9));
        assert_eq!(check(&p, true), 0);
    }

    #[test]
    fn common_frame_needs_both_rails_both_caps_and_a_joined_mullion() {
        let mut p = page();
        let mut pane = p.openings.pop().unwrap();
        pane.kind = OpeningKind::Window;
        pane.operation = "Fixed".into();
        pane.hinge = None;
        pane.swing_observations.clear();
        pane.evidence = OpeningEvidence::FiniteWindowAssembly;
        pane.start = Point::new(2., 5.);
        pane.end = Point::new(21., 5.);
        pane.source_ids = vec!["a".into()];
        let mut right = pane.clone();
        right.start.x = 24.;
        right.end.x = 50.;
        right.id = "other pane".into();
        right.source_ids = vec!["b".into()];
        p.openings = vec![pane, right];
        p.primitives = vec![
            line("a", (2., 5.), (21., 5.)),
            line("b", (24., 5.), (50., 5.)),
            line("left", (0., 0.), (0., 10.)),
            line("right", (52., 10.), (52., 0.)),
            line("top", (0., 0.), (52., 0.)),
            line("bottom", (0., 10.), (52., 10.)),
            line("mullion-a", (21., 4.), (22., 4.)),
            line("mullion-b", (22., 4.), (24., 4.)),
        ];
        apply(&mut p).unwrap();
        assert_eq!(p.frame_axis.len(), 1);
        let mut rows = p
            .openings
            .iter()
            .map(|o| {
                let mut v = json!(o);
                v["placementHostWallIds"] = json!([]);
                v
            })
            .collect();
        attach(&p, &[], &mut rows, true);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["end"], json!({"x":52.,"y":5.}));
        for i in 2..8 {
            let part = p.primitives.remove(i);
            assert!(derive(&p).is_empty(), "missing {}", part.id);
            p.primitives.insert(i, part);
        }
        p.primitives
            .push(line("full divider", (22., 0.), (22., 10.)));
        assert!(derive(&p).is_empty());
    }
}
