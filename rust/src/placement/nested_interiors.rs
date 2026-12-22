//! A repeated cross-section can distinguish the faces of one built-up
//! partition from two competing axes. Only use independently drawn, exactly
//! co-terminating rails. Require the same build-up elsewhere in the drawing
//! and a separate measured frame or a transverse structural connection.
mod glazing;
mod returns;
mod sliders;
mod swing;

use super::{
    PageScan, Point, Wall, WallStatus, effective_wall,
    exterior_piers::{corners, overlaps},
};
use crate::{
    finish_visibility::{FinishRequirement, receipt_for},
    model::{
        BodyEvidence, LayerKind, Opening, OpeningEvidence as Evidence, OpeningKind as Kind, Shape,
    },
};
use std::collections::HashMap;

struct Frame {
    a: Point,
    b: Point,
    t: f64,
    ids: Vec<String>,
    evidence: Evidence,
}
impl Frame {
    fn rect(&self) -> [Point; 4] {
        corners(self.a, self.b, self.t)
    }
}
fn frames(page: &PageScan) -> Vec<Frame> {
    if page.pdf_input.is_none()
        || page.primitives.len() > 50_000
        || !page.openings.is_empty()
        || !page.primitives.iter().any(|p| {
            matches!(&p.shape, Shape::Polyline { closed: true, filled: false, points }
                if (4..=5).contains(&points.len()))
        })
    {
        return vec![];
    }
    let mut candidates = vec![];
    let sources: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    for (values, evidence, idx) in [
        (swing::observations(page), Evidence::SampledJambSwing, 2),
        (
            glazing::observations(page),
            Evidence::RecessedGlazingFrame,
            0,
        ),
        (
            sliders::observations(page),
            Evidence::StaggeredGlazedSlider,
            0,
        ),
    ] {
        if candidates.len() + values.len() > 512 {
            return vec![];
        }
        for (a, b, mut ids) in values {
            if !ids
                .iter()
                .all(|id| id.starts_with("pdf:") && !id.contains(":clip:"))
            {
                continue;
            }
            let Some(p) = ids.get(idx).and_then(|id| sources.get(id.as_str())) else {
                continue;
            };
            let Shape::Polyline { points, .. } = &p.shape else {
                continue;
            };
            let dir = (b - a).unit();
            let t = points
                .iter()
                .map(|&v| (v - a).cross(dir).abs() * 2.)
                .fold(0f64, f64::max);
            if t <= 1e-6 || a.distance(b) <= t {
                continue;
            }
            ids.sort_unstable();
            if ids.windows(2).any(|w| w[0] == w[1]) {
                continue;
            }
            candidates.push(Frame {
                a,
                b,
                t,
                ids,
                evidence,
            });
        }
    }
    candidates
}
mod jambs;

pub(crate) fn observations(page: &PageScan, prefix: &str, bind: bool) -> Vec<Opening> {
    if page.walls.is_empty() || page.walls.len() > 4096 {
        return vec![];
    }
    let Some(ds) = page.placement_decisions.as_deref() else {
        return vec![];
    };
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| effective_wall(w, Some(d)))
        .collect();
    let found = frames(page);
    let mut out = vec![];
    for (i, f) in found.iter().enumerate() {
        let rect = f.rect();
        let conflicts = |r| overlaps(rect, r, 0.0001 * f.t);
        if found
            .iter()
            .enumerate()
            .any(|(j, v)| i != j && conflicts(v.rect()))
            || ready
                .iter()
                .any(|w| w.curve.is_some() || conflicts(corners(w.start, w.end, w.thickness)))
        {
            continue;
        }
        let (kind, operation) = match f.evidence {
            Evidence::SampledJambSwing => (Kind::Door, "SwingUnresolved"),
            Evidence::StaggeredGlazedSlider => (Kind::Door, "Sliding"),
            Evidence::RecessedGlazingFrame => (Kind::Window, "Unknown"),
            _ => continue,
        };
        let hosts = if bind {
            jambs::pair(page, &ready, f)
        } else {
            Vec::new()
        };
        out.push(Opening {
            id: format!("{prefix}{}:{}", page.page_number, out.len() + 1),
            page: page.page_number,
            kind,
            operation: operation.into(),
            start: f.a,
            end: f.b,
            source_ids: f.ids.clone(),
            evidence: f.evidence,
            host_wall_id: hosts.first().cloned().unwrap_or_default(),
            host_wall_ids: hosts,
            physical_jambs: None,
            hinge: None,
            swing_observations: vec![],
            requires_review: true,
        });
    }
    out
}

