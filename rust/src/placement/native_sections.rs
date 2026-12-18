//! Recover a flattened batt pattern when a writer emits the individual
//! segments of each wave in place of a PDF pattern. Work in units of the
//! measured distance between two uninterrupted structural faces.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_cores::{exterior_layer, interior::interior_layer},
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::{
    finish_visibility::{FinishRequirement, receipt_for},
    model::{BodyEvidence, LayerKind, PageScan, Point, Shape, Wall},
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

mod elbows;
pub(crate) use elbows::{joints as turn_joints, valid_half};

const PREFIX: &str = "native-section:";
pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

#[derive(Clone, Copy)]
struct Line<'a> {
    a: Point,
    b: Point,
    id: &'a str,
}
struct Layer<'a> {
    inside: bool,
    rails: [Vec<Line<'a>>; 2],
    ink: Vec<Line<'a>>,
}
struct Section {
    wall: Wall,
    query: FinishRequirement,
}

fn orient(p: Point, vertical: bool) -> Point {
    if vertical { Point::new(p.y, p.x) } else { p }
}

fn section(
    page: u32,
    vertical: bool,
    layer: &Layer<'_>,
    a: Line<'_>,
    b: Line<'_>,
    work: &mut usize,
) -> Option<Section> {
    let lo = a.a.x.max(b.a.x);
    let hi = a.b.x.min(b.b.x);
    let width = b.a.y - a.a.y;
    let length = (hi - lo) / width;
    if !(2.5..=170.).contains(&length) || width <= 1e-5 {
        return None;
    }
    // Both rails have to bound the same run. A through-going finish line
    // paired with a short transverse stroke cannot delimit wall stock.
    if (a.a.x - b.a.x).abs().max((a.b.x - b.b.x).abs()) > 1.1 * width {
        return None;
    }
    // Candidates on one course share an ordered index. Avoid scanning
    // every hatch on the sheet for every potential pair of faces.
    let normal = |s: &Line<'_>| orient(s.a, vertical).y;
    let first = layer
        .ink
        .partition_point(|s| normal(s) < a.a.y - width * 0.001);
    let last = layer
        .ink
        .partition_point(|s| normal(s) <= b.a.y + width * 0.001);
    let strokes = &layer.ink[first..last];
    if *work < strokes.len() {
        *work = 0;
        return None;
    }
    *work -= strokes.len();
    let local = |p: Point| (orient(p, vertical) - Point::new(lo, a.a.y)) * (1. / width);
    let mut tips = vec![];
    let mut folds = vec![];
    for stroke in strokes {
        let [mut l, mut r] = [local(stroke.a), local(stroke.b)];
        if l.y > r.y {
            std::mem::swap(&mut l, &mut r)
        }
        let dx = r.x - l.x;
        if l.x.min(r.x) < -0.001 || l.x.max(r.x) > length + 0.001 || l.y < -0.001 || r.y > 1.001 {
            continue;
        }
        // Opposed rounded tips at the rails and reverse-sloping stems
        // between them. The thin terminal tangents never cross the centre.
        if (0.095..0.18).contains(&dx.abs()) && (0.045..0.105).contains(&(r.y - l.y)) {
            if l.y.abs() < 0.0002 {
                tips.push((l.x, false, dx > 0., stroke.id));
            }
            if (r.y - 1.).abs() < 0.0002 {
                tips.push((r.x, true, dx < 0., stroke.id));
            }
        }
        if (0.15..0.26).contains(&l.y)
            && (0.74..0.85).contains(&r.y)
            && (0.10..0.2).contains(&dx.abs())
        {
            folds.push(((l.x + r.x) * 0.5, dx > 0., stroke.id));
        }
    }
    if tips.len() < 14 || tips.len() > 1600 || folds.len() > 900 {
        return None;
    }
    tips.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    folds.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut peaks = vec![];
    let mut k = 0;
    while k < tips.len() {
        let (x, side, sign, id) = tips[k];
        k += 1;
        if k == tips.len() || (tips[k].0 - x).abs() > 0.002 {
            if x.min(length - x) > 0.22 {
                return None;
            }
            continue;
        }
        let (_, next, other, second) = tips[k];
        k += 1;
        if side != next || sign == other {
            return None;
        }
        peaks.push((x, side, id, second));
    }
    if peaks.len() < 8 || peaks[0].0 > 0.61 || length - peaks.last()?.0 > 0.61 {
        return None;
    }
    let pitch = (peaks.last()?.0 - peaks[0].0) / (peaks.len() - 1) as f64;
    if !(0.21..=0.31).contains(&pitch) {
        return None;
    }
    let mut sources = vec![a.id, b.id];
    for pair in peaks.windows(2) {
        let [(x, side, id, second), (y, next, _, _)] = pair else {
            return None;
        };
        if side == next || (y - x - pitch).abs() > 0.008 {
            return None;
        }
        let mid = 0.5 * (x + y);
        let f = folds.partition_point(|t| t.0 < mid - 0.01);
        let &(pos, sign, stem) = folds.get(f)?;
        if pos > mid + 0.01 || sign != *side || folds.get(f + 1).is_some_and(|t| t.0 <= mid + 0.01)
        {
            return None;
        }
        sources.extend([*id, *second, stem]);
    }
    let &(_, _, id, second) = peaks.last()?;
    sources.extend([id, second]);
    if sources.len() > 1024 {
        return None;
    }
    let at = |x| orient(Point::new(x, (a.a.y + b.a.y) * 0.5), vertical);
    let wall = Wall {
        id: format!("{PREFIX}{}:{}", a.id, b.id),
        page,
        start: at(lo),
        end: at(hi),
        thickness: width,
        curve: None,
        body: BodyEvidence::ParallelFaces,
        requires_review: true,
        source_ids: vec![a.id.to_string(), b.id.to_string()],
    };
    let query = FinishRequirement {
        rectangle: corners(wall.start, wall.end, width),
        source_ids: sources.into_iter().map(String::from).collect(),
        contour_edges: vec![],
    };
    Some(Section { wall, query })
}

