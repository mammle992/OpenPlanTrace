//! Recover signed, partly opened PDF doors with bounded source hardware.
use super::{
    physical_jambs::structural,
    pocket_sliding::{overlaps, physical_exclusions, strip},
    short_swing::{Signs, is_short},
};
use crate::{
    input::raster::PdfRoute,
    model::*,
    semantics::{RoutingItem, RoutingKind, Span},
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
};

pub(crate) mod returns;
mod standalone;

const PAIR_PREFIX: &str = "authored-short-swing-pair:";
const SINGLE_PREFIX: &str = "authored-short-swing-single:";
const MAX_GEOMETRY_WORK: usize = 12_000_000;
const LEGACY_FRAME_SOURCES: usize = 4;

#[derive(Clone, Copy)]
struct Line<'a> {
    id: &'a str,
    layer: &'a str,
    a: Point,
    b: Point,
}

impl Line<'_> {
    fn matches(self, a: Point, b: Point, eps: f64) -> bool {
        (self.a.distance(a) <= eps && self.b.distance(b) <= eps)
            || (self.b.distance(a) <= eps && self.a.distance(b) <= eps)
    }
}

struct Leaf<'a> {
    arc: &'a Primitive,
    hinge: Point,
    closed: Point,
    open: Point,
    rail_id: &'a str,
    sources: [&'a str; 4],
    radius: f64,
}

impl Leaf<'_> {
    fn observation(&self) -> SwingObservation {
        SwingObservation {
            arc_source_id: self.arc.id.clone(),
            segment_source_ids: vec![],
            hinge: self.hinge,
            closed_tip: self.closed,
            open_tip: self.open,
            leaf_tolerance: self.radius * 0.006,
            open_leaf_source_ids: vec![self.rail_id.to_owned()],
            closed_leaf_source_ids: vec![],
        }
    }
}

fn leaf<'a>(arc: &'a Primitive, lines: &[Line<'a>]) -> Option<Leaf<'a>> {
    let Shape::Arc {
        center: hinge,
        radius,
        start_angle,
        sweep,
    } = arc.shape
    else {
        return None;
    };
    let ends =
        [start_angle, start_angle + sweep].map(|a| hinge + Point::new(a.cos(), a.sin()) * radius);
    let eps = radius * 0.006;
    let hardware_eps = radius * 0.0003;
    let mut choices = Vec::new();
    for i in 0..2 {
        let open = ends[i];
        let nearby: Vec<_> = lines
            .iter()
            .copied()
            .filter(|l| {
                l.layer == arc.layer_name()
                    && [l.a, l.b]
                        .into_iter()
                        .all(|p| p.distance(hinge).min(p.distance(open)) <= radius * 0.085)
            })
            .collect();
        if nearby.len() > 96 {
            continue;
        }
        for l in nearby.iter().filter(|l| l.matches(hinge, open, eps)) {
            let (a, b) = if l.a.distance(hinge) < l.b.distance(hinge) {
                (l.a, l.b)
            } else {
                (l.b, l.a)
            };
            // Authored leaves have two complete sides and finite, square caps.
            let d = (b - a).unit();
            for c in nearby.iter().filter_map(|s| {
                let far = if s.a.distance(a) <= hardware_eps {
                    s.b
                } else if s.b.distance(a) <= hardware_eps {
                    s.a
                } else {
                    return None;
                };
                let v = far - a;
                ((radius * 0.018..=radius * 0.08).contains(&v.norm())
                    && v.dot(d).abs() <= hardware_eps)
                    .then_some((s.id, v))
            }) {
                let rail = nearby
                    .iter()
                    .find(|t| t.matches(a + c.1, b + c.1, hardware_eps));
                let tip = nearby.iter().find(|t| t.matches(b, b + c.1, hardware_eps));
                if let (Some(rail), Some(tip)) = (rail, tip) {
                    choices.push(Leaf {
                        arc,
                        hinge,
                        closed: ends[1 - i],
                        open,
                        radius,
                        rail_id: l.id,
                        sources: [l.id, c.0, rail.id, tip.id],
                    });
                }
            }
        }
    }
    let first = choices.pop()?;
    choices
        .iter()
        .all(|other| other.open == first.open && other.sources == first.sources)
        .then_some(first)
}

#[derive(Clone)]
struct Cap<'a> {
    station: f64,
    lo: f64,
    hi: f64,
    ids: Vec<&'a str>,
}