#[derive(Clone)]
struct Band {
    a: Point,
    b: Point,
    t: f64,
    layers: Vec<f64>,
    ids: Vec<String>,
}
impl Band {
    fn rect(&self) -> [Point; 4] {
        corners(self.a, self.b, self.t)
    }
    fn query(&self) -> FinishRequirement {
        FinishRequirement {
            rectangle: self.rect(),
            source_ids: self.ids.clone(),
            contour_edges: vec![],
        }
    }
    fn anchored(&self, f: &Frame) -> bool {
        let v = (self.b - self.a).unit();
        let eps = self.t * 0.035;
        (self.t - f.t).abs() <= eps
            && v.cross((f.b - f.a).unit()).abs() < 0.003
            && [self.a, self.b]
                .iter()
                .any(|&p| p.distance(f.a).min(p.distance(f.b)) < eps)
    }
    fn same(&self, b: &Self) -> bool {
        let eps = self.t * 0.025;
        self.layers.len() == b.layers.len()
            && (self.t - b.t).abs() <= eps
            && (self
                .layers
                .iter()
                .zip(&b.layers)
                .all(|(x, y)| (x - y).abs() <= eps)
                || self
                    .layers
                    .iter()
                    .zip(b.layers.iter().rev())
                    .all(|(x, y)| (x - y).abs() <= eps))
    }
    fn touches(&self, b: &Self) -> bool {
        let dir = (b.b - b.a).unit();
        let eps = b.t.min(self.t) * 0.04;
        if dir.dot((self.b - self.a).unit()).abs() > 0.002 {
            return false;
        }
        [self.a, self.b].iter().any(|&p| {
            let d = p - b.a;
            d.dot(dir) >= -eps
                && d.dot(dir) <= b.a.distance(b.b) + eps
                && (d.cross(dir).abs() - 0.5 * b.t).abs() <= eps
        })
    }
    // A corner without a common outline can corroborate the profile on
    // each side. It never supplies the missing corner square itself.
    fn corner(&self, b: &Self) -> bool {
        let u = (self.b - self.a).unit();
        let v = (b.b - b.a).unit();
        if u.dot(v).abs() > 0.001 {
            return false;
        }
        let eps = self.t.min(b.t) * 0.005;
        [self.a, self.b].iter().any(|&p| {
            [b.a, b.b].iter().any(|&q| {
                ((q - p).dot(u).abs() - b.t * 0.5).abs() < eps
                    && ((p - q).dot(v).abs() - self.t * 0.5).abs() < eps
            })
        })
    }

    // Never lengthen an observed span. Remove sub-pixel endpoint overlap
    // caused by PDF coordinate quantization. At a real T, only the end of
    // the thinner member can stop at a continuous, wider face.
    fn stop_at(&mut self, a: Point, b: Point, width: f64, jamb: bool) {
        let dir = (b - a).unit();
        let length = a.distance(b);
        let t = self.t;
        let numeric =
            (2. * f64::from(f32::EPSILON) * a.norm().max(b.norm())).min(1.25e-5 * t.min(width));
        let trim = |p: Point, other: Point| {
            let u = (p - other).unit();
            let along = (p - a).dot(dir);
            let distance = (p - a).cross(dir).abs();
            if jamb && dir.cross(u).abs() < 1e-5 && distance < t * 0.04 {
                let delta = if dir.dot(u) > 0. {
                    along
                } else {
                    length - along
                };
                if delta > 0. && delta <= numeric {
                    return p - u * delta;
                }
            } else if !jamb
                && u.dot(dir).abs() < 1e-8
                && along >= -t * 0.5
                && along <= length + t * 0.5
            {
                let delta = 0.5 * width - distance;
                let inside = along.min(length - along) >= t * 0.5
                    && width > 1.15 * t
                    && delta <= 0.35 * width;
                if delta > 0.
                    && (delta <= numeric || inside)
                    && (other - a).cross(dir).abs() > width * 0.5
                    && (p - a).cross(dir) * (other - a).cross(dir) > 0.
                {
                    return p - u * delta;
                }
            }
            p
        };
        (self.a, self.b) = (trim(self.a, self.b), trim(self.b, self.a));
    }
}

