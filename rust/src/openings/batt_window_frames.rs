//! Recover a stepped exterior frame between two independently placed batt cores.
use super::exterior_frame::core;
use crate::{
    layers::named_exterior_wall,
    model::{Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape},
    placement::{WallReason, WallStatus, authored_scope, effective_wall, wall_layers},
    semantics::{RoutingItem, RoutingKind, Span},
    windows::rough_glazing::{rectangles_overlap, wall_outline},
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap},
};
pub(crate) mod exterior_recovery;
pub(crate) mod pocket;

const EVIDENCE: OpeningEvidence = OpeningEvidence::AuthoredExteriorBattWindow;
const MAX_WORK: usize = 8_000_000;

pub(crate) fn is_recovered(opening: &Opening) -> bool {
    opening.evidence == EVIDENCE
}

#[derive(Clone, Copy)]
struct Host<'a> {
    id: &'a str,
    layer: &'a str,
    ends: [Point; 2],
    width: f64,
}

struct Gap {
    start: Point,
    end: Point,
    axis: Point,
    length: f64,
    width: f64,
    eps: f64,
}

impl Gap {
    fn between(a: Host<'_>, b: Host<'_>) -> Option<Self> {
        let start = a.ends[1];
        let end = b.ends[0];
        let axis = (a.ends[1] - a.ends[0]).unit();
        let delta = end - start;
        let length = delta.dot(axis);
        let eps = 128. * f64::EPSILON * start.norm().max(end.norm()).max(1.) + 1e-9;
        (a.id != b.id
            && a.layer == b.layer
            && (a.width - b.width).abs() <= eps
            && (3. * a.width..=18. * a.width).contains(&length)
            && delta.cross(axis).abs() <= eps
            && (b.ends[1] - b.ends[0]).cross(axis).abs() <= eps
            && (b.ends[1] - b.ends[0]).dot(axis) > 0.)
            .then_some(Self {
                start,
                end,
                axis,
                length,
                width: a.width,
                eps,
            })
    }

    fn local(&self, point: Point) -> Point {
        let d = point - self.start;
        Point::new(d.dot(self.axis), self.axis.cross(d))
    }

    fn outline(&self, sides: [f64; 2]) -> [Point; 4] {
        let n = Point::new(-self.axis.y, self.axis.x);
        let [a, b] = sides.map(|y| n * y);
        [self.start + a, self.end + a, self.end + b, self.start + b]
    }

    fn equal(&self, a: f64, b: f64) -> bool {
        (a - b).abs() <= self.eps
    }
}

#[derive(Clone, Copy)]
struct Ink<'a> {
    id: &'a str,
    ends: [Point; 2],
    pen: f64,
}

#[derive(Clone, Copy)]
struct Line<'a> {
    id: &'a str,
    at: f64,
    extent: [f64; 2],
    pen: f64,
}

#[derive(Default)]
struct FrameInk<'a> {
    longitudinal: Vec<Line<'a>>,
    transverse: Vec<Line<'a>>,
}

fn charge(work: &mut usize, amount: usize) -> Option<()> {
    *work = work.checked_sub(amount)?;
    Some(())
}

fn path(id: &str) -> &str {
    id.split_once(":subpath:").map_or(id, |(path, _)| path)
}

fn window_sign(p: &Primitive) -> Option<Point> {
    let Shape::Text { value, at, .. } = &p.shape else {
        return None;
    };
    let value = value.trim().to_ascii_lowercase();
    let plain = matches!(value.as_str(), "v" | "vindu" | "window");
    let schedule_mark = value.split_once('-').is_some_and(|(prefix, serial)| {
        if !matches!(prefix, "v" | "vindu" | "window") || serial.len() > 10 {
            return false;
        }
        let number = serial.bytes().take_while(u8::is_ascii_digit).count();
        number > 0 && serial[number..].bytes().all(|c| c.is_ascii_alphabetic())
    });
    (plain || schedule_mark).then_some(*at)
}

