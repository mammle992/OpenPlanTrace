//! A signed glazed slider with a previously placed insulated stop. The two
//! mouth shoulders and the measured outer U delimit the empty chase. Only
//! material between those boundaries and the matching wall faces is usable.
use super::{
    WallDecision, WallReason, WallStatus,
    exterior_piers::{aperture_guard, corners, overlaps},
};
use crate::{
    model::{BodyEvidence, Opening, OpeningEvidence, PageScan, Point, Primitive, Shape, Wall},
    openings::{batt_window_frames::block_geometry, physical_jambs::structural},
    semantics::wall_route,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
};

const PREFIX: &str = "slider-casing:";
const REASON: WallReason = WallReason::SourceBoundedSlidingFrame;
const ERROR: &str = "pocket casing differs from the measured stop, chase and wall faces";

mod return_core;
#[cfg(test)]
mod tests;

pub(crate) struct PocketPair<'a> {
    pub opening: &'a Opening,
    pub stop: &'a Wall,
    pub rails: [&'a Wall; 2],
    pub back: Option<&'a Wall>,
}

impl PocketPair<'_> {
    /// The start and end of a source-capped wall need not be in door order.
    pub(crate) fn threshold(&self) -> [Point; 2] {
        let mouth = (self.rails[0].start + self.rails[1].start) * 0.5;
        let stop = if self.stop.start.distance(mouth) < self.stop.end.distance(mouth) {
            self.stop.start
        } else {
            self.stop.end
        };
        let u = (self.stop.start - self.stop.end).unit();
        [stop, stop + u * (mouth - stop).dot(u)]
    }
}

#[derive(Clone, Copy)]
struct Line<'a> {
    id: &'a str,
    at: f64,
    lo: f64,
    hi: f64,
    pen: f64,
}

struct Casing<'a> {
    stop: &'a str,
    opening: &'a str,
    outline: [Point; 4],
    walls: [Wall; 3],
    sources: Vec<String>,
}

fn measure<'a>(
    o: &'a Opening,
    stop: &'a Wall,
    support: &[String],
    layer: &[&Primitive],
) -> Option<Casing<'a>> {
    let u = (stop.start - stop.end).unit();
    let v = Point::new(-u.y, u.x);
    let width = stop.thickness;
    let eps = width * 1e-5;
    let half = width * 0.5;
    let near = |a: f64, b: f64| (a - b).abs() <= eps;
    let mouth = stop.start + u * ((o.end - stop.start).dot(u));
    let length = stop.start.distance(mouth);
    if width <= 0.
        || o.start.distance(stop.start) > eps
        || o.end.distance(mouth) > eps
        || (mouth - stop.start).dot(u) <= 0.
        || !(3. * width..=18. * width).contains(&length)
    {
        return None;
    }
    let local = |p: Point| Point::new((p - mouth).dot(u), (p - mouth).dot(v));
    let at = |s: f64, y: f64| mouth + u * s + v * y;
    let mut sides = vec![];
    let mut bars = vec![];
    let declared: HashSet<_> = o.source_ids.iter().map(String::as_str).collect();
    for p in layer {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let Some(pen) = p.stroke_width.filter(|w| *w > 0.) else {
            continue;
        };
        let [a, b] = [local(start), local(end)];
        if a.x.min(b.x) < -length - eps
            || a.x.max(b.x) > length * 1.35
            || a.y.abs().max(b.y.abs()) > half + eps
        {
            continue;
        }
        if near(a.x, b.x) {
            bars.push(Line {
                id: &p.id,
                at: a.x,
                lo: a.y.min(b.y),
                hi: a.y.max(b.y),
                pen,
            });
        } else if near(a.y, b.y) {
            sides.push(Line {
                id: &p.id,
                at: a.y,
                lo: a.x.min(b.x),
                hi: a.x.max(b.x),
                pen,
            });
        }
        if bars.len() + sides.len() > 320 {
            return None;
        }
    }
    fn one(hits: Vec<Line<'_>>) -> Option<Line<'_>> {
        if hits.len() == 1 { Some(hits[0]) } else { None }
    }
    let cap = one(bars
        .iter()
        .copied()
        .filter(|b| {
            near(b.at, -length)
                && near(b.lo, -half)
                && near(b.hi, half)
                && declared.contains(b.id)
                && support.iter().any(|id| id == b.id)
        })
        .collect())?;
    let mut ears: Vec<_> = bars
        .iter()
        .copied()
        .filter(|b| near(b.at, 0.) && near(b.pen, cap.pen) && declared.contains(b.id))
        .collect();
    ears.sort_by(|a, b| a.lo.total_cmp(&b.lo));
    let [left, right] = ears.as_slice() else {
        return None;
    };
    let inside = right.lo;
    if !near(left.lo, -half)
        || !near(right.hi, half)
        || !near(-left.hi, inside)
        || !(0.25 * half..0.9 * half).contains(&inside)
    {
        return None;
    }
    let back = one(bars
        .iter()
        .copied()
        .filter(|b| {
            b.at > 0.6 * length
                && near(b.lo, -inside)
                && near(b.hi, inside)
                && declared.contains(b.id)
                && b.pen < cap.pen
        })
        .collect())?;
    let rear = one(bars
        .iter()
        .copied()
        .filter(|b| {
            b.at > back.at + eps
                && b.at < back.at + width
                && near(b.lo, -half)
                && near(b.hi, half)
                && near(b.pen, cap.pen)
                && [-half, half].into_iter().all(|at| {
                    sides.iter().any(|s| {
                        near(s.at, at) && near(s.lo, 0.) && near(s.hi, b.at) && near(s.pen, cap.pen)
                    })
                })
        })
        .collect())?;
    let mut sources = BTreeSet::from([cap.id, back.id, rear.id, left.id, right.id]);
    let wall = |a, b, t, ids: Vec<String>| Wall {
        id: String::new(),
        page: o.page,
        start: a,
        end: b,
        thickness: t,
        curve: None,
        body: BodyEvidence::ParallelFaces,
        source_ids: ids,
        requires_review: false,
    };
    let mut rail = |sign: f64| {
        let outer = one(sides
            .iter()
            .copied()
            .filter(|s| {
                near(s.at, sign * half)
                    && near(s.lo, 0.)
                    && near(s.hi, rear.at)
                    && near(s.pen, cap.pen)
            })
            .collect())?;
        let inner = one(sides
            .iter()
            .copied()
            .filter(|s| {
                near(s.at, sign * inside)
                    && s.lo <= eps
                    && near(s.hi, back.at)
                    && declared.contains(s.id)
                    && near(s.pen, back.pen)
            })
            .collect())?;
        sources.extend([outer.id, inner.id]);
        // The two printed cheeks can differ by one source quantization step.
        // Retain each measured face rather than reflecting the opposite one.
        let y = inner.at.midpoint(outer.at);
        Some(wall(
            at(0., y),
            at(back.at, y),
            (outer.at - inner.at).abs(),
            vec![outer.id.into(), inner.id.into()],
        ))
    };
    let walls = [
        rail(-1.)?,
        rail(1.)?,
        wall(
            at(back.at, 0.),
            at(rear.at, 0.),
            width,
            vec![back.id.into(), rear.id.into()],
        ),
    ];
    Some(Casing {
        stop: &stop.id,
        opening: &o.id,
        outline: corners(mouth, at(rear.at, 0.), width),
        walls,
        sources: sources.into_iter().map(str::to_owned).collect(),
    })
}

