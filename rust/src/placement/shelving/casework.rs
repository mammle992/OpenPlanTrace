//! Repeated, outlined casework in an otherwise arbitrary drawing. A heavy
//! perimeter alone can resemble a freestanding wall. Look for matching units
//! and lighter transverse dividers, retaining the original v77 grid test.
use super::{BodyEvidence, PageScan, Point, Shape, Wall, WallDecision, WallReason, WallStatus};
use crate::model::{LayerKind, segment_iter};
use std::collections::HashMap;

fn isolated(w: &Wall, d: &WallDecision) -> bool {
    w.id == d.wall_id
        && d.status == WallStatus::Ready
        && d.reason == WallReason::ContrastingCappedWallFaces
        && d.component_wall_count == 1
        && d.junction_node_ids.is_empty()
        && d.room_ids.is_empty()
        && d.opening_ids.is_empty()
        && d.support_wall_ids.is_empty()
        && d.placement_extent.is_none()
        && w.body == BodyEvidence::ParallelFaces
        && w.curve.is_none()
        && w.thickness > 0.
}

// All length tolerances are relative to the short side, independent of the
// page orientation and the scan's unit calibration.
const EPS: f64 = 0.02;
fn cells(w: &Wall, rim: f64, lines: &[(Point, Point, f64)]) -> Option<usize> {
    let axis = (w.end - w.start).unit();
    let length = w.start.distance(w.end) / w.thickness;
    let local = |p: Point| {
        let v = (p - w.start) * (1. / w.thickness);
        Point::new(v.dot(axis), axis.cross(v))
    };
    let mut stations = vec![];
    for &(a, b, pen) in lines {
        if pen >= rim * 0.8 {
            continue;
        }
        let (p, q) = (local(a), local(b));
        if (p.x - q.x).abs() <= EPS
            && p.x > EPS
            && p.x < length - EPS
            && (p.y.min(q.y) + 0.5).abs() <= EPS
            && (p.y.max(q.y) - 0.5).abs() <= EPS
        {
            stations.push((p.x + q.x) * 0.5);
            if stations.len() > 64 {
                return None;
            }
        }
    }
    stations.sort_unstable_by(f64::total_cmp);
    stations.dedup_by(|a, b| (*a - *b).abs() <= EPS);
    let count = stations.len() + 1;
    let pitch = length / count as f64;
    // Include both end bays. A periodic hatch that simply crosses this
    // rectangle, or duplicate paint on a single seam, is insufficient.
    (count >= 4
        && (0.75..=3.).contains(&pitch)
        && stations
            .iter()
            .enumerate()
            .all(|(i, x)| (*x - (i + 1) as f64 * pitch).abs() <= 2. * EPS))
    .then_some(count)
}

#[derive(Clone, Copy)]
enum Alignment {
    Row,
    Column,
}

fn aligned(w: &Wall, other: &Wall) -> Option<Alignment> {
    let axis = (w.end - w.start).unit();
    let length = w.start.distance(w.end);
    let eps = EPS * w.thickness;
    if (w.thickness - other.thickness).abs() > eps
        || (length - other.start.distance(other.end)).abs() > eps
        || axis.cross(other.end - other.start).abs() > eps
    {
        return None;
    }
    let offset = ((other.start - w.start) + (other.end - w.end)) * 0.5;
    let (x, y) = (axis.dot(offset).abs(), axis.cross(offset).abs());
    if y <= eps && x > length + w.thickness && x <= 4. * length {
        Some(Alignment::Row)
    } else if x <= eps && y > 2. * w.thickness && y <= 4. * length {
        Some(Alignment::Column)
    } else {
        None
    }
}

fn repeated<'a>(w: &Wall, peers: impl Iterator<Item = &'a Wall>, both: bool) -> bool {
    let mut row = false;
    let mut column = false;
    for other in peers {
        match aligned(w, other) {
            Some(Alignment::Row) => row = true,
            Some(Alignment::Column) => column = true,
            None => continue,
        }
        if !both || (row && column) {
            return true;
        }
    }
    false
}

mod bays;

