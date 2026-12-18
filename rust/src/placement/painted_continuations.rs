//! A short partition between two junctions (or a junction and an end)
//! can be too short for a wall observation. Require the actual, unmasked
//! painted body, complete finish strips on both sides and a separate square
//! at a matching placed core. Neither the square nor a gap is new stock.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_cores::{draw_path, interior::interior_layer},
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
    painted_rectangle,
};
use crate::model::{BodyEvidence, OpeningEvidence, PageScan, Point, Wall};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

const PREFIX: &str = "painted-continuation:";
const REASON: WallReason = WallReason::SourceBoundedStaggeredPaintedCore;
const MAX_WORK: usize = 12_000_000;
type Quad = [Point; 4];

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

#[derive(Clone, Copy)]
struct Paint<'a> {
    id: &'a str,
    layer: &'a str,
    corners: Quad,
}

struct Frame {
    start: Point,
    axis: Point,
    length: f64,
    width: f64,
    eps: f64,
}

impl Frame {
    fn read(p: Paint<'_>) -> Option<Self> {
        let [a, mut b, c, mut d] = p.corners;
        if a.distance(b) < a.distance(d) {
            std::mem::swap(&mut b, &mut d)
        }
        let start = (a + d) * 0.5;
        let end = (b + c) * 0.5;
        let width = a.distance(d);
        let length = start.distance(end);
        if !(2.0..=10.).contains(&(length / width)) {
            return None;
        }
        Some(Self {
            start,
            axis: (end - start).unit(),
            width,
            length,
            eps: start.norm().max(end.norm()).max(1.) * 128. * f64::EPSILON,
        })
    }
    fn end(&self) -> Point {
        self.start + self.axis * self.length
    }
    fn project(&self, c: Quad) -> Option<[f64; 4]> {
        let p = c.map(|p| {
            Point::new(
                self.axis.dot(p - self.start),
                self.axis.cross(p - self.start),
            )
        });
        let [a, b, _, d] = p;
        if [a - b, a - d]
            .iter()
            .any(|v| v.x.abs().min(v.y.abs()) > self.eps)
        {
            return None;
        }
        let mut rect = [a.x, a.x, a.y, a.y];
        for v in p {
            rect[0] = rect[0].min(v.x);
            rect[1] = rect[1].max(v.x);
            rect[2] = rect[2].min(v.y);
            rect[3] = rect[3].max(v.y)
        }
        Some(rect)
    }
    fn same(&self, a: f64, b: f64) -> bool {
        (a - b).abs() <= self.eps
    }
    // The core axes may be orthogonal. A transverse leg must end at the
    // far face of an independently retained, full-width finish cap.
    fn anchor<'a>(
        &self,
        square: [f64; 4],
        host: &Wall,
        paint: &[Paint<'a>],
        layer: &str,
        finish: f64,
        work: &mut usize,
    ) -> Option<Option<&'a str>> {
        let [u, v, _, _] = square;
        let [a, b, c, d] = self.project(corners(host.start, host.end, host.thickness))?;
        let half = self.width * 0.5;
        if self.same(c, -half) && self.same(d, half) && (self.same(b, u) || self.same(a, v)) {
            return Some(None);
        }
        if !self.same(a, u) || !self.same(b, v) {
            return None;
        }
        let (lo, hi) = if d < -half {
            (d, -half)
        } else if c > half {
            (half, c)
        } else {
            return None;
        };
        if ((hi - lo) - finish).abs() > 0.002 * finish {
            return None;
        }
        *work = work.saturating_add(paint.len());
        if *work > MAX_WORK {
            return None;
        }
        let mut caps = paint.iter().filter(|t| {
            t.layer == layer
                && self.project(t.corners).is_some_and(|r| {
                    r.into_iter()
                        .zip([u, v, lo, hi])
                        .all(|(x, y)| self.same(x, y))
                })
        });
        let cap = caps.next()?;
        caps.next().is_none().then_some(Some(cap.id))
    }
}

struct Addition {
    wall: Wall,
    parents: Vec<String>,
    sources: Vec<String>,
}

