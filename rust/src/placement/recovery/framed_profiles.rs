//! On some sparse vector pages one fill describes several connected walls.
//! A window drawing is evidence for the material *beside* it. Never emit the
//! frame or the lines inside it as a wall, or infer a new opacity receipt.
use super::{PageScan, Point, Row, Shape, Wall};
use crate::{
    finish_visibility::VisibilityStatus,
    input::raster::PdfRoute,
    model::{BodyEvidence, Primitive},
    placement::slabs,
};
use std::collections::HashSet;

fn xy(p: Point, vertical: bool) -> Point {
    if vertical { Point::new(p.y, p.x) } else { p }
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub(crate) sources: [usize; 4],
    pub(crate) vertical: bool,
    pub(crate) lo: f64,
    pub(crate) hi: f64,
    pub(crate) axis: f64,
    pub(crate) depth: f64,
}

// A rectangle and three independent strokes. Both short posts must run
// between the faces and the middle rail must terminate on the posts.
pub(crate) fn frame(i: usize, paths: &[Primitive], budget: &mut usize) -> Option<Frame> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: false,
    } = &paths[i].shape
    else {
        return None;
    };
    let &[a, b, c, d] = points.as_slice() else {
        return None;
    };
    if !(a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y
        || a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x)
    {
        return None;
    }
    let vertical = (a.y - c.y).abs() > (a.x - c.x).abs();
    let (a, c) = (xy(a, vertical), xy(c, vertical));
    let (lo, hi) = (a.x.min(c.x), a.x.max(c.x));
    let (top, bot) = (a.y.min(c.y), a.y.max(c.y));
    let depth = bot - top;
    if depth <= 1e-5 || !(4.0..=24.).contains(&((hi - lo) / depth)) {
        return None;
    }
    let axis = (top + bot) * 0.5;
    // PDF writers can emit all the outlines before any of the rails.
    // Match by local coordinates. Keep original indices for paint replay.
    // A second qualifying mark is ambiguous, regardless of draw order.
    *budget = budget.saturating_sub(paths.len());
    if *budget == 0 {
        return None;
    }
    let (mut left, mut right, mut rail) = (None, None, None);
    for (index, path) in paths.iter().enumerate() {
        let Shape::Line { start, end } = path.shape else {
            continue;
        };
        let (s, t) = (xy(start, vertical), xy(end, vertical));
        if s.x == t.x
            && (s.y.min(t.y) - top).abs() < 0.01 * depth
            && (s.y.max(t.y) - bot).abs() < 0.01 * depth
        {
            for (slot, delta) in [(&mut left, s.x - lo), (&mut right, hi - s.x)] {
                if (0.2..=0.7).contains(&(delta / depth)) && slot.replace((index, s.x)).is_some() {
                    return None;
                }
            }
        } else if s.y == t.y && (s.y - axis).abs() <= 0.04 * depth {
            let (x, y) = (s.x.min(t.x), s.x.max(t.x));
            if [x - lo, hi - y]
                .iter()
                .all(|gap| (0.19..=0.71).contains(&(gap / depth)))
                && rail.replace((index, x, y)).is_some()
            {
                return None;
            }
        }
    }
    let (l, left) = left?;
    let (r, right) = right?;
    let (bar, x, y) = rail?;
    if ((left - lo) - (hi - right)).abs() > 0.08 * depth
        || (x - left).abs() > 0.01 * depth
        || (y - right).abs() > 0.01 * depth
    {
        return None;
    }
    Some(Frame {
        sources: [i, l, r, bar],
        vertical,
        lo,
        hi,
        axis,
        depth,
    })
}

type Cell = [Point; 4];
struct Profile<'a> {
    source: usize,
    points: &'a [Point],
    cells: Vec<Cell>,
}

