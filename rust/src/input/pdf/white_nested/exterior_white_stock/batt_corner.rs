//! Capture short exterior stock between a window rebate and a painted mitre.
use super::{
    mitred_corners::{complementary, corner_square, mask},
    *,
};

const MAX_SHORT_PROOFS: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BattCorner {
    pub batt_source_id: String,
    pub triangles: [PaintedTriangle; 2],
}

pub(super) fn short_frame(outline: &[Point; 4]) -> Option<Frame> {
    let frame = Frame::new(*outline)?;
    let width = frame.length;
    let length = frame.width();
    if !(0.20..=0.95).contains(&(length / width)) {
        return None;
    }
    let axis = Point::new(-frame.axis.y, frame.axis.x);
    let center = frame.origin + frame.axis * (width * 0.5);
    let (mut a, mut b) = (
        center - axis * (length * 0.5),
        center + axis * (length * 0.5),
    );
    if (a.x, a.y) > (b.x, b.y) {
        std::mem::swap(&mut a, &mut b);
    }
    Some(Frame {
        origin: a,
        axis: (b - a).unit(),
        length,
        half: width * 0.5,
        eps: frame.eps,
    })
}

pub(crate) fn batt_body(tile: &MaterialTile) -> Option<([Point; 2], f64)> {
    let f = Frame::new(tile.outline)?;
    let width = f.width();
    (f.axis.cross(tile.repeat.unit()).abs() <= 1e-6
        && (width - tile.across.norm()).abs() <= width * 3e-5
        && f.length >= 2. * width)
        .then_some(([f.origin, f.origin + f.axis * f.length], width))
}

fn square(f: &Frame, tile: &MaterialTile) -> Option<([Point; 4], f64, bool)> {
    let (quad, eps) = corner_square(
        ([f.origin, f.origin + f.axis * f.length], f.width()),
        batt_body(tile)?,
    )?;
    let range = f.range(quad);
    let rough_at_start = range.x[0] >= f.length - eps;
    Some((quad, eps, rough_at_start))
}

pub(crate) fn outline(receipt: &Receipt, tile: &MaterialTile) -> Option<[Point; 4]> {
    let proof = receipt.batt_corner.as_ref()?;
    if tile.layer.as_deref()? != receipt.layer || tile.id != proof.batt_source_id {
        return None;
    }
    let (quad, eps, _) = square(&short_frame(&receipt.outline)?, tile)?;
    let [a, b] = &proof.triangles;
    complementary(mask(&quad, &a.points, eps)?, mask(&quad, &b.points, eps)?).then_some(quad)
}

fn match_pen(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-8 * a
}

fn side_frame<'a>(
    f: &Frame,
    pen: Pen<'a>,
    profile: f64,
    rough_at_start: bool,
) -> Option<(f64, f64, f64)> {
    let s = f.range(pen.ends);
    if s.y[1] - s.y[0] > f.eps || !pen.stored_width || !match_pen(profile, pen.width) {
        return None;
    }
    let x = if rough_at_start {
        s.x
    } else {
        [f.length - s.x[1], f.length - s.x[0]]
    };
    (x[0].abs() <= f.eps).then_some((x[1], s.y[0], s.y[0].abs() - f.half))
}

