//! Closed dark fills on wall layers. Require a family of repeated gauges
//! with transverse runs. Short piers must also have a collinear continuation.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_cores::{exterior_layer, interior::interior_layer},
    exterior_piers::{beside_ready_wall, overlaps},
    masked_junction_stock::occupied,
};
use crate::model::{BodyEvidence, LayerKind, PageScan, Point, Shape, Wall};
use std::{borrow::Cow, collections::HashSet};

mod sections;
pub(crate) use sections::shoulder_contact;

const PREFIX: &str = "dark-stock:";
pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

pub(crate) fn structural_layer(name: &str) -> bool {
    let lower = name.to_lowercase();
    let mut structural = false;
    for token in lower.split(|c: char| !c.is_alphanumeric() && c != '/') {
        match token {
            "furniture"
            | "fixture"
            | "window"
            | "door"
            | "doors"
            | "windows"
            | "finish"
            | "меблі"
            | "сантехніка"
            | "вентиляція"
            | "двері"
            | "вікна" => return false,
            "з/с" | "стіни" | "стіна" | "стена" | "стены" | "перегородки" | "перегородка" => {
                structural = true
            }
            _ => {}
        }
    }
    structural || exterior_layer(name) || interior_layer(name)
}

/// Subdivided edges and tiny plotting skew are common. Keep the common
/// inscribed body, rejecting re-entrant corners, returns and retraced sides.
pub(crate) fn envelope(points: &[Point]) -> Option<[Point; 4]> {
    if !(4..=14).contains(&points.len()) || points.iter().any(|p| !p.finite()) {
        return None;
    }
    let mut l = f64::INFINITY;
    let mut r = f64::NEG_INFINITY;
    let mut t = l;
    let mut b = r;
    for p in points {
        l = l.min(p.x);
        r = r.max(p.x);
        t = t.min(p.y);
        b = b.max(p.y);
    }
    let gauge = (r - l).min(b - t);
    if gauge < 1e-5 || (r - l).max(b - t) > 200. * gauge {
        return None;
    }
    let tol = gauge * 0.001;
    let (mut left, mut right, mut top, mut bottom) = (l, r, t, b);
    let mut sides = 0u8;
    let mut turn = 0i8;
    let mut perimeter = 0.;
    for (&a, &z) in points.iter().zip(points.iter().cycle().skip(1)) {
        if a == z {
            continue;
        }
        let (side, delta) = if a.y.max(z.y) <= t + tol {
            top = top.max(a.y.max(z.y));
            (1, z.x - a.x)
        } else if a.x.min(z.x) >= r - tol {
            right = right.min(a.x.min(z.x));
            (2, z.y - a.y)
        } else if a.y.min(z.y) >= b - tol {
            bottom = bottom.min(a.y.min(z.y));
            (4, a.x - z.x)
        } else if a.x.max(z.x) <= l + tol {
            left = left.max(a.x.max(z.x));
            (8, a.y - z.y)
        } else {
            return None;
        };
        if delta == 0. || turn != 0 && turn != delta.signum() as i8 {
            return None;
        }
        turn = delta.signum() as i8;
        sides |= side;
        perimeter += delta.abs();
    }
    if sides != 15 || (perimeter - 2. * (r - l + b - t)).abs() > tol * 8. {
        return None;
    }
    Some([
        Point::new(left, top),
        Point::new(right, top),
        Point::new(right, bottom),
        Point::new(left, bottom),
    ])
}

/// The two halves of a mitre are independently checked against later paint.
/// Closing the triangle repeats its first point without expanding its area.
pub(crate) fn visible_shape(points: &[Point]) -> Option<[Point; 4]> {
    envelope(points).or_else(|| {
        let (a, b, c) = triangle(points)?;
        Some([a, b, c, a])
    })
}

/// Return the right-angle vertex followed by the common diagonal ordered by x.
fn triangle(points: &[Point]) -> Option<(Point, Point, Point)> {
    let points = if points.len() == 4 && points.first() == points.last() {
        &points[..3]
    } else {
        points
    };
    if points.len() != 3 || points.iter().any(|p| !p.finite()) {
        return None;
    }
    for i in 0..3 {
        let [a, b, c] = [points[i], points[(i + 1) % 3], points[(i + 2) % 3]];
        if ((a.x == b.x && a.y == c.y) || (a.x == c.x && a.y == b.y))
            && a.distance(b) > 1e-5
            && (a.distance(b) - a.distance(c)).abs() < 1e-7
        {
            return Some(if b.x < c.x { (a, b, c) } else { (a, c, b) });
        }
    }
    None
}

