//! Short lengths of framed stock beside independently measured windows.
//! A jamb is a boundary, never a reason to extrapolate either wall face.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    framed_stock::{Guard, guards, obstructs, orient, role},
    masked_junction_stock::occupied,
};
use crate::{
    finish_visibility::VisibilityStatus,
    model::{BodyEvidence, OpeningEvidence, PageScan, Point, Primitive, Shape, Wall, segment_iter},
    openings::cased_studs,
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

const PREFIX: &str = "frame-pier:";
const LIMIT: usize = 4_000_000;
type Row = (Wall, Vec<String>);
mod leaders;
mod local;
pub(crate) mod opposite_jambs;
pub(super) mod signed_flanks;
mod slider_return;

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

#[derive(Clone, Copy)]
pub(super) struct Rail<'a> {
    pub(super) id: &'a str,
    pub(super) group: &'a str,
    pub(super) stud: bool,
    pub(super) pen: Option<f64>,
    pub(super) vertical: bool,
    pub(super) a: Point,
    pub(super) b: Point,
}
impl Rail<'_> {
    pub(super) fn at(self, x: f64) -> f64 {
        self.a.y + (self.b.y - self.a.y) * (x - self.a.x) / (self.b.x - self.a.x)
    }
    pub(super) fn visible(self, t: f64) -> bool {
        self.pen.is_some_and(|pen| {
            if self.stud {
                (0.01..0.06).contains(&(pen / t))
            } else {
                (0.065..0.2).contains(&(pen / t))
            }
        })
    }
    pub(super) fn end(self, left: bool) -> Point {
        if left { self.a } else { self.b }
    }
}

pub(super) fn layers(page: &PageScan) -> Option<Vec<Rail<'_>>> {
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut out = vec![];
    for p in &page.primitives {
        if p.layer_category_override.is_some()
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
            || excluded.contains(&p.id)
        {
            continue;
        }
        let Some((group, stud)) = p.layer.as_deref().and_then(role) else {
            continue;
        };
        if !matches!(p.shape, Shape::Line { .. })
            && !matches!(&p.shape,Shape::Polyline{points,filled:false,closed:false} if points.len()<=64)
        {
            continue;
        }
        for (a, b) in segment_iter(&p.shape) {
            let vertical = (b.y - a.y).abs() > (b.x - a.x).abs();
            let [a, b] = [a, b].map(|p| orient(p, vertical));
            let (a, b) = if a.x < b.x { (a, b) } else { (b, a) };
            if b.x <= a.x || (b.y - a.y).abs() > 0.02 * (b.x - a.x) {
                continue;
            }
            out.push(Rail {
                id: &p.id,
                group,
                stud,
                pen: p.stroke_width,
                vertical,
                a,
                b,
            });
            if out.len() > 4096 {
                return None;
            }
        }
    }
    Some(out)
}

#[derive(Clone, Copy)]
struct Jamb<'a> {
    x: f64,
    stud: &'a str,
    casing: &'a str,
    both_casings_visible: bool,
    depth: f64,
}
#[derive(Clone, Copy)]
struct Run<'a> {
    l: f64,
    r: f64,
    y: f64,
    t: f64,
    vertical: bool,
    ends: [Option<Jamb<'a>>; 2],
}

