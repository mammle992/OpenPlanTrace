//! Recover only the wall between a backer's measured start and an opaque end mask.
#[path = "masked_facade_end/masked_facade_corner.rs"]
pub mod masked_facade_corner;

use super::super::{Cover, Event, Key, Mask, Pen, Point, Rect};
use super::{
    Frame, LocalPen, MaskProof, Sources, area_in, filled, length_intersection, local_rect,
    proof_pen, range, recorded, source_pen, unique,
};
use crate::model::{PageScan, Primitive};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

const MAX_RECEIPTS: usize = 32;
const MAX_SURVEY: usize = 16;
const MAX_WORK: usize = 2_000_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub paint_source_id: String,
    pub face_pens: [LocalPen; 2],
    pub backing_pens: [LocalPen; 2],
    pub masked_cap: LocalPen,
    pub opaque_mask: MaskProof,
    pub neutral_overlays: Vec<LocalPen>,
}

pub(crate) struct Verified {
    pub outline: [Point; 4],
    /// Upstream observation limit where independently visible backing begins.
    pub incomplete_backing_end: Point,
    /// White mask limit. The original structural cap lies inside the mask.
    pub mask_limited_end: Point,
}

#[derive(Clone, Copy)]
struct Pens {
    thin: [Pen; 2],
    thick: [Pen; 2],
    cap: Pen,
}

struct LocalStock {
    span: [f64; 2],
    outside: [f64; 2],
}

impl Pens {
    fn all(self) -> [Pen; 5] {
        [
            self.thin[0],
            self.thin[1],
            self.thick[0],
            self.thick[1],
            self.cap,
        ]
    }

    fn find(f: Frame, mask: Mask, ink: &[Pen]) -> Option<Self> {
        let [[cut, _], _] = range(mask.outline.map(|p| f.local(p)));
        let cap = unique(ink.iter().copied().filter(|&p| {
            let [[a, b], [lo, hi]] = f.pass(p);
            p.gray == 0.
                && f.eq(a, f.length)
                && f.eq(b, f.length)
                && (0.015..=0.08).contains(&(-lo / f.width))
                && f.eq(hi, f.width - lo)
                && (0.23..=0.48).contains(&(p.width / f.width))
        }))?;
        let [_, back] = f.pass(cap);
        let thin = |at| {
            unique(ink.iter().copied().filter(|&p| {
                p.gray == 0.
                    && (0.025..=0.22).contains(&(p.width / f.width))
                    && f.rail(p, at)
                        .is_some_and(|[a, b]| f.eq(a, f.bevel) && f.eq(b, f.length))
            }))
        };
        let full = unique(ink.iter().copied().filter(|&p| {
            p.gray == 0.
                && f.eq(p.width, cap.width)
                && f.rail(p, back[1])
                    .is_some_and(|[a, b]| f.eq(a, f.bevel) && f.eq(b, f.length))
        }))?;
        let partial = unique(ink.iter().copied().filter(|&p| {
            p.gray == 0.
                && f.eq(p.width, cap.width)
                && f.rail(p, back[0]).is_some_and(|[a, b]| {
                    a > f.bevel + f.width
                        && a <= f.bevel + 3. * f.width
                        && b >= cut - f.eps
                        && b <= f.length + f.eps
                        && cut - a >= 20. * f.width
                })
        }))?;
        let out = Self {
            thin: [thin(0.)?, thin(f.width)?],
            thick: [partial, full],
            cap,
        };
        out.verify(f, mask)?;
        Some(out)
    }

    fn verify(self, f: Frame, mask: Mask) -> Option<LocalStock> {
        let [top, bottom] = self.thin;
        let [back_top, back_bottom] = self.thick;
        let [[a, b], [lo, hi]] = f.pass(self.cap);
        if !f.eq(a, f.length)
            || !f.eq(b, f.length)
            || !f.eq(hi, f.width - lo)
            || !(0.015..=0.08).contains(&(-lo / f.width))
            || !(0.025..=0.22).contains(&(top.width / f.width))
            || !(0.23..=0.48).contains(&(self.cap.width / f.width))
            || !f.eq(top.width, bottom.width)
            || top.width > 0.45 * self.cap.width
            || !f.eq(back_top.width, self.cap.width)
            || !f.eq(back_bottom.width, self.cap.width)
            || self
                .all()
                .into_iter()
                .map(|p| p.key.0)
                .collect::<HashSet<_>>()
                .len()
                != 5
            || self.all().into_iter().any(|p| p.key.0 >= mask.key.0)
        {
            return None;
        }
        for (p, at) in [(top, 0.), (bottom, f.width), (back_bottom, hi)] {
            let [a, b] = f.rail(p, at)?;
            if !f.eq(a, f.bevel) || !f.eq(b, f.length) {
                return None;
            }
        }
        let mask_points = mask.outline.map(|p| f.local(p));
        let [[cut, end], [y0, y1]] = range(mask_points);
        let pad = self.cap.width * std::f64::consts::FRAC_1_SQRT_2;
        if cut <= f.bevel
            || f.length - cut < 2. * f.width
            || end < f.length + pad
            || y0 >= lo - pad
            || y1 <= hi + pad
            || ![cut, end].into_iter().all(|x| {
                [y0, y1].into_iter().all(|y| {
                    mask_points
                        .iter()
                        .any(|p| p.distance(Point::new(x, y)) <= f.eps)
                })
            })
        {
            return None;
        }
        let [start, stop] = f.rail(back_top, lo)?;
        if start <= f.bevel + f.width
            || start > f.bevel + 3. * f.width
            || stop < cut - f.eps
            || stop > f.length + f.eps
            || cut - start < 20. * f.width
        {
            return None;
        }
        Some(LocalStock {
            span: [start, cut],
            outside: [lo, hi],
        })
    }
}

