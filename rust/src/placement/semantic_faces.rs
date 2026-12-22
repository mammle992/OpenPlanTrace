//! A structural CAD layer is context, never a placement by itself. Require
//! finite, opposed strokes of a repeated section, or a visible painted body
//! meeting two returns. The paired-stroke pass can also use the original
//! ink when a provisional wall was paired with a finish or fixture.
use super::{
    PlacementExtent, WallDecision, WallReason, WallStatus,
    exterior_cores::draw_path,
    exterior_piers::{aperture_guard, beside_ready_wall, corners, overlaps},
    painted_rectangle,
};
use crate::model::{
    BodyEvidence, LayerKind, PageScan, Point, Primitive, Shape, Wall, segment_iter,
};
use std::collections::{BTreeMap, BTreeSet};

mod paired;
pub(super) use paired::paired_strokes;

const MAX_WORK: usize = 4_000_000;
// Tolerance in material widths for endpoints rounded independently in a PDF.
const EPS: f64 = 0.0001;

pub(super) fn masonry(p: &Primitive) -> bool {
    if p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall {
        return false;
    }
    p.layer.as_deref().is_some_and(masonry_layer)
}

pub(crate) fn masonry_layer(name: &str) -> bool {
    if name.len() > 128 {
        return false;
    }
    let (mut wall, mut material) = (false, false);
    for part in name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        match part.to_ascii_lowercase().as_str() {
            "wall" | "walls" | "wand" | "wände" | "waende" | "vegg" => wall = true,
            "masonry" | "mauerwerk" | "brick" | "concrete" | "beton" | "betong" => material = true,
            "a" | "bearing" | "load" | "non" | "tragend" | "nicht" | "bewehrt" | "exterior"
            | "interior" | "external" | "internal" => (),
            v if v.bytes().all(|b| b.is_ascii_digit()) => (),
            _ => return false,
        }
    }
    wall && material
}

fn aperture(p: &Primitive) -> bool {
    if p.layer.is_none() && p.layer_category_override.is_none() {
        return false;
    }
    matches!(p.layer_kind(), LayerKind::Door | LayerKind::Window)
        || p.layer.as_deref().is_some_and(|name| {
            name.len() <= 128
                && name.split(|c: char| !c.is_alphanumeric()).any(|part| {
                    matches!(
                        part.to_ascii_lowercase().as_str(),
                        "fenster" | "tür" | "türen" | "tuer" | "tuere" | "tueren" | "vindu"
                    )
                })
        })
}

#[derive(Clone, Copy)]
struct Stroke<'a> {
    p: &'a Primitive,
    a: Point,
    b: Point,
}

#[derive(Clone)]
struct Frame {
    start: Point,
    axis: Point,
    t: f64,
    len: f64,
}
impl Frame {
    fn at(&self, v: Point) -> Point {
        let d = v - self.start;
        Point::new(self.axis.dot(d) / self.t, self.axis.cross(d) / self.t)
    }

    fn intrudes(&self, a: Point, b: Point) -> bool {
        let (a, b) = (self.at(a), self.at(b));
        let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
        for (x, y, left, right) in [
            (a.x, b.x, EPS, self.len - EPS),
            (a.y, b.y, -0.5 + EPS, 0.5 - EPS),
        ] {
            if x.max(y) < left || x.min(y) > right {
                return false;
            }
            if x != y {
                let (u, v) = ((left - x) / (y - x), (right - x) / (y - x));
                lo = lo.max(u.min(v));
                hi = hi.min(u.max(v));
            }
        }
        lo <= hi
    }
}

struct Candidate<'a> {
    wall: &'a Wall,
    index: usize,
    ink: Ink<'a>,
    quad: [Point; 4],
}

struct Ink<'a> {
    group: &'a str,
    material: Vec<&'a str>,
    ids: BTreeSet<&'a str>,
}

