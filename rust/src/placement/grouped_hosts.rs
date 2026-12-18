//! A narrow lane in a hinged-door symbol can also be paired as a wall. Retain
//! both observations. Use the outer casing for the opening and only place
//! independently painted, outlined material terminating at its jambs.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{aperture_guard, corners, overlaps},
    painted_rectangle, wall_layers,
};
use crate::{
    model::{
        BodyEvidence, Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape,
        Wall, on_segment,
    },
    openings::physical_jambs::{PhysicalJambCorrection, PhysicalJambEvidence, structural},
    semantics::wall_route,
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
};

const PREFIX: &str = "grouped-frame:";
const REASON: WallReason = WallReason::SourceBoundedGroupedFrame;
const MAX_WORK: usize = 8_000_000;
type Quad = [Point; 4];
pub(crate) mod short;
pub(crate) mod sliding;

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

fn eligible(o: &Opening) -> bool {
    o.kind == OpeningKind::Door
        && o.evidence == OpeningEvidence::FiniteJambSwing
        && o.operation == "Hinged"
        && o.swing_observations.len() == 1
        && matches!(o.host_wall_ids.len(), 2 | 3)
}

#[derive(Clone, Copy)]
struct Line<'a> {
    id: &'a str,
    a: Point,
    b: Point,
    outline_only: bool,
}

#[derive(Default)]
struct Layer<'a> {
    lines: Vec<Line<'a>>,
    paint: Vec<(&'a str, Quad)>,
    clipped: Vec<(&'a str, [Point; 5])>,
}

struct Index<'a> {
    sources: HashMap<&'a str, &'a Primitive>,
    layers: HashMap<&'a str, Layer<'a>>,
    walls: HashMap<&'a str, &'a Wall>,
}

impl<'a> Index<'a> {
    fn new(page: &'a PageScan) -> Self {
        let certified: HashSet<_> = page.placement_paint_ids.iter().flatten().collect();
        let polygons: HashSet<_> = page.placement_polygon_paint_ids.iter().flatten().collect();
        // An outline rejected as a wall may still delimit a void. Never let
        // those strokes certify a solid flank or its structural paint.
        let outline: HashSet<_> = page
            .withheld_walls
            .iter()
            .flatten()
            .filter(|w| {
                w.reason == crate::model::WallSelectionReason::OutlineEdgePair
                    && w.furniture_outline.is_none()
            })
            .flat_map(|w| &w.wall.source_ids)
            .collect();
        let excluded: HashSet<_> = page
            .withheld_walls
            .iter()
            .flatten()
            .filter(|w| {
                w.reason != crate::model::WallSelectionReason::OutlineEdgePair
                    || w.furniture_outline.is_some()
            })
            .flat_map(|w| &w.wall.source_ids)
            .chain(
                page.objects
                    .iter()
                    .filter(|o| o.footprint.is_some() || o.geometry.is_some())
                    .flat_map(|o| &o.source_ids),
            )
            .collect();
        let mut layers = HashMap::<&str, Layer<'_>>::new();
        let mut sources = HashMap::with_capacity(page.primitives.len());
        for p in &page.primitives {
            sources.insert(p.id.as_str(), p);
            let Some(layer) = p.layer.as_deref() else {
                continue;
            };
            if !structural(p)
                || crate::layers::is_named_exterior_wall(layer)
                || excluded.contains(&p.id)
            {
                continue;
            }
            if let Shape::Line { start, end } = p.shape {
                layers.entry(layer).or_default().lines.push(Line {
                    id: &p.id,
                    a: start,
                    b: end,
                    outline_only: outline.contains(&p.id),
                });
            } else if outline.contains(&p.id) {
                continue;
            } else if certified.contains(&p.id)
                && let Some(q) = painted_rectangle(&p.shape)
            {
                layers.entry(layer).or_default().paint.push((&p.id, q));
            } else if polygons.contains(&p.id)
                && let Shape::Polyline {
                    points,
                    filled: true,
                    closed: true,
                } = &p.shape
                && let [a, b, c, d, e, f] = points.as_slice()
                && a == f
            {
                layers
                    .entry(layer)
                    .or_default()
                    .clipped
                    .push((&p.id, [*a, *b, *c, *d, *e]));
            }
        }
        Self {
            sources,
            layers,
            walls: page.walls.iter().map(|w| (w.id.as_str(), w)).collect(),
        }
    }
}

