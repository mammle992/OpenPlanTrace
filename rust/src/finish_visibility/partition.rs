//! Surviving intervals of an authored solid crossed by opaque white paint.
//! Every later cover is checked. A partial-width or uncertain cover leaves the
//! entire observation in review instead of manufacturing a full-depth cut.
use super::{FinishReceipt, FinishRequirement, canonical};
use super::{
    FinishVisibility, PaintHistory, VisibilityStatus, bbox, clip_polygon, event_hits, overlaps,
    pdf_source_order, transverse, valid_rectangle,
};
use crate::model::{PageScan, Point, Primitive, Shape};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const MAX_BODIES: usize = 4096;
const MAX_CUTS: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartitionCut {
    pub source_id: String,
    /// Effective white footprint after the graphics clip, in paint order.
    pub masks: Vec<(u64, [Point; 4])>,
}

/// Separate from full-body receipts. No generic selector can mistake a
/// surviving section of a clipped finish for an intact one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LayeredCut {
    rectangle: [Point; 4],
    masks: Vec<(u64, [Point; 4])>,
    fragments: Vec<FinishReceipt>,
}

fn layer_rectangles(body: [Point; 4], masks: &[(u64, [Point; 4])]) -> Option<Vec<[Point; 4]>> {
    if !valid_rectangle(&body) || masks.len() > MAX_CUTS {
        return None;
    }
    let [a, b, _, d] = body;
    let first = a.distance(b) >= a.distance(d);
    let axis = if first { b - a } else { d - a }.unit();
    let across = if first { d - a } else { b - a };
    let split = PartitionCut {
        source_id: String::new(),
        masks: masks.to_vec(),
    };
    Some(
        split
            .survivors(a, b, d, 1.15)?
            .into_iter()
            .map(|[start, end]| {
                let s = a + axis * start;
                let t = a + axis * end;
                if first {
                    [s, t, t + across, s + across]
                } else {
                    [s, s + across, t + across, t]
                }
            })
            .collect(),
    )
}

pub(crate) fn layer_remainders(page: &PageScan, query: &FinishRequirement) -> Vec<[Point; 4]> {
    let Some(vis) = &page.finish_visibility else {
        return vec![];
    };
    if vis.status != VisibilityStatus::Available
        || vis.layered_partition_cuts.is_empty()
        || !query.contour_edges.is_empty()
    {
        return vec![];
    }
    let key = canonical(query.clone());
    let Some(cut) = vis.layered_partition_cuts.iter().find(|cut| {
        cut.rectangle == key.rectangle
            && cut
                .fragments
                .first()
                .is_some_and(|r| r.source_ids == key.source_ids)
    }) else {
        return vec![];
    };
    // Re-project onto the caller's basis. Canonicalization may have rotated
    // or reversed the corners before the paint-order check.
    layer_rectangles(query.rectangle, &cut.masks).unwrap_or_default()
}

/// Called only after later aperture proposals have been rewound. That is the
/// same opening inventory used when requesting the original finish strips.
pub(crate) fn validate_layer_requests(page: &PageScan) -> Result<(), String> {
    let Some(vis) = page.finish_visibility.as_ref() else {
        return Ok(());
    };
    if vis.layered_partition_cuts.is_empty() {
        return Ok(());
    }
    let key = |r: [Point; 4], ids: Vec<String>| (r.map(|p| [p.x.to_bits(), p.y.to_bits()]), ids);
    let mut requests = crate::placement::nested_interiors::requests_v78(page)
        .into_iter()
        .map(canonical)
        .map(|q| key(q.rectangle, q.source_ids))
        .collect::<BTreeSet<_>>();
    for r in &vis.receipts {
        requests.remove(&key(r.rectangle, r.source_ids.clone()));
    }
    for cut in &vis.layered_partition_cuts {
        let r = cut.fragments.first().ok_or("empty layered fragments")?;
        if !requests.remove(&key(cut.rectangle, r.source_ids.clone())) {
            return Err("partition cut lacks a matching uninterrupted source query".into());
        }
    }
    Ok(())
}