fn caps<'a>(
    lines: &[Line<'a>],
    layer: &str,
    origin: Point,
    axis: Point,
    length: f64,
    right: bool,
) -> Vec<Cap<'a>> {
    let grab = |p: Point| {
        let v = p - origin;
        (v.dot(axis), axis.cross(v))
    };
    let eps = length * 0.0016;
    let mut pieces = Vec::new();
    for l in lines.iter().filter(|l| l.layer == layer) {
        let [(x, y), (u, v)] = [l.a, l.b].map(grab);
        let station = (x + u) * 0.5;
        let beyond = if right { station - length } else { -station };
        if (length * 0.006..=length * 0.08).contains(&beyond)
            && (x - u).abs() <= eps
            && (y - v).abs() > eps
            && y.abs().max(v.abs()) <= length * 0.18
        {
            pieces.push((station, y.min(v), y.max(v), l.id));
        }
    }
    if pieces.len() > 96 {
        return vec![];
    }
    pieces.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.3.cmp(b.3)));
    let mut runs = Vec::new();
    let mut remaining = pieces.as_slice();
    while let Some(first) = remaining.first() {
        let n = remaining.partition_point(|p| (p.0 - first.0).abs() <= eps);
        let mut joined = remaining[..n].to_vec();
        remaining = &remaining[n..];
        joined.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.3.cmp(b.3)));
        let mut candidates: Vec<Cap<'a>> = vec![];
        for (station, lo, hi, id) in joined {
            if let Some(previous) = candidates.last_mut()
                && lo <= previous.hi + eps
            {
                previous.hi = previous.hi.max(hi);
                previous.ids.push(id);
                continue;
            }
            candidates.push(Cap {
                station,
                lo,
                hi,
                ids: vec![id],
            });
        }
        runs.extend(candidates.into_iter().filter(|j| {
            (length * 0.066..=length * 0.16).contains(&(j.hi - j.lo)) && j.lo <= eps && j.hi >= -eps
        }));
    }
    runs
}

struct Aperture<'a> {
    start: Point,
    end: Point,
    clear: [Point; 4],
    ids: Vec<&'a str>,
}

fn aperture<'a>(lines: &[Line<'a>], layer: &str, start: Point, end: Point) -> Option<Aperture<'a>> {
    let length = start.distance(end);
    let axis = (end - start).unit();
    let eps = length * 0.003;
    let l = caps(lines, layer, start, axis, length, false);
    let r = caps(lines, layer, start, axis, length, true);
    let mates: Vec<_> = l
        .iter()
        .flat_map(|a| r.iter().map(move |b| (a, b)))
        .filter(|(a, b)| {
            (a.lo - b.lo).abs().max((a.hi - b.hi).abs()) <= eps
                && (a.station + b.station - length).abs() <= eps
        })
        .collect();
    let mut outer = mates.iter().copied().filter(|(a, b)| {
        mates.iter().all(|(x, y)| {
            a.station <= x.station + eps
                && b.station >= y.station - eps
                && a.lo <= x.lo + eps
                && b.lo <= y.lo + eps
                && a.hi >= x.hi - eps
                && b.hi >= y.hi - eps
        })
    });
    let (a, b) = outer.next()?;
    if outer.next().is_some() {
        return None;
    }
    let width = a.hi.min(b.hi) - a.lo.max(b.lo);
    let normal = Point::new(-axis.y, axis.x);
    let center = normal * ((a.hi.min(b.hi) + a.lo.max(b.lo)) * 0.5);
    let start = start + axis * a.station + center;
    let end = start + axis * (b.station - a.station);
    let mut ids = a.ids.clone();
    ids.extend_from_slice(&b.ids);
    Some(Aperture {
        start,
        end,
        // Compare interior stock rather than boundary rounding at the terminals.
        clear: strip(start + axis * eps, end - axis * eps, width - 2. * eps),
        ids,
    })
}

fn coherent_pair(a: &Leaf<'_>, b: &Leaf<'_>) -> bool {
    let d = (b.hinge - a.hinge).unit();
    let closed_a = (a.closed - a.hinge).unit();
    let closed_b = (b.closed - b.hinge).unit();
    let open_a = (a.open - a.hinge).unit();
    let open_b = (b.open - b.hinge).unit();
    a.arc.layer == b.arc.layer
        && a.closed.distance(b.closed) <= a.radius.min(b.radius) * 0.006
        && (a.radius - b.radius).abs() <= a.radius.min(b.radius) * 0.05
        && closed_a.dot(d) >= 0.999
        && closed_b.dot(d) <= -0.999
        && open_a.dot(d) > 0.
        && open_b.dot(d) < 0.
        && (open_a.dot(d) + open_b.dot(d)).abs() <= 0.012
        && open_a.cross(d) * open_b.cross(d) > 0.
        && a.sources.iter().all(|x| !b.sources.contains(x))
}

