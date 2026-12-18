//! Compare sections to the drawing's own width families. A repeating width
//! alone also describes tables and schedules: require an independent second
//! gauge, a composite core, or two independently drafted outline strokes.
use super::{PageScan, Point, Row, Shape, WORK, Wall, corners, overlaps};
use crate::{
    finish_visibility::VisiblePanel,
    model::{BodyEvidence, segment_iter},
    placement::sandwich,
};
use std::collections::HashSet;
mod profiles;
pub(super) use profiles::additional;

struct Run<'a> {
    p: &'a VisiblePanel,
    vertical: bool,
    center: f64,
    t: f64,
    lo: f64,
    hi: f64,
}
impl<'a> Run<'a> {
    fn new(p: &'a VisiblePanel) -> Option<Self> {
        let [a, _, b, _] = p.corners;
        let w = b.x - a.x;
        let h = b.y - a.y;
        let v = h > w;
        let t = w.min(h);
        if t <= 1e-5 || w.max(h) < 1.5 * t || w.max(h) > 120. * t {
            return None;
        }
        let (lo, hi, center) = if v {
            (a.y, b.y, (a.x + b.x) * 0.5)
        } else {
            (a.x, b.x, (a.y + b.y) * 0.5)
        };
        Some(Self {
            p,
            vertical: v,
            center,
            t,
            lo,
            hi,
        })
    }
    fn len(&self) -> f64 {
        self.hi - self.lo
    }
    fn same(&self, b: &Self) -> bool {
        (self.t - b.t).abs() <= 0.06 * self.t.min(b.t)
    }
    fn at(&self, u: f64) -> Point {
        if self.vertical {
            Point::new(self.center, u)
        } else {
            Point::new(u, self.center)
        }
    }
    fn touches(&self, b: &Self) -> bool {
        if self.vertical == b.vertical {
            return false;
        }
        let e = 0.005 * self.t.min(b.t);
        b.center + b.t * 0.5 >= self.lo - e
            && b.center - b.t * 0.5 <= self.hi + e
            && self.center + self.t * 0.5 >= b.lo - e
            && self.center - self.t * 0.5 <= b.hi + e
    }
    fn alongside(&self, b: &Self) -> bool {
        self.vertical == b.vertical
            && (self.center - b.center).abs() < 0.5 * (self.t + b.t) + 0.67 * self.t.min(b.t)
            && self.hi.min(b.hi) - self.lo.max(b.lo) > self.t.min(b.t)
    }

    // A later mask may remove the core from the visibility inventory.
    // Its raw rectangle may veto a lone facing but can never add material.
    fn faces_core(&self, points: &[Point]) -> bool {
        let [a, b, c, d] = points else { return false };
        let axis = |p: &Point| {
            if self.vertical {
                (p.y, p.x)
            } else {
                (p.x, p.y)
            }
        };
        let (x, y) = axis(a);
        let (u, v) = axis(c);
        let width = (y - v).abs();
        if !(0.46..=0.64).contains(&(width / self.t))
            || self.hi.min(x.max(u)) - self.lo.max(x.min(u)) < 2. * self.t
            || ((self.center - (y + v) * 0.5).abs() - (self.t + width) * 0.5).abs()
                > 0.0005 * self.t
        {
            return false;
        }
        (axis(b) == (x, v) && axis(d) == (u, y)) || (axis(d) == (x, v) && axis(b) == (u, y))
    }
}

fn family(r: &Run<'_>, runs: &[Run<'_>]) -> bool {
    let mut counts = [0, 0];
    let mut sum = 0.;
    let mut longest: f64 = 0.;
    let mut ids = HashSet::new();
    for b in runs.iter().filter(|b| r.same(b)) {
        counts[b.vertical as usize] += 1;
        ids.insert(&b.p.source_ids);
        sum += b.len();
        longest = longest.max(b.len() / b.t);
    }
    counts[0] >= 2 && counts[1] >= 2 && sum >= 35. * r.t && ids.len() >= 3 && longest >= 12.
}

type Line<'a> = (&'a str, Point, Point);
fn faces(r: &Run<'_>, lines: &[Line<'_>]) -> Option<Vec<String>> {
    let mut proof = vec![];
    for side in [-0.5, 0.5] {
        let mut spans = vec![];
        for &(id, a, b) in lines {
            let f = |p: Point| if r.vertical { (p.y, p.x) } else { (p.x, p.y) };
            let (x, y) = f(a);
            let (u, v) = f(b);
            let h = r.center + side * r.t;
            if (y - h).abs().max((v - h).abs()) > 0.003 * r.t
                || x.max(u) <= r.lo
                || x.min(u) >= r.hi
            {
                continue;
            }
            spans.push((x.min(u).max(r.lo), x.max(u).min(r.hi), id));
            if spans.len() > 128 {
                return None;
            }
        }
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut last = r.lo;
        let mut length = 0.;
        for (lo, hi, id) in spans {
            if hi > last {
                length += hi - last.max(lo);
                proof.push(id.to_owned());
                last = hi;
            }
        }
        if length < 0.90 * r.len() {
            return None;
        }
    }
    Some(proof)
}

pub(super) fn select(page: &PageScan) -> Vec<Row> {
    let Some(inventory) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    select_observed(page, &inventory.visible_panels)
}

