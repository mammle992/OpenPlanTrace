//! Capped door jambs attach only at their closed, non-opening end.
//! The opposite stubs at a crossing are drawing evidence, not new material.
use super::super::framed_stock::Guard;
use super::*;
use crate::model::{OpeningEvidence, OpeningKind};

pub(super) fn record_round_caps<'a>(page: &'a PageScan, guards: &mut [Guard<'a>]) {
    let mut by_box = HashMap::new();
    for p in &page.primitives {
        let Shape::Polyline {
            closed: true,
            filled: true,
            points,
        } = &p.shape
        else {
            continue;
        };
        if !(9..=25).contains(&points.len())
            || p.layer_category_override.is_some()
            || !p
                .layer
                .as_deref()
                .and_then(role)
                .is_some_and(|(_, stud)| !stud)
            || points.first() != points.last()
        {
            continue;
        }
        let mut lo = points[0];
        let mut hi = lo;
        for v in &points[1..] {
            lo.x = lo.x.min(v.x);
            lo.y = lo.y.min(v.y);
            hi.x = hi.x.max(v.x);
            hi.y = hi.y.max(v.y);
        }
        let key = [lo.x, lo.y, hi.x, hi.y].map(f64::to_bits);
        by_box.entry(key).or_insert_with(Vec::new).push(p);
    }
    for ((lo, hi), shape) in guards {
        let key = [lo.x, lo.y, hi.x, hi.y].map(f64::to_bits);
        if shape.is_none()
            && let Some(p) = by_box.get_mut(&key).and_then(Vec::pop)
        {
            *shape = Some(p);
        }
    }
}

// Native CAD round line caps can be drawn as little filled circles at
// exactly a wall/return intersection. Only this perimeter ink can meet
// the unused corner. It never gets permission to reach the centerlines.
pub(super) fn corner_cap(
    p: &Primitive,
    lo: Point,
    hi: Point,
    c: &Candidate<'_>,
    src: &Sources<'_>,
) -> bool {
    let Shape::Polyline {
        closed: true,
        filled: true,
        points,
    } = &p.shape
    else {
        return false;
    };
    let Some((group, false)) = p.layer.as_deref().and_then(role) else {
        return false;
    };
    let center = (lo + hi) * 0.5;
    let d = center - c.link.elbow;
    let r = (hi.x - lo.x) * 0.5;
    if r <= 0.
        || r > 0.2 * c.radius
        || ((hi.y - lo.y) * 0.5 - r).abs() > 0.04 * r
        || (d.x.abs() - c.half.x).abs() > 0.04 * r
        || (d.y.abs() - c.half.y).abs() > 0.04 * r
        || c.link.ends.iter().any(|v| (*v - c.link.elbow).dot(d) >= 0.)
        || !c
            .link
            .sources
            .iter()
            .filter_map(|id| src.get(id))
            .flatten()
            .any(|r| r.group == group)
    {
        return false;
    }
    let mut turn = 0.;
    for points in points.windows(2) {
        let u = points[0] - center;
        let v = points[1] - center;
        if (u.norm() - r).abs() > 0.04 * r || u.dot(v) < 0.5 * r * r {
            return false;
        }
        turn += u.cross(v).atan2(u.dot(v));
    }
    (turn.abs() - std::f64::consts::TAU).abs() < 1e-5
}

fn ready(w: &Wall, d: &WallDecision) -> bool {
    d.status == WallStatus::Ready
        && d.placement_extent.is_none()
        && w.id == d.wall_id
        && w.body == BodyEvidence::ParallelFaces
        && w.curve.is_none()
        && (w.start.x == w.end.x || w.start.y == w.end.y)
        && w.thickness > 0.
}

pub(super) fn pier(w: &Wall, d: &WallDecision, turns: bool) -> bool {
    d.reason == WallReason::SourceBoundedFramedStock
        && (super::super::frame_piers::is_stock(w)
            || turns && super::super::frame_turns::is_stock(w))
        && ready(w, d)
        && w.source_ids.len() == 4
        && w.start.distance(w.end) > w.thickness * if turns { 0.65 } else { 1. }
}

