//! Review-only swinging doors. A single fine pen draws the arc, hollow
//! leaf and both rebates. A second, heavier pen must independently bound
//! the same opening through the wall thickness at both ends.
use super::pocket_sliding::{physical_exclusions, strip};
use crate::{
    model::*,
    semantics::{RoutingItem, RoutingKind, Span},
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
};

const PREFIX: &str = "composite-jamb-swing:";
const WORK: usize = 8_000_000;
const MAX_LOCAL: usize = 320;
type Proof<'a> = BTreeSet<&'a str>;

#[derive(Clone, Copy)]
struct Sweep {
    hinge: Point,
    ends: [Point; 2],
    radius: f64,
}

fn sweep(p: &Primitive) -> Option<Sweep> {
    let pen = p.stroke_width?;
    let curve = match &p.shape {
        Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() < 0.005 => Sweep {
            hinge: *center,
            ends: [*start_angle, *start_angle + *sweep]
                .map(|a| *center + Point::new(a.cos(), a.sin()) * *radius),
            radius: *radius,
        },
        Shape::Polyline {
            points,
            filled: false,
            closed: false,
        } if (9..=129).contains(&points.len()) => {
            // Some PDF backends flatten the curve and repeat its initial
            // control point. Recover a quarter circle only if each original
            // sample lies on it and progresses monotonically around the arc.
            let (a, b) = (*points.first()?, *points.last()?);
            let d = (b - a) * 0.5;
            let radius = d.norm() * std::f64::consts::SQRT_2;
            let hinge = [1., -1.].into_iter().find_map(|sign| {
                let center = a + d + Point::new(-d.y, d.x) * sign;
                let mut prior = a;
                let mut n = 0;
                for &q in points {
                    if (q.distance(center) - radius).abs() > radius * 0.002
                        || !q.finite()
                        || (q - center).dot(a - center) < -0.002 * radius * radius
                        || (q - center).dot(b - center) < -0.002 * radius * radius
                    {
                        return None;
                    }
                    let step = q.distance(prior);
                    if step < radius * 0.0001 {
                        continue;
                    }
                    if step > 0.22 * radius || (prior - center).cross(q - center) * sign <= 0. {
                        return None;
                    }
                    prior = q;
                    n += 1;
                }
                (n >= 8).then_some(center)
            })?;
            Sweep {
                hinge,
                ends: [a, b],
                radius,
            }
        }
        _ => return None,
    };
    (curve.radius.is_finite()
        && curve.radius > pen * 18.
        && pen > 0.
        && curve.hinge.finite()
        && curve.ends.iter().all(|p| p.finite()))
    .then_some(curve)
}

#[derive(Clone, Copy)]
struct Line<'a> {
    id: &'a str,
    pen: f64,
    same: bool,
    ends: [Point; 2],
}

impl Line<'_> {
    fn matches(&self, a: Point, b: Point, eps: f64) -> bool {
        let [q, r] = self.ends;
        (q.distance(a) <= eps && r.distance(b) <= eps)
            || (q.distance(b) <= eps && r.distance(a) <= eps)
    }
}

struct Boxed<'a> {
    width: f64,
    depth: f64,
    ids: [&'a str; 4],
}

// The pivot, latch and open leaf are all measured with the same pen.
// Work in a hinge frame with x toward the latch and y toward the leaf.
fn boxed<'a>(
    lines: &[Line<'a>],
    x: f64,
    x_range: [f64; 2],
    y_range: [f64; 2],
    eps: f64,
) -> Option<Boxed<'a>> {
    let root = Point::new(x, 0.);
    let mut result = None;
    let mut axes = [Vec::new(), Vec::new()];
    for l in lines {
        for [a, b] in [l.ends, [l.ends[1], l.ends[0]]] {
            if a.distance(root) > eps {
                continue;
            }
            let d = b - a;
            for (i, (v, w, [lo, hi])) in [(d.x, d.y, x_range), (d.y, d.x, y_range)]
                .into_iter()
                .enumerate()
            {
                if v >= lo && v <= hi && w.abs() <= eps {
                    axes[i].push((l.id, v));
                    if axes[i].len() > 8 {
                        return None;
                    }
                }
            }
        }
    }
    for &(a, width) in &axes[0] {
        for &(b, depth) in &axes[1] {
            let end = root + Point::new(width, depth);
            let Some(c) = lines
                .iter()
                .find(|l| l.matches(Point::new(x + width, 0.), end, eps))
            else {
                continue;
            };
            let Some(d) = lines
                .iter()
                .find(|l| l.matches(Point::new(x, depth), end, eps))
            else {
                continue;
            };
            if result.as_ref().is_some_and(|old: &Boxed<'_>| {
                (old.width - width).abs() > eps || (old.depth - depth).abs() > eps
            }) {
                return None;
            }
            result = Some(Boxed {
                width,
                depth,
                ids: [a, b, c.id, d.id],
            });
        }
    }
    result
}

