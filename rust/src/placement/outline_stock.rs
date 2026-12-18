//! Two differently weighted outlines can describe a single wall. Identify
//! that convention at opposed door jambs before resolving competing axes.
//! Matching window frames may continue the same pen convention around a facade.
//! All four faces must independently retain their native PDF line weights.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::model::{
    BodyEvidence, LayerKind, PageScan, Point, Primitive, Shape, Wall, segment_iter,
};
use std::{borrow::Cow, collections::VecDeque};

#[cfg(test)]
mod tests;

mod joints;
pub(crate) use joints::{contacts, elbows};

const PREFIX: &str = "outline-stock:";

#[derive(Clone, Copy, PartialEq)]
struct Pen<'a> {
    layer: &'a str,
    width: f64,
}

#[derive(Clone, Copy)]
struct Line<'a> {
    id: &'a str,
    pen: Pen<'a>,
    vertical: bool,
    at: f64,
    ends: [f64; 2],
}

fn xy(vertical: bool, along: f64, across: f64) -> Point {
    if vertical {
        Point::new(across, along)
    } else {
        Point::new(along, across)
    }
}

fn pen(p: &Primitive) -> Option<Pen<'_>> {
    let layer = p.layer.as_deref()?.trim();
    let width = p.stroke_width?;
    // Numbered pen tables are common in exported CAD. Do not reinterpret
    // equipment, title, unknown overrides or other named non-wall layers.
    let allowed = p.layer_kind() == LayerKind::Wall
        || (p.layer_category_override.is_none()
            && !layer.is_empty()
            && layer.bytes().all(|b| b.is_ascii_digit()));
    (allowed && width.is_finite() && width > 0. && !p.id.contains(":clip:"))
        .then_some(Pen { layer, width })
}

// Rotate a whole drawing into its drafting axes. Normalizing directions
// one line at a time would turn near-parallel strokes into exact joins.
#[derive(Clone, Copy)]
struct Basis(Point);

impl Basis {
    fn for_page(page: &PageScan) -> Option<Self> {
        let mut longest = 0.;
        let mut axis = None;
        for p in &page.primitives {
            if pen(p).is_none() {
                continue;
            }
            for (a, b) in segment_iter(&p.shape) {
                let v = b - a;
                let len = v.dot(v);
                if len > longest {
                    let horizontal = if v.x.abs() >= v.y.abs() {
                        v
                    } else {
                        Point::new(v.y, -v.x)
                    };
                    axis = Some(Self(horizontal.unit() * horizontal.x.signum()));
                    longest = len;
                }
            }
        }
        axis
    }
    fn local(self, p: Point) -> Point {
        Point::new(self.0.dot(p), self.0.cross(p))
    }
    fn world(self, p: Point) -> Point {
        self.0 * p.x + Point::new(-self.0.y, self.0.x) * p.y
    }
}

fn eq(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-8
}
fn same(a: [f64; 2], b: [f64; 2]) -> bool {
    eq(a[0], b[0]) && eq(a[1], b[1])
}

fn lines(page: &PageScan, basis: Basis) -> Option<Vec<Line<'_>>> {
    let mut out = vec![];
    for p in &page.primitives {
        let Some(pen) = pen(p) else { continue };
        match &p.shape {
            Shape::Line { .. } => (),
            Shape::Polyline {
                points,
                closed: false,
                filled: false,
            } if points.first() != points.last() => (),
            _ => continue,
        }
        for (a, b) in segment_iter(&p.shape) {
            let [a, b] = [a, b].map(|p| basis.local(p));
            let vertical = eq(a.x, b.x);
            if vertical == eq(a.y, b.y) {
                continue;
            }
            let (at, x, y) = if vertical {
                (a.x, a.y, b.y)
            } else {
                (a.y, a.x, b.x)
            };
            if out.len() >= 20_000 {
                return None;
            }
            out.push(Line {
                id: &p.id,
                pen,
                vertical,
                at,
                ends: [x.min(y), x.max(y)],
            });
        }
    }
    Some(out)
}

struct Anchor<'a> {
    outer: Pen<'a>,
    inner: Pen<'a>,
    sources: Vec<&'a str>,
    axis: [Point; 2],
    thickness: f64,
}

