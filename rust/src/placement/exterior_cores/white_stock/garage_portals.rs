//! Confirm finite thresholds between two independently measured exterior stocks.
use super::is_white_stock;
use crate::{
    input::exterior_white_stock::Receipt,
    model::{
        ArcGeometry, BodyEvidence, Opening, OpeningEvidence, OpeningKind, PageScan, Point,
        Primitive, Shape, Wall,
    },
    placement::{
        WallStatus, effective_wall,
        exterior_piers::{corners, overlaps},
        masked_junction_stock::occupied,
        roundoff,
    },
    semantics::{DimensionEvidence, RoutingItem, RoutingKind, Span},
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
};

const PREFIX: &str = ":white-stock-overhead:";
const MAX_WORK: usize = 2_000_000;
type Sources<'a> = HashMap<&'a str, &'a Primitive>;

pub(crate) struct PortalProof {
    pub opening_id: String,
    pub start: Point,
    pub end: Point,
    pub half: f64,
    pub host_ids: [String; 2],
    pub source_ids: Vec<String>,
}

pub(crate) fn is_white_overhead(opening: &Opening) -> bool {
    opening.id.contains(PREFIX)
}

struct Stock<'a> {
    wall: &'a Wall,
    receipt: &'a Receipt,
    outward: f64,
    profile: [f64; 4],
}

fn source_layer(p: &Primitive, layer: &str) -> bool {
    crate::layers::named_exterior_wall(p) == Some(layer)
}

fn stocks<'a>(page: &'a PageScan, sources: &Sources<'a>) -> Vec<Stock<'a>> {
    page.walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter_map(|(wall, decision)| {
            if !is_white_stock(wall) || decision.status != WallStatus::Ready || wall.curve.is_some()
            {
                return None;
            }
            let receipt = only(page.exterior_white_stock.iter().filter(|r| {
                r.batt_corner.is_none()
                    && r.body() == Some(([wall.start, wall.end], wall.thickness))
                    && r.face_source_ids
                        .iter()
                        .all(|id| wall.source_ids.contains(id))
            }))?;
            let axis = (wall.end - wall.start).unit();
            let offsets = receipt.facing_source_ids.each_ref().map(|id| {
                let p = sources.get(id.as_str())?;
                if !source_layer(p, &receipt.layer) {
                    return None;
                }
                let Shape::Line { start, .. } = p.shape else {
                    return None;
                };
                Some(axis.cross(start - wall.start))
            });
            let [Some(a), Some(b), Some(c), Some(d)] = offsets else {
                return None;
            };
            Some(Stock {
                wall,
                receipt,
                outward: a.signum(),
                profile: [a, b, c, d].map(|x| x.abs() / wall.thickness),
            })
        })
        .collect()
}

fn only<T>(mut rows: impl Iterator<Item = T>) -> Option<T> {
    let first = rows.next()?;
    rows.next().is_none().then_some(first)
}

struct Gap<'a> {
    hosts: [&'a Stock<'a>; 2],
    start: Point,
    end: Point,
    axis: Point,
    length: f64,
    width: f64,
    eps: f64,
}

impl<'a> Gap<'a> {
    fn between(a: &'a Stock<'a>, b: &'a Stock<'a>) -> Option<Self> {
        let [lo, hi] = if (a.wall.start.x, a.wall.start.y) < (b.wall.start.x, b.wall.start.y) {
            [a, b]
        } else {
            [b, a]
        };
        let [start, end] = [lo.wall.end, hi.wall.start];
        let delta = end - start;
        let axis = (lo.wall.end - lo.wall.start).unit();
        let width = lo.wall.thickness;
        let eps = roundoff(lo.wall).max(roundoff(hi.wall));
        let length = delta.dot(axis);
        if !(2.5 * width..=80. * width).contains(&length)
            || a.receipt.layer != b.receipt.layer
            || (a.receipt.pen_width - b.receipt.pen_width).abs() > eps
            || (a.wall.thickness - b.wall.thickness).abs() > eps
            || a.outward != b.outward
            || a.profile
                .iter()
                .zip(b.profile)
                .any(|(x, y)| (x - y).abs() > 0.001)
            || axis.cross(delta).abs() > eps
            || axis.cross(hi.wall.end - hi.wall.start).abs() > eps
        {
            return None;
        }
        Some(Self {
            hosts: [lo, hi],
            start,
            end,
            axis,
            length,
            width,
            eps,
        })
    }

