//! Independent native evidence for an asymmetric, outward framed white core.
use super::{Cover, Frame, Graphics, Index, Point, Primitive, Rect, Shape, Span, Subpath};
use super::{corners, material, safe, source_order, white};
use crate::layers::is_named_exterior_wall;
use crate::placement::insulation::MaterialTile;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

mod batt_corner;
mod mitred_corners;
pub use batt_corner::BattCorner;
pub(crate) use batt_corner::outline as batt_corner_outline;
pub use mitred_corners::BattMitre;
pub(crate) use mitred_corners::batt_outline as batt_mitre_outline;
pub(crate) use mitred_corners::outline as mitre_outline;
pub use mitred_corners::{Mitre, PaintedTriangle};

const MAX_SEEDS: usize = 512;
const MAX_PENS: usize = 16_384;
const MAX_RECEIPTS: usize = 64;
const WORK_LIMIT: usize = 2_000_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub paint_source_id: String,
    pub layer: String,
    pub outline: [Point; 4],
    pub pen_width: f64,
    /// Parallel faces, ordered from the negative to the positive local side.
    /// A corner-only receipt carries no rail geometry or wall authority.
    pub face_source_ids: [String; 2],
    /// The four outward structural face strokes, in order of increasing depth.
    pub facing_source_ids: [String; 4],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mitres: Vec<Mitre>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batt_corner: Option<BattCorner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batt_mitre: Option<BattMitre>,
}

impl Receipt {
    pub(crate) fn body(&self) -> Option<([Point; 2], f64)> {
        if self.batt_mitre.is_some() {
            return None;
        }
        let frame = if self.batt_corner.is_some() {
            batt_corner::short_frame(&self.outline)?
        } else {
            core(&self.outline)?
        };
        Some((
            [frame.origin, frame.origin + frame.axis * frame.length],
            frame.width(),
        ))
    }
}

#[derive(Default)]
pub(super) struct Tracker {
    seeds: Vec<Seed>,
    structural_pens: HashMap<u64, f64>,
    mitre_paint: mitred_corners::PaintTracker,
    short: Vec<Seed>,
    exhausted: bool,
}

struct Seed {
    order: u64,
    layer: String,
    outline: [Point; 4],
}

impl Tracker {
    pub(super) fn observe(
        &mut self,
        path: u64,
        subs: &[Subpath],
        g: &Graphics,
        fill: bool,
        stroke: bool,
        layer: Option<&str>,
    ) {
        if self.exhausted {
            return;
        }
        let fill_seed = fill && !stroke && white(g);
        let black_rail = stroke
            && !fill
            && g.stroke
            && g.black_pen
            && g.stroke_alpha == 1.
            && g.pen_width > 0.
            && g.pen_width.is_finite()
            && g.stroke_device.is_some()
            && g.undashed_pen
            && !g.dashed
            && g.default_rendering_intent
            && safe(g);
        if !(fill_seed || black_rail) {
            return;
        }
        let Some(layer) = layer.filter(|name| is_named_exterior_wall(name)) else {
            return;
        };
        let order = path.saturating_mul(2);
        if fill_seed
            && let Some(outline) = material::tile_footprint_rectangle(subs)
            && g.contains_footprint(&outline)
        {
            let seed = || Seed {
                order,
                layer: layer.to_owned(),
                outline,
            };
            if core(&outline).is_some() {
                self.seeds.push(seed());
            }
            // The optional short stock inventory cannot exhaust the legacy pass.
            if self.short.len() <= MAX_SEEDS && batt_corner::short_frame(&outline).is_some() {
                self.short.push(seed());
            }
        }
        if fill_seed {
            self.mitre_paint.observe(order, subs, g, layer);
        }
        if black_rail && let Some(width) = native_pen(subs, g) {
            self.structural_pens.insert(order, width);
        }
        self.exhausted = self.seeds.len() > MAX_SEEDS || self.structural_pens.len() > MAX_PENS;
    }

    pub(super) fn finish(
        &self,
        page: u32,
        bounds: Rect,
        covers: &[Cover],
        primitives: &[Primitive],
    ) -> Vec<Receipt> {
        if self.exhausted || self.seeds.is_empty() || self.structural_pens.len() < 6 {
            return vec![];
        }
        self.measure(page, bounds, covers, primitives)
            .unwrap_or_default()
    }

