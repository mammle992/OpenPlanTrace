//! Layerless wall runs supported by measured stock and independently verified visible ink.
use super::{
    WallDecision, WallReason, WallStatus,
    dark_stock::envelope,
    effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::model::{BodyEvidence, PageScan, Point, Shape, Wall};
use std::{borrow::Cow, collections::HashSet};

const PREFIX: &str = "visible-stock:";

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

const BUDGET: usize = 2_000_000;

// Express a mark in the proposed wall's direction. This also lets us check
// both endpoints after a rotation or reflection without rounding a station.
fn local(p: Point, vertical: bool) -> Point {
    if vertical { Point::new(p.y, p.x) } else { p }
}

#[derive(Clone, Copy)]
struct Mark<'a> {
    id: &'a str,
    lo: Point,
    hi: Point,
}
impl<'a> Mark<'a> {
    fn orient(self, vertical: bool) -> Self {
        Self {
            lo: local(self.lo, vertical),
            hi: local(self.hi, vertical),
            ..self
        }
    }
}
struct Run<'a> {
    id: &'a str,
    start: Point,
    end: Point,
    width: f64,
    vertical: bool,
    jamb: Option<[&'a str; 3]>,
}

impl Run<'_> {
    fn rect(&self) -> [Point; 4] {
        corners(self.start, self.end, self.width)
    }
    fn length(&self) -> f64 {
        self.start.distance(self.end)
    }
    fn same_width(&self, other: &Self) -> bool {
        (self.width - other.width).abs() <= self.width.min(other.width) * 0.003
    }
    // The end of a branch must land on the actual side face, across
    // the full branch width. A nearby extension of the axis is insufficient.
    fn rests_on(&self, other: &Self) -> bool {
        if self.vertical == other.vertical {
            return false;
        }
        let [a, b, c, d] =
            [self.start, self.end, other.start, other.end].map(|p| local(p, self.vertical));
        let eps = 0.002 * self.width.min(other.width);
        c.y <= a.y - self.width * 0.5 + eps
            && d.y >= a.y + self.width * 0.5 - eps
            && ((a.x - c.x - other.width * 0.5).abs() <= eps
                || (b.x - c.x + other.width * 0.5).abs() <= eps)
    }
}

// Two opposed hollow caps on a wall of matching thickness, with a
// perpendicular outlined door leaf seated on exactly one of the jambs.
// These symbols are corroboration only. No opening or wall is extended.
fn jamb<'a>(run: &Run<'_>, marks: &[Mark<'a>], work: &mut usize) -> Option<Option<[&'a str; 3]>> {
    let [a, b] = [run.start, run.end].map(|p| local(p, run.vertical));
    let t = run.width;
    *work = work.checked_sub(marks.len())?;
    let caps: Vec<_> = marks
        .iter()
        .map(|m| m.orient(run.vertical))
        .filter(|m| {
            let d = m.hi - m.lo;
            (0.23 * t..0.6 * t).contains(&d.x)
                && (d.y - t).abs() <= 0.1 * t
                && ((m.lo.y + m.hi.y) * 0.5 - a.y).abs() <= 0.06 * t
        })
        .collect();
    let mut result = None;
    for c in &caps {
        let left = (c.lo.x - b.x).abs() <= 0.06 * t;
        if !left && (c.hi.x - a.x).abs() > 0.06 * t {
            continue;
        }
        *work = work.checked_sub(caps.len())?;
        for opposite in &caps {
            let (p, q) = if left { (c, opposite) } else { (opposite, c) };
            let span = q.lo.x - p.hi.x;
            if !(5. * t..12. * t).contains(&span)
                || ((p.hi - p.lo) - (q.hi - q.lo)).norm() > 0.07 * t
                || (p.lo.y - q.lo.y).abs() > 0.06 * t
            {
                continue;
            }
            *work = work.checked_sub(marks.len())?;
            for leaf in marks.iter().map(|m| m.orient(run.vertical)) {
                let d = leaf.hi - leaf.lo;
                if !(0.2 * t..0.6 * t).contains(&d.x)
                    || (d.y - span).abs() > span * 0.055
                    || ((leaf.lo.x - p.hi.x).abs() > 0.05 * t
                        && (leaf.hi.x - q.lo.x).abs() > 0.05 * t)
                    || ((leaf.hi.y - p.lo.y).abs() > 0.06 * t
                        && (leaf.lo.y - p.hi.y).abs() > 0.06 * t)
                {
                    continue;
                }
                if result.replace([p.id, q.id, leaf.id]).is_some() {
                    return Some(None);
                }
            }
        }
    }
    Some(result)
}

