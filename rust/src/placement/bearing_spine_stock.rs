//! Exact painted core pieces joining independently placed interior bearing spans.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{aperture_guard, corners, overlaps},
    painted_rectangle,
    stepped_facade::Joint,
    wall_layers,
};
use crate::{
    model::{BodyEvidence, LayerKind, PageScan, Point, Primitive, Wall},
    semantics::wall_route,
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
};

mod continued_pockets;

const PREFIX: &str = "bearing-spine-stock:";
const REASON: WallReason = WallReason::SourceBoundedBearingSpine;
const MAX_WORK: usize = 4_000_000;
const MAX_CORE_PIECES: usize = 4;

#[derive(Clone, Copy)]
struct Paint<'a> {
    id: &'a str,
    layer: &'a str,
    footprint: [Point; 4],
}

impl<'a> Paint<'a> {
    fn native(p: &'a Primitive) -> Option<Self> {
        let layer = p.layer.as_deref()?;
        if !p.id.starts_with("pdf:")
            || !p.id.contains(":path:")
            || p.id.contains(":clip:")
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
            || !crate::layers::is_named_wall(layer)
            || crate::layers::is_named_exterior_wall(layer)
        {
            return None;
        }
        bearing_layer(layer).then_some(Self {
            id: &p.id,
            layer,
            footprint: painted_rectangle(&p.shape)?,
        })
    }
}

pub(crate) fn bearing_layer(layer: &str) -> bool {
    let lower = layer.to_lowercase();
    let words = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    let interior = words.clone().any(|w| {
        matches!(
            w,
            "interior" | "internal" | "innervegg" | "innervegger" | "partition" | "partitions"
        )
    });
    let bearing = words
        .clone()
        .any(|w| matches!(w, "bearing" | "loadbearing" | "bærende"));
    let negated = words
        .clone()
        .any(|w| matches!(w, "ikke" | "non" | "nonbearing" | "nonloadbearing"));
    interior && bearing && !negated
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    origin: Point,
    axis: Point,
    width: f64,
    eps: f64,
}

type Span = [[f64; 2]; 2];

fn limits(values: impl IntoIterator<Item = f64>) -> [f64; 2] {
    values
        .into_iter()
        .fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], v| {
            [lo.min(v), hi.max(v)]
        })
}

impl Frame {
    fn wall(w: &Wall) -> Option<Self> {
        if w.curve.is_some() || !w.thickness.is_finite() || w.thickness <= 1e-5 {
            return None;
        }
        let axis = (w.end - w.start).unit();
        if axis.norm() < 0.99999 {
            return None;
        }
        let positive = if axis.x.abs() >= axis.y.abs() {
            axis.x
        } else {
            axis.y
        };
        let (origin, axis) = if positive < 0. {
            (w.end, axis * -1.)
        } else {
            (w.start, axis)
        };
        Some(Self {
            origin,
            axis,
            width: w.thickness,
            eps: (w.thickness * 2e-5).max(1e-7),
        })
    }

    fn local(self, p: Point) -> Point {
        let v = p - self.origin;
        Point::new(v.dot(self.axis), self.axis.cross(v))
    }

    fn world(self, x: f64, y: f64) -> Point {
        self.origin + self.axis * x + Point::new(-self.axis.y, self.axis.x) * y
    }

    fn eq(self, a: f64, b: f64) -> bool {
        (a - b).abs() <= self.eps
    }
    fn pair(self, a: [f64; 2], b: [f64; 2]) -> bool {
        a.into_iter().zip(b).all(|(a, b)| self.eq(a, b))
    }

    fn extent(self, corners: [Point; 4]) -> Option<Span> {
        let p = corners.map(|p| self.local(p));
        let along = limits(p.iter().map(|q| q.x));
        let across = limits(p.iter().map(|q| q.y));
        (along[1] - along[0] > self.eps
            && across[1] - across[0] > self.eps
            && along.into_iter().all(|x| {
                across
                    .into_iter()
                    .all(|y| p.iter().any(|q| self.eq(q.x, x) && self.eq(q.y, y)))
            }))
        .then_some([along, across])
    }

    fn core(self, d: Span) -> bool {
        self.pair(d[1], [-self.width * 0.5, self.width * 0.5])
    }