// Reconstruct the transverse stock depth from matching heavy sub-strokes.
// The casing can be recessed deep inside a composite wall.
struct Returns {
    centers: [Point; 2],
    corners: [Point; 4],
    lo: f64,
    hi: f64,
}

fn returns<'a>(
    lines: &[Line<'a>],
    ends: [f64; 2],
    bead: f64,
    pen: f64,
    eps: f64,
    ids: &mut Proof<'a>,
) -> Option<Returns> {
    let mut bounds = None;
    let mut centers = [Point::new(0., 0.); 2];
    let mut corners = [Point::new(0., 0.); 4];
    for (k, x) in ends.into_iter().enumerate() {
        let mut pieces = vec![];
        for l in lines {
            let [a, b] = l.ends;
            if l.pen < pen * 1.25 || (a.x - x).abs().max((b.x - x).abs()) > eps {
                continue;
            }
            let [a, b] = if a.y < b.y { [a, b] } else { [b, a] };
            pieces.push((a.y, b.y, l.id, l.pen, a, b));
        }
        pieces.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let &(lo, _, _, heavy, first, _) = pieces.first()?;
        let mut last = first;
        let mut hi = lo;
        let mut count = 0;
        for (a, b, id, w, _, end) in pieces {
            if a > hi + eps || (w - heavy).abs() > heavy * 0.01 {
                return None;
            }
            if b > hi + eps * 0.01 {
                hi = b;
                last = end;
                ids.insert(id);
                count += 1;
            }
        }
        if count < 2 || lo > bead + eps || hi < -eps || hi - lo > (ends[1] - ends[0]) * 0.45 {
            return None;
        }
        if bounds.is_some_and(|[a, b]: [f64; 2]| (lo - a).abs().max((hi - b).abs()) > eps) {
            return None;
        }
        bounds = Some([lo, hi]);
        centers[k] = (first + last) * 0.5;
        corners[k] = first;
        corners[3 - k] = last;
    }
    let [lo, hi] = bounds?;
    Some(Returns {
        centers,
        corners,
        lo,
        hi,
    })
}

// A wall face can drift slightly across the opening. Rebuilding a rectangle
// from the averaged centerline then cuts into a jamb at the opposite end.
// Keep all four physical corners and test the normal of every original edge.
pub(crate) fn overlaps(a: [Point; 4], b: [Point; 4]) -> bool {
    [a, b].iter().all(|p| {
        (0..4).all(|i| {
            let d = p[(i + 1) % 4] - p[i];
            if d.norm() < 1e-7 {
                return true;
            }
            let u = d.unit();
            let bounds = |points: [Point; 4]| {
                points
                    .into_iter()
                    .map(|q| u.cross(q - a[0]))
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), x| {
                        (min.min(x), max.max(x))
                    })
            };
            let (x, y) = bounds(a);
            let (s, t) = bounds(b);
            y.min(t) - x.max(s) > 1e-7
        })
    })
}

fn dashed<'a>(lines: &[Line<'a>], ends: [f64; 2], y: f64, eps: f64) -> Option<Proof<'a>> {
    let [a, b] = ends;
    let mut strokes: Vec<_> = lines
        .iter()
        .filter_map(|l| {
            let [p, q] = l.ends;
            let (lo, hi) = (p.x.min(q.x), p.x.max(q.x));
            ((p.y - y).abs().max((q.y - y).abs()) <= eps
                && lo >= a - eps
                && hi <= b + eps
                && hi - lo < (b - a) * 0.25)
                .then_some((lo, hi, l.id))
        })
        .collect();
    strokes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut reach = a;
    let mut gaps = 0;
    let mut ids = Proof::new();
    for (lo, hi, id) in strokes {
        if lo > reach + (b - a) * 0.12 {
            return None;
        }
        if lo > reach + eps {
            gaps += 1
        }
        if hi > reach + eps {
            ids.insert(id);
            reach = hi;
        }
    }
    (gaps >= 3 && reach >= b - eps).then_some(ids)
}

