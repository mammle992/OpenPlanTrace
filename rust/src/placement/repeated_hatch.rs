//! Full-width section hatching in flattened, unlayered vector plans. A single
//! observation can span an entire facade, including glazing. Only retain a
//! continuous train between two of its own uninterrupted source faces.
use super::{PlacementExtent, WallDecision, WallReason, WallStatus};
use crate::input::raster::PdfRoute;
use crate::model::{BodyEvidence, PageScan, Point, Primitive, Shape, Wall};

pub(super) mod corners;

#[derive(Clone, Copy)]
struct Segment<'a> {
    source: &'a Primitive,
    a: Point,
    b: Point,
}

fn native(p: &Primitive) -> bool {
    p.id.starts_with("pdf:")
        && !p.id.contains(":clip:")
        && p.layer.is_none()
        && p.layer_category_override.is_none()
}

#[derive(Clone, Copy)]
struct Mark<'a> {
    id: &'a str,
    at: f64,
    rising: bool,
}

struct Run<'a> {
    index: usize,
    t: f64,
    axis: Point,
    start: Point,
    end: Point,
    pitch: f64,
    faces: [&'a Primitive; 2],
    ids: Vec<&'a str>,
    // A train ends on any interruption of pitch, including across a pane.
    train: (bool, usize),
}

impl Run<'_> {
    fn distance(&self, p: Point) -> f64 {
        let x = (p - self.start).dot(self.axis);
        p.distance(self.start + self.axis * x.clamp(0., self.start.distance(self.end)))
    }

    fn nearby(&self, other: &Self) -> Option<f64> {
        let scale = self.t.max(other.t);
        if self.axis.dot(other.axis).abs() >= 0.01
            || self.t.min(other.t) < 0.6 * scale
            || (self.pitch - other.pitch).abs() > 0.025 * self.pitch
        {
            return None;
        }
        let distance = self
            .distance(other.start)
            .min(self.distance(other.end))
            .min(other.distance(self.start))
            .min(other.distance(self.end));
        // Local context only. Never bridge this distance or extend a placement.
        (distance < 20. * scale).then_some(distance / scale)
    }
}