fn derive(page: &PageScan) -> Option<Vec<Casing<'_>>> {
    let signed = |o: &Opening| o.evidence == OpeningEvidence::SignedGlazedPocketDoor;
    if !page.openings.iter().any(signed) {
        return Some(vec![]);
    }
    let mut work = 4_000_000usize;
    work = work.checked_sub(page.primitives.len())?;
    let mut occupied = block_geometry(page);
    occupied.extend(aperture_guard(page));
    let mut out = vec![];
    let mut ink = HashMap::new();
    for p in &page.primitives {
        if p.id.starts_with("pdf:")
            && !p.id.contains(":clip:")
            && p.stroke_width.is_some()
            && matches!(p.shape, Shape::Line { .. })
            && structural(p)
        {
            ink.insert(p.id.as_str(), p);
        }
    }
    for o in page.openings.iter().filter(|o| signed(o)) {
        work = work.checked_sub(ink.len() + page.walls.len() + occupied.len() + out.len())?;
        let mut candidates = page
            .walls
            .iter()
            .zip(page.placement_decisions.iter().flatten())
            .filter(|(w, d)| {
                d.reason == WallReason::SourceBoundedInsulatedPartition
                    && d.status == WallStatus::Ready
                    && w.curve.is_none()
                    && d.placement_extent.is_none()
                    && d.opening_ids.as_slice() == std::slice::from_ref(&o.id)
            });
        let Some((stop, d)) = candidates.next() else {
            continue;
        };
        if candidates.next().is_some() {
            continue;
        }
        let Some(first) = stop.source_ids.first().and_then(|id| ink.get(id.as_str())) else {
            continue;
        };
        if !stop
            .source_ids
            .iter()
            .all(|id| ink.get(id.as_str()).is_some_and(|p| p.layer == first.layer))
        {
            continue;
        }
        let lines: Vec<_> = ink
            .values()
            .copied()
            .filter(|p| p.layer == first.layer)
            .collect();
        let Some(c) = measure(o, stop, &d.support_source_ids, &lines) else {
            continue;
        };
        if occupied
            .iter()
            .any(|q| overlaps(*q, c.outline, stop.thickness * 1e-7))
        {
            continue;
        }
        if out
            .iter()
            .any(|other: &Casing| overlaps(other.outline, c.outline, 0.))
        {
            return None;
        }
        out.push(c);
    }
    Some(out)
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let mut additions = vec![];
    for c in derive(page).unwrap_or_default() {
        for (i, mut w) in c.walls.into_iter().enumerate() {
            w.id = format!("{PREFIX}{}:{}", c.opening, i + 1);
            let d = WallDecision {
                wall_id: w.id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("{PREFIX}{}", c.opening),
                component_wall_count: 3,
                junction_node_ids: vec![],
                support_wall_ids: vec![c.stop.to_owned()],
                support_source_ids: c.sources.clone(),
                opening_ids: vec![c.opening.to_owned()],
                room_ids: vec![],
                placement_extent: None,
            };
            additions.push((w, d));
        }
    }
    if !additions.is_empty() {
        let returns = return_core::derive(page, &additions).unwrap_or_default();
        additions.extend(returns);
    }
    for (w, d) in additions {
        page.placement_decisions.as_mut().ok_or(ERROR)?.push(d);
        page.semantics.routing.push(wall_route(&w));
        page.walls.push(w);
    }
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| derive(p).is_some_and(|v| !v.is_empty()),
        append,
        ERROR,
    )
}

