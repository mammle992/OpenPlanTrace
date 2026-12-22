//! A framed native contour can describe several walls. Work from exposed
//! end planes, including short returns which do not themselves place. These
//! observations have no host or cut authority. The existing outlined pass
//! independently replays their complete source and routing records.
use super::{overlaps, physical_exclusions, strip};
use crate::{
    finish_visibility::VisibilityStatus,
    input::raster::PdfRoute,
    model::*,
    placement::{
        recovery::framed_profiles::{self, Frame},
        slabs,
    },
};
use std::collections::HashSet;

#[cfg(test)]
mod tests;

pub(super) const PREFIX: &str = "outlined-aperture:profile:";
const LIMIT: usize = 256;

fn xy(p: Point, vertical: bool) -> Point {
    if vertical { Point::new(p.y, p.x) } else { p }
}

#[derive(Clone, Copy)]
struct End {
    source: usize,
    vertical: bool,
    station: f64,
    axis: f64,
    width: f64,
    forward: bool,
    backed: bool,
}

// Eliminate intermediate collinear PDF stations, but never a notch.
// Both faces must turn *away* from the candidate gap. A room outline
// around a window is not a solid jamb.
fn ends(source: usize, points: &[Point], backed: bool, out: &mut Vec<End>) {
    if !(8..=64).contains(&points.len()) || slabs::inscribed(points).is_empty() {
        return;
    }
    let mut q = points.to_vec();
    q.dedup();
    if q.first() == q.last() {
        q.pop();
    }
    let n = q.len();
    if n < 8
        || (0..n).any(|k| {
            let (a, b) = (q[k], q[(k + 1) % n]);
            a.x != b.x && a.y != b.y
        })
    {
        return;
    }
    let turns: Vec<_> = (0..n)
        .filter_map(|i| {
            let (a, b, c) = (q[(i + n - 1) % n], q[i], q[(i + 1) % n]);
            ((b - a).cross(c - b) != 0.).then_some(b)
        })
        .collect();
    let n = turns.len();
    for i in 0..n {
        let vertical = turns[i].y == turns[(i + 1) % n].y;
        let local = |j: usize| xy(turns[j % n], vertical);
        let (a, b) = (local(i), local(i + 1));
        let l = local(i + n - 1).x - a.x;
        let r = local(i + 2).x - b.x;
        let width = (a.y - b.y).abs();
        if width < 1e-5 || l.abs().max(r.abs()) < 0.1 * width {
            continue;
        }
        let step = l.abs().min(r.abs());
        if l * r <= 0. && !(step > 0. && step < 0.05 * width) {
            continue;
        }
        out.push(End {
            source,
            vertical,
            station: a.x,
            axis: (a.y + b.y) * 0.5,
            width,
            forward: l + r < 0.,
            backed,
        });
    }
}

#[derive(Clone, Copy)]
struct Bay {
    vertical: bool,
    lo: f64,
    hi: f64,
    axis: f64,
    t: f64,
    stepped: bool,
}
impl Bay {
    fn between(a: End, b: End) -> Option<Self> {
        if !a.forward || b.forward || a.vertical != b.vertical || !(a.backed || b.backed) {
            return None;
        }
        let t = a.width.min(b.width);
        let step = (a.width - b.width).abs();
        if !(1.4..=20.).contains(&((b.station - a.station) / t))
            || step > 0.8 * t
            || ((a.axis - b.axis).abs() - step * 0.5).abs() > 0.055 * t
        {
            return None;
        }
        let axis = if step < 0.03 * t {
            (a.axis + b.axis) * 0.5
        } else if a.width < b.width {
            a.axis
        } else {
            b.axis
        };
        Some(Self {
            vertical: a.vertical,
            lo: a.station,
            hi: b.station,
            axis,
            t,
            stepped: step > 0.05 * t,
        })
    }
    fn local(self, p: Point) -> Point {
        xy(p, self.vertical)
    }
    fn point(self, x: f64) -> Point {
        self.local(Point::new(x, self.axis))
    }
    fn fits(self, f: Frame) -> bool {
        f.vertical == self.vertical
            && (f.axis - self.axis).abs() < 0.04 * self.t
            && (f.lo - self.lo).abs().max((f.hi - self.hi).abs()) < 0.06 * self.t
            && (1.8..=3.8).contains(&(self.t / f.depth))
    }
    // Inspect the actual interior even when both ends share a contour.
    // Allow only the short edge offset where a return abuts the frame.
    fn occupied(self, points: &[Point]) -> bool {
        let mid = self.point((self.lo + self.hi) * 0.5);
        if inside(mid, points) {
            return true;
        }
        points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .any(|(&s, &e)| {
                let (s, e) = (self.local(s), self.local(e));
                s.x.min(e.x) < self.hi
                    && s.x.max(e.x) > self.lo
                    && s.y.min(e.y) < self.axis + 0.44 * self.t
                    && s.y.max(e.y) > self.axis - 0.44 * self.t
            })
    }
}

