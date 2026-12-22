//! A small monochrome outline can split into disconnected L shapes after
//! erasure. Require four measured sides and an independent outer face at
//! an interrupted return. Neither an erased span nor one face becomes a wall.
use super::{
    BandIndex, PageScan, PdfRoute, PlacementExtent, Rail, Shape, WallDecision, WallReason,
    WallStatus, is_raster,
};
mod contacts;
pub(crate) use contacts::{network_scale, network_turn};

fn verify(rails: &mut [(Rail, f64)], faces: &[Rail], px: f64) -> Option<()> {
    let width = rails.iter().map(|r| r.1).fold(0., f64::max);
    let mut bounds = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    for &(r, t) in rails.iter() {
        if t < width * 0.76 || r.len() < 5. * t {
            return None;
        }
        let span = &mut bounds[(!r.v) as usize];
        span[0] = span[0].min(r.c);
        span[1] = span[1].max(r.c);
    }
    let lengths = bounds.map(|[a, b]| b - a);
    if lengths[0].min(lengths[1]) < 10. * width || lengths[0].max(lengths[1]) < 22. * width {
        return None;
    }
    let mut witnessed = false;
    let mut matched = 0;
    for v in [false, true] {
        let [lo, hi] = bounds[v as usize];
        for (side, c) in bounds[(!v) as usize].into_iter().enumerate() {
            let mut lane: Vec<_> = rails
                .iter_mut()
                .filter(|(r, _)| r.v == v && (r.c - c).abs() <= px)
                .collect();
            lane.sort_by(|a, b| a.0.lo.total_cmp(&b.0.lo));
            let single = lane.len() == 1;
            matched += lane.len();
            if lane.len() > 2 || lane.iter().map(|r| r.0.len()).sum::<f64>() < (hi - lo) * 0.6 {
                return None;
            }
            let mut previous = None;
            for (r, t) in lane {
                if r.lo < lo - width * 0.5 - px || r.hi > hi + width * 0.5 + px {
                    return None;
                }
                let left = r.lo > lo + px * 1.1;
                let right = r.hi < hi - px * 1.1;
                // Each paired strip must reach an actual return. A free
                // tip faces either the next strip or a single outer rail.
                if left && right {
                    return None;
                }
                let gap = |d: f64| d >= width * 2. && d <= width * 12.;
                if let Some(last) = previous {
                    if !gap(r.lo - last) {
                        return None;
                    }
                }
                previous = Some(r.hi);
                if single && (left || right) {
                    let outer = c + if side == 0 { -*t * 0.5 } else { *t * 0.5 };
                    let witness = faces.iter().any(|f| {
                        f.v == v
                            && (f.c - outer).abs() <= px
                            && f.len() >= 2. * width
                            && if left {
                                gap(r.lo - f.hi) && (f.lo - lo).abs() <= px
                            } else {
                                gap(f.lo - r.hi) && (f.hi - hi).abs() <= px
                            }
                    });
                    if !witness {
                        return None;
                    }
                    witnessed = true;
                }
                // One sampled endpoint plus half a pixel of resampling
                // uncertainty. At a return the paired centerline has only
                // half-pixel uncertainty. Keep the inward bound and let the
                // actual body overlap establish a turn, without extending ink.
                r.lo = if left {
                    r.lo + 1.5 * px
                } else {
                    r.lo.max(lo + 0.5 * px)
                };
                r.hi = if right {
                    r.hi - 1.5 * px
                } else {
                    r.hi.min(hi - 0.5 * px)
                };
            }
        }
    }
    (matched == rails.len() && witnessed).then_some(())
}

pub(crate) fn recover(page: &PageScan, ds: &mut [WallDecision]) {
    recover_outline(page, ds, false);
}

pub(crate) fn recover_return(page: &PageScan, ds: &mut [WallDecision]) {
    if page.walls.iter().any(|w| {
        w.source_ids
            .iter()
            .any(|id| id.starts_with("raster:trace:return:"))
    }) {
        recover_outline(page, ds, true);
    }
}