    fn footprint(self, [a, b]: [f64; 2]) -> [Point; 4] {
        let half = self.width * 0.5;
        [
            self.world(a, half),
            self.world(b, half),
            self.world(b, -half),
            self.world(a, -half),
        ]
    }
}

#[derive(Clone, Copy)]
struct Local<'a> {
    paint: Paint<'a>,
    position: Span,
}

fn charge(work: &mut usize, n: usize) -> Option<()> {
    *work = work.checked_sub(n)?;
    Some(())
}

fn unique<T>(mut entries: impl Iterator<Item = T>) -> Option<T> {
    let a = entries.next()?;
    entries.next().is_none().then_some(a)
}

fn chain<'a>(frame: Frame, gap: [f64; 2], paints: &[Local<'a>]) -> Option<Vec<Paint<'a>>> {
    let [start, stop] = gap;
    let mut at = start;
    let mut selected = Vec::new();
    while !frame.eq(at, stop) {
        if selected.len() >= MAX_CORE_PIECES {
            return None;
        }
        let p = unique(paints.iter().filter(|p| {
            frame.core(p.position)
                && frame.eq(p.position[0][0], at)
                && p.position[0][1] > at + frame.eps
                && p.position[0][1] <= stop + frame.eps
        }))?;
        selected.push(p.paint);
        at = p.position[0][1];
    }
    (!selected.is_empty()).then_some(selected)
}

fn certified_anchor<'a>(
    w: &Wall,
    paint: &HashMap<&str, Paint<'a>>,
) -> Option<(Frame, Paint<'a>, f64)> {
    let frame = Frame::wall(w)?;
    let length = w.start.distance(w.end);
    let q = unique(
        w.source_ids
            .iter()
            .filter_map(|id| paint.get(id.as_str()).copied())
            .filter(|p| {
                frame
                    .extent(p.footprint)
                    .is_some_and(|span| frame.core(span) && frame.pair(span[0], [0., length]))
            }),
    )?;
    Some((frame, q, length))
}

#[derive(Clone)]
struct Branch<'a> {
    host: &'a str,
    bridge: Paint<'a>,
    terminal: Paint<'a>,
    source_head: Point,
    carrier_point: Point,
    contact_point: Point,
}

fn branch<'a>(
    frame: Frame,
    gap: [f64; 2],
    paint: &[Local<'a>],
    w: &'a Wall,
    center_eps: f64,
) -> Option<Branch<'a>> {
    if w.curve.is_some() || !w.thickness.is_finite() || w.thickness <= frame.eps {
        return None;
    }
    let [a, b] = [w.start, w.end].map(|p| frame.local(p));
    if !frame.eq(a.x, b.x) {
        return None;
    }
    let (tip, far, p) = if a.y.abs() < b.y.abs() {
        (a, b, w.start)
    } else {
        (b, a, w.end)
    };
    let sign = tip.y.signum();
    let plane = sign * frame.width * 0.5;
    let offset = sign * (tip.y - plane);
    if !(frame.eps..=0.25 * frame.width).contains(&offset) || sign * (far.y - tip.y) < w.thickness {
        return None;
    }
    // The physical inner paint rectangle must begin on the actual branch end
    // plane and occupy a substantial measured share of its independently Ready wall.
    let trunk = unique(paint.iter().filter(|p| {
        let [[u, v], [l, h]] = p.position;
        let side = if sign > 0. { l } else { h };
        let depth = v - u;
        frame.eq(side, tip.y)
            && ((u + v) * 0.5 - tip.x).abs() <= center_eps
            && (0.70 * w.thickness..=w.thickness + frame.eps).contains(&depth)
            && h - l >= w.thickness
            && (l + h) * sign * 0.5 > tip.y * sign
            && l >= a.y.min(b.y) - frame.eps
            && h <= a.y.max(b.y) + frame.eps
            && u >= gap[0] - frame.eps
            && v <= gap[1] + frame.eps
    }))?;
    let need = limits([tip.y, plane]);
    let bridge = unique(paint.iter().filter(|r| {
        r.paint.id != trunk.paint.id
            && frame.pair(r.position[0], trunk.position[0])
            && frame.pair(r.position[1], need)
    }))?;
    Some(Branch {
        host: &w.id,
        bridge: bridge.paint,
        terminal: trunk.paint,
        source_head: p,
        carrier_point: frame.world(tip.x, 0.),
        contact_point: frame.world(tip.x, plane),
    })
}