fn local_outline(f: Frame, [a, b]: [f64; 2]) -> [Point; 4] {
    [
        f.world(a, f.width),
        f.world(b, f.width),
        f.world(b, 0.),
        f.world(a, 0.),
    ]
}

fn owned_survey(f: Frame, pens: Pens, s: &LocalStock, gray: &[Pen]) -> bool {
    if gray.len() > MAX_SURVEY {
        return false;
    }
    let thin = pens.thin[0].width;
    let thick = pens.cap.width;
    let [lo, _] = s.outside;
    let mut tail = s.span[0];
    let mut sum = 0.;
    let last = pens.all().into_iter().map(|p| p.key.0).max().unwrap_or(0);
    for &p in gray {
        let Some([a, b]) = f.rail(p, 0.) else {
            return false;
        };
        if p.key.0 <= last || !f.eq(p.width, thin) || !(0.45..=0.86).contains(&p.gray) {
            return false;
        }
        let a = a.max(s.span[0]);
        let b = b.min(s.span[1]);
        if a < tail - f.eps || b - a <= f.eps {
            return false;
        }
        tail = b;
        sum += b - a;
    }
    // The thin inner rail can be recolored. Its independent offset backer
    // must still have dark lanes on either side, and both far rails survive.
    let outer = -thin * 0.5 - (lo - thick * 0.5);
    let inner = lo + thick * 0.5 - thin * 0.5;
    (gray.is_empty() || outer.min(inner) >= 0.15 * thick) && sum <= 0.8 * (s.span[1] - s.span[0])
}

fn visibility(
    f: Frame,
    pens: Pens,
    stock: &LocalStock,
    mask: Mask,
    nearby: &[&Event],
    ink: &[Pen],
) -> Option<Vec<Pen>> {
    let earliest = pens.all().into_iter().map(|p| p.key.0 * 2).min()?;
    let [lo, hi] = stock.outside;
    let face_bands = [
        (pens.thin[0], 0.),
        (pens.thin[1], f.width),
        (pens.thick[0], lo),
        (pens.thick[1], hi),
    ];
    let positive = |a, b| length_intersection(a, b) > f.eps;
    let mut gray = vec![];
    for e in nearby {
        let [x, y] = local_rect(f, e.bounds);
        if !positive(x, stock.span) {
            continue;
        }
        let body = positive(y, [0., f.width]);
        let face = face_bands.into_iter().any(|(pen, at)| {
            e.order > 2 * pen.key.0 && positive(y, [at - pen.width * 0.5, at + pen.width * 0.5])
        });
        if !body && !face {
            continue;
        }
        match e.cover {
            Cover::Mask(m) if m.key == mask.key => {
                // The unmasked slab uses the native rectangular plane.
                let [[a, _], _] = range(m.outline.map(|p| f.local(p)));
                if a < stock.span[1] - f.eps {
                    return None;
                }
            }
            Cover::Stroke(p) if p.gray == 0. => {}
            Cover::Stroke(p) if e.order < earliest => {
                let [[a, b], [u, v]] = f.pass(p);
                if !p.layerless
                    || !(0.08..=0.72).contains(&p.gray)
                    || !f.eq(p.width, pens.thin[0].width)
                    || (b - a - v + u).abs() > 0.03 * f.width
                    || u < lo - 0.18 * f.width
                    || v > hi + 0.18 * f.width
                {
                    return None;
                }
            }
            Cover::Stroke(p) if ink.iter().any(|q| q.key == p.key) && gray.len() < MAX_SURVEY => {
                gray.push(p)
            }
            _ => return None,
        }
    }
    gray.sort_by(|a, b| f.pass(*a)[0][0].total_cmp(&f.pass(*b)[0][0]));
    owned_survey(f, pens, stock, &gray).then_some(gray)
}

