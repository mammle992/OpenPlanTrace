//! Two finite native stocks beside an attached symbol and a measured wall toe.
//!
//! Mount as a child of `masked_facade_end`. The previous facade receipt owns
//! its white cut and hidden cap. This leaf's projection stays upstream.
use super::super::super::{Cover, Event, Key, Mask, Pen, Point, Rect, rectangle};
use super::super::{
    Frame, LocalPen, Sources, area_in, filled, length_intersection, local_rect, proof_pen, range,
    recorded, source_pen, unique,
};
use super::{LocalStock, Pens, Receipt as FacadeReceipt, local_outline};
use crate::model::{PageScan, Primitive};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const MAX_RECEIPTS: usize = 16;
const MAX_WORK: usize = 2_000_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub facade_paint_source_id: String,
    pub stem_paint_source_id: String,
    pub attached_outline_source_id: String,
    /// Rough cap, exposed stem faces, original tail cap, and paired heavy turns.
    pub stem_pens: [LocalPen; 7],
    pub upstream_backer: LocalPen,
    /// Independently authored underside and two perpendicular returns.
    pub attached_pens: [LocalPen; 3],
    /// A native muted face stroke accepted on the existing facade receipt.
    pub muted_face_source_id: String,
}

pub(crate) struct Verified {
    pub existing_stem_outline: [Point; 4],
    pub existing_facade_outline: [Point; 4],
    pub stem_tail_outline: [Point; 4],
    pub facade_lead_outline: [Point; 4],
    /// Existing stem endpoint, original shared paint toe, and new lead axis.
    pub toe_path: [Point; 3],
    pub source_ids: Vec<String>,
}

struct Facade {
    frame: Frame,
    pens: Pens,
    stock: LocalStock,
    key: Key,
}

fn facade(r: &FacadeReceipt, sources: &Sources<'_>, number: u32) -> Option<Facade> {
    let key = Key::from_id(&r.paint_source_id, number)?;
    let f = Frame::new(filled(sources.get(r.paint_source_id.as_str())?)?)?;
    let p = |x: &LocalPen| recorded(sources, x, 0., number);
    let pens = Pens {
        thin: [p(&r.face_pens[0])?, p(&r.face_pens[1])?],
        thick: [p(&r.backing_pens[0])?, p(&r.backing_pens[1])?],
        cap: p(&r.masked_cap)?,
    };
    let mask = Mask {
        key: Key::from_id(&r.opaque_mask.source_id, number)?,
        outline: r.opaque_mask.outline,
    };
    let stock = pens.verify(f, mask)?;
    Some(Facade {
        frame: f,
        pens,
        stock,
        key,
    })
}

struct Stem {
    id: String,
    left: f64,
    opening: f64,
}

fn stem(f: Frame, id: &str, p: &Primitive) -> Option<Stem> {
    let outline = rectangle(filled(p)?)?;
    let points = outline.map(|p| f.local(p));
    let [[l, r], [a, b]] = range(points);
    if !f.eq(r, 0.)
        || !f.eq(l, -f.width)
        || !f.eq(b, f.width)
        || !(5. ..=16.).contains(&(-a / f.width))
        || ![l, r].into_iter().all(|x| {
            [a, b]
                .into_iter()
                .all(|y| points.iter().any(|p| p.distance(Point::new(x, y)) <= f.eps))
        })
    {
        return None;
    }
    Some(Stem {
        id: id.to_owned(),
        left: l,
        opening: a,
    })
}

#[derive(Clone, Copy)]
struct Needed {
    local: [Point; 2],
    width: f64,
}

impl Needed {
    fn new(a: (f64, f64), b: (f64, f64), width: f64) -> Self {
        Self {
            local: [Point::new(a.0, a.1), Point::new(b.0, b.1)],
            width,
        }
    }
    fn matches(self, f: Frame, p: Pen) -> bool {
        let [a, b] = p.points.map(|p| f.local(p));
        let [x, y] = self.local;
        p.gray == 0.
            && f.eq(p.width, self.width)
            && ((x.distance(a) <= f.eps && y.distance(b) <= f.eps)
                || (x.distance(b) <= f.eps && y.distance(a) <= f.eps))
    }
}