// Short material beside a framed opening may join only at the end opposite the
// independently signed frame. The opening-facing end remains reserved.
pub(super) fn closed_end(page: &PageScan, w: &Wall, d: &WallDecision) -> Option<Point> {
    if !super::super::frame_piers::is_stock(w) || d.support_source_ids.len() < 4 {
        return None;
    }
    let axis = (w.end - w.start).unit();
    let mut ends = page.openings.iter().filter_map(|o| {
        for (i, (at, other)) in [(o.start, o.end), (o.end, o.start)].into_iter().enumerate() {
            let signed = match (o.kind, o.evidence) {
                (OpeningKind::Window, OpeningEvidence::ExplicitWindowFrame) => {
                    o.source_ids.len() == 8
                        && o.source_ids[4..]
                            .iter()
                            .any(|id| d.support_source_ids.contains(id))
                }
                (OpeningKind::Door, OpeningEvidence::CappedBypassDoor) => {
                    o.source_ids.len() == 6
                        && o.swing_observations.is_empty()
                        && [i, i + 2]
                            .iter()
                            .all(|&j| d.support_source_ids.contains(&o.source_ids[j]))
                }
                _ => false,
            };
            if !signed {
                continue;
            }
            let dir = (other - at).unit().dot(axis);
            if dir > 0.99999 && at.distance(w.end) < 0.02 * w.thickness {
                return Some(w.start);
            }
            if dir < -0.99999 && at.distance(w.start) < 0.02 * w.thickness {
                return Some(w.end);
            }
        }
        None
    });
    let end = ends.next()?;
    ends.next().is_none().then_some(end)
}

// A note may point just inside the *outside* wall pen at a measured
// corner. Require its entire triangle to stay in the unused quadrant
// and the note's own shaft to go outwards to a visible landing.
pub(super) fn outside_leader<'a>(
    page: &'a PageScan,
    p: &'a Primitive,
    candidate: &Candidate<'_>,
    budget: &mut usize,
) -> Option<[&'a str; 2]> {
    let Shape::Polyline {
        closed: true,
        filled: true,
        points,
    } = &p.shape
    else {
        return None;
    };
    let &[a, b, c] = points.as_slice() else {
        return None;
    };
    let t = 2. * candidate.radius;
    let hub = candidate.link.elbow;
    let center = (a + c) * 0.5;
    let leg = b - center;
    let base = c - a;
    let h = candidate.half;
    let farthest = |pt: Point| ((pt.x - hub.x).abs() / h.x).max((pt.y - hub.y).abs() / h.y);
    if p.layer_category_override.is_some()
        || !p.id.starts_with("pdf:")
        || p.id.contains(":clip:")
        || !p
            .layer_name()
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|s| s.eq_ignore_ascii_case("note") || s.eq_ignore_ascii_case("notes"))
        || !(0.7..1.95).contains(&(leg.norm() / t))
        || !(0.27..0.39).contains(&(base.norm() / leg.norm()))
        || leg.unit().dot(base.unit()).abs() > 0.02
        || !(0.8..=1.).contains(&farthest(b))
        || farthest(a).min(farthest(c)) < 1.3
        || candidate
            .link
            .ends
            .iter()
            .any(|&end| [a, b, c].iter().any(|&v| (end - hub).dot(v - hub) >= 0.))
    {
        return None;
    }
    *budget = budget.checked_sub(page.primitives.len())?;
    let mut shafts = page.primitives.iter().filter(|q| {
        if q.layer != p.layer
            || q.layer_category_override.is_some()
            || !q.id.starts_with("pdf:")
            || q.id.contains(":clip:")
            || !q
                .stroke_width
                .is_some_and(|w| (0.055..0.14).contains(&(w / t)))
        {
            return false;
        }
        let Shape::Polyline {
            closed: false,
            filled: false,
            points,
        } = &q.shape
        else {
            return false;
        };
        let &[first, turn, end] = points.as_slice() else {
            return false;
        };
        first.distance(center) < 0.012 * t
            && first.distance(turn) > 2. * leg.norm()
            && (first - turn).unit().dot(leg.unit()) > 0.9999
            && (turn.x == end.x || turn.y == end.y)
            && end.distance(turn) > 0.35 * t
            && (turn - hub).dot(end - turn) > 0.
    });
    let shaft = shafts.next()?;
    shafts.next().is_none().then_some([&p.id, &shaft.id])
}

