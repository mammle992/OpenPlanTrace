//! Framed lengths bounded by two turns, or by a turn and a measured
//! swing jamb. Each turn must be drawn on both the face and stud layers.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{aperture_guard, beside_ready_wall, corners, overlaps},
    frame_piers::{Rail, layers, signed_flanks::swing_bounds},
    framed_stock::{guards, obstructs, orient},
    masked_junction_stock::material_obstacles,
};
use crate::{
    finish_visibility::VisibilityStatus,
    model::{
        BodyEvidence, Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Wall,
    },
    openings,
};
use std::{borrow::Cow, collections::HashMap};

mod bays;

const PREFIX: &str = "frame-turn:";
#[cfg(test)]
mod tests;
type Row = (Wall, Vec<String>);

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

fn unique<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let q = it.next()?;
    it.next().is_none().then_some(q)
}

struct Rails<'a> {
    wall: [Rail<'a>; 2],
    stud: [Rail<'a>; 2],
    ends: [f64; 2],
    thickness: f64,
}

impl<'a> Rails<'a> {
    // Require two continuous wall strokes around two distinct inset rails.
    // Exclude stud runs which stop at a cap in the interior of either face.
    fn read(a: Rail<'a>, b: Rail<'a>, rails: &[Rail<'a>]) -> Option<Self> {
        let l = a.a.x.max(b.a.x);
        let r = a.b.x.min(b.b.x);
        let t = b.at(l).min(b.at(r)) - a.at(l).max(a.at(r));
        if t <= 0.
            || !(1.1..=48.).contains(&((r - l) / t))
            || [a, b].iter().any(|q| (q.at(l) - q.at(r)).abs() > 0.018 * t)
        {
            return None;
        }
        let wall = [a, b];
        let inset = |k: usize| {
            unique(rails.iter().copied().filter(|q| {
                q.stud
                    && q.group == a.group
                    && q.vertical == a.vertical
                    && q.a.x <= l
                    && q.b.x >= r
                    && [l, r].into_iter().all(|x| {
                        let delta = (q.at(x) - wall[k].at(x)) * (if k == 0 { 1. } else { -1. });
                        (0.07..0.225).contains(&(delta / t))
                    })
            }))
        };
        let stud = [inset(0)?, inset(1)?];
        if a.id == b.id
            || stud[0].id == stud[1].id
            || [l, r]
                .into_iter()
                .any(|x| !(0.59..0.86).contains(&((stud[1].at(x) - stud[0].at(x)) / t)))
        {
            return None;
        }
        Some(Self {
            wall,
            stud,
            ends: [l, r],
            thickness: t,
        })
    }

    fn turn(&self, rails: &[Rail<'a>], side: usize) -> Option<[&'a str; 2]> {
        let x = self.ends[side];
        let t = self.thickness;
        let left = side == 0;
        unique((0..2).filter_map(|k| {
            let a = self.wall[k].end(left);
            let b = self.stud[k].end(left);
            let spread = if left { a.x - b.x } else { b.x - a.x };
            if (a.x - x).abs() > t * 0.018 || !(0.06..0.24).contains(&(spread / t)) {
                return None;
            }
            let arm = |p: Point, stud: bool| {
                unique(
                    rails
                        .iter()
                        .filter(|q| {
                            q.group == self.wall[0].group
                                && q.stud == stud
                                && q.vertical != self.wall[0].vertical
                                && q.b.x - q.a.x > 0.38 * t
                                && orient(q.end(k == 1), true).distance(p) <= 0.018 * t
                        })
                        .map(|q| q.id),
                )
            };
            Some([arm(a, false)?, arm(b, true)?])
        }))
    }

    fn jamb(
        &self,
        rails: &[Rail<'a>],
        doors: &[(&'a Opening, usize)],
        side: usize,
    ) -> Option<(&'a Opening, usize, [&'a str; 2])> {
        let x = self.ends[side];
        let t = self.thickness;
        let pos = |y| orient(Point::new(x, y), self.wall[0].vertical);
        let y = (self.wall[0].at(x) + self.wall[1].at(x)) * 0.5;
        let (door, slot) = unique(doors.iter().copied().filter(|(d, _)| {
            let [a, b] = [d.start, d.end].map(|v| orient(v, self.wall[0].vertical));
            (a.y - b.y).abs() < 0.02 * t
                && (4.0..=10.).contains(&((a.x - b.x).abs() / t))
                && pos(y).distance(if (a.x > b.x) == (side == 0) {
                    d.start
                } else {
                    d.end
                }) < 1e-6
                && self
                    .wall
                    .iter()
                    .all(|q| d.source_ids.iter().any(|id| id == q.id))
        }))?;
        let cap = |pair: [Rail<'a>; 2]| {
            unique(
                rails
                    .iter()
                    .filter(|q| {
                        q.group == self.wall[0].group
                            && q.stud == pair[0].stud
                            && q.vertical != self.wall[0].vertical
                            && q.visible(t)
                            && (q.a.y - x).abs() < 1e-6
                            && (q.b.y - x).abs() < 1e-6
                            && (q.a.x - pair[0].at(x)).abs() < 0.018 * t
                            && (q.b.x - pair[1].at(x)).abs() < 0.018 * t
                            && pair.iter().all(|r| (r.end(side == 0).x - x).abs() < 1e-6)
                    })
                    .map(|q| q.id),
            )
        };
        let face = cap(self.wall)?;
        let inset = cap(self.stud)?;
        if !door.source_ids.iter().any(|id| id == face) {
            return None;
        }
        Some((door, slot, [face, inset]))
    }

    fn measure(
        &self,
        page: &PageScan,
        rails: &[Rail<'a>],
        doors: &[(&'a Opening, usize)],
    ) -> Option<(Row, Option<(&'a Opening, usize)>)> {
        let t = self.thickness;
        let v = self.wall[0].vertical;
        let [a, b] = self.wall;
        let [mut l, mut r] = self.ends;
        let mut y = (a.at(l).max(a.at(r)) + b.at(l).min(b.at(r))) * 0.5;
        let mut proof = vec![];
        let mut door = None;
        for i in 0..2 {
            if let Some(ids) = self.turn(rails, i) {
                proof.extend(ids);
            } else {
                let (d, slot, cap) = self.jamb(rails, doors, i)?;
                if door.replace((d, slot)).is_some() {
                    return None;
                }
                let x = self.ends[i];
                y = (a.at(x) + b.at(x)) * 0.5;
                // A slightly skew swing has a non-axis-aligned opening
                // guard. Stop outside its complete projected thickness.
                let axis = orient((d.end - d.start).unit(), v);
                let trim = axis.y.abs() * t * 0.55;
                if i == 0 {
                    l += trim;
                } else {
                    r -= trim;
                }
                proof.extend(cap);
                let obs = d.swing_observations.first()?;
                proof.push(&obs.arc_source_id);
                proof.extend(obs.open_leaf_source_ids.iter().map(String::as_str));
            }
        }
        let width = (y - a.at(l).max(a.at(r))).min(b.at(l).min(b.at(r)) - y) * 2.;
        if width < t * 0.98 {
            return None;
        }
        let mut ids = Vec::new();
        let mut visible = [0, 0];
        for mut q in self.wall.into_iter().chain(self.stud) {
            let p = |x| orient(Point::new(x, q.at(x)), v);
            if q.pen.is_none() {
                q.pen = crate::input::local_pen::width(page, q.id, p(l), p(r));
            }
            if q.visible(t) {
                visible[usize::from(q.stud)] += 1;
            }
            ids.push(q.id.to_owned());
        }
        if visible[1] != 2 || visible[0] == 0 {
            return None;
        }
        ids.sort_unstable();
        proof.sort_unstable();
        proof.dedup();
        let proof = proof
            .into_iter()
            .filter(|s| !ids.iter().any(|q| q == s))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if proof.len() < 2 {
            return None;
        }
        let wall = Wall {
            id: String::new(),
            page: page.page_number,
            start: orient(Point::new(l, y), v),
            end: orient(Point::new(r, y), v),
            thickness: width,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: ids,
            requires_review: true,
        };
        Some(((wall, proof), door))
    }
}

// A dimension point is harmless only if the whole mark lies *inside*
// an inset pen and its black overprint is present in that pen receipt.
// The name, size or color alone cannot excuse an obstruction.
fn dimension_mark<'a>(
    page: &'a PageScan,
    run: &Rails<'_>,
    bounds: (Point, Point),
) -> Option<&'a str> {
    let v = run.wall[0].vertical;
    let [a, b] = [bounds.0, bounds.1].map(|p| orient(p, v));
    let size = b - a;
    if size.x <= 0.
        || size.y <= 0.
        || size.x.max(size.y) > run.thickness * 0.025
        || a.x < run.ends[0] + run.thickness
        || b.x > run.ends[1] - run.thickness
    {
        return None;
    }
    let tip = unique(page.primitives.iter().filter(|p| {
        let crate::model::Shape::Polyline {
            points,
            filled: true,
            closed: true,
        } = &p.shape
        else {
            return false;
        };
        (4..=12).contains(&points.len())
            && p.layer_category_override.is_none()
            && p.layer_name()
                .rsplit(|c: char| !c.is_alphanumeric())
                .next()
                .is_some_and(|s| {
                    s.eq_ignore_ascii_case("dimension") || s.eq_ignore_ascii_case("dimensions")
                })
            && points
                .iter()
                .map(|&z| orient(z, v))
                .all(|z| z.x >= a.x && z.x <= b.x && z.y >= a.y && z.y <= b.y)
    }))?;
    let evidence = &page.finish_visibility.as_ref()?.local_pens;
    for rail in run.stud {
        if rail.pen.is_some() {
            continue;
        }
        let first = evidence.partition_point(|x| x.pen.source_id.as_str() < rail.id);
        let at = |x| orient(Point::new(x, rail.at(x)), v);
        let Some(w) =
            crate::input::local_pen::width(page, rail.id, at(run.ends[0]), at(run.ends[1]))
        else {
            continue;
        };
        if size.x > w || size.y > w || a.y < rail.at(a.x) - 0.5 * w || b.y > rail.at(b.x) + 0.5 * w
        {
            continue;
        }
        for e in evidence[first..]
            .iter()
            .take_while(|e| e.pen.source_id == rail.id)
        {
            let origin = orient(e.pen.start, v);
            if (origin.y - rail.at(a.x)).abs() > 1e-7 || e.pen.width != w {
                continue;
            }
            let u = (origin.x - a.x).abs();
            let z = (origin.x - b.x).abs();
            if e.marks
                .iter()
                .any(|&[l, r]| (l - u.min(z)).abs() < 1e-7 && (r - u.max(z)).abs() < 1e-7)
            {
                return Some(&tip.id);
            }
        }
    }
    None
}

fn select(page: &PageScan) -> Option<Vec<Row>> {
    page.pdf_input.as_ref()?;
    if page.primitives.len() > 40_000
        || page.walls.len() > 4096
        || page.finish_visibility.as_ref()?.status != VisibilityStatus::Available
    {
        return None;
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.as_deref()?)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let seeds: Vec<_> = ready
        .iter()
        .filter_map(|(w, d)| {
            matches!(
                d.reason,
                WallReason::SourceBoundedFramedStock | WallReason::SourceBoundedStudReturn
            )
            .then_some(w.as_ref())
        })
        .collect();
    if seeds.is_empty() {
        return None;
    }
    let rails = layers(page)?;
    let mut work = 6_000_000usize.checked_sub(rails.len().saturating_mul(rails.len()))?;
    let protected = guards(page, &mut work)?;
    let occupied = material_obstacles(page, &ready);
    let gaps = aperture_guard(page);
    let src = page
        .primitives
        .iter()
        .map(|q| (q.id.as_str(), q))
        .collect::<HashMap<&str, &Primitive>>();
    let mut slot = 0;
    let mut doors = vec![];
    for o in page.opening_evidence() {
        if o.kind == OpeningKind::Door
            && o.evidence == OpeningEvidence::WallGapSwing
            && o.physical_jambs.is_none()
            && o.host_wall_ids.len() == 2
            && o.swing_observations.len() == 1
            && o.source_ids.len() <= 16
            && openings::layered_swing::measured_leaf(o, &src)
            && openings::validate_swing_sources(o, &src)
        {
            doors.push((o, slot + 1));
        }
        slot += 1 + o.swing_observations.len();
    }
    let mut candidates: Vec<Row> = vec![];
    for &a in rails.iter().filter(|q| !q.stud) {
        for &b in &rails {
            if b.stud
                || a.vertical != b.vertical
                || a.group != b.group
                || a.a.y >= b.a.y
                || a.b.x <= b.a.x
                || b.b.x <= a.a.x
            {
                continue;
            }
            work = work.checked_sub(seeds.len())?;
            let t = b.a.y - a.a.y;
            if !seeds.iter().any(|w| (w.thickness - t).abs() <= 0.04 * t) {
                continue;
            }
            work = work.checked_sub(
                rails.len() * 16
                    + doors.len() * 2
                    + gaps.len()
                    + protected.len() * 2
                    + occupied.len()
                    + seeds.len() * 8,
            )?;
            let Some(run) = Rails::read(a, b, &rails) else {
                continue;
            };
            let Some(((wall, mut proof), jamb)) = run.measure(page, &rails, &doors) else {
                continue;
            };
            let shared = seeds.iter().any(|w| {
                (w.thickness - wall.thickness).abs() <= 0.04 * wall.thickness
                    && w.source_ids
                        .iter()
                        .any(|id| wall.source_ids.contains(id) || proof.contains(id))
            });
            if !shared {
                // A second independent check is needed when neither turn
                // shares any source pen with a previously placed wall.
                work = work.checked_sub(page.walls.len())?;
                if jamb.is_some() || !bays::certified(page, &run, &wall) {
                    continue;
                }
            }
            let mut allow = None;
            if let Some((o, i)) = jamb {
                let obs = &o.swing_observations[0];
                let Some(env) = swing_bounds(src.get(obs.arc_source_id.as_str())?) else {
                    continue;
                };
                let Some(ix) = unique(
                    protected
                        .iter()
                        .enumerate()
                        .filter_map(|(i, x)| (x.0 == env).then_some(i)),
                ) else {
                    continue;
                };
                let axis = (o.end - o.start).unit();
                let eps = 0.09 * wall.thickness;
                if [obs.hinge, obs.closed_tip].iter().any(|&p| {
                    let d = (p - o.start).dot(axis);
                    d < -eps || d > o.start.distance(o.end) + eps
                }) {
                    continue;
                }
                allow = Some((ix, i));
            }
            let shape = corners(wall.start, wall.end, wall.thickness);
            if occupied
                .iter()
                .any(|z| overlaps(shape, z.outline, 1e-8) || beside_ready_wall(&wall, z.outline))
                || gaps.iter().enumerate().any(|(i, &g)| {
                    !allow.is_some_and(|(_, slot)| slot == i) && overlaps(shape, g, 1e-8)
                })
            {
                continue;
            }
            let mut blocked = protected.iter().enumerate().filter(|(i, g)| {
                !allow.is_some_and(|(ix, _)| ix == *i) && obstructs(&wall, g.0, false)
            });
            if let Some((_, &(bounds, _))) = blocked.next() {
                if blocked.next().is_some() {
                    continue;
                }
                work = work.checked_sub(page.primitives.len() * 12)?;
                if let Some(mark) = dimension_mark(page, &run, bounds) {
                    proof.push(mark.to_owned());
                } else {
                    if allow.is_some() || !run.fully_visible(page) {
                        continue;
                    }
                    let Some(ids) = bays::pointer(&run, page, &wall, bounds) else {
                        continue;
                    };
                    proof.extend(ids);
                }
                proof.sort_unstable();
                proof.dedup();
            }
            candidates.push((wall, proof));
        }
    }
    work.checked_sub(candidates.len().saturating_mul(candidates.len()))?;
    let candidates = bays::collapse(candidates);
    let rects: Vec<_> = candidates
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect();
    let mut rows = vec![];
    for (i, (mut w, proof)) in candidates.into_iter().enumerate() {
        if rects
            .iter()
            .enumerate()
            .any(|(j, &r)| i != j && (overlaps(rects[i], r, 1e-8) || beside_ready_wall(&w, r)))
        {
            continue;
        }
        w.id = format!("{PREFIX}{}:{}", page.page_number, rows.len() + 1);
        rows.push((w, proof));
    }
    Some(rows)
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let Some(rows) = select(page) else {
        return Ok(());
    };
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing framed decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("misaligned framed decisions".into());
    }
    for (w, support_source_ids) in rows {
        decisions.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedFramedStock,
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
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| select(p).is_some_and(|rows| !rows.is_empty()),
        append,
        "framed wall turns disagree with measured axes",
    )
}