fn stem_needs(facade: &Facade, stem: &Stem) -> [Needed; 7] {
    let f = facade.frame;
    let offset = -facade.stock.outside[0];
    let t = facade.pens.thin[0].width;
    let h = facade.pens.cap.width;
    let x = stem.left;
    let y = stem.opening;
    [
        Needed::new((x - offset, y), (f.bevel, y), h),
        Needed::new((x, y), (x, f.width), t),
        Needed::new((0., y), (0., 0.), t),
        Needed::new((x, f.width), (0., f.width), t),
        Needed::new((x - offset, y), (x - offset, f.width + offset), h),
        Needed::new((f.bevel, y), (f.bevel, -offset), h),
        Needed::new(
            (x - offset, f.width + offset),
            (f.bevel, f.width + offset),
            h,
        ),
    ]
}

fn match_pens<const N: usize>(f: Frame, needs: [Needed; N], ink: &[Pen]) -> Option<[Pen; N]> {
    needs
        .into_iter()
        .map(|need| unique(ink.iter().copied().filter(|p| need.matches(f, *p))))
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()
}

struct Seat {
    interval: [f64; 2],
    depth: f64,
}

fn attached_seat(facade: &Facade, back: Pen) -> Option<[f64; 2]> {
    let f = facade.frame;
    let [lo, hi] = facade.stock.outside;
    let offset = -lo;
    if back.gray != 0. || !f.eq(back.width, facade.pens.cap.width) || !f.eq(f.bevel, offset) {
        return None;
    }
    let [a, b] = f.rail(back, lo)?;
    let limits = [b, facade.stock.span[0]];
    let end = facade.pens.thick[1]
        .points
        .map(|p| f.local(p))
        .into_iter()
        .min_by(|p, q| p.x.total_cmp(&q.x))?;
    (f.eq(a, f.bevel)
        && f.eq(end.x, f.bevel)
        && f.eq(end.y, hi)
        && (0.35..=1.2).contains(&((b - a) / f.width))
        && (0.8..=2.2).contains(&((limits[1] - limits[0]) / f.width)))
    .then_some(limits)
}

/// The symbol is corroborating outline geometry. Its paint contributes no
/// authority inside the original wall, including at the interrupted face.
fn attached_outline(f: Frame, limits: [f64; 2], p: &Primitive) -> Option<Seat> {
    let points = filled(p)?;
    if !(12..=32).contains(&points.len()) {
        return None;
    }
    let local = points
        .iter()
        .copied()
        .map(|p| f.local(p))
        .collect::<Vec<_>>();
    let [[a, b], [lo, hi]] = range(local.iter().copied());
    let [x, y] = limits;
    let run = y - x;
    if !f.eq(a, x) || !f.eq(b, y) || !f.eq(hi, 0.) || !(1.5..=2.5).contains(&(-lo / run)) {
        return None;
    }
    let own_edge = local
        .iter()
        .zip(local.iter().cycle().skip(1))
        .any(|(&u, &v)| {
            f.eq(u.y, 0.) && f.eq(v.y, 0.) && f.eq(u.x.min(v.x), x) && f.eq(u.x.max(v.x), y)
        });
    let middle = lo * 0.5;
    let inner = local
        .iter()
        .zip(local.iter().cycle().skip(1))
        .filter_map(|(&u, &v)| {
            ((u.y > middle) != (v.y > middle))
                .then(|| u.x + (v.x - u.x) * (middle - u.y) / (v.y - u.y))
        })
        .collect::<Vec<_>>();
    let narrowing = matches!(inner.as_slice(), [u,v] if
        u.min(*v)>x+0.15*run && u.max(*v)<y-0.15*run && (u-v).abs()>f.eps);
    (own_edge && narrowing && area_in(points, f, [[x, y], [0., f.width]]) <= f.eps * f.eps)
        .then_some(Seat {
            interval: limits,
            depth: -lo,
        })
}