    pub(super) fn finish_with_batts(
        &self,
        page: u32,
        bounds: Rect,
        covers: &[Cover],
        primitives: &[Primitive],
        tiles: &[MaterialTile],
    ) -> Vec<Receipt> {
        let mut receipts = self.finish(page, bounds, covers, primitives);
        if !self.exhausted
            && !self.short.is_empty()
            && self.short.len() <= MAX_SEEDS
            && !tiles.is_empty()
            && let Some(corners) =
                batt_corner::capture(self, page, bounds, covers, primitives, tiles)
            && receipts.len() + corners.len() <= MAX_RECEIPTS
        {
            receipts.extend(corners);
        }
        if !self.exhausted && tiles.len() >= 2 {
            let spare = MAX_RECEIPTS.saturating_sub(receipts.len());
            let used = receipts
                .iter()
                .flat_map(|r| {
                    r.mitres
                        .iter()
                        .flat_map(|m| &m.triangles)
                        .chain(r.batt_corner.iter().flat_map(|m| &m.triangles))
                        .map(|t| t.source_id.as_str())
                })
                .collect::<HashSet<_>>();
            let mut mitres = self
                .mitre_paint
                .capture_batt_mitres(page, bounds, covers, tiles, spare);
            mitres.retain(|r| {
                r.batt_mitre.as_ref().is_some_and(|proof| {
                    proof
                        .triangles
                        .iter()
                        .all(|t| !used.contains(t.source_id.as_str()))
                })
            });
            receipts.extend(mitres);
        }
        receipts
    }

    fn measure(
        &self,
        page: u32,
        page_bounds: Rect,
        covers: &[Cover],
        primitives: &[Primitive],
    ) -> Option<Vec<Receipt>> {
        let mut work = WORK_LIMIT.checked_sub(primitives.len())?;
        let ink: Vec<_> = primitives
            .iter()
            .filter_map(|p| {
                let order = source_order(page, &p.id)?;
                let width = *self.structural_pens.get(&order)?;
                Pen::from_source(page, p, width)
            })
            .collect();
        let ink_index = Index::build(
            page_bounds,
            ink.iter().map(|p| Rect::points(&p.ends)),
            &mut work,
        )?;
        let cover_index = Index::build(
            page_bounds,
            covers.iter().map(|p| Some(p.bounds)),
            &mut work,
        )?;
        let mut result = Vec::new();
        let mut used = HashSet::new();
        for seed in &self.seeds {
            let frame = core(&seed.outline)?;
            let r = Rect::points(&seed.outline)?;
            let pad = 2.1 * frame.width();
            let search = Rect {
                l: r.l - pad,
                t: r.t - pad,
                r: r.r + pad,
                b: r.b + pad,
            };
            let hits = ink_index.near(search, &mut work)?;
            work = work.checked_sub(3 * hits.len())?;
            let local = hits
                .iter()
                .map(|&i| ink[i])
                .filter(|p| p.layer == seed.layer && p.order > seed.order);
            let Some((faces, facings)) = framing(&frame, local) else {
                continue;
            };
            let paint_hits = cover_index.near(search, &mut work)?;
            work = work.checked_sub(7 * paint_hits.len())?;
            let core_area = Span {
                x: [0., frame.length],
                y: [-frame.half, frame.half],
            };
            if paint_hits.into_iter().any(|i| {
                let cover = covers[i];
                let masked = frame.range(corners(cover.bounds));
                let eps = if cover.eraser { -frame.eps } else { frame.eps };
                cover.order > seed.order && masked.overlap(core_area, eps)
                    || faces.iter().chain(&facings).any(|pen| {
                        if cover.order <= pen.order {
                            return false;
                        }
                        let body = frame.range(pen.ends);
                        let half = pen.width * 0.5;
                        let painted = Span {
                            x: body.x,
                            y: [body.y[0] - half, body.y[1] + half],
                        };
                        masked.overlap(painted, eps)
                    })
            }) {
                continue;
            }
            // A later fill may reauthor the same space. Such cases fail the
            // chronology above, leaving a unique finite core per outline.
            if !used.insert(frame.enclosure_key()) || result.len() >= MAX_RECEIPTS {
                return None;
            }
            result.push(Receipt {
                paint_source_id: format!("pdf:p{page}:path:{}:subpath:1", seed.order / 2),
                layer: seed.layer.clone(),
                outline: seed.outline,
                pen_width: faces[0].width,
                face_source_ids: faces.map(|p| p.id.to_owned()),
                facing_source_ids: facings.map(|p| p.id.to_owned()),
                mitres: vec![],
                batt_corner: None,
                batt_mitre: None,
            });
        }
        self.mitre_paint
            .attach(page, covers, &cover_index, &mut result, work);
        Some(result)
    }
}

fn native_pen(subs: &[Subpath], g: &Graphics) -> Option<f64> {
    let [sub] = subs else { return None };
    if sub.closed || sub.curves != 0 {
        return None;
    }
    let [a, b] = sub.ps.as_slice() else {
        return None;
    };
    let w = g.pen_width * g.ctm.similarity()?;
    let axis = (*b - *a).unit();
    if !w.is_finite() || w <= 0. || a == b {
        return None;
    }
    let half = w * 0.5;
    let n = Point::new(-axis.y, axis.x) * half;
    let cap = if g.projecting_cap {
        half * std::f64::consts::SQRT_2
    } else {
        0.
    };
    let reach = axis * cap;
    g.contains_footprint(&[
        *a - reach + n,
        *b + reach + n,
        *b + reach - n,
        *a - reach - n,
    ])
    .then_some(w)
}