// Only the swing can have drafting error. The inner pair of caps must
// actually nest inside the heavier pair, one on each side of the gap.
fn anchor<'a>(ink: &[Line<'a>], swing: &'a Primitive, basis: Basis) -> Option<Anchor<'a>> {
    let inner = pen(swing)?;
    let Shape::Arc {
        center,
        radius,
        start_angle,
        sweep,
    } = swing.shape
    else {
        return None;
    };
    if !(0.35..=1.8).contains(&sweep.abs()) || radius <= 0. {
        return None;
    }
    for angle in [start_angle, start_angle + sweep] {
        let center = basis.local(center);
        let radial = basis.local(Point::new(angle.cos(), angle.sin()));
        if radial.x.abs().min(radial.y.abs()) > 0.002 {
            continue;
        }
        let vertical = radial.y.abs() > 0.5;
        let tip = center + radial * radius;
        let [(mut a, h), (mut b, k)] =
            [center, tip].map(|p| if vertical { (p.y, p.x) } else { (p.x, p.y) });
        if a > b {
            std::mem::swap(&mut a, &mut b)
        }
        let eps = radius * 0.006;
        let cap = |at: f64| {
            let mut found = ink.iter().filter(|s| {
                s.vertical != vertical
                    && s.pen.layer != inner.layer
                    && s.pen.width >= inner.width * 3.
                    && (s.at - at).abs() <= eps
                    && (s.ends[0] - h).abs().min((s.ends[1] - h).abs()) <= eps
                    && (s.ends[0] - k).abs().min((s.ends[1] - k).abs()) <= eps
            });
            let first = *found.next()?;
            found.next().is_none().then_some(first)
        };
        let (Some(left), Some(right)) = (cap(a), cap(b)) else {
            continue;
        };
        let outer = left.pen;
        let width = left.ends[1] - left.ends[0];
        if outer != right.pen
            || !same(left.ends, right.ends)
            || !(2.5..=14.).contains(&(radius / width))
            || !(4.0..=16.).contains(&(width / outer.width))
        {
            continue;
        }
        let nested = |at: f64, sign: f64| {
            let mut found = ink.iter().filter(|s| {
                s.vertical != vertical
                    && s.pen == inner
                    && (0.65..=1.5).contains(&((s.at - at) * sign / outer.width))
                    && s.ends[0] > left.ends[0]
                    && s.ends[1] < left.ends[1]
                    && (0.45..=0.9).contains(&((s.ends[1] - s.ends[0]) / width))
            });
            let first = *found.next()?;
            found.next().is_none().then_some(first)
        };
        let (Some(lo), Some(hi)) = (nested(left.at, -1.), nested(right.at, 1.)) else {
            continue;
        };
        if !same(lo.ends, hi.ends) {
            continue;
        }
        let mid = (left.ends[0] + left.ends[1]) * 0.5;
        return Some(Anchor {
            outer,
            inner,
            thickness: width,
            sources: vec![left.id, right.id, lo.id, hi.id, &swing.id],
            axis: [xy(vertical, left.at, mid), xy(vertical, right.at, mid)].map(|p| basis.world(p)),
        });
    }
    None
}