struct Candidate {
    wall: Wall,
    support_walls: Vec<String>,
    support_sources: Vec<String>,
    joints: Vec<BranchJoint>,
    material: [Point; 4],
    bridge_material: Vec<[Point; 4]>,
    paired: bool,
}

struct BranchJoint {
    joint: Joint,
    paint_id: String,
    outline: [Point; 4],
    across: [Point; 2],
    eps: f64,
}

pub(crate) struct BearingJunctionMaterial {
    pub owner_id: String,
    pub target_id: String,
    pub paint_id: String,
    pub outline: [Point; 4],
    /// Stem end point followed by the carrier face point.
    pub across: [Point; 2],
    pub eps: f64,
    pub source_ids: Vec<String>,
}

impl BearingJunctionMaterial {
    pub(crate) fn overlaps(&self, outline: [Point; 4]) -> bool {
        overlaps(self.outline, outline, 1e-7)
    }
}

fn guard(page: &PageScan, ready: &[(Cow<'_, Wall>, &WallDecision)]) -> Vec<[Point; 4]> {
    let mut guard = aperture_guard(page);
    guard.extend(
        page.objects
            .iter()
            .filter_map(|o| o.footprint.as_ref().map(|f| f.polygon)),
    );
    guard.extend(
        page.withheld_walls
            .iter()
            .flatten()
            .filter_map(|w| w.furniture_outline),
    );
    guard.extend(ready.iter().map(|(w, _)| {
        if let Some(curve) = w.curve {
            let r = curve.radius + w.thickness * 0.5;
            let d = Point::new(r, 0.);
            corners(curve.center - d, curve.center + d, 2. * r)
        } else {
            corners(w.start, w.end, w.thickness)
        }
    }));
    let by_id: HashMap<_, _> = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    guard.extend(wall_layers::layers(page).filter_map(|r| {
        let w = r.footprint(by_id.get(r.owner_id)?);
        Some(corners(w.start, w.end, w.thickness))
    }));
    guard.extend(wall_layers::contacts(page).iter().map(|w| w.outline));
    guard
}

fn axial_pair(frame: Frame, end: f64, peer: &Wall) -> Option<[f64; 2]> {
    if peer.curve.is_some() || !frame.eq(peer.thickness, frame.width) {
        return None;
    }
    let [a, b] = [peer.start, peer.end].map(|p| frame.local(p));
    let [base, _] = limits([a.x, b.x]);
    (frame.eq(a.y, 0.)
        && frame.eq(b.y, 0.)
        && (0.10 * frame.width..=2.6 * frame.width).contains(&(base - end)))
    .then_some([end, base])
}

fn continued_cap<'a>(
    frame: Frame,
    gap: [f64; 2],
    beyond_high: bool,
    paint: &[Local<'a>],
) -> Option<[&'a str; 3]> {
    let cut = gap[usize::from(beyond_high)];
    let edge = usize::from(!beyond_high);
    let extension = unique(paint.iter().filter(|q| {
        frame.core(q.position)
            && frame.eq(q.position[0][edge], cut)
            && q.position[0][1] - q.position[0][0] >= 2. * frame.width
    }))?;
    let [a, b] = extension.position[0];
    let side = |sign: f64| {
        unique(paint.iter().filter(|q| {
            let [[s, t], [l, h]] = q.position;
            let inner = if sign > 0. { l } else { -h };
            frame.eq(inner, frame.width * 0.5)
                && (frame.eps..=0.25 * frame.width).contains(&(h - l))
                && t.min(b) - s.max(a) >= 0.8 * frame.width
        }))
        .map(|q| q.paint.id)
    };
    Some([extension.paint.id, side(-1.)?, side(1.)?])
}

fn branches<'a>(
    frame: Frame,
    gap: [f64; 2],
    paint: &[Local<'a>],
    ready: impl Iterator<Item = &'a Wall>,
    center_eps: f64,
    work: &mut usize,
) -> Option<Vec<Branch<'a>>> {
    let near = ready
        .filter(|q| {
            [q.start, q.end]
                .into_iter()
                .map(|p| frame.local(p))
                .any(|p| {
                    p.x >= gap[0] - frame.eps
                        && p.x <= gap[1] + frame.eps
                        && p.y.abs() <= frame.width * 0.75
                })
        })
        .collect::<Vec<_>>();
    charge(work, near.len().saturating_mul(2 * paint.len()))?;
    Some(
        near.into_iter()
            .filter_map(|w| branch(frame, gap, paint, w, center_eps))
            .collect(),
    )
}

fn propose<'a>(
    page: u32,
    frame: Frame,
    gap: [f64; 2],
    pieces: Vec<Paint<'a>>,
    branches: Vec<Branch<'a>>,
    anchors: &[&Wall],
    guarded: &[[Point; 4]],
    extra_sources: &[&str],
    work: &mut usize,
) -> Option<Candidate> {
    if branches.is_empty() {
        return None;
    }
    let material = frame.footprint(gap);
    let bridge_material = branches
        .iter()
        .map(|b| b.bridge.footprint)
        .collect::<Vec<_>>();
    charge(
        work,
        guarded.len().saturating_mul(1 + bridge_material.len()),
    )?;
    if std::iter::once(&material)
        .chain(&bridge_material)
        .any(|&p| guarded.iter().any(|&q| overlaps(p, q, 1e-7)))
    {
        return None;
    }
    let source_ids = pieces.iter().map(|p| p.id.to_owned()).collect::<Vec<_>>();
    let support_walls = anchors
        .iter()
        .map(|w| w.id.as_str())
        .chain(branches.iter().map(|b| b.host))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let support_sources = pieces
        .iter()
        .map(|p| p.id)
        .chain(extra_sources.iter().copied())
        .chain(branches.iter().flat_map(|b| [b.bridge.id, b.terminal.id]))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let joints = branches
        .into_iter()
        .map(|b| BranchJoint {
            joint: Joint {
                wall_ids: [b.host.to_owned(), String::new()],
                points: [b.source_head, b.carrier_point],
                support_points: vec![b.contact_point],
                source_ids: support_sources.clone(),
            },
            paint_id: b.bridge.id.to_owned(),
            outline: b.bridge.footprint,
            across: [b.source_head, b.contact_point],
            eps: frame.eps,
        })
        .collect();
    Some(Candidate {
        wall: Wall {
            id: String::new(),
            page,
            start: frame.world(gap[0], 0.),
            end: frame.world(gap[1], 0.),
            thickness: frame.width,
            body: BodyEvidence::FilledBody,
            curve: None,
            source_ids,
            requires_review: false,
        },
        support_walls,
        support_sources,
        joints,
        material,
        bridge_material,
        paired: anchors.len() == 2,
    })
}