struct Tip<'a> {
    layer: &'a str,
    id: &'a str,
    vertex: Point,
    diagonal: [Point; 2],
}
struct Mitre<'a> {
    layer: &'a str,
    source: [&'a str; 2],
    lo: Point,
    hi: Point,
}
fn pairs<'a>(tips: &[Tip<'a>]) -> Vec<Mitre<'a>> {
    let mut out = vec![];
    for a in tips {
        let mut same = tips
            .iter()
            .filter(|b| a.id != b.id && a.layer == b.layer && a.diagonal == b.diagonal);
        let Some(b) = same.next() else { continue };
        if a.id >= b.id || a.vertex == b.vertex || same.next().is_some() {
            continue;
        }
        let [u, v] = a.diagonal;
        out.push(Mitre {
            layer: a.layer,
            source: [a.id, b.id],
            lo: Point::new(u.x, u.y.min(v.y)),
            hi: Point::new(v.x, u.y.max(v.y)),
        });
    }
    out
}

struct Core<'a> {
    id: &'a str,
    layer: &'a str,
    rect: [Point; 4],
    vertical: bool,
    gauge: f64,
    length: f64,
}
impl Core<'_> {
    fn same(&self, other: &Self) -> bool {
        self.layer == other.layer && (self.gauge - other.gauge).abs() < self.gauge * 0.001
    }
    fn ends(&self, vertical: bool) -> (Point, Point) {
        let [a, b, c, d] = self.rect;
        if vertical {
            ((a + b) * 0.5, (c + d) * 0.5)
        } else {
            ((a + d) * 0.5, (b + c) * 0.5)
        }
    }
    fn square(&self) -> bool {
        self.length < self.gauge * 1.001
    }
    fn supported(&self, all: &[Self]) -> Option<(bool, Vec<String>)> {
        let mut witness = [vec![], vec![]];
        let mut linked = false;
        let mut paired = [false; 2];
        let mut corner = false;
        let mut contact = false;
        for q in all {
            // A floating dark rectangle with a common gauge can be a table,
            // a key or part of the legend even on a wall layer. Demand a
            // transverse neighbour or a continued course across an aperture.
            if self.vertical != q.vertical {
                let dx = self.rect[2].x.min(q.rect[2].x) - self.rect[0].x.max(q.rect[0].x);
                let dy = self.rect[2].y.min(q.rect[2].y) - self.rect[0].y.max(q.rect[0].y);
                contact |= dx.min(dy).abs() < 1e-7
                    && (self.layer == q.layer || dx.max(dy) >= 0.95 * self.gauge.min(q.gauge));
            }
            if !self.same(q) {
                continue;
            }
            if q.length >= 3. * self.gauge {
                let w = &mut witness[usize::from(q.vertical)];
                if w.len() < 2 {
                    w.push(q.id.to_string())
                }
            }
            if q.id == self.id {
                continue;
            }
            let d = (q.rect[0] + q.rect[2] - self.rect[0] - self.rect[2]) * (0.5 / self.gauge);
            if self.square() && q.square() {
                paired[0] |= d.y.abs() < 0.001 && (2.5..=8.).contains(&d.x.abs());
                paired[1] |= d.x.abs() < 0.001 && (2.5..=8.).contains(&d.y.abs());
                corner |= (d.x.abs() - 1.).abs() < 0.001 && (d.y.abs() - 1.).abs() < 0.001;
            }
            if q.vertical == self.vertical {
                let (along, across) = if self.vertical {
                    (d.y, d.x)
                } else {
                    (d.x, d.y)
                };
                let gap = along.abs() - 0.5 * (self.length + q.length) / self.gauge;
                if across.abs() < 0.001 && (0.25..=14.).contains(&gap) {
                    linked = true
                }
            }
        }
        if witness.iter().any(|v| v.len() < 2) {
            return None;
        }
        if self.square() {
            if !corner || paired[0] == paired[1] {
                return None;
            }
        } else if !linked && (self.length < 3. * self.gauge || !contact) {
            return None;
        }
        let mut ids: Vec<_> = witness.into_iter().flatten().collect();
        ids.retain(|id| id != self.id);
        Some((
            if self.square() {
                paired[1]
            } else {
                self.vertical
            },
            ids,
        ))
    }
}