pub(in super::super) fn derive(
    keys: &[Key],
    events: &[Event],
    primitives: &[Primitive],
    page: u32,
) -> Vec<Receipt> {
    collect(keys, events, primitives, page).unwrap_or_default()
}

fn collect(
    keys: &[Key],
    events: &[Event],
    primitives: &[Primitive],
    page: u32,
) -> Option<Vec<Receipt>> {
    if keys.is_empty() {
        return Some(vec![]);
    }
    let sources: Sources<'_> = primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut work = MAX_WORK;
    let mut out = BTreeMap::new();
    for &key in keys {
        let id = key.id(page);
        let Some(paint) = sources.get(id.as_str()).and_then(|p| filled(p)) else {
            continue;
        };
        let Some(f) = Frame::new(paint) else {
            continue;
        };
        work = work.checked_sub(events.len())?;
        let region = Rect::points(&[
            f.world(-2. * f.width, -2. * f.width),
            f.world(f.length + 4. * f.width, -2. * f.width),
            f.world(-2. * f.width, 3. * f.width),
            f.world(f.length + 4. * f.width, 3. * f.width),
        ])?;
        let nearby = events
            .iter()
            .filter(|e| e.order > 2 * key.0 && region.intersect(e.bounds).is_some())
            .collect::<Vec<_>>();
        let mut masks = nearby.iter().filter_map(|e| {
            let Cover::Mask(m) = e.cover else {
                return None;
            };
            let [[a, b], [lo, hi]] = range(m.outline.map(|p| f.local(p)));
            (a > f.bevel && a < f.length && b >= f.length && lo < 0. && hi > f.width).then_some(m)
        });
        let Some(mask) = masks.next() else {
            continue;
        };
        if masks.next().is_some() || sources.contains_key(mask.key.id(page).as_str()) {
            continue;
        }
        let ink = nearby
            .iter()
            .filter_map(|e| {
                let Cover::Stroke(p) = e.cover else {
                    return None;
                };
                let q = source_pen(
                    sources.get(p.key.id(page).as_str())?,
                    p.key,
                    p.width,
                    p.gray,
                )?;
                (p.layerless && q.points == p.points).then_some(p)
            })
            .collect::<Vec<_>>();
        work = work.checked_sub(
            nearby
                .len()
                .saturating_mul(1 + ink.len().min(MAX_SURVEY))
                .saturating_add(ink.len().saturating_mul(6)),
        )?;
        let Some(pens) = Pens::find(f, mask, &ink) else {
            continue;
        };
        let Some(stock) = pens.verify(f, mask) else {
            continue;
        };
        let Some(gray) = visibility(f, pens, &stock, mask, &nearby, &ink) else {
            continue;
        };
        let pen = |p| proof_pen(p, page);
        out.insert(
            key,
            Receipt {
                paint_source_id: id,
                face_pens: pens.thin.map(pen),
                backing_pens: pens.thick.map(pen),
                masked_cap: pen(pens.cap),
                opaque_mask: MaskProof {
                    source_id: mask.key.id(page),
                    outline: mask.outline,
                },
                neutral_overlays: gray.into_iter().map(pen).collect(),
            },
        );
        if out.len() > MAX_RECEIPTS {
            return None;
        }
    }
    Some(out.into_values().collect())
}

impl Receipt {
    /// A new wall cites the material and its independently measured sides.
    /// The masked cap and survey marks only belong to the visibility proof.
    pub(crate) fn placement_source_ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.paint_source_id.as_str()).chain(
            self.face_pens
                .iter()
                .chain(&self.backing_pens)
                .map(|p| p.source_id.as_str()),
        )
    }

    /// The hidden native cap remains retained evidence. Placement and graph
    /// consumers use `Verified`, which exposes only the two unresolved ends.
    pub(crate) fn retained_source_ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.paint_source_id.as_str()).chain(
            self.face_pens
                .iter()
                .chain(&self.backing_pens)
                .chain(std::iter::once(&self.masked_cap))
                .chain(&self.neutral_overlays)
                .map(|p| p.source_id.as_str()),
        )
    }
}