// Two complete glazing strokes on a third pen must meet both outside
// jambs exactly. The lighter inner stops retreat into the wall and must
// have identical ends. A single rail, double line or nested cabinet alone
// cannot establish a new convention or invent a gap.
fn glazed<'a>(
    ink: &[Line<'a>],
    rails: &[Line<'a>],
    style: &Anchor<'a>,
    basis: Basis,
    work: &mut usize,
) -> Option<Vec<Anchor<'a>>> {
    let mut out = vec![];
    for &left in rails {
        let width = left.ends[1] - left.ends[0];
        if !(4.0..=16.).contains(&(width / style.outer.width)) {
            continue;
        }
        *work = work.checked_sub(rails.len())?;
        for &right in rails {
            if left.id == right.id
                || left.vertical != right.vertical
                || !same(left.ends, right.ends)
                || !(2.5..=14.).contains(&((right.at - left.at) / width))
            {
                continue;
            }
            *work = work.checked_sub(ink.len() * 3)?;
            let stops = |face: Line<'a>, sign: f64| {
                let mut found = ink.iter().filter(|s| {
                    s.vertical == face.vertical
                        && s.pen == style.inner
                        && (0.65..=1.5).contains(&((s.at - face.at) * sign / style.outer.width))
                        && s.ends[0] > face.ends[0]
                        && s.ends[1] < face.ends[1]
                        && (0.45..=0.9).contains(&((s.ends[1] - s.ends[0]) / width))
                });
                let stop = *found.next()?;
                found.next().is_none().then_some(stop)
            };
            let (Some(lo), Some(hi)) = (stops(left, -1.), stops(right, 1.)) else {
                continue;
            };
            if lo.id == hi.id || !same(lo.ends, hi.ends) {
                continue;
            }
            let mut pane = ink.iter().filter(|s| {
                s.vertical != left.vertical
                    && s.at > left.ends[0]
                    && s.at < left.ends[1]
                    && s.ends[1] > left.at + 1e-8
                    && s.ends[0] < right.at - 1e-8
            });
            let (Some(p), Some(q)) = (pane.next(), pane.next()) else {
                continue;
            };
            if pane.next().is_some()
                || p.pen != q.pen
                || p.id == q.id
                || p.pen.layer == left.pen.layer
                || p.pen.layer == lo.pen.layer
                || p.pen.width <= lo.pen.width
                || p.pen.width >= left.pen.width
                || !(0.08..=0.3).contains(&((p.at - q.at).abs() / width))
                || ![p, q].iter().all(|line| {
                    same(line.ends, [left.at, right.at])
                        && line.at > lo.ends[0]
                        && line.at < lo.ends[1]
                })
            {
                continue;
            }
            let mid = (left.ends[0] + left.ends[1]) * 0.5;
            out.push(Anchor {
                outer: left.pen,
                inner: lo.pen,
                thickness: width,
                sources: vec![left.id, right.id, lo.id, hi.id, p.id, q.id],
                axis: [left.at, right.at].map(|at| basis.world(xy(!left.vertical, at, mid))),
            });
        }
    }
    Some(out)
}

struct Candidate<'a> {
    wall: Wall,
    // A shared outer line alone can pass furniture or another wall. A
    // transition needs a common segment on both independent outlines.
    pairs: Vec<[Line<'a>; 2]>,
    returns: Vec<&'a str>,
    anchor: Option<usize>,
}

fn connected(a: &Candidate, b: &Candidate) -> bool {
    a.pairs.iter().any(|pair| {
        b.pairs.iter().any(|peer| {
            pair.iter().zip(peer).all(|(s, t)| {
                s.id == t.id && s.vertical == t.vertical && same(s.ends, t.ends) && eq(s.at, t.at)
            })
        })
    })
}

fn trace_jambs(candidates: &mut [Candidate], anchors: &[Anchor]) {
    let mut pending = VecDeque::new();
    for (i, c) in candidates.iter_mut().enumerate() {
        c.anchor = anchors.iter().position(|a| {
            c.pairs.iter().any(|[heavy, light]| {
                (heavy.id == a.sources[0] && light.id == a.sources[2])
                    || (heavy.id == a.sources[1] && light.id == a.sources[3])
            })
        });
        if c.anchor.is_some() {
            pending.push_back(i)
        }
    }
    while let Some(i) = pending.pop_front() {
        for j in 0..candidates.len() {
            if candidates[j].anchor.is_none() && connected(&candidates[i], &candidates[j]) {
                candidates[j].anchor = candidates[i].anchor;
                pending.push_back(j);
            }
        }
    }
}

fn turn<'a>(ink: &[Line<'a>], rail: Line<'a>, end: usize) -> Option<Line<'a>> {
    let mut found = ink.iter().filter(|s| {
        s.pen == rail.pen
            && s.vertical != rail.vertical
            && eq(s.at, rail.ends[end])
            && s.ends.iter().any(|&t| eq(t, rail.at))
    });
    let first = *found.next()?;
    found.next().is_none().then_some(first)
}

