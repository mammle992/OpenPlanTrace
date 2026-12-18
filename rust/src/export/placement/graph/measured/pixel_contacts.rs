//! Topology only. Clipping a strip against the projection of a slightly
//! skewed wall can leave the two axes apart even where the scan is black.
//! Demand a continuous transverse band of original ink through the join.
use super::super::assembly::{LiningContact, apertures, intersects_aperture};
use super::{HashMap, PageScan, Point, Wall, on_segment, roundoff};
use crate::{
    input::raster::{RasterCoursePatch, parallel::Verified, solid},
    placement::{WallReason, raster_adaptive},
};

#[derive(Clone, Copy)]
struct Body<'a> {
    wall: &'a Wall,
    patch: &'a RasterCoursePatch,
}

fn supports(w: &Wall, strip: &Verified) -> bool {
    let eps = roundoff(w);
    (w.thickness - strip.width).abs() <= eps
        && w.source_ids == strip.images
        && [w.start, w.end]
            .into_iter()
            .all(|p| on_segment(p, strip.start, strip.end).0.distance(p) <= eps)
}

fn sample(patch: &RasterCoursePatch, x: u32, y: u32) -> Option<(u8, bool)> {
    let [l, t, r, b] = patch.bounds;
    if !(l..r).contains(&x) || !(t..b).contains(&y) {
        return None;
    }
    let i = ((y - t) * (r - l) + x - l) as usize;
    Some((*patch.luma.get(i)?, *patch.neutral_ink.get(i)?))
}

// Pixel-centre sweep of every row, including one inside each participant.
// The two crops can overlap. Missing or contradictory samples always fail.
fn continuous(patches: [&RasterCoursePatch; 2], a: Point, b: Point, gauge: f64) -> bool {
    let vertical = (a.y - b.y).abs() > (a.x - b.x).abs();
    let axes = |p: Point| if vertical { (p.y, p.x) } else { (p.x, p.y) };
    let (t0, c0) = axes(a);
    let (t1, c1) = axes(b);
    let half = 0.375 * gauge;
    if !a.finite()
        || !b.finite()
        || !(3.0..=256.).contains(&half)
        || !(1.0..=1024.).contains(&(t1 - t0).abs())
        || t0.min(t1) < 1.
    {
        return false;
    }
    for t in t0.min(t1).floor() as u32 - 1..=t0.max(t1).ceil() as u32 {
        let fraction = ((t as f64 + 0.5 - t0) / (t1 - t0)).clamp(0., 1.);
        let center = c0 + fraction * (c1 - c0);
        if center < half {
            return false;
        }
        let low = (center - half - 0.5).ceil() as u32;
        let high = (center + half - 0.5).floor() as u32;
        let mut hits = 0;
        for c in low..=high {
            let (x, y) = if vertical { (c, t) } else { (t, c) };
            let [one, two] = patches.map(|p| sample(p, x, y));
            if one.is_some() && two.is_some() && one != two {
                return false;
            }
            let Some((value, neutral)) = one.or(two) else {
                return false;
            };
            if neutral && value <= 105 {
                hits += 1;
            } else if (c as f64 + 0.5 - center).abs() <= half / 3. {
                return false;
            }
        }
        if hits * 10 < 9 * (high - low + 1) {
            return false;
        }
    }
    true
}

fn meets(
    stem: Body<'_>,
    tip: Point,
    other: Point,
    host: Body<'_>,
    scale: Point,
    open: &[[Point; 2]],
) -> Option<Point> {
    let w = stem.wall;
    let h = host.wall;
    let eps = roundoff(w).max(roundoff(h));
    let out = (tip - other).unit();
    let axis = (h.end - h.start).unit();
    // Up to about three degrees of scanning skew. An exact face contact
    // is already handled by the earlier direct-contact rule.
    if axis.dot(out).abs() > 0.05 {
        return None;
    }
    let (hit, _) = on_segment(tip, h.start, h.end);
    let depth = hit.distance(tip);
    let gap = depth - h.thickness * 0.5;
    let gauge = w.thickness.min(h.thickness);
    if gap <= eps
        || gap > gauge
        || (hit - tip).dot(out) <= 0.
        || hit.distance(h.start).min(hit.distance(h.end)) < 0.4 * w.thickness
        || !w
            .source_ids
            .iter()
            .any(|id| h.source_ids.binary_search(id).is_ok())
    {
        return None;
    }
    let normal = (hit - tip).unit();
    if intersects_aperture(
        open,
        (tip + hit) * 0.5,
        axis,
        normal,
        w.thickness * 0.5 + eps,
        depth * 0.5 + eps,
    ) {
        return None;
    }
    let pixel = |p: Point| Point::new(p.x * scale.x, p.y * scale.y);
    continuous(
        [stem.patch, host.patch],
        pixel(tip),
        pixel(hit),
        gauge * scale.x.min(scale.y),
    )
    .then_some(hit)
}