/// Coordinates with x increasing from hinge toward the closed leaf tip.
#[derive(Clone, Copy)]
struct Axis {
    origin: Point,
    unit: Point,
}
impl Axis {
    fn local(self, p: Point) -> Point {
        let v = p - self.origin;
        Point::new(self.unit.dot(v), self.unit.cross(v))
    }
    fn ordered(self, a: Point, b: Point) -> [Point; 2] {
        if self.unit.dot(b - a) > 0. {
            [a, b]
        } else {
            [b, a]
        }
    }
}

/// A union of transverse strokes can form a jamb cap where the core and
/// finish faces were drafted separately. Neither an inset stop nor a pair
/// of disjoint short marks establishes the width of that frame.
fn cap<'a>(ink: &Layer<'a>, axis: Axis, at: f64, half: f64, eps: f64) -> Option<Vec<&'a str>> {
    let mut parts = vec![];
    for s in &ink.lines {
        let [a, b] = [s.a, s.b].map(|p| axis.local(p));
        let (lo, hi) = (a.y.min(b.y), a.y.max(b.y));
        if (a.x - at).abs().max((b.x - at).abs()) <= eps
            && lo >= -half - eps
            && hi <= half + eps
            && hi - lo > eps
        {
            parts.push((lo, hi, s.id));
            if parts.len() > 64 {
                return None;
            }
        }
    }
    parts.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(b.1.total_cmp(&a.1))
            .then(a.2.cmp(b.2))
    });
    let mut end = -half;
    let mut ids = vec![];
    for (lo, hi, id) in parts {
        if lo > end + eps {
            return None;
        }
        if hi > end + eps {
            end = hi;
            ids.push(id);
        }
    }
    (end >= half - eps).then_some(ids)
}