fn matches_returns(facade: &Facade, seat: &Seat, attached: [Pen; 3], gray: Pen) -> bool {
    let f = facade.frame;
    let [face, a, b] = attached;
    let [x, y] = seat.interval;
    let thin = facade.pens.thin[0].width;
    if !Needed::new((x, 0.), (y, 0.), thin).matches(f, face)
        || !f.eq(gray.width, thin)
        || !(0.45..=0.86).contains(&gray.gray)
    {
        return false;
    }
    let Some([lo, hi]) = f.rail(gray, 0.) else {
        return false;
    };
    if lo > x - f.width || hi < y + f.width {
        return false;
    }
    let mut proven_depth = None;
    for (p, at) in [(a, x), (b, y)] {
        let [[u, v], [start, end]] = f.pass(p);
        let depth = -start;
        if !f.eq(u, at)
            || !f.eq(v, at)
            || !f.eq(end, 0.)
            || !f.eq(p.width, thin)
            || p.gray != 0.
            || !(0.055..=0.17).contains(&(depth / (y - x)))
            || depth >= 0.12 * seat.depth
            || depth - gray.width * 0.5 < 0.045 * f.width
            || proven_depth.is_some_and(|d| !f.eq(d, depth))
        {
            return false;
        }
        proven_depth = Some(depth);
    }
    true
}

fn search_returns(facade: &Facade, seat: &Seat, gray: Pen, ink: &[Pen]) -> Option<[Pen; 3]> {
    let f = facade.frame;
    let [x, y] = seat.interval;
    let w = facade.pens.thin[0].width;
    let face = unique(
        ink.iter()
            .copied()
            .filter(|p| Needed::new((x, 0.), (y, 0.), w).matches(f, *p)),
    )?;
    let one = |at| {
        unique(ink.iter().copied().filter(|&p| {
            let [[u, v], [lo, hi]] = f.pass(p);
            p.gray == 0.
                && f.eq(p.width, w)
                && f.eq(u, at)
                && f.eq(v, at)
                && f.eq(hi, 0.)
                && (0.055..=0.17).contains(&(-lo / (y - x)))
        }))
    };
    let proof = [face, one(x)?, one(y)?];
    matches_returns(facade, seat, proof, gray).then_some(proof)
}

fn muted(
    facade: &Facade,
    r: &FacadeReceipt,
    sources: &Sources<'_>,
    limits: [f64; 2],
    number: u32,
) -> Option<Pen> {
    let f = facade.frame;
    unique(r.neutral_overlays.iter().filter_map(|p| {
        let pen = recorded(sources, p, 0.75, number)?;
        let [a, b] = f.rail(pen, 0.)?;
        (a <= limits[0] - f.width && b >= limits[1] + f.width).then_some(pen)
    }))
}

fn stock_visibility(
    facade: &Facade,
    planes: [[f64; 2]; 2],
    after: Key,
    hatch_before: u64,
    gray: Pen,
    events: &[&Event],
) -> bool {
    let f = facade.frame;
    events.iter().all(|e| {
        let [x, y] = local_rect(f, e.bounds);
        if e.order <= after.0 * 2
            || length_intersection(x, planes[0]) <= f.eps
            || length_intersection(y, planes[1]) <= f.eps
        {
            return true;
        }
        match e.cover {
            Cover::Stroke(p) if p.gray == 0. && p.width <= facade.pens.cap.width + f.eps => true,
            Cover::Stroke(p) if p.key == gray.key => (0.45..=0.86).contains(&p.gray),
            Cover::Stroke(p) if planes[0][0] >= 0. && e.order < hatch_before => {
                let [[a, b], [lo, hi]] = f.pass(p);
                p.layerless
                    && (0.08..=0.72).contains(&p.gray)
                    && f.eq(p.width, facade.pens.thin[0].width)
                    && (b - a - hi + lo).abs() <= 0.03 * f.width
                    && lo >= -0.12 * f.width
                    && hi <= 1.12 * f.width
            }
            _ => false,
        }
    })
}

pub(in super::super::super) fn derive(
    facades: &[FacadeReceipt],
    events: &[Event],
    primitives: &[Primitive],
    polygon_paint_ids: &[String],
    number: u32,
) -> Vec<Receipt> {
    collect(facades, events, primitives, polygon_paint_ids, number).unwrap_or_default()
}