fn core(outline: &[Point; 4]) -> Option<Frame> {
    let frame = Frame::new(*outline)?;
    (frame.length >= 2.5 * frame.width()).then_some(frame)
}

#[derive(Clone, Copy)]
struct Pen<'a> {
    id: &'a str,
    layer: &'a str,
    order: u64,
    width: f64,
    stored_width: bool,
    ends: [Point; 2],
}

impl<'a> Pen<'a> {
    fn from_source(page: u32, p: &'a Primitive, width: f64) -> Option<Self> {
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        if !width.is_finite()
            || width <= 0.
            || !start.finite()
            || !end.finite()
            || start == end
            || p.stroke_width
                .is_some_and(|w| !w.is_finite() || (w - width).abs() > width * 1e-8)
        {
            return None;
        }
        Some(Self {
            id: &p.id,
            layer: p
                .layer
                .as_deref()
                .filter(|name| is_named_exterior_wall(name))?,
            order: source_order(page, &p.id)?,
            width,
            stored_width: p.stroke_width.is_some(),
            ends: [start, end],
        })
    }
}

fn framing<'a>(
    f: &Frame,
    pens: impl Iterator<Item = Pen<'a>>,
) -> Option<([Pen<'a>; 2], [Pen<'a>; 4])> {
    let mut faces = [None, None];
    let mut sides: [Vec<(f64, [f64; 2], Pen<'a>)>; 2] = [vec![], vec![]];
    for pen in pens {
        let [[lo, hi], [a, b]] = {
            let s = f.range(pen.ends);
            [s.x, s.y]
        };
        if b - a > f.eps || !(0.005..=0.12).contains(&(pen.width / f.width())) {
            continue;
        }
        let depth = a.abs() - f.half;
        let side = usize::from(a > 0.);
        if depth.abs() <= f.eps && f.equal([lo, hi], [0., f.length]) {
            if faces[side].replace(pen).is_some() {
                return None;
            }
        } else if depth > f.eps
            && depth <= f.width()
            && lo <= f.eps
            && hi >= f.length - f.eps
            && lo >= -2. * f.width()
            && hi <= f.length + 2. * f.width()
        {
            sides[side].push((depth, [lo, hi], pen));
        }
    }
    let faces = [faces[0]?, faces[1]?];
    let same_pen = |p: Pen<'_>| (p.width - faces[0].width).abs() <= faces[0].width * 1e-8;
    if !same_pen(faces[1]) || faces.iter().all(|p| !p.stored_width) {
        return None;
    }
    let mut facings = sides.iter_mut().filter_map(|side| {
        side.retain(|(_, _, p)| p.stored_width && same_pen(*p));
        side.sort_by(|a, b| a.0.total_cmp(&b.0));
        let [first, _, _, last] = side.as_slice() else {
            return None;
        };
        if first.0 > f.width() * 0.15
            || last.0 < f.width() * 0.25
            || side.windows(2).any(|w| {
                w[1].0 - w[0].0 < f.width() * 0.035
                    || w[1].1[0] > w[0].1[0] + f.eps
                    || w[1].1[1] < w[0].1[1] - f.eps
            })
        {
            return None;
        }
        Some([side[0].2, side[1].2, side[2].2, side[3].2])
    });
    let witness = facings.next()?;
    facings.next().is_none().then_some((faces, witness))
}

pub(crate) fn validate(
    page: u32,
    receipts: &[Receipt],
    primitives: &[Primitive],
    tiles: &[MaterialTile],
) -> Result<(), String> {
    if receipts.is_empty() {
        return Ok(());
    }
    let index: HashMap<_, _> = primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut ids = HashSet::new();
    let mut geometry = HashSet::new();
    let valid = |receipt: &Receipt, ids: &mut HashSet<String>, shapes: &mut HashSet<[u64; 5]>| {
        if receipt.batt_mitre.is_some() {
            return (ids.insert(receipt.paint_source_id.clone())
                && mitred_corners::validate_batt(page, receipt, tiles))
            .then_some(());
        }
        let order = source_order(page, &receipt.paint_source_id)?;
        if receipt.batt_corner.is_some() {
            let f = batt_corner::short_frame(&receipt.outline)?;
            return (ids.insert(receipt.paint_source_id.clone())
                && shapes.insert(f.enclosure_key())
                && batt_corner::validate(page, receipt, &index, tiles))
            .then_some(());
        }
        let f = core(&receipt.outline)?;
        if !ids.insert(receipt.paint_source_id.clone())
            || !shapes.insert(f.enclosure_key())
            || !is_named_exterior_wall(&receipt.layer)
        {
            return None;
        }
        let selected: Vec<_> = receipt
            .face_source_ids
            .iter()
            .chain(&receipt.facing_source_ids)
            .map(|id| {
                let p = Pen::from_source(page, index.get(id.as_str())?, receipt.pen_width)?;
                (p.order > order && p.layer == receipt.layer).then_some(p)
            })
            .collect::<Option<_>>()?;
        let (faces, facings) = framing(&f, selected.into_iter())?;
        (faces.map(|p| p.id) == receipt.face_source_ids.each_ref().map(String::as_str)
            && facings.map(|p| p.id) == receipt.facing_source_ids.each_ref().map(String::as_str))
        .then_some(())
    };
    if receipts.len() <= MAX_RECEIPTS
        && receipts
            .iter()
            .all(|r| valid(r, &mut ids, &mut geometry).is_some())
    {
        return mitred_corners::validate(page, receipts);
    }
    Err("invalid native exterior white stock receipt".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> (Tracker, Vec<Primitive>, Rect) {
        let p = Point::new;
        let layer = "Exterior walls";
        let outline = [p(20., 20.), p(80., 20.), p(80., 30.), p(20., 30.)];
        let stock = Tracker {
            seeds: vec![Seed {
                order: 2,
                layer: layer.into(),
                outline,
            }],
            short: vec![],
            structural_pens: (2..=7).map(|i| (2 * i, 0.25)).collect(),
            mitre_paint: Default::default(),
            exhausted: false,
        };
        let pens = [
            (20., 20., 80.),
            (30., 20., 80.),
            (19., 19., 81.),
            (18., 18., 82.),
            (16., 16., 84.),
            (14., 14., 86.),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (y, lo, hi))| Primitive {
            id: format!("pdf:p1:path:{}:subpath:1", i + 2),
            layer: Some(layer.into()),
            stroke_width: Some(0.25),
            layer_category_override: None,
            shape: Shape::Line {
                start: p(lo, y),
                end: p(hi, y),
            },
        })
        .collect();
        let page = Rect {
            l: 0.,
            t: 0.,
            r: 100.,
            b: 100.,
        };
        (stock, pens, page)
    }

    #[test]
    fn exterior_white_stock_needs_the_same_layer_and_complete_facing() {
        let (tracker, mut ink, page) = example();
        let proof = tracker.finish(1, page, &[], &ink);
        assert_eq!(proof.len(), 1);
        assert!(validate(1, &proof, &ink, &[]).is_ok());
        ink[5].layer_category_override = Some(crate::layers::LayerCategory::Furniture);
        assert_eq!(tracker.finish(1, page, &[], &ink), proof);
        assert!(validate(1, &proof, &ink, &[]).is_ok());
        ink[5].layer_category_override = None;
        ink[5].layer = Some("Furniture".into());
        assert!(tracker.finish(1, page, &[], &ink).is_empty());
        assert!(validate(1, &proof, &ink, &[]).is_err());
        ink[5].layer = ink[0].layer.clone();
        ink[5].shape = Shape::Line {
            start: Point::new(22., 14.),
            end: Point::new(86., 14.),
        };
        assert!(tracker.finish(1, page, &[], &ink).is_empty());
    }

    #[test]
    fn exterior_white_stock_rejects_a_later_cover_over_either_witness() {
        let (tracker, ink, page) = example();
        for (t, b) in [(19., 22.), (13., 15.)] {
            let paint = Cover {
                order: 18,
                bounds: Rect {
                    l: 38.,
                    t,
                    r: 45.,
                    b,
                },
                eraser: false,
                box_seed: None,
            };
            assert!(tracker.finish(1, page, &[paint], &ink).is_empty());
            assert_eq!(
                tracker
                    .finish(1, page, &[Cover { order: 1, ..paint }], &ink)
                    .len(),
                1
            );
        }
    }

    #[test]
    fn one_inner_pen_can_use_the_measured_native_width() {
        let (tracker, mut ink, page) = example();
        ink[1].stroke_width = None;
        let receipts = tracker.finish(1, page, &[], &ink);
        assert_eq!(receipts.len(), 1);
        assert!(validate(1, &receipts, &ink, &[]).is_ok());
        let mut altered = receipts.clone();
        altered[0].pen_width *= 1.01;
        assert!(validate(1, &altered, &ink, &[]).is_err());
        ink[0].stroke_width = None;
        assert!(tracker.finish(1, page, &[], &ink).is_empty());
        assert!(validate(1, &receipts, &ink, &[]).is_err());
    }
}