#[derive(Clone, Copy)]
struct Post {
    id: usize,
    inner: f64,
    low: f64,
    high: f64,
}

impl Post {
    fn read(g: Bay, id: usize, shape: &Shape, left: bool) -> Option<Self> {
        let Shape::Polyline {
            points,
            closed: true,
            filled: false,
        } = shape
        else {
            return None;
        };
        let &[a, b, c, d] = points.as_slice() else {
            return None;
        };
        let [a, b, c, d] = [a, b, c, d].map(|p| g.local(p));
        if !(a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y
            || a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x)
        {
            return None;
        }
        let (outer, inner, end) = if left {
            (a.x.min(c.x), a.x.max(c.x), g.lo)
        } else {
            (a.x.max(c.x), a.x.min(c.x), g.hi)
        };
        if (outer - end).abs() > 0.07 * g.t
            || !(0.09..=0.58).contains(&((a.x - c.x).abs() / g.t))
            || !(0.24..=1.8).contains(&((a.y - c.y).abs() / g.t))
            || ((a.y + c.y) * 0.5 - g.axis).abs() > 0.10 * g.t
        {
            return None;
        }
        Some(Self {
            id,
            inner,
            low: a.y.min(c.y),
            high: a.y.max(c.y),
        })
    }
}

struct Signs {
    frames: Vec<Frame>,
    lines: Vec<usize>,
    arcs: Vec<usize>,
}

// A leaf must extend from the inner corner of a jamb to the end of
// the sweep. The other end must reach the opposite jamb, or (for a
// pair) meet the other sweep at a shared closing point.
fn leaf(
    g: Bay,
    ink: &[Primitive],
    signs: &Signs,
    post: Post,
    target: f64,
    paired: bool,
) -> Option<(usize, usize, Point, f64)> {
    let span = (post.inner - target).abs();
    let eps = 0.025 * span;
    let mut proof = None;
    let mut matches = 0;
    for &i in &signs.arcs {
        let Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } = ink[i].shape
        else {
            continue;
        };
        let center = g.local(center);
        let delta = if paired { 0.18 } else { 0.045 };
        if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() > delta
            || (radius - span).abs() > span * delta * 0.65
        {
            continue;
        }
        let tip = |a: f64| center + g.local(Point::new(a.cos(), a.sin())) * radius;
        let (a, b) = (tip(start_angle), tip(start_angle + sweep));
        for (open, shut) in [(a, b), (b, a)] {
            let edge = if open.y < g.axis { post.low } else { post.high };
            let pivot = Point::new(post.inner, edge);
            if (open.x - post.inner).abs() > 0.08 * span
                || (shut.x - target).abs() > eps
                || (shut.y - edge).abs() > eps
                || ((open.y - edge).abs() - span).abs() > eps
                || center.distance(pivot) > span * delta * 0.8
            {
                continue;
            }
            matches += 1;
            if matches > 1 {
                return None;
            }
            for &k in &signs.lines {
                if k == post.id {
                    continue;
                }
                let direct = segment_iter(&ink[k].shape).any(|(s, e)| {
                    let (s, e) = (g.local(s), g.local(e));
                    s.distance(pivot)
                        .max(e.distance(open))
                        .min(e.distance(pivot).max(s.distance(open)))
                        < eps
                });
                // Some sweeps meet the opposite face of a rectangular
                // leaf at its free end. Prove the entire narrow rectangle
                // and both diagonal corners instead of relaxing tip error.
                let other_face = matches!(&ink[k].shape,Shape::Polyline{points,closed:true,filled:false}
                if points.len()==4 && points.iter().any(|&p|g.local(p).distance(pivot)<eps)
                && points.iter().any(|&p|g.local(p).distance(open)<eps)
                && points.iter().zip(points.iter().cycle().skip(1)).enumerate().all(|(index,(&a,&b))|{
                    let d=g.local(b-a);
                    let long=d.x==0. && (d.y.abs()-span).abs()<eps;
                    let short=d.y==0. && (0.015..=0.08).contains(&(d.x.abs()/span));
                    let vertical_first=g.local(points[0]).x==g.local(points[1]).x;
                    if vertical_first==(index%2==0){long}else{short}
                }));
                if direct || other_face {
                    if proof.is_some() {
                        return None;
                    }
                    proof = Some((i, k, shut, open.y - g.axis));
                }
            }
        }
    }
    proof
}

