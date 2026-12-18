//! Source-only pocket-door witness. The PDF tracker must certify the rough white cut separately.
use crate::{
    input::pocket_stock::{self, RoughCut},
    model::{Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape},
    placement::{WallStatus, effective_wall, wall_layers},
    semantics::{RoutingItem, RoutingKind, Span},
};
use std::{
    borrow::Cow,
    cell::OnceCell,
    collections::{BTreeSet, HashMap, HashSet},
};

pub(crate) mod short_chase;

const MAX_CUTS: usize = 128;
const MAX_LOCAL_LINES: usize = 128;
const MAX_WORK: usize = 4_000_000;
const PREFIX: &str = "pocket-sliding:";
const MASKED_PREFIX: &str = "pocket-sliding:masked:";

pub(crate) fn review_only(o: &Opening) -> bool {
    is_sliding(o) && o.id.starts_with(MASKED_PREFIX)
}

#[derive(Clone, Debug, PartialEq)]
struct Witness {
    masked: bool,
    cut_index: usize,
    stop: Point,
    mouth: Point,
    source_ids: Vec<String>,
}

#[derive(Clone, Copy)]
struct Frame {
    origin: Point,
    along: Point,
    width: f64,
    eps: f64,
}

type Projected = [[f64; 2]; 2];

fn bound(values: impl Iterator<Item = f64>) -> [f64; 2] {
    values.fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], x| {
        [lo.min(x), hi.max(x)]
    })
}

impl Frame {
    fn of([a, b, c, d]: [Point; 4]) -> Option<Self> {
        let width = a.distance(d);
        let axis = (b - a).unit();
        let origin = (b + c) * 0.5;
        (width > 1e-4 && width.is_finite() && origin.finite() && axis.norm() > 0.99).then_some(
            Self {
                origin,
                along: axis,
                width,
                eps: (width * 2e-5).max(1e-7),
            },
        )
    }

    fn local(self, p: Point) -> Point {
        let q = p - self.origin;
        Point::new(q.dot(self.along), self.along.cross(q))
    }

    fn world(self, u: f64, v: f64) -> Point {
        self.origin + self.along * u + Point::new(-self.along.y, self.along.x) * v
    }

    fn eq(self, a: f64, b: f64) -> bool {
        (a - b).abs() <= self.eps
    }

    fn pair(self, a: [f64; 2], b: [f64; 2]) -> bool {
        a.into_iter().zip(b).all(|(a, b)| self.eq(a, b))
    }

    fn rect(self, outline: [Point; 4]) -> Option<Projected> {
        let outline = outline.map(|q| self.local(q));
        let along = bound(outline.iter().map(|p| p.x));
        let across = bound(outline.iter().map(|p| p.y));
        let [a, b] = along;
        let [c, d] = across;
        (b - a > self.eps
            && d - c > self.eps
            && [a, b].into_iter().all(|x| {
                [c, d]
                    .into_iter()
                    .all(|y| outline.iter().any(|q| self.eq(q.x, x) && self.eq(q.y, y)))
            }))
        .then_some([along, across])
    }

    fn line(self, p: &Primitive) -> Option<Projected> {
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let [a, b] = [start, end].map(|q| self.local(q));
        (self.eq(a.x, b.x) || self.eq(a.y, b.y))
            .then_some([bound([a.x, b.x].into_iter()), bound([a.y, b.y].into_iter())])
    }
}

#[derive(Clone, Copy)]
struct Ink<'a> {
    id: &'a str,
    order: u64,
    bounds: Projected,
    width: f64,
}

fn draw_order(id: &str, page: u32) -> Option<u64> {
    let (head, sub) = id.split_once(":subpath:")?;
    let (prefix, n) = head.split_once(":path:")?;
    let number = n.parse::<u64>().ok()?;
    let p = prefix.strip_prefix("pdf:p")?.parse::<u32>().ok()?;
    (p == page && sub == "1" && number > 0 && id == format!("pdf:p{page}:path:{number}:subpath:1"))
        .then_some(number)
}