fn outlined<'a>(
    w: &Wall,
    f: &Frame,
    strokes: &[Stroke<'a>],
    path: Option<&'a str>,
) -> Option<Ink<'a>> {
    let mut faces = [None, None];
    let mut joint = None;
    for s in strokes {
        let (a, b) = (f.at(s.a), f.at(s.b));
        let (lo, hi) = (a.x.min(b.x), a.x.max(b.x));
        if hi < -EPS || lo > f.len + EPS {
            continue;
        }
        if path.is_some() && f.intrudes(s.a, s.b) {
            return None;
        }
        if (a.x - b.x).abs() <= EPS {
            if a.x.abs().min((a.x - f.len).abs()) < EPS
                && (a.y - b.y).abs() > 0.5
                && a.y.min(b.y) <= 0.5 + EPS
                && a.y.max(b.y) >= -0.5 - EPS
            {
                joint.get_or_insert(s.p.id.as_str());
            }
            continue;
        }
        if (a.y - b.y).abs() > EPS
            || (a.y.abs() - 0.5).abs() > EPS
            || lo > EPS
            || hi < f.len - EPS
            || !w.source_ids.contains(&s.p.id)
        {
            continue;
        }
        // The two outlines of a material strip run in opposite directions.
        let i = usize::from(a.y > 0.);
        if faces[i].replace((s.p, a.x < b.x)).is_some() {
            return None;
        }
    }
    let [Some((a, da)), Some((b, db))] = faces else {
        return None;
    };
    let joint = joint?;
    if da == db
        || a.id == b.id
        || joint == a.id
        || joint == b.id
        || a.layer != b.layer
        || a.stroke_width != b.stroke_width
        || a.stroke_width? > 0.2 * f.t
    {
        return None;
    }
    Some(Ink {
        group: path.or(a.layer.as_deref())?,
        material: vec![a.id.as_str(), b.id.as_str()],
        ids: BTreeSet::from([a.id.as_str(), b.id.as_str(), joint]),
    })
}

fn painted<'a>(
    w: &Wall,
    f: &Frame,
    fills: &[(&'a Primitive, [Point; 4])],
    visible: &[String],
) -> Option<Ink<'a>> {
    let q = corners(w.start, w.end, w.thickness);
    let &(body, _) = fills.iter().find(|(p, r)| {
        w.source_ids.contains(&p.id)
            && visible.binary_search(&p.id).is_ok()
            && q.iter()
                .all(|a| r.iter().any(|b| a.distance(*b) < EPS * f.t))
    })?;
    let mut ends = [None; 2];
    let mut peer = None;
    for &(p, r) in fills {
        if p.layer != body.layer || p.id == body.id {
            continue;
        }
        let projected = r.map(|p| f.at(p));
        let bounds = |x: bool| {
            let vals = projected.map(|u| if x { u.x } else { u.y });
            (
                vals.into_iter().fold(f64::INFINITY, f64::min),
                vals.into_iter().fold(f64::NEG_INFINITY, f64::max),
            )
        };
        let (l, h) = bounds(true);
        let (a, b) = bounds(false);
        if ((h - l).min(b - a) - 1.).abs() < EPS && (h - l).max(b - a) >= 3. {
            peer.get_or_insert(p.id.as_str());
        }
        // Context only. A neighbouring fill never extends the visible body's
        // limits. A colour sample in a legend lacks these two material turns.
        if b - a < 2. * (h - l) || a > -0.5 + EPS || b < 0.5 - EPS {
            continue;
        }
        for (i, x) in [0., f.len].into_iter().enumerate() {
            if projected.iter().filter(|p| (p.x - x).abs() <= EPS).count() == 2
                && (if i == 0 { h.abs() } else { (l - x).abs() }) <= EPS
            {
                ends[i].get_or_insert(p.id.as_str());
            }
        }
    }
    Some(Ink {
        group: body.layer.as_deref()?,
        material: vec![body.id.as_str()],
        ids: BTreeSet::from([body.id.as_str(), ends[0]?, ends[1]?, peer?]),
    })
}