fn prove(
    core: Paint<'_>,
    f: &Frame,
    paint: &[Paint<'_>],
    hosts: &[(&Wall, &str)],
    work: &mut usize,
) -> Option<Addition> {
    let half = 0.5 * f.width;
    let mut faces = [vec![], vec![]];
    let mut joints = [None, None];
    for t in paint {
        if t.layer != core.layer || draw_path(t.id) == draw_path(core.id) {
            continue;
        }
        let Some(rect @ [a, b, c, d]) = f.project(t.corners) else {
            continue;
        };
        if f.same(c, -half) && f.same(d, half) && ((b - a) - f.width).abs() <= 0.01 * f.width {
            let side = if f.same(b, 0.) {
                0
            } else if f.same(a, f.length) {
                1
            } else {
                continue;
            };
            if joints[side].replace((t.id, rect)).is_some() {
                return None;
            }
        }
        let (x, y) = (a.max(0.), b.min(f.length));
        if y - x <= f.eps || !(0.05 * f.width..=0.22 * f.width).contains(&(d - c)) {
            continue;
        }
        let side = if f.same(d, -half) {
            0
        } else if f.same(c, half) {
            1
        } else {
            continue;
        };
        faces[side].push((x, y, d - c, t.id));
        if faces[side].len() > 4 {
            return None;
        }
    }
    let finish = faces[0].first()?.2;
    let mut sources = vec![core.id];
    for mut row in faces {
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut at = 0.;
        for (u, v, w, id) in row {
            if !f.same(u, at) || (w - finish).abs() > 0.002 * finish {
                return None;
            }
            at = v;
            sources.push(id);
        }
        if !f.same(at, f.length) {
            return None;
        }
    }
    let mut parents = vec![];
    for (id, rect) in joints.into_iter().flatten() {
        for &(host, layer) in hosts {
            if layer != core.layer || (host.thickness - f.width).abs() > f.width * 0.01 {
                continue;
            }
            if let Some(cap) = f.anchor(rect, host, paint, core.layer, finish, work) {
                sources.push(id);
                sources.extend(cap);
                parents.push(host.id.clone());
            }
        }
    }
    if parents.is_empty() {
        return None;
    }
    parents.sort_unstable();
    parents.dedup();
    sources.sort_unstable();
    sources.dedup();
    if sources
        .windows(2)
        .any(|s| draw_path(s[0]) == draw_path(s[1]))
    {
        return None;
    }
    let wall = Wall {
        id: format!("{PREFIX}{}", core.id),
        page: hosts[0].0.page,
        start: f.start,
        end: f.end(),
        thickness: f.width,
        body: BodyEvidence::FilledBody,
        curve: None,
        source_ids: vec![core.id.into()],
        requires_review: true,
    };
    Some(Addition {
        wall,
        parents,
        sources: sources.into_iter().map(String::from).collect(),
    })
}

/// A door flank is usually reported with both facing strips. Only use its
/// inner paint as a witness when it begins at the same measured jamb and
/// runs exactly one finish thickness past the placement at the other end.
/// This projected witness is never published or added to the barrier set.
fn flank_core<'a>(w: &Wall, certified: &HashMap<&str, Paint<'a>>) -> Option<(Wall, &'a str)> {
    let axis = (w.end - w.start).unit();
    let length = w.start.distance(w.end);
    let eps = super::roundoff(w) * 2.;
    let mut matches = w.source_ids.iter().filter_map(|id| {
        let p = certified.get(id.as_str())?;
        let points = p
            .corners
            .map(|q| Point::new(axis.dot(q - w.start), axis.cross(q - w.start)));
        let [lo, hi] = [
            points.iter().map(|q| q.y).fold(f64::INFINITY, f64::min),
            points.iter().map(|q| q.y).fold(f64::NEG_INFINITY, f64::max),
        ];
        let width = hi - lo;
        let finish = 0.5 * (w.thickness - width);
        if !(0.05 * width..=0.22 * width).contains(&finish) || (hi + lo).abs() > 0.002 * finish {
            return None;
        }
        let depth = points.iter().map(|q| q.x).fold(f64::NEG_INFINITY, f64::max);
        if (depth - length - finish).abs() > 0.002 * finish
            || ![lo, hi].into_iter().all(|y| {
                [0., depth]
                    .into_iter()
                    .all(|x| points.iter().any(|q| q.distance(Point::new(x, y)) <= eps))
            })
        {
            return None;
        }
        let start = w.start + Point::new(-axis.y, axis.x) * ((lo + hi) * 0.5);
        let end = start + axis * depth;
        Some((
            Wall {
                start,
                end,
                thickness: width,
                source_ids: vec![id.clone()],
                ..w.clone()
            },
            p.layer,
        ))
    });
    let candidate = matches.next()?;
    matches.next().is_none().then_some(candidate)
}