fn evidence<'a>(
    index: usize,
    wall: &Wall,
    segments: &[Segment<'a>],
    masks: &[(Point, Point)],
    work: &mut usize,
) -> Option<Vec<Run<'a>>> {
    let t = wall.thickness;
    let length = wall.start.distance(wall.end);
    if wall.body != BodyEvidence::ParallelFaces
        || wall.curve.is_some()
        || wall.source_ids.len() > 16
        || t <= 0.
        || length < 5. * t
    {
        return None;
    }
    let axis = (wall.end - wall.start).unit();
    let project = |p: Point| Point::new((p - wall.start).dot(axis), axis.cross(p - wall.start));
    let eps = 0.016 * t;
    let half = 0.5 * t;
    let mut faces = [Vec::new(), Vec::new()];
    let mut marks = Vec::new();
    let mut blocks = Vec::new();
    *work = work.checked_sub(segments.len() + masks.len())?;
    for &(lo, hi) in masks {
        let a = project((lo + hi) * 0.5);
        let d = (hi - lo) * 0.5;
        let dx = axis.x.abs() * d.x + axis.y.abs() * d.y;
        let dy = axis.y.abs() * d.x + axis.x.abs() * d.y;
        if a.y.abs() < half + dy - eps {
            blocks.push((a.x - dx, a.x + dx));
        }
    }
    for seg in segments {
        let mut a = project(seg.a);
        let mut b = project(seg.b);
        if a.x > b.x {
            std::mem::swap(&mut a, &mut b);
        }
        if b.x < -eps
            || a.x > length + eps
            || a.y.min(b.y) > half + eps
            || a.y.max(b.y) < -half - eps
        {
            continue;
        }
        let p = seg.source;
        let dx = b.x - a.x;
        let dy = (b.y - a.y).abs();
        // Cross-jamb caps and internal rails are vetoes even when the source
        // did not produce an opening observation.
        if dx < eps && (dy - t).abs() < eps && (a.y + b.y).abs() < eps
            || dy < eps && a.y.abs() < 0.35 * t && dx > 1.5 * t
        {
            blocks.push((a.x, b.x));
            continue;
        }
        if !native(p)
            || p.stroke_width.is_some_and(|v| v <= 0. || v > 0.22 * t)
            || (a.y.abs() - half).abs() > eps
            || (b.y.abs() - half).abs() > eps
        {
            continue;
        }
        if dy <= eps && dx >= 5. * t && wall.source_ids.contains(&p.id) {
            faces[usize::from(a.y > 0.)].push((a.x.max(0.), b.x.min(length), p));
        } else if (dx - t).abs() <= eps
            && (dy - t).abs() <= eps
            && matches!(p.shape, Shape::Line { .. })
        {
            marks.push(Mark {
                id: &p.id,
                at: (a.x + b.x) * 0.5,
                rising: a.y < b.y,
            });
        }
    }
    if marks.len() < 5 || marks.len() > 4096 || faces.iter().any(|f| f.len() > 32 || f.is_empty()) {
        return None;
    }
    // Cross-hatch is two independent trains, never a denser apparent pitch.
    marks.sort_by(|a, b| a.rising.cmp(&b.rising).then_with(|| a.at.total_cmp(&b.at)));
    let mut sections: Vec<Run<'a>> = Vec::new();
    let mut i = 0;
    while i + 4 < marks.len() {
        let pitch = marks[i + 1].at - marks[i].at;
        if !(0.55 * t..=1.6 * t).contains(&pitch) || marks[i + 1].rising != marks[i].rising {
            i += 1;
            continue;
        }
        let mut j = i + 2;
        while j < marks.len()
            && marks[j].rising == marks[i].rising
            && (marks[j].at - marks[j - 1].at - pitch).abs() <= eps
        {
            j += 1;
        }
        if j - i >= 5 {
            for &(a, b, p) in &faces[0] {
                for &(c, d, q) in &faces[1] {
                    *work = work.checked_sub(j - i + blocks.len() + 1)?;
                    let (lo, hi) = (a.max(c), b.min(d));
                    if hi - lo < 5. * t {
                        continue;
                    }
                    let train = &marks[i..j];
                    let first = train.partition_point(|m| m.at - half < lo - eps);
                    let end = train.partition_point(|m| m.at + half <= hi + eps);
                    if first + 5 > end {
                        continue;
                    }
                    let train = &train[first..end];
                    // No extrapolation into an unhatched portion of a face.
                    // At a true termination only the last pitch may be clipped.
                    let mut left = (train[0].at - half).max(lo);
                    let mut right = (train.last()?.at + half).min(hi);
                    if left - lo <= pitch + eps {
                        left = lo;
                    }
                    if hi - right <= pitch + eps {
                        right = hi;
                    }
                    if right - left < 5. * t
                        || blocks
                            .iter()
                            .any(|&(x, y)| x < right - eps && y > left + eps)
                    {
                        continue;
                    }
                    if sections.len() == 32 {
                        return None;
                    }
                    sections.push(Run {
                        index,
                        t,
                        axis,
                        pitch: (train.last()?.at - train[0].at) / (train.len() - 1) as f64,
                        start: if left == 0. {
                            wall.start
                        } else {
                            wall.start + axis * left
                        },
                        end: if right == length {
                            wall.end
                        } else {
                            wall.start + axis * right
                        },
                        faces: [p, q],
                        ids: train.iter().map(|m| m.id).collect(),
                        train: (marks[i].rising, i),
                    });
                }
            }
        }
        i = j - 1;
    }
    sections.sort_by(|a, b| b.start.distance(b.end).total_cmp(&a.start.distance(a.end)));
    (!sections.is_empty()).then_some(sections)
}