fn edge<'a>(f: Frame, ink: &[Ink<'a>], dims: Projected) -> Option<&'a str> {
    ink.iter()
        .filter(|q| f.pair(q.bounds[0], dims[0]) && f.pair(q.bounds[1], dims[1]))
        .min_by_key(|q| q.order)
        .map(|q| q.id)
}

fn frame_edges<'a>(f: Frame, ink: &[Ink<'a>], [[a, b], [c, d]]: Projected) -> Option<[&'a str; 4]> {
    if b - a <= f.eps || d - c <= f.eps {
        return None;
    }
    Some([
        edge(f, ink, [[a, b], [c, c]])?,
        edge(f, ink, [[a, b], [d, d]])?,
        edge(f, ink, [[a, a], [c, d]])?,
        edge(f, ink, [[b, b], [c, d]])?,
    ])
}

#[derive(Clone, Copy)]
struct Planes {
    rough: [f64; 2],
    outside: [f64; 2],
    cassette: [f64; 2],
    lip: f64,
}

fn receiver_boxes(planes: Planes, stop_lead: f64, leaf: [f64; 2]) -> [Projected; 3] {
    let Planes {
        rough: [mouth, _],
        outside: [l, h],
        cassette: [cl, ch],
        lip,
    } = planes;
    [
        [[leaf[1], stop_lead], [l, h]],
        [[mouth + lip, leaf[0]], [l, cl]],
        [[mouth + lip, leaf[0]], [ch, h]],
    ]
}

fn hardware<'a>(
    f: Frame,
    ink: &[Ink<'a>],
    planes: Planes,
    work: &mut usize,
) -> Option<Vec<&'a str>> {
    let Planes {
        rough: [mouth, stop],
        outside: [l, h],
        cassette: [cl, ch],
        lip,
    } = planes;
    let [a, b] = [-0.5 * f.width, 0.5 * f.width];
    // Both stop-side rails independently locate this plane. Its drawn lead can
    // differ by native quantization from the exact width of the cassette lip.
    let stop_lead = ink
        .iter()
        .filter(|q| {
            let [[s, t], side] = q.bounds;
            f.eq(t, stop)
                && f.pair(side, [l, l])
                && s < stop
                && (stop - s - lip).abs() <= 0.002 * f.width
        })
        .map(|q| q.bounds[0][0])
        .min_by(f64::total_cmp)?;
    let mut required = vec![
        edge(f, ink, [[stop, stop], [a, b]])?,
        edge(f, ink, [[mouth, mouth], [a, cl]])?,
        edge(f, ink, [[mouth, mouth], [ch, b]])?,
        edge(f, ink, [[mouth, mouth + lip], [l, l]])?,
        edge(f, ink, [[mouth, mouth + lip], [h, h]])?,
        edge(f, ink, [[mouth, mouth + lip], [cl, cl]])?,
        edge(f, ink, [[mouth, mouth + lip], [ch, ch]])?,
        edge(f, ink, [[stop_lead, stop], [l, l]])?,
        edge(f, ink, [[stop_lead, stop], [h, h]])?,
    ];
    let before = |q: &&Ink<'_>| {
        let [[s, t], [x, y]] = q.bounds;
        t - s >= 0.78 * (stop - mouth) && s > mouth + lip && t < stop_lead && f.eq(x, y)
    };
    let sides = ink
        .iter()
        .filter(before)
        .filter(|q| q.bounds[1][0] > cl + f.eps && q.bounds[1][0] < ch - f.eps)
        .collect::<Vec<_>>();
    *work = work.checked_sub(sides.len().saturating_pow(2).saturating_mul(20 * ink.len()))?;
    let mut proof: Option<Vec<&str>> = None;
    for low in sides.iter().copied().filter(|q| q.bounds[1][0] < 0.) {
        for high in sides.iter().copied().filter(|q| q.bounds[1][0] > 0.) {
            let [s, t] = low.bounds[0];
            let [x, y] = [low.bounds[1][0], high.bounds[1][0]];
            let cassette_width = ch - cl;
            if !f.pair([s, t], high.bounds[0])
                || !f.eq(low.width, high.width)
                || !(0.50 * cassette_width..=0.93 * cassette_width).contains(&(y - x))
                || (x + y).abs() > 0.035 * f.width
                || (s - mouth - (stop - t)).abs() > 0.015 * f.width
            {
                continue;
            }
            let near_stop = stop_lead - t;
            let near_mouth = s - mouth - lip;
            if (near_stop - (y - x)).abs() > 0.03 * f.width
                || (near_mouth - (y - x)).abs() > 0.03 * f.width
            {
                continue;
            }
            let Some(leaf) = frame_edges(f, ink, [[s, t], [x, y]]) else {
                continue;
            };
            let Some(boxes) = receiver_boxes(planes, stop_lead, [s, t])
                .map(|b| frame_edges(f, ink, b))
                .into_iter()
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let ids = leaf
                .into_iter()
                .chain(boxes.into_iter().flatten())
                .collect::<Vec<_>>();
            if ids.iter().copied().collect::<BTreeSet<_>>().len() != ids.len() {
                continue;
            }
            match &proof {
                Some(old) if *old != ids => return None,
                Some(_) => {}
                None => proof = Some(ids),
            }
        }
    }
    required.extend(proof?);
    let unique: BTreeSet<_> = required.iter().copied().collect();
    (unique.len() == required.len()).then_some(unique.into_iter().collect())
}