fn derive(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    let Some(proof) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    if proof.status != crate::finish_visibility::VisibilityStatus::Available
        || page.pdf_input.is_none()
        || proof.dark_stock_ids.len() + proof.dark_stock_remainders.len() < 3
    {
        return vec![];
    }
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut marks = vec![];
    let mut runs = vec![];
    let mut images = vec![];
    for p in &page.primitives {
        if let Shape::Image { min, max } = p.shape {
            images.push([min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)]);
        }
        if p.layer.is_some() || p.layer_category_override.is_some() || excluded.contains(&p.id) {
            continue;
        }
        let Shape::Polyline {
            points,
            closed: true,
            filled,
        } = &p.shape
        else {
            continue;
        };
        let Some([lo, _, hi, _]) = envelope(points) else {
            continue;
        };
        if !filled {
            marks.push(Mark { id: &p.id, lo, hi });
            continue;
        }
        let delta = hi - lo;
        let vertical = delta.y > delta.x;
        let [a, b] = [lo, hi].map(|point| local(point, vertical));
        let width = b.y - a.y;
        let axis = (a.y + b.y) * 0.5;
        let (mut from, mut to) = (a.x, b.x);
        if proof.dark_stock_ids.binary_search(&p.id).is_err() {
            let Ok(i) = proof
                .dark_stock_remainders
                .binary_search_by(|v| v.source_id.cmp(&p.id))
            else {
                continue;
            };
            let piece = &proof.dark_stock_remainders[i];
            let [u, v] = [piece.start, piece.end].map(|point| local(point, vertical));
            if piece.width != width
                || u.y != axis
                || v.y != axis
                || u.x < from
                || v.x > to
                || (u.x - from).max(to - v.x) > width
            {
                continue;
            }
            (from, to) = (u.x, v.x);
        }
        if to - from < 5. * width {
            continue;
        }
        runs.push(Run {
            id: &p.id,
            start: local(Point::new(from, axis), vertical),
            end: local(Point::new(to, axis), vertical),
            width,
            vertical,
            jamb: None,
        });
    }
    if runs.len() < 3
        || marks.len() < 6
        || runs
            .len()
            .saturating_mul(runs.len() + marks.len() + images.len())
            > BUDGET
    {
        return vec![];
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let obstacles = occupied(page, &ready);
    if runs.len().saturating_mul(obstacles.len()) > BUDGET {
        return vec![];
    }
    runs.retain(|r| {
        !images.iter().any(|&rect| overlaps(r.rect(), rect, 0.))
            && !obstacles
                .iter()
                .any(|o| overlaps(r.rect(), o.outline, 1e-8))
    });
    let mut work = BUDGET;
    for r in &mut runs {
        let Some(j) = jamb(r, &marks, &mut work) else {
            return vec![];
        };
        r.jamb = j;
    }
    let mut selected = Vec::new();
    // A repeated partition gauge with independently drawn doors on both axes
    // suppresses casework, stairs, symbols and disconnected brochure graphics.
    let mut supported = vec![None; runs.len()];
    for (i, r) in runs.iter().enumerate() {
        let Some(j) = r.jamb else { continue };
        let Some(peer) = runs.iter().find(|q| {
            q.vertical != r.vertical && r.same_width(q) && q.jamb.is_some_and(|m| m[2] != j[2])
        }) else {
            continue;
        };
        let Some(neighbour) = runs.iter().find(|q| {
            r.rests_on(q) || q.rests_on(r) || (q.id != r.id && q.jamb == r.jamb && r.same_width(q))
        }) else {
            continue;
        };
        supported[i] = Some(vec![j[0], j[1], j[2], peer.id, neighbour.id]);
    }
    for (i, r) in runs.iter().enumerate() {
        let mut witnesses = if let Some(own) = &supported[i] {
            own.clone()
        } else {
            // A wide uninterrupted wall can own the end of a proven jamb
            // partition, but only with a second long wall of the same gauge.
            if r.length() < 12. * r.width {
                continue;
            }
            let Some((q, Some(ids))) = runs.iter().zip(&supported).find(|(q, v)| {
                v.is_some() && q.rests_on(r) && (1.8..5.).contains(&(r.width / q.width))
            }) else {
                continue;
            };
            // A shorter opposite witness may itself be trimmed at a corner.
            // It only corroborates the gauge and is not placed by this proof.
            let Some(other) = runs.iter().find(|v| {
                r.same_width(v)
                    && v.length() >= 10. * v.width
                    && r.vertical == v.vertical
                    && (local(r.start, r.vertical).y - local(v.start, r.vertical).y).abs()
                        > 4. * r.width
            }) else {
                continue;
            };
            let mut ids = ids.clone();
            ids.extend([q.id, other.id]);
            ids
        };
        let wall = Wall {
            id: format!("{PREFIX}{}", r.id),
            page: page.page_number,
            start: r.start,
            end: r.end,
            thickness: r.width,
            curve: None,
            body: BodyEvidence::FilledBody,
            requires_review: true,
            source_ids: vec![r.id.to_owned()],
        };
        if obstacles
            .iter()
            .any(|o| beside_ready_wall(&wall, o.outline))
            || runs.iter().any(|q| {
                r.id != q.id
                    && (overlaps(r.rect(), q.rect(), 1e-8) || beside_ready_wall(&wall, q.rect()))
            })
        {
            continue;
        }
        witnesses.retain(|&id| id != r.id);
        witnesses.sort_unstable();
        witnesses.dedup();
        selected.push((wall, witnesses.into_iter().map(str::to_owned).collect()));
    }
    selected
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let additions = derive(page);
    if additions.is_empty() {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing visible stock decisions")?;
    if decisions.len() != page.walls.len() {
        return Err("misaligned visible stock decisions".into());
    }
    for (wall, sources) in additions {
        decisions.push(WallDecision {
            wall_id: wall.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedVisibleStock,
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
        "visible stock disagrees with source material",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{finish_visibility::PaintHistory, model::Primitive};

    fn example(swap_axes: bool) -> PageScan {
        let (mut page, _) = super::super::painted_junctions::tests::fixture(0., 1., false);
        page.walls.clear();
        page.rooms.clear();
        page.placement_decisions = Some(Vec::new());
        let mut history = PaintHistory::default();
        let pt = |x, y| local(Point::new(x, y), swap_axes);
        page.primitives = [
            (8., 20., 20., 270., true),    // broad exterior
            (190., 20., 202., 270., true), // repeated gauge, no junction
            (62., 82., 66., 184., true),   // butt against the later partition
            (20., 80., 90., 84., true),
            (90., 80., 91.5, 84., false),
            (124., 80., 125.5, 84., false),
            (91.5, 46., 92.75, 80., false),
            (62., 184., 66., 185.5, false),
            (62., 218., 66., 219.5, false),
            (28., 185.5, 62., 186.75, false),
            (30., 25., 140., 29., true), // unrelated graphic
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y, u, v, filled))| {
            let id = format!("pdf:p1:path:{}:subpath:1", i + 1);
            let pts = vec![pt(x, y), pt(u, y), pt(u, v), pt(x, v)];
            if filled {
                let order = 2 * (i + 1) as u64;
                let body = envelope(&pts).unwrap();
                history.record_bounds(order, body[0], body[2]);
                history.record_layerless_dark(&id, order, body);
            }
            Primitive {
                id,
                layer: None,
                layer_category_override: None,
                stroke_width: None,
                shape: Shape::Polyline {
                    points: pts,
                    closed: true,
                    filled,
                },
            }
        })
        .collect();
        page.pdf_input=Some(serde_json::from_value(serde_json::json!({
            "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),"sourceImageIds":[],
            "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
        })).unwrap());
        page.finish_visibility = Some(history.certify_with_optional(1, vec![], vec![]));
        page
    }

    #[test]
    fn layerless_jamb_runs_share_stock_without_overlapping_or_closing_the_gap() {
        for swap in [false, true] {
            let mut page = example(swap);
            append(&mut page).unwrap();
            let ids: Vec<_> = page
                .walls
                .iter()
                .map(|w| w.source_ids[0].as_str())
                .collect();
            assert_eq!(ids, [0, 2, 3].map(|i| page.primitives[i].id.as_str()));
            assert_eq!(local(page.walls[1].start, swap), Point::new(64., 84.));
            assert_eq!(local(page.walls[1].end, swap), Point::new(64., 184.));
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_ok());
            assert!(rewind(&mut Cow::Borrowed(&page), false).is_err());
            page.walls[1].end.x += 0.25;
            assert!(rewind(&mut Cow::Borrowed(&page), true).is_err());
        }
    }

    #[test]
    fn stroke_pairs_alone_do_not_prove_visible_material() {
        let mut p = example(false);
        p.finish_visibility = None;
        assert!(derive(&p).is_empty());
        let mut p = example(false);
        p.primitives[3].layer = Some("FURNITURE".into());
        assert!(derive(&p).is_empty());
        let mut p = example(false);
        p.primitives.remove(6);
        assert!(derive(&p).is_empty());
        let mut p = example(false);
        let mut mask = p.primitives[0].clone();
        mask.shape = Shape::Image {
            min: Point::new(1., 1.),
            max: Point::new(210., 280.),
        };
        mask.id = "image".into();
        p.primitives.push(mask);
        assert!(derive(&p).is_empty());
    }

    #[test]
    fn existing_aperture_and_trim_tampering_veto_new_material() {
        let mut p = example(false);
        let mut door = crate::openings::physical_jambs::tests::fixture().2;
        door.start = Point::new(64., 105.);
        door.end = Point::new(64., 135.);
        p.openings.push(door);
        assert!(derive(&p).is_empty());
        let mut p = example(false);
        p.finish_visibility.as_mut().unwrap().dark_stock_remainders[0]
            .start
            .x += 0.5;
        assert!(derive(&p).is_empty());
    }
}