fn collect(
    old: &[FacadeReceipt],
    events: &[Event],
    primitives: &[Primitive],
    polygon_paint_ids: &[String],
    number: u32,
) -> Option<Vec<Receipt>> {
    if old.is_empty() || polygon_paint_ids.is_empty() {
        return Some(vec![]);
    }
    let src: Sources<'_> = primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut out = BTreeMap::new();
    let mut work = MAX_WORK;
    for r in old {
        let Some(ctx) = facade(r, &src, number) else {
            continue;
        };
        let f = ctx.frame;
        work = work.checked_sub(
            polygon_paint_ids
                .len()
                .saturating_add(events.len())
                .saturating_add(primitives.len()),
        )?;
        let Some(stem) = unique(polygon_paint_ids.iter().filter_map(|id| {
            let key = Key::from_id(id, number)?;
            (key.0 < ctx.key.0)
                .then(|| stem(f, id, src.get(id.as_str())?))
                .flatten()
        })) else {
            continue;
        };
        let region = Rect::points(
            &[-2. * f.width, ctx.stock.span[0] + 2. * f.width]
                .into_iter()
                .flat_map(|x| [stem.opening - f.width, 3. * f.width].map(|y| f.world(x, y)))
                .collect::<Vec<_>>(),
        )?;
        let stem_key = Key::from_id(&stem.id, number)?;
        let near = events
            .iter()
            .filter(|e| e.order > 2 * stem_key.0 && region.intersect(e.bounds).is_some())
            .collect::<Vec<_>>();
        let ink = near
            .iter()
            .filter_map(|e| {
                let Cover::Stroke(p) = e.cover else {
                    return None;
                };
                if e.order <= 2 * ctx.key.0 {
                    return None;
                }
                let src = src.get(p.key.id(number).as_str())?;
                src.stroke_width?;
                let q = source_pen(src, p.key, p.width, p.gray)?;
                (p.layerless && p.points == q.points).then_some(p)
            })
            .collect::<Vec<_>>();
        work = work.checked_sub(ink.len().saturating_mul(16).saturating_add(near.len()))?;
        let Some(stem_pens) = match_pens(f, stem_needs(&ctx, &stem), &ink) else {
            continue;
        };
        let Some((back, limit)) = unique(
            ink.iter()
                .copied()
                .filter_map(|p| Some((p, attached_seat(&ctx, p)?))),
        ) else {
            continue;
        };
        let Some(gray) = muted(&ctx, r, &src, limit, number) else {
            continue;
        };
        let Some((hardware, seat)) = unique(primitives.iter().filter_map(|p| {
            let key = Key::from_id(&p.id, number)?;
            (key.0 < ctx.key.0)
                .then(|| Some((&p.id, attached_outline(f, limit, p)?)))
                .flatten()
        })) else {
            continue;
        };
        let Some(attached_pens) = search_returns(&ctx, &seat, gray, &ink) else {
            continue;
        };
        if !stock_visibility(
            &ctx,
            [[f.bevel, ctx.stock.span[0]], [0., f.width]],
            ctx.key,
            2 * back.key.0.min(ctx.pens.thin[0].key.0),
            gray,
            &near,
        ) || !stock_visibility(
            &ctx,
            [[stem.left, 0.], [0., f.width]],
            stem_key,
            0,
            gray,
            &near,
        ) {
            continue;
        }
        let p = |pen| proof_pen(pen, number);
        out.insert(
            ctx.key,
            Receipt {
                facade_paint_source_id: r.paint_source_id.clone(),
                stem_paint_source_id: stem.id,
                attached_outline_source_id: hardware.clone(),
                stem_pens: stem_pens.map(p),
                upstream_backer: p(back),
                attached_pens: attached_pens.map(p),
                muted_face_source_id: gray.key.id(number),
            },
        );
        if out.len() > MAX_RECEIPTS {
            return None;
        }
    }
    Some(out.into_values().collect())
}

