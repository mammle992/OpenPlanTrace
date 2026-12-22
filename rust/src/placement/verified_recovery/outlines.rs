//! Thick lines often stop at the jamb while a much thinner window frame
//! continues. Only the common projection of the heavy pen pair is solid.
use super::{Bar, BodyEvidence, PageScan, Point, Row, Shape, Wall, WallReason, WallStatus};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
struct Rule<'a> {
    id: &'a str,
    v: bool,
    c: f64,
    lo: f64,
    hi: f64,
}
impl<'a> Rule<'a> {
    fn new(id: &'a str, a: Point, b: Point, eps: f64) -> Option<Self> {
        let v = (b.y - a.y).abs() > (b.x - a.x).abs();
        let [p, q] = [a, b].map(|p| if v { Point::new(p.y, p.x) } else { p });
        if (p.y - q.y).abs() > eps || (p.x - q.x).abs() <= eps {
            return None;
        }
        Some(Self {
            id,
            v,
            c: (p.y + q.y) * 0.5,
            lo: p.x.min(q.x),
            hi: p.x.max(q.x),
        })
    }
    fn pair(self, b: Self, pen: f64) -> Option<Bar<'a>> {
        let (lo, hi) = (self.lo.max(b.lo), self.hi.min(b.hi));
        let t = (self.c - b.c).abs();
        if self.v != b.v || self.id == b.id || t < 3. * pen || hi - lo < 2.1 * t {
            return None;
        }
        Some(Bar {
            id: self.id,
            c: (self.c + b.c) * 0.5,
            v: self.v,
            lo,
            hi,
            t,
            ink: true,
        })
    }
    fn intrudes(self, r: Bar<'_>, eps: f64) -> bool {
        let (lo, hi) = (r.c - r.t * 0.5, r.c + r.t * 0.5);
        let (a, b, x, y) = if self.v == r.v {
            (r.lo, r.hi, lo, hi)
        } else {
            (lo, hi, r.lo, r.hi)
        };
        self.c > x + eps && self.c < y - eps && self.hi > a + eps && self.lo < b - eps
    }
    fn terminates(self, r: Bar<'_>, at: f64, eps: f64) -> bool {
        let contact = |x: f64| ((x - r.c).abs() - 0.5 * r.t).abs() <= eps;
        self.v != r.v
            && (self.c - at).abs() <= eps
            && self.hi - self.lo >= 0.5 * r.t
            && (contact(self.lo) || contact(self.hi))
    }
}

