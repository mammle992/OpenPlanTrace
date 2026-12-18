//! Resolve concentric wall/stud observations only where both layers agree
//! about both ends. The shorter common stock stops at the actual face turn
//! or a transverse stud cap, even when wall finish crosses a window.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    framed_stock::{Guard, guards, obstructs, orient, role},
    masked_junction_stock::occupied,
};
use crate::{
    finish_visibility::VisibilityStatus,
    model::{BodyEvidence, PageScan, Point, Shape, Wall},
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

const PREFIX: &str = "stud-return:";
const LIMIT: usize = 5_000_000;
pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}
type Row = (Wall, Vec<String>);

#[derive(Clone, Copy)]
struct Edge<'a> {
    group: &'a str,
    stud: bool,
    id: &'a str,
    vertical: bool,
    start: Point,
    end: Point,
    pen: Option<f64>,
}
impl Edge<'_> {
    fn tip(self, left: bool) -> Point {
        if left { self.start } else { self.end }
    }
    fn visible(self, t: f64) -> bool {
        self.pen.is_some_and(|v| {
            if self.stud {
                (0.01..0.06).contains(&(v / t))
            } else {
                (0.065..0.20).contains(&(v / t))
            }
        })
    }
    fn at(self, x: f64) -> f64 {
        self.start.y
            + (self.end.y - self.start.y) * (x - self.start.x) / (self.end.x - self.start.x)
    }
}

fn geometry(page: &PageScan) -> Option<Vec<Edge<'_>>> {
    let omit: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|v| &v.wall.source_ids)
        .chain(page.objects.iter().flat_map(|v| &v.source_ids))
        .collect();
    let mut out = vec![];
    for p in &page.primitives {
        if p.layer_category_override.is_some()
            || omit.contains(&p.id)
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        let Some((group, stud)) = p.layer.as_deref().and_then(role) else {
            continue;
        };
        let mut add = |a: Point, b: Point| {
            let vertical = (b.y - a.y).abs() > (b.x - a.x).abs();
            let [a, b] = [a, b].map(|p| orient(p, vertical));
            let (start, end) = if a.x < b.x { (a, b) } else { (b, a) };
            if end.x > start.x && (end.y - start.y).abs() <= 0.05 * (end.x - start.x) {
                out.push(Edge {
                    group,
                    stud,
                    id: &p.id,
                    vertical,
                    start,
                    end,
                    pen: p.stroke_width,
                });
            }
        };
        match &p.shape {
            Shape::Line { start, end } => add(*start, *end),
            Shape::Polyline {
                points,
                filled: false,
                closed: false,
            } if points.len() <= 64 => {
                for q in points.windows(2) {
                    add(q[0], q[1])
                }
            }
            _ => {}
        }
        if out.len() > 4096 {
            return None;
        }
    }
    Some(out)
}

#[derive(Clone, Copy)]
struct Pair<'a> {
    a: Edge<'a>,
    b: Edge<'a>,
    lo: f64,
    hi: f64,
}
fn pair<'a>(w: &Wall, edges: &HashMap<&str, Vec<Edge<'a>>>) -> Option<Pair<'a>> {
    if w.source_ids.len() != 2 || w.body != BodyEvidence::ParallelFaces || w.curve.is_some() {
        return None;
    }
    let vertical = (w.start.y - w.end.y).abs() > (w.start.x - w.end.x).abs();
    let [a, b] = [w.start, w.end].map(|p| orient(p, vertical));
    let (l, r) = if a.x < b.x { (a, b) } else { (b, a) };
    let t = w.thickness;
    if t <= 0. || r.x - l.x < 4. * t || (l.y - r.y).abs() > 0.025 * t {
        return None;
    }
    let find = |id: &str| -> Option<Edge<'a>> {
        let mut eligible = edges.get(id)?.iter().filter(|q| {
            q.vertical == vertical
                && q.start.x <= l.x + 0.02 * t
                && q.end.x >= r.x - 0.02 * t
                && ((q.at(l.x) - l.y).abs() - t * 0.5).abs() < 0.035 * t
                && ((q.at(r.x) - r.y).abs() - t * 0.5).abs() < 0.035 * t
        });
        let q = eligible.next()?;
        eligible.next().is_none().then_some(*q)
    };
    let a = find(&w.source_ids[0])?;
    let b = find(&w.source_ids[1])?;
    if a.group != b.group || a.stud != b.stud || a.id == b.id {
        return None;
    }
    let (a, b) = if a.at(l.x) < b.at(l.x) {
        (a, b)
    } else {
        (b, a)
    };
    let lo = a.start.x.max(b.start.x);
    let hi = a.end.x.min(b.end.x);
    ((lo - l.x).abs() < 0.02 * t && (hi - r.x).abs() < 0.02 * t && a.at(lo) < l.y && b.at(lo) > l.y)
        .then_some(Pair { a, b, lo, hi })
}