fn candidate<'a>(
    page: &'a PageScan,
    cut_index: usize,
    cut: &RoughCut,
    pocket: &pocket_stock::Receipt,
    by_id: &HashMap<&str, &Primitive>,
    signs: &OnceCell<super::short_swing::Signs<'a>>,
    work: &mut usize,
) -> Option<Witness> {
    let page_no = page.page_number;
    let stock_order = draw_order(&pocket.paint_source_id, page_no)?;
    let white_order = draw_order(&cut.white_source_id, page_no)?;
    let cassette_order = draw_order(&pocket.pocket_source_id, page_no)?;
    if white_order <= stock_order
        || white_order >= cassette_order
        || by_id.contains_key(cut.white_source_id.as_str())
    {
        return None;
    }
    let stock = by_id.get(pocket.paint_source_id.as_str())?;
    let layer = stock.layer.as_deref()?;
    let Shape::Polyline {
        points,
        filled: true,
        closed: true,
    } = &stock.shape
    else {
        return None;
    };
    let f = Frame::of(pocket.outline)?;
    let [rough, outside] = f.rect(cut.outline)?;
    let [[chase_start, chase_end], cassette] = f.rect(pocket.pocket_outline)?;
    let [mouth, stop] = rough;
    let [core_lo, core_hi] = bound(points.iter().map(|p| f.local(*p).y));
    let stock_mouth = bound(points.iter().map(|p| f.local(*p).x))[1];
    let lip = chase_end - mouth;
    let width = f.width;
    if !f.eq(stock_mouth, mouth)
        || !f.eq(chase_start, 0.)
        || !f.eq(core_lo, -0.5 * width)
        || !f.eq(core_hi, 0.5 * width)
        || !(3. * width..=22. * width).contains(&(stop - mouth))
        || !(0.04 * width..=0.35 * width).contains(&lip)
        || !(0.25 * width..=0.75 * width).contains(&(cassette[1] - cassette[0]))
        || outside[0] >= core_lo
        || outside[1] <= core_hi
    {
        return None;
    }
    let faces = pocket
        .face_source_ids
        .iter()
        .map(|id| {
            let p = by_id.get(id.as_str())?;
            let [_, depth] = f.line(p)?;
            f.eq(depth[0], depth[1]).then_some(depth[0])
        })
        .collect::<Option<Vec<_>>>()?;
    if faces.len() != 2 || !f.pair(bound(faces.into_iter()), outside) {
        return None;
    }
    *work = work.checked_sub(page.primitives.len())?;
    let lines = page
        .primitives
        .iter()
        .filter(|p| p.layer.as_deref() == Some(layer))
        .filter_map(|p| {
            // Zero is an internal sentinel for a masked path. Such a path
            // never participates in the ordinary visible hardware proof.
            let w = p.stroke_width.unwrap_or(0.);
            let order = draw_order(&p.id, page_no)?;
            let bounds = f.line(p)?;
            let [[a, b], [c, d]] = bounds;
            (order > cassette_order
                && w.is_finite()
                && ((0.005 * width..=0.25 * width).contains(&w)
                    || (p.stroke_width.is_none() && pocket.visible_rails))
                && a >= mouth - f.eps
                && b <= stop + f.eps
                && c >= outside[0] - f.eps
                && d <= outside[1] + f.eps)
                .then_some(Ink {
                    id: &p.id,
                    order,
                    bounds,
                    width: w,
                })
        })
        .take(MAX_LOCAL_LINES + 1)
        .collect::<Vec<_>>();
    if lines.len() > MAX_LOCAL_LINES {
        return None;
    }
    let ink: Vec<_> = lines.iter().copied().filter(|i| i.width > 0.).collect();
    *work = work.checked_sub(25 * ink.len())?;
    let planes = Planes {
        rough,
        outside,
        cassette,
        lip,
    };
    let mid = (cassette[0] + cassette[1]) * 0.5;
    let (hardware, masked) = if let Some(ids) = hardware(f, &ink, planes, work) {
        (ids, false)
    } else {
        // A label can cover the stop and part of the leaf. The complete
        // authored hardware, paired visible receivers, two native rails and
        // a unique door tag plus dimensions can support review only.
        if !pocket.visible_rails || lines.len() == ink.len() {
            return None;
        }
        *work = work.checked_sub(25 * lines.len())?;
        let mut ids = masked_hardware(f, &lines, planes, work)?;
        let sign = signs
            .get_or_init(|| super::short_swing::Signs::new(page.primitives.iter()))
            .at(stock, f.world(stop, mid), f.world(mouth, mid))?;
        ids.extend(sign);
        (ids, true)
    };
    let source_ids = std::iter::once(pocket.paint_source_id.as_str())
        .chain(pocket.face_source_ids.iter().map(String::as_str))
        .chain(hardware)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect();
    Some(Witness {
        masked,
        cut_index,
        stop: f.world(stop, mid),
        mouth: f.world(mouth, mid),
        source_ids,
    })
}