struct Swing<'a> {
    hinge: Point,
    radius: f64,
    closed: Point,
    ids: [&'a str; 2],
}

/// These signatures delimit a floor plan within a sheet of unrelated
/// elevations. They block placement but never add an opening observation.
fn leaf<'a>(p: &'a Primitive, lines: &[Stroke<'a>]) -> Option<Swing<'a>> {
    let Shape::Arc {
        center,
        radius,
        start_angle,
        sweep,
    } = p.shape
    else {
        return None;
    };
    if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() > 0.01 || radius < 12. * p.stroke_width? {
        return None;
    }
    let [a, b] = [start_angle, start_angle + sweep]
        .map(|ang| center + Point::new(ang.cos(), ang.sin()) * radius);
    for s in lines {
        if s.p.stroke_width != p.stroke_width || draw_path(&p.id) == draw_path(&s.p.id) {
            continue;
        }
        for (from, to) in [(s.a, s.b), (s.b, s.a)] {
            if center.distance(from) > 0.005 * radius {
                continue;
            }
            for (tip, closed) in [(a, b), (b, a)] {
                if tip.distance(to) < 0.005 * radius {
                    return Some(Swing {
                        hinge: center,
                        radius,
                        closed,
                        ids: [&p.id, &s.p.id],
                    });
                }
            }
        }
    }
    None
}

/// Without layers, a bed or elevation also has parallel strokes. Require
/// repeated narrow and broad sections, perpendicular to each other, in
/// ONE native stroke command and independent swing symbols in that region.
fn plan_path<'a>(
    c: &Candidate<'a>,
    all: &[Candidate<'a>],
    swings: &[Swing<'a>],
) -> Option<BTreeSet<&'a str>> {
    let group: Vec<_> = all.iter().filter(|r| r.ink.group == c.ink.group).collect();
    if !(4..=48).contains(&group.len()) {
        return None;
    }
    let (mut min, mut max) = (c.wall.start, c.wall.start);
    let mut proof = BTreeSet::new();
    let mut repeated = vec![];
    for (i, a) in group.iter().enumerate() {
        for p in [a.wall.start, a.wall.end] {
            min.x = min.x.min(p.x);
            min.y = min.y.min(p.y);
            max.x = max.x.max(p.x);
            max.y = max.y.max(p.y);
        }
        if let Some(b) = group[i + 1..].iter().find(|b| {
            (b.wall.thickness / a.wall.thickness - 1.).abs() < EPS
                && a.ink.material.iter().all(|id| !b.ink.material.contains(id))
                && !overlaps(a.quad, b.quad, 1e-7)
        }) {
            repeated.push((*a, *b));
        }
    }
    let ((a, b), (d, e)) = repeated.iter().find_map(|&(a, b)| {
        let u = (a.wall.end - a.wall.start).unit();
        repeated
            .iter()
            .find(|(d, _)| {
                (1.5..=3.).contains(&(d.wall.thickness / a.wall.thickness))
                    && u.dot((d.wall.end - d.wall.start).unit()).abs() < EPS
                    && c.wall.thickness >= a.wall.thickness * (1. - EPS)
                    && c.wall.thickness <= d.wall.thickness * (1. + EPS)
            })
            .map(|&v| ((a, b), v))
    })?;
    for p in [a, b, d, e] {
        proof.extend(p.ink.ids.iter().copied());
    }
    let mut seen = vec![];
    for swing in swings {
        let r = swing.radius;
        let h = swing.hinge;
        if !(3.0..=8.).contains(&(r / a.wall.thickness))
            || h.x < min.x - r
            || h.y < min.y - r
            || h.x > max.x + r
            || h.y > max.y + r
            || seen.iter().any(|p: &Point| p.distance(h) < r)
            || swing.ids.iter().any(|id| proof.contains(id))
        {
            continue;
        }
        seen.push(h);
        proof.extend(swing.ids);
        if seen.len() >= 3 {
            return Some(proof);
        }
    }
    None
}

pub(super) fn select(page: &PageScan, decisions: &mut [WallDecision]) {
    if decisions.len() != page.walls.len()
        || decisions.iter().any(|d| d.status == WallStatus::Ready)
        || page.walls.is_empty()
        || page.pdf_input.is_none()
    {
        return;
    }
    let mut strokes: Vec<Stroke<'_>> = vec![];
    let mut fills = vec![];
    let mut barriers = vec![];
    let mut images = vec![];
    let n = page.walls.len();
    let layerless = page
        .primitives
        .iter()
        .all(|p| p.layer.is_none() && p.layer_category_override.is_none());
    let mut arcs = vec![];
    for p in &page.primitives {
        if !p.id.starts_with("pdf:") {
            continue;
        }
        if let Shape::Image { min, max } = p.shape {
            images.push([min, Point::new(min.x, max.y), max, Point::new(max.x, min.y)]);
        } else if aperture(p) {
            barriers.extend(segment_iter(&p.shape));
        } else if !p.id.contains(":clip:") && (layerless || masonry(p)) {
            if layerless && p.stroke_width.is_some() && matches!(p.shape, Shape::Arc { .. }) {
                arcs.push(p);
            }
            if let Some(q) = painted_rectangle(&p.shape) {
                if !layerless {
                    fills.push((p, q));
                }
            } else if p.stroke_width.is_some_and(|t| t.is_finite() && t > 0.)
                && matches!(
                    p.shape,
                    Shape::Line { .. }
                        | Shape::Polyline {
                            filled: false,
                            closed: false,
                            ..
                        }
                )
            {
                // Preserve authored subpath boundaries. Only merge adjacent
                // straight segments continuing in the same direction.
                for (a, b) in segment_iter(&p.shape) {
                    if a == b {
                        continue;
                    }
                    if let Some(last) = strokes.last_mut()
                        && last.p.id == p.id
                        && last.b == a
                        && (a - last.a).unit().dot((b - a).unit()) > 1. - 1e-12
                    {
                        last.b = b;
                    } else {
                        strokes.push(Stroke { p, a, b });
                    }
                }
            }
        }
        if n.saturating_mul(strokes.len() + fills.len() + barriers.len() + images.len()) > MAX_WORK
        {
            return;
        }
    }
    if strokes.is_empty() && fills.is_empty() {
        return;
    }
    let mut paths = BTreeMap::<&str, Vec<Stroke<'_>>>::new();
    let mut swings = vec![];
    if layerless {
        if arcs.len() < 3 || arcs.len().saturating_mul(strokes.len()) > MAX_WORK {
            return;
        }
        swings.extend(arcs.into_iter().filter_map(|p| leaf(p, &strokes)));
        if swings.len() < 3 || swings.len() > 512 {
            return;
        }
        for s in &strokes {
            if s.p.id.contains(":subpath:") {
                paths.entry(draw_path(&s.p.id)).or_default().push(*s);
            }
        }
    }
    let visible = page.placement_paint_ids.as_deref().unwrap_or_default();
    let guards = aperture_guard(page);
    if n.saturating_mul(guards.len()) > MAX_WORK {
        return;
    }
    let mut proposals = vec![];
    for (index, (wall, d)) in page.walls.iter().zip(decisions.iter()).enumerate() {
        if d.status != WallStatus::Review
            || !d.opening_ids.is_empty()
            || d.placement_extent.is_some()
            || !matches!(
                d.reason,
                WallReason::ConnectedWallNeedsReview
                    | WallReason::IsolatedWall
                    | WallReason::IncompletePhysicalSpan
                    | WallReason::OverlappingWallAxes
            )
            || wall.curve.is_some()
            || wall.source_ids.len() > 64
            || !wall.thickness.is_finite()
            || wall.thickness <= 0.
        {
            continue;
        }
        let f = Frame {
            start: wall.start,
            axis: (wall.end - wall.start).unit(),
            t: wall.thickness,
            len: wall.start.distance(wall.end) / wall.thickness,
        };
        if !f.len.is_finite() || f.len < 3. {
            continue;
        }
        let Some(ink) = (match wall.body {
            BodyEvidence::ParallelFaces if layerless => {
                let mut seen = BTreeSet::new();
                wall.source_ids.iter().find_map(|id| {
                    let path = draw_path(id);
                    if !seen.insert(path) {
                        return None;
                    }
                    let (key, parts) = paths.get_key_value(path)?;
                    if parts.len() < 10 {
                        return None;
                    }
                    outlined(wall, &f, parts, Some(*key))
                })
            }
            BodyEvidence::ParallelFaces => outlined(wall, &f, &strokes, None),
            BodyEvidence::FilledBody => painted(wall, &f, &fills, visible),
            _ => None,
        }) else {
            continue;
        };
        let quad = corners(wall.start, wall.end, wall.thickness);
        if barriers.iter().any(|&(a, b)| f.intrudes(a, b))
            || swings.iter().any(|s| f.intrudes(s.hinge, s.closed))
            // Other PDF paths can carry the inset rails of an unclassified
            // window. Do not promote a strip over such parallel inner ink.
            || (layerless && strokes.iter().any(|s| {
                let (a,b)=(f.at(s.a),f.at(s.b));
                (a.y-b.y).abs()<EPS && a.y.abs()<0.49
                    && a.x.max(b.x).min(f.len)-a.x.min(b.x).max(0.)>1.
            }))
            || guards
                .iter()
                .chain(&images)
                .any(|q| overlaps(quad, *q, EPS * f.t))
        {
            continue;
        }
        proposals.push(Candidate {
            wall,
            index,
            ink,
            quad,
        });
        if proposals.len() > 512 {
            return;
        }
    }
    for c in &proposals {
        let mut proof = c.ink.ids.clone();
        if layerless {
            let Some(extra) = plan_path(c, &proposals, &swings) else {
                continue;
            };
            proof.extend(extra);
        } else if c.wall.body == BodyEvidence::ParallelFaces {
            let axis = (c.wall.end - c.wall.start).unit();
            let mut parallel = false;
            let mut normal = false;
            for b in &proposals {
                if c.index == b.index
                    || b.ink.group != c.ink.group
                    || b.wall.body != c.wall.body
                    || (b.wall.thickness / c.wall.thickness - 1.).abs() > EPS
                {
                    continue;
                }
                let cos = axis.dot((b.wall.end - b.wall.start).unit()).abs();
                if cos < EPS && !normal {
                    normal = true;
                } else if cos > 1. - EPS && !parallel {
                    parallel = true;
                } else {
                    continue;
                }
                proof.extend(&b.ink.ids);
                if parallel && normal {
                    break;
                }
            }
            if !normal || !parallel {
                continue;
            }
        }
        if proposals.iter().any(|b| {
            c.index != b.index
                && (overlaps(c.quad, b.quad, 1e-7) || beside_ready_wall(c.wall, b.quad))
        }) {
            continue;
        }
        let d = &mut decisions[c.index];
        d.status = WallStatus::Ready;
        d.reason = WallReason::SourceBoundedStructuralFaces;
        d.support_source_ids = proof.into_iter().map(str::to_owned).collect();
        d.placement_extent = Some(PlacementExtent {
            start: c.wall.start,
            end: c.wall.end,
            thickness: None,
            source_ids: c.ink.material.iter().map(|id| (*id).to_owned()).collect(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::placement::painted_junctions::tests::fixture;

    fn native(i: usize, layer: &str, shape: Shape) -> Primitive {
        Primitive {
            id: format!("pdf:p1:path:1:subpath:{i}"),
            layer: Some(layer.to_owned()),
            layer_category_override: None,
            shape,
            stroke_width: Some(0.3),
        }
    }

    pub(super) fn example() -> (PageScan, Vec<WallDecision>) {
        let (mut page, ds) = fixture(0., 1., false);
        page.primitives.clear();
        page.pdf_input = Some(
            serde_json::from_value(serde_json::json!({
                "route":"vector","vectorPrimitiveCount":9,"sourceImageIds":[],"imageCoverage":0.,
                "renderWidth":1000,"renderHeight":1000,"threshold":128,"rasterSourceIds":[],"bands":[]
            })).unwrap());
        (page, ds)
    }

    fn outlined_example(angle: f64) -> (PageScan, Vec<WallDecision>) {
        let (mut page, mut ds) = example();
        let axis = Point::new(angle.cos(), angle.sin());
        let n = Point::new(-axis.y, axis.x);
        let at = |x, y| Point::new(500., 600.) + axis * x + n * y;
        let mut walls = vec![];
        for (i, (start, end)) in [
            (at(0., 0.), at(90., 0.)),
            (at(0., 100.), at(90., 100.)),
            (at(92., 2.), at(92., 98.)),
            (at(-2., 2.), at(-2., 98.)),
        ]
        .into_iter()
        .enumerate()
        {
            let mut wall = page.walls[0].clone();
            wall.body = BodyEvidence::ParallelFaces;
            wall.thickness = 4.;
            wall.start = start;
            wall.end = end;
            wall.id = format!("wall-{i}");
            wall.source_ids.clear();
            let [a, b, c, d] = corners(start, end, 4.);
            for (start, end) in [(a, b), (c, d)] {
                let p = native(
                    page.primitives.len() + 1,
                    "Wand Mauerwerk",
                    Shape::Line { start, end },
                );
                wall.source_ids.push(p.id.clone());
                page.primitives.push(p);
            }
            if i > 0 {
                ds.push(ds[0].clone());
            }
            ds[i].wall_id = wall.id.clone();
            walls.push(wall);
        }
        page.walls = walls;
        (page, ds)
    }

    #[test]
    fn rotated_opposed_masonry_faces_need_gauge_and_visible_strokes() {
        for angle in [0., 0.72, -1.19] {
            let (mut page, ds) = outlined_example(angle);
            let mut selected = ds.clone();
            select(&page, &mut selected);
            assert!(
                selected
                    .iter()
                    .all(|d| d.status == WallStatus::Ready && d.support_source_ids.len() >= 6)
            );
            page.primitives[0].stroke_width = None;
            let mut check = ds.clone();
            select(&page, &mut check);
            assert_eq!(check[0], ds[0]);
            assert_eq!(check[1], ds[1]);
        }
    }

    #[test]
    fn semantic_proof_rejects_missing_ink_apertures_duplicates_and_overrides() {
        for case in 0..7 {
            let (mut page, mut ds) = outlined_example(0.);
            let first = ds[0].clone();
            match case {
                0 => page.primitives[1].layer = Some("A-WALL-MASONRY-FURN".into()),
                1 => {
                    page.primitives[0].layer_category_override =
                        Some(crate::layers::LayerCategory::Furniture)
                }
                2 => page.primitives.push(native(
                    99,
                    "Fenster",
                    Shape::Line {
                        start: Point::new(522., 600.),
                        end: Point::new(545., 600.),
                    },
                )),
                3 => page.primitives.push(native(
                    99,
                    "Türen",
                    Shape::Line {
                        start: Point::new(530., 591.),
                        end: Point::new(530., 610.),
                    },
                )),
                4 => {
                    page.walls.push(page.walls[0].clone());
                    ds.push(first.clone());
                }
                5 => {
                    if let Shape::Line { end, .. } = &mut page.primitives[0].shape {
                        end.x -= 1.;
                    }
                }
                _ => {
                    if let Shape::Line { start, end } = &mut page.primitives[0].shape {
                        std::mem::swap(start, end);
                    }
                }
            }
            select(&page, &mut ds);
            assert_eq!(ds[0], first, "case {case}");
        }
    }
    #[test]
    fn visible_masonry_fill_needs_both_turns_and_repeated_thickness() {
        let (mut page, ds) = example();
        let p = Point::new;
        for (i, (start, end, t)) in [
            (p(1000., 1000.), p(1200., 1000.), 10.),
            (p(995., 950.), p(995., 1050.), 10.),
            (p(1205., 950.), p(1205., 1050.), 10.),
        ]
        .into_iter()
        .enumerate()
        {
            page.primitives.push(native(
                i + 1,
                "A-WALL-BRICK",
                Shape::Polyline {
                    points: corners(start, end, t).to_vec(),
                    closed: true,
                    filled: true,
                },
            ));
        }
        page.walls[0].source_ids = vec![page.primitives[0].id.clone()];
        let mut check = ds.clone();
        select(&page, &mut check);
        assert_eq!(ds, check);
        page.placement_paint_ids = Some(page.walls[0].source_ids.clone());
        select(&page, &mut check);
        assert_eq!(check[0].status, WallStatus::Ready);
        assert_eq!(check[0].support_source_ids.len(), 3);
        page.primitives.pop();
        let mut check = ds.clone();
        select(&page, &mut check);
        assert_eq!(check, ds);
    }

    fn unlayered() -> (PageScan, Vec<WallDecision>) {
        let (mut page, ds) = outlined_example(0.);
        // Two gauges, each repeated. The upright faces meet both wide
        // horizontal strips without entering them.
        page.primitives.clear();
        for (i, w) in page.walls.iter_mut().enumerate() {
            if i < 2 {
                w.thickness = 8.;
                w.start.y += if i == 0 { -2. } else { 2. };
                w.end.y = w.start.y;
            }
            let [a, b, c, d] = corners(w.start, w.end, w.thickness);
            for (start, end) in [(a, b), (c, d)] {
                page.primitives.push(native(
                    page.primitives.len() + 1,
                    "",
                    Shape::Line { start, end },
                ));
            }
        }
        let p = Point::new;
        for x in [499., 593.] {
            page.primitives.push(native(
                page.primitives.len() + 1,
                "",
                Shape::Line {
                    start: p(x, 590.),
                    end: p(x, 595.),
                },
            ));
        }
        for (i, x) in [520., 545., 570.].into_iter().enumerate() {
            let center = p(x, 650.);
            let mut arc = native(
                1,
                "",
                Shape::Arc {
                    center,
                    radius: 17.,
                    start_angle: 0.,
                    sweep: std::f64::consts::FRAC_PI_2,
                },
            );
            arc.id = format!("pdf:p1:path:{}:subpath:1", i * 2 + 5);
            page.primitives.push(arc);
            let mut leaf = native(
                1,
                "",
                Shape::Line {
                    start: center,
                    end: p(x + 17., 650.),
                },
            );
            leaf.id = format!("pdf:p1:path:{}:subpath:1", i * 2 + 6);
            page.primitives.push(leaf);
        }
        for p in &mut page.primitives {
            p.layer = None;
        }
        (page, ds)
    }

    #[test]
    fn unlayered_path_needs_two_sections_and_independent_leaves() {
        let (mut page, ds) = unlayered();
        page.walls[0].source_ids.push("unrelated-furniture".into());
        let mut check = ds.clone();
        select(&page, &mut check);
        assert!(check.iter().all(|d| d.status == WallStatus::Ready));
        assert_eq!(
            check[0].placement_extent.as_ref().unwrap().source_ids.len(),
            2
        );
        for case in 0..5 {
            let (mut page, mut trial) = unlayered();
            match case {
                0 => {
                    page.primitives.pop();
                }
                1 => page.primitives[10].stroke_width = None,
                2 => page.primitives[11].id = "pdf:p1:path:5:subpath:2".into(),
                3 => {
                    page.primitives[9].shape = Shape::Line {
                        start: Point::new(515., 598.),
                        end: Point::new(550., 598.),
                    }
                }
                _ => {
                    if let Shape::Arc { center, .. } = &mut page.primitives[10].shape {
                        center.y -= 40.;
                    }
                }
            }
            select(&page, &mut trial);
            assert_eq!(trial, ds, "case {case}");
        }
    }
}