// At a T return, one drawn face can stop and restart while the opposite face
// and both diagonals run straight through. Keep the longest placement intact.
// Authorize a separate extension only up to the next proven pair of faces.
fn continuations(
    wall: &Wall,
    runs: &[Run<'_>],
    segments: &[Segment<'_>],
    masks: &[(Point, Point)],
    decision: &WallDecision,
    work: &mut usize,
) -> Option<Vec<(Wall, Vec<String>)>> {
    let seed = runs.first()?;
    let t = seed.t;
    let tol = 0.001 * t;
    let axis = seed.axis;
    let twin = |a: &Run<'_>, b: &Run<'_>| {
        a.train.0 != b.train.0
            && a.start.distance(b.start) < tol
            && a.end.distance(b.end) < tol
            && a.faces.iter().zip(b.faces).all(|(x, y)| x.id == y.id)
            && (a.pitch - b.pitch).abs() < 0.025 * a.pitch
    };
    let Some(cross) = runs.iter().find(|r| twin(seed, r)) else {
        return Some(vec![]);
    };
    let mut out = Vec::new();
    for sign in [1., -1.] {
        let tip = |r: &Run<'_>| if sign > 0. { r.end } else { r.start };
        let base = |r: &Run<'_>| if sign > 0. { r.start } else { r.end };
        let mut prev = seed;
        let u = axis * sign;
        loop {
            let a = tip(prev);
            let mut choices = runs.iter().filter(|r| {
                let gap = u.dot(base(r) - a);
                r.train == seed.train
                    && gap > tol
                    && gap < t
                    && runs.iter().any(|s| s.train == cross.train && twin(r, s))
            });
            let Some(next) = choices.next() else { break };
            if choices.next().is_some() {
                break;
            }
            let b = base(next);
            let Some(side) = (0..2).find(|&j| prev.faces[j].id != next.faces[j].id) else {
                break;
            };
            // A polyline can leave the axis and return, reusing its ID on
            // disjoint segments. Only a single unbroken line can witness it.
            if prev.faces[1 - side].id != next.faces[1 - side].id
                || !matches!(prev.faces[1 - side].shape, Shape::Line { .. })
            {
                break;
            }
            let offset = if side == 0 { -t * 0.5 } else { t * 0.5 };
            let first = a + Point::new(-axis.y, axis.x) * offset;
            let last = first + (b - a);
            // Require the actual short, closing pen across the inside of the
            // junction. Never interpolate based on distance alone.
            *work = work.checked_sub(segments.len() + masks.len())?;
            let mut joint = None;
            let mut bridge = [Vec::new(), Vec::new()];
            for s in segments {
                let x = (s.a - a).dot(u);
                let y = (s.b - a).dot(u);
                if x.max(y) < -tol || x.min(y) > a.distance(b) + tol {
                    continue;
                }
                let h = (s.a - a).cross(u);
                let k = (s.b - a).cross(u);
                if native(s.source)
                    && matches!(s.source.shape, Shape::Line { .. })
                    && s.source
                        .stroke_width
                        .is_none_or(|v| v > 0. && v <= 0.22 * t)
                    && ((x - y).abs() - t).abs() <= 0.016 * t
                    && (h.min(k) + 0.5 * t).abs() <= 0.016 * t
                    && (h.max(k) - 0.5 * t).abs() <= 0.016 * t
                    && x.max(y) > tol
                    && x.min(y) < a.distance(b) - tol
                {
                    let ids = &mut bridge[usize::from((x - y) * (h - k) > 0.)];
                    if ids.len() >= 6 {
                        return None;
                    }
                    ids.push(&s.source.id);
                }
                if native(s.source)
                    && s.source
                        .stroke_width
                        .is_some_and(|p| p > 0. && p <= 0.22 * t)
                    && matches!(s.source.shape, Shape::Line { .. })
                    && ((s.a.distance(first) < tol && s.b.distance(last) < tol)
                        || (s.b.distance(first) < tol && s.a.distance(last) < tol))
                {
                    if joint.replace(&s.source.id).is_some() {
                        return None;
                    }
                } else if (x - y).abs() < tol
                    || ((s.a - s.b).cross(u).abs() < tol && (s.a - a).cross(u).abs() < 0.45 * t)
                {
                    if h.min(k) < 0.5 * t - tol && h.max(k) > -0.5 * t + tol {
                        return None;
                    }
                }
            }
            let Some(joint) = joint else { break };
            if bridge.iter().any(Vec::is_empty) {
                break;
            }
            for &(lo, hi) in masks {
                let d = (hi - lo) * 0.5;
                let c = (lo + hi) * 0.5 - a;
                let dx = u.x.abs() * d.x + u.y.abs() * d.y;
                let dy = u.x.abs() * d.y + u.y.abs() * d.x;
                if u.cross(c).abs() < 0.5 * t + dy
                    && u.dot(c) + dx > 0.
                    && u.dot(c) - dx < a.distance(b)
                {
                    return None;
                }
            }
            let mut body = wall.clone();
            body.start = a;
            body.end = tip(next);
            body.source_ids = next.faces.map(|p| p.id.clone()).to_vec();
            body.source_ids.push(joint.clone());
            // Bound the witness inventory and keep it local to this joint.
            let witnesses = [prev, next];
            if decision.support_source_ids.len() > 512
                || witnesses.iter().any(|r| r.ids.len() > 256)
            {
                break;
            }
            let mut proof = decision.support_source_ids.clone();
            proof.extend(body.source_ids.iter().cloned());
            proof.extend(bridge.into_iter().flatten().cloned());
            for r in witnesses {
                let other = runs.iter().find(|s| s.train == cross.train && twin(r, s))?;
                if other.ids.len() > 256 {
                    return None;
                }
                proof.extend(r.faces.map(|p| p.id.clone()));
                proof.extend(r.ids.iter().chain(&other.ids).map(|id| (*id).to_owned()));
            }
            out.push((body, proof));
            prev = next;
        }
    }
    Some(out)
}

#[cfg(test)]
fn select(page: &PageScan, decisions: &mut [WallDecision]) {
    select_version(page, decisions, &mut vec![], false);
}

pub(super) fn select_version(
    page: &PageScan,
    decisions: &mut [WallDecision],
    more: &mut Vec<(Wall, Vec<String>)>,
    extend: bool,
) {
    if page
        .pdf_input
        .as_ref()
        .is_none_or(|p| p.route == PdfRoute::Raster)
        || page.primitives.len() > 80_000
        || page.walls.len() != decisions.len()
        || page.walls.len() > 2048
    {
        return;
    }
    let mut segments = Vec::new();
    let mut masks = Vec::new();
    let mut arcs = Vec::new();
    for p in &page.primitives {
        match &p.shape {
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } if native(p)
                && (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() < 0.025
                && (start_angle * 2.).sin().abs() < 0.03 =>
            {
                arcs.push((*center, *radius, p.id.as_str()))
            }
            Shape::Image { min, max } => masks.push((*min, *max)),
            Shape::Polyline {
                points,
                filled: true,
                ..
            } if !points.is_empty() => {
                let (mut lo, mut hi) = (points[0], points[0]);
                for a in points {
                    lo.x = lo.x.min(a.x);
                    lo.y = lo.y.min(a.y);
                    hi.x = hi.x.max(a.x);
                    hi.y = hi.y.max(a.y);
                }
                masks.push((lo, hi));
            }
            Shape::Line { start, end } => segments.push(Segment {
                source: p,
                a: *start,
                b: *end,
            }),
            Shape::Polyline {
                points,
                closed,
                filled: false,
            } if points.len() >= 2 => {
                if segments.len() + points.len() > 100_000 {
                    return;
                }
                segments.extend(points.windows(2).map(|pair| Segment {
                    source: p,
                    a: pair[0],
                    b: pair[1],
                }));
                if *closed {
                    segments.push(Segment {
                        source: p,
                        a: points[points.len() - 1],
                        b: points[0],
                    });
                }
            }
            _ => {}
        }
    }
    if arcs.len() < 2 || arcs.len() > 512 {
        return;
    }
    let mut observations = Vec::new();
    let mut count = 0;
    let mut work = 8_000_000;
    for (index, (w, d)) in page.walls.iter().zip(decisions.iter()).enumerate() {
        if w.id != d.wall_id
            || d.status != WallStatus::Review
            || d.placement_extent.is_some()
            || !matches!(
                d.reason,
                WallReason::ConnectedWallNeedsReview
                    | WallReason::IsolatedWall
                    | WallReason::OverlappingWallAxes
            )
        {
            continue;
        }
        if let Some(sections) = evidence(index, w, &segments, &masks, &mut work) {
            count += sections.len();
            if count > 2048 {
                return;
            }
            observations.push(sections);
        }
    }
    if observations.len() < 3
        || !observations
            .iter()
            .flatten()
            .any(|r| r.faces.iter().all(|p| p.stroke_width.is_some()))
    {
        return;
    }
    // A short pier on either side of a window can corroborate the local
    // material family, even when only the longer peer is itself placed.
    for runs in &observations {
        let r = &runs[0];
        // Elevations and repeated detail strips can have the same hatch. Require
        // both an orthogonal plan family and independent door-scale quarter arcs.
        let Some((gap, peer)) = observations
            .iter()
            .flatten()
            .filter_map(|other| r.nearby(other).map(|d| (d, other)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
        else {
            continue;
        };
        let mut swings = arcs.iter().filter(|(p, radius, _)| {
            (4. * r.t..=10. * r.t).contains(radius)
                && (r.distance(*p) < 10. * radius || gap < 2. && peer.distance(*p) < 10. * radius)
        });
        let Some(&(first, radius, id)) = swings.next() else {
            continue;
        };
        let Some(&(_, _, second)) = swings.find(|(p, _, _)| p.distance(first) > radius) else {
            continue;
        };
        let d = &mut decisions[r.index];
        let mut faces = r.faces.map(|f| f.id.clone()).to_vec();
        faces.sort();
        faces.dedup();
        d.support_source_ids.extend(faces.iter().cloned());
        d.support_source_ids
            .extend(r.ids.iter().map(|id| (*id).to_owned()));
        d.support_source_ids
            .extend(peer.faces.map(|p| p.id.clone()));
        d.support_source_ids
            .extend(peer.ids.iter().map(|s| (*s).to_string()));
        d.support_source_ids
            .extend([id.to_owned(), second.to_owned()]);
        d.support_source_ids.sort();
        d.support_source_ids.dedup();
        d.placement_extent = Some(PlacementExtent {
            start: r.start,
            end: r.end,
            thickness: None,
            source_ids: faces,
        });
        d.status = WallStatus::Ready;
        d.reason = WallReason::HatchedWallFaces;
        if extend
            && runs.len() >= 4
            && let Some(rows) =
                continuations(&page.walls[r.index], runs, &segments, &masks, d, &mut work)
        {
            more.extend(rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    fn fixture(scale: f64, angle: f64) -> (PageScan, Vec<WallDecision>) {
        let (mut page, mut d) = crate::placement::painted_junctions::tests::fixture(0., 1., false);
        page.primitives.clear();
        page.rooms.clear();
        page.placement_paint_ids = Some(vec![]);
        let base = page.walls.remove(0);
        let template = d.remove(0);
        let axis = Point::new(angle.cos(), angle.sin());
        let normal = Point::new(-axis.y, axis.x);
        let at = |x: f64, y: f64| Point::new(1000., 1000.) + (axis * x + normal * y) * scale;
        let mut add = |shape: Shape| {
            let id = format!("pdf:p1:path:{}:subpath:1", page.primitives.len() + 1);
            page.primitives.push(Primitive {
                id: id.clone(),
                layer: None,
                layer_category_override: None,
                shape,
                stroke_width: Some(scale),
            });
            id
        };
        for i in 0..4 {
            let local = |x: f64, y: f64| match i {
                0 => at(x, y),
                1 => at(x, 110. + y),
                2 => at(y - 5., x + 5.),
                _ => at(y + 105., x + 5.),
            };
            let mut w = base.clone();
            w.id = format!("axis{i}");
            w.start = local(0., 0.);
            w.end = local(if i == 0 { 190. } else { 100. }, 0.);
            w.thickness = 10. * scale;
            w.body = BodyEvidence::ParallelFaces;
            w.source_ids = [-5., 5.]
                .into_iter()
                .map(|offset| {
                    add(Shape::Line {
                        start: local(0., offset),
                        end: local(if i == 0 { 190. } else { 100. }, offset),
                    })
                })
                .collect();
            // The first observation spans an unhatched window and second pier.
            for j in (0..10).chain(if i == 0 { 14..19 } else { 0..0 }) {
                add(Shape::Line {
                    start: local(10. * j as f64, -5.),
                    end: local(10. * j as f64 + 10., 5.),
                });
            }
            let mut decision = template.clone();
            decision.wall_id = w.id.clone();
            d.push(decision);
            page.walls.push(w);
        }
        for x in [10., 85.] {
            add(Shape::Arc {
                center: at(x, 50.),
                radius: 55. * scale,
                start_angle: 0.,
                sweep: FRAC_PI_2,
            });
        }
        page.pdf_input=Some(serde_json::from_value(serde_json::json!({
            "analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),"sourceImageIds":[],
            "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
        })).unwrap());
        (page, d)
    }

    #[test]
    fn crosshatch_can_continue_only_through_a_drawn_face_joint() {
        for (scale, angle) in [(1., 0.), (0.3, FRAC_PI_2), (4., -0.4)] {
            for variant in 0..8 {
                let (mut page, mut decisions) = fixture(scale, angle);
                let axis = (page.walls[0].end - page.walls[0].start).unit();
                let n = Point::new(-axis.y, axis.x);
                let origin = page.walls[0].start;
                let at = |x: f64, y: f64| origin + (axis * x + n * y) * scale;
                let line = |x, y, z, t| Shape::Line {
                    start: at(x, y),
                    end: at(z, t),
                };
                page.primitives[0].shape = line(0., -5., 100., -5.);
                let mut add = |shape| {
                    let mut p = page.primitives[1].clone();
                    let id = format!("pdf:p1:path:{}:subpath:1", page.primitives.len() + 1);
                    p.id = id.clone();
                    p.shape = shape;
                    page.primitives.push(p);
                    id
                };
                page.walls[0]
                    .source_ids
                    .push(add(line(105., -5., 190., -5.)));
                if variant != 1 {
                    add(line(105., -5., 100., -5.));
                }
                for j in 0..19 {
                    let x = j as f64 * 10.;
                    if (10..14).contains(&j) && !(variant == 2 && j == 10) {
                        add(line(x, -5., x + 10., 5.));
                    }
                    if variant != 3 {
                        add(line(x, 5., x + 10., -5.));
                    }
                }
                if variant == 4 {
                    add(line(102., -5., 102., 5.));
                }
                if variant == 6 {
                    add(line(100., -5., 100., 5.));
                    add(line(105., 5., 105., -5.));
                }
                if variant == 5 {
                    let c = at(102., 0.);
                    let d = Point::new(scale, scale);
                    add(Shape::Image {
                        min: c - d,
                        max: c + d,
                    });
                }
                if variant == 7 {
                    page.primitives[1].shape = Shape::Polyline {
                        points: vec![
                            at(0., 5.),
                            at(100., 5.),
                            at(102., 8.),
                            at(105., 5.),
                            at(190., 5.),
                        ],
                        filled: false,
                        closed: false,
                    };
                }
                let mut extra = vec![];
                let mut legacy = decisions.clone();
                select_version(&page, &mut legacy, &mut extra, false);
                assert!(extra.is_empty());
                select_version(&page, &mut decisions, &mut extra, true);
                assert_eq!(
                    extra.len(),
                    usize::from(variant == 0),
                    "angle {angle} variant {variant}"
                );
                if variant == 0 {
                    assert!(extra[0].0.start.distance(at(100., 0.)) < 1e-7);
                    assert!(extra[0].0.end.distance(at(190., 0.)) < 1e-7);
                    assert!(
                        decisions[0]
                            .placement_extent
                            .as_ref()
                            .unwrap()
                            .end
                            .distance(extra[0].0.start)
                            < 1e-7
                    );
                }
            }
        }
    }

    #[test]
    fn finite_hatch_stops_before_glazing_even_on_continuous_observed_rails() {
        for (scale, angle) in [(1., 0.), (0.1, FRAC_PI_2), (10., -0.4)] {
            let (page, mut d) = fixture(scale, angle);
            select(&page, &mut d);
            assert!(
                d.iter()
                    .all(|d| d.status == WallStatus::Ready
                        && d.reason == WallReason::HatchedWallFaces)
            );
            let e = d[0].placement_extent.as_ref().unwrap();
            assert!((e.start.distance(e.end) - 100. * scale).abs() < 1e-7);
            assert_eq!(e.source_ids, page.walls[0].source_ids);
            assert!(d[0].support_source_ids.contains(&page.primitives[11].id));
            assert!(!d[0].support_source_ids.contains(&page.primitives[12].id));
        }
    }

    #[test]
    fn another_layer_mask_or_pane_inside_the_train_vetoes_the_pier() {
        for variation in 0..5 {
            let (mut page, mut d) = fixture(1., 0.);
            let mut mark = page.primitives[0].clone();
            mark.id = "pdf:p1:path:extra:subpath:1".into();
            match variation {
                0 => page.primitives[0].layer = Some("Furniture".into()),
                1 => {
                    mark.shape = Shape::Image {
                        min: Point::new(1020., 996.),
                        max: Point::new(1030., 1004.),
                    }
                }
                2 => {
                    mark.shape = Shape::Line {
                        start: Point::new(1020., 995.),
                        end: Point::new(1020., 1005.),
                    }
                }
                3 => {
                    mark.shape = Shape::Line {
                        start: Point::new(1020., 1000.),
                        end: Point::new(1040., 1000.),
                    }
                }
                _ => page.walls[0].thickness = 11.,
            }
            // Only retain one train so rejection cannot fall back to a second pier.
            page.primitives.drain(12..17);
            page.primitives.push(mark);
            select(&page, &mut d);
            assert_eq!(d[0].status, WallStatus::Review, "variation {variation}");
            assert_eq!(d[1].status, WallStatus::Ready);
        }
    }

    #[test]
    fn short_verified_peer_can_support_a_return_but_remote_detail_cannot() {
        let (page, _) = fixture(1., 0.);
        let w = &page.walls[0];
        let segments: Vec<_> = page
            .primitives
            .iter()
            .filter_map(|p| match p.shape {
                Shape::Line { start, end } => Some(Segment {
                    source: p,
                    a: start,
                    b: end,
                }),
                _ => None,
            })
            .collect();
        let mut work = 200_000;
        let sections = evidence(0, w, &segments, &[], &mut work).unwrap();
        assert_eq!(sections.len(), 2);
        let mut arm = Run {
            index: 2,
            axis: Point::new(0., 1.),
            start: Point::new(1340., 1005.),
            end: Point::new(1340., 1105.),
            t: 10.,
            pitch: 10.,
            faces: sections[0].faces,
            ids: vec![],
            train: (false, 0),
        };
        assert!(arm.nearby(&sections[0]).is_none());
        assert!(arm.nearby(&sections[1]).is_some());
        arm.start.x += 200.;
        arm.end.x += 200.;
        assert!(sections.iter().all(|s| arm.nearby(s).is_none()));
    }

    #[test]
    fn no_elevations_or_isolated_details() {
        for variation in 0..3 {
            let (mut page, mut d) = fixture(1., 0.);
            match variation {
                0 => {
                    page.primitives.pop();
                }
                1 => {
                    for d in &mut d[2..] {
                        d.reason = WallReason::EnclosedAnnotation;
                    }
                }
                _ => {
                    for p in &mut page.primitives {
                        p.stroke_width = None;
                    }
                }
            }
            select(&page, &mut d);
            assert!(d.iter().all(|d| d.status == WallStatus::Review));
        }
    }
}