fn closed_hardware(
    window: &Opening,
    leaf: &Leaf<'_>,
    sources: &HashMap<&str, &Primitive>,
    host: &Wall,
) -> bool {
    if window.source_ids.windows(2).any(|ids| ids[0] >= ids[1]) {
        return false;
    }
    let Some(lines) = window
        .source_ids
        .iter()
        .map(|id| {
            let p = sources.get(id.as_str())?;
            if p.layer != leaf.arc.layer {
                return None;
            }
            let Shape::Line { start, end } = p.shape else {
                return None;
            };
            Some(Line {
                id: &p.id,
                layer: p.layer_name(),
                a: start,
                b: end,
            })
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let axis = (leaf.closed - leaf.hinge).unit();
    let eps = leaf.radius * 0.002;
    let rail = |l: &Line<'_>| {
        let d = l.b - l.a;
        d.norm() >= leaf.radius * 0.90 && d.unit().dot(axis).abs() >= 0.9995
    };
    let (rails, caps): (Vec<_>, Vec<_>) = lines.into_iter().partition(rail);
    let ([a, b], [c, d]) = (rails.as_slice(), caps.as_slice()) else {
        return false;
    };
    let ordered = |l: Line<'_>| {
        if (l.b - l.a).dot(axis) > 0. {
            [l.a, l.b]
        } else {
            [l.b, l.a]
        }
    };
    let [a0, a1] = ordered(*a);
    let [b0, b1] = ordered(*b);
    if (a0 - leaf.hinge).dot(axis).abs() > leaf.radius * 0.08
        || (a1 - leaf.closed).dot(axis).abs() > leaf.radius * 0.08
        || [a0, b0]
            .into_iter()
            .all(|p| on_segment(p, leaf.hinge, leaf.closed).0.distance(p) > leaf.radius * 0.045)
        || !(leaf.radius * 0.015..=leaf.radius * 0.08).contains(&a0.distance(b0))
        || !((c.matches(a0, b0, eps) && d.matches(a1, b1, eps))
            || (d.matches(a0, b0, eps) && c.matches(a1, b1, eps)))
    {
        return false;
    }
    let [u, v] = [c, d].map(|l| on_segment((l.a + l.b) * 0.5, host.start, host.end).0);
    (window.start.distance(u) < 1e-7 && window.end.distance(v) < 1e-7)
        || (window.start.distance(v) < 1e-7 && window.end.distance(u) < 1e-7)
}

fn route(opening: &Opening) -> RoutingItem {
    RoutingItem {
        kind: if opening.kind == OpeningKind::Window {
            RoutingKind::WindowCandidate
        } else {
            RoutingKind::DoorPassageCandidate
        },
        entity_id: opening.id.clone(),
        source_ids: opening.source_ids.clone(),
        span: Some(Span {
            start: opening.start,
            end: opening.end,
        }),
        curve: None,
        room_ids: vec![],
        usable_for_routing: false,
        requires_review: true,
    }
}

fn matching_route(a: &RoutingItem, opening: &Opening) -> bool {
    let b = route(opening);
    a.kind == b.kind
        && a.entity_id == b.entity_id
        && a.source_ids == b.source_ids
        && a.span
            .as_ref()
            .is_some_and(|s| s.start == opening.start && s.end == opening.end)
        && a.curve.is_none()
        && a.room_ids.is_empty()
        && !a.usable_for_routing
        && a.requires_review
}

struct Changes {
    singles: Vec<(usize, usize, Opening)>,
    appended: Vec<Opening>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.singles.is_empty() && self.appended.is_empty()
    }
}

fn image_footprints(page: &PageScan) -> Option<Vec<[Point; 2]>> {
    let pdf = page.pdf_input.as_ref()?;
    if pdf.route == PdfRoute::Raster {
        return None;
    }
    let mut registered: BTreeSet<_> = pdf.source_image_ids.iter().map(String::as_str).collect();
    if registered.len() != pdf.source_image_ids.len() {
        return None;
    }
    let mut images = Vec::new();
    for p in &page.primitives {
        if let Shape::Image { min, max } = p.shape {
            if !registered.remove(p.id.as_str())
                || !min.finite()
                || !max.finite()
                || min.x >= max.x
                || min.y >= max.y
            {
                return None;
            }
            images.push([min, max]);
        }
    }
    (registered.is_empty() && (pdf.route != PdfRoute::Mixed || !images.is_empty()))
        .then_some(images)
}

fn image_clear(center: Point, radius: f64, images: &[[Point; 2]]) -> bool {
    // A half swing, adjacent leaf frame and paired span's nearby door sign
    // can extend outside the arc radius. Check their local envelope.
    let padding = radius * 1.8;
    images.iter().all(|[min, max]| {
        center.x + padding < min.x
            || center.x - padding > max.x
            || center.y + padding < min.y
            || center.y - padding > max.y
    })
}