fn derive(page: &PageScan, consolidate: bool) -> Vec<(Wall, Vec<String>)> {
    let Some(v) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    if v.dark_stock_ids.is_empty()
        || v.dark_stock_ids
            .len()
            .saturating_add(v.dark_stock_remainders.len())
            > 4096
        || (!consolidate && v.dark_stock_ids.len() > 1536)
        || page.pdf_input.is_none()
    {
        return vec![];
    }
    let selected: HashSet<_> = v.dark_stock_ids.iter().map(String::as_str).collect();
    let trimmed: std::collections::HashMap<_, _> = v
        .dark_stock_remainders
        .iter()
        .filter(|_| consolidate)
        .map(|r| (r.source_id.as_str(), r))
        .collect();
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut cores = vec![];
    let mut centers = vec![];
    let mut tips = vec![];
    for p in &page.primitives {
        let trim = trimmed.get(p.id.as_str());
        if (!selected.contains(p.id.as_str()) && trim.is_none())
            || excluded.contains(&p.id)
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
        {
            continue;
        }
        let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
        else {
            continue;
        };
        let Some(layer) = p.layer.as_deref().filter(|name| structural_layer(name)) else {
            continue;
        };
        // A partially painted fill can only bind the common inner section.
        // It cannot be a new independent wall, corner or gauge witness.
        if let Some(trim) = trim {
            if let Some(rect) = envelope(points) {
                centers.push((p.id.as_str(), layer, rect, *trim));
            }
            continue;
        }
        let Some(rect) = envelope(points) else {
            if let Some((vertex, b, c)) = triangle(points) {
                tips.push(Tip {
                    layer,
                    id: &p.id,
                    vertex,
                    diagonal: [b, c],
                });
            }
            continue;
        };
        let d = rect[2] - rect[0];
        cores.push(Core {
            id: &p.id,
            layer,
            rect,
            vertical: d.y > d.x,
            gauge: d.x.min(d.y),
            length: d.x.max(d.y),
        });
    }
    if cores.len() < 4 || cores.len() + tips.len() > 1536 {
        return vec![];
    }
    let joints = pairs(&tips);
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let obstacles = occupied(page, &ready);
    if obstacles.len().saturating_mul(cores.len()) > 2_000_000 {
        return vec![];
    }
    let mut out = vec![];
    // An outer insulation or facing can repeat at every opening. Only the
    // widest independently supported gauge on a layer owns its wall body.
    let mut gauges = std::collections::HashMap::new();
    let supported: Vec<_> = cores
        .iter()
        .filter_map(|c| Some((c, c.supported(&cores)?)))
        .collect();
    for (c, _) in &supported {
        if c.length >= c.gauge * 3. {
            let g = gauges.entry(c.layer).or_insert(0_f64);
            *g = g.max(c.gauge);
        }
    }
    for (c, (mut vertical, witness)) in supported {
        if gauges.get(c.layer).is_none_or(|g| *g > c.gauge * 1.001) {
            continue;
        }
        // Square jamb blocks do not identify their axis on their own. A
        // recessed return has two mitres on its opposite cap faces.
        let mut return_block = false;
        if c.square() {
            let mut faces = [false; 2];
            let mut sides = [false; 2];
            for j in &joints {
                if j.layer == c.layer && j.lo.x == c.rect[0].x && j.hi.x == c.rect[2].x {
                    faces[0] |= j.hi.y == c.rect[0].y;
                    faces[1] |= j.lo.y == c.rect[2].y;
                }
                if j.layer == c.layer && j.lo.y == c.rect[0].y && j.hi.y == c.rect[2].y {
                    sides[0] |= j.hi.x == c.rect[0].x;
                    sides[1] |= j.lo.x == c.rect[2].x;
                }
            }
            if faces == [true, true] || sides == [true, true] {
                if faces == sides {
                    continue;
                }
                vertical = faces == [true, true];
                return_block = true;
            }
        }
        let (start, end) = c.ends(vertical);
        let mut wall = Wall {
            id: format!("{PREFIX}{}", c.id),
            page: page.page_number,
            start,
            end,
            thickness: c.gauge,
            curve: None,
            body: BodyEvidence::FilledBody,
            requires_review: true,
            source_ids: vec![c.id.to_string()],
        };
        if obstacles
            .iter()
            .any(|o| overlaps(c.rect, o.outline, 1e-8) || beside_ready_wall(&wall, o.outline))
            || cores
                .iter()
                .any(|other| other.id != c.id && overlaps(c.rect, other.rect, 1e-8))
        {
            continue;
        }
        // A single wall owns the entire turned corner. Demand both exact
        // triangular halves and the full face of a transverse wall. Never
        // extrapolate either axis from the mere proximity of its neighbour.
        if !return_block {
            let local = |p: Point| if vertical { Point::new(p.y, p.x) } else { p };
            let [a, b] = [local(c.rect[0]), local(c.rect[2])];
            for j in &joints {
                let [lo, hi] = [local(j.lo), local(j.hi)];
                if j.layer != c.layer || lo.y != a.y || hi.y != b.y || (hi.x != a.x && lo.x != b.x)
                {
                    continue;
                }
                let rect = [
                    j.lo,
                    Point::new(j.hi.x, j.lo.y),
                    j.hi,
                    Point::new(j.lo.x, j.hi.y),
                ];
                if obstacles.iter().any(|o| overlaps(rect, o.outline, 1e-8))
                    || cores.iter().any(|q| overlaps(rect, q.rect, 1e-8))
                    // Two opposed arms at a T would claim the same square.
                    // Require a unique owner for the complete extension.
                    || cores.iter().any(|q| {
                        let [u,v]=[local(q.rect[0]),local(q.rect[2])];
                        q.id != c.id && u.y==lo.y && v.y==hi.y
                            && (u.x==hi.x || v.x==lo.x)
                    })
                    || !cores.iter().any(|q| {
                        let [u,v]=[local(q.rect[0]),local(q.rect[2])];
                        // Preserve uninterrupted runs and give the corner to
                        // the shorter arm. A two-mitre return keeps both
                        // original cap faces, regardless of page rotation.
                        c.same(q)
                            && (q.vertical != vertical || q.square())
                            && u.x == lo.x && v.x == hi.x
                            && (v.y == lo.y || u.y == hi.y)
                            && (q.square() || c.length < q.length-1e-7
                                || (c.length-q.length).abs()<=1e-7 && c.id<q.id)
                    })
                {
                    continue;
                }
                if hi.x == a.x {
                    wall.start = local(Point::new(lo.x, local(wall.start).y))
                } else {
                    wall.end = local(Point::new(hi.x, local(wall.end).y))
                }
                wall.source_ids.extend(j.source.map(str::to_owned));
            }
        }
        out.push((wall, witness))
    }
    if consolidate && cores.len() + centers.len() <= 1536 {
        sections::combine(&mut out, &cores, &centers, &obstacles);
    }
    out
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    append_version::<true>(page)
}
fn append_version<const CONSOLIDATE: bool>(page: &mut PageScan) -> Result<(), String> {
    let additions = derive(page, CONSOLIDATE);
    if additions.is_empty() {
        return Ok(());
    }
    let ds = page
        .placement_decisions
        .as_mut()
        .ok_or("missing native wall decisions")?;
    if ds.len() != page.walls.len() {
        return Err("misaligned native sections".into());
    }
    for (w, witnesses) in additions {
        ds.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedDarkStock,
            component_id: format!("p{}:{}", page.page_number, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: witnesses,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
        page.semantics
            .routing
            .push(crate::semantics::wall_route(&w));
        page.walls.push(w)
    }
    Ok(())
}
pub(crate) fn rewind(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    consolidate: bool,
) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| !derive(p, consolidate).is_empty(),
        if consolidate {
            append
        } else {
            append_version::<false>
        },
        "dark section stock disagrees with source bodies",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{finish_visibility::PaintHistory, model::Primitive};

    fn example() -> PageScan {
        let (mut page, decisions) = super::super::painted_junctions::tests::fixture(0., 1., false);
        page.placement_decisions = Some(decisions);
        let mut history = PaintHistory::default();
        page.primitives = [
            (0., 0., 100., 6.),
            (0., 100., 100., 106.),
            (0., 6., 6., 100.),
            (94., 6., 100., 100.),
            (24., 25., 30., 38.), // a lone, unconnected short rectangle
            (0., -2., 100., 0.),
            (0., 106., 100., 108.),
            (-2., 0., 0., 106.),
            (100., 0., 102., 106.),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y, u, v))| {
            let id = format!("pdf:p1:path:{}:subpath:1", i + 1);
            let rect = [
                Point::new(x, y),
                Point::new(u, y),
                Point::new(u, v),
                Point::new(x, v),
            ];
            history.record_dark(&id, 2 * (i + 1) as u64, rect);
            Primitive {
                id,
                layer: Some("A-WALL-INTERIOR".into()),
                layer_category_override: None,
                stroke_width: None,
                shape: Shape::Polyline {
                    points: rect.to_vec(),
                    closed: true,
                    filled: true,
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
    fn layered_cores_keep_single_gauge_and_require_replay() {
        let mut page = example();
        let n = page.walls.len();
        append(&mut page).unwrap();
        assert_eq!(page.walls.len(), n + 4);
        assert!(
            page.walls[n..]
                .iter()
                .all(|w| w.thickness == 6. && is_stock(w))
        );
        assert!(rewind(&mut Cow::Borrowed(&page), true, true).is_ok());
        assert!(rewind(&mut Cow::Borrowed(&page), false, false).is_err());
        page.walls[n].start.x += 0.01;
        assert!(rewind(&mut Cow::Borrowed(&page), true, true).is_err());
    }

    fn section_page(vertical: bool, mask: Option<(f64, f64)>) -> PageScan {
        let mut page = example();
        let at = |x: f64, y: f64| {
            if vertical {
                Point::new(y, x)
            } else {
                Point::new(x, y)
            }
        };
        let mut history = PaintHistory::default();
        page.primitives.truncate(8);
        for (i, (x, y, u, v)) in [
            (0., 0., 100., 4.),
            (0., 4., 100., 6.),
            (0., 6., 100., 10.),
            (114., 0., 205., 4.),
            (114., 4., 200., 6.),
            (114., 6., 200., 10.),
            (-4., 0., 0., 60.),
            (205., 0., 209., 60.),
        ]
        .into_iter()
        .enumerate()
        {
            let q = &mut page.primitives[i];
            let points = vec![at(x, y), at(x, v), at(u, v), at(u, y)];
            history.record_dark(&q.id, (i as u64 + 1) * 2, envelope(&points).unwrap());
            q.shape = Shape::Polyline {
                points,
                closed: true,
                filled: true,
            };
        }
        if let Some((x, u)) = mask {
            history.record_bounds(40, at(x, 4.2), at(u, 5.8));
        }
        page.finish_visibility = Some(history.certify_with_optional(1, vec![], vec![]));
        page
    }
    #[test]
    fn repeated_filled_sections_preserve_shoulder_and_trim_to_visible_cap() {
        for vertical in [false, true] {
            let mut page = section_page(vertical, Some((99., 105.)));
            let at = |x: f64, y: f64| {
                if vertical {
                    Point::new(y, x)
                } else {
                    Point::new(x, y)
                }
            };
            let mut prior = page.clone();
            append_version::<false>(&mut prior).unwrap();
            assert!(rewind(&mut Cow::Borrowed(&prior), true, false).is_ok());
            assert!(rewind(&mut Cow::Borrowed(&prior), true, true).is_err());
            append(&mut page).unwrap();
            let sections = page
                .walls
                .iter()
                .filter(|w| w.id.starts_with("dark-stock:section:"))
                .collect::<Vec<_>>();
            assert_eq!(sections.len(), 2);
            let host = *sections.iter().find(|w| w.start == at(114., 5.)).unwrap();
            let left = *sections.iter().find(|w| w.start == at(0., 5.)).unwrap();
            assert_eq!(left.end, at(99., 5.));
            assert_eq!(host.end, at(200., 5.));
            assert_eq!(host.thickness, 10.);
            let arm = page
                .walls
                .iter()
                .find(|w| w.id.starts_with("dark-stock:shoulder:"))
                .unwrap();
            assert_eq!([arm.start, arm.end], [at(200., 2.), at(205., 2.)]);
            assert_eq!(shoulder_contact(arm, arm.start, host, 1e-8), Some(host.end));
            assert_eq!(shoulder_contact(arm, arm.start, left, 1e-8), None);
            assert!(rewind(&mut Cow::Borrowed(&page), true, true).is_ok());
            assert!(rewind(&mut Cow::Borrowed(&page), true, false).is_err());
            page.finish_visibility
                .as_mut()
                .unwrap()
                .dark_stock_remainders
                .clear();
            assert!(rewind(&mut Cow::Borrowed(&page), true, true).is_err());
        }
    }

    #[test]
    fn a_void_an_interior_mask_or_an_opening_prevents_coalescing() {
        let no_section = |p: &PageScan| {
            assert!(
                !derive(p, true)
                    .iter()
                    .any(|(w, _)| w.id.starts_with("dark-stock:section:"))
            )
        };
        no_section(&section_page(false, Some((44., 44.01))));
        let mut page = section_page(false, None);
        let mut portal = crate::openings::physical_jambs::tests::fixture().2;
        portal.start = Point::new(30., 5.);
        portal.end = Point::new(55., 5.);
        page.openings.push(portal);
        assert!(
            !derive(&page, true)
                .iter()
                .any(|(w, _)| w.thickness == 10. && w.start.x < 100.)
        );
        page.openings.clear();
        page.primitives[1].layer = Some("A-WALL-EXTERIOR".into());
        no_section(&page);
        page.primitives[1].layer = Some("A-WALL-INTERIOR".into());
        if let Shape::Polyline { points, .. } = &mut page.primitives[1].shape {
            for p in points {
                if p.y == 4. {
                    p.y += 0.0001
                }
            }
        }
        no_section(&page);
    }
    #[test]
    fn a_short_jamb_needs_an_opposed_mask_and_verified_mitre() {
        let mut page = section_page(false, None);
        page.primitives.truncate(7);
        let p = Point::new;
        let mut history = PaintHistory::default();
        for (i, primitive) in page.primitives.iter_mut().enumerate() {
            let Shape::Polyline { points, .. } = &mut primitive.shape else {
                unreachable!()
            };
            if (3..6).contains(&i) {
                for v in &mut *points {
                    if v.x == 114. {
                        v.x = 124.
                    } else {
                        v.x = [138., 136., 132.][i - 3]
                    }
                }
            }
            history.record_dark(&primitive.id, 2 * (i + 1) as u64, envelope(points).unwrap());
        }
        // Complete the corner at the shorter side of the jamb.
        for points in [
            vec![p(132., 6.), p(136., 6.), p(136., 10.)],
            vec![p(132., 6.), p(132., 10.), p(136., 10.)],
            vec![p(132., 10.), p(136., 10.), p(136., 65.), p(132., 65.)],
        ] {
            let mut q = page.primitives[0].clone();
            let k = page.primitives.len() + 1;
            q.id = format!("pdf:p1:path:{k}:subpath:1");
            history.record_dark(&q.id, 2 * k as u64, visible_shape(&points).unwrap());
            q.shape = Shape::Polyline {
                points,
                filled: true,
                closed: true,
            };
            page.primitives.push(q);
        }
        let placed = |page: &PageScan| {
            derive(page, true)
                .into_iter()
                .any(|(w, _)| w.start == p(125., 5.) && w.end == p(136., 5.) && w.thickness == 10.)
        };
        history.record_bounds(30, p(123., 4.1), p(125., 5.9));
        page.finish_visibility = Some(history.clone().certify_with_optional(1, vec![], vec![]));
        assert!(!placed(&page));
        history.record_bounds(32, p(99., 4.1), p(101., 5.9));
        page.finish_visibility = Some(history.certify_with_optional(1, vec![], vec![]));
        assert!(placed(&page));
        page.primitives[7].layer = Some("A-WALL-INTERIOR-Furniture".to_owned());
        assert!(!placed(&page));
    }
    #[test]
    fn door_furniture_and_absent_source_cannot_authorize_stock() {
        let mut page = example();
        let mut door = crate::openings::physical_jambs::tests::fixture().2;
        door.start = Point::new(8., 3.);
        door.end = Point::new(23., 3.);
        page.openings.push(door);
        assert!(!derive(&page, true).iter().any(|(w, _)| w.start.y == 3.));
        page.openings.clear();
        let saved = page.finish_visibility.take();
        assert!(derive(&page, true).is_empty());
        page.finish_visibility = saved;
        for p in &mut page.primitives {
            p.layer = Some("A-WALL-INTERIOR-Furniture".into())
        }
        assert!(derive(&page, true).is_empty());
    }
    #[test]
    fn collinear_splits_and_taper_keep_only_the_inscribed_body() {
        let p = Point::new;
        let mut row = [
            p(0., 0.),
            p(60., 0.003),
            p(60., 2.),
            p(60., 8.),
            p(0., 8.),
            p(0., 0.),
        ];
        assert_eq!(envelope(&row).unwrap()[0], p(0., 0.003));
        row.reverse();
        assert_eq!(envelope(&row).unwrap()[0], p(0., 0.003));
        row[3].x = 59.;
        assert!(envelope(&row).is_none());
    }

    #[test]
    fn square_jamb_axis_tracks_the_paired_course_after_rotation() {
        for vertical in [false, true] {
            let local = |x, y| {
                if vertical {
                    Point::new(y, x)
                } else {
                    Point::new(x, y)
                }
            };
            let stock = |id, x: f64, y: f64, u: f64, v: f64| {
                let a = local(x, y);
                let b = local(u, v);
                let d = b - a;
                Core {
                    id,
                    layer: "wall",
                    rect: [a, Point::new(b.x, a.y), b, Point::new(a.x, b.y)],
                    vertical: d.y > d.x,
                    gauge: d.x.min(d.y),
                    length: d.x.max(d.y),
                }
            };
            let group = [
                stock("jamb", 0., 0., 1., 1.),
                stock("other", 5., 0., 6., 1.),
                stock("return", -1., 1., 0., 2.),
                stock("far return", 6., 1., 7., 2.),
                stock("west", -5., -10., -4., 0.),
                stock("east", 10., -10., 11., 0.),
                stock("top", -4., -11., 10., -10.),
                stock("bottom", -4., -5., 10., -4.),
            ];
            assert_eq!(group[0].supported(&group).unwrap().0, vertical);
        }
    }
    #[test]
    fn a_turn_needs_both_halves_of_the_same_visible_mitre() {
        let mut page = example();
        let Shape::Polyline { points, .. } = &mut page.primitives[0].shape else {
            unreachable!()
        };
        points[0].x = 6.;
        points[3].x = 6.;
        let p = Point::new;
        let halves = [
            [p(0., 0.), p(6., 6.), p(6., 0.)],
            [p(0., 0.), p(0., 6.), p(6., 6.)],
        ];
        let mut history = PaintHistory::default();
        for (i, ps) in halves.into_iter().enumerate() {
            let id = format!("pdf:p1:path:{}:subpath:1", 10 + i);
            let shape = visible_shape(&ps).unwrap();
            history.record_dark(&id, 20 + 2 * i as u64, shape);
            history.record_paths(
                20 + 2 * i as u64,
                vec![ps.to_vec()],
                false,
                vec![p(-1., -1.), p(10., -1.), p(10., 10.), p(-1., 10.)],
            );
            page.finish_visibility
                .as_mut()
                .unwrap()
                .dark_stock_ids
                .push(id.clone());
            page.primitives.push(Primitive {
                id,
                layer: Some("A-WALL-INTERIOR".into()),
                layer_category_override: None,
                stroke_width: None,
                shape: Shape::Polyline {
                    points: ps.to_vec(),
                    closed: true,
                    filled: true,
                },
            });
            let walls = derive(&page, true);
            assert_eq!(walls[0].0.start.x, if i == 0 { 6. } else { 0. });
            assert_eq!(walls[0].0.source_ids.len(), if i == 0 { 1 } else { 3 });
        }
        assert_eq!(
            history
                .clone()
                .certify_with_optional(1, vec![], vec![])
                .dark_stock_ids
                .len(),
            2
        );
        history.record_bounds(30, p(2., 2.), p(4., 4.));
        assert!(
            history
                .certify_with_optional(1, vec![], vec![])
                .dark_stock_ids
                .is_empty()
        );
        // A quarter turn keeps the same source body and corner ownership.
        let turn = |p: Point| Point::new(200. - p.y, p.x);
        let mut rotated = page.clone();
        for p in &mut rotated.primitives {
            if let Shape::Polyline { points, .. } = &mut p.shape {
                for q in points {
                    *q = turn(*q)
                }
            }
        }
        let original = derive(&page, true);
        let after = derive(&rotated, true);
        assert_eq!(original.len(), after.len());
        for ((a, _), (b, _)) in original.iter().zip(&after) {
            assert_eq!(a.source_ids, b.source_ids);
            assert!(
                (turn(a.start) == b.start && turn(a.end) == b.end)
                    || (turn(a.start) == b.end && turn(a.end) == b.start)
            );
        }
        page.primitives.last_mut().unwrap().layer = Some("A-WALL-EXTERIOR".into());
        assert_eq!(derive(&page, true)[0].0.start.x, 6.);
    }
}
