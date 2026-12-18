//! Framed walls. Require two visible face pens, two inset structural rails,
//! and independent end evidence at both ends of their common extent.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::model::{BodyEvidence, LayerKind, PageScan, Point, Shape, Wall};
use std::{borrow::Cow, collections::HashSet};
mod annotated;

const PREFIX: &str = "framed-stock:";
const MAX_WORK: usize = 4_000_000;

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

pub(super) fn orient(p: Point, vertical: bool) -> Point {
    if vertical { Point::new(p.y, p.x) } else { p }
}

#[derive(Clone, Copy)]
struct Rail<'a> {
    id: &'a str,
    group: &'a str,
    stud: bool,
    pen: f64,
    vertical: bool,
    from: Point,
    to: Point,
}
impl<'a> Rail<'a> {
    fn new(id: &'a str, group: &'a str, stud: bool, pen: f64, a: Point, b: Point) -> Option<Self> {
        let vertical = (b.y - a.y).abs() > (b.x - a.x).abs();
        let [a, b] = [a, b].map(|q| orient(q, vertical));
        let (from, to) = if a.x <= b.x { (a, b) } else { (b, a) };
        let dy = (to.y - from.y).abs();
        if to.x - from.x < 3. * pen || dy > 0.5 * pen || dy > 0.004 * (to.x - from.x) {
            return None;
        }
        Some(Self {
            id,
            group,
            stud,
            pen,
            vertical,
            from,
            to,
        })
    }
    fn low(self) -> f64 {
        self.from.y.min(self.to.y)
    }
    fn high(self) -> f64 {
        self.from.y.max(self.to.y)
    }
    fn matches(self, q: Self) -> bool {
        self.group == q.group && self.stud == q.stud && (q.pen - self.pen).abs() < 0.01 * self.pen
    }
    fn end(self, left: bool) -> Point {
        if left { self.from } else { self.to }
    }
}

// A short line spanning both studs marks the jamb even if a wall face
// continues across the glazing. An alternative is a wall turn confirmed
// independently by both pens, at their actual, slightly offset corners.
fn termination<'a>(
    rails: &[Rail<'a>],
    outer: [Rail<'a>; 2],
    inner: [Rail<'a>; 2],
    tip: f64,
    t: f64,
    left: bool,
) -> Option<Vec<&'a str>> {
    let eps = 0.02 * t;
    let [lo, hi] = inner.map(|r| r.end(left));
    if (lo.x - tip).abs() < eps
        && (hi.x - tip).abs() < eps
        && let Some(cap) = rails.iter().find(|r| {
            r.vertical != inner[0].vertical
                && r.matches(inner[0])
                && (r.from.x - lo.y).abs() < eps
                && (r.to.x - hi.y).abs() < eps
                && (r.from.y - tip).abs() < eps
                && (r.to.y - tip).abs() < eps
        })
    {
        return Some(vec![cap.id]);
    }
    for i in 0..2 {
        let [a, b] = [outer[i], inner[i]].map(|r| r.end(left));
        if (a.x - tip).abs() > t * 0.24
            || (b.x - tip).abs() > t * 0.24
            || (b.x - a.x).abs() > t * 0.24
        {
            continue;
        }
        let branch = |r: Rail<'a>| {
            let p = r.end(left);
            rails
                .iter()
                .find(|q| {
                    r.vertical != q.vertical
                        && r.matches(**q)
                        && q.to.x - q.from.x >= t * 0.6
                        && [q.from, q.to]
                            .iter()
                            .any(|&v| orient(v, true).distance(p) <= eps)
                })
                .map(|q| q.id)
        };
        if let (Some(w), Some(s)) = (branch(outer[i]), branch(inner[i])) {
            return Some(vec![w, s]);
        }
    }
    None
}