fn masked_hardware<'a>(
    f: Frame,
    lines: &[Ink<'a>],
    planes: Planes,
    work: &mut usize,
) -> Option<Vec<&'a str>> {
    let ids = hardware(f, lines, planes, work)?;
    let [mouth, stop] = planes.rough;
    let mut hidden_stop = false;
    for id in &ids {
        let line = lines.iter().find(|p| p.id == *id)?;
        if line.width == 0. {
            // Reject any masked cassette-side lead or receiver. Only the
            // linework reaching the far end may be obscured.
            if line.bounds[0][1] < stop - (stop - mouth) * 0.15 {
                return None;
            }
            hidden_stop |= f.pair(line.bounds[0], [stop, stop]);
        }
    }
    hidden_stop.then_some(ids)
}

/// Only evidence. A later placement stage must resolve competing aperture rows and host readiness.
/// The continuation and aperture proofs both need the same verified stock.
/// Bind it to the exact borrowed page so it cannot survive edits or replay.
pub(crate) struct PageProof<'a> {
    page: &'a PageScan,
    stock: OnceCell<Option<Vec<[Point; 4]>>>,
}

impl<'a> PageProof<'a> {
    pub(crate) fn new(page: &'a PageScan) -> Self {
        Self {
            page,
            stock: OnceCell::new(),
        }
    }