impl PaintHistory {
    pub(super) fn layered_cut(
        &self,
        page: u32,
        q: &FinishRequirement,
        orders: &[u64],
        work: &mut usize,
    ) -> Option<LayeredCut> {
        if self.partition.masks.is_empty()
            || self.partition.masks.len() > MAX_BODIES
            || !valid_rectangle(&q.rectangle)
            || !(4..=128).contains(&q.source_ids.len())
        {
            return None;
        }
        *work = work.checked_sub(self.events.len())?;
        let first = *orders.iter().min()?;
        let last = *orders.iter().max()?;
        let bounds = bbox(&q.rectangle)?;
        let mut masks = vec![];
        for (i, e) in self.events.iter().enumerate() {
            if e.order <= first
                || e.layer_ink
                || !overlaps(bounds, e.bounds)
                || !event_hits(&q.rectangle, e, work).ok()?
            {
                continue;
            }
            if e.order <= last
                || !self.partition.masks.contains(&i)
                || masks.len() >= MAX_CUTS
                || e.paths.len() != 1
                || e.clip.len() > 32
            {
                return None;
            }
            let mut path = e.paths[0].clone();
            if path.first() == path.last() {
                path.pop();
            }
            let cover = clip_polygon(path, &e.clip).try_into().ok()?;
            masks.push((e.order, cover));
        }
        let spans = layer_rectangles(q.rectangle, &masks)?;
        let fragments = spans
            .into_iter()
            .enumerate()
            .map(|(i, rectangle)| FinishReceipt {
                id: format!("p{page}:layer-fragment:{first}:{}", i + 1),
                rectangle,
                source_ids: q.source_ids.clone(),
                source_orders: orders.to_vec(),
                anchor_order: first,
                last_order: self.last_order,
                contour_edges: vec![],
            })
            .collect();
        Some(LayeredCut {
            rectangle: q.rectangle,
            masks,
            fragments,
        })
    }
}