fn verify(page: &PageScan, r: &Receipt, src: &Sources<'_>) -> Option<Verified> {
    let num = page.page_number;
    let prior = unique(
        page.masked_facade_ends
            .iter()
            .filter(|q| q.paint_source_id == r.facade_paint_source_id),
    )?;
    let ctx = facade(prior, src, num)?;
    let f = ctx.frame;
    if !page
        .placement_polygon_paint_ids
        .as_ref()?
        .contains(&r.stem_paint_source_id)
    {
        return None;
    }
    let stem = stem(
        f,
        &r.stem_paint_source_id,
        src.get(r.stem_paint_source_id.as_str())?,
    )?;
    let stem_key = Key::from_id(&r.stem_paint_source_id, num)?;
    let hardware_key = Key::from_id(&r.attached_outline_source_id, num)?;
    if stem_key.0 >= ctx.key.0 || hardware_key.0 >= ctx.key.0 {
        return None;
    }
    let need = stem_needs(&ctx, &stem);
    let mut seen = HashSet::new();
    let mut certified = |p: &LocalPen| {
        let result = recorded(src, p, 0., num)?;
        (result.key.0 > ctx.key.0
            && seen.insert(result.key.0)
            && src.get(p.source_id.as_str())?.stroke_width.is_some())
        .then_some(result)
    };
    for (p, need) in r.stem_pens.iter().zip(need) {
        if !need.matches(f, certified(p)?) {
            return None;
        }
    }
    let back = certified(&r.upstream_backer)?;
    let limits = attached_seat(&ctx, back)?;
    let seat = attached_outline(f, limits, src.get(r.attached_outline_source_id.as_str())?)?;
    let gray = muted(&ctx, prior, src, limits, num)?;
    if gray.key.id(num) != r.muted_face_source_id {
        return None;
    }
    let attached = [
        certified(&r.attached_pens[0])?,
        certified(&r.attached_pens[1])?,
        certified(&r.attached_pens[2])?,
    ];
    if !matches_returns(&ctx, &seat, attached, gray) {
        return None;
    }
    let lead = [f.bevel, ctx.stock.span[0]];
    let fill = filled(src.get(r.facade_paint_source_id.as_str())?)?;
    if (area_in(fill, f, [lead, [0., f.width]]) - (lead[1] - lead[0]) * f.width).abs()
        > f.eps * f.width
    {
        return None;
    }
    let stem_outline = |a, b| {
        [
            f.world(stem.left, a),
            f.world(stem.left, b),
            f.world(0., b),
            f.world(0., a),
        ]
    };
    let source_ids = [
        &r.facade_paint_source_id,
        &r.stem_paint_source_id,
        &r.attached_outline_source_id,
        &r.muted_face_source_id,
    ]
    .into_iter()
    .cloned()
    .chain(
        r.stem_pens
            .iter()
            .chain(&r.attached_pens)
            .chain(std::iter::once(&r.upstream_backer))
            .map(|p| p.source_id.clone()),
    )
    .chain(prior.placement_source_ids().map(str::to_owned))
    .collect::<BTreeSet<_>>()
    .into_iter()
    .collect();
    Some(Verified {
        existing_stem_outline: stem_outline(stem.opening, 0.),
        existing_facade_outline: local_outline(f, ctx.stock.span),
        stem_tail_outline: stem_outline(0., f.width),
        facade_lead_outline: local_outline(f, lead),
        toe_path: [
            f.world(stem.left * 0.5, 0.),
            f.world(0., 0.),
            f.world(f.bevel, f.width * 0.5),
        ],
        source_ids,
    })
}

pub(crate) fn verified(page: &PageScan, r: &Receipt) -> Option<Verified> {
    let sources = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    verify(page, r, &sources)
}