    pub(crate) fn bodies(&self) -> Option<&[[Point; 4]]> {
        self.stock
            .get_or_init(|| pocket_stock::verified(self.page))
            .as_deref()
    }

    pub(crate) fn protected_cuts(&self) -> Result<Vec<[Point; 4]>, String> {
        Ok(recover(self)?
            .cuts
            .into_iter()
            .map(|cut| cut.outline)
            .collect())
    }
}

fn prove(proof: &PageProof<'_>) -> Result<Vec<Witness>, String> {
    let page = proof.page;
    let cuts = &page.pocket_door_cuts;
    if cuts.is_empty() {
        return Ok(vec![]);
    }
    if cuts.len() > MAX_CUTS || proof.bodies().is_none() {
        return Err("invalid pocket sliding door source evidence".into());
    }
    let mut seen_stocks = HashSet::new();
    let mut seen_white = HashSet::new();
    let by_id: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let pockets: HashMap<_, _> = page
        .pocket_stock
        .iter()
        .map(|p| (p.paint_source_id.as_str(), p))
        .collect();
    let mut work = MAX_WORK;
    let mut found = Vec::new();
    let signs = OnceCell::new();
    let mut previous = 0;
    for (i, cut) in cuts.iter().enumerate() {
        let order = draw_order(&cut.pocket_paint_source_id, page.page_number)
            .filter(|&order| order > previous)
            .ok_or("invalid pocket sliding cut order")?;
        previous = order;
        if !seen_stocks.insert(cut.pocket_paint_source_id.as_str())
            || !seen_white.insert(cut.white_source_id.as_str())
        {
            return Err("duplicate pocket sliding door source cut".into());
        }
        let Some(&pocket) = pockets.get(cut.pocket_paint_source_id.as_str()) else {
            continue;
        };
        if let Some(w) = candidate(page, i, cut, pocket, &by_id, &signs, &mut work) {
            found.push(w);
        }
    }
    Ok(found)
}

pub(super) fn strip(a: Point, b: Point, width: f64) -> [Point; 4] {
    let u = (b - a).unit();
    let n = Point::new(-u.y, u.x) * (width * 0.5);
    [a + n, b + n, b - n, a - n]
}

pub(super) fn overlaps(a: [Point; 4], b: [Point; 4]) -> bool {
    [a[1] - a[0], a[3] - a[0], b[1] - b[0], b[3] - b[0]]
        .into_iter()
        .all(|axis| {
            let u = axis.unit();
            if u.norm() < 1e-7 {
                return true;
            }
            let [x0, x1] = bound(a.iter().map(|p| (*p - a[0]).dot(u)));
            let [y0, y1] = bound(b.iter().map(|p| (*p - a[0]).dot(u)));
            x1.min(y1) - x0.max(y0) > 1e-7
        })
}

pub(super) fn physical_exclusions(page: &PageScan) -> Vec<[Point; 4]> {
    let walls: HashMap<_, _> = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    let mut solids = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| {
            let w = effective_wall(w, Some(d));
            if let Some(c) = w.curve {
                let r = c.radius + w.thickness * 0.5;
                let x = Point::new(r, 0.);
                strip(c.center - x, c.center + x, 2. * r)
            } else {
                strip(w.start, w.end, w.thickness)
            }
        })
        .collect::<Vec<_>>();
    solids.extend(wall_layers::layers(page).filter_map(|layer| {
        let f = layer.footprint(walls.get(layer.owner_id)?);
        Some(strip(f.start, f.end, f.thickness))
    }));
    solids.extend(wall_layers::contacts(page).iter().map(|c| c.outline));
    solids.extend(
        page.objects
            .iter()
            .filter_map(|o| o.footprint.as_ref().map(|f| f.polygon)),
    );
    solids.extend(
        page.withheld_walls
            .iter()
            .flatten()
            .filter_map(|w| w.furniture_outline),
    );
    solids
}