fn local_ink<'a>(g: &Gap, source: &[Ink<'a>]) -> FrameInk<'a> {
    let mut result = FrameInk::default();
    for line in source {
        let [a, b] = line.ends.map(|p| g.local(p));
        let x = [a.x.min(b.x), a.x.max(b.x)];
        let y = [a.y.min(b.y), a.y.max(b.y)];
        if x[0] < -g.eps
            || x[1] > g.length + g.eps
            || y[0].abs().max(y[1].abs()) > 1.4 * g.width
            || !(0.003 * g.width..=0.07 * g.width).contains(&line.pen)
        {
            continue;
        }
        if g.equal(y[0], y[1]) && x[1] - x[0] > g.eps {
            result.longitudinal.push(Line {
                id: line.id,
                at: a.y,
                extent: x,
                pen: line.pen,
            });
        } else if g.equal(x[0], x[1]) && y[1] - y[0] > g.eps {
            result.transverse.push(Line {
                id: line.id,
                at: a.x,
                extent: y,
                pen: line.pen,
            });
        }
    }
    result
}

fn matching<'a>(
    g: &Gap,
    lines: &[Line<'a>],
    at: f64,
    mut extent: [f64; 2],
    pen: impl Fn(f64) -> bool,
) -> Option<Line<'a>> {
    extent.sort_unstable_by(f64::total_cmp);
    lines.iter().copied().find(|line| {
        pen(line.pen)
            && g.equal(line.at, at)
            && g.equal(line.extent[0], extent[0])
            && g.equal(line.extent[1], extent[1])
    })
}

fn unique_paths<'a>(ids: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen = BTreeSet::new();
    ids.into_iter().all(|id| seen.insert(path(id)))
}

fn pane<'a>(
    g: &Gap,
    ink: &FrameInk<'a>,
    sides: [f64; 2],
    work: &mut usize,
) -> Option<Option<[&'a str; 5]>> {
    let rows = ink
        .longitudinal
        .iter()
        .filter(|r| {
            r.at > sides[0] + g.eps
                && r.at < sides[1] - g.eps
                && r.at.abs() <= g.width * 0.52
                && r.extent[0] > g.eps
                && r.extent[1] < g.length - g.eps
                && r.extent[1] - r.extent[0] >= 0.64 * g.length
                && (r.extent[0] - (g.length - r.extent[1])).abs() <= 0.001 * g.width
        })
        .collect::<Vec<_>>();
    let around = ink.longitudinal.len().saturating_add(ink.transverse.len());
    charge(work, rows.len().saturating_pow(2).saturating_mul(around))?;
    let mut proof = None;
    for low in &rows {
        for high in &rows {
            let depth = high.at - low.at;
            if !(0.2 * g.width..=0.82 * g.width).contains(&depth)
                || !high
                    .extent
                    .iter()
                    .zip(low.extent)
                    .all(|(a, b)| g.equal(*a, b))
                || !g.equal(high.pen, low.pen)
            {
                continue;
            }
            let pen = |w| g.equal(w, low.pen);
            let caps = [low.at, high.at];
            let (Some(first), Some(last)) = (
                matching(g, &ink.transverse, low.extent[0], caps, pen),
                matching(g, &ink.transverse, low.extent[1], caps, pen),
            ) else {
                continue;
            };
            // The cap and opposing pane edges define the actual geometry.
            // CAD export can round only the intermediate stroke's station.
            let center = low.at.midpoint(high.at);
            let rounding = (0.01 * low.pen).min(1e-4 * g.width).max(g.eps);
            let mut middle = rows.iter().filter(|line| {
                (line.at - center).abs() <= rounding
                    && pen(line.pen)
                    && line
                        .extent
                        .iter()
                        .zip(low.extent)
                        .all(|(a, b)| g.equal(*a, b))
            });
            let Some(mid) = middle.next() else {
                continue;
            };
            if middle.any(|other| !g.equal(other.at, mid.at)) {
                return Some(None);
            }
            let ids = [low.id, mid.id, high.id, first.id, last.id];
            if !unique_paths(ids) {
                continue;
            }
            let bounds = [low.at, high.at, low.extent[0], low.extent[1]];
            if let Some((old, _)) = proof {
                if !bounds.into_iter().zip(old).all(|(a, b)| g.equal(a, b)) {
                    return Some(None);
                }
            } else {
                proof = Some((bounds, ids));
            }
        }
    }
    Some(proof.map(|(_, ids)| ids))
}