struct Candidate {
    door: Opening,
    clear: [Point; 4],
}

fn measure(arc: &Primitive, ink: &[&Primitive], page: u32) -> Option<Candidate> {
    let s = sweep(arc)?;
    let pen = arc.stroke_width?;
    let r = s.radius;
    let eps = r * 0.003;
    let mut found = None;
    for [open, closed] in [s.ends, [s.ends[1], s.ends[0]]] {
        let u = (closed - s.hinge).unit();
        let n = Point::new(-u.y, u.x) * u.cross(open - s.hinge).signum();
        let project = |q: Point| Point::new((q - s.hinge).dot(u), (q - s.hinge).dot(n));
        let local: Vec<_> =
            ink.iter()
                .filter_map(|p| {
                    let Shape::Line { start, end } = p.shape else {
                        return None;
                    };
                    let same = p.layer == arc.layer;
                    if !same && p.layer.is_some() {
                        return None;
                    }
                    let ends = [start, end].map(project);
                    if ends.iter().any(|q| {
                        q.x < -0.25 * r || q.x > 1.25 * r || q.y < -0.55 * r || q.y > 1.05 * r
                    }) {
                        return None;
                    }
                    Some(Line {
                        id: &p.id,
                        pen: p.stroke_width?,
                        same,
                        ends,
                    })
                })
                .collect();
        if local.len() > MAX_LOCAL {
            continue;
        }
        let fine: Vec<_> = local
            .iter()
            .copied()
            .filter(|l| l.same && (l.pen - pen).abs() <= 0.01 * pen)
            .collect();
        let Some(leaf) = boxed(&fine, 0., [0.018 * r, 0.09 * r], [r - eps, r + eps], eps) else {
            continue;
        };
        let Some(left) = boxed(
            &fine,
            0.,
            [-0.13 * r, -0.025 * r],
            [-0.28 * r, -0.045 * r],
            eps,
        ) else {
            continue;
        };
        let Some(right) = boxed(
            &fine,
            r,
            [0.025 * r, 0.13 * r],
            [-0.28 * r, -0.045 * r],
            eps,
        ) else {
            continue;
        };
        if (left.width + right.width)
            .abs()
            .max((left.depth - right.depth).abs())
            > eps
        {
            continue;
        }
        let ends = [left.width, r + right.width];
        let mut ids = Proof::from([arc.id.as_str()]);
        ids.extend(leaf.ids);
        ids.extend(left.ids);
        ids.extend(right.ids);
        let Some(Returns {
            lo,
            hi,
            centers,
            corners,
        }) = returns(&local, ends, left.depth, pen, eps, &mut ids)
        else {
            continue;
        };
        let Some(dashes) = dashed(&fine, ends, hi, eps).or_else(|| dashed(&fine, ends, lo, eps))
        else {
            continue;
        };
        ids.extend(dashes);
        let [start, end] = centers.map(|p| s.hinge + u * p.x + n * p.y);
        if found.is_some() {
            return None;
        }
        found = Some(Candidate {
            clear: corners.map(|p| s.hinge + u * p.x + n * p.y),
            door: Opening {
                id: String::new(),
                page,
                kind: OpeningKind::Door,
                operation: "Hinged".into(),
                host_wall_id: String::new(),
                host_wall_ids: vec![],
                start,
                end,
                hinge: Some(s.hinge),
                swing_observations: vec![SwingObservation {
                    arc_source_id: arc.id.clone(),
                    segment_source_ids: vec![],
                    hinge: s.hinge,
                    closed_tip: closed,
                    open_tip: open,
                    leaf_tolerance: eps,
                    open_leaf_source_ids: vec![leaf.ids[1].into()],
                    closed_leaf_source_ids: vec![],
                }],
                source_ids: ids.into_iter().map(str::to_owned).collect(),
                evidence: OpeningEvidence::CompositeJambSwing,
                requires_review: true,
                physical_jambs: None,
            },
        });
    }
    found
}