fn excluded(page: &PageScan) -> Vec<[Point; 4]> {
    let mut solids = physical_exclusions(page);
    solids.extend(
        page.opening_evidence()
            .filter(|o| !is_sliding(o))
            .map(|o| strip(o.start, o.end, 0.001)),
    );
    solids
}

pub(crate) fn is_sliding(o: &Opening) -> bool {
    o.evidence == OpeningEvidence::AuthoredPocketSlidingDoor
}

struct Recovered {
    cuts: Vec<RoughCut>,
    openings: Vec<Opening>,
}

fn recover(proof: &PageProof<'_>) -> Result<Recovered, String> {
    let page = proof.page;
    let witnesses = prove(proof)?;
    let exclusions = (!witnesses.is_empty())
        .then(|| excluded(page))
        .unwrap_or_default();
    let mut cuts = Vec::new();
    let mut openings = Vec::new();
    let mut counts = [0usize; 2];
    for w in &witnesses {
        let cut = &page.pocket_door_cuts[w.cut_index];
        if exclusions.iter().any(|&x| overlaps(cut.outline, x))
            || witnesses.iter().any(|x| {
                x.cut_index != w.cut_index
                    && overlaps(cut.outline, page.pocket_door_cuts[x.cut_index].outline)
            })
        {
            continue;
        }
        cuts.push(cut.clone());
        let prefix = if w.masked { MASKED_PREFIX } else { PREFIX };
        let n = &mut counts[usize::from(w.masked)];
        *n += 1;
        openings.push(Opening {
            id: format!("{prefix}{}:{n}", page.page_number),
            page: page.page_number,
            kind: OpeningKind::Door,
            operation: "Sliding".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start: w.stop,
            end: w.mouth,
            hinge: None,
            swing_observations: vec![],
            source_ids: w.source_ids.clone(),
            evidence: OpeningEvidence::AuthoredPocketSlidingDoor,
            requires_review: true,
            physical_jambs: None,
        });
    }
    Ok(Recovered { cuts, openings })
}

fn route(o: &Opening) -> RoutingItem {
    RoutingItem {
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
    }
}

pub(crate) fn protected_cuts(page: &PageScan) -> Result<Vec<[Point; 4]>, String> {
    PageProof::new(page).protected_cuts()
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    if page.pocket_door_cuts.is_empty() {
        return Ok(());
    }
    let recovered = recover(&PageProof::new(page))?;
    page.pocket_door_cuts = recovered.cuts;
    page.semantics
        .routing
        .extend(recovered.openings.iter().map(route));
    page.openings.extend(recovered.openings);
    Ok(())
}

fn exact_route(actual: &RoutingItem, o: &Opening) -> bool {
    actual.kind == RoutingKind::DoorPassageCandidate
        && actual.entity_id == o.id
        && actual.source_ids == o.source_ids
        && actual
            .span
            .as_ref()
            .is_some_and(|s| s.start == o.start && s.end == o.end)
        && actual.curve.is_none()
        && actual.room_ids.is_empty()
        && !actual.usable_for_routing
        && actual.requires_review
}