fn bands(page: &PageScan) -> Vec<Band> {
    let mut rails = Vec::new();
    for p in &page.primitives {
        let Shape::Line { mut start, mut end } = p.shape else {
            continue;
        };
        if !matches!(p.layer_kind(), LayerKind::Wall | LayerKind::Unknown)
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        let v = end - start;
        if v.norm() <= 1e-5 {
            continue;
        }
        if (if v.x.abs() > v.y.abs() { v.x } else { v.y }) < 0. {
            std::mem::swap(&mut start, &mut end);
        }
        rails.push((start.distance(end), start, end, &p.id));
    }
    if rails.len() > 30_000 {
        return vec![];
    }
    rails.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.3.cmp(b.3)));
    let mut result = Vec::new();
    let mut seen = vec![false; rails.len()];
    let mut remaining = 4_000_000usize;
    for (i, &(len, a, b, _)) in rails.iter().enumerate() {
        if seen[i] {
            continue;
        }
        let dir = (b - a).unit();
        let eps = len * 0.00005;
        let mut group = Vec::new();
        for (k, &(other, p, q, id)) in rails.iter().enumerate().skip(i) {
            if other - len > eps {
                break;
            }
            if remaining == 0 {
                return vec![];
            }
            remaining -= 1;
            let d = dir.cross(p - a);
            if seen[k]
                || (p - a).dot(dir).abs() > eps
                || (q - b).distance(p - a) > eps
                || d.abs() > len * 0.92
            {
                continue;
            }
            group.push((d, k, id));
        }
        if group.len() < 4 || group.len() > 18 {
            continue;
        }
        group.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(b.2)));
        group.dedup_by(|a, b| (a.0 - b.0).abs() <= eps);
        let n = group.len();
        if !(4..=9).contains(&n) {
            continue;
        }
        let t = group[n - 1].0 - group[0].0;
        if t <= eps || !(1.15..=80.).contains(&(len / t)) {
            continue;
        }
        let mut gaps = group
            .windows(2)
            .map(|w| w[1].0 - w[0].0)
            .collect::<Vec<_>>();
        // Thin skins with a large central core or a repeated compound
        // build-up. Uniform hatching and widely spaced grid lines fail.
        let core = gaps.iter().copied().fold(0., f64::max);
        if !(0.38..=0.88).contains(&(core / t))
            || gaps.iter().any(|s| *s < 0.018 * t)
            || gaps[0].max(gaps[n - 2]) > 0.18 * t
            || (n == 4 && (gaps[0] - gaps[2]).abs() > t * 0.025)
        {
            continue;
        }
        for &(_, k, _) in &group {
            seen[k] = true
        }
        if gaps[0] > gaps[n - 2] {
            gaps.reverse()
        }
        let offset = Point::new(-dir.y, dir.x) * ((group[0].0 + group[n - 1].0) * 0.5);
        let mut ids = group
            .into_iter()
            .map(|(_, _, id)| id.clone())
            .collect::<Vec<_>>();
        ids.sort_unstable();
        result.push(Band {
            a: a + offset,
            b: b + offset,
            t,
            layers: gaps,
            ids,
        });
        if result.len() > 512 {
            return vec![];
        }
    }
    result
}

fn candidates(page: &PageScan) -> Vec<Band> {
    let measured = frames(page);
    from_frames(page, &measured)
}
fn from_frames(page: &PageScan, measured: &[Frame]) -> Vec<Band> {
    if measured.is_empty() {
        return vec![];
    }
    let raw = bands(page);
    let anchors: Vec<_> = raw
        .iter()
        .map(|v| measured.iter().any(|f| v.anchored(f)))
        .collect();
    let mut result = vec![];
    for (i, b) in raw.iter().enumerate() {
        let same = |v: &Band| b.same(v);
        if !raw.iter().enumerate().any(|(k, v)| k != i && same(v))
            || measured
                .iter()
                .any(|f| overlaps(b.rect(), f.rect(), 0.0001 * b.t))
        {
            continue;
        }
        if !anchors[i]
            && !(raw
                .iter()
                .zip(&anchors)
                .any(|(v, &anchor)| anchor && same(v))
                && raw
                    .iter()
                    .any(|v| b.touches(v) || v.touches(b) || (b.layers.len() >= 5 && b.corner(v))))
        {
            continue;
        }
        let mut section = b.clone();
        for f in measured {
            section.stop_at(f.a, f.b, f.t, true)
        }
        result.push(section);
    }
    result
}