fn allowed(p: &Primitive) -> bool {
    p.id.starts_with("pdf:")
        && !p.id.contains(":clip:")
        && p.stroke_width.is_some_and(|w| w.is_finite() && w > 0.)
        && matches!(
            p.layer_kind(),
            LayerKind::Wall | LayerKind::Door | LayerKind::Unknown
        )
        && (p.layer_category_override.is_none()
            || matches!(p.layer_kind(), LayerKind::Wall | LayerKind::Door))
}

fn partial(p: &Primitive) -> bool {
    matches!(p.shape,Shape::Arc{radius,sweep,..} if (0.3..1.2).contains(&sweep.abs())&& radius>p.stroke_width.unwrap_or(f64::INFINITY)*18.)
}

// Two partly opened glazed leaves must meet at the same latch point.
// Each leaf has its own radial pen, two stile rectangles and continuous
// glazing rails in the closed position. A fixed window lacks both sweeps.
fn paired(arcs: [&Primitive; 2], ink: &[&Primitive], page: u32) -> Option<Candidate> {
    let [a, b] = arcs;
    let pen = a.stroke_width?;
    if a.layer != b.layer
        || (pen - b.stroke_width?).abs() > pen * 0.01
        || !arcs.into_iter().all(partial)
    {
        return None;
    }
    let decode = |p: &Primitive| {
        let Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } = p.shape
        else {
            return None;
        };
        Some((
            center,
            radius,
            [start_angle, start_angle + sweep]
                .map(|t| center + Point::new(t.cos(), t.sin()) * radius),
        ))
    };
    let (h, r, mut left) = decode(a)?;
    let (k, r2, mut right) = decode(b)?;
    let len = h.distance(k);
    let eps = r * 0.002;
    if (r - r2).abs() > eps || (len - r - r2).abs() > eps {
        return None;
    }
    let mid = (h + k) * 0.5;
    for ends in [&mut left, &mut right] {
        if ends[0].distance(mid) > eps {
            ends.swap(0, 1)
        }
        if ends[0].distance(mid) > eps {
            return None;
        }
    }
    let u = (k - h).unit();
    let n = Point::new(-u.y, u.x) * u.cross(left[1] - h).signum();
    let local = |p: Point| Point::new((p - h).dot(u), (p - h).dot(n));
    let world = |p: Point| h + u * p.x + n * p.y;
    let [open, other] = [left[1], right[1]].map(local);
    if open.y < 0.25 * r || (open.y - other.y).abs() > eps || (open.x + other.x - len).abs() > eps {
        return None;
    }
    let lines: Vec<_> = ink
        .iter()
        .filter_map(|p| {
            let Shape::Line { start, end } = p.shape else {
                return None;
            };
            let same = p.layer == a.layer;
            if !same && p.layer.is_some() {
                return None;
            }
            let ends = [start, end].map(local);
            if ends.iter().any(|p| {
                p.x < -0.22 * r || p.x > len + 0.22 * r || p.y < -0.65 * r || p.y > 1.1 * r
            }) {
                return None;
            }
            Some(Line {
                id: &p.id,
                pen: p.stroke_width?,
                same,
                ends,
            })
        })
        .collect();
    if lines.len() > MAX_LOCAL {
        return None;
    }
    let fine: Vec<_> = lines
        .iter()
        .copied()
        .filter(|l| l.same && (l.pen - pen).abs() <= pen * 0.01)
        .collect();
    let find = |x, y| fine.iter().find(|l| l.matches(x, y, eps)).map(|l| l.id);
    let mut ids = Proof::from([a.id.as_str(), b.id.as_str()]);
    let mut swing_observations = vec![];
    let mut thickness: Option<(f64, f64)> = None;
    for (arc, hinge, x, sign, [closed_tip, open_tip]) in
        [(a, h, 0., 1., left), (b, k, len, -1., right)]
    {
        let radial = find(local(hinge), local(open_tip))?;
        ids.insert(radial);
        let stile = |x: f64, s: f64| {
            boxed(
                &fine,
                x,
                if s > 0. {
                    [0.045 * r, 0.16 * r]
                } else {
                    [-0.16 * r, -0.045 * r]
                },
                [-0.15 * r, -0.04 * r],
                eps,
            )
        };
        let pivot = stile(x, sign)?;
        let latch = stile(len * 0.5, -sign)?;
        if (pivot.width + latch.width)
            .abs()
            .max((pivot.depth - latch.depth).abs())
            > eps
            || thickness.is_some_and(|(w, t)| {
                (w - pivot.width.abs()).abs().max((t - pivot.depth).abs()) > eps
            })
        {
            return None;
        }
        thickness = Some((pivot.width.abs(), pivot.depth));
        ids.extend(pivot.ids);
        ids.extend(latch.ids);
        for y in [0., pivot.depth * 0.5, pivot.depth] {
            ids.insert(find(
                Point::new(x + pivot.width, y),
                Point::new(len * 0.5 + latch.width, y),
            )?);
        }
        swing_observations.push(SwingObservation {
            arc_source_id: arc.id.clone(),
            segment_source_ids: vec![],
            hinge,
            closed_tip,
            open_tip,
            leaf_tolerance: eps,
            open_leaf_source_ids: vec![radial.into()],
            closed_leaf_source_ids: vec![],
        });
    }
    let mut cross = fine.iter().filter_map(|l| {
        let [v, w] = l.ends;
        let [lo, hi] = [v.x.min(w.x), v.x.max(w.x)];
        (lo < -0.01 * r
            && hi > len + 0.01 * r
            && (lo + hi - len).abs() < eps
            && (v.y - w.y).abs() < eps
            && v.y < -0.08 * r)
            .then_some((l.id, [lo, hi], v.y))
    });
    let (id, ends, y) = cross.next()?;
    if cross.next().is_some() {
        return None;
    }
    ids.insert(id);
    let Returns {
        lo,
        hi,
        centers,
        corners,
    } = returns(&lines, ends, thickness?.1, pen, eps, &mut ids)?;
    if (lo - y).abs() > eps {
        return None;
    }
    ids.extend(dashed(&fine, ends, hi, eps)?);
    let [start, end] = centers.map(world);
    Some(Candidate {
        clear: corners.map(world),
        door: Opening {
            id: String::new(),
            page,
            kind: OpeningKind::Door,
            operation: "Hinged".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start,
            end,
            hinge: Some(h),
            swing_observations,
            source_ids: ids.into_iter().map(str::to_owned).collect(),
            evidence: OpeningEvidence::CompositeJambSwing,
            requires_review: true,
            physical_jambs: None,
        },
    })
}