type Row = (Wall, Vec<String>);
fn candidates(page: &PageScan, rails: &[Rail<'_>], work: &mut usize) -> Option<Vec<Row>> {
    let mut runs = vec![];
    for &a in rails.iter().filter(|r| !r.stud) {
        *work = work.checked_sub(rails.len())?;
        for &b in rails {
            let t = b.low() - a.high();
            let left = a.from.x.max(b.from.x);
            let right = a.to.x.min(b.to.x);
            if b.vertical != a.vertical
                || !a.matches(b)
                || !(4.0..15.).contains(&(t / a.pen))
                || right - left < 4. * t
                || a.high() - a.low() > t * 0.02
                || b.high() - b.low() > t * 0.02
            {
                continue;
            }
            *work = work.checked_sub(rails.len())?;
            let mut inset = [vec![], vec![]];
            for &r in rails {
                if !r.stud
                    || r.group != a.group
                    || r.vertical != a.vertical
                    || !(0.05..0.65).contains(&(r.pen / a.pen))
                    || r.to.x.min(right) - r.from.x.max(left) < 4. * t
                {
                    continue;
                }
                for (k, depth) in [r.low() - a.high(), b.low() - r.high()]
                    .into_iter()
                    .enumerate()
                {
                    if (0.06..0.27).contains(&(depth / t)) {
                        inset[k].push(r)
                    }
                }
            }
            *work = work.checked_sub(inset[0].len().saturating_mul(inset[1].len()))?;
            for &c in &inset[0] {
                for &d in &inset[1] {
                    let x = left.max(c.from.x).max(d.from.x);
                    let u = right.min(c.to.x).min(d.to.x);
                    if !c.matches(d)
                        || u - x < 4. * t
                        || !(0.59..0.86).contains(&((d.low() - c.high()) / t))
                    {
                        continue;
                    }
                    *work = work.checked_sub(rails.len() * 11)?;
                    let Some(mut proof) = termination(rails, [a, b], [c, d], x, t, true) else {
                        continue;
                    };
                    let Some(far) = termination(rails, [a, b], [c, d], u, t, false) else {
                        continue;
                    };
                    proof.extend(far);
                    let mut ids = vec![a.id, b.id, c.id, d.id];
                    ids.sort_unstable();
                    ids.dedup();
                    if ids.len() != 4 {
                        continue;
                    }
                    proof.retain(|v| !ids.contains(v));
                    proof.sort_unstable();
                    proof.dedup();
                    if proof.is_empty() {
                        continue;
                    }
                    let y = (a.high() + b.low()) * 0.5;
                    let wall = Wall {
                        id: format!("{PREFIX}{}:{}", page.page_number, runs.len() + 1),
                        page: page.page_number,
                        start: orient(Point::new(x, y), a.vertical),
                        end: orient(Point::new(u, y), a.vertical),
                        thickness: t,
                        curve: None,
                        body: BodyEvidence::ParallelFaces,
                        requires_review: true,
                        source_ids: ids.into_iter().map(str::to_owned).collect(),
                    };
                    runs.push((wall, proof.into_iter().map(str::to_owned).collect()));
                }
            }
        }
    }
    Some(runs)
}

// Protect explicit window and door linework independently of opening
// classification, including unhosted frames. A line normal to the run
// has zero projected length but still blocks an interior crossing.
pub(super) fn obstructs(w: &Wall, bounds: (Point, Point), arrow: bool) -> bool {
    let vertical = w.start.x == w.end.x;
    let [a, b, lo, hi] = [w.start, w.end, bounds.0, bounds.1].map(|p| orient(p, vertical));
    let eps = 1e-7;
    // A small leader tip can enter from outside a certified visible face.
    // A contrasting fill across the face already removes its pen receipt.
    // A tip inside the wall, across the centre or near a jamb still vetoes.
    let t = w.thickness;
    if arrow
        && hi.x - lo.x < 2. * t
        && lo.x > a.x + t * 0.25
        && hi.x < b.x - t * 0.25
        && ((lo.y < a.y - t * 0.5 && hi.y < a.y - t * 0.1)
            || (hi.y > a.y + t * 0.5 && lo.y > a.y + t * 0.1))
    {
        return false;
    }
    hi.x > a.x + eps
        && lo.x < b.x - eps
        && hi.y > a.y - w.thickness * 0.5 + eps
        && lo.y < a.y + w.thickness * 0.5 - eps
}
fn bounds(points: &[Point]) -> Option<(Point, Point)> {
    let mut a = *points.first()?;
    let mut b = a;
    for p in points {
        a.x = a.x.min(p.x);
        a.y = a.y.min(p.y);
        b.x = b.x.max(p.x);
        b.y = b.y.max(p.y);
    }
    Some((a, b))
}

// Keep xref and discipline names intact. The final token names the role,
// so a separate sheet, furnishing layer or detail cannot supply a stud.
pub(crate) fn role(layer: &str) -> Option<(&str, bool)> {
    let layer = layer.trim_end();
    let suffix = layer.rsplit(|ch: char| !ch.is_alphanumeric()).next()?;
    let prefix = layer.strip_suffix(suffix)?;
    let kind = crate::model::layer_kind(Some(layer));
    if prefix.split(|ch: char| !ch.is_alphanumeric()).any(|part| {
        [
            "furniture",
            "fixture",
            "finish",
            "details",
            "detail",
            "legend",
            "doors",
            "windows",
            "titleblock",
            "cabinet",
        ]
        .iter()
        .any(|name| part.eq_ignore_ascii_case(name))
    }) {
        return None;
    }
    if kind == LayerKind::Wall
        && ["wall", "walls"]
            .iter()
            .any(|name| suffix.eq_ignore_ascii_case(name))
    {
        Some((prefix, false))
    } else if matches!(kind, LayerKind::Wall | LayerKind::Unknown)
        && ["stud", "studs", "studwork"]
            .iter()
            .any(|name| suffix.eq_ignore_ascii_case(name))
    {
        Some((prefix, true))
    } else {
        None
    }
}

pub(super) type Guard<'a> = ((Point, Point), Option<&'a crate::model::Primitive>);