pub(crate) fn demote(page: &PageScan, decisions: &mut [WallDecision], compare_bays: bool) -> bool {
    if page.pdf_input.is_none() {
        return false;
    }
    let candidates: Vec<_> = page
        .walls
        .iter()
        .zip(decisions.iter())
        .enumerate()
        .filter(|(_, (w, d))| isolated(w, d))
        .map(|(i, _)| i)
        .collect();
    if !(2..=1024).contains(&candidates.len()) || (!compare_bays && candidates.len() < 3) {
        return false;
    }
    let mut sources = HashMap::new();
    let mut lines = Vec::new();
    for p in &page.primitives {
        let Some(pen) = p.stroke_width.filter(|&x| x > 0.) else {
            continue;
        };
        if p.layer_category_override.is_some()
            || p.layer_kind() != LayerKind::Unknown
            || !matches!(
                p.shape,
                Shape::Line { .. } | Shape::Polyline { filled: false, .. }
            )
        {
            continue;
        }
        sources.insert(p.id.as_str(), (pen, &p.shape));
        for (a, b) in segment_iter(&p.shape) {
            if lines.len() >= (16_000_000 / candidates.len()).min(100_000) {
                return false;
            }
            lines.push((a, b, pen));
        }
    }
    let mut profiles = Vec::new();
    let units: Vec<_> = candidates
        .into_iter()
        .filter_map(|i| {
            let ids = &decisions[i].support_source_ids;
            if !(1..=4).contains(&ids.len()) {
                return None;
            }
            let pen = ids.iter().try_fold(f64::INFINITY, |width, id| {
                Some(width.min(sources.get(id.as_str())?.0))
            })?;
            let wall = &page.walls[i];
            if compare_bays
                && ids.len() == 1
                && ids == &wall.source_ids
                && let Some(profile) = bays::profile(wall, sources[ids[0].as_str()].1, pen, &lines)
            {
                profiles.push((i, profile));
            }
            Some((i, cells(&page.walls[i], pen, &lines)?))
        })
        .collect();
    let mut changed = false;
    for &(i, n) in &units {
        let similar = units
            .iter()
            .filter(|(_, m)| *m == n)
            .map(|&(j, _)| &page.walls[j]);
        if repeated(&page.walls[i], similar, true) {
            decisions[i].status = WallStatus::Review;
            decisions[i].reason = WallReason::RepeatedFurnitureGrid;
            changed = true;
        }
    }
    // Use the pre-demotion observations for both passes. A unit already
    // identified in a grid may also corroborate the end of an incomplete row.
    for (i, profile) in &profiles {
        if decisions[*i].status != WallStatus::Ready {
            continue;
        }
        let similar = profiles
            .iter()
            .filter(|(j, other)| i != j && profile.matches(other))
            .map(|(j, _)| &page.walls[*j]);
        if repeated(&page.walls[*i], similar, profile.needs_grid()) {
            decisions[*i].status = WallStatus::Review;
            decisions[*i].reason = WallReason::RepeatedFurnitureGrid;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    // Oblique local axes, nontrivial translation and scale.
    fn p(x: f64, y: f64) -> Point {
        Point::new(37. + 3. * x - 4. * y, 63. + 4. * x + 3. * y)
    }
    fn unit(x: f64, y: f64) -> Wall {
        Wall {
            id: "candidate".into(),
            page: 1,
            start: p(x, y),
            end: p(x + 8., y),
            thickness: 5.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["outline".into()],
            requires_review: true,
        }
    }

    #[test]
    fn only_regular_enclosed_lighter_dividers_count() {
        let w = unit(0., 0.);
        let divider = |x| (p(x, -0.5), p(x, 0.5), 0.3);
        let mut lines = [divider(2.), divider(4.), divider(6.), divider(2.)];
        assert_eq!(cells(&w, 0.7, &lines), Some(4));
        assert_eq!(cells(&w, 0.3, &lines), None);
        lines[2].0 = p(6., -0.9);
        assert_eq!(cells(&w, 0.7, &lines), None);
        lines[2] = divider(5.8);
        assert_eq!(cells(&w, 0.7, &lines), None);
        assert_eq!(cells(&w, 0.7, &[divider(2.); 4]), None);
    }

    #[test]
    fn matching_peers_required_on_both_axes() {
        let w = unit(0., 0.);
        let mut row = unit(15., 0.);
        std::mem::swap(&mut row.start, &mut row.end);
        let mut column = unit(0., 6.);
        assert!(repeated(&w, [&row, &column].into_iter(), true));
        assert!(!repeated(&w, [&row, &row].into_iter(), true));
        assert!(repeated(&w, [&row].into_iter(), false));
        assert!(repeated(&w, [&column].into_iter(), false));
        assert!(!repeated(&w, [&w].into_iter(), false));
        column.thickness += 1.;
        assert!(!repeated(&w, [&row, &column].into_iter(), true));
    }

    fn outline() -> Shape {
        Shape::Polyline {
            points: vec![p(0., -0.5), p(8., -0.5), p(8., 0.5), p(0., 0.5)],
            closed: true,
            filled: false,
        }
    }

    #[test]
    fn irregular_bays_require_a_matching_pattern_including_end_bays() {
        let w = unit(0., 0.);
        let rim = outline();
        let sample = |xs: [f64; 4]| {
            let lines = xs.map(|x| (p(x, 0.5), p(x, -0.5), 0.3));
            bays::profile(&w, &rim, 0.7, &lines).unwrap()
        };
        let source = sample([1.3, 3., 4.9, 6.1]);
        assert!(!source.needs_grid());
        assert!(source.matches(&sample([1.9, 3.1, 5., 6.7])));
        assert!(!source.matches(&sample([1.3, 2.5, 4.9, 6.1])));
        assert!(!source.matches(&sample([1., 3., 4.9, 6.1])));
    }

    #[test]
    fn protruding_dividers_must_be_short_symmetric_and_repeated_in_a_grid() {
        let w = unit(0., 0.);
        let rim = outline();
        let sample = |a, b| {
            let lines = [1.3, 3., 4.9, 6.1].map(|x| (p(x, a), p(x, b), 0.3));
            bays::profile(&w, &rim, 0.7, &lines)
        };
        let through = sample(-0.8, 0.8).unwrap();
        assert!(through.needs_grid());
        assert!(!through.matches(&sample(-0.5, 0.5).unwrap()));
        assert!(!through.matches(&sample(-0.7, 0.7).unwrap()));
        assert!(sample(-1.2, 1.2).is_none());
        assert!(sample(-0.8, 0.5).is_none());
    }

    #[test]
    fn unclosed_faces_and_structural_rails_do_not_form_bays() {
        let w = unit(0., 0.);
        let mut rim = outline();
        let mut lines = [1.3, 3., 4.9, 6.1]
            .map(|x| (p(x, -0.5), p(x, 0.5), 0.3))
            .to_vec();
        lines.push((p(0., 0.2), p(8., 0.2), 0.3));
        assert!(bays::profile(&w, &rim, 0.7, &lines).is_none());
        lines.pop();
        lines[1].2 = 0.7;
        assert!(bays::profile(&w, &rim, 0.7, &lines).is_none());
        lines[1].2 = 0.3;
        if let Shape::Polyline { closed, .. } = &mut rim {
            *closed = false;
        }
        assert!(bays::profile(&w, &rim, 0.7, &lines).is_none());
    }

    #[test]
    fn architectural_support_prevents_demotion() {
        let w = unit(0., 0.);
        let mut d = WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::ContrastingCappedWallFaces,
            component_id: "c".into(),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: w.source_ids.clone(),
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        };
        assert!(isolated(&w, &d));
        d.opening_ids.push("door".into());
        assert!(!isolated(&w, &d));
        d.opening_ids.clear();
        d.junction_node_ids.push("node".into());
        assert!(!isolated(&w, &d));
        d.junction_node_ids.clear();
        d.room_ids.push("room".into());
        assert!(!isolated(&w, &d));
        d.room_ids.clear();
        d.component_wall_count = 2;
        assert!(!isolated(&w, &d));
    }
}
