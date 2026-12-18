//! A finish can end one skin short of the end of the underlying core
//! where the facing from a second partition turns through the corner.
//! Locate the turn on the original pen paths. Place only the complete,
//! independently visible rectangular core, never its inferred continuation.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_cores::{draw_path, interior::interior_layer},
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
    painted_rectangle,
};
use crate::model::{BodyEvidence, PageScan, Point, Shape, Wall};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
};

const PREFIX: &str = "interior-return:";
const REASON: WallReason = WallReason::SourceBoundedInteriorReturn;
const MAX_WORK: usize = 8_000_000;
type Quad = [Point; 4];

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

#[derive(Default)]
struct Ink<'a> {
    fills: Vec<(&'a str, Quad)>,
    lines: Vec<(&'a str, [Point; 2])>,
}

struct Frame {
    origin: Point,
    axis: Point,
    t: f64,
    len: f64,
    eps: f64,
}

impl Frame {
    fn of([a, mut b, c, mut d]: Quad) -> Option<Self> {
        if a.distance(b) < a.distance(d) {
            std::mem::swap(&mut b, &mut d)
        }
        let origin = (a + d) * 0.5;
        let end = (b + c) * 0.5;
        let t = a.distance(d);
        let len = origin.distance(end);
        // Small webs between adjacent facade elements are already part
        // of a T contact and must not receive a second centerline.
        if !(2.0..=10.).contains(&(len / t)) {
            return None;
        }
        Some(Self {
            origin,
            axis: (end - origin).unit(),
            t,
            len,
            eps: 128. * f64::EPSILON * origin.norm().max(end.norm()).max(1.),
        })
    }
    fn local(&self, p: Point) -> Point {
        let d = p - self.origin;
        Point::new(self.axis.dot(d), self.axis.cross(d))
    }
    fn range(&self, q: Quad) -> Option<[f64; 4]> {
        let ps = q.map(|p| self.local(p));
        let x = ps.map(|p| p.x);
        let y = ps.map(|p| p.y);
        let a = x.into_iter().fold(f64::INFINITY, f64::min);
        let b = x.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let c = y.into_iter().fold(f64::INFINITY, f64::min);
        let d = y.into_iter().fold(f64::NEG_INFINITY, f64::max);
        ps.iter()
            .all(|p| {
                (p.x - a).abs().min((p.x - b).abs()) <= self.eps
                    && (p.y - c).abs().min((p.y - d).abs()) <= self.eps
            })
            .then_some([a, b, c, d])
    }
}

struct Placement {
    wall: Wall,
    supports: Vec<String>,
    sources: Vec<String>,
}

fn prove(
    f: &Frame,
    id: &str,
    ink: &Ink<'_>,
    hosts: &[&Wall],
    work: &mut usize,
) -> Option<Placement> {
    let eps = f.eps;
    let half = f.t * 0.5;
    let mut sides = [vec![], vec![]];
    for &(k, q) in &ink.fills {
        if draw_path(id) == draw_path(k) {
            continue;
        }
        let Some([a, b, c, d]) = f.range(q) else {
            continue;
        };
        if b <= eps || a >= f.len - eps || !(0.05..=0.22).contains(&((d - c) / f.t)) {
            continue;
        }
        let side = if (d + half).abs() <= eps {
            0
        } else if (c - half).abs() <= eps {
            1
        } else {
            continue;
        };
        if sides[side].len() >= 6 {
            return None;
        }
        sides[side].push((a.max(0.), b.min(f.len), d - c, k));
    }
    let mut parents = BTreeSet::new();
    let mut proof = BTreeSet::from([id]);
    let skin = sides[0].first()?.2;
    let tol = skin * 0.002;
    let mut turns = vec![];
    for (i, mut side) in sides.into_iter().enumerate() {
        let sign = if i == 0 { -1. } else { 1. };
        side.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut at = side.first()?.0;
        let start = at;
        for (a, b, depth, k) in side {
            if (a - at).abs() > eps || (depth - skin).abs() > tol || !proof.insert(k) {
                return None;
            }
            at = b;
        }
        if start > eps && at < f.len - eps {
            return None;
        }
        let face = sign * (half + skin);
        // Require the drafted outer edge of the finish, independently
        // of its paint. A tiny tile at an end can have a separate stroke.
        let mut rails = ink.lines.iter().filter_map(|&(k, line)| {
            let [a, b] = line.map(|p| f.local(p));
            ((a.y - face).abs() <= tol
                && (b.y - face).abs() <= tol
                && a.x.min(b.x) <= skin + tol
                && a.x.max(b.x) >= f.len - skin - tol)
                .then_some(k)
        });
        proof.insert(rails.next()?);
        if rails.next().is_some() {
            return None;
        }
        for (at, gap) in [(start, start), (at, f.len - at)] {
            if gap <= eps {
                continue;
            }
            if (gap - skin).abs() > tol {
                return None;
            }
            // No missing axial strip is tolerated unless a perpendicular
            // pen actually starts on the cut, turning away from the core.
            let k = ink.lines.iter().find_map(|&(k, line)| {
                let [a, b] = line.map(|p| f.local(p));
                let (u, v) = (sign * a.y, sign * b.y);
                ((a.x - at).abs() <= eps
                    && (b.x - at).abs() <= eps
                    && (u.min(v) - sign * face).abs() <= tol
                    && u.max(v) - u.min(v) >= f.t)
                    .then_some(k)
            })?;
            turns.push(k);
        }
    }
    if turns.is_empty() {
        return None;
    }
    proof.extend(turns);
    // A matching placed wall must actually reach the core corner or
    // a transverse, fully painted junction cell. A nearby axis alone
    // cannot certify either a room edge or a return.
    let close = |x: f64, y: f64| (x - y).abs() <= 0.002 * f.t;
    for &w in hosts {
        let Some([a, b, c, d]) = f.range(corners(w.start, w.end, w.thickness)) else {
            continue;
        };
        let across = (w.end - w.start).unit().dot(f.axis).abs() < 1e-8;
        if across {
            if !(close(b - a, f.t)
                && (close(a, f.len) || close(b, 0.))
                && (close(c, half) || close(d, -half)))
            {
                continue;
            }
        } else {
            if !close(c, -half) || !close(d, half) {
                continue;
            }
            let (u, v) = if b <= eps {
                (b, 0.)
            } else if a >= f.len - eps {
                (f.len, a)
            } else {
                continue;
            };
            if v - u > eps {
                if !(0.95..=1.05).contains(&((v - u) / f.t)) {
                    continue;
                }
                *work = work.saturating_add(ink.fills.len());
                if *work > MAX_WORK {
                    return None;
                }
                let Some(k) = ink.fills.iter().find_map(|&(k, q)| {
                    let [s, t, lo, hi] = f.range(q)?;
                    ((s - u).abs() <= eps
                        && (t - v).abs() <= eps
                        && (lo + half).abs() <= eps
                        && (hi - half).abs() <= eps)
                        .then_some(k)
                }) else {
                    continue;
                };
                proof.insert(k);
            }
        }
        parents.insert(w.id.clone());
    }
    if parents.is_empty() {
        return None;
    }
    let wall = Wall {
        id: format!("{PREFIX}{id}"),
        page: hosts[0].page,
        start: f.origin,
        end: f.origin + f.axis * f.len,
        thickness: f.t,
        body: BodyEvidence::FilledBody,
        curve: None,
        source_ids: vec![id.to_owned()],
        requires_review: false,
    };
    Some(Placement {
        wall,
        supports: parents.into_iter().collect(),
        sources: proof.into_iter().map(str::to_owned).collect(),
    })
}

fn derive(page: &PageScan) -> Option<Vec<Placement>> {
    let ds = page.placement_decisions.as_ref()?;
    let visible: HashSet<_> = page.placement_paint_ids.as_ref()?.iter().collect();
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|x| &x.wall.source_ids)
        .chain(page.objects.iter().flat_map(|x| &x.source_ids))
        .collect();
    let mut ink = HashMap::<&str, Ink>::new();
    let mut named = HashMap::new();
    let mut layers = HashMap::new();
    for p in &page.primitives {
        let Some(layer) = p.layer.as_deref() else {
            continue;
        };
        if !*named.entry(layer).or_insert_with(|| interior_layer(layer))
            || !crate::openings::physical_jambs::structural(p)
            || p.id.contains(":clip:")
            || excluded.contains(&p.id)
        {
            continue;
        }
        if let Shape::Line { start, end } = p.shape {
            ink.entry(layer)
                .or_default()
                .lines
                .push((&p.id, [start, end]));
        } else if visible.contains(&p.id)
            && let Some(q) = painted_rectangle(&p.shape)
        {
            ink.entry(layer).or_default().fills.push((&p.id, q));
            layers.insert(&p.id, layer);
        }
    }
    if layers.is_empty() {
        return None;
    }
    let used: HashSet<_> = page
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
    let mut obstacles: Vec<_> = occupied(page, &ready)
        .into_iter()
        .map(|p| p.outline)
        .collect();
    obstacles.extend(
        super::bearing_spine_stock::material_contacts(page)
            .into_iter()
            .map(|x| x.outline),
    );
    obstacles.extend(page.pocket_stock.iter().map(|p| p.pocket_outline));
    obstacles.extend(page.pocket_door_cuts.iter().map(|p| p.outline));
    obstacles.extend(
        page.short_pocket_cuts
            .iter()
            .flat_map(|p| [p.rough, p.chase]),
    );
    let mut work = page.primitives.len();
    let mut found = Vec::new();
    for (layer, ink) in ink {
        let hosts: Vec<_> = ready
            .iter()
            .filter_map(|(w, _)| {
                (w.curve.is_none()
                    && w.body == BodyEvidence::FilledBody
                    && w.source_ids.iter().any(|id| layers.get(id) == Some(&layer)))
                .then_some(w.as_ref())
            })
            .collect();
        if hosts.is_empty() {
            continue;
        }
        for &(id, q) in &ink.fills {
            if used.contains(id) {
                continue;
            }
            let Some(f) = Frame::of(q) else { continue };
            work = work.saturating_add(hosts.len());
            if work > MAX_WORK {
                return None;
            }
            if !hosts
                .iter()
                .any(|w| (w.thickness - f.t).abs() < f.t * 0.002)
            {
                continue;
            }
            work = work.saturating_add(
                ink.fills.len() + 4 * ink.lines.len() + hosts.len() + obstacles.len(),
            );
            if work > MAX_WORK {
                return None;
            }
            let Some(add) = prove(&f, id, &ink, &hosts, &mut work) else {
                continue;
            };
            if obstacles
                .iter()
                .any(|&p| overlaps(q, p, 1e-7) || beside_ready_wall(&add.wall, p))
            {
                continue;
            }
            found.push((q, add));
        }
    }
    if work.saturating_add(found.len().saturating_pow(2)) > MAX_WORK {
        return None;
    }
    let reject: Vec<_> = found
        .iter()
        .enumerate()
        .map(|(i, (q, _))| {
            found
                .iter()
                .enumerate()
                .any(|(j, (p, _))| i != j && overlaps(*q, *p, 1e-7))
        })
        .collect();
    let mut result: Vec<_> = found
        .into_iter()
        .zip(reject)
        .filter_map(|((_, a), bad)| (!bad).then_some(a))
        .collect();
    result.sort_by(|a, b| a.wall.id.cmp(&b.wall.id));
    Some(result)
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    append_stock(page)?;
    crate::openings::signed_short_swing::returns::append(page);
    Ok(())
}