pub(crate) fn rewind_recovery(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let openings = &page.openings;
    let routing = &page.semantics.routing;
    let has_opening = |o: &Opening| is_sliding(o) || o.id.starts_with(PREFIX);
    let has_route = |r: &RoutingItem| r.entity_id.starts_with(PREFIX);
    if page.pocket_door_cuts.is_empty()
        && !openings.iter().any(has_opening)
        && !routing.iter().any(has_route)
    {
        return Ok(false);
    }
    let fail = "pocket sliding door output failed source replay";
    let expected = recover(&PageProof::new(page))?;
    let count = expected.openings.len();
    let opening_start = openings.len().checked_sub(count).ok_or(fail)?;
    let route_start = routing.len().checked_sub(count).ok_or(fail)?;
    if expected.cuts != page.pocket_door_cuts
        || openings[..opening_start].iter().any(has_opening)
        || routing[..route_start].iter().any(has_route)
        || openings[opening_start..] != expected.openings
        || !routing[route_start..]
            .iter()
            .zip(&expected.openings)
            .all(|(r, o)| exact_route(r, o))
    {
        return Err(fail.into());
    }
    let base = page.to_mut();
    base.openings.truncate(opening_start);
    base.semantics.routing.truncate(route_start);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_lines([[x, y], [a, b]]: Projected) -> [Projected; 4] {
        [
            [[x, y], [a, a]],
            [[x, y], [b, b]],
            [[x, x], [a, b]],
            [[y, y], [a, b]],
        ]
    }

    #[test]
    fn uses_exact_rough_planes_and_complete_closed_sliding_hardware() {
        for axis in [Point::new(1., 0.), Point::new(0., -1.)] {
            let f = Frame {
                origin: Point::new(40., 20.),
                along: axis,
                width: 4.,
                eps: 8e-5,
            };
            let p = Planes {
                rough: [40., 86.],
                outside: [-2.45, 2.45],
                cassette: [-0.95, 0.95],
                lip: 0.55,
            };
            let [mouth, stop] = p.rough;
            let [a, b] = p.outside;
            let [c, d] = p.cassette;
            let outline = [
                f.world(mouth, a),
                f.world(stop, a),
                f.world(stop, b),
                f.world(mouth, b),
            ];
            let [rough, outside] = f.rect(outline).unwrap();
            assert!(f.pair(rough, p.rough) && f.pair(outside, p.outside));
            let stop_lead = 85.4499;
            let leaf = [42.05, 83.9499];
            let mut gs = vec![
                [[stop, stop], [-2., 2.]],
                [[mouth, mouth], [-2., c]],
                [[mouth, mouth], [d, 2.]],
                [[mouth, mouth + p.lip], [a, a]],
                [[mouth, mouth + p.lip], [b, b]],
                [[mouth, mouth + p.lip], [c, c]],
                [[mouth, mouth + p.lip], [d, d]],
                [[stop_lead, stop], [a, a]],
                [[stop_lead, stop], [b, b]],
            ];
            gs.extend(box_lines([leaf, [-0.75, 0.75]]));
            gs.extend(
                receiver_boxes(p, stop_lead, leaf)
                    .into_iter()
                    .flat_map(box_lines),
            );
            let names = (0..gs.len())
                .map(|i| format!("ink {i}"))
                .collect::<Vec<_>>();
            let mut drawn = gs
                .into_iter()
                .enumerate()
                .map(|(i, bounds)| Ink {
                    id: &names[i],
                    order: i as u64 + 1,
                    bounds,
                    width: 0.15,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                hardware(f, &drawn, p, &mut MAX_WORK.clone()).unwrap().len(),
                25
            );
            let mut masked = drawn.clone();
            assert!(masked_hardware(f, &masked, p, &mut MAX_WORK.clone()).is_none());
            masked[0].width = 0.;
            assert!(masked_hardware(f, &masked, p, &mut MAX_WORK.clone()).is_some());
            masked[2].width = 0.;
            assert!(masked_hardware(f, &masked, p, &mut MAX_WORK.clone()).is_none());
            assert!(
                hardware(f, &drawn, Planes { lip: 0.75, ..p }, &mut MAX_WORK.clone()).is_none()
            );
            drawn[0].bounds[0] = [85.8, 85.8];
            assert!(hardware(f, &drawn, p, &mut MAX_WORK.clone()).is_none());
            drawn[0].bounds[0] = [86., 86.];
            drawn.remove(9);
            assert!(hardware(f, &drawn, p, &mut MAX_WORK.clone()).is_none());
        }
    }
}
