//! A return between two branches may have no previously accepted neighbour.
//! Require the independently extracted face pair and four continuous pens.
use super::*;
use crate::model::Shape;

impl Rails<'_> {
    pub(super) fn fully_visible(&self, page: &PageScan) -> bool {
        self.wall.into_iter().chain(self.stud).all(|mut q| {
            let p = |x| orient(Point::new(x, q.at(x)), q.vertical);
            q.pen = q.pen.or_else(|| {
                crate::input::local_pen::width(page, q.id, p(self.ends[0]), p(self.ends[1]))
            });
            q.visible(self.thickness)
        })
    }
}

pub(super) fn certified(page: &PageScan, run: &Rails<'_>, w: &Wall) -> bool {
    let t = w.thickness;
    if w.start.distance(w.end) < 3. * t || !run.fully_visible(page) {
        return false;
    }
    let same = |p: Point, q: Point| p.distance(q) <= 0.018 * t;
    unique(page.walls.iter().filter(|host| {
        host.body == BodyEvidence::ParallelFaces
            && host.curve.is_none()
            && (host.thickness - t).abs() <= 0.018 * t
            && (2..=3).contains(&host.source_ids.len())
            && run
                .wall
                .iter()
                .all(|q| host.source_ids.iter().any(|id| q.id == id))
            && ((same(host.start, w.start) && same(host.end, w.end))
                || (same(host.start, w.end) && same(host.end, w.start)))
    }))
    .is_some()
}

// A CAD export can stroke the same wall as part of a long polyline and
// once as a standalone segment. Only collapse exact, independently
// certified duplicates sharing the other three rails. Nearby axes,
// conflicting evidence or a different termination still veto both.
pub(super) fn collapse(rows: Vec<Row>) -> Vec<Row> {
    let mut out: Vec<Row> = vec![];
    for (w, ids) in rows {
        if let Some((old, proof)) = out.iter_mut().find(|(old, proof)| {
            old.start == w.start
                && old.end == w.end
                && old.thickness == w.thickness
                && *proof == ids
                && old
                    .source_ids
                    .iter()
                    .filter(|i| w.source_ids.contains(i))
                    .count()
                    == 3
        }) {
            proof.extend(
                w.source_ids
                    .into_iter()
                    .filter(|id| !old.source_ids.contains(id)),
            );
            proof.sort_unstable();
            proof.dedup();
        } else {
            out.push((w, ids));
        }
    }
    out
}

// Only the tip of an identified callout may overlap the fully visible
// wall. Its base and elbow must lie on the same side, outside the stock.
pub(super) fn pointer(
    run: &Rails<'_>,
    page: &PageScan,
    w: &Wall,
    bounds: (Point, Point),
) -> Option<[String; 2]> {
    let t = w.thickness;
    let v = w.start.x == w.end.x;
    let [l, r] = [w.start, w.end].map(|q| orient(q, v));
    let eligible = |p: &Primitive| {
        p.id.starts_with("pdf:") && !p.id.contains(":clip:") && p.layer_category_override.is_none()
    };
    let tip = unique(page.primitives.iter().filter(|p| {
        let Shape::Polyline {
            points,
            filled: true,
            closed: true,
        } = &p.shape
        else {
            return false;
        };
        let suffix = p
            .layer_name()
            .rsplit(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or("");
        eligible(p)
            && ["note", "notes", "symbol"]
                .iter()
                .any(|s| suffix.eq_ignore_ascii_case(s))
            && points.len() == 3
            && [false, true].into_iter().all(|swap| {
                let [a, b] = [bounds.0, bounds.1].map(|q| orient(q, swap).x);
                points
                    .iter()
                    .map(|&q| orient(q, swap).x)
                    .fold(f64::INFINITY, f64::min)
                    == a
                    && points
                        .iter()
                        .map(|&q| orient(q, swap).x)
                        .fold(f64::NEG_INFINITY, f64::max)
                        == b
            })
    }))?;
    let Shape::Polyline { points, .. } = &tip.shape else {
        return None;
    };
    let [a, b, c] = [points[0], points[1], points[2]].map(|p| orient(p, v));
    let base = (a + c) * 0.5;
    let d = b - base;
    let n = c - a;
    let side = (base.y - l.y).signum();
    // On a thick wall a short leader can point at the nearer stud.
    // Its base must still be fully outside the stock and its tip must
    // stop on that stud rather than passing into an arbitrary filled mark.
    let stud_tip = run.stud.iter().any(|q| (q.at(b.x) - b.y).abs() < 0.012 * t)
        && [a, c].iter().all(|p| side * (p.y - l.y) > t);
    let short = d.norm() < 1.25 * t;
    if !(0.8..2.).contains(&(d.norm() / t))
        || (short && !stud_tip)
        || !(0.26..0.4).contains(&(n.norm() / d.norm()))
        || n.unit().dot(d.unit()).abs() > 0.025
        || [a, c].iter().any(|p| side * (p.y - l.y) < 0.6 * t)
        || [a, b, c]
            .iter()
            .any(|p| p.x <= l.x + 0.8 * t || p.x >= r.x - 0.8 * t)
        || (b.y - l.y).abs() > t * 0.42
    {
        return None;
    }
    let shaft = unique(page.primitives.iter().filter(|p| {
        if !eligible(p)
            || p.layer != tip.layer
            || !p
                .stroke_width
                .is_some_and(|k| (0.05..0.15).contains(&(k / t)))
        {
            return false;
        }
        let Shape::Polyline {
            points,
            filled: false,
            closed: false,
        } = &p.shape
        else {
            return false;
        };
        let [q, m, z] = points.as_slice() else {
            return false;
        };
        let [q, m, z] = [*q, *m, *z].map(|p| orient(p, v));
        base.distance(q) < 0.012 * t
            && (q - m).unit().dot(d.unit()) > 0.9998
            && q.distance(m) > d.norm() * (if short { 2. } else { 1. })
            && m.distance(z) > 0.4 * t
            && [m, z].iter().all(|p| side * (p.y - l.y) > t)
    }))?;
    Some([tip.id.clone(), shaft.id.clone()])
}
