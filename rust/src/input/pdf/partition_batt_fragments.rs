//! Keep visible parts of patterned walls at transverse wall junctions.
use super::{Graphics, Point, Rect, Subpath, material, visibility};
use crate::{
    layers::{is_named_exterior_wall, is_named_wall},
    model::{LayerKind, PageScan, Primitive, Shape},
    placement::insulation::{self, MaterialTile},
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

mod partition_crossing;

const MAX_SEEDS: usize = 192;
const MAX_MASKS: usize = 3;
const MAX_WORK: usize = 1_500_000;

pub(crate) fn short_pier(length: f64, repeat: f64, depth: f64) -> bool {
    (0.75 * depth..=1.3 * depth).contains(&repeat) && (1.5 * repeat..2. * repeat).contains(&length)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartitionMask {
    pub source_id: String,
    pub outline: [Point; 4],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub tile: MaterialTile,
    pub partition_layer: String,
    pub masks: Vec<PartitionMask>,
    pub visible_fragments: [[Point; 4]; 2],
}

fn partition_layer(layer: &str) -> bool {
    is_named_wall(layer)
        && layer
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| {
                matches!(
                    word,
                    "interior"
                        | "internal"
                        | "partition"
                        | "partitions"
                        | "innervegg"
                        | "innervegger"
                )
            })
        && !is_named_exterior_wall(layer)
}

struct Stock {
    outline: [Point; 4],
    origin: Point,
    axis: Point,
    length: f64,
    depth: f64,
    eps: f64,
}

impl Stock {
    fn new(tile: &MaterialTile, short_piers: bool) -> Option<Self> {
        Self::oriented(tile, short_piers, false)
    }

    fn oriented(tile: &MaterialTile, short_piers: bool, interior_end: bool) -> Option<Self> {
        let [mut a, mut b, c, mut d] = tile.outline;
        let axis = tile.repeat.unit();
        if (b - a).unit().cross(axis).abs() > 1e-6 {
            (b, d) = (d, b);
        }
        if (b - a).dot(axis) < 0. {
            (a, b, d) = (b, a, c);
        }
        // Pattern matrices can carry tiny rotation noise even on rectilinear
        // clips. Only the authored outline defines the cut. The complete
        // row still needs to agree with the independently encoded lattice.
        let axis = if interior_end && (b - a).unit().cross(axis).abs() <= 1e-6 {
            (b - a).unit()
        } else {
            axis
        };
        let depth = (d - a).cross(axis).abs();
        let length = (b - a).dot(axis);
        let eps = tile.outline.iter().map(|p| p.norm()).fold(1., f64::max) * 128. * f64::EPSILON;
        if !insulation::rectangle(&tile.outline)
            || (b - a).cross(axis).abs() > eps
            || (d - a).dot(axis).abs() > eps
            || depth <= eps
            || (length < 5. * depth
                && !(short_piers && short_pier(length, tile.repeat.norm(), depth)))
            || (depth - tile.across.norm()).abs() > depth * 3e-5
        {
            return None;
        }
        let phase = (a - tile.origin).dot(tile.across) / tile.across.dot(tile.across);
        if (phase - phase.round()).abs() > 0.0015 {
            return None;
        }
        // Orient the finite station frame so cross coordinates increase into
        // the rectangle while keeping its exact exterior face positions.
        let across = Point::new(-axis.y, axis.x);
        let origin = if (d - a).dot(across) > 0. { a } else { d };
        Some(Self {
            outline: tile.outline,
            origin,
            axis,
            length,
            depth,
            eps,
        })
    }

    fn local(&self, p: Point) -> Point {
        let d = p - self.origin;
        Point::new(d.dot(self.axis), self.axis.cross(d))
    }

    fn piece(&self, from: f64, until: f64) -> [Point; 4] {
        let a = self.origin + self.axis * from;
        let b = self.origin + self.axis * until;
        let n = Point::new(-self.axis.y, self.axis.x) * self.depth;
        [a, b, b + n, a + n]
    }

    /// An exterior lining can cover the last few millimetres of a partition.
    /// Each finish must run fully across the stock and continue substantially
    /// beyond it. Interior masks, diagonal crossings and shallow nicks fail.
    fn lining(&self, outline: [Point; 4]) -> Option<[f64; 2]> {
        let points = outline.map(|p| self.local(p));
        let mut lo = self.length;
        let mut hi: f64 = 0.;
        let mut near = self.depth;
        let mut far: f64 = 0.;
        for (a, b) in points.into_iter().zip(points.into_iter().cycle().skip(1)) {
            let v = b - a;
            if v.x.abs().min(v.y.abs()) > self.eps {
                return None;
            }
            lo = lo.min(a.x);
            hi = hi.max(a.x);
            near = near.min(a.y);
            far = far.max(a.y);
        }
        (lo >= -self.eps
            && hi <= self.length + self.eps
            && hi - lo > self.eps
            && hi - lo <= 0.3 * self.depth
            && near <= self.eps
            && far >= self.depth - self.eps
            && far - near >= 5. * self.depth)
            .then_some([lo, hi])
    }

    fn visible_end(&self, masks: &[PartitionMask]) -> Option<[Point; 4]> {
        let mut cuts = masks
            .iter()
            .map(|m| self.lining(m.outline))
            .collect::<Option<Vec<_>>>()?;
        cuts.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let lo = cuts.first()?[0];
        let hi = cuts.last()?[1];
        if hi - lo > self.depth * 0.3
            || cuts
                .windows(2)
                .any(|w| (w[0][1] - w[1][0]).abs() > self.eps)
        {
            return None;
        }
        if lo.abs() <= self.eps {
            Some(self.piece(hi, self.length))
        } else if (self.length - hi).abs() <= self.eps {
            Some(self.piece(0., lo))
        } else {
            None
        }
    }

    fn station(&self, outline: [Point; 4]) -> Option<[f64; 4]> {
        let points = outline.map(|p| self.local(p));
        let [a, b, c, d] = points;
        let (lo, hi) = points
            .iter()
            .map(|p| p.x)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
                (lo.min(x), hi.max(x))
            });
        let (near, far) = points
            .iter()
            .map(|p| p.y)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| {
                (lo.min(y), hi.max(y))
            });
        let difference = |p: Point, q: Point| (p.x - q.x).abs().min((p.y - q.y).abs());
        let reaches =
            (near <= -4. * self.depth && far >= self.depth * 0.85 && far <= self.depth + self.eps)
                || (far >= 5. * self.depth && near <= 0.15 * self.depth && near >= -self.eps);
        (difference(a, b)
            .max(difference(b, c))
            .max(difference(c, d))
            .max(difference(d, a))
            <= self.eps
            && reaches
            && lo > self.eps
            && hi < self.length - self.eps
            && hi - lo > self.eps
            && hi - lo <= self.depth)
            .then_some([lo, hi, near, far])
    }
}