pub(crate) fn validate_swing(o: &Opening, sources: &HashMap<&str, &Primitive>) -> bool {
    let Some(obs) = o.swing_observations.first() else {
        return false;
    };
    if !o.id.starts_with(PREFIX) || o.source_ids.len() > MAX_LOCAL + 2 {
        return false;
    }
    let Some(arc) = sources.get(obs.arc_source_id.as_str()) else {
        return false;
    };
    if arc.layer.is_none() || !allowed(arc) {
        return false;
    }
    let mut ink = vec![];
    for id in &o.source_ids {
        let Some(p) = sources.get(id.as_str()) else {
            return false;
        };
        if !allowed(p) {
            return false;
        }
        if p.id != arc.id {
            ink.push(*p)
        }
    }
    let expected = match o.swing_observations.as_slice() {
        [_] => measure(arc, &ink, o.page),
        [_, second] => sources
            .get(second.arc_source_id.as_str())
            .and_then(|q| paired([arc, q], &ink, o.page)),
        _ => None,
    };
    let Some(mut candidate) = expected else {
        return false;
    };
    candidate.door.id = o.id.clone();
    candidate.door == *o
}

fn detect(page: &PageScan) -> Option<Vec<Opening>> {
    page.pdf_input.as_ref()?;
    let mut arcs = vec![];
    let mut partials = vec![];
    let mut lines = vec![];
    let mut images = vec![];
    for p in &page.primitives {
        if let Shape::Image { min, max } = p.shape {
            images.push([min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)]);
        }
        if !allowed(p) {
            continue;
        }
        if matches!(p.shape, Shape::Line { .. }) {
            lines.push(p)
        } else if p.layer.as_ref().is_some_and(|s| !s.trim().is_empty()) {
            if sweep(p).is_some() {
                arcs.push(p)
            } else if partial(p) {
                partials.push(p)
            }
        }
    }
    if arcs.is_empty() && partials.len() < 2 || arcs.len().saturating_mul(lines.len()) > WORK {
        return None;
    }
    let mut blockers = physical_exclusions(page);
    blockers.extend(images);
    blockers.extend(
        page.opening_evidence()
            .map(|o| strip(o.start, o.end, 0.001)),
    );
    if arcs.len().saturating_mul(arcs.len() + blockers.len()) > WORK {
        return None;
    }
    let used: HashSet<_> = page
        .opening_evidence()
        .flat_map(|o| &o.source_ids)
        .collect();
    let sources: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut candidates = vec![];
    let mut budget = WORK;
    if partials.len().saturating_mul(partials.len()) <= WORK {
        for (i, a) in partials.iter().enumerate() {
            if used.contains(&a.id) {
                continue;
            }
            for b in &partials[i + 1..] {
                if used.contains(&b.id) {
                    continue;
                }
                let (
                    Shape::Arc {
                        center: h,
                        radius: r,
                        ..
                    },
                    Shape::Arc {
                        center: k,
                        radius: t,
                        ..
                    },
                ) = (&a.shape, &b.shape)
                else {
                    continue;
                };
                if (r - t).abs() > r * 0.002 || (h.distance(*k) - r - t).abs() > r * 0.002 {
                    continue;
                }
                budget = budget.checked_sub(lines.len() + blockers.len())?;
                if let Some(c) = paired([a, b], &lines, page.page_number)
                    && !blockers.iter().any(|&x| overlaps(c.clear, x))
                {
                    candidates.push(c)
                }
            }
        }
    }
    for arc in arcs {
        if used.contains(&arc.id) {
            continue;
        }
        let Some(c) = measure(arc, &lines, page.page_number) else {
            continue;
        };
        if blockers.iter().any(|&b| overlaps(c.clear, b)) {
            continue;
        }
        candidates.push(c);
    }
    if candidates.len().saturating_mul(candidates.len()) > WORK {
        return None;
    }
    let mut output = vec![];
    for (i, c) in candidates.iter().enumerate() {
        if candidates
            .iter()
            .enumerate()
            .any(|(j, q)| i != j && overlaps(c.clear, q.clear))
        {
            continue;
        }
        let mut door = c.door.clone();
        door.id = format!("{PREFIX}{}:{}", page.page_number, output.len() + 1);
        if validate_swing(&door, &sources) {
            output.push(door)
        }
    }
    Some(output)
}

