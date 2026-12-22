//! Grow a pair of independently measured wall gauges from proved door
//! jambs. Only the visible rectangular ink may become material. Missing
//! spans, even at an otherwise convincing corner, stay open.
use super::{
    WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::model::{BodyEvidence, PageScan, Point, Shape, Wall};
use std::collections::{HashMap, HashSet};

mod outlines;

#[derive(Clone, Copy)]
struct Bar<'a> {
    id: &'a str,
    v: bool,
    t: f64,
    c: f64,
    lo: f64,
    hi: f64,
    ink: bool,
}

impl<'a> Bar<'a> {
    fn new(id: &'a str, [a, _, b, _]: [Point; 4], ink: bool) -> Option<Self> {
        let v = b.y - a.y > b.x - a.x;
        let [p, q] = [a, b].map(|p| if v { Point::new(p.y, p.x) } else { p });
        let t = q.y - p.y;
        (t > 1e-5 && (1.75..=100.).contains(&((q.x - p.x) / t))).then_some(Self {
            id,
            v,
            t,
            c: (q.y + p.y) * 0.5,
            lo: p.x,
            hi: q.x,
            ink,
        })
    }
    fn at(self, x: f64) -> Point {
        if self.v {
            Point::new(self.c, x)
        } else {
            Point::new(x, self.c)
        }
    }
    fn gauge(self, t: f64) -> bool {
        (self.t - t).abs() <= 0.003 * self.t.min(t)
    }
    fn len(self) -> f64 {
        self.hi - self.lo
    }
    fn crosses(self, b: Self) -> bool {
        self.v != b.v
            && self.hi >= b.c - 0.5 * b.t
            && self.lo <= b.c + 0.5 * b.t
            && b.hi >= self.c - 0.5 * self.t
            && b.lo <= self.c + 0.5 * self.t
    }
    fn joined(self, b: Self) -> bool {
        if !self.crosses(b) {
            return false;
        }
        let contact = |a: Self, b: Self| {
            a.lo <= b.c && a.hi >= b.c && ((b.lo - a.c).abs().min((b.hi - a.c).abs()) <= 0.51 * a.t)
        };
        contact(self, b) || contact(b, self)
    }
    // A return may own a terminal overlap, never the middle of a run.
    // Project the entire existing body to avoid a double-thick corner.
    fn trim(&mut self, q: [Point; 4]) -> bool {
        let axis = (q[1] - q[0]).unit();
        if (if self.v { axis.y } else { axis.x }).abs() > 1e-6 {
            return false;
        }
        let xs = q.map(|p| if self.v { p.y } else { p.x });
        let a = xs.into_iter().fold(f64::INFINITY, f64::min);
        let b = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
        if a <= self.lo {
            self.lo = b
        } else if b >= self.hi {
            self.hi = a
        } else {
            return false;
        }
        self.len() >= 2. * self.t
    }
}

