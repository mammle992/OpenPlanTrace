//! Measure a complete window between the outer faces of two casings.
//! Glazing strokes alone span only the light. Require an independent stud
//! termination on each casing, four finite rails, and a unique host wall.
use crate::{model::*, placement::framed_stock::role};
use std::{cell::OnceCell, collections::HashMap};

type Sources<'a> = HashMap<&'a str, &'a Primitive>;
const MAX_WORK: usize = 2_000_000;

struct Axis<'a> {
    wall: &'a Wall,
    dir: Point,
    length: f64,
    group: &'a str,
    eps: f64,
}

impl<'a> Axis<'a> {
    fn new(wall: &'a Wall, index: &Sources<'a>) -> Option<Self> {
        if wall.curve.is_some()
            || wall.body != BodyEvidence::ParallelFaces
            || wall.thickness <= 0.
            || !(2..=8).contains(&wall.source_ids.len())
        {
            return None;
        }
        let mut group = None;
        for id in &wall.source_ids {
            let p = index.get(id.as_str())?;
            let (g, false) = role(p.layer_name())? else {
                return None;
            };
            if p.layer_category_override.is_some() || group.is_some_and(|x| x != g) {
                return None;
            }
            group = Some(g);
        }
        let d = wall.end - wall.start;
        Some(Self {
            wall,
            dir: d.unit(),
            length: d.norm(),
            group: group?,
            eps: wall.thickness * 0.02,
        })
    }
    fn project(&self, p: Point) -> Point {
        let v = p - self.wall.start;
        Point::new(v.dot(self.dir), self.dir.cross(v))
    }

    fn at(&self, x: f64) -> Point {
        self.wall.start + self.dir * x
    }