fn measure(
    index: &Index<'_>,
    o: &Opening,
    ink: &Layer<'_>,
    layer: &str,
) -> Option<PhysicalJambCorrection> {
    let w = *index.walls.get(o.host_wall_id.as_str())?;
    // An area outline may have been paired a second time. It provides
    // neither positive evidence nor a competing structural candidate.
    let mut lanes = vec![];
    for id in o.host_wall_ids.iter().filter(|id| *id != &o.host_wall_id) {
        let item = *index.walls.get(id.as_str())?;
        if item.source_ids.len() != 2 {
            return None;
        }
        if item
            .source_ids
            .iter()
            .any(|id| index.sources.get(id.as_str()).is_none_or(|p| structural(p)))
        {
            lanes.push(item);
        }
    }
    let [lane] = lanes.as_slice() else {
        return None;
    };
    let swing = &o.swing_observations[0];
    let length = o.start.distance(o.end);
    let half = w.thickness * 0.5;
    let eps = w.thickness * 0.01;
    let ray = Axis {
        origin: o.start,
        unit: (o.end - o.start).unit(),
    };
    if w.body != BodyEvidence::ParallelFaces
        || lane.body != BodyEvidence::ParallelFaces
        || w.curve.is_some()
        || lane.curve.is_some()
        || o.physical_jambs.is_some()
        || !w.thickness.is_finite()
        || w.thickness <= 0.
        || length < 2. * w.thickness
        || !(0.1..0.75).contains(&(lane.thickness / w.thickness))
        || !o.host_wall_ids.contains(&w.id)
        || lane.source_ids.len() != 2
        || lane.source_ids.iter().any(|s| {
            !index
                .sources
                .get(s.as_str())
                .is_some_and(|p| structural(p) && p.layer.as_deref() == Some(layer))
        })
        || !crate::openings::validate_swing_sources(o, &index.sources)
    {
        return None;
    }
    let [a, b] = ray.ordered(lane.start, lane.end).map(|p| ray.local(p));
    if a.x <= 0. || b.x >= length || b.x - a.x < 0.8 * length || (a.y - b.y).abs() > eps {
        return None;
    }
    let mut rails = [None, None];
    for s in &ink.lines {
        let ends = ray.ordered(s.a, s.b);
        let [a, b] = ends.map(|p| ray.local(p));
        // One wall observation occasionally pairs a finish with a face.
        // Require the actual outer rails to enclose the *entire* inner
        // symbol. A rail coincident with a nested symbol cannot qualify.
        if (a.y - b.y).abs() > eps
            || (a.y.abs() - half).abs() > half * 0.5
            || (b.y.abs() - half).abs() > half * 0.5
            || !(-w.thickness..=eps).contains(&a.x)
            || !(-eps..w.thickness).contains(&(b.x - length))
        {
            continue;
        }
        if rails[usize::from(a.y > 0.)].replace((s.id, ends)).is_some() {
            return None;
        }
    }
    let [Some((left, [p, q])), Some((right, [r, s]))] = rails else {
        return None;
    };
    if !w.source_ids.iter().any(|id| id == left || id == right) {
        return None;
    }
    let (start, end) = ((p + r) * 0.5, (q + s) * 0.5);
    let axis = Axis {
        origin: start,
        unit: (end - start).unit(),
    };
    let width = p.distance(r);
    let tol = width * 1e-5;
    // The old cut must be the archived swing projection or an already
    // frame-sized interval. An arbitrary interval between them is invalid.
    let projected = o.start.distance(on_segment(swing.hinge, w.start, w.end).0)
        <= super::roundoff(w) * 2.
        && o.end
            .distance(on_segment(swing.closed_tip, w.start, w.end).0)
            <= super::roundoff(w) * 2.;
    let at_frame = start.distance(o.start) <= tol && end.distance(o.end) <= tol;
    if !(projected || at_frame)
        || (axis.local(swing.hinge).x <= tol
            || axis.local(swing.closed_tip).x >= start.distance(end) - tol)
        || [lane.start, lane.end]
            .iter()
            .any(|&p| axis.local(p).y.abs() + lane.thickness * 0.5 > width * 0.5 - tol)
        || ![p, r]
            .iter()
            .any(|&p| (ray.local(p).y.abs() - half).abs() <= eps)
    {
        return None;
    }
    if (q.distance(s) - width).abs() > tol
        || (r - p).dot(axis.unit).abs() > tol
        || (s - q).dot(axis.unit).abs() > tol
        || (p - q).cross(axis.unit).abs() > tol
    {
        return None;
    }
    let [wall_a, wall_b] = ray.ordered(w.start, w.end);
    if (start - wall_a).dot(ray.unit) < eps || (wall_b - end).dot(ray.unit) < eps {
        return None;
    }
    let mut caps = BTreeSet::new();
    for station in [0., start.distance(end)] {
        caps.extend(cap(ink, axis, station, width * 0.5, tol)?);
    }
    Some(PhysicalJambCorrection {
        opening_id: o.id.clone(),
        start,
        end,
        evidence: PhysicalJambEvidence {
            revision: 3,
            host_wall_id: w.id.clone(),
            original_start: o.start,
            original_end: o.end,
            source_layer: layer.to_owned(),
            rail_source_ids: vec![left.to_owned(), right.to_owned()],
            cap_source_ids: caps.into_iter().map(str::to_owned).collect(),
        },
    })
}

pub(crate) fn corrections(
    page: &PageScan,
    openings: &[Opening],
) -> Result<Vec<PhysicalJambCorrection>, String> {
    if !openings.iter().any(eligible) {
        return Ok(vec![]);
    }
    let index = Index::new(page);
    let mut found = vec![];
    let mut work = MAX_WORK;
    for o in openings.iter().filter(|o| eligible(o)) {
        let swing = &o.swing_observations[0];
        let Some(layer) = index
            .sources
            .get(swing.arc_source_id.as_str())
            .and_then(|p| p.layer.as_deref())
        else {
            continue;
        };
        let Some(ink) = index.layers.get(layer) else {
            continue;
        };
        let cost = ink
            .lines
            .len()
            .saturating_mul(3)
            .saturating_add(openings.len())
            .saturating_add(o.source_ids.len());
        let Some(left) = work.checked_sub(cost) else {
            return Ok(vec![]);
        };
        work = left;
        if let Some(c) = measure(&index, o, ink, layer) {
            let guard = corners(
                c.start,
                c.end,
                index.walls[o.host_wall_id.as_str()].thickness,
            );
            if openings.iter().any(|other| {
                other.id != o.id && overlaps(guard, corners(other.start, other.end, 1e-4), 1e-7)
            }) {
                continue;
            }
            found.push(c);
        }
    }
    Ok(found)
}