fn at_jamb<'a>(
    g: &Gap,
    ink: &FrameInk<'a>,
    rim: [Line<'a>; 2],
    end: usize,
    outer_sign: f64,
) -> Option<(f64, [&'a str; 5])> {
    let rough = [0., g.length][end];
    let face = 0.5 * g.width * outer_sign;
    let cap = ink.transverse.iter().find_map(|line| {
        let [outer, inner] = if outer_sign < 0. {
            line.extent
        } else {
            [line.extent[1], line.extent[0]]
        };
        (g.equal(line.at, rough)
            && g.equal(outer, face)
            && inner.abs() <= 0.22 * g.width
            && (inner - face).abs() >= 0.4 * g.width
            && line.pen > rim[0].pen + g.eps)
            .then_some((*line, inner))
    })?;
    let pen = |w| g.equal(w, cap.0.pen);
    let returns = |rail: Line<'a>, start: f64| {
        let step = rail.extent[end];
        let run = matching(g, &ink.longitudinal, rail.at, [rough, step], pen)?;
        let riser = matching(g, &ink.transverse, step, [start, rail.at], pen)?;
        Some((run.id, riser.id))
    };
    let outer = returns(rim[0], face)?;
    let inner = returns(rim[1], cap.1)?;
    Some((cap.1, [cap.0.id, outer.0, outer.1, inner.0, inner.1]))
}

fn frame<'a>(
    g: &Gap,
    ink: &FrameInk<'a>,
    label_offset: f64,
    work: &mut usize,
) -> Option<Option<([f64; 2], Vec<&'a str>)>> {
    let rims = ink
        .longitudinal
        .iter()
        .copied()
        .filter(|r| {
            (0.6 * g.width..=1.35 * g.width).contains(&r.at.abs())
                && r.extent[1] - r.extent[0] >= 0.7 * g.length
                && r.extent[0] > 0.015 * g.width
                && g.length - r.extent[1] > 0.015 * g.width
                && r.extent[0] <= 0.7 * g.width
                && g.length - r.extent[1] <= 0.7 * g.width
                && (r.extent[0] - (g.length - r.extent[1])).abs() <= 0.001 * g.width
        })
        .collect::<Vec<_>>();
    let sign = label_offset.signum();
    let around = ink.longitudinal.len().saturating_add(ink.transverse.len());
    charge(work, rims.len().saturating_pow(2).saturating_mul(around))?;
    let mut proof: Option<([f64; 2], Vec<&str>)> = None;
    for out in rims.iter().filter(|r| r.at.signum() == sign) {
        for inner in rims.iter().filter(|r| r.at.signum() != sign) {
            if !g.equal(out.pen, inner.pen) || label_offset.abs() <= out.at.abs() {
                continue;
            }
            let rim = [*out, *inner];
            let (Some((a, left)), Some((b, right))) =
                (at_jamb(g, ink, rim, 0, sign), at_jamb(g, ink, rim, 1, sign))
            else {
                continue;
            };
            if !g.equal(a, b) {
                continue;
            }
            let sides = [out.at.min(inner.at), out.at.max(inner.at)];
            let Some(pane) = pane(g, ink, sides, work)? else {
                continue;
            };
            let ids = [out.id, inner.id]
                .into_iter()
                .chain(left)
                .chain(right)
                .chain(pane)
                .collect::<Vec<_>>();
            if !unique_paths(ids.iter().copied()) {
                continue;
            }
            if proof
                .as_ref()
                .is_some_and(|(old, _)| !old.iter().zip(sides).all(|(a, b)| g.equal(*a, b)))
            {
                return Some(None);
            }
            proof.get_or_insert((sides, ids));
        }
    }
    Some(proof)
}

#[derive(Default)]
struct Sources<'a> {
    marks: Vec<(&'a str, Point)>,
    ink: Vec<Ink<'a>>,
    hosts: Vec<Host<'a>>,
}