/// Independent thick ink closes the rough cap and extends beyond the inward
/// lining and outward finish. The solid only occupies the white rectangle.
fn evidence<'a>(
    f: &Frame,
    pens: &[Pen<'a>],
    rough_at_start: bool,
    work: &mut usize,
) -> Option<([Pen<'a>; 2], [Pen<'a>; 4])> {
    let station = if rough_at_start { 0. } else { f.length };
    let width = f.width();
    let mut faces = [None; 2];
    for &pen in pens {
        *work = work.checked_sub(1)?;
        let s = f.range(pen.ends);
        if pen.stored_width
            && (0.005..=0.12).contains(&(pen.width / width))
            && f.equal(s.x, [0., f.length])
            && (s.y[0].abs() - f.half).abs() <= f.eps
            && s.y[1] - s.y[0] <= f.eps
            && faces[usize::from(s.y[0] > 0.)].replace(pen).is_some()
        {
            return None;
        }
    }
    let faces = [faces[0]?, faces[1]?];
    let pen_width = faces[0].width;
    if !match_pen(pen_width, faces[1].width) {
        return None;
    }
    let mut proof = None;
    // Only consider the first authentic cap course where the two face and
    // lining parts meet inside the wall core. Cap strokes may extend into
    // the lining or shallow outside finish when authored as one operation.
    for &a in pens {
        *work = work.checked_sub(1)?;
        let sa = f.range(a.ends);
        if !a.stored_width
            || !match_pen(pen_width, a.width)
            || !f.equal(sa.x, [station, station])
            || sa.y[0] > -f.half + f.eps
            || sa.y[0] < -f.half - width * 0.75
            || sa.y[1].abs() > width * 0.25
        {
            continue;
        }
        for &b in pens {
            *work = work.checked_sub(1)?;
            let sb = f.range(b.ends);
            if !b.stored_width
                || !match_pen(pen_width, b.width)
                || !f.equal(sb.x, [station, station])
                || (sb.y[0] - sa.y[1]).abs() > f.eps
                || sb.y[1] < f.half - f.eps
                || sb.y[1] > f.half + width * 0.75
            {
                continue;
            }
            let lining_negative =
                sa.y[0] < -f.half - 0.1 * width && (sb.y[1] - f.half).abs() <= f.eps;
            let lining_positive =
                (sa.y[0] + f.half).abs() <= f.eps && sb.y[1] > f.half + 0.1 * width;
            if lining_negative == lining_positive {
                continue;
            }
            *work = work.checked_sub(pens.len().saturating_mul(2))?;
            let lining_at = if lining_negative { sa.y[0] } else { sb.y[1] };
            let lining = pens.iter().find(|&&p| {
                side_frame(f, p, pen_width, rough_at_start).is_some_and(|(run, offset, _)| {
                    (offset - lining_at).abs() <= f.eps && run >= f.length * 0.20
                })
            });
            let facing = pens.iter().find(|&&p| {
                side_frame(f, p, pen_width, rough_at_start).is_some_and(|(run, offset, depth)| {
                    (offset > 0.) == lining_negative
                        && (0.03 * width..=0.15 * width).contains(&depth)
                        && run >= f.length + 0.5 * width
                        && run <= f.length + 1.5 * width
                })
            });
            if let Some((lining, facing)) = lining.zip(facing) {
                let ids = [*lining, *facing, a, b];
                // Alternate identical strokes are common. Distinct physical
                // extents at the same cap remain ambiguous.
                if let Some(old) = proof {
                    let old: [Pen<'_>; 4] = old;
                    if old.iter().zip(ids).any(|(old, new)| {
                        let r = f.range(old.ends);
                        let s = f.range(new.ends);
                        !f.equal(r.x, s.x) || !f.equal(r.y, s.y)
                    }) {
                        return None;
                    }
                } else {
                    proof = Some(ids);
                }
            }
        }
    }
    Some((faces, proof?))
}

pub(super) fn capture(
    tracker: &Tracker,
    page: u32,
    bounds: Rect,
    covers: &[Cover],
    primitives: &[Primitive],
    tiles: &[MaterialTile],
) -> Option<Vec<Receipt>> {
    let triangles = tracker.mitre_paint.candidates();
    if triangles.len() < 2 {
        return Some(vec![]);
    }
    let mut work = WORK_LIMIT.checked_sub(primitives.len().saturating_add(tiles.len()))?;
    let ink: Vec<_> = primitives
        .iter()
        .filter_map(|p| {
            let width = *tracker.structural_pens.get(&source_order(page, &p.id)?)?;
            Pen::from_source(page, p, width)
        })
        .collect();
    let ink_index = Index::build(bounds, ink.iter().map(|p| Rect::points(&p.ends)), &mut work)?;
    let cover_index = Index::build(bounds, covers.iter().map(|p| Some(p.bounds)), &mut work)?;
    let mut result = Vec::new();
    let mut used = HashSet::new();
    for seed in &tracker.short {
        let f = short_frame(&seed.outline)?;
        work = work.checked_sub(tiles.len())?;
        let mut mates = tiles.iter().filter_map(|t| {
            (t.layer.as_ref()? == &seed.layer).then_some(())?;
            Some((t, square(&f, t)?))
        });
        let Some((mate, (quad, eps, rough_at_start))) = mates.next() else {
            continue;
        };
        if mates.next().is_some() {
            continue;
        }
        work = work.checked_sub(4 * triangles.len())?;
        let mut matching = triangles.iter().filter_map(|t| {
            (t.layer == seed.layer).then_some(())?;
            Some((t, mask(&quad, &t.points, eps)?))
        });
        let Some(((a, first), (b, second))) = matching.next().zip(matching.next()) else {
            continue;
        };
        if matching.next().is_some() || !complementary(first, second) {
            continue;
        }
        let rect = Rect::points(&seed.outline)?.union(Rect::points(&quad)?);
        let pad = 1.5 * f.width();
        let search = Rect {
            l: rect.l - pad,
            t: rect.t - pad,
            r: rect.r + pad,
            b: rect.b + pad,
        };
        let hits = ink_index.near(search, &mut work)?;
        work = work.checked_sub(hits.len())?;
        let local: Vec<_> = hits
            .into_iter()
            .map(|i| ink[i])
            .filter(|p| p.layer == seed.layer && p.order > seed.order)
            .collect();
        let Some((faces, facing)) = evidence(&f, &local, rough_at_start, &mut work) else {
            continue;
        };
        let hits = cover_index.near(rect, &mut work)?;
        work = work.checked_sub(hits.len().saturating_mul(2))?;
        let stock = f.range(seed.outline);
        let corner = f.range(quad);
        if hits.into_iter().any(|i| {
            let cover = covers[i];
            let extent = f.range(corners(cover.bounds));
            let bound = if cover.eraser { -f.eps } else { f.eps };
            cover.order > seed.order && extent.overlap(stock, bound)
                || cover.order > a.order.min(b.order)
                    && cover.order != a.order
                    && cover.order != b.order
                    && extent.overlap(corner, bound)
        }) {
            continue;
        }
        if result.len() >= MAX_SHORT_PROOFS
            || [seed.order, a.order, b.order]
                .iter()
                .any(|id| !used.insert(*id))
        {
            return None;
        }
        let id = |order| format!("pdf:p{page}:path:{}:subpath:1", order / 2);
        result.push(Receipt {
            paint_source_id: id(seed.order),
            layer: seed.layer.clone(),
            outline: seed.outline,
            pen_width: faces[0].width,
            face_source_ids: faces.map(|p| p.id.to_owned()),
            facing_source_ids: facing.map(|p| p.id.to_owned()),
            mitres: vec![],
            batt_corner: Some(BattCorner {
                batt_source_id: mate.id.clone(),
                triangles: [a, b].map(|t| PaintedTriangle {
                    source_id: id(t.order),
                    points: t.points,
                }),
            }),
            batt_mitre: None,
        });
    }
    Some(result)
}

pub(super) fn validate(
    page: u32,
    receipt: &Receipt,
    index: &HashMap<&str, &Primitive>,
    tiles: &[MaterialTile],
) -> bool {
    let valid = || {
        let order = source_order(page, &receipt.paint_source_id)?;
        let proof = receipt.batt_corner.as_ref()?;
        if !is_named_exterior_wall(&receipt.layer)
            || !receipt.mitres.is_empty()
            || !receipt.pen_width.is_finite()
            || receipt.pen_width <= 0.
        {
            return None;
        }
        let tile = tiles.iter().find(|t| t.id == proof.batt_source_id)?;
        outline(receipt, tile)?;
        let f = short_frame(&receipt.outline)?;
        let (_, _, rough_at_start) = square(&f, tile)?;
        let mut used = HashSet::from([receipt.paint_source_id.as_str()]);
        for t in &proof.triangles {
            source_order(page, &t.source_id)?;
            if !used.insert(&t.source_id) {
                return None;
            }
        }
        let mut selected = Vec::new();
        for id in receipt
            .face_source_ids
            .iter()
            .chain(&receipt.facing_source_ids)
        {
            let p = Pen::from_source(page, index.get(id.as_str())?, receipt.pen_width)?;
            if !used.insert(id) || p.order <= order || p.layer != receipt.layer {
                return None;
            }
            selected.push(p);
        }
        let (faces, facing) = evidence(&f, &selected, rough_at_start, &mut 100)?;
        (faces.map(|p| p.id) == receipt.face_source_ids.each_ref().map(String::as_str)
            && facing.map(|p| p.id) == receipt.facing_source_ids.each_ref().map(String::as_str))
        .then_some(())
    };
    valid().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_mitre_requires_exclusive_native_stock_and_a_visible_rough_cap() {
        let point = Point::new;
        let frame =
            short_frame(&[point(0., 0.), point(8., 0.), point(8., 5.), point(0., 5.)]).unwrap();
        let layer = "Exterior walls";
        let pen = |id: &'static str, a: Point, b: Point| Pen {
            id,
            layer,
            order: 8,
            width: 0.25,
            stored_width: true,
            ends: [a, b],
        };
        let mut pens = [
            pen("left", point(0., 0.), point(0., 5.)),
            pen("right", point(8., 0.), point(8., 5.)),
            pen("lining", point(-2., 0.), point(-2., 2.)),
            pen("facing", point(8.5, 0.), point(8.5, 13.)),
            pen("cap-a", point(-2., 0.), point(3., 0.)),
            pen("cap-b", point(3., 0.), point(8., 0.)),
        ];
        let test = |pens: &[Pen<'_>]| evidence(&frame, pens, true, &mut 1_000).is_some();
        assert!(test(&pens));
        assert!(!test(&pens[..5]));
        pens[5].ends[0] = point(3.1, 0.);
        assert!(!test(&pens));
        pens[5].ends[0] = point(3., 0.5);
        assert!(!test(&pens));
        assert!(evidence(&frame, &pens, false, &mut 1_000).is_none());
    }
}