    fn local(&self, p: Point) -> Point {
        let d = p - self.start;
        Point::new(d.dot(self.axis), self.axis.cross(d) * self.hosts[0].outward)
    }

    fn close(&self, a: f64, b: f64) -> bool {
        (a - b).abs() <= self.eps
    }

    fn host_ids(&self) -> [String; 2] {
        self.hosts.map(|s| s.wall.id.clone())
    }

    fn area(&self) -> [Point; 4] {
        corners(self.start, self.end, self.width)
    }
}

#[derive(Clone, Copy)]
struct Ink<'a> {
    id: &'a str,
    lo: f64,
    hi: f64,
    station: f64,
    pen: f64,
}

fn local_ink<'a>(gap: &Gap<'_>, page: &'a PageScan) -> [Vec<Ink<'a>>; 2] {
    let mut ink = [vec![], vec![]];
    for p in &page.primitives {
        if !source_layer(p, &gap.hosts[0].receipt.layer)
            || !p.id.contains(":path:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let Some(pen) = p.stroke_width.filter(|w| w.is_finite() && *w > 0.) else {
            continue;
        };
        let [a, b] = [gap.local(start), gap.local(end)];
        if a.x.min(b.x) < -gap.eps
            || a.x.max(b.x) > gap.length + gap.eps
            || a.y.min(b.y) < -gap.width - gap.eps
            || a.y.max(b.y) > gap.width + gap.eps
        {
            continue;
        }
        if gap.close(a.y, b.y) && !gap.close(a.x, b.x) {
            ink[0].push(Ink {
                id: &p.id,
                lo: a.x.min(b.x),
                hi: a.x.max(b.x),
                station: a.y,
                pen,
            });
        } else if gap.close(a.x, b.x) && !gap.close(a.y, b.y) {
            ink[1].push(Ink {
                id: &p.id,
                lo: a.y.min(b.y),
                hi: a.y.max(b.y),
                station: a.x,
                pen,
            });
        }
    }
    ink
}

fn source_path(id: &str) -> &str {
    id.split_once(":subpath:").map_or(id, |(path, _)| path)
}

fn cap<'a>(
    gap: &Gap<'_>,
    lines: &[Ink<'a>],
    at: f64,
    signed: impl Fn(&str) -> bool,
) -> Option<[&'a str; 2]> {
    let half = gap.width * 0.5;
    let pen = gap.hosts[0].receipt.pen_width;
    let eligible = |line: &Ink<'a>| gap.close(line.station, at) && gap.close(line.pen, pen);
    for a in lines
        .iter()
        .filter(|l| eligible(l) && gap.close(l.lo, -half) && l.hi < half - gap.eps)
    {
        if let Some(b) = lines.iter().find(|l| {
            eligible(l)
                && gap.close(l.hi, half)
                && gap.close(l.lo, a.hi)
                && source_path(l.id) != source_path(a.id)
                && (signed(l.id) || signed(a.id))
        }) {
            return Some([a.id, b.id]);
        }
    }
    None
}

fn source_ids<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<String> {
    ids.collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn image_overlaps(page: &PageScan, shape: [Point; 4], eps: f64) -> bool {
    page.primitives.iter().any(|p| {
        let Shape::Image { min, max } = p.shape else {
            return false;
        };
        let r = [min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)];
        overlaps(shape, r, eps)
    })
}