fn family(t: f64, runs: &[Bar<'_>]) -> bool {
    let mut n = [0, 0];
    let mut dark = 0;
    let mut longest = 0f64;
    for r in runs.iter().filter(|r| r.gauge(t)) {
        n[r.v as usize] += 1;
        dark += usize::from(r.ink);
        longest = longest.max(r.len() / t);
    }
    n[0] >= 3 && n[1] >= 3 && dark >= 3 && longest >= 12.
}

type Row = (Wall, Vec<String>);

pub(crate) fn recover(page: &PageScan) -> Vec<Row> {
    let mut out = jamb_families(page);
    out.extend(masonry(page));
    out.extend(outlines::pairs(page));
    out
}

fn jamb_families(page: &PageScan) -> Vec<Row> {
    let Some(vis) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    let Some(ds) = page.placement_decisions.as_deref() else {
        return vec![];
    };
    if page.walls.len() != ds.len()
        || vis.visible_panels.len() > 512
        || page.primitives.len() > 20000
    {
        return vec![];
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let jambs: Vec<_> = ready
        .iter()
        .filter(|(_, d)| d.reason == WallReason::SourceBoundedVisibleStock)
        .collect();
    if jambs.len() < 2 {
        return vec![];
    }
    let excluded: HashSet<_> = page
        .objects
        .iter()
        .flat_map(|o| &o.source_ids)
        .chain(
            page.withheld_walls
                .iter()
                .flatten()
                .flat_map(|w| &w.wall.source_ids),
        )
        .collect();
    let mut sources = HashMap::new();
    for p in &page.primitives {
        if p.layer.is_none()
            && p.layer_category_override.is_none()
            && !excluded.contains(&p.id)
            && let Shape::Polyline {
                points,
                closed: true,
                filled: true,
            } = &p.shape
            && let Some(rect) = super::dark_stock::envelope(points)
        {
            sources.insert(&p.id, rect);
        }
    }
    let mut runs: Vec<_> = vis
        .visible_panels
        .iter()
        .filter_map(|p| {
            let [id] = p.source_ids.as_slice() else {
                return None;
            };
            if sources.get(id) != Some(&p.corners) {
                return None;
            }
            Bar::new(id, p.corners, vis.dark_stock_ids.binary_search(id).is_ok())
        })
        .collect();
    // The thinner gauge must occur at independently verified jambs.
    let Some(anchor) = jambs
        .iter()
        .map(|(w, _)| w.thickness)
        .min_by(f64::total_cmp)
    else {
        return vec![];
    };
    if !family(anchor, &runs)
        || jambs
            .iter()
            .filter(|(w, _)| (w.thickness - anchor).abs() < 0.003 * anchor)
            .count()
            < 2
    {
        return vec![];
    }
    let Some(outer) = runs
        .iter()
        .find(|r| (2.25..=4.6).contains(&(r.t / anchor)) && family(r.t, &runs))
        .map(|r| r.t)
    else {
        return vec![];
    };
    runs.retain(|r| r.gauge(anchor) || r.gauge(outer));
    if !runs
        .iter()
        .any(|r| r.gauge(anchor) && runs.iter().any(|q| q.gauge(outer) && r.joined(*q)))
    {
        return vec![];
    }
    let obstacles = occupied(page, &ready);
    if runs.len().saturating_mul(obstacles.len() + runs.len()) > 2_000_000 {
        return vec![];
    }
    runs.sort_by(|a, b| (b.len() * b.t).total_cmp(&(a.len() * a.t)));
    let mut result: Vec<Row> = vec![];
    'candidate: for &r in &runs {
        if r.len() < 4. * r.t {
            continue;
        }
        let Some(mate) = runs.iter().find(|q| r.joined(**q)) else {
            continue;
        };
        let mut section = r;
        let mut proof = vec![mate.id.to_string()];
        for (j, _) in &jambs {
            proof.extend(j.source_ids.iter().cloned());
        }
        for (q, material) in obstacles
            .iter()
            .map(|o| (o.outline, o.host.is_some()))
            .chain(
                result
                    .iter()
                    .map(|(w, _)| (corners(w.start, w.end, w.thickness), true)),
            )
        {
            if overlaps(
                corners(section.at(section.lo), section.at(section.hi), r.t),
                q,
                1e-7,
            ) && (!material || !section.trim(q))
            {
                continue 'candidate;
            }
        }
        if section.len() < 0.75 * r.len() {
            continue;
        }
        let w = Wall {
            id: format!("verified-body:p{}:{}", page.page_number, result.len() + 1),
            page: page.page_number,
            start: r.at(section.lo),
            end: r.at(section.hi),
            thickness: r.t,
            body: BodyEvidence::FilledBody,
            curve: None,
            source_ids: vec![r.id.into()],
            requires_review: true,
        };
        let rect = corners(w.start, w.end, w.thickness);
        if obstacles
            .iter()
            .map(|o| o.outline)
            .chain(
                result
                    .iter()
                    .map(|(w, _)| corners(w.start, w.end, w.thickness)),
            )
            .any(|q| overlaps(rect, q, 1e-7) || beside_ready_wall(&w, q))
        {
            continue;
        }
        proof.retain(|id| id != r.id);
        proof.sort();
        proof.dedup();
        result.push((w, proof));
    }
    result
}

// A pair of masonry jambs must be separate, collinear solids, not two
// leaves coincident with an opening symbol or two sides of one object.
fn borders(a: Bar<'_>, b: Bar<'_>, start: Point, end: Point) -> bool {
    let eps = 0.001 * a.t;
    a.id != b.id
        && a.v == b.v
        && a.gauge(b.t)
        && (a.c - b.c).abs() <= eps
        && (2.0..=10.0).contains(&((b.lo - a.hi) / a.t))
        && a.at(a.hi).distance(start) <= eps
        && b.at(b.lo).distance(end) <= eps
}

// This is stricter than an axis crossing. A return must physically end
// flush on a side of its neighbour and be supported across the full cap.
fn flush(a: Bar<'_>, b: Bar<'_>) -> bool {
    let eps = a.t.min(b.t) * 0.001;
    a.v != b.v
        && a.lo <= b.c - 0.5 * b.t + eps
        && a.hi >= b.c + 0.5 * b.t - eps
        && ((b.lo - a.c - 0.5 * a.t).abs() <= eps || (b.hi - a.c + 0.5 * a.t).abs() <= eps)
}

fn masonry(page: &PageScan) -> Vec<Row> {
    let Some(vis) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    if vis.visible_core_ids.is_empty() || page.openings.len() > 256 {
        return vec![];
    }
    let mut accepted = HashSet::<&str>::new();
    for (w, d) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if d.status == WallStatus::Ready
            && d.reason == WallReason::SourceBoundedWallSection
            && w.body == BodyEvidence::FilledBody
        {
            accepted.extend(w.source_ids.iter().map(String::as_str));
        }
    }
    if accepted.is_empty() {
        return vec![];
    }
    let excluded: HashSet<_> = page
        .objects
        .iter()
        .flat_map(|o| &o.source_ids)
        .chain(
            page.withheld_walls
                .iter()
                .flatten()
                .flat_map(|w| &w.wall.source_ids),
        )
        .collect();
    let mut layers = std::collections::BTreeMap::<&str, Vec<Bar<'_>>>::new();
    for p in &page.primitives {
        if let Shape::Polyline {
            closed: true,
            filled: true,
            points,
        } = &p.shape
            && super::semantic_faces::masonry(p)
            && !excluded.contains(&p.id)
            && let Some(rect) = super::dark_stock::envelope(points)
            && let Some(bar) = Bar::new(
                &p.id,
                rect,
                vis.visible_core_ids.binary_search(&p.id).is_ok(),
            )
        {
            layers.entry(p.layer_name()).or_default().push(bar);
        }
    }
    let mut out = vec![];
    for runs in layers.values() {
        if !(6..=128).contains(&runs.len()) || !runs.iter().any(|r| accepted.contains(r.id)) {
            continue;
        }
        let mut gates = Vec::new();
        for o in &page.openings {
            if o.evidence != crate::model::OpeningEvidence::WallGapSwing
                || o.swing_observations.is_empty()
            {
                continue;
            }
            let solids: Vec<_> = runs
                .iter()
                .filter(|r| o.source_ids.iter().any(|id| id == r.id))
                .collect();
            if solids.len() != 2 {
                continue;
            }
            let (a, b) = (*solids[0], *solids[1]);
            let (a, b) = if a.lo < b.lo { (a, b) } else { (b, a) };
            if borders(a, b, o.start, o.end) || borders(a, b, o.end, o.start) {
                gates.push((a, b, &o.swing_observations[0].arc_source_id));
            }
        }
        // A door schedule or a legend can repeat a width, but cannot
        // establish this two-axis joint network.
        if !gates.iter().any(|(a, _, _)| a.v) || !gates.iter().any(|(a, _, _)| !a.v) {
            continue;
        }
        for &r in runs {
            if !r.ink || r.len() < 3. * r.t {
                continue;
            }
            let Some((a, b, arc)) = gates.iter().find(|(a, _, _)| r.gauge(a.t)) else {
                continue;
            };
            let Some(mate) = runs.iter().find(|&&q| flush(r, q) || flush(q, r)) else {
                continue;
            };
            let mut proof = vec![
                a.id.to_string(),
                b.id.to_string(),
                (*arc).clone(),
                mate.id.to_string(),
            ];
            proof.retain(|id| id != r.id);
            out.push((
                Wall {
                    id: String::new(),
                    page: page.page_number,
                    start: r.at(r.lo),
                    end: r.at(r.hi),
                    thickness: r.t,
                    body: BodyEvidence::FilledBody,
                    curve: None,
                    source_ids: vec![r.id.to_string()],
                    requires_review: true,
                },
                proof,
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bar(id: &str, a: Point, b: Point) -> Bar<'_> {
        Bar::new(id, [a, b, b, a], true).unwrap()
    }

    #[test]
    fn exact_terminal_trims_but_no_crossing_or_parallel_fills() {
        let r = bar("partition", Point::new(0., 1.), Point::new(40., 3.));
        let mut q = r;
        assert!(q.trim(corners(Point::new(1., -4.), Point::new(1., 6.), 6.)));
        assert_eq!(q.lo, 4.);
        assert!(!q.trim(corners(Point::new(18., -4.), Point::new(18., 6.), 6.)));
        assert!(!q.trim(corners(Point::new(-4., 2.), Point::new(8., 2.), 2.)));
    }

    #[test]
    fn no_casework_gauge_from_short_shelves_or_a_remote_axis() {
        let a = bar("a", Point::new(0., 0.), Point::new(16., 2.));
        let b = bar("b", Point::new(25., 0.), Point::new(27., 16.));
        assert!(!a.joined(b));
        assert!(!family(2., &[a, a, a, b, b, b]));
    }

    #[test]
    fn masonry_requires_a_real_opening_and_flush_returns() {
        let a = bar("a", Point::new(0., 0.), Point::new(20., 4.));
        let b = bar("b", Point::new(32., 0.), Point::new(50., 4.));
        let start = Point::new(20., 2.);
        let end = Point::new(32., 2.);
        assert!(borders(a, b, start, end));
        assert!(!borders(a, b, start, end + Point::new(1., 0.)));
        assert!(!borders(a, Bar { c: b.c + 1., ..b }, start, end));
        let r = bar("return", Point::new(10., 4.), Point::new(13., 17.));
        assert!(flush(a, r));
        assert!(!flush(
            a,
            Bar {
                lo: r.lo + 0.1,
                ..r
            }
        ));
        assert!(!flush(a, Bar { c: a.hi, ..r }));
    }
}