// Reject a third wall in the swept core. Expanding the test rectangle by
// its half-thickness conservatively covers skewed and square-ended strips.
fn blocks(a: Point, b: Point, gauge: f64, wall: &Wall) -> bool {
    let d = (b - a).unit();
    let r = wall.thickness * 0.5;
    wall.curve.is_some()
        || intersects_aperture(
            &[[wall.start, wall.end]],
            (a + b) * 0.5,
            d,
            Point::new(-d.y, d.x),
            a.distance(b) * 0.5 + r,
            gauge * 0.375 + r,
        )
}

pub(super) fn contacts<'a>(
    page: &'a PageScan,
    walls: &HashMap<&'a str, &'a Wall>,
) -> Vec<LiningContact<'a>> {
    let Some(info) = page.pdf_input.as_ref() else {
        return vec![];
    };
    if info.raster_solid_strips.is_empty() || walls.len() > 4096 {
        return vec![];
    }
    let Ok(proofs) = solid::verify(info, &page.primitives, [page.width, page.height]) else {
        return vec![];
    };
    let scale = Point::new(
        info.render_width as f64 / page.width,
        info.render_height as f64 / page.height,
    );
    let mut active = vec![];
    for (wall, decision) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if !walls.contains_key(wall.id.as_str())
            || !raster_adaptive::is_stock(wall)
            || decision.wall_id != wall.id
            || decision.reason != WallReason::SourceBoundedRasterSolid
            || wall.curve.is_some()
            || wall.requires_review
        {
            continue;
        }
        let mut matching = proofs
            .iter()
            .zip(&info.raster_solid_strips)
            .filter(|(p, _)| supports(wall, p));
        if let Some((_, receipt)) = matching.next()
            && matching.next().is_none()
        {
            active.push(Body {
                wall,
                patch: &receipt.patch,
            });
        }
    }
    if active.len() < 2 || active.len() > 512 {
        return vec![];
    }
    let mut open = apertures(page);
    open.extend(
        page.frame_axis
            .iter()
            .map(|frame| [frame.opening.start, frame.opening.end]),
    );
    if open.len().saturating_mul(active.len()) > 1_000_000 {
        return vec![];
    }
    let mut budget = 8_000_000usize;
    let pixel_scale = scale.x.min(scale.y);
    let mut out = vec![];
    for &stem in &active {
        let w = stem.wall;
        for (tip, other) in [(w.start, w.end), (w.end, w.start)] {
            let mut candidate = None;
            for &body in &active {
                let host = body.wall;
                if host.id == w.id {
                    continue;
                }
                let gauge = w.thickness.min(host.thickness);
                let reach = host.thickness * 0.5 + gauge;
                if on_segment(tip, host.start, host.end).0.distance(tip) > reach {
                    continue;
                }
                let span = (reach * scale.x.max(scale.y)).ceil().min(1024.) as usize + 4;
                let width = (gauge * pixel_scale).ceil().min(1024.) as usize + 2;
                let Some(left) = budget.checked_sub(open.len() + span * width) else {
                    return vec![];
                };
                budget = left;
                if let Some(p) = meets(stem, tip, other, body, scale, &open)
                    && candidate.replace((host, p)).is_some()
                {
                    candidate = None;
                    break;
                }
            }
            let Some((host, p)) = candidate else {
                continue;
            };
            let Some(left) = budget.checked_sub(walls.len()) else {
                return vec![];
            };
            budget = left;
            if walls.values().any(|other| {
                other.id != w.id
                    && other.id != host.id
                    && blocks(tip, p, w.thickness.min(host.thickness), other)
            }) {
                continue;
            }
            let mut sources = w
                .source_ids
                .iter()
                .chain(&host.source_ids)
                .map(String::as_str)
                .collect::<Vec<_>>();
            sources.sort_unstable();
            sources.dedup();
            out.push(LiningContact {
                ends: [tip, p],
                walls: [&w.id, &host.id],
                sources,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyEvidence;

    fn ink(bounds: [u32; 4]) -> RasterCoursePatch {
        let [l, t, r, b] = bounds;
        let n = ((r - l) * (b - t)) as usize;
        RasterCoursePatch {
            bounds,
            luma: vec![10; n],
            neutral_ink: vec![true; n],
        }
    }

    fn axis(a: Point, b: Point) -> Wall {
        Wall {
            id: String::new(),
            page: 1,
            start: a,
            end: b,
            thickness: 12.,
            curve: None,
            body: BodyEvidence::ParallelFaces,
            source_ids: vec!["image".into()],
            requires_review: false,
        }
    }

    #[test]
    fn through_ink_must_be_observed_even_between_adjacent_crops() {
        let a = Point::new(24., 21.);
        let b = Point::new(24., 34.);
        let upper = ink([10, 12, 38, 28]);
        let lower = ink([10, 28, 38, 40]);
        assert!(continuous([&upper, &lower], a, b, 12.));
        assert!(continuous([&lower, &upper], b, a, 12.));
        assert!(!continuous([&upper, &ink([10, 29, 38, 40])], a, b, 12.));
        let mut damaged = lower.clone();
        // An opening drawn with a fine central rail still has white sides.
        damaged.luma[..28].fill(255);
        damaged.luma[13..15].fill(10);
        assert!(!continuous([&upper, &damaged], a, b, 12.));
        let mut conflict = ink([10, 27, 38, 40]);
        conflict.luma[12] = 11;
        assert!(!continuous([&upper, &conflict], a, b, 12.));
        let mut color = lower;
        color.neutral_ink[14] = false;
        assert!(!continuous([&upper, &color], a, b, 12.));
    }

    #[test]
    fn clipped_corner_and_tee_connect_only_to_a_supported_shared_face() {
        let patch = ink([0, 0, 140, 140]);
        let stem = axis(Point::new(12., 48.), Point::new(51., 49.));
        let host = axis(Point::new(60., 12.), Point::new(60., 90.));
        let contact = |w: &Wall, h: &Wall, open: &[[Point; 2]]| {
            meets(
                Body {
                    wall: w,
                    patch: &patch,
                },
                w.end,
                w.start,
                Body {
                    wall: h,
                    patch: &patch,
                },
                Point::new(1., 1.),
                open,
            )
        };
        let join = Point::new(60., 49.);
        assert!(contact(&stem, &host, &[]).unwrap().distance(join) < 1e-9);
        assert!(blocks(
            stem.end,
            join,
            12.,
            &axis(Point::new(55., 30.), Point::new(55., 75.))
        ));
        assert!(!blocks(
            stem.end,
            join,
            12.,
            &axis(Point::new(55., 70.), Point::new(55., 104.))
        ));
        let corner = axis(Point::new(60., 43.), host.end);
        assert!(contact(&stem, &corner, &[]).is_some());
        let beyond = axis(Point::new(60., 50.), host.end);
        assert!(contact(&stem, &beyond, &[]).is_none());
        let distant = axis(Point::new(80., 15.), Point::new(80., 100.));
        assert!(contact(&stem, &distant, &[]).is_none());
        assert!(
            contact(
                &stem,
                &host,
                &[[Point::new(56., 14.), Point::new(56., 55.)]]
            )
            .is_none()
        );
        let mut other_image = host.clone();
        other_image.source_ids = vec!["other".into()];
        assert!(contact(&stem, &other_image, &[]).is_none());
        let backwards = axis(stem.end, stem.start);
        assert!(contact(&backwards, &host, &[]).is_none());
    }

    #[test]
    fn only_matching_final_axes_can_borrow_a_receipt() {
        let mut wall = axis(Point::new(50., 12.), Point::new(50., 76.));
        let proof = Verified {
            start: Point::new(50., 8.),
            end: Point::new(50., 77.),
            width: 12.,
            images: vec!["image".into()],
            support: vec![],
        };
        assert!(supports(&wall, &proof));
        wall.start.x += 0.01;
        assert!(!supports(&wall, &proof));
        wall.start = Point::new(50., 7.);
        assert!(!supports(&wall, &proof));
        wall.start = proof.start;
        wall.thickness = 13.;
        assert!(!supports(&wall, &proof));
    }
}