fn former_host(page: &PageScan, gap: &Gap<'_>, opening: &Opening) -> Option<()> {
    let [id] = opening.host_wall_ids.as_slice() else {
        return None;
    };
    let host = page.walls.iter().find(|w| w.id == *id)?;
    if host.curve.is_some()
        || host.body != BodyEvidence::ParallelFaces
        || !(0.2 * gap.width..=0.9 * gap.width).contains(&host.thickness)
    {
        return None;
    }
    let [a, b, u, v] = [host.start, host.end, opening.start, opening.end].map(|p| gap.local(p));
    (gap.close(a.y, b.y)
        && gap.close(a.y - host.thickness * 0.5, gap.width * 0.5)
        && gap.close(u.y, a.y)
        && gap.close(v.y, a.y)
        && a.x.min(b.x) <= u.x.min(v.x) + gap.eps
        && a.x.max(b.x) >= u.x.max(v.x) - gap.eps)
        .then_some(())
}

fn pedestrian<'a>(
    page: &PageScan,
    sources: &Sources<'a>,
    gap: &Gap<'_>,
    opening: &Opening,
) -> Option<PortalProof> {
    if opening.kind != OpeningKind::Door
        || opening.evidence != OpeningEvidence::FiniteJambSwing
        || gap.length > 12. * gap.width
    {
        return None;
    }
    former_host(page, gap, opening)?;
    let [a, b] = [gap.local(opening.start).x, gap.local(opening.end).x];
    let insets = [a.min(b), gap.length - a.max(b)];
    if insets
        .iter()
        .any(|d| !(0.12 * gap.width..=0.75 * gap.width).contains(d))
        || (insets[0] - insets[1]).abs() > 0.025 * gap.width
    {
        return None;
    }
    let [swing] = opening.swing_observations.as_slice() else {
        return None;
    };
    let tol = swing.leaf_tolerance.min(0.08 * gap.width);
    if !tol.is_finite() || tol <= 0. {
        return None;
    }
    let signed = |id: &str| opening.source_ids.iter().any(|s| s == id);
    let layer = &gap.hosts[0].receipt.layer;
    let arc = sources.get(swing.arc_source_id.as_str())?;
    let Shape::Arc {
        center,
        radius,
        start_angle,
        sweep,
    } = arc.shape
    else {
        return None;
    };
    let g = ArcGeometry {
        center,
        radius,
        start_angle,
        sweep,
    };
    let [u, v] = [gap.local(swing.hinge), gap.local(swing.closed_tip)];
    let [h, c] = [u.x.min(v.x), u.x.max(v.x)];
    let half = gap.width * 0.5;
    let arc_points = [g.at(0.), g.at(1.)];
    if !source_layer(arc, layer)
        || !signed(&arc.id)
        || center.distance(swing.hinge) > tol
        || (radius - swing.hinge.distance(swing.closed_tip)).abs() > tol
        || (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() > 0.12
        || [swing.open_tip, swing.closed_tip]
            .iter()
            .any(|p| !arc_points.iter().any(|q| q.distance(*p) <= tol))
        || (u.y - half).abs() > tol
        || (v.y - half).abs() > tol
        || (h - a.min(b)).abs() > tol
        || (c - a.max(b)).abs() > tol
        || gap.local(swing.open_tip).y <= half + gap.width
    {
        return None;
    }
    let leaf = swing.open_leaf_source_ids.iter().find_map(|id| {
        let p = sources.get(id.as_str())?;
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        (source_layer(p, layer)
            && signed(id)
            && p.stroke_width.is_some()
            && ((start.distance(swing.hinge) <= tol && end.distance(swing.open_tip) <= tol)
                || (end.distance(swing.hinge) <= tol && start.distance(swing.open_tip) <= tol)))
            .then_some(p.id.as_str())
    })?;
    let swing_bounds = crate::semantics::bounds(&arc.shape)?;
    let [s, t] = [swing_bounds.min, swing_bounds.max];
    let box_ = [s, Point::new(t.x, s.y), t, Point::new(s.x, t.y)];
    if image_overlaps(page, box_, gap.eps) || image_overlaps(page, gap.area(), gap.eps) {
        return None;
    }
    let [_, lines] = local_ink(gap, page);
    let caps = cap(gap, &lines, 0., signed)?
        .into_iter()
        .chain(cap(gap, &lines, gap.length, signed)?);
    let source_ids = source_ids(
        caps.chain([arc.id.as_str(), leaf]).chain(
            gap.hosts
                .iter()
                .flat_map(|s| s.wall.source_ids.iter().map(String::as_str)),
        ),
    );
    Some(PortalProof {
        opening_id: opening.id.clone(),
        start: gap.start,
        end: gap.end,
        half,
        host_ids: gap.host_ids(),
        source_ids,
    })
}

fn gaps<'a>(stocks: &'a [Stock<'a>]) -> Vec<Gap<'a>> {
    stocks
        .iter()
        .enumerate()
        .flat_map(|(i, a)| {
            stocks[i + 1..]
                .iter()
                .filter_map(move |b| Gap::between(a, b))
        })
        .collect()
}

pub(crate) fn white_pedestrian_portals(page: &PageScan) -> Vec<PortalProof> {
    if page.exterior_white_stock.len() < 2 {
        return vec![];
    }
    let sources = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let stocks = stocks(page, &sources);
    let gaps = gaps(&stocks);
    if gaps
        .len()
        .saturating_mul(page.primitives.len())
        .saturating_mul(page.openings.len())
        > MAX_WORK
    {
        return vec![];
    }
    let proof = page
        .openings
        .iter()
        .filter_map(|o| only(gaps.iter().filter_map(|g| pedestrian(page, &sources, g, o))))
        .collect::<Vec<_>>();
    let mut used = HashMap::new();
    for p in &proof {
        for id in &p.host_ids {
            *used.entry(id.clone()).or_insert(0) += 1;
        }
    }
    proof
        .into_iter()
        .filter(|p| p.host_ids.iter().all(|id| used[id] == 1))
        .collect()
}

fn door_tag(value: &str) -> bool {
    let upper = value.trim().to_ascii_uppercase();
    ["ID", "GD", "YD", "DOOR"].iter().any(|head| {
        upper.strip_prefix(head).is_some_and(|tail| {
            tail.chars()
                .all(|c| c.is_ascii_digit() || c == '-' || c == ' ')
        })
    })
}

fn signed_size(value: &str) -> Option<[f64; 2]> {
    let lower = value.trim().to_lowercase();
    let value = lower.strip_prefix("bxh:")?.trim();
    let (w, h) = value.split_once(['x', '×'])?;
    let dims = [w, h].map(|v| v.trim().replace(',', ".").parse::<f64>().ok());
    let [Some(w), Some(h)] = dims else {
        return None;
    };
    (w.is_finite() && h.is_finite() && h > 0. && w >= 1.6 * h).then_some([w, h])
}

fn panel<'a>(gap: &Gap<'_>, [rails, jambs]: &[Vec<Ink<'a>>; 2]) -> Option<[&'a str; 4]> {
    let half = gap.width * 0.5;
    let full = gap.hosts[0].receipt.pen_width;
    only(
        rails
            .iter()
            .filter(|r| {
                gap.close(r.station, half)
                    && (0.15 * gap.width..=0.65 * gap.width).contains(&r.lo)
                    && gap.close(r.lo, gap.length - r.hi)
                    && (0.2 * full..=0.85 * full).contains(&r.pen)
            })
            .flat_map(|a| {
                rails.iter().filter_map(move |b| {
                    let depth = a.station - b.station;
                    if !(0.12 * gap.width..=0.45 * gap.width).contains(&depth)
                        || !gap.close(a.lo, b.lo)
                        || !gap.close(a.hi, b.hi)
                        || !gap.close(a.pen, b.pen)
                    {
                        return None;
                    }
                    let find = |x| {
                        only(jambs.iter().filter(|j| {
                            gap.close(j.station, x)
                                && gap.close(j.lo, b.station)
                                && gap.close(j.hi, a.station)
                                && gap.close(j.pen, a.pen)
                        }))
                    };
                    let witnesses = [a.id, b.id, find(a.lo)?.id, find(a.hi)?.id];
                    (witnesses
                        .iter()
                        .map(|id| source_path(id))
                        .collect::<BTreeSet<_>>()
                        .len()
                        == 4)
                        .then_some(witnesses)
                })
            }),
    )
}

fn dimensions<'a>(
    page: &'a PageScan,
    sources: &Sources<'a>,
    gap: &Gap<'_>,
    nominal: [f64; 2],
) -> Option<(Vec<&'a str>, f64)> {
    only(page.semantics.dimensions.iter().filter_map(|d| {
        if d.evidence != DimensionEvidence::TwoFiniteWitnesses
            || !d.measured_mm.is_finite()
            || !(2400. ..=12_000.).contains(&d.measured_mm)
        {
            return None;
        }
        let scale = [1., 10., 100., 1000.]
            .into_iter()
            .find(|&s| (s * nominal[0] - d.measured_mm).abs() <= d.measured_mm * 0.005)?;
        if !(1600. ..=4800.).contains(&(scale * nominal[1])) {
            return None;
        }
        let line = sources.get(d.line_source.as_deref()?)?;
        let Shape::Line { start, end } = line.shape else {
            return None;
        };
        let [a, b] = [gap.local(start), gap.local(end)];
        if !gap.close(a.x.min(b.x), 0.)
            || !gap.close(a.x.max(b.x), gap.length)
            || !gap.close(a.y, b.y)
            || !(2. * gap.width..=8. * gap.width).contains(&a.y)
            || line.stroke_width.is_none()
            || crate::layers::named_exterior_wall(line).is_some()
        {
            return None;
        }
        let line_y = a.y;
        let witness = |id: &str, x| {
            let p = sources.get(id)?;
            let Shape::Line { start, end } = p.shape else {
                return None;
            };
            let [a, b] = [gap.local(start), gap.local(end)];
            (p.layer == line.layer
                && p.stroke_width.is_some()
                && gap.close(a.x, x)
                && gap.close(b.x, x)
                && a.y.min(b.y) < line_y
                && a.y.max(b.y) > line_y)
                .then_some(p.id.as_str())
        };
        let x0 = if gap.local(d.line.as_ref()?.start).x < gap.length * 0.5 {
            0.
        } else {
            gap.length
        };
        let witnesses = [
            witness(d.start_witness.as_deref()?, x0)?,
            witness(d.end_witness.as_deref()?, gap.length - x0)?,
        ];
        let mut ids = vec![line.id.as_str(), witnesses[0], witnesses[1]];
        if d.text_sources.is_empty() {
            return None;
        }
        let mut original_text = Vec::new();
        for id in &d.text_sources {
            let p = sources.get(id.as_str())?;
            let Shape::Text { at, ref value, .. } = p.shape else {
                return None;
            };
            let p_at = gap.local(at);
            if p.layer != line.layer
                || !(gap.length * 0.35..=gap.length * 0.65).contains(&p_at.x)
                || (p_at.y - a.y).abs() > gap.width
            {
                return None;
            }
            ids.push(p.id.as_str());
            original_text.push(value.as_str());
        }
        let source_text = original_text.join(" ");
        let (unit, mm) =
            crate::semantics::measurement(&source_text, true, page.units_to_millimeters)?;
        if source_text != d.text || unit != d.unit || (mm - d.measured_mm).abs() > mm * 1e-10 {
            return None;
        }
        Some((ids, a.y))
    }))
}

fn overhead<'a>(
    page: &'a PageScan,
    sources: &Sources<'a>,
    gap: &Gap<'_>,
    blockers: &[[Point; 4]],
) -> Option<Vec<String>> {
    if gap.length < 12. * gap.width || blockers.iter().any(|&r| overlaps(gap.area(), r, gap.eps)) {
        return None;
    }
    let labels = page
        .primitives
        .iter()
        .filter_map(|p| {
            if !source_layer(p, &gap.hosts[0].receipt.layer) {
                return None;
            }
            let Shape::Text { at, ref value, .. } = p.shape else {
                return None;
            };
            let a = gap.local(at);
            ((0.35 * gap.length..=0.65 * gap.length).contains(&a.x)
                && (gap.width..=5. * gap.width).contains(&a.y))
            .then_some((p, a, value))
        })
        .collect::<Vec<_>>();
    let (tag, a, _) = *only(labels.iter().filter(|(_, _, s)| door_tag(s)))?;
    let (size, b, nominal) = only(labels.into_iter().filter_map(|(p, b, s)| {
        let nominal = signed_size(s)?;
        ((a.x - b.x).abs() <= 2. * gap.width
            && (0.25 * gap.width..=1.5 * gap.width).contains(&(b.y - a.y)))
        .then_some((p, b, nominal))
    }))?;
    let (sign, dim_at) = dimensions(page, sources, gap, nominal)?;
    if dim_at <= b.y + gap.eps {
        return None;
    }
    let n = Point::new(-gap.axis.y, gap.axis.x) * gap.hosts[0].outward;
    let authoring = [
        gap.start - n * gap.width * 0.5,
        gap.end - n * gap.width * 0.5,
        gap.end + n * (dim_at + gap.width),
        gap.start + n * (dim_at + gap.width),
    ];
    if image_overlaps(page, authoring, gap.eps) {
        return None;
    }
    let ink = local_ink(gap, page);
    let [_rails, jambs] = &ink;
    let witnesses =
        cap(gap, jambs, 0., |_| true)?
            .into_iter()
            .chain(cap(gap, jambs, gap.length, |_| true)?);
    let panel = panel(gap, &ink)?;
    Some(source_ids(
        witnesses
            .chain(panel)
            .chain(sign)
            .chain([tag.id.as_str(), size.id.as_str()])
            .chain(gap.hosts.iter().map(|s| s.receipt.paint_source_id.as_str())),
    ))
}