// Require the exposed cross section at the jamb and both faces returning
// into material. A profile's bounding box cannot establish either face.
fn jamb(f: Frame, profiles: &[Profile<'_>], left: bool) -> Option<(usize, f64)> {
    let mut found = None;
    let x = if left { f.lo } else { f.hi };
    let dir = if left { -1. } else { 1. };
    for (j, p) in profiles.iter().enumerate() {
        let n = p.points.len();
        let at = |k: usize| xy(p.points[k % n], f.vertical);
        for k in 0..n {
            let (a, b) = (at(k), at(k + 1));
            let t = (a.y - b.y).abs();
            if a.x == b.x
                && (1.8..=3.8).contains(&(t / f.depth))
                && (a.x - x).abs() < 0.06 * t
                && (0.5 * (a.y + b.y) - f.axis).abs() < 0.04 * t
                && (at(k + n - 1).x - a.x) * dir > 0.15 * t
                && (at(k + 2).x - a.x) * dir > 0.15 * t
            {
                if found.is_some() {
                    return None;
                }
                found = Some((j, t));
            }
        }
    }
    found
}

fn clear(cell: Cell, source: usize, covers: &[(usize, Point, Point)]) -> bool {
    let [a, _, b, _] = cell;
    !covers
        .iter()
        .any(|&(i, c, d)| i > source && a.x < d.x && b.x > c.x && a.y < d.y && b.y > c.y)
}

struct Opening {
    frame: Frame,
    left: usize,
    right: usize,
    t: f64,
    stepped: bool,
}

// A thicker outside return may have extra stations at the reveal. Only
// accept an unbroken chain running past the opposite jamb's full depth,
// with material returning away from the window at both ends.
fn stepped_end(f: Frame, profiles: &[Profile<'_>], left: bool, t: f64) -> Option<usize> {
    let x = if left { f.lo } else { f.hi };
    let dir = if left { -1. } else { 1. };
    let mut found = None;
    for (index, p) in profiles.iter().enumerate() {
        let n = p.points.len();
        let at = |k: usize| xy(p.points[k % n], f.vertical);
        for k in 0..n {
            let a = at(k);
            if (a.x - x).abs() > 0.05 * t || (at(k + n - 1).x - a.x) * dir < 0.5 * t {
                continue;
            }
            let mut stop = k;
            while stop < k + n && at(stop + 1).x == a.x {
                stop += 1;
            }
            let b = at(stop);
            let depth = (a.y - b.y).abs();
            if (1.0..=2.).contains(&(depth / t))
                && (at(stop + 1).x - a.x) * dir > 0.5 * t
                && a.y.min(b.y) <= f.axis - 0.47 * t
                && a.y.max(b.y) >= f.axis + 0.47 * t
                && ((a.y - f.axis).abs().min((b.y - f.axis).abs()) - 0.5 * t).abs() < 0.04 * t
            {
                if found.is_some() {
                    return None;
                }
                found = Some(index);
            }
        }
    }
    found
}

// Both jamb blocks must terminate at actual, opposing edges on the two
// intermediate profiles. The circular sweep must run from post to leaf.
fn swing(
    ink: &[Primitive],
    f: Frame,
    t: f64,
    left: &Profile<'_>,
    right: &Profile<'_>,
    native: impl Fn(&Primitive) -> bool,
) -> Option<(Vec<usize>, f64, f64)> {
    let at = |p| xy(p, f.vertical);
    let side = |p: &Profile<'_>, sign: f64| {
        p.points
            .iter()
            .zip(p.points.iter().cycle().skip(1))
            .filter_map(|(&a, &b)| {
                let (a, b) = (at(a), at(b));
                (a.x == b.x && a.y.min(b.y) < f.axis - 0.42 * t && a.y.max(b.y) > f.axis + 0.42 * t)
                    .then_some(a.x * sign)
            })
            .max_by(f64::total_cmp)
            .map(|x| x * sign)
    };
    let (lo, hi) = (side(left, 1.)?, side(right, -1.)?);
    if !(1.8..=6.).contains(&((hi - lo) / t)) || lo - f.hi < 0.8 * t {
        return None;
    }
    let mut posts = [None, None];
    let mut arcs = vec![];
    for (i, p) in ink.iter().enumerate() {
        match &p.shape {
            Shape::Polyline {
                points,
                closed: true,
                filled: false,
            } if points.len() == 4 => {
                let [a, b, c, d] = std::array::from_fn(|k| at(points[k]));
                if !(a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y
                    || a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x)
                    || !(0.1..=0.22).contains(&((a.x - c.x).abs() / t))
                    || !(0.24..=0.5).contains(&((a.y - c.y).abs() / t))
                    || ((a.y + c.y) * 0.5 - f.axis).abs() > 0.03 * t
                    || !native(p)
                {
                    continue;
                }
                for (j, outer, inner, x) in [
                    (0, a.x.min(c.x), a.x.max(c.x), lo),
                    (1, a.x.max(c.x), a.x.min(c.x), hi),
                ] {
                    if (outer - x).abs() < 0.02 * t
                        && posts[j]
                            .replace((i, inner, a.y.min(c.y), a.y.max(c.y)))
                            .is_some()
                    {
                        return None;
                    }
                }
            }
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() < 0.02 && native(p) => {
                let end = |angle: f64| at(*center + Point::new(angle.cos(), angle.sin()) * *radius);
                arcs.push((i, at(*center), end(*start_angle), end(start_angle + sweep)));
                if arcs.len() > 64 {
                    return None;
                }
            }
            _ => {}
        }
    }
    let [Some(a), Some(b)] = posts else {
        return None;
    };
    let mut proof = None;
    for (i, c, u, v) in arcs {
        for (hinge, latch) in [(a, b), (b, a)] {
            for (open, shut) in [(u, v), (v, u)] {
                let eps = 0.035 * t;
                let hits = |p: Point, (_, x, y, z): (usize, f64, f64, f64)| {
                    (p.x - x).abs() < eps && (p.y - y).abs().min((p.y - z).abs()) < eps
                };
                if !hits(c, hinge)
                    || !hits(shut, latch)
                    || (shut.y - c.y).abs() > eps
                    || (open.x - c.x).abs() > eps
                {
                    continue;
                }
                let leaf = ink.get(i + 1)?;
                let Shape::Polyline {
                    points,
                    filled: false,
                    ..
                } = &leaf.shape
                else {
                    continue;
                };
                if !(4..=16).contains(&points.len()) || !native(leaf) {
                    continue;
                }
                if points.windows(2).any(|s| {
                    let (p, q) = (at(s[0]), at(s[1]));
                    p.distance(c)
                        .max(q.distance(open))
                        .min(p.distance(open).max(q.distance(c)))
                        < eps
                }) {
                    if proof.is_some() {
                        return None;
                    }
                    proof = Some((vec![a.0, b.0, i, i + 1], lo, hi));
                }
            }
        }
    }
    proof
}

fn recover(ink: &[Primitive], excluded: &HashSet<&str>, page: u32) -> Vec<Row> {
    let prefix = format!("pdf:p{page}:path:");
    let native = |p: &Primitive| {
        p.layer.is_none()
            && p.layer_category_override.is_none()
            && !excluded.contains(p.id.as_str())
            && p.id
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix(":subpath:1"))
                .and_then(|s| s.parse::<u64>().ok())
                .is_some_and(|n| n > 0)
    };
    let mut profiles = vec![];
    let mut covers = vec![];
    let mut vertices = 0;
    for (i, p) in ink.iter().enumerate() {
        if matches!(p.shape, Shape::Image { .. }) {
            return vec![];
        }
        let Shape::Polyline {
            points,
            closed,
            filled: true,
        } = &p.shape
        else {
            continue;
        };
        vertices += points.len();
        if vertices > 4096 || covers.len() >= 512 || points.is_empty() {
            return vec![];
        }
        let (mut lo, mut hi) = (points[0], points[0]);
        for q in points {
            if !q.finite() {
                return vec![];
            }
            lo.x = lo.x.min(q.x);
            lo.y = lo.y.min(q.y);
            hi.x = hi.x.max(q.x);
            hi.y = hi.y.max(q.y);
        }
        covers.push((i, lo, hi));
        if !*closed
            || !native(p)
            || !(8..=64).contains(&points.len())
            || points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .any(|(a, b)| a.x != b.x && a.y != b.y)
        {
            continue;
        }
        let cells = slabs::inscribed(points);
        if cells.is_empty() {
            continue;
        }
        profiles.push(Profile {
            source: i,
            points,
            cells,
        });
        if profiles.len() > 64 {
            return vec![];
        }
    }
    if profiles.len() < 3 {
        return vec![];
    }
    let mut gaps = vec![];
    let mut frames = 0;
    let mut work = super::WORK;
    for i in 0..ink.len() {
        let found = frame(i, ink, &mut work);
        if work == 0 {
            return vec![];
        }
        let Some(f) = found else { continue };
        frames += 1;
        if frames > 64 {
            return vec![];
        }
        if !f.sources.iter().all(|&id| native(&ink[id])) {
            continue;
        }
        let (left, right, t, stepped) = match (jamb(f, &profiles, true), jamb(f, &profiles, false))
        {
            (Some((l, t)), Some((r, u))) if (t - u).abs() <= 0.02 * t => (l, r, t, false),
            (Some((l, t)), None) => {
                let Some(r) = stepped_end(f, &profiles, false, t) else {
                    continue;
                };
                (l, r, t, true)
            }
            (None, Some((r, t))) => {
                let Some(l) = stepped_end(f, &profiles, true, t) else {
                    continue;
                };
                (l, r, t, true)
            }
            _ => continue,
        };
        if left == right {
            continue;
        }
        // Keep the clear span. Reject even a small intervening mask.
        let a = xy(Point::new(f.lo + 0.06 * t, f.axis - t * 0.5), f.vertical);
        let b = xy(Point::new(f.hi - 0.06 * t, f.axis + t * 0.5), f.vertical);
        if covers.iter().any(|&(k, c, d)| {
            let lo = xy(c, f.vertical);
            let hi = xy(d, f.vertical);
            let jamb_mask = |x: f64, j: usize| {
                k > profiles[j].source
                    && lo.x < x + 0.1 * t
                    && hi.x > x - 0.1 * t
                    && lo.y < f.axis + t * 0.5
                    && hi.y > f.axis - t * 0.5
            };
            if jamb_mask(f.lo, left) || jamb_mask(f.hi, right) {
                return true;
            }
            k != profiles[left].source
                && k != profiles[right].source
                && c.x < b.x
                && c.y < b.y
                && d.x > a.x
                && d.y > a.y
        }) {
            continue;
        }
        gaps.push(Opening {
            frame: f,
            left,
            right,
            t,
            stepped,
        });
    }
    let mut selected = vec![];
    let mut used = HashSet::new();
    for a in &gaps {
        for b in &gaps {
            let (f, g, t) = (a.frame, b.frame, a.t);
            if f.vertical != g.vertical
                || a.left == b.right
                || (t - b.t).abs() > 0.02 * t
                || (f.axis - g.axis).abs() > 0.03 * t
                || (f.depth - g.depth).abs() > 0.03 * t
                || !(2.0..=18.).contains(&((g.lo - f.hi) / t))
            {
                continue;
            }
            let group = [a.left, a.right, b.right].map(|j| &profiles[j]);
            let tests =
                group.iter().map(|p| p.cells.len()).sum::<usize>() + profiles[b.left].cells.len();
            let Some(remaining) = work.checked_sub(tests * (3 * covers.len() + gaps.len())) else {
                return vec![];
            };
            work = remaining;
            let spans = |p: &Profile<'_>, west: bool, sign: f64| {
                p.cells.iter().any(|&cell| {
                    let d = xy(cell[2] - cell[0], f.vertical);
                    let m = xy((cell[0] + cell[2]) * 0.5, f.vertical);
                    (if west { m.x < f.lo } else { m.x > g.hi })
                        && (m.y - f.axis) * sign > 1.5 * t
                        && d.y >= 4. * t
                        && (d.x - t).abs() < 0.03 * t
                        && clear(cell, p.source, &covers)
                })
            };
            if ![-1., 1.]
                .into_iter()
                .any(|sign| spans(group[0], true, sign) && spans(group[2], false, sign))
            {
                continue;
            }
            // Both ends of this chain must also carry a second, much
            // thinner, repeated gauge. A framed cabinet alone is insufficient.
            let thin = |p: &Profile<'_>| {
                p.cells
                    .iter()
                    .filter_map(|&cell| {
                        let d = cell[2] - cell[0];
                        let h = d.x.min(d.y);
                        ((0.21..=0.44).contains(&(h / t))
                            && d.x.max(d.y) > 3. * t
                            && clear(cell, p.source, &covers))
                        .then_some(h)
                    })
                    .max_by(f64::total_cmp)
            };
            let (Some(h), Some(k)) = (thin(group[0]), thin(group[2])) else {
                continue;
            };
            if (h - k).abs() > 0.03 * h {
                continue;
            }
            let mut group = group.to_vec();
            let mut door = None;
            let mut evidence = vec![];
            if a.right != b.left {
                if a.left == b.left || a.right == b.right {
                    continue;
                }
                let Some(remaining) = work.checked_sub(ink.len() * 2 + vertices + 512) else {
                    return vec![];
                };
                work = remaining;
                let Some((ids, lo, hi)) = swing(ink, f, t, group[1], &profiles[b.left], native)
                else {
                    continue;
                };
                if g.lo - hi < 0.8 * t {
                    continue;
                }
                group.push(&profiles[b.left]);
                // Only the participating contours may extend around this
                // opening. Their actual edges must stay outside its interior.
                let intersects = |s: Point, e: Point| {
                    let (s, e) = (xy(s, f.vertical), xy(e, f.vertical));
                    s.x.min(e.x) < hi
                        && s.x.max(e.x) > lo
                        && s.y.min(e.y) < f.axis + 0.42 * t
                        && s.y.max(e.y) > f.axis - 0.42 * t
                };
                if covers
                    .iter()
                    .any(|&(i, s, e)| intersects(s, e) && !group.iter().any(|p| p.source == i))
                    || group.iter().any(|p| {
                        p.points
                            .iter()
                            .zip(p.points.iter().cycle().skip(1))
                            .any(|(&s, &e)| intersects(s, e))
                    })
                {
                    continue;
                }
                door = Some((lo, hi));
                evidence = ids;
            } else if a.stepped || b.stepped {
                continue;
            }
            let proof: Vec<_> = f
                .sources
                .into_iter()
                .chain(g.sources)
                .chain(group.iter().map(|p| p.source))
                .chain(evidence)
                .map(|i| ink[i].id.clone())
                .collect();
            for p in group {
                if !used.insert(p.source) {
                    continue;
                }
                for &cell in &p.cells {
                    let [s, _, e, _] = cell;
                    let d = e - s;
                    let width = d.x.min(d.y);
                    if ![h, t].iter().any(|u| (width - u).abs() <= 0.03 * u)
                        || d.x.max(d.y) < 2.2 * width
                        || !clear(cell, p.source, &covers)
                        || door.is_some_and(|(lo, hi)| {
                            let (s, e) = (xy(s, f.vertical), xy(e, f.vertical));
                            s.x < hi && e.x > lo && s.y < f.axis + 0.5 * t && e.y > f.axis - 0.5 * t
                        })
                        || gaps.iter().any(|gap| {
                            let r = gap.frame;
                            let (lo, hi) = (xy(s, r.vertical), xy(e, r.vertical));
                            let tol = gap.t * 0.06;
                            lo.x < r.hi - tol
                                && hi.x > r.lo + tol
                                && lo.y < r.axis + gap.t * 0.5
                                && hi.y > r.axis - gap.t * 0.5
                        })
                    {
                        continue;
                    }
                    let offset = if d.x > d.y {
                        Point::new(0., width * 0.5)
                    } else {
                        Point::new(width * 0.5, 0.)
                    };
                    selected.push((
                        Wall {
                            id: String::new(),
                            page,
                            start: s + offset,
                            end: e - offset,
                            thickness: width,
                            curve: None,
                            body: BodyEvidence::FilledBody,
                            source_ids: vec![ink[p.source].id.clone()],
                            requires_review: true,
                        },
                        proof.clone(),
                    ));
                }
            }
        }
    }
    selected
}