fn sections(page: &PageScan) -> Vec<Section> {
    if page.pdf_input.is_none() || page.primitives.len() > 250_000 {
        return vec![];
    }
    let mut map = HashMap::new();
    let mut layers = vec![];
    for p in &page.primitives {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let Some(name) = p.layer.as_deref() else {
            continue;
        };
        if !p.id.starts_with("pdf:")
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
        {
            continue;
        }
        let Some(i) = *map.entry(name).or_insert_with(|| {
            let inside = interior_layer(name);
            if !inside && !exterior_layer(name) {
                return None;
            }
            let i = layers.len();
            layers.push(Layer {
                inside,
                rails: Default::default(),
                ink: vec![],
            });
            Some(i)
        }) else {
            continue;
        };
        let d = end - start;
        let v = d.y.abs() > d.x.abs();
        let mut a = orient(start, v);
        let mut b = orient(end, v);
        if a.x > b.x {
            std::mem::swap(&mut a, &mut b)
        }
        // A hatch is deliberately clipped at each of its two faces.
        // Count actual visible tangents, never clipped face rails.
        if a.y == b.y && b.x > a.x && !p.id.contains(":clip:") {
            layers[i].rails[usize::from(v)].push(Line { a, b, id: &p.id });
        } else if d.x.abs().min(d.y.abs()) > 1e-6 {
            layers[i].ink.push(Line {
                a: start,
                b: end,
                id: &p.id,
            });
        }
    }
    let mut work = 24_000_000usize;
    let mut out = vec![];
    for mut layer in layers {
        if layer.ink.len() < 30 {
            continue;
        }
        for (v, rails) in layer.rails.iter().enumerate() {
            let normal = |s: &Line<'_>| orient(s.a, v == 1).y;
            layer
                .ink
                .sort_unstable_by(|s, t| normal(s).total_cmp(&normal(t)));
            let Some(rem) = work.checked_sub(rails.len().saturating_pow(2)) else {
                return vec![];
            };
            work = rem;
            for &a in rails {
                for &b in rails {
                    if a.a.y >= b.a.y {
                        continue;
                    }
                    if let Some(s) = section(page.page_number, v == 1, &layer, a, b, &mut work) {
                        out.push((s, layer.inside));
                        if out.len() > 256 {
                            return vec![];
                        }
                    }
                    if work == 0 {
                        return vec![];
                    }
                }
            }
        }
    }
    // An exterior service cavity can carry a second, finer hatch and
    // share one face. Keep only the deeper structural core.
    let keep: Vec<_> = out
        .iter()
        .enumerate()
        .map(|(i, (s, inside))| {
            out.iter().enumerate().all(|(j, (t, other))| {
                i == j
                    || (!overlaps(s.query.rectangle, t.query.rectangle, 1e-7)
                        && (!beside_ready_wall(&s.wall, t.query.rectangle)
                            || (!inside && !other && s.wall.thickness > 2. * t.wall.thickness)))
            })
        })
        .collect();
    out.into_iter()
        .zip(keep)
        .filter_map(|((s, _), ok)| ok.then_some(s))
        .collect()
}
pub(super) fn requests(page: &PageScan) -> Vec<FinishRequirement> {
    let parts = sections(page);
    let turns = elbows::candidates(page, &parts.iter().map(|p| &p.wall).collect::<Vec<_>>());
    let split = elbows::split_queries(page, &turns);
    parts
        .into_iter()
        .map(|v| v.query)
        .chain(turns.iter().map(elbows::query))
        .chain(split.into_iter().flatten())
        .collect()
}