fn hosts<'a>(page: &'a PageScan, by_layer: &mut BTreeMap<&'a str, Sources<'a>>) {
    let tiles = page
        .material_tiles
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect::<HashMap<_, _>>();
    for (wall, decision) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if decision.status != WallStatus::Ready
            || decision.reason != WallReason::SourceBoundedExteriorCore
            || wall.curve.is_some()
            || !wall.id.starts_with("finite-exterior-batt:")
        {
            continue;
        }
        let w = effective_wall(wall, Some(decision));
        let mut matches = decision
            .support_source_ids
            .iter()
            .filter_map(|id| tiles.get(id.as_str()))
            .filter_map(|tile| {
                let layer = tile.layer.as_deref()?;
                let measured = core(tile)?;
                let eps = 128. * f64::EPSILON * w.start.norm().max(w.end.norm()).max(1.) + 1e-9;
                ((measured.width - w.thickness).abs() <= eps
                    && measured.ends[0].distance(w.start) <= eps
                    && measured.ends[1].distance(w.end) <= eps)
                    .then_some((layer, measured))
            });
        let Some((layer, measured)) = matches.next() else {
            continue;
        };
        if matches.next().is_none()
            && let Some(sources) = by_layer.get_mut(layer)
        {
            sources.hosts.push(Host {
                id: &wall.id,
                layer,
                ends: measured.ends,
                width: measured.width,
            });
        }
    }
}

fn image_outline(min: Point, max: Point) -> [Point; 4] {
    [min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)]
}

pub(crate) fn block_geometry(page: &PageScan) -> Vec<[Point; 4]> {
    let walls = page
        .walls
        .iter()
        .map(|wall| (wall.id.as_str(), wall))
        .collect::<HashMap<_, _>>();
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .filter_map(|(w, d)| wall_outline(&effective_wall(w, Some(d))));
    let linings = wall_layers::layers(page)
        .filter_map(|l| wall_outline(&l.footprint(walls.get(l.owner_id)?)));
    let images = page.primitives.iter().filter_map(|p| match p.shape {
        Shape::Image { min, max } => Some(image_outline(min, max)),
        _ => None,
    });
    // A patterned wall body may remain under review. Its printed material
    // still prevents proving an open span between two more distant hosts.
    let patterned = page.material_tiles.iter().map(|tile| tile.outline);
    ready
        .chain(linings)
        .chain(wall_layers::contacts(page).into_iter().map(|c| c.outline))
        .chain(
            page.objects
                .iter()
                .filter_map(|o| o.footprint.as_ref().map(|p| p.polygon)),
        )
        .chain(
            page.withheld_walls
                .iter()
                .flatten()
                .filter_map(|w| w.furniture_outline),
        )
        .chain(images)
        .chain(patterned)
        .collect()
}

fn competing_opening(g: &Gap, sides: [f64; 2], opening: &Opening) -> bool {
    let crosses = |a, b, margin: f64| {
        let [a, b] = [a, b].map(|p| g.local(p));
        let axis_interval = |p: f64, q: f64, lo: f64, hi: f64| {
            if g.equal(p, q) {
                return (p >= lo && p <= hi).then_some([0., 1.]);
            }
            let s = (lo - p) / (q - p);
            let t = (hi - p) / (q - p);
            Some([s.min(t).max(0.), s.max(t).min(1.)])
        };
        axis_interval(a.x, b.x, g.eps - margin, g.length - g.eps + margin)
            .zip(axis_interval(
                a.y,
                b.y,
                sides[0] - margin,
                sides[1] + margin,
            ))
            .is_some_and(|(x, y)| x[0].max(y[0]) < x[1].min(y[1]))
    };
    crosses(opening.start, opening.end, 0.)
        || opening
            .swing_observations
            .iter()
            .any(|s| crosses(s.hinge, s.closed_tip, s.leaf_tolerance))
}

fn source_layers<'a>(
    page: &'a PageScan,
    work: &mut usize,
) -> Option<BTreeMap<&'a str, Sources<'a>>> {
    if !page
        .walls
        .iter()
        .any(|w| w.id.starts_with("finite-exterior-batt:"))
        || !authored_scope::supports_local(page)
    {
        return Some(BTreeMap::new());
    }
    charge(work, page.primitives.len().saturating_mul(3))?;
    let mut by_layer = BTreeMap::<&str, Sources<'_>>::new();
    for p in &page.primitives {
        if p.id.starts_with("pdf:")
            && let Some(layer) = named_exterior_wall(p)
            && let Some(at) = window_sign(p)
        {
            by_layer.entry(layer).or_default().marks.push((&p.id, at));
        }
    }
    hosts(page, &mut by_layer);
    by_layer.retain(|_, sources| sources.hosts.len() >= 2);
    if by_layer.is_empty() {
        return Some(by_layer);
    }
    for p in &page.primitives {
        if p.id.starts_with("pdf:")
            && !p.id.contains(":clip:")
            && let Some(layer) = named_exterior_wall(p)
            && let Some(sources) = by_layer.get_mut(layer)
            && let Some(pen) = p.stroke_width
            && let Shape::Line { start, end } = p.shape
        {
            sources.ink.push(Ink {
                id: &p.id,
                ends: [start, end],
                pen,
            });
        }
    }
    Some(by_layer)
}