pub(super) fn pairs(page: &PageScan) -> Vec<Row> {
    let Some(ds) = page.placement_decisions.as_deref() else {
        return vec![];
    };
    let anchors: Vec<_> = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(w, d)| {
            d.status == WallStatus::Ready
                && d.reason == WallReason::ContrastingBentWallFaces
                && w.body == BodyEvidence::ParallelFaces
        })
        .map(|(w, _)| w)
        .collect();
    if !(2..=24).contains(&anchors.len()) {
        return vec![];
    }
    let mut pen = 0f64;
    let mut widths = HashMap::new();
    for p in &page.primitives {
        if p.layer.is_some()
            || p.layer_category_override.is_some()
            || matches!(p.shape, Shape::Image { .. })
        {
            return vec![];
        }
        if let Some(t) = p.stroke_width {
            widths.insert(&p.id, t);
            pen = pen.max(t);
        }
    }
    let gauge = anchors[0].thickness;
    let eps = pen * 0.0001;
    if !(6.0..=20.0).contains(&(gauge / pen))
        || !anchors.iter().all(|w| {
            (w.thickness - gauge).abs() < eps
                && w.source_ids.len() >= 2
                && w.source_ids.iter().all(|id| widths.get(id) == Some(&pen))
        })
    {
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
    let mut lines = vec![];
    for p in &page.primitives {
        if p.stroke_width == Some(pen)
            && !excluded.contains(&p.id)
            && let Shape::Line { start, end } = p.shape
            && let Some(r) = Rule::new(&p.id, start, end, eps)
        {
            lines.push(r);
        }
    }
    if lines.len() > 512 {
        return vec![];
    }
    // A second gauge must be independently observed on both axes,
    // including multiple long sections, at the very same pen weight.
    let walls: Vec<_> = page
        .walls
        .iter()
        .filter(|w| {
            w.body == BodyEvidence::ParallelFaces
                && w.curve.is_none()
                && w.start.distance(w.end) > 12. * w.thickness
                && (0.3..=0.6).contains(&(w.thickness / gauge))
                && w.source_ids
                    .iter()
                    .filter(|id| widths.get(*id) == Some(&pen))
                    .take(2)
                    .count()
                    == 2
        })
        .collect();
    let mut inner = None;
    for w in &walls {
        let mut count = [0; 2];
        for x in &walls {
            if (x.thickness - w.thickness).abs() < eps {
                let d = x.end - x.start;
                count[(d.x.abs() < d.y.abs()) as usize] += 1;
            }
        }
        if count[0] >= 2 && count[1] >= 2 {
            if inner.is_some_and(|t: f64| (t - w.thickness).abs() > eps) {
                return vec![];
            }
            inner = Some(w.thickness);
        }
    }
    let Some(inner) = inner else { return vec![] };
    let mut left = 2_000_000usize;
    let mut out = vec![];
    let mut support = [0; 2];
    for (i, &a) in lines.iter().enumerate() {
        for &b in &lines[i + 1..] {
            let Some(r) = a.pair(b, pen) else { continue };
            let outer = (r.t - gauge).abs() < eps;
            if !outer && ((r.t - inner).abs() > eps || r.len() < 3. * r.t) {
                continue;
            }
            let Some(rem) = left.checked_sub(lines.len() * 3) else {
                return vec![];
            };
            left = rem;
            if lines.iter().any(|p| p.intrudes(r, eps)) {
                continue;
            }
            let end = |at| lines.iter().find(|p| p.terminates(r, at, eps));
            let (Some(l), Some(h)) = (end(r.lo), end(r.hi)) else {
                continue;
            };
            if outer {
                support[r.v as usize] += 1
            }
            let mut proof = vec![l.id.to_owned(), h.id.to_owned()];
            for w in &anchors {
                proof.extend(w.source_ids.iter().cloned())
            }
            out.push((
                Wall {
                    id: String::new(),
                    page: page.page_number,
                    start: r.at(r.lo),
                    end: r.at(r.hi),
                    thickness: r.t,
                    body: BodyEvidence::ParallelFaces,
                    curve: None,
                    source_ids: vec![a.id.to_owned(), b.id.to_owned()],
                    requires_review: true,
                },
                proof,
            ));
        }
    }
    if support[0] < 2 || support[1] < 2 {
        return vec![];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glazing_never_continues_the_common_run() {
        let a = Rule {
            id: "one",
            v: true,
            c: 12.,
            lo: 0.,
            hi: 90.,
        };
        let b = Rule {
            id: "two",
            v: true,
            c: 24.,
            lo: 7.,
            hi: 69.,
        };
        let r = a.pair(b, 1.).unwrap();
        assert_eq!((r.lo, r.hi), (7., 69.));
        let q = Rule {
            id: "cap",
            v: false,
            c: 69.,
            lo: 12.,
            hi: 24.,
        };
        assert!(q.terminates(r, r.hi, 0.001));
        assert!(!q.intrudes(r, 0.001));
        assert!(Rule { c: 68., ..q }.intrudes(r, 0.001));
        assert!(Rule { c: 14., ..b }.intrudes(r, 0.001));
        assert!(
            a.pair(
                Rule {
                    lo: 89.,
                    hi: 160.,
                    ..b
                },
                1.
            )
            .is_none()
        );
    }
}