pub(crate) fn validate(page: &PageScan) -> Result<(), String> {
    if page.masked_facade_corners.is_empty() {
        return Ok(());
    }
    let bad = || "invalid authored masked facade corner".to_owned();
    if page.masked_facade_corners.len() > MAX_RECEIPTS
        || !page.pdf_input.as_ref().is_some_and(|p| {
            matches!(
                p.route,
                crate::input::raster::PdfRoute::Vector | crate::input::raster::PdfRoute::Mixed
            )
        })
    {
        return Err(bad());
    }
    let sources = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut prev = None;
    for r in &page.masked_facade_corners {
        let key = Key::from_id(&r.facade_paint_source_id, page.page_number).ok_or_else(bad)?;
        if prev.is_some_and(|p| p >= key) || verify(page, r, &sources).is_none() {
            return Err(bad());
        }
        prev = Some(key);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Shape;

    fn pen(id: u64, a: (f64, f64), b: (f64, f64), width: f64, gray: f64) -> Pen {
        Pen {
            key: Key(id, 1),
            points: [Point::new(a.0, a.1), Point::new(b.0, b.1)],
            width,
            gray,
            layerless: true,
        }
    }

    fn case() -> (Facade, Primitive, Pen, [Pen; 3], Pen) {
        let f = Frame::new(&[
            Point::new(0., 0.),
            Point::new(140., 0.),
            Point::new(140., 2.),
            Point::new(0.06, 2.),
        ])
        .unwrap();
        let pens = Pens {
            thin: [
                pen(10, (0.06, 0.), (140., 0.), 0.24, 0.),
                pen(11, (0.06, 2.), (140., 2.), 0.24, 0.),
            ],
            thick: [
                pen(12, (4.4, -0.06), (121., -0.06), 0.68, 0.),
                pen(13, (0.06, 2.06), (140., 2.06), 0.68, 0.),
            ],
            cap: pen(14, (140., -0.06), (140., 2.06), 0.68, 0.),
        };
        let stock = LocalStock {
            span: [4.4, 110.],
            outside: [-0.06, 2.06],
        };
        let facade = Facade {
            frame: f,
            pens,
            stock,
            key: Key(8, 1),
        };
        let shape = Primitive {
            id: "example".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Polyline {
                closed: true,
                filled: true,
                points: [
                    (1.4, 0.),
                    (4.4, 0.),
                    (4.4, -0.26),
                    (3., -0.26),
                    (3., -5.74),
                    (4.4, -5.74),
                    (4.4, -6.),
                    (1.4, -6.),
                    (1.4, -5.74),
                    (2.8, -5.74),
                    (2.8, -0.26),
                    (1.4, -0.26),
                ]
                .into_iter()
                .map(|(x, y)| Point::new(x, y))
                .collect(),
            },
        };
        let back = pen(15, (0.06, -0.06), (1.4, -0.06), 0.68, 0.);
        let attached = [
            pen(16, (1.4, 0.), (4.4, 0.), 0.24, 0.),
            pen(17, (1.4, -0.26), (1.4, 0.), 0.24, 0.),
            pen(18, (4.4, 0.), (4.4, -0.26), 0.24, 0.),
        ];
        let gray = pen(20, (-1., 0.), (7., 0.), 0.24, 0.75);
        (facade, shape, back, attached, gray)
    }

    #[test]
    fn hardware_stays_outside_both_solid_stocks() {
        let (facade, mut shape, back, attached, gray) = case();
        let limits = attached_seat(&facade, back).unwrap();
        let seat = attached_outline(facade.frame, limits, &shape).unwrap();
        assert!(matches_returns(&facade, &seat, attached, gray));
        let Shape::Polyline { points, .. } = &mut shape.shape else {
            unreachable!()
        };
        points[0].y = 0.01;
        assert!(attached_outline(facade.frame, limits, &shape).is_none());
    }

    #[test]
    fn missing_or_short_return_cannot_confirm_the_seat() {
        let (facade, shape, back, mut attached, gray) = case();
        let limits = attached_seat(&facade, back).unwrap();
        let seat = attached_outline(facade.frame, limits, &shape).unwrap();
        assert!(search_returns(&facade, &seat, gray, &attached[..2]).is_none());
        attached[2].points[1].y = -0.12;
        assert!(!matches_returns(&facade, &seat, attached, gray));
    }

    #[test]
    fn unknown_later_paint_in_the_lead_suppresses_projecting_the_corner() {
        let (facade, _, back, _, gray) = case();
        let event = Event {
            order: 46,
            bounds: Rect::points(&[Point::new(1., 0.2), Point::new(2., 1.1)]).unwrap(),
            cover: Cover::Other,
        };
        assert!(!stock_visibility(
            &facade,
            [
                [facade.frame.bevel, facade.stock.span[0]],
                [0., facade.frame.width]
            ],
            facade.key,
            back.key.0 * 2,
            gray,
            &[&event],
        ));
    }
}