pub(crate) fn append_white_overhead(page: &mut PageScan) -> Result<(), String> {
    if page.exterior_white_stock.len() < 2 {
        return Ok(());
    }
    let sources = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let stocks = stocks(page, &sources);
    let gaps = gaps(&stocks);
    if gaps.len().saturating_mul(page.primitives.len()) > MAX_WORK {
        return Ok(());
    }
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let blockers = occupied(page, &ready)
        .into_iter()
        .map(|o| o.outline)
        .collect::<Vec<_>>();
    let props = gaps
        .iter()
        .filter_map(|g| Some((g, overhead(page, &sources, g, &blockers)?)))
        .collect::<Vec<_>>();
    let mut openings = vec![];
    for (g, sources) in &props {
        if props.iter().any(|(k, _)| {
            !std::ptr::eq(*g, *k)
                && (overlaps(g.area(), k.area(), g.eps.max(k.eps))
                    || g.hosts
                        .iter()
                        .any(|a| k.hosts.iter().any(|b| a.wall.id == b.wall.id)))
        }) {
            continue;
        }
        let hosts = g.host_ids();
        openings.push(Opening {
            id: format!("p{}{PREFIX}{}", page.page_number, openings.len() + 1),
            page: page.page_number,
            kind: OpeningKind::Door,
            operation: "Overhead".into(),
            host_wall_id: hosts[0].clone(),
            host_wall_ids: hosts.into(),
            start: g.start,
            end: g.end,
            hinge: None,
            swing_observations: vec![],
            source_ids: sources.clone(),
            evidence: OpeningEvidence::AuthoredExteriorOverheadFrame,
            requires_review: true,
            physical_jambs: None,
        });
    }
    for o in openings {
        page.semantics.routing.push(RoutingItem {
            kind: RoutingKind::DoorPassageCandidate,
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
        page.openings.push(o);
    }
    Ok(())
}

pub(crate) fn rewind_white_overhead(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let Some(first) = page.openings.iter().position(is_white_overhead) else {
        if page
            .semantics
            .routing
            .iter()
            .any(|r| r.entity_id.contains(PREFIX))
        {
            return Err("white stock overhead route has no opening".into());
        }
        return Ok(false);
    };
    if !page.openings[first..].iter().enumerate().all(|(i, o)| {
        o.id == format!("p{}{PREFIX}{}", page.page_number, i + 1)
            && o.kind == OpeningKind::Door
            && o.evidence == OpeningEvidence::AuthoredExteriorOverheadFrame
    }) {
        return Err("invalid white stock overhead placement suffix".into());
    }
    let base = page.to_mut();
    base.openings.truncate(first);
    base.semantics
        .routing
        .retain(|r| !r.entity_id.contains(PREFIX));
    Ok(true)
}