pub(super) fn guards<'a>(page: &'a PageScan, work: &mut usize) -> Option<Vec<Guard<'a>>> {
    let mut protected = vec![];
    for p in &page.primitives {
        let portal = matches!(p.layer_kind(), LayerKind::Window | LayerKind::Door);
        match &p.shape {
            Shape::Image { min, max } => {
                protected.push(((*min, *max), None));
                continue;
            }
            Shape::Polyline { points, filled, .. } if *filled || portal => {
                *work = work.checked_sub(points.len())?;
                if let Some(b) = bounds(points) {
                    let arrow = !portal
                        && *filled
                        && points.len() == 3
                        && p.layer.as_deref().is_some_and(|name| {
                            name.split(|ch: char| !ch.is_alphanumeric()).any(|s| {
                                s.eq_ignore_ascii_case("note") || s.eq_ignore_ascii_case("notes")
                            })
                        });
                    protected.push((b, arrow.then_some(p)))
                }
                continue;
            }
            Shape::Line { start, end } if portal => {
                protected.push((bounds(&[*start, *end])?, None));
                continue;
            }
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } if portal => {
                // Bound the actual swept quadrants, including the hinge.
                // The opposite part of a full circle can cover unrelated rooms.
                let mut vertices = vec![*center];
                let mut add = |angle: f64| {
                    vertices.push(*center + Point::new(angle.cos(), angle.sin()) * *radius)
                };
                add(*start_angle);
                add(*start_angle + *sweep);
                for i in 0..4 {
                    let angle = i as f64 * std::f64::consts::FRAC_PI_2;
                    if ((angle - *start_angle) * sweep.signum()).rem_euclid(std::f64::consts::TAU)
                        <= sweep.abs()
                    {
                        add(angle);
                    }
                }
                protected.push((bounds(&vertices)?, None));
                continue;
            }
            _ => {}
        }
    }
    Some(protected)
}
fn select(page: &PageScan) -> Option<Vec<Row>> {
    page.pdf_input.as_ref()?;
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut rails = vec![];
    let mut work = MAX_WORK;
    let protected = guards(page, &mut work)?;
    for p in &page.primitives {
        if matches!(p.layer_kind(), LayerKind::Window | LayerKind::Door) {
            continue;
        }
        let Some(layer) = p.layer.as_deref() else {
            continue;
        };
        let Some((group, stud)) = role(layer) else {
            continue;
        };
        if p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall
            || excluded.contains(&p.id)
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        let Some(pen) = p.stroke_width.filter(|q| q.is_finite() && *q > 0.) else {
            continue;
        };
        let mut add = |a, b| {
            if let Some(r) = Rail::new(&p.id, group, stud, pen, a, b) {
                rails.push(r)
            }
        };
        match &p.shape {
            Shape::Line { start, end } => add(*start, *end),
            Shape::Polyline {
                points,
                closed: false,
                filled: false,
            } if points.len() <= 64 => {
                for edge in points.windows(2) {
                    add(edge[0], edge[1])
                }
            }
            _ => {}
        }
        if rails.len() > 1536 {
            return None;
        }
    }
    let mut proposals = candidates(page, &rails, &mut work)?;
    let first_annotated = proposals.len();
    if protected.iter().any(|(_, tip)| tip.is_some()) {
        proposals.extend(annotated::partitions(
            page,
            &excluded,
            &protected,
            first_annotated,
        ));
    }
    if proposals.is_empty() {
        return None;
    }
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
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
    let mut result = vec![];
    for (i, row) in proposals.into_iter().enumerate() {
        let w = &row.0;
        let collides = |rect| overlaps(outlines[i], rect, 1e-8) || beside_ready_wall(w, rect);
        if protected.iter().any(|&(b, tip)| {
            if i < first_annotated {
                obstructs(w, b, tip.is_some())
            } else {
                // Only the independently verified leader tip may overlap.
                !tip.is_some_and(|p| row.1.contains(&p.id)) && obstructs(w, b, false)
            }
        }) || obstacles.iter().any(|o| collides(o.outline))
            || outlines
                .iter()
                .enumerate()
                .any(|(j, &b)| i != j && collides(b))
        {
            continue;
        }
        result.push(row);
    }
    Some(result)
}