fn grouped(o: &Opening) -> bool {
    eligible(o) && o.physical_jambs.as_ref().is_some_and(|p| p.revision == 3)
}

struct Flank {
    start: Point,
    end: Point,
    width: f64,
    ids: BTreeSet<String>,
    opening: String,
    core_shift: f64,
}
impl Flank {
    fn body(&self) -> Quad {
        corners(self.start, self.end, self.width)
    }
}

/// Intersect the two terminating face strokes and the transverse paint
/// partition. Stop at the first broken face, including a transverse junction.
/// A bare double line (e.g. a glass panel) has no material authority.
fn flank(o: &Opening, ink: &Layer<'_>, axis: Axis, width: f64) -> Option<Flank> {
    let proof = o.physical_jambs.as_ref()?;
    measured_flank(
        o,
        ink,
        axis,
        width,
        proof
            .rail_source_ids
            .iter()
            .chain(&proof.cap_source_ids)
            .cloned(),
    )
}

fn measured_flank(
    o: &Opening,
    ink: &Layer<'_>,
    axis: Axis,
    width: f64,
    proof: impl Iterator<Item = String>,
) -> Option<Flank> {
    let eps = width * 1e-5;
    let half = width * 0.5;
    let mut ids = BTreeSet::new();
    let mut reach = f64::INFINITY;
    let mut seen = [false; 2];
    for s in &ink.lines {
        let [a, b] = axis.ordered(s.a, s.b).map(|p| axis.local(p));
        if s.outline_only
            || a.x.abs() > eps
            || b.x < width * 0.25
            || (a.y.abs() - half).abs() > eps
            || (a.y - b.y).abs() > eps
        {
            continue;
        }
        let side = usize::from(a.y > 0.);
        if seen[side] {
            return None;
        }
        seen[side] = true;
        reach = reach.min(b.x);
        ids.insert(s.id.to_owned());
    }
    if !seen.into_iter().all(|x| x) {
        return None;
    }
    let mut strips = vec![];
    for &(id, points) in &ink.paint {
        let local = points.map(|p| axis.local(p));
        let x = local.map(|p| p.x);
        let y = local.map(|p| p.y);
        let lo = x.into_iter().fold(f64::INFINITY, f64::min);
        let hi = x.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let a = y.into_iter().fold(f64::INFINITY, f64::min);
        let b = y.into_iter().fold(f64::NEG_INFINITY, f64::max);
        if hi <= eps
            || lo.abs() > eps
            || a < -half - eps
            || b > half + eps
            || !local.iter().all(|p| {
                (p.x - lo).abs().min((p.x - hi).abs()) <= eps
                    && (p.y - a).abs().min((p.y - b).abs()) <= eps
            })
        {
            continue;
        }
        reach = reach.min(hi);
        strips.push((a, b, id));
        if strips.len() > 16 {
            return None;
        }
    }
    // A mitred remote corner can turn the core into a pentagon. Convexity
    // and four witnessed points certify only the inscribed rectangle, up
    // to the shorter side. A notch, partial jamb or extrapolation fails.
    for &(id, points) in &ink.clipped {
        let ps = points.map(|p| axis.local(p));
        let mut ends = ps.iter().filter(|p| p.x.abs() <= eps);
        let (Some(a), Some(b), None) = (ends.next(), ends.next(), ends.next()) else {
            continue;
        };
        let (lo, hi) = (a.y.min(b.y), a.y.max(b.y));
        if lo < -half - eps
            || hi > half + eps
            || hi - lo <= eps
            || ps
                .iter()
                .any(|p| p.x < -eps || p.y < lo - eps || p.y > hi + eps)
        {
            continue;
        }
        let sign = (ps[1] - ps[0]).cross(ps[2] - ps[0]).signum();
        if !(0..5).all(|i| {
            let edge = ps[(i + 1) % 5] - ps[i];
            edge.norm() > eps
                && ps
                    .iter()
                    .all(|p| sign * edge.cross(*p - ps[i]) >= -eps * edge.norm())
        }) {
            continue;
        }
        let extent = |y: f64| {
            ps.iter()
                .filter(|p| (p.y - y).abs() <= eps)
                .map(|p| p.x)
                .fold(0., f64::max)
        };
        let bound = extent(lo).min(extent(hi));
        if bound <= eps {
            continue;
        }
        reach = reach.min(bound);
        strips.push((lo, hi, id));
        if strips.len() > 16 {
            return None;
        }
    }
    strips.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cursor = strips.first()?.0;
    let first = cursor;
    let mut core = None;
    for (a, b, id) in strips {
        if (a - cursor).abs() > eps {
            return None;
        }
        if b - a >= 0.7 * width && (a + b).abs() <= width * 1e-4 {
            core = Some((a, b));
        }
        cursor = b;
        ids.insert(id.to_owned());
    }
    if reach < width * 0.25 {
        return None;
    }
    let low = (first + half).abs() <= eps;
    let high = (cursor - half).abs() <= eps;
    let core_shift = core.map_or(0., |(a, b)| (a + b) * 0.5);
    // When a finish is occluded, retain just the verified core. Its other
    // finish must reach a measured wall face with no gap in the paint.
    let (start, width) = if low && high {
        (axis.origin, width)
    } else if low || high {
        let (a, b) = core?;
        (
            axis.origin + Point::new(-axis.unit.y, axis.unit.x) * core_shift,
            b - a,
        )
    } else {
        return None;
    };
    ids.extend(proof);
    Some(Flank {
        start,
        end: start + axis.unit * reach,
        width,
        ids,
        opening: o.id.clone(),
        core_shift,
    })
}

