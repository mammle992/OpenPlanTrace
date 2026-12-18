//! Recover composite walls drawn as separately filled plies. Measure the
//! common full-width stock only. Mitres or a pen across an opening are
//! never themselves evidence of uninterrupted wall material.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    framed_stock::orient,
    masked_junction_stock::occupied,
};
use crate::model::{
    BodyEvidence, LayerKind, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape, Wall,
};
use std::{borrow::Cow, collections::HashSet};
pub(crate) mod closure;
mod continuations;
#[cfg(test)]
mod tests;
const PREFIX: &str = "composite-stock:";
const MAX_WORK: usize = 4_000_000;
type Addition = (Wall, Vec<String>);
pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

#[derive(Clone, Copy)]
struct Rail<'a> {
    id: &'a str,
    layer: Option<&'a str>,
    pen: f64,
    vertical: bool,
    start: f64,
    end: f64,
    at: f64,
}
impl<'a> Rail<'a> {
    fn new(p: &'a Primitive) -> Option<Self> {
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let vertical = (end.x - start.x).abs() < (end.y - start.y).abs();
        let [a, b] = [start, end].map(|q| orient(q, vertical));
        if (b.y - a.y).abs() > (b.x - a.x).abs() * 0.0001 || a.x == b.x {
            return None;
        }
        Some(Self {
            id: &p.id,
            layer: p.layer.as_deref(),
            pen: p.stroke_width.unwrap_or_default(),
            vertical,
            start: a.x.min(b.x),
            end: a.x.max(b.x),
            at: (a.y + b.y) * 0.5,
        })
    }
    fn same_pen(self, r: Self) -> bool {
        self.pen > 0. && (r.pen - self.pen).abs() < self.pen * 0.01
    }
}

#[derive(Clone, Copy)]
struct Band<'a> {
    id: &'a str,
    lo: f64,
    hi: f64,
    start: f64,
    end: f64,
}

// For each convex polygon, intersect the ranges along the two parallel
// long edges. This removes sloping mitres, including on very narrow skins.
// Collinear extra vertices on an end cap are common on window casings.
fn band<'a>(p: &'a Primitive, r: Rail<'_>, eps: f64) -> Option<Band<'a>> {
    let Shape::Polyline {
        points,
        filled: true,
        closed: true,
    } = &p.shape
    else {
        return None;
    };
    if p.layer.as_deref() != r.layer || !(4..=10).contains(&points.len()) {
        return None;
    }
    let pts = points.iter().map(|q| orient(*q, r.vertical));
    let lo = pts.clone().map(|q| q.y).reduce(f64::min)?;
    let hi = pts.clone().map(|q| q.y).reduce(f64::max)?;
    if hi - lo <= 4. * eps {
        return None;
    }
    let side = |y: f64| {
        let mut xs = pts.clone().filter(|q| (q.y - y).abs() <= eps).map(|q| q.x);
        let x = xs.next()?;
        Some(xs.fold((x, x), |(a, b), v| (a.min(v), b.max(v))))
    };
    let (a, b) = side(lo)?;
    let (c, d) = side(hi)?;
    let (start, end) = (a.max(c), b.min(d));
    if end - start <= eps {
        return None;
    }
    // Replay checks convexity independently of the input-time receipt.
    let mut sign = 0.;
    for (p, q) in pts.clone().zip(pts.clone().cycle().skip(1)) {
        let v = q - p;
        for other in pts.clone() {
            let cross = v.cross(other - p);
            if cross.abs() > 1e-8 {
                if sign * cross < 0. {
                    return None;
                }
                sign = cross.signum();
            }
        }
    }
    Some(Band {
        id: &p.id,
        lo,
        hi,
        start,
        end,
    })
}