fn recover(page: &PageScan, allow_standalone: bool) -> Changes {
    let mut changes = Changes {
        singles: vec![],
        appended: vec![],
    };
    let Some(images) = image_footprints(page) else {
        return changes;
    };
    let arcs: Vec<_> = page
        .primitives
        .iter()
        .filter(|p| {
            structural(p)
                && matches!(
                    p.shape,
                    Shape::Arc { center, radius, sweep, .. }
                        if radius > 1e-6 && is_short(sweep) && image_clear(center, radius, &images)
                )
        })
        .collect();
    if arcs.is_empty() || arcs.len().saturating_mul(page.primitives.len()) > MAX_GEOMETRY_WORK {
        return changes;
    }
    let lines: Vec<_> = page
        .primitives
        .iter()
        .filter(|p| structural(p))
        .filter_map(|p| match p.shape {
            Shape::Line { start, end } => Some(Line {
                id: &p.id,
                layer: p.layer_name(),
                a: start,
                b: end,
            }),
            _ => None,
        })
        .collect();
    let leaves: Vec<_> = arcs.iter().filter_map(|p| leaf(p, &lines)).collect();
    let signs = Signs::new(page.primitives.iter());
    let sources: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let walls: HashMap<_, _> = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    let solids = std::cell::OnceCell::new();
    let clear = |a: &Aperture<'_>, except: Option<&str>| {
        !solids
            .get_or_init(|| physical_exclusions(page))
            .iter()
            .any(|&solid| overlaps(a.clear, solid))
            && !page.opening_evidence().any(|o| {
                except != Some(o.id.as_str()) && overlaps(a.clear, strip(o.start, o.end, 0.001))
            })
    };
    let mut used = BTreeSet::new();
    for (index, window) in page.openings.iter().enumerate() {
        if window.evidence != OpeningEvidence::FiniteWindowAssembly
            || window.kind != OpeningKind::Window
            || window.operation != "Fixed"
            || !window.requires_review
            || window.hinge.is_some()
            || !window.swing_observations.is_empty()
            || window.physical_jambs.is_some()
            || window.source_ids.len() != LEGACY_FRAME_SOURCES
            || !matches!(window.host_wall_ids.as_slice(), [id] if id == &window.host_wall_id)
            || page
                .window_panes
                .iter()
                .any(|p| p.frame_opening_id == window.id)
        {
            continue;
        }
        let Some(host) = walls.get(window.host_wall_id.as_str()) else {
            continue;
        };
        let mut proposed = leaves.iter().filter_map(|leaf| {
            let a = leaf.hinge.distance(window.start) + leaf.closed.distance(window.end);
            let b = leaf.hinge.distance(window.end) + leaf.closed.distance(window.start);
            if a.min(b) > leaf.radius * 0.15 || !closed_hardware(window, leaf, &sources, host) {
                return None;
            }
            let sign = signs.at(leaf.arc, leaf.hinge, leaf.closed)?;
            let rough = aperture(&lines, leaf.arc.layer_name(), leaf.hinge, leaf.closed)?;
            clear(&rough, Some(&window.id)).then_some((leaf, sign, rough))
        });
        let Some((leaf, sign, rough)) = proposed.next() else {
            continue;
        };
        if proposed.next().is_some() || used.contains(leaf.arc.id.as_str()) {
            continue;
        }
        let Some(route_index) = page
            .semantics
            .routing
            .iter()
            .position(|r| matching_route(r, window))
        else {
            continue;
        };
        let mut door = window.clone();
        door.kind = OpeningKind::Door;
        door.operation = "Hinged".into();
        door.evidence = OpeningEvidence::AuthoredShortSwingDoor;
        let swing = leaf.observation();
        door.hinge = Some(swing.hinge);
        door.swing_observations = vec![swing];
        let mut evidence = BTreeSet::from(sign);
        evidence.extend(rough.ids);
        evidence.extend(leaf.sources);
        evidence.insert(&leaf.arc.id);
        door.source_ids.extend(
            evidence
                .into_iter()
                .filter(|id| !window.source_ids.iter().any(|s| s == id))
                .map(str::to_owned),
        );
        used.insert(leaf.arc.id.as_str());
        changes.singles.push((index, route_index, door));
    }
    let mut proposals = Vec::new();
    for (i, a) in leaves.iter().enumerate() {
        for b in &leaves[i + 1..] {
            if used.contains(a.arc.id.as_str())
                || used.contains(b.arc.id.as_str())
                || !coherent_pair(a, b)
            {
                continue;
            }
            let Some(sign) = signs.at(a.arc, a.hinge, b.hinge) else {
                continue;
            };
            let Some(rough) = aperture(&lines, a.arc.layer_name(), a.hinge, b.hinge) else {
                continue;
            };
            if !clear(&rough, None) {
                continue;
            }
            proposals.push((a, b, sign, rough));
        }
    }
    for (a, b, sign, rough) in &proposals {
        if proposals.iter().any(|(c, d, _, other)| {
            (a.arc.id != c.arc.id || b.arc.id != d.arc.id)
                && (a.arc.id == c.arc.id
                    || a.arc.id == d.arc.id
                    || b.arc.id == c.arc.id
                    || b.arc.id == d.arc.id
                    || overlaps(rough.clear, other.clear))
        }) {
            continue;
        }
        let mut ids = BTreeSet::from(*sign);
        ids.extend(rough.ids.iter().copied());
        ids.extend(a.sources);
        ids.extend(b.sources);
        ids.extend([a.arc.id.as_str(), b.arc.id.as_str()]);
        changes.appended.push(Opening {
            id: format!(
                "{PAIR_PREFIX}{}:{}",
                page.page_number,
                changes.appended.len() + 1
            ),
            page: page.page_number,
            kind: OpeningKind::Door,
            operation: "Hinged".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start: rough.start,
            end: rough.end,
            hinge: Some(a.hinge),
            swing_observations: vec![a.observation(), b.observation()],
            source_ids: ids.into_iter().map(str::to_owned).collect(),
            evidence: OpeningEvidence::AuthoredShortSwingDoor,
            requires_review: true,
            physical_jambs: None,
        });
    }
    if allow_standalone {
        let found = standalone::recover(page, &lines, &leaves, &signs, &changes, clear);
        changes.appended.extend(found);
    }
    changes
}