struct Seed {
    tile: MaterialTile,
    stock: Stock,
    bounds: Rect,
    partition: Option<String>,
    masks: Vec<PartitionMask>,
    valid: bool,
    arrows: usize,
}

#[derive(Default)]
pub(super) struct Tracker {
    seeds: Vec<Seed>,
    work: usize,
    exhausted: bool,
    interior_ends: bool,
}

impl Tracker {
    pub(super) fn interior_ends() -> Self {
        Self {
            interior_ends: true,
            ..Self::default()
        }
    }

    /// Publish a clipped paint outline only. Neither the original length nor
    /// the material under the perpendicular finish may be placed.
    pub(super) fn append_visible_ends(self, tiles: &mut Vec<MaterialTile>) {
        if self.exhausted
            || !self.interior_ends
            || self.seeds.is_empty()
            || self
                .seeds
                .len()
                .saturating_mul(tiles.len() + self.seeds.len())
                > MAX_WORK
        {
            return;
        }
        for mut seed in self.seeds {
            if !seed.valid || seed.masks.is_empty() || tiles.iter().any(|t| t.id == seed.tile.id) {
                continue;
            }
            if seed.tile.layer == seed.partition {
                partition_crossing::append(seed, tiles);
                continue;
            }
            let Some(outline) = seed.stock.visible_end(&seed.masks) else {
                continue;
            };
            if tiles
                .iter()
                .any(|t| material::overlaps(&t.outline, &outline))
            {
                continue;
            }
            seed.tile.outline = outline;
            seed.tile.id.push_str(":visible-end");
            tiles.push(seed.tile);
        }
    }