struct Run<'a> {
    face: Rail<'a>,
    start: f64,
    end: f64,
    lo: f64,
    hi: f64,
}
impl<'a> Run<'a> {
    // Require an exact, non-overlapping partition in both directions.
    // An insulation course can itself be divided at a perpendicular stem.
    fn plies(
        &self,
        fills: &[&'a Primitive],
        core_ids: &HashSet<&str>,
        shell: bool,
        eps: f64,
    ) -> Option<Vec<&'a str>> {
        let mut pieces: Vec<_> = fills
            .iter()
            .filter_map(|p| band(p, self.face, eps))
            .filter(|p| {
                p.lo >= self.lo - eps
                    && p.hi <= self.hi + eps
                    && p.end > self.start + eps
                    && p.start < self.end - eps
            })
            .collect();
        if pieces.len() > 32 {
            return None;
        }
        pieces.sort_unstable_by(|a, b| a.lo.total_cmp(&b.lo).then(a.start.total_cmp(&b.start)));
        let mut ids = vec![];
        let mut widths = vec![];
        let mut y = self.lo;
        let mut rest = pieces.as_slice();
        while let Some(first) = rest.first() {
            if (first.lo - y).abs() > eps {
                return None;
            }
            let count = rest.iter().take_while(|p| (p.lo - y).abs() <= eps).count();
            let (course, next) = rest.split_at(count);
            let mut x = self.start;
            let mut order = course.to_vec();
            order.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
            for p in order {
                if (p.hi - first.hi).abs() > eps || (p.start.max(self.start) - x).abs() > eps {
                    return None;
                }
                ids.push(p.id);
                x = p.end;
            }
            if x < self.end - eps {
                return None;
            }
            widths.push(first.hi - y);
            y = first.hi;
            rest = next;
        }
        if (self.hi - y).abs() > eps {
            return None;
        }
        let t = self.hi - self.lo;
        match widths.as_slice() {
            [a, b, c]
                if !shell
                    && ids.len() == 3
                    && (a - c).abs() <= 2. * eps
                    && (0.66..=0.84).contains(&(b / t))
                    && core_ids.contains(ids[1]) =>
            {
                Some(ids)
            }
            [..] if shell
                && widths.len() == 4
                && widths.iter().all(|&w| w >= 0.02 * t && w <= 0.6 * t) =>
            {
                Some(ids)
            }
            _ => None,
        }
    }
    fn cap(&self, rails: &[Rail<'a>], x: f64, eps: f64) -> Option<Vec<&'a str>> {
        let mut cross: Vec<_> = rails
            .iter()
            .filter(|r| {
                r.vertical != self.face.vertical
                    && self.face.same_pen(**r)
                    && (r.at - x).abs() <= eps
                    && r.start >= self.lo - eps
                    && r.end <= self.hi + eps
            })
            .collect();
        if cross.len() > 32 {
            return None;
        }
        cross.sort_unstable_by(|a, b| a.start.total_cmp(&b.start).then(a.end.total_cmp(&b.end)));
        cross.dedup_by(|a, b| a.start == b.start && a.end == b.end);
        let mut y = self.lo;
        let mut proof = vec![];
        for r in cross {
            if (r.start - y).abs() > eps {
                return None;
            }
            proof.push(r.id);
            y = r.end;
        }
        (proof.len() >= 3 && (y - self.hi).abs() <= eps).then_some(proof)
    }
}

// At a T, the two ends of the receiving face must belong to the layer
// that also paints the continuation of the core. A nearby cabinet may
// have identical endpoints, even when its layer name has no known role.
fn junction<'a>(
    rails: &[Rail<'a>],
    fills: &[&'a Primitive],
    r: &Run<'a>,
    left: bool,
    eps: f64,
) -> Option<[&'a str; 3]> {
    use std::collections::HashMap;
    let x = if left { r.start } else { r.end };
    let t = r.hi - r.lo;
    let mut ends = HashMap::<&str, [Option<&str>; 2]>::new();
    for a in rails {
        let Some(layer) = a.layer else { continue };
        if a.vertical == r.face.vertical || (a.at - x).abs() > eps || a.end - a.start < t {
            continue;
        }
        if (a.end - r.lo).abs() <= eps {
            ends.entry(layer).or_default()[0] = Some(a.id);
        }
        if (a.start - r.hi).abs() <= eps {
            ends.entry(layer).or_default()[1] = Some(a.id);
        }
    }
    for &p in fills {
        let Some(layer) = p.layer.as_deref() else {
            continue;
        };
        let Some(&[Some(a), Some(b)]) = ends.get(layer) else {
            continue;
        };
        let Some(core) = band(
            p,
            Rail {
                layer: Some(layer),
                ..r.face
            },
            eps,
        ) else {
            continue;
        };
        let contact = if left { core.end } else { core.start };
        if (contact - x).abs() <= eps
            && core.end - core.start > 0.08 * t
            && ((core.lo - r.lo) - (r.hi - core.hi)).abs() <= 2. * eps
            && (0.66..=0.84).contains(&((core.hi - core.lo) / t))
        {
            return Some([a, b, core.id]);
        }
    }
    None
}

fn select(page: &PageScan, extend: bool) -> Option<Vec<Addition>> {
    let visibility = page.finish_visibility.as_ref()?;
    if visibility.status != crate::finish_visibility::VisibilityStatus::Available {
        return None;
    }
    let paint = &visibility.composite_paint_ids;
    if paint.len() < 3 || page.pdf_input.is_none() {
        return None;
    }
    let allowed = |p: &Primitive| {
        matches!(p.layer_kind(), LayerKind::Wall | LayerKind::Unknown)
            && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall)
    };
    let mut rails = vec![];
    let mut fills = vec![];
    for p in &page.primitives {
        if let Some(r) = Rail::new(p) {
            if allowed(p) {
                rails.push(r);
            }
        } else if paint.binary_search(&p.id).is_ok() && allowed(p) {
            fills.push(p);
        }
    }
    if fills.len() < 3 {
        return None;
    }
    let cores: HashSet<_> = page
        .walls
        .iter()
        .filter_map(|w| {
            if w.body == BodyEvidence::FilledBody && w.source_ids.len() == 1 && !is_stock(w) {
                Some(w.source_ids[0].as_str())
            } else {
                None
            }
        })
        .collect();
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let obstacles = occupied(page, &ready);
    let windows: Vec<_> = page
        .openings
        .iter()
        .filter(|o| {
            o.kind == OpeningKind::Window && o.evidence == OpeningEvidence::CompositeWindowFrame
        })
        .collect();
    let mut proposals: Vec<Addition> = vec![];
    let mut work = MAX_WORK;
    for &a in &rails {
        let pen = a.pen;
        let Some(layer) = a.layer else { continue };
        if layer.trim().is_empty() || pen <= 0. || a.end - a.start < 18. * pen {
            continue;
        }
        work = work.checked_sub(rails.len())?;
        for &b in &rails {
            if a.vertical != b.vertical || a.layer != b.layer || b.at == a.at {
                continue;
            }
            let (lo, hi) = (a.at.min(b.at), a.at.max(b.at));
            let t = hi - lo;
            let eps = 0.002 * t;
            let shell = (8.0..=18.0).contains(&(t / pen));
            let paired = a.same_pen(b);
            if paired && b.at < a.at || !paired && (b.pen != 0. || !shell) {
                continue;
            }
            let mut proof = vec![];
            let mut run = Run {
                face: a,
                start: a.start.max(b.start),
                end: a.end.min(b.end),
                lo,
                hi,
            };
            if run.end - run.start < t * 2. {
                continue;
            }
            if !shell {
                if !(3.0..=5.0).contains(&(t / pen))
                    || run.end - run.start < 6. * t
                    || (a.start - b.start).abs().max((a.end - b.end).abs()) > t + eps
                {
                    continue;
                }
                work = work.checked_sub(4 * rails.len() + 64 * fills.len())?;
                let Some(ids) = junction(&rails, &fills, &run, true, eps)
                    .or_else(|| junction(&rails, &fills, &run, false, eps))
                else {
                    continue;
                };
                proof.extend(ids);
            } else {
                work = work.checked_sub(rails.len() * 5 + windows.len() * 2)?;
                // Only traverse a break at a verified perpendicular stem.
                // Both outer end stations require independent evidence.
                if !paired {
                    if (a.start - b.start).abs() > eps || a.end - b.end <= eps {
                        continue;
                    }
                    let Some(c) = rails.iter().find(|c| {
                        c.vertical == a.vertical
                            && c.layer == a.layer
                            && (c.at - b.at).abs() <= eps
                            && c.start > b.end
                            && c.start - b.end <= 0.5 * t
                            && (c.end - a.end).abs() <= eps
                            && c.end - c.start >= t
                    }) else {
                        continue;
                    };
                    let stem_side = |y: f64| {
                        rails.iter().find(|r| {
                            r.vertical != a.vertical
                                && r.layer.is_some()
                                && (r.at - y).abs() <= eps
                                && (r.start - b.at).abs().min((r.end - b.at).abs()) <= eps
                                && r.end - r.start > t
                                && a.same_pen(**r)
                        })
                    };
                    let (Some(left), Some(right)) = (stem_side(b.end), stem_side(c.start)) else {
                        continue;
                    };
                    if left.layer != right.layer
                        || ((left.start - b.at).abs() <= eps) != ((right.start - b.at).abs() <= eps)
                    {
                        continue;
                    }
                    proof.extend([left.id, right.id, c.id]);
                    run.end = a.end;
                }
                let mut framed = false;
                let mut confirmed = true;
                for (x, side) in [(run.start, -1.), (run.end, 1.)] {
                    if let Some(ids) = run.cap(&rails, x, eps) {
                        proof.extend(ids);
                        let tip = orient(Point::new(x, (lo + hi) * 0.5), a.vertical);
                        framed |= windows.iter().any(|o| {
                            let (p, q) = (orient(o.start, a.vertical), orient(o.end, a.vertical));
                            (p.y - q.y).abs() <= eps
                                && o.start.distance(tip).min(o.end.distance(tip)) <= eps
                                && side * (0.5 * (p.x + q.x) - x) > t
                        });
                    } else {
                        let delta = if side < 0. {
                            a.start - b.start
                        } else {
                            a.end - b.end
                        };
                        if !paired || (delta.abs() - t).abs() > eps {
                            confirmed = false;
                        }
                    }
                }
                if !confirmed || !framed {
                    continue;
                }
            }
            work = work.checked_sub(fills.len() * 32 + obstacles.len())?;
            let Some(mut ids) = run.plies(&fills, &cores, shell, eps) else {
                continue;
            };
            ids.extend([a.id, b.id]);
            ids.sort_unstable();
            proof.sort_unstable();
            proof.dedup();
            let y = (lo + hi) * 0.5;
            let w = Wall {
                id: format!("{PREFIX}{}:{}", page.page_number, proposals.len() + 1),
                page: page.page_number,
                start: orient(Point::new(run.start, y), a.vertical),
                end: orient(Point::new(run.end, y), a.vertical),
                thickness: t,
                curve: None,
                body: BodyEvidence::ParallelFaces,
                requires_review: true,
                source_ids: ids.into_iter().map(str::to_owned).collect(),
            };
            let bounds = corners(w.start, w.end, w.thickness);
            if !obstacles
                .iter()
                .any(|o| overlaps(bounds, o.outline, 1e-7) || beside_ready_wall(&w, o.outline))
            {
                proposals.push((w, proof.into_iter().map(str::to_owned).collect()));
            }
        }
    }
    work = work.checked_sub(proposals.len().saturating_mul(proposals.len()))?;
    let areas: Vec<_> = proposals
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect();
    let mut proposals: Vec<_> = proposals
        .into_iter()
        .enumerate()
        .filter_map(|(i, row)| {
            (!areas.iter().enumerate().any(|(j, &b)| {
                i != j && (overlaps(areas[i], b, 1e-7) || beside_ready_wall(&row.0, b))
            }))
            .then_some(row)
        })
        .collect();
    if extend
        && let Some(extra) =
            continuations::recover(page, &rails, &fills, &cores, &proposals, &mut work)
    {
        proposals.extend(extra);
    }
    Some(proposals)
}

fn derive(page: &PageScan) -> Vec<Addition> {
    select(page, true).unwrap_or_default()
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    publish(page, derive(page))
}
fn previous(page: &mut PageScan) -> Result<(), String> {
    publish(page, select(page, false).unwrap_or_default())
}
fn publish(page: &mut PageScan, additions: Vec<Addition>) -> Result<(), String> {
    if additions.is_empty() {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing composite stock decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("misaligned composite stock decisions".into());
    }
    for (wall, sources) in additions {
        decisions.push(WallDecision {
            wall_id: wall.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedCompositeStock,
            component_id: format!("p{}:{}", page.page_number, wall.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: sources,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
        page.semantics
            .routing
            .push(crate::semantics::wall_route(&wall));
        page.walls.push(wall);
    }
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, revision: u8) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        revision >= 67,
        PREFIX,
        |p| select(p, revision >= 68).is_some_and(|x| !x.is_empty()),
        if revision >= 68 { append } else { previous },
        "composite stock disagrees with source material",
    )
}