/// Match both ends of a face to the same independent core line. A small
/// ending mismatch from the orthogonal lining is expected, never a gap
/// along a face. The stock ends at the shorter common outside extent.
fn candidate<'a>(
    page: &PageScan,
    ink: &[Line<'a>],
    a: Line<'a>,
    b: Line<'a>,
    style: &Anchor<'a>,
    basis: Basis,
) -> Option<Candidate<'a>> {
    let width = b.at - a.at;
    let pen = a.pen.width;
    let lo = a.ends[0].max(b.ends[0]);
    let hi = a.ends[1].min(b.ends[1]);
    let matches = |s: &Line| {
        s.vertical == a.vertical
            && s.at > a.at + 1e-8
            && s.at < b.at - 1e-8
            && s.ends[0] < hi - 1e-8
            && s.ends[1] > lo + 1e-8
            && (s.pen == style.inner || s.pen == style.outer)
    };
    let mut core = ink.iter().filter(|s| matches(s));
    let (mut c, mut d) = (*core.next()?, *core.next()?);
    if core.next().is_some() || c.pen != style.inner || d.pen != style.inner || c.id == d.id {
        return None;
    }
    if c.at > d.at {
        std::mem::swap(&mut c, &mut d)
    }
    if !(0.45..=0.9).contains(&((d.at - c.at) / width))
        || ![c.at - a.at, b.at - d.at]
            .into_iter()
            .all(|gap| (0.65..=3.).contains(&(gap / pen)))
    {
        return None;
    }
    let mut pairs = vec![[a, c], [b, d]];
    let common = [lo, hi];
    let mut capped = false;
    for (end, at) in common.into_iter().enumerate() {
        let mut caps = 0;
        for (face, core) in [(a, c), (b, d)] {
            if !eq(face.ends[end], at) {
                if (end == 0 && core.ends[end] > at + 1e-8)
                    || (end == 1 && core.ends[end] < at - 1e-8)
                {
                    return None;
                }
                continue;
            }
            let offset = core.ends[end] - at;
            if !(0.65..=1.5).contains(&(offset.abs() / pen)) {
                return None;
            }
            let outer = turn(ink, face, end)?;
            let inner = turn(ink, core, end)?;
            if same(outer.ends, [a.at, b.at]) {
                if !same(inner.ends, [c.at, d.at]) || (offset > 0.) != (end == 0) {
                    return None;
                }
                caps += 1;
            } else if eq(outer.ends[0], face.at) != eq(inner.ends[0], core.at)
                || (offset > 0.) == (end == 0)
            {
                return None;
            }
            pairs.push([outer, inner]);
        }
        if caps == 2 {
            capped = true
        } else if caps != 0 {
            return None;
        }
    }
    let start = basis.world(xy(a.vertical, lo, (a.at + b.at) * 0.5));
    let end = basis.world(xy(a.vertical, hi, (a.at + b.at) * 0.5));
    // At least two actual rails must belong to an existing wall observation.
    // Their separation may describe a finish rather than the entire wall.
    if !page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .any(|(w, decision)| {
            decision.status == WallStatus::Review
                && w.body == BodyEvidence::ParallelFaces
                && w.curve.is_none()
                && [a, b, c, d]
                    .iter()
                    .filter(|s| w.source_ids.iter().any(|id| id == s.id))
                    .count()
                    >= 2
        })
    {
        return None;
    }
    // Independent narrow caps can sit just inside a jamb. Reject all other
    // transverse strokes inside the common core, even on unrecognized doors.
    let inner_lo = lo.max(c.ends[0]).max(d.ends[0]);
    let inner_hi = hi.min(c.ends[1]).min(d.ends[1]);
    if inner_hi - inner_lo < 2. * width
        || ink.iter().any(|s| {
            s.vertical != a.vertical
                && (s.pen == a.pen || s.pen == c.pen)
                && s.at > inner_lo + 1e-8
                && s.at < inner_hi - 1e-8
                && s.ends[0] < b.at - 1e-8
                && s.ends[1] > a.at + 1e-8
        })
    {
        return None;
    }
    if !capped && (width - style.thickness).abs() > width * 0.46 {
        return None;
    }
    Some(Candidate {
        wall: Wall {
            id: String::new(),
            page: page.page_number,
            start,
            end,
            thickness: width,
            source_ids: vec![a.id.into(), b.id.into()],
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: false,
        },
        pairs,
        returns: vec![],
        anchor: None,
    })
}