pub(crate) fn pairs(page: &PageScan) -> Vec<PocketPair<'_>> {
    let mut pairs = super::grouped_hosts::sliding::pairs(page);
    let Some(i) = page.walls.iter().position(|w| w.id.starts_with(PREFIX)) else {
        return pairs;
    };
    let Some(ds) = page
        .placement_decisions
        .as_deref()
        .filter(|s| s.len() == page.walls.len())
    else {
        return pairs;
    };
    let walls: HashMap<_, _> = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, _)| (w.id.as_str(), w))
        .collect();
    let openings: HashMap<_, _> = page.openings.iter().map(|o| (o.id.as_str(), o)).collect();
    for (chunk, decisions) in page.walls[i..].chunks_exact(3).zip(ds[i..].chunks_exact(3)) {
        if !chunk[0].id.starts_with(PREFIX) {
            break;
        }
        let d = &decisions[0];
        let ([id], [stop_id]) = (d.opening_ids.as_slice(), d.support_wall_ids.as_slice()) else {
            continue;
        };
        let (Some(&opening), Some(&stop)) =
            (openings.get(id.as_str()), walls.get(stop_id.as_str()))
        else {
            continue;
        };
        if opening.evidence == OpeningEvidence::SignedGlazedPocketDoor
            && decisions.iter().all(|r| {
                r.status == WallStatus::Ready
                    && r.reason == REASON
                    && r.opening_ids == d.opening_ids
            })
        {
            pairs.push(PocketPair {
                opening,
                stop,
                rails: [&chunk[0], &chunk[1]],
                back: Some(&chunk[2]),
            });
        }
    }
    pairs
}

pub(crate) fn returns(page: &PageScan) -> impl Iterator<Item = (&Wall, &Wall, &WallDecision)> {
    let mut bodies = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, d)| {
            w.id.starts_with(PREFIX)
                && d.reason == REASON
                && d.status == WallStatus::Ready
                && d.opening_ids.is_empty()
                && d.support_wall_ids.len() == 2
        })
        .peekable();
    let walls: HashMap<_, _> = if bodies.peek().is_some() {
        page.walls.iter().map(|w| (w.id.as_str(), w)).collect()
    } else {
        HashMap::new()
    };
    bodies.filter_map(move |(w, d)| Some((w, *walls.get(d.support_wall_ids[0].as_str())?, d)))
}

pub(crate) fn attach(page: &PageScan, barriers: &[Value], openings: &mut [Value]) {
    let pairs = pairs(page);
    if pairs.is_empty() {
        return;
    }
    let by_id: HashMap<_, _> = pairs.iter().map(|p| (p.opening.id.as_str(), p)).collect();
    let visible: HashSet<_> = barriers
        .iter()
        .filter(|b| b["spans"].as_array().is_some_and(|v| !v.is_empty()))
        .filter_map(|b| b["wallId"].as_str())
        .collect();
    for (o, row) in page.openings.iter().zip(openings) {
        let Some(p) = by_id.get(o.id.as_str()) else {
            continue;
        };
        let [left, right] = p.rails;
        if [p.stop, left, right]
            .into_iter()
            .chain(p.back)
            .all(|w| visible.contains(w.id.as_str()))
        {
            let [a, b] = p.threshold();
            row["placementHostWallIds"] = json!([p.stop.id, left.id, right.id]);
            row["placementThreshold"] = json!({"start":a,"end":b});
        }
    }
}