fn derive(page: &PageScan) -> Option<Vec<Addition>> {
    let ds = page.placement_decisions.as_ref()?;
    let authorized: HashSet<_> = page.placement_paint_ids.as_ref()?.iter().collect();
    if !ds.iter().any(|d| {
        d.status == WallStatus::Ready
            && matches!(d.reason, REASON | WallReason::SourceBoundedGroupedFrame)
    }) {
        return None;
    }
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut names = HashMap::new();
    let paint: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            if !authorized.contains(&p.id) || excluded.contains(&p.id) || p.id.contains(":clip:") {
                return None;
            }
            let layer = p.layer.as_deref()?;
            if !*names.entry(layer).or_insert_with(|| interior_layer(layer))
                || !crate::openings::physical_jambs::structural(p)
            {
                return None;
            }
            Some(Paint {
                id: &p.id,
                layer,
                corners: painted_rectangle(&p.shape)?,
            })
        })
        .collect();
    let by_id: HashMap<_, _> = paint.iter().map(|t| (t.id, *t)).collect();
    let observed: HashSet<_> = page
        .walls
        .iter()
        .flat_map(|w| &w.source_ids)
        .map(String::as_str)
        .collect();
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let flanks: Vec<_> = ready
        .iter()
        .filter(|(w, d)| {
            d.reason == WallReason::SourceBoundedGroupedFrame
                && w.curve.is_none()
                && w.body == BodyEvidence::FilledBody
                && d.opening_ids.len() == 1
        })
        .filter_map(|(w, _)| flank_core(w, &by_id))
        .collect();
    let hosts: Vec<_> = ready
        .iter()
        .filter_map(|(w, d)| {
            if d.reason != REASON || w.body != BodyEvidence::FilledBody || w.curve.is_some() {
                return None;
            }
            let [id] = w.source_ids.as_slice() else {
                return None;
            };
            Some((w.as_ref(), by_id.get(id.as_str())?.layer))
        })
        .chain(flanks.iter().map(|(w, l)| (w, *l)))
        .collect();
    if hosts.is_empty() {
        return None;
    }
    let occupied = occupied(page, &ready);
    let sliders: Vec<_> = page
        .openings
        .iter()
        .filter(|o| o.evidence == OpeningEvidence::AuthoredPocketSlidingDoor)
        .map(|o| {
            let v = o.end - o.start;
            corners(o.start - v * 2., o.end + v * 2., v.norm() * 0.25)
        })
        .collect();
    let mut work = page.primitives.len();
    let mut found = vec![];
    for &core in &paint {
        if observed.contains(core.id) {
            continue;
        }
        let Some(f) = Frame::read(core) else { continue };
        work = work.saturating_add(paint.len() + hosts.len() * 3 + occupied.len() + sliders.len());
        if work > MAX_WORK {
            return None;
        }
        if !hosts
            .iter()
            .any(|(w, l)| *l == core.layer && (w.thickness - f.width).abs() < 0.01 * f.width)
        {
            continue;
        }
        let Some(add) = prove(core, &f, &paint, &hosts, &mut work) else {
            continue;
        };
        if occupied.iter().any(|o| {
            overlaps(core.corners, o.outline, f.eps) || beside_ready_wall(&add.wall, o.outline)
        }) || sliders.iter().any(|&p| overlaps(core.corners, p, f.eps))
        {
            continue;
        }
        found.push((core.corners, add));
    }
    if work.saturating_add(found.len().saturating_pow(2)) > MAX_WORK {
        return None;
    }
    let rejected: Vec<_> = found
        .iter()
        .enumerate()
        .map(|(i, (a, _))| {
            found
                .iter()
                .enumerate()
                .any(|(j, (b, _))| i != j && overlaps(*a, *b, 1e-8))
        })
        .collect();
    Some(
        found
            .into_iter()
            .zip(rejected)
            .filter_map(|((_, a), bad)| (!bad).then_some(a))
            .collect(),
    )
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let additions = derive(page).unwrap_or_default();
    if additions.is_empty() {
        return Ok(());
    }
    let ds = page
        .placement_decisions
        .as_mut()
        .ok_or("missing continuation decisions")?;
    if ds.len() != page.walls.len() {
        return Err("misaligned continuation decisions".into());
    }
    for item in additions {
        let w = item.wall;
        ds.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: REASON,
            component_id: format!("p{}:{}", page.page_number, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: item.parents,
            support_source_ids: item.sources,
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
        |p| derive(p).is_some_and(|v| !v.is_empty()),
        append,
        "painted continuations disagree with visible stock",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Primitive, Shape};

    fn fixture(angle: f64, tee: bool) -> PageScan {
        let (mut page, mut decisions) =
            crate::placement::painted_junctions::tests::fixture(angle, 1., false);
        let axis = Point::new(angle.cos(), angle.sin());
        let at = |x, y| Point::new(1000., 1000.) + axis * x + Point::new(-axis.y, axis.x) * y;
        let rect = |id: &str, a, b, c, d| Primitive {
            id: id.into(),
            layer: Some("A-WALL-INTERIOR".into()),
            layer_category_override: None,
            stroke_width: None,
            shape: Shape::Polyline {
                points: vec![at(a, b), at(c, b), at(c, d), at(a, d)],
                closed: true,
                filled: true,
            },
        };
        page.primitives = vec![
            rect("main paint", 0., -5., 200., 5.),
            rect("short", 210., -5., 255., 5.),
            rect("joint", 200., -5., 210., 5.),
            rect("bottom", 210., 5., 255., 6.),
            rect("left", 210., -6., 225., -5.),
            rect("right", 225., -6., 255., -5.),
        ];
        if tee {
            page.walls[0].start = at(205., -90.);
            page.walls[0].end = at(205., -6.);
            page.primitives[0] = rect("main paint", 200., -90., 210., -6.);
            page.primitives.push(rect("cap", 200., -6., 210., -5.));
        }
        page.placement_paint_ids = Some(page.primitives.iter().map(|p| p.id.clone()).collect());
        decisions[0].status = WallStatus::Ready;
        decisions[0].reason = REASON;
        page.placement_decisions = Some(decisions);
        page
    }

    #[test]
    fn opposing_faces_and_square_prove_the_exact_body_only() {
        for angle in [0., 0.701, -1.571] {
            for tee in [false, true] {
                let mut page = fixture(angle, tee);
                let before = page.walls.clone();
                append(&mut page).unwrap();
                assert_eq!(page.walls.len(), 2);
                let w = &page.walls[1];
                assert!((w.start.distance(w.end) - 45.).abs() < 1e-8);
                assert_eq!(w.source_ids, vec!["short"]);
                let mut replay = Cow::Borrowed(&page);
                rewind(&mut replay, true).unwrap();
                assert_eq!(replay.walls, before);
                assert!(rewind(&mut Cow::Borrowed(&page), false).is_err());
                page.placement_decisions.as_mut().unwrap()[1]
                    .support_source_ids
                    .pop();
                assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
            }
        }
    }

    #[test]
    fn incomplete_duplicate_and_occupied_material_remains_unplaced() {
        for case in 0..9 {
            let mut page = fixture(0., true);
            match case {
                0 => page.primitives[1].layer = Some("Furniture".into()),
                1 => {
                    page.placement_paint_ids.as_mut().unwrap().remove(1);
                }
                2 => {
                    page.primitives.remove(2);
                }
                3 => {
                    page.primitives.pop();
                }
                4 => {
                    page.primitives.remove(4);
                }
                5 => {
                    page.primitives.push(page.primitives[4].clone());
                }
                6 => page.placement_decisions.as_mut().unwrap()[0].status = WallStatus::Review,
                _ => {
                    let mut o = crate::openings::physical_jambs::tests::fixture().2;
                    o.start = Point::new(1220., 1000.);
                    o.end = Point::new(1230., 1000.);
                    if case == 8 {
                        o.evidence = OpeningEvidence::AuthoredPocketSlidingDoor;
                        o.start = Point::new(1260., 1000.);
                        o.end = Point::new(1310., 1000.);
                    }
                    page.openings.push(o);
                }
            }
            append(&mut page).unwrap();
            assert_eq!(page.walls.len(), 1, "case {case}");
        }
    }

    #[test]
    fn grouped_frame_can_witness_only_its_printed_inner_strip() {
        for case in 0..4 {
            let mut page = fixture(0., false);
            let w = &mut page.walls[0];
            let d = &mut page.placement_decisions.as_mut().unwrap()[0];
            d.reason = WallReason::SourceBoundedGroupedFrame;
            d.opening_ids.push("measured".into());
            w.thickness = 12.;
            w.end.x -= 1.;
            match case {
                0 => (),
                1 => w.end.x += 0.1,
                2 => w.start.y += 1.,
                _ => w.source_ids.clear(),
            }
            let before = w.clone();
            append(&mut page).unwrap();
            assert_eq!(page.walls[0], before);
            assert_eq!(page.walls.len(), if case == 0 { 2 } else { 1 });
        }
    }
}