// A post or shaft may project beyond one outside rail. Require a complete
// outward U with an exact return to the same rail, while the opposite face
// and both core strokes run uninterrupted behind the projection. Neither
// the post nor any space beyond the original rail becomes wall material.
fn projected_faces<'a>(
    page: &PageScan,
    ink: &[Line<'a>],
    rails: &[Line<'a>],
    style: &Anchor<'a>,
    basis: Basis,
    work: &mut usize,
    proposals: &mut Vec<Candidate<'a>>,
) -> Option<()> {
    *work = work.checked_sub(rails.len().saturating_mul(rails.len()))?;
    for &left in rails {
        for &right in rails {
            if left.vertical != right.vertical
                || !eq(left.at, right.at)
                || left.id == right.id
                || left.ends[1] >= right.ends[0]
            {
                continue;
            }
            let gap = [left.ends[1], right.ends[0]];
            let span = gap[1] - gap[0];
            if span > (right.ends[1] - left.ends[0]) * 0.17 {
                continue;
            }
            *work = work.checked_sub(rails.len() * 4)?;
            let (Some(a), Some(b)) = (turn(rails, left, 1), turn(rails, right, 0)) else {
                continue;
            };
            if !same(a.ends, b.ends) {
                continue;
            }
            let edge = if eq(a.ends[0], left.at) {
                a.ends[1]
            } else {
                a.ends[0]
            };
            let mut outward = rails
                .iter()
                .filter(|l| l.vertical == left.vertical && eq(l.at, edge) && same(l.ends, gap));
            let Some(back) = outward.next() else { continue };
            if outward.next().is_some() {
                continue;
            }
            let mut joined = if left.ends[1] - left.ends[0] > right.ends[1] - right.ends[0] {
                left
            } else {
                right
            };
            joined.ends = [left.ends[0], right.ends[1]];
            for &other in rails {
                let width = (other.at - left.at).abs();
                if other.vertical != left.vertical
                    || (other.at - left.at) * (edge - left.at) >= 0.
                    || !(4.0..=16.).contains(&(width / other.pen.width))
                    || span > width * 4.
                    || (edge - left.at).abs() > width * 4.
                    || other.ends[0].max(joined.ends[0]) > gap[0] - width
                    || other.ends[1].min(joined.ends[1]) < gap[1] + width
                {
                    continue;
                }
                *work = work.checked_sub(ink.len() * 11 + page.walls.len() * 4)?;
                if ink.iter().any(|s| {
                    s.vertical == left.vertical
                        && eq(s.at, left.at)
                        && s.pen == style.outer
                        && s.ends[0] < gap[1] - 1e-8
                        && s.ends[1] > gap[0] + 1e-8
                }) {
                    continue;
                }
                let (l, h) = if joined.at < other.at {
                    (joined, other)
                } else {
                    (other, joined)
                };
                let Some(mut c) = candidate(page, ink, l, h, style, basis) else {
                    continue;
                };
                if !c.pairs[..2]
                    .iter()
                    .all(|pair| pair[1].ends[0] < gap[0] && pair[1].ends[1] > gap[1])
                {
                    continue;
                }
                c.wall.source_ids.push(
                    if joined.id == left.id {
                        right.id
                    } else {
                        left.id
                    }
                    .into(),
                );
                c.returns.extend([a.id, back.id, b.id]);
                proposals.push(c);
            }
        }
    }
    Some(())
}

fn derive(page: &PageScan, window_jambs: bool) -> Option<Vec<(Wall, Vec<String>)>> {
    if page.pdf_input.is_none() || page.walls.is_empty() {
        return None;
    }
    let mut work = 5_000_000usize;
    let swings: Vec<_> = page
        .primitives
        .iter()
        .filter(|s| {
            matches!(s.shape,Shape::Arc{sweep,..}if (0.35..=1.8).contains(&sweep.abs()))
                && pen(s).is_some()
        })
        .collect();
    if swings.is_empty() {
        return None;
    }
    let basis = Basis::for_page(page)?;
    let ink = lines(page, basis)?;
    work = work.checked_sub(swings.len().saturating_mul(ink.len()).saturating_mul(8))?;
    let mut anchors: Vec<_> = swings
        .into_iter()
        .filter_map(|s| anchor(&ink, s, basis))
        .collect();
    let style = anchors.first()?;
    if anchors
        .iter()
        .any(|s| s.outer != style.outer || s.inner != style.inner)
    {
        return None;
    }
    let rails: Vec<_> = ink
        .iter()
        .copied()
        .filter(|q| q.pen == style.outer)
        .collect();
    if window_jambs {
        let frames = glazed(&ink, &rails, style, basis, &mut work)?;
        anchors.extend(frames);
    }
    let style = anchors.first()?;
    work = work.checked_sub(rails.len().saturating_mul(rails.len()))?;
    let mut proposals = vec![];
    for &a in &rails {
        for &b in &rails {
            let width = b.at - a.at;
            if a.vertical != b.vertical
                || a.id == b.id
                || !(4.0..=16.).contains(&(width / a.pen.width))
                || a.ends[1].min(b.ends[1]) - a.ends[0].max(b.ends[0]) < 2. * width
            {
                continue;
            }
            work = work.checked_sub(ink.len() * 10 + page.walls.len() * 4)?;
            let Some(c) = candidate(page, &ink, a, b, style, basis) else {
                continue;
            };
            proposals.push(c);
        }
    }
    if window_jambs {
        projected_faces(page, &ink, &rails, style, basis, &mut work, &mut proposals)?;
    }
    if proposals.is_empty() {
        return None;
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let mut blocked: Vec<_> = occupied(page, &ready)
        .into_iter()
        .map(|o| o.outline)
        .collect();
    blocked.extend(
        anchors
            .iter()
            .map(|s| corners(s.axis[0], s.axis[1], s.thickness)),
    );
    work.checked_sub(
        proposals
            .len()
            .saturating_mul(blocked.len() + proposals.len() * 40),
    )?;
    let bodies: Vec<_> = proposals
        .iter()
        .map(|c| corners(c.wall.start, c.wall.end, c.wall.thickness))
        .collect();
    let mut valid = vec![];
    for (i, c) in proposals.into_iter().enumerate() {
        let conflict = |&other: &[Point; 4]| {
            overlaps(bodies[i], other, 1e-8) || beside_ready_wall(&c.wall, other)
        };
        if blocked.iter().any(conflict)
            || bodies
                .iter()
                .enumerate()
                .any(|(j, q)| i != j && conflict(q))
        {
            continue;
        }
        valid.push(c)
    }
    trace_jambs(&mut valid, &anchors);
    let mut out = vec![];
    for mut c in valid {
        let Some(anchor) = c.anchor else { continue };
        c.wall.id = format!("{PREFIX}{}:{}", page.page_number, out.len() + 1);
        let mut sources: Vec<_> = c
            .pairs
            .iter()
            .flatten()
            .map(|s| s.id)
            .chain(c.returns.iter().copied())
            .chain(anchors[anchor].sources.iter().copied())
            .filter(|id| !c.wall.source_ids.iter().any(|s| s.as_str() == *id))
            .collect();
        sources.sort_unstable();
        sources.dedup();
        out.push((c.wall, sources.into_iter().map(str::to_string).collect()));
    }
    Some(out)
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    append_version::<true>(page)
}

fn append_version<const WINDOWS: bool>(page: &mut PageScan) -> Result<(), String> {
    let Some(additions) = derive(page, WINDOWS) else {
        return Ok(());
    };
    let ds = page
        .placement_decisions
        .as_mut()
        .ok_or("missing outline decisions")?;
    if ds.len() != page.walls.len() {
        return Err("unaligned outline decisions".into());
    }
    for (w, support_source_ids) in additions {
        ds.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedOutlineStock,
            component_id: format!("p{}:{}", page.page_number, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
        page.semantics
            .routing
            .push(crate::semantics::wall_route(&w));
        page.walls.push(w);
    }
    Ok(())
}

pub(crate) fn rewind(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    window_jambs: bool,
) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |page| derive(page, window_jambs).is_some_and(|v| !v.is_empty()),
        if window_jambs {
            append
        } else {
            append_version::<false>
        },
        "invalid outline placement",
    )
}