fn swing(g: Bay, ink: &[Primitive], signs: &Signs) -> Option<(&'static str, Vec<usize>)> {
    if g.stepped {
        return None;
    }
    let find = |left| {
        let mut posts = signs
            .lines
            .iter()
            .filter_map(|&i| Post::read(g, i, &ink[i].shape, left));
        let first = posts.next()?;
        posts.next().is_none().then_some(first)
    };
    let (a, b) = (find(true)?, find(false)?);
    if (a.low - b.low).abs().max((a.high - b.high).abs()) > 0.035 * g.t
        || b.inner - a.inner < 1.6 * g.t
    {
        return None;
    }
    let m = (a.inner + b.inner) * 0.5;
    let mut hits = vec![];
    for (p, q) in [(a, b), (b, a)] {
        if let Some((arc, leaf, _, _)) = leaf(g, ink, signs, p, q.inner, false) {
            hits.push(("Hinged", vec![a.id, b.id, arc, leaf]));
        }
    }
    if let (Some((i, j, p, u)), Some((k, l, q, v))) = (
        leaf(g, ink, signs, a, m, true),
        leaf(g, ink, signs, b, m, true),
    ) && i != k
        && j != l
        && u * v > 0.
        && p.distance(q) < 0.01 * (b.inner - a.inner)
    {
        hits.push(("DoubleSwing", vec![a.id, b.id, i, j, k, l]));
    }
    (hits.len() == 1).then(|| hits.remove(0))
}