fn append_stock(page: &mut PageScan) -> Result<(), String> {
    let additions = derive(page).unwrap_or_default();
    if additions.is_empty() {
        return Ok(());
    }
    let ds = page
        .placement_decisions
        .as_mut()
        .ok_or("missing decisions for interior returns")?;
    if ds.len() != page.walls.len() {
        return Err("misaligned interior return decisions".into());
    }
    for item in additions {
        let w = item.wall;
        ds.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: REASON,
            component_id: format!("p{}:{}", w.page, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: item.supports,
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
    crate::openings::signed_short_swing::returns::rewind(page, enabled)?;
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| derive(p).is_some_and(|v| !v.is_empty()),
        append_stock,
        "interior return differs from visible faces or structural support",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Primitive;

    fn fixture(angle: f64, scale: f64, across: bool) -> PageScan {
        let (mut page, mut ds) =
            crate::placement::painted_junctions::tests::fixture(angle, scale, false);
        let axis = Point::new(angle.cos(), angle.sin());
        let normal = Point::new(-axis.y, axis.x);
        let at = |u, v| Point::new(1000., 1000.) + (axis * u + normal * v) * scale;
        let primitive = |id: &str, shape| Primitive {
            id: id.into(),
            layer: Some("A-WALL-INTERIOR".into()),
            layer_category_override: None,
            stroke_width: None,
            shape,
        };
        let rect = |id, u, v, x, y| {
            primitive(
                id,
                Shape::Polyline {
                    points: vec![at(u, v), at(x, v), at(x, y), at(u, y)],
                    closed: true,
                    filled: true,
                },
            )
        };
        let line = |id, u, v, x, y| {
            primitive(
                id,
                Shape::Line {
                    start: at(u, v),
                    end: at(x, y),
                },
            )
        };
        page.primitives = vec![
            rect("core", 210., -5., 255., 5.),
            rect("left", 210., -6., 254., -5.),
            rect("right", 205., 5., 256., 6.),
            rect("main paint", 0., -5., 200., 5.),
            rect("square", 200., -5., 210., 5.),
            line("turn", 254., -6., 254., -65.),
            line("line a", 210., -6., 254., -6.),
            line("line b", 205., 6., 256., 6.),
        ];
        if across {
            page.walls[0].start = at(260., -5.);
            page.walls[0].end = at(260., -205.);
            page.primitives[3] = rect("main paint", 255., -205., 265., -5.);
        }
        page.placement_paint_ids =
            Some(page.primitives[..5].iter().map(|p| p.id.clone()).collect());
        ds[0].status = WallStatus::Ready;
        page.placement_decisions = Some(ds);
        page
    }

    #[test]
    fn only_the_native_core_is_placed_and_replayed() {
        for (a, s) in [(0., 1.), (0.9, 0.6), (-1.571, 4.2)] {
            for across in [true, false] {
                let mut page = fixture(a, s, across);
                let before = serde_json::to_value(&page).unwrap();
                append(&mut page).unwrap();
                assert_eq!(page.walls.len(), 2);
                let w = &page.walls[1];
                assert_eq!(w.source_ids, ["core"]);
                assert!((w.start.distance(w.end) - 45. * s).abs() < 1e-9);
                assert!((w.thickness - 10. * s).abs() < 1e-9);
                assert!(rewind(&mut Cow::Borrowed(&page), false).is_err());
                let mut replay = Cow::Borrowed(&page);
                rewind(&mut replay, true).unwrap();
                assert_eq!(before, serde_json::to_value(&*replay).unwrap());
                page.walls[1].end.x += 0.002;
                assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
            }
        }
    }

    #[test]
    fn a_missing_face_unpainted_gap_or_existing_door_vetoes_a_return() {
        for case in 0..7 {
            let mut page = fixture(0., 1., false);
            match case {
                0 => page.primitives.retain(|p| p.id != "turn"),
                1 => page.primitives.retain(|p| p.id != "line b"),
                2 => page
                    .placement_paint_ids
                    .as_mut()
                    .unwrap()
                    .retain(|id| id != "square"),
                3 => page.primitives[0].layer = Some("A-FURN".into()),
                4 => page
                    .placement_paint_ids
                    .as_mut()
                    .unwrap()
                    .retain(|id| id != "core"),
                5 => {
                    let (_, _, mut door) = crate::openings::physical_jambs::tests::fixture();
                    door.start = Point::new(1220., 1000.);
                    door.end = Point::new(1240., 1000.);
                    page.openings.push(door);
                }
                _ => page.walls[0].end.x += 3.,
            }
            append(&mut page).unwrap();
            assert_eq!(page.walls.len(), 1, "case {case}");
        }
    }
}