// At a face turn, the inset stud continues outwards parallel to the
// outer face. Both must reach the very same junction on their own axes.
fn joint<'a>(
    edges: &[Edge<'a>],
    wall: Pair<'a>,
    stud: Pair<'a>,
    left: bool,
    tip: f64,
    t: f64,
) -> Option<Vec<Edge<'a>>> {
    let cross = |e: &Edge<'a>| e.group == wall.a.group && e.vertical != wall.a.vertical;
    let [a, b] = [stud.a, stud.b].map(|e| e.tip(left));
    let eps = 0.018 * t;
    if (a.x - tip).abs() < eps
        && (b.x - tip).abs() < eps
        && let Some(cap) = edges.iter().find(|e| {
            cross(e)
                && e.stud
                && orient(e.start, true).distance(a) < eps
                && orient(e.end, true).distance(b) < eps
        })
    {
        let mut out = vec![*cap];
        // The outer wall pens may continue across the glazing. Match a
        // transverse wall closure on the *stud* cap plane in that case.
        if let Some(finish) = edges.iter().find(|e| {
            cross(e)
                && !e.stud
                && (e.start.x - wall.a.at(tip)).abs() < eps
                && (e.end.x - wall.b.at(tip)).abs() < eps
                && (e.start.y - tip).abs() < eps
                && (e.end.y - tip).abs() < eps
        }) {
            out.push(*finish);
        }
        return Some(out);
    }
    let mut out = vec![];
    for (low, face, inset) in [(true, wall.a, stud.a), (false, wall.b, stud.b)] {
        let u = face.tip(left);
        let v = inset.tip(left);
        let inset_extension = if left { u.x - v.x } else { v.x - u.x };
        if (u.x - tip).abs() > eps || !(0.05..0.22).contains(&(inset_extension / t)) {
            continue;
        }
        let branch = |q: Edge<'a>| {
            edges
                .iter()
                .filter(|e| {
                    cross(e)
                        && q.stud == e.stud
                        && e.end.x - e.start.x >= 0.15 * t
                        && orient(e.tip(!low), true).distance(q.tip(left)) < eps
                })
                .max_by_key(|e| e.visible(t))
        };
        if let (Some(w), Some(s)) = (branch(face), branch(inset)) {
            out.extend([*w, *s]);
        }
    }
    (!out.is_empty()).then_some(out)
}

