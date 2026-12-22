//! Corroborate a complete upright outline with independent raster faces.
//! Work on all four sides at once. A missing corner, conflicting thickness
//! or a free tip without a facing jamb leaves the whole proposal unchanged.
use super::{
    BandIndex, PageScan, PdfRoute, PlacementExtent, Rail, Shape, WallDecision, WallReason,
    WallStatus, is_raster,
};

fn verify(runs: &mut [(Rail, f64)], faces: &[(&str, Rail)], px: f64) -> Option<Vec<String>> {
    let width = runs.iter().map(|r| r.1).fold(0., f64::max);
    let mut bounds = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    for &(r, t) in runs.iter() {
        if t < 0.92 * width || r.len() < 2.5 * t {
            return None;
        }
        let b = &mut bounds[(!r.v) as usize];
        b[0] = b[0].min(r.c);
        b[1] = b[1].max(r.c);
    }
    let lengths = bounds.map(|[a, b]| b - a);
    if lengths[0].min(lengths[1]) < 11. * width || lengths[0].max(lengths[1]) < 24. * width {
        return None;
    }
    let mut witnesses = vec![];
    let mut matched = 0;
    let mut split = false;
    for v in [false, true] {
        let [lo, hi] = bounds[v as usize];
        let mut confirmed = 0;
        for c in bounds[(!v) as usize] {
            let mut lane: Vec<_> = runs
                .iter_mut()
                .filter(|(r, _)| r.v == v && (r.c - c).abs() <= px)
                .collect();
            lane.sort_by(|a, b| a.0.lo.total_cmp(&b.0.lo));
            if !(1..=2).contains(&lane.len())
                || lane.iter().map(|r| r.0.len()).sum::<f64>() < (hi - lo) * 0.60
            {
                return None;
            }
            let last = lane.len() - 1;
            if (lane[0].0.lo - lo).abs() > 0.51 * width + px
                || (lane[last].0.hi - hi).abs() > 0.51 * width + px
                || lane[0].0.lo > lo + px
                || lane[last].0.hi < hi - px
            {
                return None;
            }
            if last == 1 {
                split = true;
                let gap = lane[1].0.lo - lane[0].0.hi;
                if !(2. * width..=12. * width).contains(&gap) {
                    return None;
                }
            }
            matched += lane.len();
            for (i, (r, t)) in lane.into_iter().enumerate() {
                // Confirm the source stroke on the same side, never the
                // other trace or merely a coincident axis. Each orientation
                // needs an independent pair of original edge witnesses.
                let mut count = 0;
                for side in [-1., 1.] {
                    if let Some((id, _)) = faces.iter().find(|(_, f)| {
                        f.v == r.v
                            && (r.c + side * 0.5 * *t - f.c).abs() <= 1.5 * px
                            && f.lo <= r.lo + px
                            && f.hi >= r.hi - px
                            && f.lo >= r.lo - width
                            && f.hi <= r.hi + width
                    }) {
                        count += 1;
                        witnesses.push((*id).to_owned());
                    }
                }
                if count == 2 {
                    confirmed += 1;
                }
                // Never expand an observation. At split ends allow for pen
                // spread and resampling. At turns use the inward half pixel.
                let inset = (0.07 * *t).max(1.5 * px);
                r.lo = if i == 0 {
                    r.lo.max(lo + 0.5 * px)
                } else {
                    r.lo + inset
                };
                r.hi = if i == last {
                    r.hi.min(hi - 0.5 * px)
                } else {
                    r.hi - inset
                };
            }
        }
        if confirmed == 0 {
            return None;
        }
    }
    (matched == runs.len() && split).then_some(witnesses)
}