pub(super) fn validate_layers(
    page: &PageScan,
    vis: &FinishVisibility,
    sources: &HashMap<&str, &Primitive>,
) -> Result<(), String> {
    let cuts = &vis.layered_partition_cuts;
    if cuts.is_empty() {
        return Ok(());
    }
    let err = "invalid layered partition cut evidence";
    if vis.status != VisibilityStatus::Available || cuts.len() > 256 || page.pdf_input.is_none() {
        return Err(err.into());
    }
    let mut seen = BTreeSet::new();
    for cut in cuts {
        let spans = layer_rectangles(cut.rectangle, &cut.masks).ok_or(err)?;
        let first = cut.fragments.first().ok_or(err)?;
        if spans.len() != cut.fragments.len()
            || !(4..=128).contains(&first.source_ids.len())
            || !seen.insert((
                first.source_ids.as_slice(),
                cut.rectangle.map(|p| [p.x.to_bits(), p.y.to_bits()]),
            ))
            || first.source_ids.windows(2).any(|i| i[0] >= i[1])
            || first.source_ids.len() != first.source_orders.len()
            || first
                .source_ids
                .iter()
                .zip(&first.source_orders)
                .any(|(id, &order)| {
                    pdf_source_order(id, page.page_number) != Some(order)
                        || !sources.get(id.as_str()).is_some_and(|p| {
                            matches!(
                                p.shape,
                                Shape::Line { .. } | Shape::Polyline { filled: false, .. }
                            )
                        })
                })
            || first.source_orders.iter().min() != Some(&first.anchor_order)
        {
            return Err(err.into());
        }
        let mut order = *first.source_orders.iter().max().ok_or(err)?;
        for &(next, _) in &cut.masks {
            if next <= order || next % 2 != 0 || next > first.last_order {
                return Err(err.into());
            }
            order = next;
        }
        for (i, (rect, r)) in spans.into_iter().zip(&cut.fragments).enumerate() {
            if r.id
                != format!(
                    "p{}:layer-fragment:{}:{}",
                    page.page_number,
                    first.anchor_order,
                    i + 1
                )
                || r.rectangle != rect
                || r.source_ids != first.source_ids
                || r.source_orders != first.source_orders
                || r.anchor_order != first.anchor_order
                || r.last_order != first.last_order
                || !r.contour_edges.is_empty()
            {
                return Err(err.into());
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub(super) struct Ledger {
    masks: BTreeSet<usize>,
    bodies: BTreeMap<usize, (String, [Point; 4])>,
}

impl PaintHistory {
    pub(crate) fn partition_mask(&mut self, event: usize) {
        if self.partition.masks.len() <= MAX_BODIES {
            self.partition.masks.insert(event);
        }
    }

    pub(crate) fn partition_body(&mut self, event: usize, id: &str, corners: [Point; 4]) {
        if self.partition.bodies.len() <= MAX_BODIES && valid_rectangle(&corners) {
            self.partition
                .bodies
                .insert(event, (id.to_owned(), corners));
        }
    }

    pub(super) fn partition_cuts(&self, page: u32) -> Vec<PartitionCut> {
        let log = &self.partition;
        if self.exhausted
            || log.masks.is_empty()
            || log.masks.len() > MAX_BODIES
            || log.bodies.len() > MAX_BODIES
            || self.events.len().saturating_mul(log.bodies.len()) > 3_000_000
        {
            return vec![];
        }
        let mut work = 3_000_000;
        let mut result = vec![];
        'body: for (&index, (id, body)) in &log.bodies {
            let Some(bounds) = bbox(body) else { continue };
            let Some(order) = pdf_source_order(id, page) else {
                continue;
            };
            if self.events.get(index).is_none_or(|e| e.order != order) {
                continue;
            }
            let mut receipt = PartitionCut {
                source_id: id.clone(),
                masks: vec![],
            };
            for (i, e) in self.events.iter().enumerate().skip(index + 1) {
                if !overlaps(bounds, e.bounds) {
                    continue;
                }
                match event_hits(body, e, &mut work) {
                    Ok(false) => continue,
                    Err(()) => return vec![],
                    Ok(true) => {}
                }
                // An actual transverse wall may overlap the stock at a T.
                if log
                    .bodies
                    .get(&i)
                    .is_some_and(|(_, crossing)| transverse(body, crossing))
                {
                    continue;
                }
                if !log.masks.contains(&i)
                    || receipt.masks.len() >= MAX_CUTS
                    || e.order <= order
                    || e.paths.len() != 1
                    || e.clip.len() > 32
                {
                    continue 'body;
                }
                let mut path = e.paths[0].clone();
                if path.first() == path.last() {
                    path.pop();
                }
                let Ok(cover) = <[Point; 4]>::try_from(clip_polygon(path, &e.clip)) else {
                    continue 'body;
                };
                receipt.masks.push((e.order, cover));
            }
            if !receipt.masks.is_empty() && receipt.intervals(body[0], body[1], body[3]).is_some() {
                result.push(receipt);
            }
        }
        result.sort_unstable_by(|a, b| a.source_id.cmp(&b.source_id));
        result
    }
}

impl PartitionCut {
    // Project in the local long-axis basis of a particular source. A mask
    // must span both faces for every point along its intersecting interval.
    pub(crate) fn intervals(
        &self,
        origin: Point,
        first: Point,
        second: Point,
    ) -> Option<Vec<[f64; 2]>> {
        self.survivors(origin, first, second, 3.)
    }

    fn survivors(
        &self,
        origin: Point,
        first: Point,
        second: Point,
        min_widths: f64,
    ) -> Option<Vec<[f64; 2]>> {
        let (a, b) = (first - origin, second - origin);
        let (long, short) = if a.norm() >= b.norm() { (a, b) } else { (b, a) };
        let (len, width) = (long.norm(), short.norm());
        if width <= 1e-6 || len < 4. * width || !(1..=MAX_CUTS).contains(&self.masks.len()) {
            return None;
        }
        let eps = width * 1e-6;
        let mut cuts = vec![];
        for (_, cover) in &self.masks {
            if !valid_rectangle(cover) {
                return None;
            }
            let axis = long.unit();
            let u = (cover[1] - cover[0]).unit();
            if axis.dot(u).abs().min(axis.cross(u).abs()) > 1e-8 {
                return None;
            }
            let range = |dir: Point| {
                cover
                    .iter()
                    .map(|p| (*p - origin).dot(dir))
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
                        (lo.min(x), hi.max(x))
                    })
            };
            let (left, right) = range(short.unit());
            let (start, end) = range(axis);
            let (start, end) = (start.max(0.), end.min(len));
            if left > eps || right < width - eps || end - start <= eps {
                return None;
            }
            cuts.push([start, end]);
        }
        cuts.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        let mut cursor = 0.0_f64;
        let mut spans = vec![];
        for [start, end] in cuts.into_iter().chain([[len, len]]) {
            if start - cursor >= min_widths * width {
                spans.push([cursor, start]);
            }
            cursor = cursor.max(end);
        }
        (!spans.is_empty()).then_some(spans)
    }
}

pub(super) fn validate(
    page: &PageScan,
    inventory: &FinishVisibility,
    sources: &HashMap<&str, &Primitive>,
) -> Result<(), String> {
    let cuts = &inventory.partition_cuts;
    if cuts.is_empty() {
        return Ok(());
    }
    let err = "invalid partition cut evidence";
    let paint = page.placement_paint_ids.as_ref().ok_or(err)?;
    if inventory.status != VisibilityStatus::Available
        || cuts.len() > MAX_BODIES
        || cuts.windows(2).any(|v| v[0].source_id >= v[1].source_id)
    {
        return Err(err.into());
    }
    for item in cuts {
        let id = &item.source_id;
        let p = sources.get(id.as_str()).ok_or(err)?;
        let body = crate::placement::painted_rectangle(&p.shape).ok_or(err)?;
        let mut order = pdf_source_order(id, page.page_number).ok_or(err)?;
        if !p.layer.as_deref().is_some_and(crate::layers::is_named_wall)
            || !valid_rectangle(&body)
            || paint.binary_search(id).is_ok()
            || inventory.unmasked_partition_ids.binary_search(id).is_ok()
            || item.intervals(body[0], body[1], body[3]).is_none()
        {
            return Err(err.into());
        }
        for &(next, _) in &item.masks {
            if next <= order || next % 2 != 0 || next > 2_000_000_000 {
                return Err(err.into());
            }
            order = next;
        }
    }
    Ok(())
}