fn append_selected(page: &mut PageScan, allow_standalone: bool) -> Result<(), String> {
    let changes = recover(page, allow_standalone);
    for (i, r, door) in changes.singles {
        page.semantics.routing[r] = route(&door);
        page.openings[i] = door;
    }
    page.semantics
        .routing
        .extend(changes.appended.iter().map(route));
    page.openings.extend(changes.appended);
    Ok(())
}

#[cfg(test)]
fn append(page: &mut PageScan) -> Result<(), String> {
    append_selected(page, false)
}

pub(crate) fn append_v51(page: &mut PageScan) -> Result<(), String> {
    append_selected(page, true)
}

fn appended_id(id: &str) -> bool {
    id.starts_with(PAIR_PREFIX) || id.starts_with(SINGLE_PREFIX)
}

fn is_new(o: &Opening) -> bool {
    o.evidence == OpeningEvidence::AuthoredShortSwingDoor || appended_id(&o.id)
}

pub(crate) fn rewind_recovery(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<bool, String> {
    rewind_selected(page, enabled, false)
}

pub(crate) fn rewind_recovery_v51(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    rewind_selected(page, true, true)
}

fn rewind_selected(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    allow_standalone: bool,
) -> Result<bool, String> {
    let failure = "authored short swing door output failed source replay";
    let archived = page.as_ref();
    let saved: Vec<_> = archived
        .openings
        .iter()
        .enumerate()
        .filter(|(_, o)| is_new(o))
        .collect();
    if !enabled {
        return if saved.is_empty()
            && !archived
                .semantics
                .routing
                .iter()
                .any(|r| appended_id(&r.entity_id))
        {
            Ok(false)
        } else {
            Err(failure.into())
        };
    }
    if archived.window_panes.iter().any(|p| is_new(&p.observation)) {
        return Err(failure.into());
    }
    if saved.is_empty() {
        return if recover(archived, allow_standalone).is_empty()
            && !archived
                .semantics
                .routing
                .iter()
                .any(|r| appended_id(&r.entity_id))
        {
            Ok(false)
        } else {
            Err(failure.into())
        };
    }
    let mut base = archived.clone();
    let mut appended_count = 0;
    for &(i, o) in &saved {
        if o.evidence != OpeningEvidence::AuthoredShortSwingDoor {
            return Err(failure.into());
        }
        if appended_id(&o.id) {
            appended_count += 1;
            continue;
        }
        let mut matching = archived
            .semantics
            .routing
            .iter()
            .enumerate()
            .filter(|(_, r)| r.entity_id == o.id);
        let Some((r, s)) = matching.next() else {
            return Err(failure.into());
        };
        if matching.next().is_some()
            || !matching_route(s, o)
            || o.source_ids.len() <= LEGACY_FRAME_SOURCES
        {
            return Err(failure.into());
        }
        let w = &mut base.openings[i];
        w.kind = OpeningKind::Window;
        w.operation = "Fixed".into();
        w.evidence = OpeningEvidence::FiniteWindowAssembly;
        w.swing_observations.clear();
        w.hinge = None;
        w.source_ids.truncate(LEGACY_FRAME_SOURCES);
        base.semantics.routing[r] = route(w);
    }
    let opening_end = archived
        .openings
        .len()
        .checked_sub(appended_count)
        .ok_or(failure)?;
    let route_end = archived
        .semantics
        .routing
        .len()
        .checked_sub(appended_count)
        .ok_or(failure)?;
    if archived.openings[..opening_end]
        .iter()
        .any(|o| appended_id(&o.id))
        || archived.semantics.routing[..route_end]
            .iter()
            .any(|r| appended_id(&r.entity_id))
    {
        return Err(failure.into());
    }
    base.openings.truncate(opening_end);
    base.semantics.routing.truncate(route_end);
    let expected = recover(&base, allow_standalone);
    if expected.singles.len() + expected.appended.len() != saved.len()
        || expected.appended != archived.openings[opening_end..]
        || !expected
            .appended
            .iter()
            .zip(&archived.semantics.routing[route_end..])
            .all(|(o, r)| matching_route(r, o))
        || !expected.singles.iter().all(|(i, r, o)| {
            archived.openings[*i] == *o && matching_route(&archived.semantics.routing[*r], o)
        })
    {
        return Err(failure.into());
    }
    *page = Cow::Owned(base);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_6, PI};

    const LAYER: &str = "Interior wall";

    fn primitive(id: &str, shape: Shape) -> Primitive {
        Primitive {
            id: id.to_owned(),
            layer: Some(LAYER.to_owned()),
            stroke_width: None,
            layer_category_override: None,
            shape,
        }
    }

    fn line(id: &str, start: Point, end: Point) -> Primitive {
        primitive(id, Shape::Line { start, end })
    }

    fn leaf_ink(
        prefix: &str,
        hinge: Point,
        first: f64,
        sweep: f64,
        open_angle: f64,
    ) -> Vec<Primitive> {
        let arc = primitive(
            &format!("{prefix}:swing"),
            Shape::Arc {
                center: hinge,
                radius: 30.,
                start_angle: first,
                sweep,
            },
        );
        let d = Point::new(open_angle.cos(), open_angle.sin());
        let normal = Point::new(-d.y, d.x) * 1.5;
        let tip = hinge + d * 30.;
        let outline = [hinge, tip, tip + normal, hinge + normal];
        std::iter::once(arc)
            .chain((0..4).map(|i| {
                line(
                    &format!("{prefix}:leaf:{i}"),
                    outline[i],
                    outline[(i + 1) % 4],
                )
            }))
            .collect()
    }

    fn tag(id: &str, point: Point, value: &str) -> Primitive {
        primitive(
            id,
            Shape::Text {
                at: point,
                value: value.into(),
                height: 4.,
            },
        )
    }

    fn original() -> PageScan {
        let p = Point::new;
        let mut source = leaf_ink("left", p(30., 30.), -FRAC_PI_6, FRAC_PI_6, -FRAC_PI_6);
        source.extend(leaf_ink(
            "right",
            p(90., 30.),
            PI,
            FRAC_PI_6,
            PI + FRAC_PI_6,
        ));
        source.extend(leaf_ink(
            "single",
            p(160., 60.),
            -FRAC_PI_6,
            FRAC_PI_6,
            -FRAC_PI_6,
        ));
        source.extend([
            line("outer cap left", p(28.8, 30.), p(28.8, 35.)),
            line("outer cap right", p(91.2, 30.), p(91.2, 35.)),
            line("single cap left", p(158.8, 59.), p(158.8, 63.5)),
            line("single cap right", p(191.2, 59.), p(191.2, 63.5)),
            line("panel a", p(160.5, 60.8), p(189.5, 60.8)),
            line("panel b", p(160.5, 62.1), p(189.5, 62.1)),
            line("panel c", p(160.5, 60.8), p(160.5, 62.1)),
            line("panel d", p(189.5, 60.8), p(189.5, 62.1)),
            tag("double code", p(58., 36.), "ID"),
            tag("double dimensions", p(56., 40.), "15 x 22"),
            tag("single code", p(172., 67.), "ID"),
            tag("single dimensions", p(171., 71.), "12 x 21"),
        ]);
        let mut page = crate::pipeline::scan_document(
            Document {
                pages: vec![super::super::tests::page(vec![])],
                warnings: vec![],
            },
            &Options::default(),
            None,
            false,
        )
        .unwrap()
        .pages
        .remove(0);
        page.primitives = source;
        page.pdf_input = Some(
            serde_json::from_value(serde_json::json!({
                "route": "vector",
                "vectorPrimitiveCount": page.primitives.len(),
                "sourceImageIds": [],
                "imageCoverage": 0.,
                "renderWidth": 500,
                "renderHeight": 500,
                "threshold": 128,
                "rasterSourceIds": [],
                "bands": [],
            }))
            .unwrap(),
        );
        page.walls.push(Wall {
            id: "old host".into(),
            page: 1,
            start: p(145., 61.4),
            end: p(210., 61.4),
            thickness: 5.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["single cap left".into(), "single cap right".into()],
            requires_review: true,
        });
        let opening = Opening {
            id: "p1:opening:1".into(),
            page: 1,
            kind: OpeningKind::Window,
            operation: "Fixed".into(),
            host_wall_id: "old host".into(),
            host_wall_ids: vec!["old host".into()],
            start: p(189.5, 61.4),
            end: p(160.5, 61.4),
            hinge: None,
            swing_observations: vec![],
            source_ids: ["panel a", "panel b", "panel c", "panel d"]
                .map(str::to_owned)
                .to_vec(),
            evidence: OpeningEvidence::FiniteWindowAssembly,
            requires_review: true,
            physical_jambs: None,
        };
        page.semantics.routing.push(route(&opening));
        page.openings.push(opening);
        page
    }

    #[test]
    fn signed_short_hardware_retypes_and_measures_two_leaves_and_replays_exactly() {
        let base = original();
        let mut checked = base.clone();
        append(&mut checked).unwrap();
        let [door, pair] = checked.openings.as_slice() else {
            panic!("source hardware produced {:?}", checked.openings);
        };
        assert_eq!(door.kind, OpeningKind::Door);
        assert_eq!(door.id, base.openings[0].id);
        assert_eq!(door.swing_observations.len(), 1);
        assert_eq!(pair.swing_observations.len(), 2);
        assert!(pair.host_wall_ids.is_empty());
        assert!((pair.start.distance(pair.end) - 62.4).abs() < 1e-8);
        let mut replayed = Cow::Borrowed(&checked);
        assert!(rewind_recovery(&mut replayed, true).unwrap());
        assert_eq!(replayed.openings, base.openings);
        assert!(rewind_recovery(&mut Cow::Borrowed(&checked), false).is_err());

        let mut reversed = checked.clone();
        let leaf = &mut reversed.openings[1].swing_observations[0];
        std::mem::swap(&mut leaf.closed_tip, &mut leaf.open_tip);
        assert!(rewind_recovery(&mut Cow::Borrowed(&reversed), true).is_err());
        let mut resized = checked;
        resized.openings[1].end.x += 0.4;
        resized.semantics.routing[1] = route(&resized.openings[1]);
        assert!(rewind_recovery(&mut Cow::Borrowed(&resized), true).is_err());
    }

    #[test]
    fn unsigned_short_arcs_and_unsupported_painted_gaps_stay_in_review() {
        let mut page = original();
        page.primitives
            .retain(|src| src.id != "double code" && src.id != "single:leaf:3");
        append(&mut page).unwrap();
        assert_eq!(page.openings.len(), 1);
        assert_eq!(page.openings[0].kind, OpeningKind::Window);
    }

    #[test]
    fn distant_mixed_pdf_image_preserves_zero_insulation_door_evidence() {
        let p = Point::new;
        let mut source = original();
        assert!(source.material_tiles.is_empty());
        let pdf = source.pdf_input.as_mut().unwrap();
        pdf.route = PdfRoute::Mixed;
        pdf.source_image_ids.push("figure".into());
        source.primitives.push(primitive(
            "figure",
            Shape::Image {
                min: p(450., 450.),
                max: p(480., 480.),
            },
        ));
        let mut distant = source.clone();
        append(&mut distant).unwrap();
        assert_eq!(distant.openings.len(), 2);
        assert_eq!(distant.openings[0].kind, OpeningKind::Door);

        source.primitives.last_mut().unwrap().shape = Shape::Image {
            min: p(155., 40.),
            max: p(210., 67.),
        };
        let mut overlapping = source.clone();
        append(&mut overlapping).unwrap();
        assert_eq!(overlapping.openings.len(), 2);
        assert_eq!(overlapping.openings[0].kind, OpeningKind::Window);
        source.pdf_input.as_mut().unwrap().source_image_ids.clear();
        append(&mut source).unwrap();
        assert_eq!(source.openings.len(), 1);
    }

    fn painted_single() -> PageScan {
        let p = Point::new;
        let mut source = original();
        source.openings.clear();
        source.semantics.routing.clear();
        let stock = |id: &str, left, right| {
            primitive(
                id,
                Shape::Polyline {
                    points: vec![p(left, 59.5), p(right, 59.5), p(right, 63.), p(left, 63.)],
                    closed: true,
                    filled: true,
                },
            )
        };
        source.primitives.extend([
            line("rough left side", p(158.8, 59.), p(191.2, 59.)),
            line("rough right side", p(158.8, 63.5), p(191.2, 63.5)),
            stock("left jamb stock", 149., 158.8),
            stock("right jamb stock", 191.2, 200.),
        ]);
        for item in &mut source.primitives {
            item.id = format!("pdf:{}", item.id);
            if matches!(item.shape, Shape::Line { .. }) {
                item.stroke_width = Some(0.1);
            }
        }
        source.placement_paint_ids = Some(
            ["pdf:left jamb stock", "pdf:right jamb stock"]
                .map(str::to_owned)
                .to_vec(),
        );
        source
    }

    #[test]
    fn signed_return_needs_two_placed_jambs_and_replays_the_leaf() {
        use crate::placement::{WallDecision, WallReason, WallStatus};
        use std::f64::consts::FRAC_PI_2;
        let p = Point::new;
        let mut page = painted_single();
        page.primitives.retain(|p| !p.id.starts_with("pdf:single:"));
        let mut leaf = leaf_ink(
            "pdf:right-angle",
            p(160., 60.),
            -FRAC_PI_2,
            FRAC_PI_2,
            -FRAC_PI_2,
        );
        for v in &mut leaf {
            if matches!(v.shape, Shape::Line { .. }) {
                v.stroke_width = Some(0.1);
            }
        }
        page.primitives.extend(leaf);
        page.walls.clear();
        let mut ds = Vec::new();
        for (id, paint, a, b) in [
            ("interior-return:left", "pdf:left jamb stock", 149., 158.8),
            ("other", "pdf:right jamb stock", 200., 191.2),
        ] {
            page.walls.push(Wall {
                id: id.into(),
                page: 1,
                start: p(a, 61.25),
                end: p(b, 61.25),
                thickness: 3.5,
                body: BodyEvidence::FilledBody,
                curve: None,
                source_ids: vec![paint.into()],
                requires_review: true,
            });
            ds.push(WallDecision {
                wall_id: id.into(),
                status: WallStatus::Ready,
                reason: WallReason::SourceBoundedInteriorReturn,
                component_id: id.into(),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![],
                support_source_ids: vec![paint.into()],
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            });
        }
        page.placement_decisions = Some(ds);
        let mut found = page.clone();
        returns::append(&mut found);
        assert_eq!(found.openings.len(), 1);
        let o = &found.openings[0];
        assert_eq!(o.host_wall_ids, ["interior-return:left", "other"]);
        assert_eq!((o.start, o.end), (p(158.8, 61.25), p(191.2, 61.25)));
        assert!(returns::rewind(&mut Cow::Borrowed(&found), false).is_err());
        assert!(returns::rewind(&mut Cow::Borrowed(&page), true).is_err());
        returns::rewind(&mut Cow::Borrowed(&found), true).unwrap();
        found.openings[0].host_wall_ids.reverse();
        assert!(returns::rewind(&mut Cow::Borrowed(&found), true).is_err());
        for i in 0..4 {
            let mut negative = page.clone();
            match i {
                0 => negative.primitives.retain(|p| p.id != "pdf:single code"),
                1 => negative
                    .primitives
                    .retain(|p| p.id != "pdf:right-angle:leaf:3"),
                2 => negative.walls[0].end.x -= 0.05,
                _ => negative.placement_decisions.as_mut().unwrap()[1].status = WallStatus::Review,
            }
            returns::append(&mut negative);
            assert!(negative.openings.is_empty(), "case {i}");
        }
    }

    #[test]
    fn standalone_short_swing_uses_exact_rough_edges_and_both_painted_jambs() {
        let p = Point::new;
        let mut source = painted_single();
        let mut detected = source.clone();
        append_v51(&mut detected).unwrap();
        let [older_pair, standalone] = detected.openings.as_slice() else {
            panic!("unexpected openings: {:?}", detected.openings);
        };
        assert!(older_pair.id.starts_with(PAIR_PREFIX));
        assert!(standalone.id.starts_with(SINGLE_PREFIX));
        assert_eq!(standalone.start, p(158.8, 61.25));
        assert_eq!(standalone.end, p(191.2, 61.25));
        assert_eq!(standalone.swing_observations.len(), 1);
        assert!(standalone.host_wall_ids.is_empty());
        assert!(rewind_recovery(&mut Cow::Borrowed(&detected), true).is_err());
        let mut rewound = Cow::Borrowed(&detected);
        assert!(rewind_recovery_v51(&mut rewound).unwrap());
        assert_eq!(rewound.openings, source.openings);

        let mut altered = detected.clone();
        altered.openings[1].start.x += 0.2;
        altered.semantics.routing[1] = route(&altered.openings[1]);
        assert!(rewind_recovery_v51(&mut Cow::Borrowed(&altered)).is_err());

        source.placement_paint_ids.as_mut().unwrap().pop();
        append_v51(&mut source).unwrap();
        assert_eq!(source.openings.len(), 1);
        assert!(source.openings[0].id.starts_with(PAIR_PREFIX));
    }
}