    // If the two jambs share an exact normal, they define the direction of
    // the frame more precisely than a long, quantized host. Keep the host
    // midpoint but intersect that direction with the actual jamb planes.
    // Projecting the furthest corners onto a tilted host could otherwise
    // extend the opening box into both flanking solids.
    fn endpoints(&self, left: &Casing<'_>, right: &Casing<'_>) -> (Point, Point) {
        let fallback = (self.at(left.x0), self.at(right.x1));
        let outer = |j: &Casing<'_>, x: f64| {
            let Shape::Polyline { points, .. } = &j.p.shape else {
                return None;
            };
            let mut corners = points[..4]
                .iter()
                .copied()
                .filter(|&p| (self.project(p).x - x).abs() <= self.eps);
            let (a, b) = (corners.next()?, corners.next()?);
            corners.next().is_none().then_some((a, b))
        };
        let (Some((a, b)), Some((c, d))) = (outer(left, left.x0), outer(right, right.x1)) else {
            return fallback;
        };
        let mut dir = Point::new(b.y - a.y, a.x - b.x).unit();
        if dir.dot(self.dir) < 0. {
            dir = dir * (-1.);
        }
        if dir.dot(self.dir) < 0.999999 || (d - c).dot(dir).abs() > 1e-8 {
            return fallback;
        }
        let mid = (fallback.0 + fallback.1) * 0.5;
        let project = |p: Point| mid + dir * (p - mid).dot(dir);
        let actual = (project(a), project(c));
        if actual
            .0
            .distance(fallback.0)
            .max(actual.1.distance(fallback.1))
            > self.eps
        {
            return fallback;
        }
        actual
    }

    fn casing<'b>(&self, p: &'b Primitive) -> Option<Casing<'b>> {
        let Shape::Polyline {
            points,
            filled: false,
            ..
        } = &p.shape
        else {
            return None;
        };
        let [a, b, c, d, end] = points.as_slice() else {
            return None;
        };
        if a != end || !p.layer_name().starts_with(self.group) {
            return None;
        }
        let pts = [a, b, c, d].map(|&v| self.project(v));
        let [x0, _, _, x1] = sorted(pts.map(|p| p.x));
        let [y0, _, _, y1] = sorted(pts.map(|p| p.y));
        let t = self.wall.thickness;
        if x0 < 0.
            || x1 > self.length
            || !(0.15..0.55).contains(&((x1 - x0) / t))
            || !(0.4..0.85).contains(&((y1 - y0) / t))
            || (y1 + y0).abs() > 0.16 * t
            || (-y0).max(y1) > 0.46 * t
        {
            return None;
        }
        let vertices = [
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ];
        if !(0..4).any(|start| {
            [1, 3].into_iter().any(|step| {
                pts.iter()
                    .enumerate()
                    .all(|(i, v)| v.distance(vertices[(start + i * step) % 4]) <= self.eps)
            })
        }) {
            return None;
        }
        Some(Casing { p, x0, x1, y0, y1 })
    }

    fn select<'b>(&self, marks: &[&'b Primitive]) -> Profile<'b> {
        let mut profile = Profile::default();
        let t = self.wall.thickness;
        for &p in marks {
            if p.layer_category_override.is_some() {
                continue;
            }
            if let Shape::Line { start, end } = p.shape {
                let [a, b] = [start, end].map(|v| self.project(v));
                if a.y.abs().max(b.y.abs()) > 0.49 * t
                    || a.x.min(b.x) < 0.
                    || a.x.max(b.x) > self.length
                {
                    continue;
                }
                if (a.y - b.y).abs() <= self.eps
                    && (a.x - b.x).abs() >= 2. * t
                    && p.layer_kind() == LayerKind::Window
                    && p.layer_name().starts_with(self.group)
                {
                    profile.rails.push((p, a, b));
                } else if (a.x - b.x).abs() <= self.eps
                    && (0.56..0.9).contains(&((a.y - b.y).abs() / t))
                    && role(p.layer_name()) == Some((self.group, true))
                {
                    profile.caps.push((p, a, b));
                }
            } else if let Some(c) = self.casing(p)
                && p.layer_kind() == LayerKind::Window
            {
                profile.casings.push(c);
            }
        }
        profile
    }

    fn between(
        &self,
        profile: &Profile<'_>,
        left: &Casing<'_>,
        right: &Casing<'_>,
    ) -> Option<Opening> {
        let e = self.eps;
        let t = self.wall.thickness;
        if right.x0 - left.x1 < 2. * t
            || right.p.layer_name() != left.p.layer_name()
            || (left.y0 - right.y0).abs() > e
            || (left.y1 - right.y1).abs() > e
            || ((left.x1 - left.x0) - (right.x1 - right.x0)).abs() > e
        {
            return None;
        }
        let mut rails = Vec::with_capacity(8);
        let mut ys = [0.; 4];
        for &(p, a, b) in &profile.rails {
            if a.x.min(b.x) >= right.x0 - e || a.x.max(b.x) <= left.x1 + e {
                continue;
            }
            if (a.x.min(b.x) - left.x1).abs() > e
                || (a.x.max(b.x) - right.x0).abs() > e
                || p.layer_name() != left.p.layer_name()
                || rails.len() >= 4
            {
                return None;
            }
            ys[rails.len()] = (a.y + b.y) * 0.5;
            rails.push(p.id.clone());
        }
        let ys = sorted(ys);
        if rails.len() != 4
            || ys.windows(2).any(|y| y[1] - y[0] < e)
            || ys[1] >= 0.
            || ys[2] <= 0.
            || [left, right]
                .iter()
                .any(|j| (ys[0] - j.y0).abs() > e || (ys[3] - j.y1).abs() > e)
        {
            return None;
        }
        rails.sort();
        rails.extend([left.p.id.clone(), right.p.id.clone()]);
        let mut prior: Option<(f64, f64)> = None;
        for (j, x) in [(left, left.x0), (right, right.x1)] {
            let mut cap = None;
            for &(p, a, b) in &profile.caps {
                if (a.x - x).abs().max((b.x - x).abs()) > e {
                    continue;
                }
                let (lo, hi) = (a.y.min(b.y), a.y.max(b.y));
                if lo > j.y0 + e || hi < j.y1 - e || ((lo + hi) - (j.y0 + j.y1)).abs() > 2. * e {
                    return None;
                }
                if let Some((c, d)) = cap {
                    // Coincident retraces are one pen, distinct caps are ambiguous.
                    if !((a == c && b == d) || (a == d && b == c)) {
                        return None;
                    }
                    continue;
                }
                if prior.is_some_and(|(u, v)| (lo - u).abs() > e || (hi - v).abs() > e) {
                    return None;
                }
                prior = Some((lo, hi));
                cap = Some((a, b));
                rails.push(p.id.clone());
            }
            cap?;
        }
        let (start, end) = self.endpoints(left, right);
        Some(Opening {
            id: String::new(),
            page: self.wall.page,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: self.wall.id.clone(),
            host_wall_ids: vec![self.wall.id.clone()],
            start,
            end,
            source_ids: rails,
            evidence: OpeningEvidence::ExplicitWindowFrame,
            requires_review: true,
            physical_jambs: None,
            hinge: None,
            swing_observations: vec![],
        })
    }
}