fn occupied(page: &PageScan, index: &Index<'_>) -> Vec<Quad> {
    let mut occupied = aperture_guard(page);
    occupied.extend(existing_bodies(page, index));
    occupied
}

fn existing_bodies(page: &PageScan, index: &Index<'_>) -> Vec<Quad> {
    let mut occupied = vec![];
    occupied.extend(
        page.objects
            .iter()
            .filter_map(|o| o.footprint.as_ref().map(|f| f.polygon)),
    );
    occupied.extend(
        page.withheld_walls
            .iter()
            .flatten()
            .filter_map(|w| w.furniture_outline),
    );
    for (w, d) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if d.status != WallStatus::Ready {
            continue;
        }
        let w = effective_wall(w, Some(d));
        if let Some(c) = w.curve {
            let r = c.radius + w.thickness * 0.5;
            let v = Point::new(r, 0.);
            occupied.push(corners(c.center - v, c.center + v, 2. * r));
        } else {
            occupied.push(corners(w.start, w.end, w.thickness));
        }
    }
    occupied.extend(wall_layers::layers(page).filter_map(|l| {
        let foot = l.footprint(index.walls.get(l.owner_id)?);
        Some(corners(foot.start, foot.end, foot.thickness))
    }));
    occupied.extend(wall_layers::contacts(page).iter().map(|c| c.outline));
    if page.walls.iter().any(super::bearing_spine_stock::is_stock) {
        occupied.extend(
            super::bearing_spine_stock::material_contacts(page)
                .into_iter()
                .map(|p| p.outline),
        );
    }
    occupied
}