pub(super) fn swing(w: &Wall, d: &WallDecision) -> bool {
    d.reason == WallReason::PairedSwingReturns
        && ready(w, d)
        && d.opening_ids.len() == 1
        && w.source_ids.len() == 3
        && (0.25..=1.5).contains(&(w.start.distance(w.end) / w.thickness))
}

fn hosted(page: &PageScan, tip: Tip<'_>) -> bool {
    let w = tip.wall;
    page.openings.iter().any(|o| {
        o.id == tip.decision.opening_ids[0]
            && o.kind == OpeningKind::Door
            && o.evidence == OpeningEvidence::WallGapSwing
            && o.host_wall_ids.len() == 2
            && w.source_ids.iter().all(|id| o.source_ids.contains(id))
            && [o.start, o.end].into_iter().enumerate().any(|(i, at)| {
                o.host_wall_ids[i] == w.id
                    && at.distance(w.start) < w.thickness * 0.005
                    && (at - (o.start + o.end) * 0.5).unit().dot(tip.direction) > 0.9999
            })
    })
}

struct Draft<'a> {
    lines: Vec<Rail<'a>>,
    ink: HashSet<&'a str>,
}

impl<'a> Draft<'a> {
    fn read(page: &'a PageScan) -> Option<Self> {
        let mut lines = vec![];
        let mut ink = HashSet::new();
        for p in &page.primitives {
            if !matches!(p.shape, Shape::Line { .. }) {
                continue;
            }
            rails(p, |r| {
                if p.stroke_width.is_some_and(|s| s.is_finite() && s > 0.) {
                    ink.insert(r.id);
                }
                lines.push(r);
            });
            if lines.len() > 8192 {
                return None;
            }
        }
        Some(Self { lines, ink })
    }

    fn unique(&self, group: &str, stud: bool, a: Point, axis: Point, eps: f64) -> Option<Rail<'a>> {
        let mut list = self.lines.iter().copied().filter_map(|mut r| {
            if r.group != group || r.stud != stud {
                return None;
            }
            if (r.b - r.a).dot(axis) < 0. {
                std::mem::swap(&mut r.a, &mut r.b);
            }
            (a.distance(r.a) <= eps && (r.b - r.a).unit().dot(axis) > 0.99998).then_some(r)
        });
        let result = list.next()?;
        list.next().is_none().then_some(result)
    }

    // Both jambs must be capped on their own end plane, wall and core.
    // The unplaced perpendicular continuation is used solely to verify that
    // all four wall and stud corners turn outward from an open central joint.
    fn nested(
        &self,
        p: Tip<'a>,
        q: Tip<'a>,
        hub: Point,
        section: Section<'a>,
    ) -> Option<Vec<&'a str>> {
        let t = p.wall.thickness;
        let eps = 0.02 * t;
        let x = q.direction * -1.;
        let y = p.direction * -1.;
        let group = section.lines[0].group;
        let mut sources = vec![];
        for sign in [-1., 1.] {
            let away = x * sign;
            let mut ends = [hub; 4];
            let mut visible = 0;
            for (i, rail) in section.lines.iter().enumerate() {
                let offset = (rail.b - hub).dot(x);
                let width = if rail.stud {
                    let j = if sign > 0. { 2 } else { 1 };
                    (section.lines[j].b - hub).dot(x).abs()
                } else {
                    0.5 * t
                };
                let corner = hub + away * width + y * offset;
                let side = self.unique(group, rail.stud, corner, away, eps)?;
                let outward = if i < 2 { y * -1. } else { y };
                let branch = self.unique(group, rail.stud, corner, outward, eps)?;
                let depth = (side.b - hub).dot(away) - 0.5 * t;
                if !(0.24..1.51).contains(&(depth / t))
                    || side.a.distance(branch.a) > eps
                    || branch.a.distance(branch.b) < 3. * t
                    || (i >= 2 && !p.wall.source_ids.iter().any(|id| id == branch.id))
                    || (sign > 0.
                        && ((side.b - q.wall.start).dot(away).abs() > eps
                            || (!rail.stud && !q.wall.source_ids.iter().any(|id| id == side.id))))
                    || (i != 0 && (side.b - ends[0]).dot(away).abs() > eps)
                {
                    return None;
                }
                ends[i] = side.b;
                visible += usize::from(self.ink.contains(side.id));
                sources.extend([side.id, branch.id]);
            }
            if visible < if sign > 0. { 4 } else { 3 } {
                return None;
            }
            for i in 0..2 {
                let cap = self.unique(group, i == 1, ends[i], y, eps)?;
                if cap.b.distance(ends[3 - i]) > eps
                    || !self.ink.contains(cap.id)
                    || (sign > 0. && i == 0 && !q.wall.source_ids.iter().any(|id| id == cap.id))
                {
                    return None;
                }
                sources.push(cap.id);
            }
        }
        sources.sort_unstable();
        sources.dedup();
        (sources.len() == 20).then_some(sources)
    }
}

