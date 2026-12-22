//! Repeated isolated casework. A divider abutting both boards of its own
//! cabinet has two endpoints but no independent architectural support.
use super::{WallDecision, WallReason, WallStatus};
use crate::model::{BodyEvidence, PageScan, Point, Shape, Wall};
use std::collections::BTreeMap;

pub(crate) mod casework;

pub(crate) fn demote(page: &PageScan, decisions: &mut [WallDecision]) -> bool {
    // Restrict this veto to sheets consisting entirely of unclassified
    // solid bars. A floor plan with mixed evidence must remain untouched.
    if page.pdf_input.is_none()
        || page.units_to_millimeters.is_some()
        || page.opening_evidence().next().is_some()
        || !page.room_annotations.is_empty()
        || !page.objects.is_empty()
        || page.walls.len() != page.primitives.len()
        || !(15..=512).contains(&page.walls.len())
        || !page.primitives.iter().all(|p| {
            p.layer.is_none()
                && p.layer_category_override.is_none()
                && p.stroke_width.is_none()
                && matches!(&p.shape, Shape::Polyline {points, closed:true, filled:true} if points.len()==4)
        })
    {
        return false;
    }
    if !repeated(&page.walls, decisions) {
        return false;
    }
    // Preserve all observations, support and room memberships for review.
    for d in decisions {
        if d.status == WallStatus::Ready {
            d.status = WallStatus::Review;
            d.reason = WallReason::RepeatedFurnitureGrid;
        }
    }
    true
}