fn sorted(mut values: [f64; 4]) -> [f64; 4] {
    values.sort_by(f64::total_cmp);
    values
}

struct Casing<'a> {
    p: &'a Primitive,
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
}
#[derive(Default)]
struct Profile<'a> {
    casings: Vec<Casing<'a>>,
    rails: Vec<(&'a Primitive, Point, Point)>,
    caps: Vec<(&'a Primitive, Point, Point)>,
}

/// Reproject the complete receipt before accepting a placement association.
/// The first four IDs identify the original rails, followed by the two
/// casings and the two independent stud caps in host order.
pub(crate) fn measured(o: &Opening, sources: &Sources<'_>, w: &Wall) -> bool {
    if o.kind != OpeningKind::Window
        || o.evidence != OpeningEvidence::ExplicitWindowFrame
        || o.source_ids.len() != 8
        || o.host_wall_id != w.id
        || o.host_wall_ids.as_slice() != std::slice::from_ref(&w.id)
        || o.page != w.page
        || !o.requires_review
    {
        return false;
    }
    let Some(axis) = Axis::new(w, sources) else {
        return false;
    };
    let Some(marks) = o
        .source_ids
        .iter()
        .map(|id| sources.get(id.as_str()).copied())
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let profile = axis.select(&marks);
    let [left, right] = profile.casings.as_slice() else {
        return false;
    };
    let Some(p) = axis.between(&profile, left, right) else {
        return false;
    };
    p.source_ids == o.source_ids
        && ((p.start == o.start && p.end == o.end) || (p.start == o.end && p.end == o.start))
}

/// A slightly skew observational axis projects the two corners of a square
/// jamb to different stations. After measured(), use the placed axis to
/// require that both actual outer corners meet the very same end plane.
pub(crate) fn at_casing(o: &Opening, sources: &Sources<'_>, at: Point, away: Point) -> bool {
    if o.source_ids.len() != 8
        || (away.norm() - 1.).abs() > 1e-6
        || ((o.start + o.end) * 0.5 - at).dot(away) >= 0.
    {
        return false;
    }
    o.source_ids[4..6].iter().any(|id| {
        let Some(Primitive {
            shape:
                Shape::Polyline {
                    points,
                    filled: false,
                    ..
                },
            ..
        }) = sources.get(id.as_str()).copied()
        else {
            return false;
        };
        let [a, b, c, d, end] = points.as_slice() else {
            return false;
        };
        if a != end {
            return false;
        }
        let offsets = [a, b, c, d].map(|&v| v - at);
        let [_, second, third, last] = sorted(offsets.map(|v| v.dot(away)));
        second < -1e-6
            && third.abs() <= 1e-6
            && last.abs() <= 1e-6
            && offsets
                .iter()
                .any(|v| v.dot(away).abs() <= 1e-6 && v.cross(away) < 0.)
            && offsets
                .iter()
                .any(|v| v.dot(away).abs() <= 1e-6 && v.cross(away) > 0.)
    })
}

fn conflicts(a: &Opening, b: &Opening, t: f64) -> bool {
    let u = (a.end - a.start).unit();
    let [p, q] = [b.start, b.end].map(|v| v - a.start);
    p.dot(u).min(q.dot(u)) < a.start.distance(a.end)
        && p.dot(u).max(q.dot(u)) > 0.
        && u.cross(p).min(u.cross(q)) < t * 0.5
        && u.cross(p).max(u.cross(q)) > -t * 0.5
}

pub(super) fn expand<'a>(
    primitives: &'a [Primitive],
    sources: &OnceCell<Sources<'a>>,
    walls: &HashMap<&str, &Wall>,
    out: &mut Vec<Opening>,
) {
    if walls.is_empty() {
        return;
    }
    // Cache authored layer roles. On unlayered scans no source index or
    // per-wall profile is needed, even when there are many primitives.
    let mut layers = HashMap::new();
    let mut marks = vec![];
    let (mut studs, mut casings) = (0usize, 0usize);
    for p in primitives {
        if p.layer_category_override.is_some() || p.layer.is_none() {
            continue;
        }
        let layer = p.layer_name();
        let (window, stud) = *layers.entry(layer).or_insert_with(|| {
            (
                p.layer_kind() == LayerKind::Window,
                role(layer).is_some_and(|(_, s)| s),
            )
        });
        match &p.shape {
            Shape::Line { .. } if window || stud => studs += usize::from(stud),
            Shape::Polyline {
                points,
                filled: false,
                ..
            } if window && points.len() == 5 => casings += 1,
            _ => continue,
        }
        marks.push(p);
        if marks.len().saturating_mul(walls.len()) > MAX_WORK {
            return;
        }
    }
    if studs < 2 || casings < 2 {
        return;
    }
    let index = sources.get_or_init(|| primitives.iter().map(|p| (p.id.as_str(), p)).collect());
    let mut work = MAX_WORK;
    let mut proposals = vec![];
    let mut ordered = walls.values().copied().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|w| &w.id);
    for w in ordered {
        let Some(axis) = Axis::new(w, index) else {
            continue;
        };
        let Some(left) = work.checked_sub(marks.len()) else {
            return;
        };
        work = left;
        let mut profile = axis.select(&marks);
        profile.casings.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        for pair in profile.casings.windows(2) {
            let cost = profile.rails.len().saturating_add(2 * profile.caps.len());
            let Some(left) = work.checked_sub(cost) else {
                return;
            };
            work = left;
            if let Some(candidate) = axis.between(&profile, &pair[0], &pair[1]) {
                proposals.push((candidate, w.thickness));
            }
        }
    }
    if proposals
        .len()
        .saturating_mul(proposals.len().saturating_add(out.len()))
        > work
    {
        return;
    }
    let mut serial = 0;
    for (i, (candidate, t)) in proposals.iter().enumerate() {
        if proposals.iter().enumerate().any(|(j, (other, u))| {
            i != j && (conflicts(candidate, other, *t) || conflicts(other, candidate, *u))
        }) {
            continue;
        }
        let mut owner = None;
        let mut blocked = false;
        for (j, o) in out.iter().enumerate() {
            if !conflicts(candidate, o, *t) {
                continue;
            }
            if o.evidence == OpeningEvidence::ExplicitWindowFrame
                && o.host_wall_id == candidate.host_wall_id
                && o.source_ids == candidate.source_ids[..4]
                && owner.is_none()
            {
                owner = Some(j);
            } else {
                blocked = true;
                break;
            }
        }
        if blocked {
            continue;
        }
        let mut full = candidate.clone();
        if let Some(j) = owner {
            let original = &out[j];
            full.id = original.id.clone();
            if (full.end - full.start).dot(original.end - original.start) < 0. {
                std::mem::swap(&mut full.start, &mut full.end);
            }
            out[j] = full;
        } else {
            serial += 1;
            full.id = format!("p{}:stud-window:{serial}", full.page);
            out.push(full);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Vec<Primitive>, Wall, Opening) {
        let xy = |x, y| Point::new(100. - y, x);
        let stroke = |id: &str, layer: &str, shape: Shape| Primitive {
            id: id.into(),
            layer: Some(format!("Floor|A-{layer}")),
            shape,
            stroke_width: Some(0.25),
            layer_category_override: None,
        };
        let line = |id: &str, layer: &str, a, b, c, d| {
            stroke(
                id,
                layer,
                Shape::Line {
                    start: xy(a, b),
                    end: xy(c, d),
                },
            )
        };
        let mut marks = vec![
            line("lo", "Wall", 0., -5., 100., -5.),
            line("hi", "Wall", 100., 5., 0., 5.),
            line("cap1", "Stud", 25., -3.5, 25., 3.5),
            line("cap2", "Stud", 75., 3.5, 75., -3.5),
        ];
        for (id, x, y) in [("left", 25., 28.), ("right", 75., 72.)] {
            marks.push(stroke(
                id,
                "Window",
                Shape::Polyline {
                    points: vec![
                        xy(x, -2.5),
                        xy(x, 2.5),
                        xy(y, 2.5),
                        xy(y, -2.5),
                        xy(x, -2.5),
                    ],
                    closed: false,
                    filled: false,
                },
            ));
        }
        for (id, y) in [("a", -2.5), ("b", -1.), ("c", 1.), ("d", 2.5)] {
            marks.push(line(id, "Window", 72., y, 28., y));
        }
        let wall = Wall {
            id: "axis".into(),
            page: 1,
            start: xy(0., 0.),
            end: xy(100., 0.),
            thickness: 10.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["lo".into(), "hi".into()],
            requires_review: true,
        };
        let o = Opening {
            id: "p1:opening:9".into(),
            page: 1,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: wall.id.clone(),
            host_wall_ids: vec![wall.id.clone()],
            start: xy(72., 0.),
            end: xy(28., 0.),
            source_ids: ["a", "b", "c", "d"].map(String::from).to_vec(),
            evidence: OpeningEvidence::ExplicitWindowFrame,
            requires_review: true,
            physical_jambs: None,
            hinge: None,
            swing_observations: vec![],
        };
        (marks, wall, o)
    }

    fn apply(marks: &[Primitive], wall: &Wall, out: &mut Vec<Opening>) {
        let walls = HashMap::from([(wall.id.as_str(), wall)]);
        expand(marks, &OnceCell::new(), &walls, out);
    }

    #[test]
    fn preserves_direction_and_id_and_reprojects_every_source() {
        let (marks, wall, o) = fixture();
        let mut out = vec![o.clone()];
        apply(&marks, &wall, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, o.id);
        assert_eq!(out[0].start, Point::new(100., 75.));
        assert_eq!(out[0].end, Point::new(100., 25.));
        let index = marks.iter().map(|p| (p.id.as_str(), p)).collect();
        assert!(measured(&out[0], &index, &wall));
        let mut changed = out[0].clone();
        changed.end.y -= 0.001;
        assert!(!measured(&changed, &index, &wall));
        for i in 0..marks.len() {
            let mut partial = marks.clone();
            partial.remove(i);
            let mut fallback = vec![o.clone()];
            apply(&partial, &wall, &mut fallback);
            assert_eq!(fallback, [o.clone()], "missing {}", marks[i].id);
            let partial_index = partial.iter().map(|p| (p.id.as_str(), p)).collect();
            assert!(!measured(&out[0], &partial_index, &wall));
        }
    }

    #[test]
    fn recovers_quantized_frame_with_unique_observational_host_only() {
        let (marks, mut wall, _) = fixture();
        wall.end.x += 0.04;
        let mut out = vec![];
        apply(&marks, &wall, &mut out);
        assert_eq!(out.len(), 1);
        let index = marks.iter().map(|p| (p.id.as_str(), p)).collect();
        assert!(measured(&out[0], &index, &wall));
        let away = Point::new(0., -1.);
        assert_eq!(out[0].start.y, 25.);
        assert_eq!(out[0].end.y, 75.);
        assert_eq!(out[0].start.x, out[0].end.x);
        assert!(at_casing(&out[0], &index, Point::new(100., 25.), away));
        assert!(!at_casing(&out[0], &index, Point::new(100., 25.001), away));
        assert!(!at_casing(&out[0], &index, Point::new(100., 28.), away));
        assert!(!at_casing(&out[0], &index, Point::new(100., 75.), away));
        let saved = out.clone();
        apply(&marks, &wall, &mut out);
        assert_eq!(out, saved);
        let mut other = wall.clone();
        other.id = "second".into();
        let walls = HashMap::from([(wall.id.as_str(), &wall), (other.id.as_str(), &other)]);
        let mut out = vec![];
        expand(&marks, &OnceCell::new(), &walls, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn neighboring_door_competing_rail_or_unrelated_stud_blocks_expansion() {
        let (mut marks, wall, o) = fixture();
        let mut door = o.clone();
        door.id = "door".into();
        door.kind = OpeningKind::Door;
        door.start.y = 22.;
        door.end.y = 26.;
        let mut out = vec![o.clone(), door.clone()];
        apply(&marks, &wall, &mut out);
        assert_eq!(out, [o.clone(), door]);
        let mut other = marks.last().unwrap().clone();
        other.id = "fifth".into();
        marks.push(other);
        let mut out = vec![o.clone()];
        apply(&marks, &wall, &mut out);
        assert_eq!(out, [o.clone()]);
        marks.pop();
        marks[2].layer = Some("Other|A-Stud".into());
        apply(&marks, &wall, &mut out);
        assert_eq!(out, [o]);
    }
}