pub(crate) fn proposed(page: &PageScan) -> Vec<Row> {
    if page.primitives.len() > 4096
        || !page
            .pdf_input
            .as_ref()
            .is_some_and(|p| p.route == PdfRoute::Vector)
    {
        return vec![];
    }
    let excluded = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .map(String::as_str)
        .collect();
    recover(&page.primitives, &excluded, page.page_number)
}

pub(super) fn select(page: &PageScan) -> Vec<Row> {
    let Some(v) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    if v.status != VisibilityStatus::Available || v.profile_sections.is_empty() {
        return vec![];
    }
    proposed(page)
        .into_iter()
        .filter(|(w, _)| {
            v.profile_sections.iter().any(|s| {
                w.source_ids[0] == s.source_id
                    && w.start == s.start
                    && w.end == s.end
                    && w.thickness == s.width
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing(scale: f64, vertical: bool) -> Vec<Primitive> {
        let point = |x: f64, y: f64| xy(Point::new(x * scale, y * scale), vertical);
        let mut ink = Vec::new();
        let mut add = |shape: Shape| {
            ink.push(Primitive {
                id: format!("pdf:p9:path:{}:subpath:1", ink.len() + 1),
                layer: None,
                layer_category_override: None,
                stroke_width: None,
                shape,
            })
        };
        let poly = |ps: &[(f64, f64)], filled| Shape::Polyline {
            points: ps.iter().map(|&(x, y)| point(x, y)).collect(),
            closed: true,
            filled,
        };
        for x in [60., 150.] {
            add(poly(
                &[(x, 3.), (x + 30., 3.), (x + 30., 7.), (x, 7.)],
                false,
            ));
            for a in [x + 1.5, x + 28.5] {
                add(Shape::Line {
                    start: point(a, 3.),
                    end: point(a, 7.),
                });
            }
            add(Shape::Line {
                start: point(x + 1.5, 5.),
                end: point(x + 28.5, 5.),
            });
        }
        for mirror in [false, true] {
            let pts = [
                (0., 0.),
                (60., 0.),
                (60., 10.),
                (10., 10.),
                (10., 70.),
                (55., 70.),
                (55., 73.),
                (10., 73.),
                (10., 140.),
                (0., 140.),
            ]
            .map(|(x, y)| (if mirror { 240. - x } else { x }, y));
            add(poly(&pts, true));
        }
        add(poly(
            &[
                (90., 0.),
                (150., 0.),
                (150., 10.),
                (121., 10.),
                (121., 55.),
                (118., 55.),
                (118., 10.),
                (90., 10.),
            ],
            true,
        ));
        ink
    }

    #[test]
    fn frame_strokes_can_precede_their_outlines_but_must_be_unique() {
        for vertical in [false, true] {
            let mut ink = drawing(1., vertical);
            let expected = recover(&ink, &HashSet::new(), 9);
            assert!(!expected.is_empty());
            ink.swap(0, 3);
            ink.swap(2, 4);
            ink.swap(1, 6);
            assert_eq!(recover(&ink, &HashSet::new(), 9), expected);
            for slot in [0, 1, 4] {
                let mut extra = ink[slot].clone();
                extra.id = "pdf:p9:path:12:subpath:1".into();
                ink.push(extra);
                assert!(recover(&ink, &HashSet::new(), 9).is_empty());
                ink.pop();
            }
            let mut budget = 1;
            assert!(frame(3, &ink, &mut budget).is_none());
            assert_eq!(budget, 0);
        }
    }

    #[test]
    fn matching_openings_support_only_inscribed_material() {
        for scale in [0.125, 1., 7.5] {
            for vertical in [false, true] {
                let ink = drawing(scale, vertical);
                let rows = recover(&ink, &HashSet::new(), 9);
                assert!(rows.len() >= 9);
                for (w, ids) in rows {
                    assert!(ids.contains(&ink[0].id) && ids.contains(&ink[4].id));
                    assert!(ink[8..].iter().any(|p| w.source_ids.contains(&p.id)));
                    let a = xy(w.start, vertical);
                    let b = xy(w.end, vertical);
                    if a.y < 10. * scale && a.y == b.y {
                        assert!(
                            b.x <= 60. * scale
                                || a.x >= 90. * scale && b.x <= 150. * scale
                                || a.x >= 180. * scale
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn incomplete_frame_ambiguous_return_and_excluded_profile_cannot_seed() {
        let ink = drawing(1., false);
        for i in 0..ink.len() {
            assert!(recover(&ink, &HashSet::from([ink[i].id.as_str()]), 9).is_empty());
        }
        let mut copy = ink.clone();
        let mut double = ink[8].clone();
        double.id = "pdf:p9:path:12:subpath:1".into();
        copy.push(double);
        assert!(recover(&copy, &HashSet::new(), 9).is_empty());
    }

    #[test]
    fn later_cover_vetoes_stock_or_opening() {
        let mut ink = drawing(1., false);
        let mut mask = ink[0].clone();
        mask.id = "pdf:p9:path:12:subpath:1".into();
        if let Shape::Polyline { filled, .. } = &mut mask.shape {
            *filled = true;
        }
        ink.push(mask.clone());
        assert!(recover(&ink, &HashSet::new(), 9).is_empty());
        ink.pop();
        if let Shape::Polyline { points, .. } = &mut mask.shape {
            for p in points {
                p.x += 45.;
                p.y += 27.;
            }
        }
        ink.push(mask);
        let rows = recover(&ink, &HashSet::new(), 9);
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|(w, _)| w.start.x != 119.5));
    }

    #[test]
    fn two_windows_flanking_a_door_need_both_posts_swing_and_leaf() {
        let mut ink = drawing(1., false);
        ink.pop();
        let poly = |ps: &[(f64, f64)], filled| Shape::Polyline {
            points: ps.iter().map(|&(x, y)| Point::new(x, y)).collect(),
            closed: true,
            filled,
        };
        let mut add = |shape| {
            ink.push(Primitive {
                shape,
                id: format!("pdf:p9:path:{}:subpath:1", ink.len() + 1),
                layer: None,
                layer_category_override: None,
                stroke_width: None,
            })
        };
        for (lo, hi) in [(90., 105.), (135., 150.)] {
            add(poly(
                &[
                    (lo, 0.),
                    (hi, 0.),
                    (hi, 10.),
                    (lo + 9., 10.),
                    (lo + 9., 45.),
                    (lo + 6., 45.),
                    (lo + 6., 10.),
                    (lo, 10.),
                ],
                true,
            ));
        }
        for x in [105., 133.5] {
            add(poly(
                &[(x, 3.5), (x + 1.5, 3.5), (x + 1.5, 6.5), (x, 6.5)],
                false,
            ));
        }
        add(Shape::Arc {
            center: Point::new(106.5, 6.5),
            radius: 27.,
            start_angle: 0.,
            sweep: std::f64::consts::FRAC_PI_2,
        });
        add(poly(
            &[(106.5, 6.5), (106.5, 33.5), (108., 33.5), (108., 6.5)],
            false,
        ));
        let rows = recover(&ink, &HashSet::new(), 9);
        assert!(!rows.is_empty());
        for (w, proof) in rows {
            assert!(w.start.x >= 135. || w.end.x <= 105.);
            assert!(proof.contains(&ink[14].id));
        }
        for i in 0..ink.len() {
            let mut missing = ink.clone();
            missing.remove(i);
            assert!(
                recover(&missing, &HashSet::new(), 9).is_empty(),
                "missing {i}"
            );
        }
        let Shape::Arc { radius, .. } = &mut ink[14].shape else {
            unreachable!()
        };
        *radius = 25.;
        assert!(recover(&ink, &HashSet::new(), 9).is_empty());
    }
}