// At a stepped crossing the outer two pairs need not continue straight.
// Follow each turn to a real swing jamb and an independently placed
// thinner wall. They bound the joint but neither is a third connected arm.
pub(super) fn stepped<'a>(
    page: &'a PageScan,
    tips: [Tip<'a>; 2],
    sections: [Section<'a>; 2],
    work: &mut usize,
) -> Option<Vec<&'a str>> {
    let i = tips.iter().position(|p| {
        super::super::frame_piers::is_stock(p.wall)
            && p.wall.start.distance(p.wall.end) < p.wall.thickness
    })?;
    let p = tips[i];
    let q = tips[1 - i];
    let t = p.wall.thickness;
    let eps = 0.001 * t;
    *work = work.checked_sub(page.openings.len() * 2 + page.walls.len() + page.primitives.len())?;
    if (t - q.wall.thickness).abs() > eps
        || !page.openings.iter().any(|o| {
            o.evidence == OpeningEvidence::CappedBypassDoor
                && o.source_ids.len() == 6
                && (0..2).any(|j| {
                    [j, j + 2]
                        .iter()
                        .all(|&k| p.decision.support_source_ids.contains(&o.source_ids[k]))
                })
        })
    {
        return None;
    }
    let x = p.direction;
    let y = q.direction;
    let group = sections[i].lines[0].group;
    let mut draft = Draft {
        lines: vec![],
        ink: HashSet::new(),
    };
    for item in &page.primitives {
        rails(item, |r| {
            if r.group == group {
                draft.lines.push(r);
                if item.stroke_width.is_some_and(|s| s.is_finite() && s > 0.) {
                    draft.ink.insert(r.id);
                }
            }
        });
        if draft.lines.len() > 8192 {
            return None;
        }
    }
    *work = work.checked_sub(draft.lines.len() * 10)?;
    let mut evidence = vec![];
    let mut continuation = vec![];
    let mut cap: Option<(Rail<'_>, Point, Point)> = None;
    let mut far = None;
    let mut thickness = 0.;
    for k in 0..2 {
        let stud = k == 1;
        let side = draft.unique(group, stud, sections[i].lines[k].b, y, eps)?;
        let across = draft.unique(group, stud, side.b, x, eps)?;
        let back = draft.unique(group, stud, across.b, y * -1., eps)?;
        let outer = draft.unique(group, stud, back.b, x, eps)?;
        let inner = draft.unique(group, stud, sections[1 - i].lines[k].b, x, eps)?;
        if ![side, across, back, inner]
            .iter()
            .all(|r| draft.ink.contains(r.id))
            || !p.decision.support_source_ids.iter().any(|id| id == side.id)
            || ![side, back]
                .iter()
                .all(|r| (0.2..0.75).contains(&(r.a.distance(r.b) / t)))
            || ![inner, outer].iter().all(|r| r.a.distance(r.b) > 3. * t)
            || (inner.a - outer.a).dot(x) <= eps
        {
            return None;
        }
        let mid = (across.a + across.b) * 0.5;
        if let Some((wall, top, bottom)) = cap {
            // A slightly different finish thickness on each face can
            // shift the core midpoint, never its measured jamb plane.
            let offset = mid - (wall.a + wall.b) * 0.5;
            if offset.dot(y).abs() > eps
                || offset.dot(x).abs() > 0.01 * thickness
                || ![
                    (across.a - wall.a).dot(x),
                    (top - outer.a).dot(y),
                    (inner.a - bottom).dot(y),
                ]
                .iter()
                .all(|d| (0.07..0.22).contains(&(*d / thickness)))
            {
                return None;
            }
        } else {
            thickness = (outer.a - inner.a).dot(y);
            if !(0.5..0.95).contains(&(thickness / t))
                || (thickness - across.a.distance(across.b)).abs() > eps
                || !page.openings.iter().any(|o| {
                    o.kind == OpeningKind::Door
                        && o.evidence == OpeningEvidence::WallGapSwing
                        && !o.swing_observations.is_empty()
                        && o.source_ids.iter().any(|id| id == across.id)
                        && [(o.start, o.end), (o.end, o.start)]
                            .iter()
                            .any(|&(at, end)| {
                                at.distance(mid) < eps && (end - at).unit().dot(y) > 0.9999
                            })
                })
            {
                return None;
            }
            cap = Some((across, outer.a, inner.a));
            far = Some(inner.a + y * (0.5 * thickness));
        }
        continuation.extend([outer.id, inner.id]);
        evidence.extend([side.id, across.id, back.id]);
    }
    let at = far?;
    let mut matched = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, d)| {
            selected(w, d)
                && (w.thickness - thickness).abs() < eps
                && w.source_ids
                    .iter()
                    .all(|id| continuation.contains(&id.as_str()))
                && [(w.start, w.end), (w.end, w.start)]
                    .iter()
                    .any(|&(a, b)| a.distance(at) < eps && (b - a).unit().dot(x) > 0.99999)
        });
    matched.next()?;
    if matched.next().is_some() {
        return None;
    }
    evidence.extend(continuation);
    Some(evidence)
}