fn derive(page: &PageScan) -> Vec<(Wall, String)> {
    if !page
        .finish_visibility
        .as_ref()
        .is_some_and(|f| !f.receipts.is_empty())
    {
        return vec![];
    }
    let found = sections(page);
    if found.is_empty() {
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
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    found
        .into_iter()
        .filter_map(|s| {
            if s.query.source_ids.iter().any(|id| excluded.contains(id))
                || obstacles.iter().any(|o| {
                    overlaps(s.query.rectangle, o.outline, 1e-8)
                        || beside_ready_wall(&s.wall, o.outline)
                })
            {
                return None;
            }
            let receipt = receipt_for(page, &s.query)?;
            Some((s.wall, receipt.id.clone()))
        })
        .collect()
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let additions = derive(page);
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
    for (w, id) in additions {
        ds.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedInsulationWave,
            component_id: format!("p{}:{}", page.page_number, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids: vec![id],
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
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        enabled,
        PREFIX,
        |p| !derive(p).is_empty(),
        append,
        "native sections disagree with flattened insulation",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(vertical: bool, width: f64) -> Layer<'static> {
        let mut layer = Layer {
            inside: true,
            rails: Default::default(),
            ink: vec![],
        };
        let point = |x, y| Point::new(x * width, y * width);
        let seg = |a, b| Line { a, b, id: "ink" };
        let mut stroke = |a, b| {
            layer
                .ink
                .push(seg(orient(a, vertical), orient(b, vertical)))
        };
        for i in 0..12 {
            let x = 0.17 + i as f64 * 0.25;
            let (y, sign) = if i % 2 == 0 { (0., 1.) } else { (1., -1.) };
            for d in [-1., 1.] {
                stroke(point(x, y), point(x + d * 0.13, y + sign * 0.07));
            }
            if i < 11 {
                stroke(
                    point(x + 0.195, y + sign * 0.20),
                    point(x + 0.055, y + sign * 0.80),
                );
            }
        }
        for y in [0., 1.] {
            layer.rails[usize::from(vertical)].push(seg(point(0., y), point(3.1, y)));
        }
        layer
    }

    fn proof(l: &Layer<'_>, v: bool) -> Option<Section> {
        let r = &l.rails[usize::from(v)];
        section(1, v, l, r[0], r[1], &mut 1_000)
    }

    #[test]
    fn orientation_and_scale_do_not_change_batt_classification() {
        for v in [true, false] {
            for w in [2., 8., 13.] {
                let mut l = sample(v, w);
                l.ink.reverse();
                let s = proof(&l, v).unwrap();
                assert_eq!(s.wall.start, orient(Point::new(0., 0.5 * w), v));
                assert_eq!(s.wall.end, orient(Point::new(3.1 * w, 0.5 * w), v));
                assert_eq!(s.wall.thickness, w);
                assert_eq!(s.query.source_ids.len(), 37);
            }
        }
    }

    #[test]
    fn missing_tip_duplicate_stem_dot_grid_and_unsupported_extent_are_rejected() {
        let mut l = sample(false, 6.);
        let removed = l.ink.remove(12);
        assert!(proof(&l, false).is_none());
        l.ink.push(removed);
        l.ink.push(l.ink[2]);
        assert!(proof(&l, false).is_none());
        l.ink.pop();
        l.rails[0].iter_mut().for_each(|r| r.b.x += 6.);
        assert!(proof(&l, false).is_none());
        let mut l = sample(false, 6.);
        l.ink.retain(|s| (s.a.y - s.b.y).abs() < 1.);
        assert!(proof(&l, false).is_none());
    }

    fn page(mask: bool) -> PageScan {
        use crate::{finish_visibility::PaintHistory, model::Primitive};
        let (mut page, decisions) =
            crate::placement::painted_junctions::tests::fixture(0., 1., false);
        page.placement_decisions = Some(decisions);
        let l = sample(false, 10.);
        let mut history = PaintHistory::default();
        page.primitives = l.rails[0]
            .iter()
            .chain(&l.ink)
            .enumerate()
            .map(|(i, line)| {
                let clip = if i >= 2 && i % 2 == 0 { ":clip:1" } else { "" };
                let id = format!("pdf:p1:path:{}:subpath:1{clip}", i + 1);
                history.record_ink(id.clone(), 2 * (i as u64 + 1));
                Primitive {
                    id,
                    layer: Some("A-WALL-INTERIOR".into()),
                    layer_category_override: None,
                    stroke_width: None,
                    shape: Shape::Line {
                        start: line.a,
                        end: line.b,
                    },
                }
            })
            .collect();
        page.pdf_input=Some(serde_json::from_value(serde_json::json!({
            "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),"sourceImageIds":[],
            "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
        })).unwrap());
        if mask {
            history.record_bounds(1000, Point::new(11., 0.), Point::new(19., 10.));
        }
        let req = requests(&page);
        assert_eq!(req.len(), 1);
        page.finish_visibility = Some(history.certify(1, req));
        page
    }

    #[test]
    fn clipped_tangents_are_allowed_only_with_full_rails_and_clear_paint_history() {
        assert!(derive(&page(true)).is_empty());
        let mut p = page(false);
        assert_eq!(derive(&p).len(), 1);
        p.primitives[0].id.push_str(":clip:1");
        assert!(requests(&p).is_empty());
        p.primitives[0].id.truncate("pdf:p1:path:1:subpath:1".len());
        for t in &mut p.primitives {
            t.layer = Some("A-FURN".into())
        }
        assert!(requests(&p).is_empty());
    }

    #[test]
    fn a_door_blocks_the_assembly_and_tampered_sections_fail_replay() {
        let mut p = page(false);
        let mut door = crate::openings::physical_jambs::tests::fixture().2;
        door.start = Point::new(8., 5.);
        door.end = Point::new(23., 5.);
        p.openings.push(door);
        assert!(derive(&p).is_empty());
        p.openings.clear();
        let count = p.walls.len();
        append(&mut p).unwrap();
        assert_eq!(p.walls.len(), count + 1);
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_ok());
        assert!(rewind(&mut Cow::Borrowed(&p), false).is_err());
        p.walls.last_mut().unwrap().end.x += 0.1;
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
    }
}
