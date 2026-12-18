//! A detached group of short strokes on a scanned sheet may be a title
//! block or a perspective view. Keep every measured band. Only separate
//! already undecided fragments, never split a continuous observation.
use super::{PageScan, WallDecision, WallReason, WallStatus};
use crate::input::raster::PdfRoute;

#[derive(Clone, Copy)]
struct Band {
    index: usize,
    lo: f64,
    hi: f64,
    length: f64,
    thickness: f64,
    vertical: bool,
}

fn detached(mut rows: Vec<Band>, extent: f64) -> Vec<usize> {
    if rows.len() < 10 || !extent.is_finite() || extent <= 0. {
        return vec![];
    }
    rows.sort_unstable_by(|a, b| a.lo.total_cmp(&b.lo));
    let mut end = rows[0].hi;
    let mut gaps = vec![];
    for (i, b) in rows.iter().enumerate().skip(1) {
        if b.lo - end > extent * 0.09 {
            gaps.push(i)
        }
        end = end.max(b.hi);
    }
    // Multiple possible splits or elongated stock in both views are ambiguous.
    let [split] = gaps.as_slice() else {
        return vec![];
    };
    let (a, b) = rows.split_at(*split);
    for (plan, detail) in [(a, b), (b, a)] {
        if detail.len() < 3
            || plan.len() < 8
            || detail
                .iter()
                .any(|r| r.length >= r.thickness * 6. || r.length >= extent * 0.06)
        {
            continue;
        }
        let axes = [true, false].map(|vertical| {
            plan.iter()
                .filter(|r| r.vertical == vertical && r.length >= 6. * r.thickness)
                .count()
        });
        if axes[0].min(axes[1]) < 2 || axes[0] + axes[1] < 8 {
            continue;
        }
        if plan.iter().map(|r| r.hi).fold(f64::NEG_INFINITY, f64::max) - plan[0].lo < 0.32 * extent
        {
            continue;
        }
        return detail.iter().map(|r| r.index).collect();
    }
    vec![]
}

pub(crate) fn separate(page: &PageScan, ds: &mut [WallDecision]) {
    if !page
        .pdf_input
        .as_ref()
        .is_some_and(|i| i.route == PdfRoute::Raster)
        || page.walls.len() < 10
        || page.walls.len() > 4096
        || ds.iter().any(|d| {
            d.status != WallStatus::Review
                || d.reason != WallReason::RasterFacesNeedReview
                || !d.opening_ids.is_empty()
        })
        || !page.openings.is_empty()
    {
        return;
    }
    let mut found = vec![];
    for vertical in [true, false] {
        let mut rows = Vec::with_capacity(ds.len());
        for (index, w) in page.walls.iter().enumerate() {
            if !super::is_raster(w) || w.curve.is_some() || w.thickness <= 0. {
                return;
            }
            let [a, b] = [w.start, w.end].map(|p| if vertical { p.y } else { p.x });
            rows.push(Band {
                index,
                lo: a.min(b) - w.thickness * 0.5,
                hi: a.max(b) + w.thickness * 0.5,
                length: w.start.distance(w.end),
                thickness: w.thickness,
                vertical: w.start.x == w.end.x,
            });
        }
        let ids = detached(rows, if vertical { page.height } else { page.width });
        if !ids.is_empty() {
            if !found.is_empty() {
                return;
            }
            found = ids;
        }
    }
    for i in found {
        ds[i].reason = WallReason::SeparatedRasterDetail;
        ds[i].status = WallStatus::EvidenceOnly;
    }
}

#[test]
fn short_island_stays_observable_and_a_second_plan_is_untouched() {
    let mut rows: Vec<_> = (0..8)
        .map(|index| Band {
            index,
            lo: index as f64 * 5.,
            hi: index as f64 * 5. + 7.,
            length: 7.,
            thickness: 1.,
            vertical: index % 2 == 0,
        })
        .collect();
    for index in 8..11 {
        rows.push(Band {
            index,
            lo: 70. + (index - 8) as f64 * 2.,
            hi: 75. + (index - 8) as f64 * 2.,
            length: 5.,
            thickness: 1.,
            vertical: false,
        });
    }
    assert_eq!(detached(rows.clone(), 100.), [8, 9, 10]);
    rows[9].length = 7.;
    assert!(detached(rows.clone(), 100.).is_empty());
    rows[9].length = 5.;
    rows[3].hi = 66.;
    assert!(detached(rows, 100.).is_empty());
}