pub(crate) fn recover(page: &PageScan, ds: &mut [WallDecision]) {
    let Some(info) = page.pdf_input.as_ref() else {
        return;
    };
    if info.route != PdfRoute::Raster
        || !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || !(5..=8).contains(&ds.len())
        || ds.len() != page.walls.len()
        || ds.len() != info.bands.len()
        || !page.openings.is_empty()
        || !page.objects.is_empty()
        || info.vector_primitive_count != 0
        || page.primitives.len() > 256
        || page.withheld_walls.iter().flatten().next().is_some()
    {
        return;
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    let index = BandIndex::new(info);
    let mut runs = vec![];
    let mut ids = vec![];
    let stock = info.bands[0].face_source_ids[0].starts_with("raster:trace:stock:");
    let prefix = if stock {
        "raster:trace:stock:"
    } else {
        "raster:face:"
    };
    for (w, d) in page.walls.iter().zip(ds.iter()) {
        if w.id != d.wall_id
            || !is_raster(w)
            || d.placement_extent.is_some()
            || !d.opening_ids.is_empty()
            || !matches!(
                (d.status, d.reason),
                (WallStatus::Review, WallReason::RasterFacesNeedReview)
                    | (WallStatus::Ready, WallReason::ConnectedRasterMaterialFaces)
            )
        {
            return;
        }
        let Some(b) = index.get(w) else {
            return;
        };
        if b.start != w.start
            || b.end != w.end
            || b.hatch.is_some()
            || b.width_pixels < 12.
            || b.dark_fraction < if stock { 1. } else { 0.97 }
            || b.mean_luma > 64.
            || (b.mean_luma - info.bands[0].mean_luma).abs() > 10.
            || b.boundary_coverage.iter().any(|&x| x < 0.95)
            || b.face_source_ids.iter().any(|s| !s.starts_with(prefix))
        {
            return;
        }
        ids.extend(b.face_source_ids.iter().cloned());
        runs.push((Rail::new(w.start, w.end), w.thickness));
    }
    let faces: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Line { start, end } if p.id.starts_with("raster:face:") => {
                Some((p.id.as_str(), Rail::new(start, end)))
            }
            _ => None,
        })
        .collect();
    let Some(proof) = verify(&mut runs, &faces, px) else {
        return;
    };
    ids.extend(proof);
    ids.sort();
    ids.dedup();
    for ((w, d), (r, t)) in page.walls.iter().zip(ds).zip(runs) {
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

#[cfg(test)]
mod tests {
    use super::*;
    fn rail(v: bool, c: f64, lo: f64, hi: f64) -> Rail {
        Rail { v, c, lo, hi }
    }
    fn walls() -> [(Rail, f64); 5] {
        [
            (rail(false, 30., 20., 110.), 10.),
            (rail(false, 30., 170., 350.), 10.),
            (rail(false, 160., 20., 350.), 10.),
            (rail(true, 20., 30., 160.), 10.),
            (rail(true, 350., 30., 160.), 10.),
        ]
    }
    fn faces() -> [(&'static str, Rail); 4] {
        [
            ("a", rail(false, 25., 20., 110.)),
            ("b", rail(false, 35., 15., 110.)),
            ("c", rail(true, 15., 30., 160.)),
            ("d", rail(true, 25., 25., 165.)),
        ]
    }
    #[test]
    fn clips_real_tips_and_never_closes_the_break() {
        let mut all = walls();
        assert_eq!(verify(&mut all, &faces(), 0.25).unwrap().len(), 4);
        assert!(all[0].0.lo > 20. && all[0].0.hi < 110. && all[1].0.lo > 170.);
    }
    #[test]
    fn rejects_floating_arms_table_borders_and_one_sided_witnesses() {
        assert!(verify(&mut walls(), &faces()[..3], 0.25).is_none());
        let mut all = walls();
        all[3].0.lo += 3.;
        assert!(verify(&mut all, &faces(), 0.25).is_none());
        let mut all = walls();
        all[0].0.hi = 167.;
        assert!(verify(&mut all, &faces(), 0.25).is_none());
        let mut all = walls();
        all[1].1 = 7.;
        assert!(verify(&mut all, &faces(), 0.25).is_none());
    }
}