fn recover(page: &PageScan) -> Option<Vec<Flank>> {
    let index = Index::new(page);
    let blocked = occupied(page, &index);
    let mut proposals = vec![];
    let mut budget = MAX_WORK;
    for o in page.openings.iter().filter(|o| grouped(o)) {
        let p = o.physical_jambs.as_ref()?;
        let Some(ink) = index.layers.get(p.source_layer.as_str()) else {
            continue;
        };
        let [left, right] = p.rail_source_ids.as_slice() else {
            continue;
        };
        let [Some(a), Some(b)] = [left, right].map(|id| index.sources.get(id.as_str())) else {
            continue;
        };
        let axis = Axis {
            origin: o.start,
            unit: (o.end - o.start).unit(),
        };
        let [Some(a), Some(b)] = [a, b].map(|s| match s.shape {
            Shape::Line { start, end } => Some(axis.ordered(start, end)[0]),
            _ => None,
        }) else {
            continue;
        };
        let width = a.distance(b);
        for (origin, unit) in [(o.start, axis.unit * -1.), (o.end, axis.unit)] {
            budget = budget.checked_sub(
                ink.lines.len() + ink.paint.len() + 5 * ink.clipped.len() + blocked.len(),
            )?;
            let Some(mut candidate) = flank(o, ink, Axis { origin, unit }, width) else {
                continue;
            };
            // PDF rounding can make the two face finishes differ by a tiny
            // fraction of the wall width. Adopt a core axis only when the
            // *opposite* placed core independently has that same coordinate.
            // Inset both sides so the original painted band is never exceeded.
            if candidate.start == origin && candidate.core_shift.abs() > 1e-9 {
                budget = budget.checked_sub(page.walls.len())?;
                let shift = Point::new(-unit.y, unit.x) * candidate.core_shift;
                let other = if origin == o.start { o.end } else { o.start };
                if page
                    .walls
                    .iter()
                    .zip(page.placement_decisions.iter().flatten())
                    .any(|(w, d)| {
                        if d.status != WallStatus::Ready || w.curve.is_some() {
                            return false;
                        }
                        let w = effective_wall(w, Some(d));
                        let [far, near] = Axis { origin, unit }.ordered(w.start, w.end);
                        near.distance(other + shift) <= 1e-8
                            && (near - far).cross(unit).abs() <= 1e-8
                    })
                {
                    candidate.start = candidate.start + shift;
                    candidate.end = candidate.end + shift;
                    candidate.width -= 2. * candidate.core_shift.abs();
                }
            }
            let body = candidate.body();
            if !blocked.iter().any(|&other| overlaps(body, other, 1e-7)) {
                proposals.push(candidate);
            }
        }
    }
    // Adjacent doors can share one pier. Keep it once if both measurements
    // agree, and reject all overlapping proposals with unequal coverage.
    budget.checked_sub(proposals.len().checked_mul(proposals.len())?)?;
    let mut rejected = HashSet::new();
    for (i, a) in proposals.iter().enumerate() {
        for (j, b) in proposals.iter().enumerate().take(i) {
            if overlaps(a.body(), b.body(), 1e-7) {
                rejected.insert(i);
                if a.start.distance(b.end) > 1e-7
                    || a.end.distance(b.start) > 1e-7
                    || (a.width - b.width).abs() > 1e-7
                {
                    rejected.insert(j);
                }
            }
        }
    }
    Some(
        proposals
            .into_iter()
            .enumerate()
            .filter_map(|(i, p)| (!rejected.contains(&i)).then_some(p))
            .collect(),
    )
}

pub(crate) fn apply(page: &mut PageScan) -> Result<(), String> {
    if !page.openings.iter().any(grouped) {
        return Ok(());
    }
    if page.walls.iter().any(is_stock) {
        return Err("duplicate grouped frame recovery".into());
    }
    let Some(bodies) = recover(page) else {
        return Ok(());
    };
    publish(page, bodies, PREFIX)
}

fn publish(page: &mut PageScan, bodies: Vec<Flank>, prefix: &str) -> Result<(), String> {
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing grouped frame placement decisions")?;
    for (i, f) in bodies.into_iter().enumerate() {
        let id = format!("{prefix}{}:{}", page.page_number, i + 1);
        let w = Wall {
            id: id.clone(),
            page: page.page_number,
            start: f.start,
            end: f.end,
            thickness: f.width,
            body: BodyEvidence::FilledBody,
            curve: None,
            source_ids: f.ids.into_iter().collect(),
            requires_review: false,
        };
        decisions.push(WallDecision {
            wall_id: id.clone(),
            status: WallStatus::Ready,
            reason: REASON,
            component_id: format!("p{}:{id}", w.page),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: w.source_ids.clone(),
            opening_ids: vec![f.opening],
            room_ids: vec![],
            placement_extent: None,
        });
        page.semantics.routing.push(wall_route(&w));
        page.walls.push(w);
    }
    Ok(())
}