fn candidates(page: &PageScan) -> Option<Vec<Candidate>> {
    let ids: HashSet<_> = page
        .placement_paint_ids
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    if ids.is_empty() {
        return Some(vec![]);
    }
    let native = page
        .primitives
        .iter()
        .filter(|p| ids.contains(p.id.as_str()))
        .filter_map(Paint::native)
        .collect::<Vec<_>>();
    if native.is_empty() {
        return Some(vec![]);
    }
    let paint: HashMap<_, _> = native.iter().map(|&p| (p.id, p)).collect();
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, d)| d.status == WallStatus::Ready && !is_stock(w))
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let anchored = ready
        .iter()
        .filter_map(|(w, _)| certified_anchor(w, &paint).map(|a| (w.as_ref(), a)))
        .collect::<Vec<_>>();
    let guarded = guard(page, &ready);
    let mut work = MAX_WORK;
    let mut found = Vec::new();
    for (w, (frame, seed, length)) in &anchored {
        let frame = *frame;
        charge(&mut work, anchored.len().saturating_add(ready.len()))?;
        let pairs = anchored
            .iter()
            .filter(|(p, (_, s, _))| p.id != w.id && s.layer == seed.layer)
            .filter_map(|(p, (_, src, _))| Some((*p, src.id, axial_pair(frame, *length, p)?)))
            .collect::<Vec<_>>();
        let single_ended = ready.iter().filter(|(q, _)| q.id != w.id).any(|(q, _)| {
            [q.start, q.end]
                .into_iter()
                .map(|p| frame.local(p))
                .any(|p| {
                    p.y.abs() <= frame.width * 0.75
                        && ((p.x < 0. && p.x >= -1.1 * frame.width)
                            || (p.x > *length && p.x <= *length + 1.1 * frame.width))
                })
        });
        if pairs.is_empty() && !single_ended {
            continue;
        }
        charge(&mut work, paint.len())?;
        let local = native
            .iter()
            .filter(|p| p.layer == seed.layer)
            .filter_map(|&paint| {
                let position = frame.extent(paint.footprint)?;
                let [[a, b], [lo, hi]] = position;
                let margin = 3.0 * frame.width;
                let near = [0., *length]
                    .into_iter()
                    .any(|end| a <= end + margin && b >= end - margin);
                if !near || lo > margin || hi < -margin {
                    return None;
                }
                Some(Local { paint, position })
            })
            .collect::<Vec<_>>();
        for (peer, peer_source, gap) in pairs {
            charge(&mut work, local.len().saturating_mul(MAX_CORE_PIECES))?;
            let Some(core) = chain(frame, gap, &local) else {
                continue;
            };
            let others = ready
                .iter()
                .filter(|(q, _)| q.id != w.id && q.id != peer.id)
                .map(|(q, _)| q.as_ref());
            let lateral = branches(frame, gap, &local, others, frame.eps, &mut work)?;
            if let Some(c) = propose(
                page.page_number,
                frame,
                gap,
                core,
                lateral,
                &[w, peer],
                &guarded,
                &[seed.id, peer_source],
                &mut work,
            ) {
                found.push(c);
            }
        }
        if !single_ended {
            continue;
        }
        charge(&mut work, local.len())?;
        for part in local.iter().filter(|p| frame.core(p.position)) {
            let [lo, hi] = part.position[0];
            if !(0.85 * frame.width..=1.1 * frame.width).contains(&(hi - lo)) {
                continue;
            }
            let beyond_high = frame.eq(lo, *length);
            if !beyond_high && !frame.eq(hi, 0.) {
                continue;
            }
            let gap = [lo, hi];
            charge(&mut work, 3 * local.len())?;
            let Some([continuation, a, b]) = continued_cap(frame, gap, beyond_high, &local) else {
                continue;
            };
            let others = ready
                .iter()
                .filter(|(q, _)| q.id != w.id)
                .map(|(q, _)| q.as_ref());
            let lateral = branches(frame, gap, &local, others, frame.eps, &mut work)?;
            if let Some(c) = propose(
                page.page_number,
                frame,
                gap,
                vec![part.paint],
                lateral,
                &[w],
                &guarded,
                &[seed.id, continuation, a, b],
                &mut work,
            ) {
                found.push(c);
            }
        }
    }
    if !found.is_empty() && !page.pocket_door_cuts.is_empty() {
        let cuts = crate::openings::pocket_sliding::protected_cuts(page).ok()?;
        found.retain(|c| {
            std::iter::once(&c.material)
                .chain(&c.bridge_material)
                .all(|&p| !cuts.iter().any(|&q| overlaps(p, q, 1e-7)))
        });
    }
    charge(&mut work, found.len().saturating_pow(2))?;
    let conflicts = found
        .iter()
        .map(|a| {
            found.iter().any(|b| {
                !std::ptr::eq(a, b)
                    && (!a.paired || b.paired)
                    && std::iter::once(&a.material)
                        .chain(&a.bridge_material)
                        .any(|&p| {
                            std::iter::once(&b.material)
                                .chain(&b.bridge_material)
                                .any(|&q| overlaps(p, q, 1e-7))
                        })
            })
        })
        .collect::<Vec<_>>();
    let mut kept = found
        .into_iter()
        .zip(conflicts)
        .filter_map(|(q, conflicts)| (!conflicts).then_some(q))
        .collect::<Vec<_>>();
    kept.sort_by(|a, b| a.wall.source_ids.cmp(&b.wall.source_ids));
    for (i, c) in kept.iter_mut().enumerate() {
        c.wall.id = format!("{PREFIX}{}:{}", page.page_number, i + 1);
        for joint in &mut c.joints {
            joint.joint.wall_ids[1] = c.wall.id.clone();
        }
    }
    Some(kept)
}

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    if page.walls.iter().any(is_stock) {
        return Err("duplicate measured bearing spine recovery".into());
    }
    let found = candidates(page).unwrap_or_default();
    append_candidates(page, found)
}

