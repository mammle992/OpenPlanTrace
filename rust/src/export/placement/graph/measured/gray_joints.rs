//! A gray body may end on the face of another continuous strip.  A shared
//! T is topology only. Its two wall decisions must cite each other's paint,
//! and the full terminal edge must coincide with an actual visible face.
use super::super::assembly::{LiningContact, apertures, intersects_aperture};
use super::{HashMap, HashSet, PageScan, Point, Wall, point_key, roundoff};
use crate::finish_visibility::VisibilityStatus;
use crate::model::{BodyEvidence, Shape};
use crate::placement::{WallDecision, WallReason, WallStatus};

#[cfg(test)]
mod tests;

type Paint<'a> = HashMap<&'a str, &'a [Point]>;

struct Strip<'a> {
    wall: &'a Wall,
    decision: &'a WallDecision,
}

impl<'a> Strip<'a> {
    // The scanner can tile a straight strip with beveled quadrilaterals.
    // Require a single tile all the way from the shared edge to the axis.
    fn witness(
        &self,
        other: &Strip<'a>,
        paint: &Paint<'a>,
        tip: Point,
        along: Point,
        inward: Point,
        half: f64,
    ) -> Option<&'a str> {
        let eps = roundoff(self.wall);
        let mut found = None;
        for id in &self.wall.source_ids {
            let &q = paint.get(id.as_str())?;
            if !other.decision.support_source_ids.contains(id) {
                continue;
            }
            for i in 0..4 {
                let a = q[i] - tip;
                let b = q[(i + 1) % 4] - tip;
                if a.dot(inward).abs() > eps
                    || b.dot(inward).abs() > eps
                    || a.dot(along).min(b.dot(along)) > -half + eps
                    || a.dot(along).max(b.dot(along)) < half - eps
                {
                    continue;
                }
                // Both opposite corners are on the far side. The axis
                // sample must lie inside even across an oblique tile seam.
                let center = tip + inward * (0.5 * self.wall.thickness);
                let mut pos = false;
                let mut neg = false;
                for j in 0..4 {
                    let side = (q[(j + 1) % 4] - q[j]).unit().cross(center - q[j]);
                    pos |= side > eps;
                    neg |= side < -eps;
                }
                if pos != neg && found.replace(id.as_str()).is_some() {
                    return None;
                }
            }
        }
        found
    }
}

fn joint<'a>(
    stem: &Strip<'a>,
    host: &Strip<'a>,
    paint: &Paint<'a>,
    tip: Point,
    away: Point,
    open: &[[Point; 2]],
) -> Option<LiningContact<'a>> {
    let (s, h) = (stem.wall, host.wall);
    let d = (tip - away).unit();
    let axis = (h.end - h.start).unit();
    let eps = roundoff(h).max(roundoff(s));
    let half = s.thickness * 0.5;
    let x = (tip - h.start).dot(axis);
    if d.dot(axis).abs() > 1e-12 || x <= half + eps || x + half + eps >= h.start.distance(h.end) {
        return None;
    }
    let hub = h.start + axis * x;
    let depth = h.thickness * 0.5;
    if (hub - tip - d * depth).norm() > eps {
        return None;
    }
    let body = stem.witness(host, paint, tip, axis, d * -1., half)?;
    let main = host.witness(stem, paint, tip, axis, d, half)?;
    if body == main
        || intersects_aperture(
            open,
            (hub + tip) * 0.5,
            axis,
            d,
            half + eps,
            depth * 0.5 + eps,
        )
    {
        return None;
    }
    Some(LiningContact {
        ends: [tip, hub],
        walls: [&s.id, &h.id],
        sources: vec![body, main],
    })
}

pub(super) fn through<'a>(
    page: &'a PageScan,
    walls: &HashMap<&'a str, &'a Wall>,
    lining: &mut Vec<LiningContact<'a>>,
) {
    let Some(inventory) = &page.finish_visibility else {
        return;
    };
    if inventory.status != VisibilityStatus::Available || inventory.neutral_strip_ids.is_empty() {
        return;
    }
    let strips: Vec<_> = page
        .placement_decisions
        .iter()
        .flatten()
        .filter_map(|d| {
            if d.reason != WallReason::SourceBoundedGrayStrip
                || d.status != WallStatus::Ready
                || d.placement_extent.is_some()
                || !d.opening_ids.is_empty()
            {
                return None;
            }
            let &w = walls.get(d.wall_id.as_str())?;
            (w.body == BodyEvidence::FilledBody
                && w.curve.is_none()
                && (1..=32).contains(&w.source_ids.len())
                && w.thickness > 0.)
                .then_some(Strip {
                    wall: w,
                    decision: d,
                })
        })
        .collect();
    if !(2..=256).contains(&strips.len()) {
        return;
    }
    let paint: Paint<'_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            let Shape::Polyline {
                points,
                closed: true,
                filled: true,
            } = &p.shape
            else {
                return None;
            };
            (p.layer.is_none()
                && p.layer_category_override.is_none()
                && (points.len() == 4 || points.len() == 5 && points.first() == points.last())
                && inventory.neutral_strip_ids.binary_search(&p.id).is_ok())
            .then(|| (p.id.as_str(), &points[..4]))
        })
        .collect();
    let open = apertures(page);
    if open.len().saturating_mul(strips.len()) > 500_000 {
        return;
    }
    let mut used: HashSet<_> = lining.iter().flat_map(|l| l.ends.map(point_key)).collect();
    let mut ambiguous = HashSet::new();
    let mut joints = Vec::new();
    for stem in &strips {
        let w = stem.wall;
        for (tip, away) in [(w.start, w.end), (w.end, w.start)] {
            let mut hits = strips
                .iter()
                .filter_map(|host| joint(stem, host, &paint, tip, away, &open));
            let Some(hit) = hits.next() else { continue };
            if hits.next().is_some() {
                continue;
            }
            for key in hit.ends.map(point_key) {
                if !used.insert(key) {
                    ambiguous.insert(key);
                }
            }
            joints.push(hit);
        }
    }
    lining.extend(
        joints
            .into_iter()
            .filter(|j| j.ends.iter().all(|&p| !ambiguous.contains(&point_key(p)))),
    );
}