fn route(o: &Opening) -> RoutingItem {
    RoutingItem {
        kind: RoutingKind::DoorPassageCandidate,
        entity_id: o.id.clone(),
        source_ids: o.source_ids.clone(),
        span: Some(Span {
            start: o.start,
            end: o.end,
        }),
        curve: None,
        room_ids: vec![],
        usable_for_routing: false,
        requires_review: true,
    }
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let doors = detect(page).unwrap_or_default();
    page.semantics.routing.extend(doors.iter().map(route));
    page.openings.extend(doors);
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let failure = "composite swing doors disagree with source geometry";
    let first = page
        .openings
        .iter()
        .position(|o| o.evidence == OpeningEvidence::CompositeJambSwing || o.id.starts_with(PREFIX))
        .unwrap_or(page.openings.len());
    let count = page.openings.len() - first;
    let routes = page
        .semantics
        .routing
        .len()
        .checked_sub(count)
        .ok_or(failure)?;
    if page.semantics.routing[..routes]
        .iter()
        .any(|r| r.entity_id.starts_with(PREFIX))
    {
        return Err(failure.into());
    }
    if count == 0 {
        return if enabled && detect(page).is_some_and(|o| !o.is_empty()) {
            Err(failure.into())
        } else {
            Ok(())
        };
    }
    if !enabled {
        return Err(failure.into());
    }
    let base = page.to_mut();
    let supplied = base.openings.split_off(first);
    let saved = base.semantics.routing.split_off(routes);
    let expected = detect(base).unwrap_or_default();
    if supplied != expected
        || serde_json::to_value(&saved).map_err(|_| failure)?
            != serde_json::to_value(expected.iter().map(route).collect::<Vec<_>>())
                .map_err(|_| failure)?
    {
        return Err(failure.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    #[test]
    fn drifting_faces_use_the_real_jamb_stops() {
        let door = [
            Point::new(4., -1.),
            Point::new(30., -0.999),
            Point::new(30., 1.002),
            Point::new(4., 1.),
        ];
        let stock = |x| strip(Point::new(0., 0.), Point::new(x, 0.), 2.);
        assert!(!overlaps(door, stock(4.)));
        assert!(!overlaps(stock(4.), door));
        assert!(overlaps(door, stock(4.00001)));
    }

    fn page(angle: f64, flat: bool) -> PageScan {
        let mut page = crate::pipeline::scan_document(
            Document {
                pages: vec![super::super::tests::page(vec![])],
                warnings: vec![],
            },
            &Options::default(),
            None,
            false,
        )
        .unwrap()
        .pages
        .remove(0);
        let axis = Point::new(angle.cos(), angle.sin());
        let normal = Point::new(-axis.y, axis.x);
        let hinge = Point::new(60., 60.);
        let at = |x: f64, y: f64| hinge + axis * x + normal * y;
        let mut strokes = vec![];
        let mut add = |shape, pen| {
            strokes.push(Primitive {
                id: format!("pdf:p1:path:{}:subpath:1", strokes.len() + 1),
                shape,
                stroke_width: Some(pen),
                layer: Some("A-Wall".into()),
                layer_category_override: None,
            })
        };
        let curve = if flat {
            let mut points = vec![at(30., 0.); 4];
            points.extend((0..=16).map(|i| {
                let a = FRAC_PI_2 * (i as f64 / 16.);
                at(30. * a.cos(), 30. * a.sin())
            }));
            Shape::Polyline {
                points,
                closed: false,
                filled: false,
            }
        } else {
            Shape::Arc {
                center: hinge,
                radius: 30.,
                start_angle: angle,
                sweep: FRAC_PI_2,
            }
        };
        add(curve, 0.4);
        let mut line = |x, y, a, b, pen| {
            add(
                Shape::Line {
                    start: at(x, y),
                    end: at(a, b),
                },
                pen,
            )
        };
        for (x, y, w, h) in [(0., 0., 1.5, 30.), (0., 0., -2., -4.), (30., 0., 2., -4.)] {
            line(x, y, x + w, y, 0.4);
            line(x, y, x, y + h, 0.4);
            line(x + w, y, x + w, y + h, 0.4);
            line(x, y + h, x + w, y + h, 0.4);
        }
        for x in [-2., 32.] {
            line(x, -4., x, -3., 0.9);
            line(x, -3., x, 0., 0.9);
        }
        for i in 0..7 {
            let start = -2. + i as f64 * 5.;
            line(start, -4., start + 4., -4., 0.4)
        }
        page.primitives = strokes;
        page.pdf_input = Some(
            serde_json::from_value(serde_json::json!({
                "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),
                "sourceImageIds":[],"imageCoverage":0.,"renderWidth":0,"renderHeight":0,
                "threshold":0,"rasterSourceIds":[],"bands":[]
            }))
            .unwrap(),
        );
        page
    }

    #[test]
    fn native_and_flat_swings_replay_with_no_implicit_host_or_wall() {
        for flat in [true, false] {
            for angle in [0., 0.57, 2.2] {
                let mut p = page(angle, flat);
                append(&mut p).unwrap();
                assert_eq!(p.openings.len(), 1, "{angle} {flat}");
                let door = &p.openings[0];
                assert!(door.host_wall_ids.is_empty() && door.requires_review);
                assert!((door.start.distance(door.end) - 34.).abs() < 1e-6);
                assert!(p.walls.is_empty());
                assert!(!p.semantics.routing.last().unwrap().usable_for_routing);
                assert!(rewind(&mut Cow::Borrowed(&p), true).is_ok());
                assert!(rewind(&mut Cow::Borrowed(&p), false).is_err());
                p.openings[0].start.y += 0.3;
                assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
            }
        }
    }

    #[test]
    fn incomplete_hardware_or_changed_arc_fails_closed() {
        let mut p = page(0., true);
        // The terminal dash can coincide with part of the jamb. Removing an
        // interior dash, or any component of the hardware, breaks the proof.
        for i in (0..17).chain(18..23) {
            let mut q = p.clone();
            q.primitives.remove(i);
            append(&mut q).unwrap();
            assert!(q.openings.is_empty(), "missing stroke {i}");
        }
        if let Shape::Polyline { points, .. } = &mut p.primitives[0].shape {
            points[10].y += 3.;
        }
        append(&mut p).unwrap();
        assert!(p.openings.is_empty());
        let mut p = page(0., true);
        if let Shape::Polyline { points, .. } = &mut p.primitives[0].shape {
            points.swap(10, 11)
        }
        append(&mut p).unwrap();
        assert!(p.openings.is_empty());
    }

    fn double() -> PageScan {
        let mut p = page(0., false);
        p.primitives.clear();
        let mut add = |shape, pen| {
            p.primitives.push(Primitive {
                id: format!("pdf:p1:path:{}:subpath:1", p.primitives.len() + 1),
                shape,
                stroke_width: Some(pen),
                layer: Some("A-Wall".into()),
                layer_category_override: None,
            })
        };
        let at = |x, y| Point::new(60. + x, 60. + y);
        let a = 0.5_f64;
        for (x, start_angle, sweep) in [(0., 0., a), (60., std::f64::consts::PI, -a)] {
            add(
                Shape::Arc {
                    center: at(x, 0.),
                    radius: 30.,
                    start_angle,
                    sweep,
                },
                0.4,
            )
        }
        let mut line = |x, y, w, z, pen| {
            add(
                Shape::Line {
                    start: at(x, y),
                    end: at(w, z),
                },
                pen,
            )
        };
        for (x, sign) in [(0., 1.), (60., -1.)] {
            line(x, 0., x + sign * 30. * a.cos(), 30. * a.sin(), 0.4);
            for (t, s) in [(x, sign), (30., -sign)] {
                line(t, 0., t + 3. * s, 0., 0.4);
                line(t, -2.5, t + 3. * s, -2.5, 0.4);
                line(t + 3. * s, 0., t + 3. * s, -2.5, 0.4);
                line(t, 0., t, -2.5, 0.4);
            }
            for y in [0., -1.25, -2.5] {
                line(x + sign * 3., y, 30. - sign * 3., y, 0.4)
            }
            let stop = x - sign * 1.5;
            line(stop, -7., stop, -3., 0.9);
            line(stop, -3., stop, 4., 0.9);
        }
        line(-1.5, -7., 61.5, -7., 0.4);
        for i in 0..9 {
            let t = -1.5 + i as f64 * 7.;
            line(t, 4., t + if i == 8 { 7. } else { 5. }, 4., 0.4);
        }
        p
    }

    #[test]
    fn twin_glazed_leaf_requires_both_sweeps_radials_and_closed_panel_rails() {
        let mut p = double();
        append(&mut p).unwrap();
        assert_eq!(p.openings.len(), 1);
        let o = &p.openings[0];
        assert_eq!(o.swing_observations.len(), 2);
        assert!((o.start.distance(o.end) - 63.).abs() < 1e-6);
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_ok());
        for i in [0, 1, 2, 12, 16, 26, 30] {
            let mut q = double();
            q.primitives.remove(i);
            append(&mut q).unwrap();
            assert!(q.openings.is_empty(), "missing {i}");
        }
    }

    #[test]
    fn do_not_duplicate_a_door_or_reuse_an_obstructed_or_masked_aperture() {
        let mut p = page(0., false);
        append(&mut p).unwrap();
        append(&mut p).unwrap();
        assert_eq!(p.openings.len(), 1);
        let mut p = page(0., false);
        let mut mask = p.primitives[0].clone();
        mask.id = "image".into();
        mask.shape = Shape::Image {
            min: Point::new(74., 54.),
            max: Point::new(80., 62.),
        };
        p.primitives.push(mask);
        append(&mut p).unwrap();
        assert!(p.openings.is_empty());
        p.primitives.pop();
        p.primitives[1].stroke_width = None;
        append(&mut p).unwrap();
        assert!(p.openings.is_empty());
    }
}