    fn charge(&mut self, amount: usize) -> bool {
        self.work = self.work.saturating_add(amount);
        self.exhausted |= self.work > MAX_WORK;
        !self.exhausted
    }

    pub(super) fn add(&mut self, tile: &MaterialTile) {
        let accept = if self.interior_ends {
            partition_layer
        } else {
            is_named_exterior_wall
        };
        if self.exhausted || !tile.layer.as_deref().is_some_and(accept) {
            return;
        }
        let Some(stock) = Stock::oriented(tile, !self.interior_ends, self.interior_ends) else {
            return;
        };
        let Some(bounds) = Rect::points(&tile.outline) else {
            return;
        };
        if self.seeds.len() >= MAX_SEEDS {
            self.exhausted = true;
            return;
        }
        self.seeds.push(Seed {
            tile: tile.clone(),
            stock,
            bounds,
            partition: None,
            masks: Vec::new(),
            valid: true,
            arrows: 0,
        });
    }

    pub(super) fn unknown(&mut self, bounds: Option<Rect>) {
        if let Some(bounds) = bounds
            && self.charge(self.seeds.len())
        {
            for seed in &mut self.seeds {
                if seed.valid && seed.bounds.intersect(bounds).is_some() {
                    seed.valid = false;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(
        &mut self,
        id: &str,
        layer: Option<&str>,
        paths: &[Subpath],
        g: &Graphics,
        fill: bool,
        stroke: bool,
        even_odd: bool,
    ) {
        if self.seeds.is_empty() || self.exhausted {
            return;
        }
        if stroke && g.stroke_alpha != 0. && (g.white_pen || g.masked || !g.pen_state_safe) {
            if let Some(bounds) = paths.iter().filter_map(Subpath::bounds).reduce(Rect::union) {
                let [a, b, c, d, _, _] = g.ctm.0;
                let pad =
                    g.pen_width.abs().max(1e-5) * (a.hypot(b) + c.hypot(d)) * g.miter_limit.max(2.);
                self.unknown(g.clip.or(g.uncertain_clip).and_then(|clip| {
                    clip.intersect(Rect {
                        l: bounds.l - pad,
                        t: bounds.t - pad,
                        r: bounds.r + pad,
                        b: bounds.b + pad,
                    })
                }));
            }
        }
        if !fill || g.fill_alpha == 0. && !g.masked && g.material_state_safe {
            return;
        }
        let Some(bounds) = paths
            .iter()
            .filter_map(Subpath::bounds)
            .reduce(Rect::union)
            .and_then(|r| g.clip.or(g.uncertain_clip)?.intersect(r))
        else {
            return;
        };
        if !self.charge(self.seeds.len()) {
            return;
        }
        let nearby: Vec<_> = self
            .seeds
            .iter()
            .enumerate()
            .filter_map(|(i, seed)| {
                (seed.valid && seed.bounds.intersect(bounds).is_some()).then_some(i)
            })
            .collect();
        if nearby.is_empty() {
            return;
        }
        let vertices = paths.iter().map(|p| p.ps.len()).sum::<usize>();
        let simple = vertices <= 64 && paths.iter().all(|p| p.curves == 0);
        if !self.charge(nearby.len().saturating_mul(vertices.min(65).max(1))) {
            return;
        }
        let partition = layer.filter(|s| {
            if self.interior_ends {
                is_named_exterior_wall(s) || partition_layer(s)
            } else {
                partition_layer(s)
            }
        });
        let mask = partition
            .filter(|_| {
                !stroke
                    && g.fill_alpha == 1.
                    && !g.masked
                    && g.material_state_safe
                    && g.pen_state_safe
                    && !g.finish_clip_unsafe
                    && g.uncertain_clip.is_none()
                    && g.default_rendering_intent
                    && ((!self.interior_ends || partition.is_some_and(partition_layer))
                        && g.material_cell.is_some()
                        || super::white_nested::white(g))
            })
            .and_then(|layer| {
                let outline = material::tile_footprint_rectangle(paths)?;
                g.contains_footprint(&outline).then_some((layer, outline))
            });
        for i in nearby {
            let seed = &mut self.seeds[i];
            if simple && !visibility::polygon_overlaps(&seed.stock.outline, paths, even_odd) {
                continue;
            }
            if self.interior_ends
                && !stroke
                && partition_crossing::dimension_arrow(seed, layer, paths, g)
            {
                seed.arrows += 1;
                continue;
            }
            let Some((layer, outline)) = mask.filter(|(layer, outline)| {
                seed.partition.as_deref().is_none_or(|old| old == *layer)
                    && if self.interior_ends && seed.tile.layer.as_deref() == Some(*layer) {
                        partition_crossing::station(&seed.stock, *outline).is_some()
                    } else if self.interior_ends {
                        seed.stock.lining(*outline).is_some()
                    } else {
                        seed.stock.station(*outline).is_some()
                    }
            }) else {
                seed.valid = false;
                continue;
            };
            seed.partition.get_or_insert_with(|| layer.to_owned());
            let source_id = if g.material_cell.is_some() {
                format!("{id}:material")
            } else {
                id.to_owned()
            };
            // CAD exports sometimes paint a white base and then the actual
            // insulation on the identical footprint. The single masked
            // interval is anchored by the independently retained pattern.
            let duplicate = seed.masks.iter_mut().find(|m| m.outline == outline);
            if let Some(previous) = duplicate {
                if !previous.source_id.ends_with(":material") && source_id.ends_with(":material") {
                    previous.source_id = source_id;
                } else {
                    seed.valid = false;
                }
                continue;
            }
            if seed.masks.len() >= MAX_MASKS {
                seed.valid = false;
                continue;
            }
            seed.masks.push(PartitionMask { source_id, outline });
        }
    }

    pub(super) fn text(&mut self, g: &Graphics, known: bool) {
        let mode = g.tr.rem_euclid(4);
        let uncertain = !known || g.masked || !g.material_state_safe || !g.pen_state_safe;
        if uncertain
            || (4..=7).contains(&g.tr)
            || matches!(mode, 0 | 2) && g.fill_alpha != 0. && !g.fill
            || matches!(mode, 1 | 2) && g.stroke_alpha != 0. && (g.white_pen || !g.stroke)
        {
            self.unknown(g.clip.or(g.uncertain_clip));
        }
    }

    pub(super) fn finish(
        self,
        page: u32,
        tiles: &[MaterialTile],
        ink: &[Primitive],
    ) -> Vec<Receipt> {
        if self.exhausted || !self.seeds.iter().any(|s| s.valid && !s.masks.is_empty()) {
            return vec![];
        }
        let proof = Sources::new(page, tiles, ink);
        let mut receipts: Vec<_> = self
            .seeds
            .into_iter()
            .filter_map(|seed| {
                if !seed.valid
                    || seed.masks.is_empty()
                    || proof.tiles.contains_key(seed.tile.id.as_str())
                {
                    return None;
                }
                let fragments = split(&seed.stock, &seed.tile, &seed.masks)?;
                let receipt = Receipt {
                    tile: seed.tile,
                    partition_layer: seed.partition?,
                    masks: seed.masks,
                    visible_fragments: fragments,
                };
                proof.proves(&receipt, true).then_some((
                    short_pier(
                        seed.stock.length,
                        receipt.tile.repeat.norm(),
                        seed.stock.depth,
                    ),
                    receipt,
                ))
            })
            .collect();
        // Keep the existing course indices stable when a short pier is found.
        receipts.sort_by_key(|(short, _)| *short);
        receipts.into_iter().map(|(_, receipt)| receipt).collect()
    }
}

fn split(stock: &Stock, tile: &MaterialTile, masks: &[PartitionMask]) -> Option<[[Point; 4]; 2]> {
    if !(1..=MAX_MASKS).contains(&masks.len()) {
        return None;
    }
    let mut range = masks
        .iter()
        .map(|m| stock.station(m.outline))
        .collect::<Option<Vec<_>>>()?;
    range.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let [lo, _, near, far] = range[0];
    if range
        .windows(2)
        .any(|w| (w[0][1] - w[1][0]).abs() > stock.eps)
        || range
            .iter()
            .any(|r| (r[2] - near).abs().max((r[3] - far).abs()) > stock.eps)
    {
        return None;
    }
    let hi = range.last()?[1];
    let cell = tile.repeat.norm().max(stock.depth);
    // A pier between two openings may have less than one visible cell at
    // either end of the crossing. It still needs the same paint-order proof
    // here and independent native jamb caps at placement time.
    let min_part = if short_pier(stock.length, tile.repeat.norm(), stock.depth) {
        0.25 * cell
    } else {
        2. * cell
    };
    (hi - lo <= stock.depth && lo >= min_part && stock.length - hi >= min_part)
        .then(|| [stock.piece(0., lo), stock.piece(hi, stock.length)])
}

fn order(page: u32, id: &str) -> Option<u64> {
    let (prefix, rest) = id.split_once(":path:")?;
    let (path, sub) = rest.split_once(":subpath:")?;
    let number: u32 = prefix.strip_prefix("pdf:p")?.parse().ok()?;
    let path: u64 = path.parse().ok()?;
    (number == page && path > 0 && matches!(sub, "1" | "1:material")).then_some(path)
}

struct Sources<'a> {
    page: u32,
    tiles: HashMap<&'a str, &'a MaterialTile>,
    pens: HashMap<&'a str, Vec<&'a Primitive>>,
}

impl<'a> Sources<'a> {
    fn new(page: u32, tiles: &'a [MaterialTile], primitives: &'a [Primitive]) -> Self {
        let mut pens: HashMap<_, Vec<_>> = HashMap::new();
        for p in primitives {
            if let Some(layer) = p.layer.as_deref().filter(|s| partition_layer(s))
                && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall)
                && p.stroke_width.is_some_and(|w| w.is_finite() && w > 0.)
                && matches!(p.shape, Shape::Line { .. })
                && order(page, &p.id).is_some()
            {
                pens.entry(layer).or_default().push(p);
            }
        }
        Self {
            page,
            tiles: tiles.iter().map(|t| (t.id.as_str(), t)).collect(),
            pens,
        }
    }

    fn proves(&self, r: &Receipt, short_piers: bool) -> bool {
        let Some(seed_order) = order(self.page, &r.tile.id) else {
            return false;
        };
        let Some(stock) = Stock::new(&r.tile, short_piers) else {
            return false;
        };
        let Some(pens) = self.pens.get(r.partition_layer.as_str()) else {
            return false;
        };
        if !r.tile.layer.as_deref().is_some_and(is_named_exterior_wall)
            || self.tiles.contains_key(r.tile.id.as_str())
            || !r.tile.id.ends_with(":material")
            || !partition_layer(&r.partition_layer)
            || !r.masks.iter().all(|mask| {
                r.masks
                    .iter()
                    .filter(|m| m.source_id == mask.source_id)
                    .count()
                    == 1
                    && order(self.page, &mask.source_id).is_some_and(|n| n > seed_order)
                    && insulation::rectangle(&mask.outline)
            })
            || split(&stock, &r.tile, &r.masks).as_ref() != Some(&r.visible_fragments)
            || pens.len() > 8_192
        {
            return false;
        }
        // Exactly one independently retained contiguous interior pattern must
        // anchor the crossing. White strips alone are never structural proof.
        let mut anchors = r.masks.iter().filter_map(|m| {
            let tile = self.tiles.get(m.source_id.as_str())?;
            (tile.layer.as_deref() == Some(r.partition_layer.as_str()) && tile.outline == m.outline)
                .then_some(*tile)
        });
        let Some(anchor) = anchors.next() else {
            return false;
        };
        if anchors.next().is_some() {
            return false;
        }
        let Some([lo, hi, near, far]) = stock.station(anchor.outline) else {
            return false;
        };
        let Some(anchor_order) = order(self.page, &anchor.id) else {
            return false;
        };
        let has_rail = |station: f64| {
            pens.iter().any(|p| {
                let Shape::Line { start, end } = p.shape else {
                    return false;
                };
                let [a, b] = [start, end].map(|p| stock.local(p));
                (a.x - station).abs().max((b.x - station).abs()) <= stock.eps
                    && (a.y.min(b.y) - near).abs().max((a.y.max(b.y) - far).abs()) <= stock.eps
                    && order(self.page, &p.id).is_some_and(|n| n > anchor_order)
            })
        };
        has_rail(lo) && has_rail(hi)
    }
}

pub(crate) fn validate(page: &PageScan, short_piers: bool) -> Result<(), String> {
    if page.partition_batt_fragments.is_empty() {
        return Ok(());
    }
    if page.partition_batt_fragments.len() > MAX_SEEDS
        || !page.pdf_input.as_ref().is_some_and(|pdf| {
            matches!(
                pdf.route,
                crate::input::raster::PdfRoute::Vector | crate::input::raster::PdfRoute::Mixed
            )
        })
    {
        return Err("invalid partition batt fragment inventory".into());
    }
    let sources = Sources::new(page.page_number, &page.material_tiles, &page.primitives);
    let mut seen = HashSet::new();
    for receipt in &page.partition_batt_fragments {
        insulation::validate(std::slice::from_ref(&receipt.tile))?;
        if !seen.insert(&receipt.tile.id) || !sources.proves(receipt, short_piers) {
            return Err("partition batt fragments disagree with native junction evidence".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perpendicular_lining_only_trims_exactly_covered_terminal() {
        let p = Point::new;
        let rect = |a, b, c, d| [p(a, c), p(b, c), p(b, d), p(a, d)];
        let tile = MaterialTile {
            id: "partition".into(),
            layer: Some("Interior wall".into()),
            outline: rect(10., 110., 30., 38.),
            origin: p(10., 30.),
            repeat: p(8., 0.),
            across: p(0., 8.),
            strokes: vec![],
        };
        let stock = Stock::new(&tile, false).unwrap();
        let mask = |a, b, c, d| PartitionMask {
            source_id: "lining".into(),
            outline: rect(a, b, c, d),
        };
        let covers = [mask(108., 109., 0., 65.), mask(109., 110., 0., 65.)];
        assert_eq!(stock.visible_end(&covers), Some(rect(10., 108., 30., 38.)));
        assert_eq!(
            stock.visible_end(&[mask(10., 11., 0., 65.)]),
            Some(rect(11., 110., 30., 38.))
        );
        for bad in [
            vec![mask(40., 41., 0., 65.)],
            vec![mask(109., 110., 0., 37.9)],
            vec![mask(107., 110., 0., 65.)],
            vec![mask(108., 108.9, 0., 65.), covers[1].clone()],
            vec![mask(108., 110., 27., 39.)],
        ] {
            assert!(stock.visible_end(&bad).is_none());
        }
        let mut tracker = Tracker::interior_ends();
        tracker.add(&tile);
        tracker.seeds[0].masks = covers.into();
        tracker.unknown(Rect::points(&rect(40., 41., 30., 31.)));
        let mut out = vec![];
        tracker.append_visible_ends(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn split_keeps_exact_visible_stock_after_a_contiguous_transverse_mask() {
        for angle in [0.0_f64, 0.71, 1.57, -1.2] {
            let axis = Point::new(angle.cos(), angle.sin());
            let normal = Point::new(-axis.y, axis.x);
            let at = |x, y| Point::new(100., 60.) + axis * x + normal * y;
            let rect = |a, b, c, d| [at(a, c), at(b, c), at(b, d), at(a, d)];
            let tile = MaterialTile {
                id: "pdf:p1:path:1:subpath:1:material".into(),
                layer: Some("Exterior wall".into()),
                outline: rect(0., 90., 0., 8.),
                origin: at(0., 0.),
                repeat: axis * 8.,
                across: normal * 8.,
                strokes: vec![],
            };
            let stock = Stock::new(&tile, false).unwrap();
            let mask = |id: &str, a, b| PartitionMask {
                source_id: id.into(),
                outline: rect(a, b, -65., 7.85),
            };
            let mut masks = vec![
                mask("a", 30., 31.),
                mask("b", 31., 36.),
                mask("c", 36., 37.),
            ];
            let [start, end] = split(&stock, &tile, &masks).unwrap();
            assert!(start[1].distance(at(30., 0.)) < 1e-10);
            assert!(end[0].distance(at(37., 0.)) < 1e-10);
            masks[1] = mask("b", 31.01, 36.);
            assert!(split(&stock, &tile, &masks).is_none());
            assert!(split(&stock, &tile, &[mask("d", 1., 8.)]).is_none());
            assert!(
                split(
                    &stock,
                    &tile,
                    &[PartitionMask {
                        source_id: "shallow".into(),
                        outline: rect(30., 37., -65., 2.),
                    }]
                )
                .is_none()
            );
        }
    }
}