fn proposals(page: &PageScan, include_returns: bool) -> Option<Vec<Opening>> {
    let mut work = MAX_WORK;
    let by_layer = source_layers(page, &mut work)?;
    if by_layer.is_empty() {
        return Some(vec![]);
    }
    let blocked = block_geometry(page);
    let corner_budget = work;
    let mut found = vec![];
    for s in by_layer.values() {
        charge(&mut work, s.hosts.len().saturating_pow(2))?;
        for &left in &s.hosts {
            for &right in &s.hosts {
                let Some(g) = Gap::between(left, right) else {
                    continue;
                };
                charge(&mut work, s.marks.len())?;
                let mut signs = s.marks.iter().filter_map(|&(id, p)| {
                    let p = g.local(p);
                    ((0.20 * g.length..=0.80 * g.length).contains(&p.x)
                        && (0.75 * g.width..=6. * g.width).contains(&p.y.abs()))
                    .then_some((id, p.y))
                });
                let Some((mark, offset)) = signs.next() else {
                    continue;
                };
                if signs.next().is_some() {
                    continue;
                }
                charge(&mut work, s.ink.len())?;
                let local = local_ink(&g, &s.ink);
                let Some((sides, sources)) = frame(&g, &local, offset, &mut work)? else {
                    continue;
                };
                let outline = g.outline(sides);
                charge(
                    &mut work,
                    blocked
                        .len()
                        .saturating_add(page.openings.len())
                        .saturating_add(page.window_panes.len()),
                )?;
                if blocked.iter().any(|&b| rectangles_overlap(outline, b))
                    || page
                        .opening_evidence()
                        .any(|o| competing_opening(&g, sides, o))
                {
                    continue;
                }
                let source_ids = sources
                    .into_iter()
                    .chain([mark])
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                found.push((
                    outline,
                    Opening {
                        id: String::new(),
                        page: page.page_number,
                        kind: OpeningKind::Window,
                        operation: "Unknown".into(),
                        host_wall_id: left.id.into(),
                        host_wall_ids: vec![left.id.into(), right.id.into()],
                        start: g.start,
                        end: g.end,
                        hinge: None,
                        swing_observations: vec![],
                        source_ids,
                        evidence: EVIDENCE,
                        requires_review: true,
                        physical_jambs: None,
                    },
                ));
            }
        }
    }
    charge(&mut work, found.len().saturating_pow(2))?;
    let mut openings = Vec::new();
    for (i, (outline, opening)) in found.iter().enumerate() {
        if !found
            .iter()
            .enumerate()
            .any(|(j, (other, _))| i != j && rectangles_overlap(*outline, *other))
        {
            openings.push(opening.clone());
        }
    }
    openings.sort_by(|a, b| {
        a.start
            .x
            .total_cmp(&b.start.x)
            .then(a.start.y.total_cmp(&b.start.y))
            .then(a.end.x.total_cmp(&b.end.x))
            .then(a.end.y.total_cmp(&b.end.y))
    });
    for (i, opening) in openings.iter_mut().enumerate() {
        opening.id = format!("p{}:batt-window:{}", page.page_number, i + 1);
    }
    // The two passes use the same indexed source layers and exact blockers.
    // Keep the optional corner work separately bounded so budget exhaustion
    // cannot withdraw a verified straight window.
    if include_returns
        && let Some(returns) =
            exterior_recovery::proposals(page, &by_layer, &blocked, &openings, corner_budget)
    {
        openings.extend(returns);
    }
    Some(openings)
}