pub(super) fn select_observed(page: &PageScan, panels: &[VisiblePanel]) -> Vec<Row> {
    if !(6..=2048).contains(&panels.len()) {
        return vec![];
    }
    let mut excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|d| &d.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut lines = vec![];
    let mut raw_rectangles = vec![];
    for p in &page.primitives {
        if let Shape::Polyline {
            points,
            filled: true,
            closed: true,
        } = &p.shape
            && points.len() == 4
            && p.layer.is_none()
        {
            raw_rectangles.push(points.as_slice());
        }
        if p.layer_category_override.is_some() {
            excluded.insert(&p.id);
        }
        if matches!(
            p.shape,
            Shape::Line { .. } | Shape::Polyline { filled: false, .. }
        ) && !p
            .layer
            .as_deref()
            .is_some_and(crate::placement::paired_fill::accepts)
            && p.id.starts_with("pdf:")
            && !p.id.contains(":clip:")
        {
            for (a, b) in segment_iter(&p.shape) {
                if lines.len() >= 80_000 {
                    return vec![];
                }
                lines.push((p.id.as_str(), a, b));
            }
        }
    }
    let visible = sandwich::combine(panels);
    let mut runs: Vec<_> = visible
        .iter()
        .filter(|p| p.source_ids.iter().all(|id| !excluded.contains(id)))
        .filter_map(Run::new)
        .collect();
    if runs.len() > 2048
        || runs
            .iter()
            .filter(|r| r.p.source_ids.len() == 2)
            .count()
            .saturating_mul(lines.len())
            .saturating_add(runs.len().saturating_mul(raw_rectangles.len()))
            > WORK
    {
        return vec![];
    }
    runs.sort_by(|a, b| (b.t * b.len()).total_cmp(&(a.t * a.len())));
    let good: Vec<_> = runs.iter().map(|r| family(r, &runs)).collect();
    let sandwich = runs.iter().any(|r| r.p.source_ids.len() >= 3);
    // A second common gauge in a remote logo or title block is not evidence.
    // Require a physical joint between the two families in this drawing.
    let mut contacts = vec![false; runs.len()];
    for (i, a) in runs.iter().enumerate() {
        if !good[i] || a.p.source_ids.len() != 1 {
            continue;
        }
        contacts[i] = runs.iter().enumerate().any(|(j, b)| {
            let ratio = a.t.max(b.t) / a.t.min(b.t);
            (good[j] || b.p.source_ids.len() >= 3) && (2.25..=4.6).contains(&ratio) && a.touches(b)
        });
    }
    let mut selected: Vec<Row> = vec![];
    for (i, r) in runs.iter().enumerate() {
        let n = r.p.source_ids.len();
        if !good[i] && n < 3
            || runs
                .iter()
                .enumerate()
                .any(|(j, q)| i != j && r.alongside(q))
        {
            continue;
        }
        let mut proof = vec![];
        let peer = runs
            .iter()
            .find(|q| r.same(q) && q.vertical != r.vertical && q.p.source_ids != r.p.source_ids);
        if let Some(peer) = peer {
            proof.extend(peer.p.source_ids.clone())
        } else if n < 3 {
            continue;
        }
        if n == 2 {
            if r.len() < 4. * r.t {
                continue;
            }
            let Some(ids) = faces(r, &lines) else {
                continue;
            };
            proof.extend(ids);
        } else if n == 1 {
            if sandwich && raw_rectangles.iter().any(|ps| r.faces_core(ps)) {
                continue;
            }
            if !contacts
                .iter()
                .zip(&runs)
                .any(|(&touch, q)| touch && r.same(q))
            {
                continue;
            }
            let witness = runs.iter().enumerate().find(|(j, q)| {
                let ratio = r.t.max(q.t) / r.t.min(q.t);
                (good[*j] || q.p.source_ids.len() >= 3) && (2.25..=4.6).contains(&ratio)
            });
            let Some((_, witness)) = witness else {
                continue;
            };
            proof.extend(witness.p.source_ids.clone());
            let contact = runs
                .iter()
                .enumerate()
                .find(|(j, q)| (good[*j] || q.p.source_ids.len() >= 3) && r.touches(q));
            if let Some((_, q)) = contact {
                proof.extend(q.p.source_ids.clone())
            } else if sandwich || r.len() < 6. * r.t {
                continue;
            }
        } else {
            proof.extend(r.p.source_ids.clone());
        }
        let (mut lo, mut hi) = (r.lo, r.hi);
        for (w, _) in &selected {
            let q = corners(w.start, w.end, w.thickness);
            if !overlaps(corners(r.at(lo), r.at(hi), r.t), q, 1e-7) {
                continue;
            }
            let (mut a, mut b) = (f64::INFINITY, f64::NEG_INFINITY);
            for p in q {
                let x = if r.vertical { p.y } else { p.x };
                a = a.min(x);
                b = b.max(x)
            }
            let e = r.t.max(w.thickness) * 1.2;
            if a <= lo && b - lo <= e {
                lo = b
            } else if b >= hi && hi - a <= e {
                hi = a
            } else {
                hi = lo;
                break;
            }
        }
        if hi - lo < (if n >= 3 { 1.5 } else { 2. }) * r.t {
            continue;
        }
        selected.push((
            Wall {
                id: String::new(),
                page: page.page_number,
                start: r.at(lo),
                end: r.at(hi),
                thickness: r.t,
                curve: None,
                body: BodyEvidence::FilledBody,
                source_ids: r.p.source_ids.clone(),
                requires_review: true,
            },
            proof,
        ));
    }
    selected
}