fn interpret(page: u32, r: &Receipt, sources: &Sources<'_>) -> Option<Verified> {
    if r.neutral_overlays.len() > MAX_SURVEY {
        return None;
    }
    let key = Key::from_id(&r.paint_source_id, page)?;
    let paint = filled(sources.get(r.paint_source_id.as_str())?)?;
    let f = Frame::new(paint)?;
    let mask_key = Key::from_id(&r.opaque_mask.source_id, page)?;
    if sources.contains_key(r.opaque_mask.source_id.as_str())
        || r.opaque_mask.outline.iter().any(|p| !p.finite())
    {
        return None;
    }
    let mut seen = HashSet::new();
    if r.retained_source_ids().any(|id| !seen.insert(id)) {
        return None;
    }
    let native = |p: &LocalPen, gray| {
        let q = recorded(sources, p, gray, page)?;
        (q.key.0 > key.0).then_some(q)
    };
    let pens = Pens {
        thin: [native(&r.face_pens[0], 0.)?, native(&r.face_pens[1], 0.)?],
        thick: [
            native(&r.backing_pens[0], 0.)?,
            native(&r.backing_pens[1], 0.)?,
        ],
        cap: native(&r.masked_cap, 0.)?,
    };
    let mask = Mask {
        key: mask_key,
        outline: r.opaque_mask.outline,
    };
    let stock = pens.verify(f, mask)?;
    let gray = r
        .neutral_overlays
        .iter()
        .map(|p| native(p, 0.75))
        .collect::<Option<Vec<_>>>()?;
    let [a, b] = stock.span;
    if !owned_survey(f, pens, &stock, &gray)
        || (area_in(paint, f, [stock.span, [0., f.width]]) - (b - a) * f.width).abs()
            > f.eps * f.width
    {
        return None;
    }
    Some(Verified {
        outline: local_outline(f, stock.span),
        incomplete_backing_end: f.world(a, f.width * 0.5),
        mask_limited_end: f.world(b, f.width * 0.5),
    })
}

pub(crate) fn verified(page: &PageScan, r: &Receipt) -> Option<Verified> {
    let sources = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    interpret(page.page_number, r, &sources)
}

pub(crate) fn validate(page: &PageScan) -> Result<(), String> {
    if page.masked_facade_ends.is_empty() {
        return Ok(());
    }
    let bad = || "invalid source-bounded masked facade end".to_owned();
    if page.masked_facade_ends.len() > MAX_RECEIPTS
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
    let mut previous = None;
    for r in &page.masked_facade_ends {
        let key = Key::from_id(&r.paint_source_id, page.page_number).ok_or_else(bad)?;
        if previous.is_some_and(|p| p >= key) || interpret(page.page_number, r, &sources).is_none()
        {
            return Err(bad());
        }
        previous = Some(key);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pen(id: u64, a: (f64, f64), b: (f64, f64), width: f64, gray: f64) -> Pen {
        Pen {
            key: Key(id, 1),
            points: [Point::new(a.0, a.1), Point::new(b.0, b.1)],
            width,
            gray,
            layerless: true,
        }
    }

    fn measured() -> (Frame, Pens, Mask) {
        let f = Frame::new(&[
            Point::new(0., 0.),
            Point::new(140., 0.),
            Point::new(140., 2.),
            Point::new(0.06, 2.),
        ])
        .unwrap();
        let pens = Pens {
            thin: [
                pen(3, (0.06, 0.), (140., 0.), 0.24, 0.),
                pen(4, (0.06, 2.), (140., 2.), 0.24, 0.),
            ],
            thick: [
                pen(5, (4.4, -0.06), (121., -0.06), 0.68, 0.),
                pen(6, (0.06, 2.06), (140., 2.06), 0.68, 0.),
            ],
            cap: pen(7, (140., -0.06), (140., 2.06), 0.68, 0.),
        };
        let mask = Mask {
            key: Key(16, 1),
            outline: [
                Point::new(110., -1.),
                Point::new(144., -1.),
                Point::new(144., 3.),
                Point::new(110., 3.),
            ],
        };
        (f, pens, mask)
    }

    #[test]
    fn visible_stock_uses_its_backer_start_and_white_mask_plane() {
        let (f, pens, mask) = measured();
        let found = Pens::find(f, mask, &pens.all()).unwrap();
        let proof = found.verify(f, mask).unwrap();
        assert_eq!(proof.span, [4.4, 110.]);
        let gray = pen(11, (6., 0.), (24., 0.), 0.24, 0.75);
        assert!(owned_survey(f, found, &proof, &[gray]));
        assert_eq!(local_outline(f, proof.span)[1], Point::new(110., 2.));
    }

    #[test]
    fn a_partial_mask_or_transverse_mark_does_not_certify_a_body() {
        let (f, pens, mut mask) = measured();
        let proof = pens.verify(f, mask).unwrap();
        let crossing = pen(11, (22., -1.), (22., 3.), 0.24, 0.75);
        assert!(!owned_survey(f, pens, &proof, &[crossing]));
        let hidden = Event {
            order: 48,
            bounds: Rect::points(&[Point::new(50., 0.2), Point::new(51., 1.8)]).unwrap(),
            cover: Cover::Other,
        };
        assert!(visibility(f, pens, &proof, mask, &[&hidden], &pens.all()).is_none());
        mask.outline[1].x = 139.;
        mask.outline[2].x = 139.;
        assert!(pens.verify(f, mask).is_none());
    }
}