const EPS: f64 = 0.01; // in board thicknesses
fn repeated(walls: &[Wall], ds: &[WallDecision]) -> bool {
    if walls.len() != ds.len() || !ds.iter().any(|d| d.status == WallStatus::Ready) {
        return false;
    }
    let t = walls[0].thickness;
    let mut groups = BTreeMap::<&str, Vec<usize>>::new();
    for (i, (w, d)) in walls.iter().zip(ds).enumerate() {
        if !(t > 0. && (w.thickness - t).abs() <= EPS * t)
            || w.body != BodyEvidence::FilledBody
            || !w.requires_review
            || w.source_ids.len() != 1
            || w.curve.is_some()
            || w.id != d.wall_id
            || !d.opening_ids.is_empty()
            || d.placement_extent.is_some()
            || !d.support_source_ids.is_empty()
            || !matches!(
                (d.status, d.reason),
                (WallStatus::Ready, WallReason::SupportedPhysicalEndpoints)
                    | (WallStatus::Review, WallReason::PartialRoomBoundary)
            )
        {
            return false;
        }
        groups.entry(&d.component_id).or_default().push(i);
    }
    // Require a repeated layout in *both* directions. A lone run of
    // detached row houses, garages or storage rooms is insufficient.
    if groups.len() < 3 {
        return false;
    }
    let len = |i: usize| walls[i].start.distance(walls[i].end) / t;
    for g in groups.values_mut() {
        if g.len() < 5 || g.iter().any(|&i| ds[i].component_wall_count != g.len()) {
            return false;
        }
        g.sort_unstable_by(|&i, &j| len(j).total_cmp(&len(i)));
    }
    let first = groups.values().next().unwrap();
    let midpoint = |i: usize| (walls[i].start + walls[i].end) * 0.5;
    let r = &walls[first[0]];
    let u = (r.end - r.start).unit();
    let width = len(first[0]);
    let height = midpoint(first[0]).distance(midpoint(first[1])) / t;
    let pitch = (width - 1.) / ((first.len() - 3) as f64);
    if !(3.0..=9.0).contains(&pitch)
        || !(3.0..=11.0).contains(&height)
        || !(0.6..=1.8).contains(&(height / pitch))
    {
        return false;
    }
    let mut centers: Vec<Point> = vec![];
    let (mut row, mut column) = (false, false);
    let mut stations: Vec<f64> = vec![];
    for g in groups.values() {
        let (a, b) = (g[0], g[1]);
        if g.len() != first.len() || [a, b].iter().any(|&i| ds[i].status != WallStatus::Review) {
            return false;
        }
        let center = (midpoint(a) + midpoint(b)) * 0.5;
        let local = |p: Point| {
            let v = p - center;
            Point::new(v.dot(u) / t, u.cross(v) / t)
        };
        for &c in &centers {
            let p = local(c);
            if p.x.abs() < width + 1. && p.y.abs() < height + 2. {
                return false;
            }
            row |= p.y.abs() < EPS;
            column |= p.x.abs() < EPS;
        }
        centers.push(center);
        let mut xs = Vec::new();
        for (k, &i) in g.iter().enumerate() {
            let p = local(walls[i].start);
            let q = local(walls[i].end);
            if k < 2 {
                if ![p, q].iter().all(|v| {
                    (v.x.abs() - 0.5 * width).abs() <= EPS
                        && (v.y.abs() - 0.5 * height).abs() <= EPS
                }) || (p.x + q.x).abs() > EPS
                    || (p.y - q.y).abs() > EPS
                {
                    return false;
                }
            } else {
                // Every divider must terminate exactly at both inner faces.
                if (p.x - q.x).abs() > EPS
                    || (p.y + q.y).abs() > EPS
                    || ((p.y - q.y).abs() - (height - 1.)).abs() > EPS
                {
                    return false;
                }
                let d = &ds[i];
                if d.status == WallStatus::Ready
                    && !(d.support_wall_ids.len() == 2
                        && [a, b]
                            .iter()
                            .all(|&j| d.support_wall_ids.contains(&walls[j].id)))
                {
                    return false;
                }
                xs.push((p.x + q.x) * 0.5);
            }
        }
        xs.sort_unstable_by(f64::total_cmp);
        if (xs[0] + 0.5 * (width - 1.)).abs() > 0.2
            || (xs[xs.len() - 1] - 0.5 * (width - 1.)).abs() > 0.2
            || xs
                .windows(2)
                .any(|x| (x[1] - x[0] - pitch).abs() > 0.05 * pitch)
            || xs.iter().zip(&stations).any(|(x, y)| (x - y).abs() > EPS)
        {
            return false;
        }
        if stations.is_empty() {
            stations = xs;
        }
    }
    row && column
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars() -> (Vec<Wall>, Vec<WallDecision>) {
        let mut walls = Vec::new();
        let mut ds = Vec::new();
        for (i, (x, y)) in [(0., 0.), (18., 0.), (0., 13.)].into_iter().enumerate() {
            let p = |a: f64, b: f64| Point::new(-(b + y) * 4., (a + x) * 4.);
            for (k, (a, b)) in [
                (p(0., 0.), p(13., 0.)),
                (p(13., 7.), p(0., 7.)),
                (p(0.5, 0.5), p(0.5, 6.5)),
                (p(6.5, 6.5), p(6.5, 0.5)),
                (p(12.5, 0.5), p(12.5, 6.5)),
            ]
            .into_iter()
            .enumerate()
            {
                let id = format!("{i}-{k}");
                let ready = k > 2;
                walls.push(Wall {
                    id: id.clone(),
                    page: 1,
                    start: a,
                    end: b,
                    thickness: 4.,
                    body: BodyEvidence::FilledBody,
                    curve: None,
                    source_ids: vec![id.clone()],
                    requires_review: true,
                });
                ds.push(WallDecision {
                    wall_id: id,
                    status: if ready {
                        WallStatus::Ready
                    } else {
                        WallStatus::Review
                    },
                    reason: if ready {
                        WallReason::SupportedPhysicalEndpoints
                    } else {
                        WallReason::PartialRoomBoundary
                    },
                    component_id: i.to_string(),
                    component_wall_count: 5,
                    junction_node_ids: vec![],
                    support_wall_ids: if ready {
                        vec![format!("{i}-0"), format!("{i}-1")]
                    } else {
                        vec![]
                    },
                    support_source_ids: vec![],
                    opening_ids: vec![],
                    room_ids: vec![],
                    placement_extent: None,
                });
            }
        }
        (walls, ds)
    }

    #[test]
    fn repeated_rotated_casework_requires_identical_dividers() {
        let (mut w, d) = bars();
        assert!(repeated(&w, &d));
        assert!(!repeated(&w[..10], &d[..10]));
        w[8].start.y += 0.5;
        w[8].end.y += 0.5;
        assert!(!repeated(&w, &d));
    }

    #[test]
    fn keep_doors_independent_support_and_rooms() {
        let (w, mut d) = bars();
        d[3].opening_ids.push("entry".into());
        assert!(!repeated(&w, &d));
        d[3].opening_ids.clear();
        d[3].support_wall_ids[1] = d[5].wall_id.clone();
        assert!(!repeated(&w, &d));
        let (w, mut d) = bars();
        d[3].reason = WallReason::SupportedRoomBoundary;
        assert!(!repeated(&w, &d));
    }
}