// Window cap dots and rounded arc ends sometimes project barely beyond an
// explicit closure. Always stop short of the actual ink. No tolerance for a
// crossing remains in the final collision check.
fn trim_cap(w: &mut Wall, guards: &[Guard<'_>], capped: [bool; 2]) {
    let v = w.start.x == w.end.x;
    let [mut a, mut b] = [w.start, w.end].map(|p| orient(p, v));
    let limit = 0.018 * w.thickness;
    let left = a.x + limit;
    let right = b.x - limit;
    for &((lo, hi), _) in guards {
        if !obstructs(w, (lo, hi), false) {
            continue;
        }
        let [lo, hi] = [lo, hi].map(|p| orient(p, v));
        if capped[0] && lo.x <= a.x && hi.x <= left {
            a.x = a.x.max(hi.x)
        }
        if capped[1] && hi.x >= b.x && lo.x >= right {
            b.x = b.x.min(lo.x)
        }
    }
    w.start = orient(a, v);
    w.end = orient(b, v);
}

fn derive(page: &PageScan) -> Vec<Row> {
    select(page).unwrap_or_default()
}
fn select(page: &PageScan) -> Option<Vec<Row>> {
    page.pdf_input.as_ref()?;
    let inventory = page.finish_visibility.as_ref()?;
    if inventory.revision != 1
        || inventory.status != VisibilityStatus::Available
        || page.primitives.len() > 40_000
        || page.walls.len() > 4096
    {
        return None;
    }
    let rails = geometry(page)?;
    let mut index = HashMap::new();
    for &r in &rails {
        index.entry(r.id).or_insert_with(Vec::new).push(r);
    }
    let pairs = page
        .walls
        .iter()
        .zip(page.placement_decisions.as_deref()?)
        .filter(|(_, d)| {
            d.reason == WallReason::OverlappingWallAxes
                && d.status == WallStatus::Review
                && d.placement_extent.is_none()
        })
        .filter_map(|(w, _)| pair(w, &index))
        .collect::<Vec<_>>();
    let mut work = LIMIT.checked_sub(pairs.len() * pairs.len())?;
    if pairs.len() < 2 {
        return None;
    }
    let protected = guards(page, &mut work)?;
    let mut proposals = vec![];
    for &wall in pairs.iter().filter(|p| !p.a.stud) {
        for &stud in pairs
            .iter()
            .filter(|p| p.a.stud && p.a.group == wall.a.group && p.a.vertical == wall.a.vertical)
        {
            let l = wall.lo.max(stud.lo);
            let r = wall.hi.min(stud.hi);
            if r <= l {
                continue;
            }
            let y = wall.a.at(l).max(wall.a.at(r));
            let z = wall.b.at(l).min(wall.b.at(r));
            let t = z - y;
            if t <= 0.
                || r - l < 5. * t
                || [l, r].iter().any(|&x| {
                    let a = (stud.a.at(x) - wall.a.at(x)) / t;
                    let b = (wall.b.at(x) - stud.b.at(x)) / t;
                    !(0.07..0.22).contains(&a)
                        || !(0.07..0.22).contains(&b)
                        || (a - b).abs() > 0.115
                        || !(0.19..0.35).contains(&(a + b))
                })
            {
                continue;
            }
            work = work.checked_sub(rails.len() * 12 + protected.len())?;
            let Some(mut proof) = joint(&rails, wall, stud, true, l, t) else {
                continue;
            };
            let Some(far) = joint(&rails, wall, stud, false, r, t) else {
                continue;
            };
            let closed =
                |edges: &[Edge<'_>]| edges.iter().any(|e| e.stud && e.start.x > y && e.end.x < z);
            let capped = [closed(&proof), closed(&far)];
            proof.extend(far);
            let body = [wall.a, wall.b, stud.a, stud.b];
            let pen = |role| {
                proof
                    .iter()
                    .chain(&body)
                    .any(|e| e.stud == role && e.visible(t))
            };
            if !pen(true) || !pen(false) || !proof.iter().any(|e| e.visible(t)) {
                continue;
            }
            let vertical = wall.a.vertical;
            let mut evidence = proof
                .into_iter()
                .map(|v| v.id.to_owned())
                .filter(|id| !body.iter().any(|q| q.id == id))
                .collect::<Vec<_>>();
            evidence.sort_unstable();
            evidence.dedup();
            if evidence.len() < 2 {
                continue;
            }
            let mut w = Wall {
                id: format!("{PREFIX}{}:{}", page.page_number, proposals.len() + 1),
                page: page.page_number,
                start: orient(Point::new(l, (y + z) * 0.5), vertical),
                end: orient(Point::new(r, (y + z) * 0.5), vertical),
                thickness: t,
                curve: None,
                body: BodyEvidence::ParallelFaces,
                requires_review: true,
                source_ids: body.iter().map(|q| q.id.to_owned()).collect(),
            };
            trim_cap(&mut w, &protected, capped);
            proposals.push((w, evidence));
        }
    }
    if proposals.is_empty() {
        return None;
    }
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.as_deref()?)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let obstacles = occupied(page, &ready);
    work.checked_sub(
        proposals
            .len()
            .saturating_mul(proposals.len() + obstacles.len() + protected.len()),
    )?;
    let outlines = proposals
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect::<Vec<_>>();
    Some(
        proposals
            .into_iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let w = &row.0;
                let collision = |b| overlaps(outlines[i], b, 1e-8) || beside_ready_wall(w, b);
                if protected.iter().any(|&(b, _)| obstructs(w, b, false))
                    || obstacles.iter().any(|o| collision(o.outline))
                    || outlines
                        .iter()
                        .enumerate()
                        .any(|(j, &b)| i != j && collision(b))
                {
                    return None;
                }
                Some(row)
            })
            .collect(),
    )
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let additions = derive(page);
    if additions.is_empty() {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing stud return decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("misaligned stud return decisions".into());
    }
    for (w, evidence) in additions {
        decisions.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedStudReturn,
            component_id: format!("p{}:{}", page.page_number, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: evidence,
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
        |p| !derive(p).is_empty(),
        append,
        "stud return disagrees with source material",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{finish_visibility::FinishVisibility, model::Primitive};

    fn fixture(scale: f64, v: bool) -> PageScan {
        let (mut page, _) = super::super::painted_junctions::tests::fixture(0., 1., false);
        page.walls.clear();
        page.rooms.clear();
        page.placement_decisions = Some(vec![]);
        let mut inventory = FinishVisibility::unavailable();
        inventory.status = VisibilityStatus::Available;
        page.finish_visibility = Some(inventory);
        let p = |x: f64, y: f64| orient(Point::new(x * scale, y * scale), v);
        page.primitives = [
            ("Wall", 0., 0., 250., 0., None),
            ("Wall", 0., 10., 250., 10., None),
            ("Stud", -1.2, 1.2, 115., 1.2, None),
            ("Stud", -1.2, 8.8, 115., 8.8, None),
            ("Wall", 0., 0., 0., -20., Some(1.2)),
            ("Stud", -1.2, 1.2, -1.2, -20., Some(0.25)),
            ("Stud", 115., 1.2, 115., 8.8, None),
            ("Window", 115., 1.2, 170., 1.2, None),
            ("Window", 115., 8.8, 170., 8.8, None),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (layer, x, y, r, z, k))| Primitive {
            id: format!("pdf:p1:path:{}:subpath:1", i + 1),
            layer: Some(format!("office|New-{layer}")),
            layer_category_override: None,
            stroke_width: k.map(|s| s * scale),
            shape: Shape::Line {
                start: p(x, y),
                end: p(r, z),
            },
        })
        .collect();
        page.pdf_input=Some(serde_json::from_value(serde_json::json!({
            "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),"sourceImageIds":[],
            "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
        })).unwrap());
        for (i, (x, r, t)) in [(0., 250., 10.), (-1.2, 115., 7.6)].into_iter().enumerate() {
            let id = format!("page:1:wall:{}", i + 1);
            page.walls.push(Wall {
                id: id.clone(),
                page: 1,
                start: p(x, 5.),
                end: p(r, 5.),
                thickness: t * scale,
                body: BodyEvidence::ParallelFaces,
                curve: None,
                requires_review: true,
                source_ids: [2 * i, 2 * i + 1]
                    .map(|j| page.primitives[j].id.clone())
                    .to_vec(),
            });
            page.placement_decisions
                .as_mut()
                .unwrap()
                .push(WallDecision {
                    wall_id: id,
                    status: WallStatus::Review,
                    reason: WallReason::OverlappingWallAxes,
                    component_id: "component".to_owned(),
                    component_wall_count: 2,
                    junction_node_ids: vec![],
                    support_wall_ids: vec![],
                    support_source_ids: vec![],
                    opening_ids: vec![],
                    room_ids: vec![],
                    placement_extent: None,
                });
        }
        page
    }

    #[test]
    fn paired_corners_stop_at_actual_window_cap_and_replay() {
        for vertical in [true, false] {
            for scale in [0.15, 1., 7.] {
                let mut p = fixture(scale, vertical);
                append(&mut p).unwrap();
                assert_eq!(p.walls.len(), 3);
                let w = &p.walls[2];
                assert_eq!(
                    w.end,
                    orient(Point::new(115. * scale, 5. * scale), vertical)
                );
                assert_eq!(w.source_ids.len(), 4);
                assert!(rewind(&mut Cow::Borrowed(&p), true).is_ok());
                assert!(rewind(&mut Cow::Borrowed(&p), false).is_err());
                p.walls[2].end.x += 0.3;
                assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
            }
        }
    }

    #[test]
    fn reject_missing_pen_return_duplicate_and_cross_project_sources() {
        for i in 0..7 {
            let mut p = fixture(1., false);
            p.primitives.remove(i);
            assert!(derive(&p).is_empty(), "missing source {i}");
        }
        for role in [
            "cabinet|New-Stud",
            "office|cabinet-Stud",
            "office|New-Fixture",
        ] {
            let mut p = fixture(1., true);
            p.primitives[2].layer = Some(role.into());
            assert!(derive(&p).is_empty());
        }
        for i in [4, 5] {
            let mut p = fixture(1., false);
            p.primitives[i].stroke_width = None;
            assert!(derive(&p).is_empty());
        }
        let mut p = fixture(1., false);
        p.walls.push(p.walls[1].clone());
        let decisions = p.placement_decisions.as_mut().unwrap();
        decisions.push(decisions[1].clone());
        assert!(derive(&p).is_empty());
    }

    #[test]
    fn opaque_pier_stops_inside_both_frames_and_needs_both_pens() {
        let mut p = fixture(1., false);
        let line = |x, y, u, z| Shape::Line {
            start: Point::new(x, y),
            end: Point::new(u, z),
        };
        p.primitives[2].shape = line(30., 1.2, 115., 1.2);
        p.primitives[3].shape = line(30., 8.8, 115., 8.8);
        p.walls[1].start.x = 30.;
        p.primitives[4].shape = line(30., 0., 30., 10.);
        p.primitives[5].shape = line(30., 1.2, 30., 8.8);
        p.primitives[7].shape = line(0., 1.2, 30.06, 1.2);
        p.primitives[8].shape = line(114.95, 8.8, 250., 8.8);
        let mut end = p.primitives[4].clone();
        end.id = "pdf:p1:path:10:subpath:1".into();
        end.shape = line(115., 0., 115., 10.);
        p.primitives.push(end);
        let actual = derive(&p);
        assert_eq!(actual.len(), 1);
        assert_eq!(actual[0].0.start.x, 30.06);
        assert_eq!(actual[0].0.end.x, 114.95);
        assert_eq!(actual[0].1.len(), 4);
        p.primitives[5].stroke_width = None;
        assert!(derive(&p).is_empty());
        p.primitives[5].stroke_width = Some(0.25);
        p.primitives[8].shape = line(113., 8.8, 250., 8.8);
        assert!(derive(&p).is_empty());
    }

    #[test]
    fn reject_door_glazing_and_painted_masks_even_without_opening_record() {
        for role in ["A-Window", "A-Door", "A-Fill"] {
            let mut p = fixture(1., false);
            let q = &mut p.primitives[7];
            q.layer = Some(role.into());
            q.shape = if role == "A-Fill" {
                Shape::Polyline {
                    points: vec![
                        Point::new(10., -2.),
                        Point::new(20., -2.),
                        Point::new(10., 15.),
                    ],
                    closed: true,
                    filled: true,
                }
            } else {
                Shape::Line {
                    start: Point::new(11., 0.),
                    end: Point::new(11., 10.),
                }
            };
            assert!(derive(&p).is_empty(), "{role}");
        }
        let mut p = fixture(1., false);
        let mut door = crate::openings::physical_jambs::tests::fixture().2;
        door.start = Point::new(20., 5.);
        door.end = Point::new(80., 5.);
        p.openings.push(door);
        assert!(derive(&p).is_empty());
    }
}