// Last-in, first-out replay for frame placements. Rebuild even when no
// bodies were supplied, so deleting a complete group also fails validation.
pub(super) fn rewind_frames(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    prefix: &str,
    missing: impl FnOnce(&PageScan) -> bool,
    append: fn(&mut PageScan) -> Result<(), String>,
    failure: &'static str,
) -> Result<(), String> {
    let first = page
        .walls
        .iter()
        .position(|w| w.id.starts_with(prefix))
        .unwrap_or(page.walls.len());
    let count = page.walls.len() - first;
    let routes = page
        .semantics
        .routing
        .len()
        .checked_sub(count)
        .ok_or(failure)?;
    if page.semantics.routing[..routes]
        .iter()
        .any(|r| r.entity_id.starts_with(prefix))
    {
        return Err(failure.into());
    }
    if count == 0 {
        return if enabled && missing(page) {
            Err(failure.into())
        } else {
            Ok(())
        };
    }
    if !enabled {
        return Err(failure.into());
    }
    let base = page.to_mut();
    let supplied = base.walls.split_off(first);
    let decisions = base.placement_decisions.as_mut().ok_or(failure)?;
    if decisions.len() != first + count {
        return Err(failure.into());
    }
    let decisions = decisions.split_off(first);
    let routing = base.semantics.routing.split_off(routes);
    append(base)?;
    if base.walls[first..] != supplied
        || base.placement_decisions.as_ref().ok_or(failure)?[first..] != decisions
        || serde_json::to_value(&base.semantics.routing[routes..]).map_err(|_| failure)?
            != serde_json::to_value(&routing).map_err(|_| failure)?
    {
        return Err(failure.into());
    }
    base.walls.truncate(first);
    base.placement_decisions
        .as_mut()
        .ok_or(failure)?
        .truncate(first);
    base.semantics.routing.truncate(routes);
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let Some(first) = page.walls.iter().position(is_stock) else {
        return Ok(false);
    };
    let base = page.to_mut();
    let decisions = base
        .placement_decisions
        .as_mut()
        .ok_or("missing grouped frame placement decisions")?;
    if decisions.len() != base.walls.len()
        || base.walls[first..]
            .iter()
            .zip(&decisions[first..])
            .any(|(w, d)| {
                !is_stock(w)
                    || w.id != d.wall_id
                    || d.status != WallStatus::Ready
                    || d.reason != REASON
            })
    {
        return Err("invalid grouped frame placement suffix".into());
    }
    let ids: HashSet<_> = base.walls[first..].iter().map(|w| w.id.as_str()).collect();
    base.semantics
        .routing
        .retain(|r| !ids.contains(r.entity_id.as_str()));
    base.walls.truncate(first);
    decisions.truncate(first);
    Ok(true)
}

/// Resolve the two *placed* ends afresh. One or both may be a core already
/// selected by an earlier rule. Never associate a single jamb or a nearby line.
pub(crate) fn hosts(page: &PageScan) -> HashMap<&str, Vec<&Wall>> {
    let mut out = HashMap::new();
    let mut budget = MAX_WORK;
    for o in page.openings.iter().filter(|o| grouped(o)) {
        let Some(left) = budget.checked_sub(page.walls.len()) else {
            return HashMap::new();
        };
        budget = left;
        let axis = (o.end - o.start).unit();
        let mut sides = [vec![], vec![]];
        let mut blocked = false;
        for (w, d) in page
            .walls
            .iter()
            .zip(page.placement_decisions.iter().flatten())
        {
            if d.status != WallStatus::Ready || w.curve.is_some() {
                continue;
            }
            if o.host_wall_ids.contains(&w.id) {
                blocked = true;
                break;
            }
            let wall = effective_wall(w, Some(d));
            if super::overlap::aperture_crosses(&wall, o) {
                blocked = true;
                break;
            }
            if (wall.end - wall.start).unit().cross(axis).abs() > 1e-5 {
                continue;
            }
            let [a, b] = Axis {
                origin: o.start,
                unit: axis,
            }
            .ordered(wall.start, wall.end);
            let eps = wall.thickness * 5e-5;
            if o.start.distance(b) <= eps {
                sides[0].push(w)
            }
            if o.end.distance(a) <= eps {
                sides[1].push(w)
            }
        }
        if !blocked && let [[a], [b]] = [sides[0].as_slice(), sides[1].as_slice()] {
            out.insert(o.id.as_str(), vec![*a, *b]);
        }
    }
    out
}

#[cfg(test)]
mod tests;