fn recover_outline(page: &PageScan, ds: &mut [WallDecision], returns: bool) {
    let Some(info) = page.pdf_input.as_ref() else {
        return;
    };
    if info.route != PdfRoute::Raster
        || !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || !(4..=8).contains(&ds.len())
        || ds.len() != page.walls.len()
        || ds.len() != info.bands.len()
        || !page.objects.is_empty()
        || !page.openings.is_empty()
        || info.vector_primitive_count != 0
        || page.primitives.len() > 256
        || page.withheld_walls.iter().flatten().next().is_some()
    {
        return;
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    let index = BandIndex::new(info);
    let mut rails = Vec::new();
    let mut ids = Vec::new();
    let mut extra = None;
    for (i, (w, d)) in page.walls.iter().zip(ds.iter()).enumerate() {
        if !is_raster(w)
            || d.placement_extent.is_some()
            || !matches!(
                (d.status, d.reason),
                (WallStatus::Ready, WallReason::ConnectedRasterMaterialFaces)
                    | (WallStatus::Review, WallReason::RasterFacesNeedReview)
            )
            || (w.start.x != w.end.x && w.start.y != w.end.y)
        {
            return;
        }
        let Some(b) = index.get(w) else { return };
        if returns
            && b.face_source_ids
                .iter()
                .all(|id| id.starts_with("raster:trace:return:"))
        {
            if extra.is_some()
                || b.face_source_ids != ["raster:trace:return:1", "raster:trace:return:2"]
                || w.id != d.wall_id
                || w.source_ids.len() != 2
                || !d.opening_ids.is_empty()
                || d.reason != WallReason::RasterFacesNeedReview
                || b.hatch.is_some()
                || b.width_pixels < 10.
                || b.dark_fraction != 1.
                || b.mean_luma > 64.
                || b.boundary_coverage != [1., 1.]
                || b.start != w.start
                || b.end != w.end
                || b.thickness != w.thickness
                || !(2. ..=5.).contains(&(w.start.distance(w.end) / w.thickness))
            {
                return;
            }
            extra = Some(i);
            ids.extend(b.face_source_ids.iter().cloned());
            continue;
        }
        if b.hatch.is_some()
            || b.width_pixels < 10.
            || b.dark_fraction < 0.985
            || b.mean_luma > 64.
            || (b.mean_luma - info.bands[0].mean_luma).abs() > 10.
            || b.boundary_coverage.iter().any(|&v| v < 0.95)
            || b.face_source_ids
                .iter()
                .any(|s| !s.starts_with("raster:face:"))
        {
            return;
        }
        ids.extend(b.face_source_ids.iter().cloned());
        rails.push((Rail::new(w.start, w.end), w.thickness));
    }
    let mut faces = Vec::new();
    for p in &page.primitives {
        if let Shape::Line { start, end } = p.shape {
            if p.id.starts_with("raster:face:") && !ids.contains(&p.id) {
                faces.push(Rail::new(start, end));
                ids.push(p.id.clone());
            }
        }
    }
    if faces.len() > 4 || rails.len() < 4 || verify(&mut rails, &faces, px).is_none() {
        return;
    }
    if let Some(i) = extra {
        let w = &page.walls[i];
        let mut r = Rail::new(w.start, w.end);
        let host_low = if r.v {
            w.end.y < w.start.y
        } else {
            w.end.x < w.start.x
        };
        let (host, free) = if host_low { (r.lo, r.hi) } else { (r.hi, r.lo) };
        // The original free rail, the opposed jamb and the actual host all
        // remain independently necessary on replay.
        let witnessed = faces.iter().any(|f| {
            f.v == r.v
                && ((r.c - f.c).abs() - 0.5 * w.thickness).abs() <= px
                && (if host_low { f.lo } else { f.hi } - host).abs() <= px
                && ((if host_low { f.hi - free } else { free - f.lo }) - 3. * px).abs() <= 0.01 * px
        });
        let mut turns = rails.iter().filter(|(s, _)| {
            s.v != r.v
                && (s.c - host).abs() <= px
                && (s.lo - r.c).abs().min((s.hi - r.c).abs()) <= 1.5 * px
        });
        let Some(&(seat, gauge)) = turns.next() else {
            return;
        };
        if turns.next().is_some() {
            return;
        }
        let Some(trace) = index.get(w) else {
            return;
        };
        // Compare with the actual strip across the opening. A long face
        // elsewhere on the page has a different proportion of edge pixels.
        let opposing = rails
            .iter()
            .zip(page.walls.iter().enumerate().filter(|(k, _)| *k != i))
            .any(|((s, t), (_, peer))| {
                s.v == r.v
                    && (s.c - r.c).abs() <= px
                    && (*t - w.thickness).abs() <= px
                    && index
                        .get(peer)
                        .is_some_and(|b| (b.mean_luma - trace.mean_luma).abs() <= 10.)
                    && (2. ..=13.).contains(
                        &((if host_low { s.lo - free } else { free - s.hi }) / w.thickness),
                    )
            });
        if !witnessed || !opposing {
            return;
        }
        // A single free rail can terminate beyond the perpendicular axis
        // by a sampling cell. Stay inside the common corner and retain the
        // host's narrower gauge when an antialiased edge thickens this cap.
        if host_low {
            r.lo = r.lo.max(seat.c + 0.75 * px);
        } else {
            r.hi = r.hi.min(seat.c - 0.75 * px);
        }
        let t = w.thickness.min(gauge - 0.5 * px);
        if t <= 0. || r.len() <= t {
            return;
        }
        rails.insert(i, (r, t));
    }
    ids.sort();
    ids.dedup();
    for ((w, d), (r, t)) in page.walls.iter().zip(ds).zip(rails) {
        let (mut start, mut end) = (r.point(r.lo), r.point(r.hi));
        if w.start.x > w.end.x || w.start.y > w.end.y {
            std::mem::swap(&mut start, &mut end);
        }
        d.status = WallStatus::Ready;
        d.reason = WallReason::SourceBoundedRasterPerimeter;
        d.support_source_ids.clone_from(&ids);
        if w.start != start || w.end != end {
            d.placement_extent = Some(PlacementExtent {
                start,
                end,
                thickness: Some(t),
                source_ids: ids.clone(),
            });
        }
    }
}

pub(crate) fn perimeter(page: &PageScan) -> bool {
    page.openings.is_empty()
        && (4..=8).contains(&page.walls.len())
        && page.placement_decisions.as_ref().is_some_and(|ds| {
            ds.len() == page.walls.len()
                && ds.iter().all(|d| {
                    d.status == WallStatus::Ready
                        && d.reason == WallReason::SourceBoundedRasterPerimeter
                })
        })
}

/// Projecting the overlap midpoint onto each axis leaves two dangling
/// ends inside an L turn. Intersect the *end planes* instead. Both tips
/// must be within sampling tolerance of the other's axis, and the elbow
/// must belong to both bodies. The two links then stay inside their own
/// measured end faces by construction.
pub(crate) fn terminal_turn(
    a: &super::Wall,
    b: &super::Wall,
    px: f64,
) -> Option<(super::Point, [super::Point; 2])> {
    let aa = Rail::new(a.start, a.end);
    let bb = Rail::new(b.start, b.end);
    if aa.v == bb.v {
        return None;
    }
    let tip = |r: Rail, cross: f64, width: f64| {
        let limit = (1.1 * px).min(width * 0.5);
        match ((r.lo - cross).abs() <= limit, (r.hi - cross).abs() <= limit) {
            (true, false) => Some(r.lo),
            (false, true) => Some(r.hi),
            _ => None,
        }
    };
    let x = tip(aa, bb.c, b.thickness)?;
    let y = tip(bb, aa.c, a.thickness)?;
    let turn = if aa.v {
        super::Point::new(y, x)
    } else {
        super::Point::new(x, y)
    };
    Some((turn, [aa.point(x), bb.point(y)]))
}

/// The measured contact was constructed from the two clipped solids, not
/// the original observations. Reuse it only as a logical link. In particular
/// this exception to the bounded-host rule cannot supply a corner polygon.
pub(crate) fn measured_turn(
    page: &PageScan,
    joint: &crate::placement::stroked::CornerJoint,
) -> bool {
    if joint.adds_material || joint.contact_points.is_none() {
        return false;
    }
    if perimeter(page) {
        return true;
    }
    // Rim bounds change only the exposed cap. Preserve measured contacts
    // on the opposite end of that same wall, never inferred gap fillers.
    let Some(ds) = page
        .placement_decisions
        .as_ref()
        .filter(|ds| ds.len() <= 64)
    else {
        return false;
    };
    let mut rim = false;
    for id in &joint.wall_ids {
        let Some(d) = ds
            .iter()
            .find(|d| d.wall_id == *id && d.status == WallStatus::Ready)
        else {
            return false;
        };
        match d.reason {
            WallReason::SourceBoundedRasterRim => rim = true,
            WallReason::ConnectedRasterMaterialFaces => {}
            _ => return false,
        }
    }
    rim
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rail(v: bool, c: f64, lo: f64, hi: f64) -> Rail {
        Rail { v, c, lo, hi }
    }
    fn outline() -> [(Rail, f64); 5] {
        [
            (rail(false, 20., 0., 75.), 10.),
            (rail(false, 20., 125., 325.), 10.),
            (rail(false, 150., 0., 235.), 10.),
            (rail(true, 0., 20., 150.), 10.),
            (rail(true, 320., 20., 150.), 10.),
        ]
    }
    #[test]
    fn measured_returns_clip_tips_without_crossing_interruptions() {
        for transpose in [false, true] {
            let mut walls = outline();
            for (r, _) in &mut walls {
                r.v ^= transpose
            }
            verify(&mut walls, &[rail(transpose, 155., 290., 320.)], 0.5).unwrap();
            assert_eq!(walls[0].0.hi, 74.25);
            assert_eq!(walls[1].0.lo, 125.75);
            assert_eq!(walls[1].0.hi, 319.75);
            assert_eq!(walls[2].0.hi, 234.25);
        }
    }
    #[test]
    fn no_recovery_from_floating_ink_wrong_face_or_duplicate_layer() {
        assert!(verify(&mut outline(), &[], 0.5).is_none());
        assert!(verify(&mut outline(), &[rail(false, 145., 290., 320.)], 0.5).is_none());
        let mut walls = outline();
        walls[1].0.lo = 70.;
        assert!(verify(&mut walls, &[rail(false, 155., 290., 320.)], 0.5).is_none());
    }
}