fn v78_bands(page: &PageScan) -> (Vec<Band>, Vec<Band>) {
    let measured = frames(page);
    let known = from_frames(page, &measured);
    let added = returns::additions(page, &measured, &known);
    (known, added)
}
pub(crate) fn requests_v78(page: &PageScan) -> Vec<FinishRequirement> {
    let (known, added) = v78_bands(page);
    known.into_iter().chain(added).map(|b| b.query()).collect()
}
pub(super) fn recover_v78(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    select(page, true)
}
pub(super) fn recover(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    select(page, false)
}
fn select(page: &PageScan, with_returns: bool) -> Vec<(Wall, Vec<String>)> {
    if page.finish_visibility.as_ref().is_none_or(|vis| {
        vis.receipts.is_empty() && (!with_returns || vis.layered_partition_cuts.is_empty())
    }) {
        return vec![];
    }
    let (known, added) = if with_returns {
        v78_bands(page)
    } else {
        (candidates(page), vec![])
    };
    let mut clipped = vec![];
    let mut complete = |b: &Band| {
        let req = b.query();
        if receipt_for(page, &req).is_some() {
            return true;
        }
        if with_returns {
            for [p, q, r, s] in crate::finish_visibility::layer_remainders(page, &req) {
                let a = (p + s) * 0.5;
                let end = (q + r) * 0.5;
                if a.distance(end) >= 1.15 * b.t {
                    clipped.push(Band {
                        a,
                        b: end,
                        ..b.clone()
                    });
                }
            }
        }
        false
    };
    let mut proven: Vec<_> = known.into_iter().filter(&mut complete).collect();
    let original = proven.len();
    proven.extend(added.into_iter().filter(complete));
    let intact = proven.len();
    if clipped.len().saturating_add(intact) <= 2048 {
        proven.extend(clipped);
    }
    proven
        .iter()
        .cloned()
        .enumerate()
        .filter_map(|(i, mut b)| {
            let is_return = i >= original;
            let targets = if is_return {
                &proven[..intact]
            } else {
                &proven[..original]
            };
            for other in targets {
                b.stop_at(other.a, other.b, other.t, false);
                if is_return {
                    returns::trim_roundoff(&mut b, other)
                }
            }
            if b.a.distance(b.b)
                <= b.t
                    * if i >= intact {
                        1.15
                    } else if is_return {
                        0.08
                    } else {
                        1.
                    }
            {
                return None;
            }
            let wall = Wall {
                id: String::new(),
                page: page.page_number,
                start: b.a,
                end: b.b,
                thickness: b.t,
                body: BodyEvidence::ParallelFaces,
                curve: None,
                source_ids: b.ids.clone(),
                requires_review: true,
            };
            Some((wall, b.ids))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stem(end: f64) -> Band {
        Band {
            a: Point::new(120., 40.),
            b: Point::new(120., end),
            t: 6.,
            layers: vec![0.5, 4.8, 0.7],
            ids: vec![],
        }
    }
    #[test]
    fn stops_inside_measured_face_only_and_never_extends() {
        for (y, expected) in [
            (89.99999, 89.99999),
            (90.00001, 90.),
            (94., 90.),
            (105., 105.),
        ] {
            let mut s = stem(y);
            s.stop_at(Point::new(100., 100.), Point::new(190., 100.), 20., false);
            assert!((s.b.y - expected).abs() < 1e-9);
            assert_eq!(s.a.y, 40.);
        }
        let mut s = stem(94.);
        s.stop_at(Point::new(121., 100.), Point::new(190., 100.), 20., false);
        assert_eq!(s.b.y, 94.);
    }
    #[test]
    fn jamb_rounding_is_inward_only_and_profile_can_be_mirrored() {
        let mut s = stem(90.00001);
        s.stop_at(Point::new(120., 150.), Point::new(120., 90.), 6., true);
        assert!((s.b.y - 90.).abs() < 1e-9);
        let mut mirrored = s.clone();
        mirrored.layers.reverse();
        assert!(s.same(&mirrored));
        mirrored.layers[1] += 1.;
        assert!(!s.same(&mirrored));
    }
}