pub(super) fn attach<'a>(
    page: &'a PageScan,
    src: &Sources<'a>,
    tips: &[Tip<'a>],
    swings: &[Tip<'a>],
    proposals: &mut Vec<Candidate<'a>>,
    work: &mut usize,
) {
    let Some(draft) = Draft::read(page) else {
        return;
    };
    let mut pending = vec![];
    let mut budget = (*work / 2).min(1_000_000);
    for &q in swings {
        let Some(left) = budget.checked_sub(page.openings.len() + tips.len()) else {
            return;
        };
        budget = left;
        if !hosted(page, q) {
            continue;
        }
        for &p in tips {
            let t = p.wall.thickness;
            if (t - q.wall.thickness).abs() > 0.01 * t || p.direction.dot(q.direction) != 0. {
                continue;
            }
            let hub = p.at + p.direction * (0.5 * q.wall.thickness);
            if hub.distance(q.at + q.direction * (0.5 * t)) > t * 0.005 {
                continue;
            }
            let Some(left) = budget.checked_sub(21 * draft.lines.len() + proposals.len() + 256)
            else {
                return;
            };
            budget = left;
            // A prior corner may already contain the complete jamb proof.
            // Preserve its exact hub so the graph receives one T, not two elbows.
            let prior = proposals.iter().find(|c| {
                c.link.walls.contains(&p.wall.id.as_str())
                    && c.link.elbow.distance(hub) < t * 0.005
                    && q.wall
                        .source_ids
                        .iter()
                        .all(|id| c.link.sources.contains(&id.as_str()))
            });
            let (elbow, sources) = if let Some(c) = prior {
                (c.link.elbow, c.link.sources.clone())
            } else {
                let Some(section) = Section::read(p, q.direction * -1., src) else {
                    continue;
                };
                let Some(ids) = draft.nested(p, q, hub, section) else {
                    continue;
                };
                (hub, ids)
            };
            let half = Point::new((p.at.x - q.at.x).abs(), (p.at.y - q.at.y).abs());
            pending.push(Candidate {
                original: false,
                outer_elbow: false,
                link: Contact {
                    ends: [p.at, q.at],
                    elbow,
                    walls: [&p.wall.id, &q.wall.id],
                    sources,
                },
                radius: half.x.min(half.y),
                half,
                inline: false,
            });
            if proposals.len() + pending.len() > 512 {
                return;
            }
        }
    }
    *work -= (*work / 2).min(1_000_000) - budget;
    proposals.extend(pending);
}