pub(crate) fn append_pocket_seats(page: &mut PageScan) -> Result<(), String> {
    if !continued_pockets::has_inputs(page) {
        return Ok(());
    }
    if page.walls.iter().any(continued_pockets::is_seat) {
        return Err("duplicate bearing pocket seats".into());
    }
    let main = accepted_spine(page, true);
    let found = continued_pockets::derive(page, &main).unwrap_or_default();
    append_candidates(page, found)
}

fn append_candidates(page: &mut PageScan, found: Vec<Candidate>) -> Result<(), String> {
    if found.is_empty() {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("bearing spine stock requires placement decisions")?;
    for c in found {
        let w = c.wall;
        decisions.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: REASON,
            component_id: format!("p{}:{}", w.page, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: c.support_walls,
            support_source_ids: c.support_sources,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
        page.semantics.routing.push(wall_route(&w));
        page.walls.push(w);
    }
    Ok(())
}

pub(crate) fn rewind_recovery(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let Some(first) = page.walls.iter().position(is_stock) else {
        return Ok(false);
    };
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing bearing spine decisions")?;
    if decisions.len() != page.walls.len()
        || !page.walls[first..]
            .iter()
            .zip(&decisions[first..])
            .all(|(w, d)| {
                is_stock(w)
                    && w.id == d.wall_id
                    && d.status == WallStatus::Ready
                    && d.reason == REASON
            })
    {
        return Err("invalid bearing spine placement suffix".into());
    }
    let ids = page.walls[first..]
        .iter()
        .map(|w| w.id.clone())
        .collect::<HashSet<_>>();
    let base = page.to_mut();
    base.walls.truncate(first);
    base.placement_decisions
        .as_mut()
        .ok_or("missing bearing spine decisions")?
        .truncate(first);
    base.semantics
        .routing
        .retain(|r| !ids.contains(r.entity_id.as_str()));
    Ok(true)
}

fn accepted_spine(page: &PageScan, for_material: bool) -> Vec<Candidate> {
    if !page.walls.iter().any(is_stock) {
        return vec![];
    }
    candidates(page)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| matches_candidate(page, p, for_material))
        .collect()
}

fn matches_candidate(page: &PageScan, p: &Candidate, for_material: bool) -> bool {
    page.walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .any(|(w, d)| {
            *w == p.wall
                && d.reason == REASON
                && d.status == WallStatus::Ready
                && (!for_material
                    || (d.wall_id == w.id
                        && d.placement_extent.is_none()
                        && d.support_source_ids == p.support_sources
                        && d.support_wall_ids == p.support_walls))
        })
}

fn accepted(page: &PageScan, for_material: bool) -> Vec<Candidate> {
    let mut main = accepted_spine(page, for_material);
    if page.walls.iter().any(continued_pockets::is_seat) {
        let pocket_seats = continued_pockets::derive(page, &main).unwrap_or_default();
        main.extend(
            pocket_seats
                .into_iter()
                .filter(|p| matches_candidate(page, p, true)),
        );
    }
    main
}

pub(crate) fn joints(page: &PageScan) -> Vec<Joint> {
    accepted(page, false)
        .into_iter()
        .flat_map(|p| p.joints.into_iter().map(|j| j.joint))
        .collect()
}

pub(crate) fn material_contacts(page: &PageScan) -> Vec<BearingJunctionMaterial> {
    accepted(page, true)
        .into_iter()
        .flat_map(|p| p.joints)
        .map(|source| {
            let [target_id, owner_id] = source.joint.wall_ids;
            BearingJunctionMaterial {
                owner_id,
                target_id,
                paint_id: source.paint_id,
                outline: source.outline,
                across: source.across,
                eps: source.eps,
                source_ids: source.joint.source_ids,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frame {
        Frame {
            origin: Point::new(0., 0.),
            axis: Point::new(1., 0.),
            width: 4.,
            eps: 0.00008,
        }
    }

    #[test]
    fn authors_must_distinguish_bearing_from_non_bearing_material() {
        assert!(bearing_layer("Bærende innervegger"));
        assert!(bearing_layer("Internal load-bearing partitions"));
        assert!(!bearing_layer("Ikke-bærende innervegger"));
        assert!(!bearing_layer("Non-load-bearing partitions"));
        assert!(!bearing_layer("Interior partitions and cabinets"));
    }

    fn painted(id: &str, frame: Frame, range: Span) -> Local<'_> {
        let [[a, b], [c, d]] = range;
        let footprint = [
            frame.world(a, c),
            frame.world(b, c),
            frame.world(b, d),
            frame.world(a, d),
        ];
        Local {
            paint: Paint {
                id,
                layer: "interior bearing wall",
                footprint,
            },
            position: frame.extent(footprint).unwrap(),
        }
    }

    fn wall(id: &str, start: Point, end: Point, width: f64) -> Wall {
        Wall {
            id: id.into(),
            page: 1,
            start,
            end,
            thickness: width,
            body: BodyEvidence::FilledBody,
            curve: None,
            source_ids: vec![],
            requires_review: false,
        }
    }

    #[test]
    fn exact_spine_pieces_and_lateral_paint_are_both_required() {
        let f = frame();
        let gap = [10., 18.5];
        let p = [
            painted("north body", f, [[10., 14.], [-2., 2.]]),
            painted("native seam", f, [[14., 14.5], [-2., 2.]]),
            painted("south body", f, [[14.5, 18.5], [-2., 2.]]),
            painted("old supporting wall", f, [[10., 14.], [2.45, 22.]]),
            painted("lateral core strip", f, [[10., 14.], [2., 2.45]]),
        ];
        let t = wall("branch", Point::new(12., 2.45), Point::new(12., 22.), 5.);
        let old_one = wall("carrier a", Point::new(0., 0.), Point::new(10., 0.), 4.);
        let old_two = wall("carrier b", Point::new(18.5, 0.), Point::new(25., 0.), 4.);
        let compute = |p: &[Local<'_>], guard: &[[Point; 4]]| {
            let mut budget = MAX_WORK;
            let cores = chain(f, gap, p)?;
            let side = branch(f, gap, p, &t, f.eps)?;
            propose(
                1,
                f,
                gap,
                cores,
                vec![side],
                &[&old_one, &old_two],
                guard,
                &[],
                &mut budget,
            )
        };
        let c = compute(&p, &[]).unwrap();
        assert_eq!(
            c.wall.source_ids,
            ["north body", "native seam", "south body"]
        );
        assert_eq!(
            c.joints[0].joint.points,
            [Point::new(12., 2.45), Point::new(12., 0.)]
        );
        assert_eq!(c.joints[0].joint.support_points, [Point::new(12., 2.)]);
        assert!(compute(&p[..4], &[]).is_none());
        assert!(
            compute(
                &p.iter()
                    .copied()
                    .filter(|r| r.paint.id != "native seam")
                    .collect::<Vec<_>>(),
                &[]
            )
            .is_none()
        );
        // Positive geometry cannot override either protected opening or fitted fixture footprints.
        assert!(compute(&p, &[f.footprint([13.5, 14.5])]).is_none());
        assert!(
            compute(
                &p,
                &[painted("fixture", f, [[10.5, 13.5], [2.2, 3.]])
                    .paint
                    .footprint]
            )
            .is_none()
        );
    }

    #[test]
    fn single_ended_branch_needs_two_visible_facings_and_independent_continuation() {
        let f = frame();
        let gap = [-4., 0.];
        let p = [
            painted("candidate", f, [gap, [-2., 2.]]),
            painted("native continuing body", f, [[-16., -4.], [-2., 2.]]),
            painted("left face", f, [[-15., -4.], [-2.45, -2.]]),
            painted("right face", f, [[-15., -4.], [2., 2.45]]),
        ];
        assert_eq!(
            continued_cap(f, gap, false, &p).unwrap(),
            ["native continuing body", "left face", "right face"]
        );
        assert!(continued_cap(f, gap, false, &p[..3]).is_none());
        assert!(continued_cap(f, gap, true, &p).is_none());
        let mut unknown = p;
        unknown[1] = painted("masked end", f, [[-16., -4.1], [-2., 2.]]);
        assert!(continued_cap(f, gap, false, &unknown).is_none());
    }
}