pub(super) fn observations(page: &PageScan) -> Option<Vec<Opening>> {
    let v = page.finish_visibility.as_ref()?;
    let ink = &page.primitives;
    if v.status != VisibilityStatus::Available
        || v.profile_sections.is_empty()
        || v.profile_symbol_ids.is_empty()
        || v.profile_fill_ids.is_empty()
        || page.pdf_input.as_ref()?.route != PdfRoute::Vector
        || ink.len() > 4096
        || page.walls.len() > 4096
        || !page.openings.is_empty()
        || !page.window_panes.is_empty()
    {
        return None;
    }
    let supported: HashSet<_> = v
        .profile_sections
        .iter()
        .map(|s| s.source_id.as_str())
        .collect();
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
    let native = |p: &Primitive| {
        p.layer.is_none()
            && p.layer_category_override.is_none()
            && !excluded.contains(&p.id)
            && p.id.ends_with(":subpath:1")
            && p.id.starts_with("pdf:")
    };
    let visible = |p: &Primitive| native(p) && v.profile_symbol_ids.binary_search(&p.id).is_ok();
    let mut fills = vec![];
    let mut caps = vec![];
    let mut signs = Signs {
        frames: vec![],
        lines: vec![],
        arcs: vec![],
    };
    let mut work = super::WORK;
    let mut vertices = 0;
    for (i, p) in ink.iter().enumerate() {
        match &p.shape {
            Shape::Image { .. } => return None,
            Shape::Polyline {
                points,
                filled: true,
                closed,
            } => {
                vertices += points.len();
                if vertices > 4096 || !*closed || points.len() < 3 {
                    return None;
                }
                fills.push(points.as_slice());
                if native(p) && v.profile_fill_ids.binary_search(&p.id).is_ok() {
                    ends(i, points, supported.contains(p.id.as_str()), &mut caps);
                    if caps.len() > LIMIT {
                        return None;
                    }
                }
            }
            Shape::Polyline {
                filled: false,
                points,
                ..
            } if visible(p) && (4..=16).contains(&points.len()) => {
                if let Some(frame) = framed_profiles::frame(i, ink, &mut work)
                    && frame.sources.iter().all(|&k| visible(&ink[k]))
                {
                    signs.frames.push(frame);
                }
                signs.lines.push(i);
            }
            Shape::Arc { .. } if visible(p) => signs.arcs.push(i),
            _ => {}
        }
    }
    let blocked = physical_exclusions(page);
    let mut hits = vec![];
    for &a in &caps {
        for &b in &caps {
            let Some(g) = Bay::between(a, b) else {
                continue;
            };
            let start = g.point(g.lo);
            let end = g.point(g.hi);
            let footprint = strip(start, end, g.t * 0.88);
            work = work.checked_sub(
                2 * vertices
                    + blocked.len()
                    + signs.frames.len()
                    + signs.lines.len() * 66
                    + signs.arcs.len() * 8,
            )?;
            if fills.iter().any(|ps| g.occupied(ps))
                || blocked.iter().any(|&q| overlaps(footprint, q))
            {
                continue;
            }
            let mut frames = signs.frames.iter().filter(|&&f| g.fits(f));
            let (kind, evidence, operation, mut ids) = match (frames.next(), swing(g, ink, &signs))
            {
                (Some(f), None) if frames.next().is_none() && a.source != b.source => (
                    OpeningKind::Window,
                    OpeningEvidence::RecessedGlazingFrame,
                    "Unknown",
                    f.sources.to_vec(),
                ),
                (None, Some((op, ids))) => {
                    (OpeningKind::Door, OpeningEvidence::BoxedLeafSwing, op, ids)
                }
                _ => continue,
            };
            ids.extend([a.source, b.source]);
            let mut source_ids: Vec<_> = ids.iter().map(|&i| ink[i].id.clone()).collect();
            source_ids.sort_unstable();
            source_ids.dedup();
            hits.push((
                footprint,
                Opening {
                    id: String::new(),
                    page: page.page_number,
                    kind,
                    operation: operation.into(),
                    start,
                    end,
                    evidence,
                    source_ids,
                    host_wall_id: String::new(),
                    host_wall_ids: vec![],
                    hinge: None,
                    physical_jambs: None,
                    swing_observations: vec![],
                    requires_review: true,
                },
            ));
            if hits.len() > LIMIT {
                return None;
            }
        }
    }
    work.checked_sub(hits.len() * hits.len())?;
    let mut valid = vec![];
    for (i, (footprint, o)) in hits.iter().enumerate() {
        if hits.iter().enumerate().any(|(j, (other, row))| {
            i != j
                && (overlaps(*footprint, *other)
                    || row.source_ids.iter().any(|s| {
                        v.profile_symbol_ids.binary_search(s).is_ok() && o.source_ids.contains(s)
                    }))
        }) {
            continue;
        }
        let mut o = o.clone();
        o.id = format!("{PREFIX}{}:{}", page.page_number, valid.len() + 1);
        valid.push(o);
    }
    Some(valid)
}