impl Run<'_> {
    fn across(&self, q: Rail<'_>, x: f64) -> bool {
        let e = 0.018 * self.t;
        q.vertical != self.vertical && (q.a.y - x).abs() <= e && (q.b.y - x).abs() <= e
    }
    fn cap(&self, q: Rail<'_>, x: f64, pair: [Rail<'_>; 2]) -> bool {
        let e = 0.018 * self.t;
        self.across(q, x)
            && (q.a.x - pair[0].at(x)).abs() <= e
            && (q.b.x - pair[1].at(x)).abs() <= e
    }
    // A return away from a window needs a physical closure of its own.
    // Either both independent caps coincide, or both longitudinal pens
    // actually turn on the same side of the wall.
    fn closing<'a>(
        &self,
        rails: &[Rail<'a>],
        wall: [Rail<'a>; 2],
        stud: [Rail<'a>; 2],
        left: bool,
    ) -> Option<[Rail<'a>; 2]> {
        let x = if left { self.l } else { self.r };
        let e = 0.018 * self.t;
        let group = wall[0].group;
        if stud.iter().all(|s| (s.end(left).x - x).abs() <= e)
            && let Some(&w) = rails
                .iter()
                .find(|q| q.group == group && !q.stud && self.cap(**q, x, wall))
            && let Some(&s) = rails
                .iter()
                .find(|q| q.group == group && q.stud && self.cap(**q, x, stud))
        {
            return Some([w, s]);
        }
        for k in 0..2 {
            let outer = wall[k].end(left);
            let inner = stud[k].end(left);
            let delta = if left {
                outer.x - inner.x
            } else {
                inner.x - outer.x
            };
            if (outer.x - x).abs() > e || !(0.05..0.23).contains(&(delta / self.t)) {
                continue;
            }
            let branch = |p: Point, is_stud: bool| {
                rails.iter().copied().find(|q| {
                    q.group == group
                        && q.stud == is_stud
                        && q.vertical != self.vertical
                        && q.b.x - q.a.x > 0.35 * self.t
                        && orient(q.end(k == 1), true).distance(p) <= e
                })
            };
            if let (Some(w), Some(s)) = (branch(outer, false), branch(inner, true)) {
                return Some([w, s]);
            }
        }
        None
    }

    fn propose(&self, host: &Wall, rails: &[Rail<'_>]) -> Option<Row> {
        self.prove(host, rails, false)
    }

    fn prove(&self, host: &Wall, rails: &[Rail<'_>], leader: bool) -> Option<Row> {
        self.measure(host, rails, leader, None)
    }

    fn measure(
        &self,
        host: &Wall,
        rails: &[Rail<'_>],
        leader: bool,
        local: Option<&local::Lookup<'_>>,
    ) -> Option<Row> {
        let Self {
            l,
            r,
            y,
            t,
            vertical,
            ends,
        } = *self;
        let long = (r - l) / t > 16.;
        if !(0.6..=28.).contains(&((r - l) / t)) || long && local.is_none() {
            return None;
        }
        let e = 0.018 * t;
        let mut proof = vec![];
        let mut faces: [Option<Rail<'_>>; 2] = [None; 2];
        for &q in rails {
            if q.stud
                || q.vertical != vertical
                || q.a.x > l + e
                || q.b.x < r - e
                || !host.source_ids.iter().any(|id| id == q.id)
            {
                continue;
            }
            let k = usize::from(q.at(l) > y);
            let face = y + if k == 0 { -0.5 * t } else { 0.5 * t };
            if (q.at(l) - face).abs().max((q.at(r) - face).abs()) <= e {
                if let Some(prev) = faces[k] {
                    if local.is_none()
                        || prev.id == q.id
                        || prev.group != q.group
                        || prev.a != q.a
                        || prev.b != q.b
                    {
                        return None;
                    }
                    // A single edge can be overprinted as a line and again
                    // as part of a perimeter polyline. Retain both receipts.
                    if q.visible(t) && !prev.visible(t) {
                        proof.push(prev.id.to_owned());
                        faces[k] = Some(q);
                    } else {
                        proof.push(q.id.to_owned());
                    }
                } else {
                    faces[k] = Some(q);
                }
            }
        }
        let mut wall = [faces[0]?, faces[1]?];
        if wall[0].id == wall[1].id || wall[0].group != wall[1].group {
            return None;
        }
        let mut studs = [None; 2];
        for &q in rails {
            if !q.stud
                || q.vertical != vertical
                || q.group != wall[0].group
                || q.a.x > l + e
                || q.b.x < r - e
            {
                continue;
            }
            let k = usize::from(q.at(l) > y);
            if [l, r].iter().all(|&x| {
                (0.07..0.22).contains(&((q.at(x) - wall[k].at(x)).abs() / t))
                    && (q.at(x) - y).abs() < 0.45 * t
            }) && studs[k].replace(q).is_some()
            {
                return None;
            }
        }
        let mut stud = [studs[0]?, studs[1]?];
        if stud[0].id == stud[1].id
            || [l, r]
                .iter()
                .any(|&x| !(0.62..0.82).contains(&((stud[1].at(x) - stud[0].at(x)) / t)))
        {
            return None;
        }
        if let Some(width) = local {
            self.verify_local(&mut wall, &mut stud, width)?;
        }
        let mut visible_return = false;
        let mut requires_visible_return = false;
        let mut bounded = [l, r];
        for (i, x) in [l, r].into_iter().enumerate() {
            if let Some(j) = ends[i] {
                let cap = rails.iter().find(|q| {
                    q.id == j.stud && q.stud && q.group == wall[0].group && self.cap(**q, x, stud)
                })?;
                // One stud stroke can continue into the frame as a drafting
                // overrun. Crop it only at a visible transverse cap shared by
                // the casing and the exact opposite pen, with an independent
                // visible return at the other end. Never bridge two casings
                // using through-running linework.
                let tips = stud.map(|s| (s.end(i == 0).x - x).abs());
                if tips[0].max(tips[1]) > e
                    && !(local.is_some() && self.in_casing(j, *cap, stud, i == 0))
                {
                    if ends[1 - i].is_some()
                        || tips[0].min(tips[1]) > 1e-6 * t
                        || tips[0].max(tips[1]) > t
                        || !j.both_casings_visible
                        || !cap.visible(t)
                        || !stud.iter().chain(&wall).all(|q| q.visible(t))
                    {
                        return None;
                    }
                    requires_visible_return = true;
                }
                proof.extend([cap.id.to_owned(), j.casing.to_owned()]);
            } else {
                let closing = if let Some(pair) = self.closing(rails, wall, stud, i == 0) {
                    pair
                } else {
                    local?;
                    let pair = self
                        .interleaved(rails, wall, stud, i == 0)
                        .or_else(|| self.inset_cap(rails, wall, stud, i == 0))?;
                    bounded[i] = pair[0].a.y;
                    pair
                };
                visible_return = closing[0].visible(t) && closing[1].visible(t);
                proof.extend(closing.map(|q| q.id.to_owned()));
            }
        }
        if requires_visible_return && !visible_return {
            return None;
        }
        if leader && (!visible_return || !stud.iter().chain(&wall).all(|q| q.visible(t))) {
            return None;
        }
        if long
            && (self.ends.iter().flatten().count() != 1
                || !self.ends.iter().flatten().all(|j| j.both_casings_visible))
        {
            return None;
        }
        // The two inset pens must both be visible over the full span.
        // A corner with a visible matched wall/stud turn can instead
        // confirm the other edge when its full-length receipt was masked.
        if !(stud.iter().all(|q| q.visible(t))
            || visible_return
                && stud.iter().any(|q| q.visible(t))
                && wall.iter().any(|q| q.visible(t)))
        {
            return None;
        }
        let start = bounded[0]
            .max(stud[0].a.x)
            .max(stud[1].a.x)
            .max(wall[0].a.x)
            .max(wall[1].a.x);
        let end = bounded[1]
            .min(stud[0].b.x)
            .min(stud[1].b.x)
            .min(wall[0].b.x)
            .min(wall[1].b.x);
        if end <= start {
            return None;
        }
        // Use the common interior of both face strokes at both endpoints.
        let low = wall[0].at(start).max(wall[0].at(end));
        let high = wall[1].at(start).min(wall[1].at(end));
        let center = (low + high) * 0.5;
        let mut ids = vec![
            wall[0].id.to_owned(),
            wall[1].id.to_owned(),
            stud[0].id.to_owned(),
            stud[1].id.to_owned(),
        ];
        ids.sort_unstable();
        proof.retain(|id| !ids.contains(id));
        proof.sort_unstable();
        proof.dedup();
        if proof.len() < 2 {
            return None;
        }
        let body = Wall {
            id: String::new(),
            page: host.page,
            start: orient(Point::new(start, center), vertical),
            end: orient(Point::new(end, center), vertical),
            body: BodyEvidence::ParallelFaces,
            thickness: high - low,
            source_ids: ids,
            curve: None,
            requires_review: true,
        };
        Some((body, proof))
    }

    // Ends of fine glazing strokes can extend just past the nominal cap.
    // Shorten the solid to the ink at that end. The complete guard is
    // still checked afterwards, with no crossing tolerance.
    fn stop_at_ink(&self, w: &mut Wall, protected: &[Guard<'_>]) {
        let v = self.vertical;
        let mut a = orient(w.start, v);
        let mut b = orient(w.end, v);
        let e = w.thickness * 0.0125;
        for &(bounds, _) in protected {
            if !obstructs(w, bounds, false) {
                continue;
            }
            let lo = orient(bounds.0, v);
            let hi = orient(bounds.1, v);
            if self.ends[0].is_some() && lo.x <= self.l + 1e-7 && hi.x <= self.l + e {
                a.x = a.x.max(hi.x);
            }
            if self.ends[1].is_some() && hi.x >= self.r - 1e-7 && lo.x >= self.r - e {
                b.x = b.x.min(lo.x);
            }
        }
        w.start = orient(a, v);
        w.end = orient(b, v);
    }
}

fn select(page: &PageScan, v70: bool) -> Option<Vec<Row>> {
    page.pdf_input.as_ref()?;
    let inventory = page.finish_visibility.as_ref()?;
    if inventory.revision != 1
        || inventory.status != VisibilityStatus::Available
        || page.primitives.len() > 40_000
        || page.walls.len() > 4096
        || !page.openings.iter().any(|o| {
            (o.evidence == OpeningEvidence::ExplicitWindowFrame && o.source_ids.len() == 8)
                || (o.evidence == OpeningEvidence::WallGapSwing && o.host_wall_ids.len() == 2)
                || (v70 && o.evidence == OpeningEvidence::CappedBypassDoor)
        })
    {
        return None;
    }
    let index: HashMap<&str, &Primitive> =
        page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let rails = layers(page)?;
    if rails.is_empty() {
        return None;
    }
    let mut work = LIMIT.checked_sub(page.openings.len().saturating_mul(page.walls.len()))?;
    let protected = guards(page, &mut work)?;
    let mut candidates = vec![];
    let mut local_runs = vec![];
    for host in &page.walls {
        let standard = host.source_ids.len() == 2;
        if !(standard || v70 && host.source_ids.len() == 3) || host.thickness <= 0. {
            continue;
        }
        let vertical = (host.end.y - host.start.y).abs() > (host.end.x - host.start.x).abs();
        let [a, b] = [host.start, host.end].map(|p| orient(p, vertical));
        let (lo, hi) = if a.x < b.x { (a, b) } else { (b, a) };
        if (lo.y - hi.y).abs() > 0.018 * host.thickness {
            continue;
        }
        let mut windows = vec![];
        for o in page.openings.iter().filter(|o| o.host_wall_id == host.id) {
            if !cased_studs::measured(o, &index, host) {
                continue;
            }
            let [x, y] = [o.start, o.end].map(|p| orient(p, vertical).x);
            let both_casings_visible = o.source_ids[4..6].iter().all(|id| {
                index[id.as_str()]
                    .stroke_width
                    .is_some_and(|width| (0.05..0.18).contains(&(width / host.thickness)))
            });
            let jamb = |x: f64, i: usize| Jamb {
                x,
                casing: &o.source_ids[i + 4],
                stud: &o.source_ids[i + 6],
                both_casings_visible,
                depth: match &index[o.source_ids[i + 4].as_str()].shape {
                    Shape::Polyline { points, .. } => points
                        .iter()
                        .map(|&p| (orient(p, vertical).x - x).abs())
                        .fold(0., f64::max),
                    _ => 0.,
                },
            };
            windows.push([
                jamb(x.min(y), usize::from(a.x > b.x)),
                jamb(x.max(y), usize::from(a.x < b.x)),
            ]);
        }
        if windows.is_empty() {
            continue;
        }
        windows.sort_by(|a, b| a[0].x.total_cmp(&b[0].x));
        for i in 0..=windows.len() {
            if standard {
                work = work.checked_sub(rails.len() * 12)?;
            }
            let left = i.checked_sub(1).map(|j| windows[j][1]);
            let right = windows.get(i).map(|w| w[0]);
            let run = Run {
                l: left.map_or(lo.x, |j| j.x),
                r: right.map_or(hi.x, |j| j.x),
                y: (lo.y + hi.y) * 0.5,
                t: host.thickness,
                vertical,
                ends: [left, right],
            };
            if v70 {
                local_runs.push((host, run));
            }
            if !standard {
                continue;
            }
            if let Some(mut row) = run.propose(host, &rails) {
                work = work.checked_sub(protected.len() * 2)?;
                run.stop_at_ink(&mut row.0, &protected);
                let mut hits = protected.iter().filter(|q| obstructs(&row.0, q.0, false));
                if let Some(&(_, arrow)) = hits.next() {
                    if hits.next().is_some() {
                        continue;
                    }
                    let Some(tip) = arrow else {
                        continue;
                    };
                    work = work.checked_sub(rails.len() * 12 + page.primitives.len())?;
                    let Some(shaft) = leaders::shaft(page, tip, &run) else {
                        continue;
                    };
                    if run.prove(host, &rails, true).is_none() {
                        continue;
                    }
                    row.1.extend([tip.id.clone(), shaft.id.clone()]);
                    row.1.sort_unstable();
                }
                candidates.push(row);
            }
        }
    }
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.as_deref()?)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let obstacles = occupied(page, &ready);
    let padded = if v70 {
        local::swing_guards(page, obstacles.len())
    } else {
        HashMap::new()
    };
    work = work.checked_sub(
        candidates
            .len()
            .saturating_mul(candidates.len() + obstacles.len()),
    )?;
    let outlines = candidates
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect::<Vec<_>>();
    let mut accepted = vec![];
    for (i, (mut w, proof)) in candidates.into_iter().enumerate() {
        let hits = |b| overlaps(outlines[i], b, 1e-8) || beside_ready_wall(&w, b);
        if obstacles.iter().enumerate().any(|(k, o)| {
            hits(o.outline)
                && !padded
                    .get(&k)
                    .is_some_and(|door| local::clear_at_cap(&w, &proof, door, o.outline, &index))
        }) || outlines.iter().enumerate().any(|(j, &b)| i != j && hits(b))
        {
            continue;
        }
        w.id = format!("{PREFIX}{}:{}", page.page_number, accepted.len() + 1);
        accepted.push((w, proof));
    }
    signed_flanks::append(page, &rails, &protected, &mut work, &mut accepted)?;
    if !local_runs.is_empty() {
        local::extend(
            page,
            &local_runs,
            &rails,
            &protected,
            &obstacles,
            &mut accepted,
            &|id, a, b| crate::input::local_pen::width(page, id, a, b),
        );
        opposite_jambs::extend(
            page,
            &local_runs,
            &rails,
            &protected,
            &obstacles,
            &mut accepted,
        );
    }
    if v70 {
        slider_return::extend(page, &rails, &protected, &obstacles, &mut accepted);
    }
    Some(accepted)
}

pub(crate) fn append(page: &mut PageScan, v70: bool) -> Result<(), String> {
    let Some(rows) = select(page, v70) else {
        return Ok(());
    };
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing frame pier decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("misaligned frame pier decisions".into());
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
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool, v70: bool) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| select(p, v70).is_some_and(|rows| !rows.is_empty()),
        if v70 {
            |p| append(p, true)
        } else {
            |p| append(p, false)
        },
        "frame pier disagrees with source material",
    )
}

#[cfg(test)]
mod tests;