fn derive(page: &PageScan) -> Vec<Row> {
    select(page).unwrap_or_default()
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let additions = derive(page);
    if additions.is_empty() {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing framed stock decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("misaligned framed stock decisions".into());
    }
    for (wall, sources) in additions {
        decisions.push(WallDecision {
            wall_id: wall.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedFramedStock,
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

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| !derive(p).is_empty(),
        append,
        "framed stock disagrees with source material",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Primitive;

    fn fixture(vertical: bool) -> PageScan {
        let (mut page, _) = super::super::painted_junctions::tests::fixture(0., 1., false);
        page.walls.clear();
        page.rooms.clear();
        page.placement_decisions = Some(vec![]);
        let p = |x, y| orient(Point::new(x, y), vertical);
        // The faces are continuous across an unclassified window. The studs
        // terminate either side, and a separate return closes the far end.
        page.primitives = [
            ("A-Wall", 0., 0., 220., 0.),
            ("A-Wall", 0., 10., 220., 10.),
            ("A-Stud", 0., 1.5, 80., 1.5),
            ("A-Stud", 0., 8.5, 80., 8.5),
            ("A-Stud", 0., 1.5, 0., 8.5),
            ("A-Stud", 80., 1.5, 80., 8.5),
            ("A-Stud", 125., 1.5, 220., 1.5),
            ("A-Stud", 125., 8.5, 220., 8.5),
            ("A-Stud", 125., 1.5, 125., 8.5),
            ("A-Wall", 220., 0., 220., -30.),
            ("A-Stud", 220., 1.5, 220., -25.),
            ("A-Window", 80., 5., 125., 5.),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (kind, x, y, u, v))| Primitive {
            id: format!("pdf:p1:path:{}:subpath:1", i + 1),
            layer: Some(format!("drawing|{kind}")),
            layer_category_override: None,
            stroke_width: Some(if kind == "A-Wall" { 1. } else { 0.25 }),
            shape: Shape::Line {
                start: p(x, y),
                end: p(u, v),
            },
        })
        .collect();
        page.pdf_input=Some(serde_json::from_value(serde_json::json!({
            "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),"sourceImageIds":[],
            "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
        })).unwrap());
        page
    }

    #[test]
    fn capped_and_turned_studs_preserve_open_window_and_replay() {
        for v in [true, false] {
            let mut page = fixture(v);
            append(&mut page).unwrap();
            assert_eq!(page.walls.len(), 2);
            assert_eq!(orient(page.walls[0].end, v), Point::new(80., 5.));
            assert_eq!(orient(page.walls[1].start, v), Point::new(125., 5.));
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_ok());
            assert!(rewind(&mut Cow::Borrowed(&page), false).is_err());
            page.walls[1].thickness += 0.01;
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
        }
    }
    #[test]
    fn require_visible_pens_unobstructed_apertures_and_same_group() {
        for i in [0, 1, 2, 3, 4, 5, 9, 10] {
            let mut page = fixture(false);
            page.primitives[i].stroke_width = None;
            assert!(derive(&page).len() < 2);
        }
        let mut page = fixture(false);
        page.primitives[2].layer = Some("details|A-Stud".to_owned());
        assert_eq!(derive(&page).len(), 1);
        let mut page = fixture(false);
        let mut window = page.primitives[11].clone();
        window.id = "pdf:p1:path:13:subpath:1".into();
        window.stroke_width = None;
        window.shape = Shape::Line {
            start: Point::new(45., 0.),
            end: Point::new(45., 10.),
        };
        page.primitives.push(window);
        assert_eq!(derive(&page).len(), 1);
        let mut door = crate::openings::physical_jambs::tests::fixture().2;
        door.start = Point::new(145., 5.);
        door.end = Point::new(175., 5.);
        page.openings.push(door);
        assert!(derive(&page).is_empty());
    }
    #[test]
    fn role_tokens_allow_new_projects_but_reject_duplicates_and_glazing() {
        let mut page = fixture(false);
        for p in &mut page.primitives {
            let name = p
                .layer
                .as_deref()
                .unwrap()
                .replace("drawing|A-", "Terminal B|Structure_")
                .replace("Stud", "STUDS")
                .replace("Wall", "walls");
            p.layer = Some(name);
        }
        assert_eq!(derive(&page).len(), 2);
        let mut second = page.primitives[2].clone();
        second.id = "pdf:p1:path:13:subpath:1".into();
        page.primitives.push(second);
        let selected = derive(&page);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].0.start, Point::new(125., 5.));
        let mut frame = page.primitives[11].clone();
        frame.id = "pdf:p1:path:14:subpath:1".into();
        frame.shape = Shape::Polyline {
            points: vec![
                Point::new(135., 1.5),
                Point::new(195., 1.5),
                Point::new(195., 8.5),
                Point::new(135., 8.5),
            ],
            closed: true,
            filled: false,
        };
        page.primitives.push(frame);
        assert!(derive(&page).is_empty());
        assert!(role("Project|Furniture-Walls").is_none());
        assert!(role("Project|CABINET-STUDS").is_none());
    }

    #[test]
    fn callout_crossing_visible_outer_pen_cannot_excuse_inside_fill_or_jamb_mask() {
        let p = Point::new;
        let wall = derive(&fixture(false)).remove(0).0;
        let bx = (p(4., -5.), p(19., 3.));
        assert!(!obstructs(&wall, bx, true));
        assert!(obstructs(&wall, bx, false));
        assert!(obstructs(&wall, (p(4., 1.), p(19., 3.)), true));
        assert!(obstructs(&wall, (p(4., -5.), p(19., 6.)), true));
        assert!(obstructs(&wall, (p(69., -5.), p(81., 2.)), true));
    }

    fn annotated_partition(vertical: bool) -> PageScan {
        use crate::finish_visibility::{FinishVisibility, VisibilityStatus};
        let mut page = fixture(vertical);
        let at = |x, y| orient(Point::new(x, y), vertical);
        let mut inventory = FinishVisibility::unavailable();
        inventory.status = VisibilityStatus::Available;
        page.finish_visibility = Some(inventory);
        page.primitives.clear();
        let mut primitive = |layer: &str, shape, stroke_width| {
            let id = format!("pdf:p1:path:{}:subpath:1", page.primitives.len() + 1);
            page.primitives.push(Primitive {
                id,
                layer: Some(layer.to_owned()),
                shape,
                stroke_width,
                layer_category_override: None,
            });
        };
        for (i, y) in [0., 10., 1., 9.].into_iter().enumerate() {
            let role = if i < 2 { "Arch-Wall" } else { "Arch-Stud" };
            let x = if i < 2 { 0. } else { -1. };
            let l = at(x, y);
            let r = at(120. - x, y);
            let u = if i % 2 == 0 { -35. } else { 45. };
            primitive(role, Shape::Line { start: l, end: r }, None);
            primitive(
                role,
                Shape::Line {
                    start: l,
                    end: at(x, u),
                },
                (i == 0).then_some(1.),
            );
            primitive(
                role,
                Shape::Line {
                    start: r,
                    end: at(120. - x, u),
                },
                (i == 3).then_some(0.2),
            );
        }
        primitive(
            "Floor Notes",
            Shape::Polyline {
                points: vec![at(60., 3.), at(48., 5.), at(60., 7.)],
                closed: true,
                filled: true,
            },
            None,
        );
        primitive(
            "Floor Notes",
            Shape::Polyline {
                points: vec![at(60., 5.), at(130., -1.)],
                closed: false,
                filled: false,
            },
            Some(0.7),
        );
        for (n, x) in [0., -1.].into_iter().enumerate() {
            let id = format!("page:1:wall:{}", n + 1);
            page.walls.push(Wall {
                id: id.clone(),
                page: 1,
                start: at(x, 5.),
                end: at(120. - x, 5.),
                thickness: 10. + 2. * x,
                curve: None,
                body: BodyEvidence::ParallelFaces,
                requires_review: true,
                source_ids: vec![
                    page.primitives[6 * n].id.clone(),
                    page.primitives[6 * n + 3].id.clone(),
                ],
            });
            page.placement_decisions
                .as_mut()
                .unwrap()
                .push(WallDecision {
                    wall_id: id,
                    status: WallStatus::Review,
                    reason: WallReason::OverlappingWallAxes,
                    component_id: "partition".into(),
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
    fn annotated_partition_must_have_all_returns_and_a_visible_leader() {
        for v in [true, false] {
            let mut page = annotated_partition(v);
            append(&mut page).unwrap();
            assert_eq!(page.walls.len(), 3);
            assert_eq!(page.walls[2].start, page.walls[0].start);
            assert_eq!(page.walls[2].end, page.walls[0].end);
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_ok());
            for i in 0..14 {
                let mut p = annotated_partition(v);
                p.primitives.remove(i);
                assert!(derive(&p).is_empty(), "missing source {i}");
            }
            for i in [1, 11, 13] {
                let mut p = annotated_partition(v);
                p.primitives[i].stroke_width = None;
                assert!(derive(&p).is_empty(), "missing visible pen {i}");
            }
        }
    }

    #[test]
    fn annotated_partition_rejects_masks_and_unhosted_frame_strokes() {
        for layer in ["A-Window", "A-Door", "Mask", "Floor Notes"] {
            let mut page = annotated_partition(false);
            let mut block = page.primitives[12].clone();
            block.id = "pdf:p1:path:15:subpath:1".into();
            block.layer = Some(layer.into());
            if layer.starts_with("A-") {
                block.shape = Shape::Line {
                    start: Point::new(45., 0.),
                    end: Point::new(45., 10.),
                };
            }
            page.primitives.push(block);
            assert!(derive(&page).is_empty(), "{layer}");
        }
    }
}