pub(crate) fn append(page: &mut PageScan, include_returns: bool) -> Result<(), String> {
    let recovered = proposals(page, include_returns).unwrap_or_default();
    for o in &recovered {
        page.semantics.routing.push(RoutingItem {
            kind: RoutingKind::WindowCandidate,
            entity_id: o.id.clone(),
            source_ids: o.source_ids.clone(),
            span: Some(Span {
                start: o.start,
                end: o.end,
            }),
            curve: None,
            room_ids: vec![],
            usable_for_routing: false,
            requires_review: true,
        });
    }
    page.openings.extend(recovered);
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let first = page.openings.iter().position(is_recovered);
    let prefix = format!("p{}:batt-window:", page.page_number);
    let has_prefix = |id: &str| id.starts_with(&prefix);
    let Some(first) = first else {
        if page.openings.iter().any(|o| has_prefix(&o.id))
            || page
                .semantics
                .routing
                .iter()
                .any(|r| has_prefix(&r.entity_id))
        {
            return Err("exterior batt window route has no evidence".into());
        }
        return Ok(false);
    };
    if page.openings[..first].iter().any(|o| has_prefix(&o.id))
        || !page.openings[first..]
            .iter()
            .enumerate()
            .all(|(i, o)| is_recovered(o) && o.id == format!("{prefix}{}", i + 1))
    {
        return Err("invalid exterior batt window suffix".into());
    }
    let replay = page.to_mut();
    replay.openings.truncate(first);
    replay
        .semantics
        .routing
        .retain(|r| !has_prefix(&r.entity_id));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batt_window_needs_both_stepped_jambs_and_a_bounded_pane() {
        for angle in [0.0_f64, 1.24, -0.42] {
            let start = Point::new(100., 45.);
            let axis = Point::new(angle.cos(), angle.sin());
            let normal = Point::new(-axis.y, axis.x);
            let point = |x, y| start + axis * x + normal * y;
            let g = Gap::between(
                Host {
                    id: "a",
                    layer: "exterior",
                    ends: [point(-18., 0.), point(0., 0.)],
                    width: 8.,
                },
                Host {
                    id: "b",
                    layer: "exterior",
                    ends: [point(48., 0.), point(63., 0.)],
                    width: 8.,
                },
            )
            .expect("same course");
            let stroke = |id, [x, y]: [f64; 2], [a, b]: [f64; 2], pen| Ink {
                id,
                ends: [point(x, y), point(a, b)],
                pen,
            };
            let ink = [
                stroke("outer", [3., -8.], [45., -8.], 0.13),
                stroke("inner", [1., 8.], [47., 8.], 0.13),
                stroke("rough-a", [0., -4.], [0., 1.], 0.24),
                stroke("run-outer-a", [0., -8.], [3., -8.], 0.24),
                stroke("step-outer-a", [3., -8.], [3., -4.], 0.24),
                stroke("run-inner-a", [0., 8.], [1., 8.], 0.24),
                stroke("step-inner-a", [1., 1.], [1., 8.], 0.24),
                stroke("rough-b", [48., -4.], [48., 1.], 0.24),
                stroke("run-outer-b", [45., -8.], [48., -8.], 0.24),
                stroke("step-outer-b", [45., -8.], [45., -4.], 0.24),
                stroke("run-inner-b", [47., 8.], [48., 8.], 0.24),
                stroke("step-inner-b", [47., 1.], [47., 8.], 0.24),
                stroke("pane-low", [5., -4.], [43., -4.], 0.13),
                stroke("pane-center", [5., -1.5], [43., -1.5], 0.13),
                stroke("pane-high", [5., 1.], [43., 1.], 0.13),
                stroke("pane-a", [5., -4.], [5., 1.], 0.13),
                stroke("pane-b", [43., -4.], [43., 1.], 0.13),
            ];
            let measure = |ink: &[Ink<'_>]| {
                let mut work = MAX_WORK;
                frame(&g, &local_ink(&g, ink), -20., &mut work)
                    .unwrap()
                    .map(|(_, ids)| ids.len())
            };
            assert_eq!(measure(&ink), Some(ink.len()));
            let mut rounded = ink;
            rounded[13].ends = rounded[13].ends.map(|p| p + normal * 0.00005);
            assert_eq!(measure(&rounded), Some(ink.len()));
            rounded[13].ends = rounded[13].ends.map(|p| p + normal * 0.01);
            assert!(measure(&rounded).is_none());
            for i in [3, 11, 13, 16] {
                let mut incomplete = ink.to_vec();
                incomplete.remove(i);
                assert!(measure(&incomplete).is_none(), "missing {}", ink[i].id);
            }
        }
    }
}
