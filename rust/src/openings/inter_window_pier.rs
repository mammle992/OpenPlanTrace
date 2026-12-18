//! A closed stud bay between two separate window casings can look exactly
//! like a two-rail pane. Remove that inference only with positive evidence
//! for the bay, both adjoining frames and no glazing entering the bay.
use crate::{model::*, placement::framed_stock::role};
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
};

type Sources<'a> = HashMap<&'a str, &'a Primitive>;

#[derive(Clone, Copy)]
enum Mark<'a> {
    Stud(&'a str, Point, Point),
    Face(&'a str, Point, Point),
    Glazing(&'a Primitive),
}

// Repeated inserts can yield thousands of strokes on the same CAD layer.
// Resolve ordinary names once, while respecting per-primitive overrides.
fn marks(primitives: &[Primitive]) -> Vec<Mark<'_>> {
    let mut layers = HashMap::new();
    let mut marks = Vec::new();
    for p in primitives {
        if !matches!(p.shape, Shape::Line { .. } | Shape::Polyline { .. }) {
            continue;
        }
        if p.layer_category_override.is_some() {
            if p.layer_kind() == LayerKind::Window {
                marks.push(Mark::Glazing(p));
            }
            continue;
        }
        let layer = p.layer_name();
        let (window, structural) = *layers
            .entry(layer)
            .or_insert_with(|| (p.layer_kind() == LayerKind::Window, role(layer)));
        if window {
            marks.push(Mark::Glazing(p));
        } else if let Shape::Line { start, end } = p.shape
            && let Some((group, stud)) = structural
        {
            marks.push(if stud {
                Mark::Stud(layer, start, end)
            } else {
                Mark::Face(group, start, end)
            });
        }
    }
    marks
}

pub(super) fn remove<'a>(
    primitives: &'a [Primitive],
    sources: &OnceCell<Sources<'a>>,
    walls: &HashMap<&str, &Wall>,
    openings: &mut Vec<Opening>,
) {
    let inferred = |o: &&Opening| o.evidence == OpeningEvidence::FiniteWindowAssembly;
    let count = openings.iter().filter(inferred).count();
    if count == 0
        || openings
            .iter()
            .filter(|o| o.evidence == OpeningEvidence::ExplicitWindowFrame)
            .take(2)
            .count()
            < 2
    {
        return;
    }
    // Bound the entire optional pass including polyline visits. A budget
    // overrun retains the original observations, never a partial result.
    let work = primitives.iter().fold(openings.len(), |n, p| {
        n.saturating_add(match &p.shape {
            Shape::Polyline { points, .. } => points.len().max(1),
            _ => 1,
        })
    });
    if count.saturating_mul(work) > 2_000_000 {
        return;
    }
    let marks = marks(primitives);
    if !marks.iter().any(|m| matches!(m, Mark::Stud(..))) {
        return;
    }
    let index = sources.get_or_init(|| primitives.iter().map(|p| (p.id.as_str(), p)).collect());
    let mut removed = HashSet::new();
    for o in openings.iter().filter(inferred) {
        if let Some(w) = walls.get(o.host_wall_id.as_str())
            && pier(o, w, openings, &marks, index).is_some()
        {
            removed.insert(o.id.clone());
        }
    }
    openings.retain(|o| !removed.contains(&o.id));
}

// Work in the wall's local frame. The x interval of the proposed pane is
// [0, length], even for vertical walls or reversed source strokes.
struct Axis {
    origin: Point,
    dir: Point,
    thickness: f64,
    eps: f64,
}
impl Axis {
    fn project(&self, p: Point) -> Point {
        let d = p - self.origin;
        Point::new(d.dot(self.dir), self.dir.cross(d))
    }

    fn rail(&self, p: &Primitive, from: f64, to: f64) -> Option<f64> {
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let [a, b] = [start, end].map(|q| self.project(q));
        ((a.x.min(b.x) - from).abs() <= self.eps
            && (a.x.max(b.x) - to).abs() <= self.eps
            && (a.y - b.y).abs() <= self.eps)
            .then_some((a.y + b.y) * 0.5)
    }

    // Derive the expected casing from four distinct, coextensive authored
    // rails. An isolated tick or an inferred neighbouring window won't do.
    fn casing<'a>(
        &self,
        edge: f64,
        outward: f64,
        host: &str,
        openings: &[Opening],
        index: &Sources<'a>,
    ) -> Option<(&'a str, [Point; 4])> {
        let mut found = None;
        for o in openings {
            if o.evidence != OpeningEvidence::ExplicitWindowFrame
                || o.host_wall_id != host
                || o.host_wall_ids.len() != 1
            {
                continue;
            }
            let [a, b] = [o.start, o.end].map(|p| self.project(p));
            let (lo, hi) = (a.x.min(b.x), a.x.max(b.x));
            let tip = if outward < 0. { hi } else { lo };
            let width = outward * (tip - edge) / self.thickness;
            if !(0.1..0.65).contains(&width) || a.y.abs().max(b.y.abs()) > self.eps {
                continue;
            }
            if found.is_some() || o.source_ids.len() != 4 {
                return None;
            }
            let layer = index.get(o.source_ids.first()?.as_str())?.layer_name();
            let mut ys = [0.; 4];
            for (y, id) in ys.iter_mut().zip(&o.source_ids) {
                let p = index.get(id.as_str())?;
                if p.layer_name() != layer || p.layer_kind() != LayerKind::Window {
                    return None;
                }
                *y = self.rail(p, lo, hi)?;
            }
            ys.sort_by(f64::total_cmp);
            if ys.windows(2).any(|v| v[1] - v[0] <= self.eps)
                || ys[1] >= 0.
                || ys[2] <= 0.
                || (-ys[0]).max(ys[3]) >= self.thickness * 0.5
            {
                return None;
            }
            found = Some((
                layer,
                [
                    Point::new(edge, ys[0]),
                    Point::new(tip, ys[0]),
                    Point::new(tip, ys[3]),
                    Point::new(edge, ys[3]),
                ],
            ));
        }
        found
    }

    fn matches(&self, points: &[Point], corners: &[Point; 4]) -> bool {
        points.len() == 5
            && points[0] == points[4]
            && (0..4).any(|i| {
                [1, 3].into_iter().any(|step| {
                    (0..4).all(|j| {
                        self.project(points[j])
                            .distance(corners[(i + j * step) % 4])
                            <= self.eps
                    })
                })
            })
    }
}

fn pier(
    o: &Opening,
    w: &Wall,
    openings: &[Opening],
    marks: &[Mark<'_>],
    index: &Sources<'_>,
) -> Option<()> {
    let t = w.thickness;
    let e = 0.02 * t;
    let length = o.start.distance(o.end);
    if w.body != BodyEvidence::ParallelFaces
        || w.curve.is_some()
        || t <= 0.
        || length < t * 0.5
        || o.source_ids.len() != 4
        || o.host_wall_ids.len() != 1
    {
        return None;
    }
    let axis = Axis {
        origin: o.start,
        dir: (o.end - o.start).unit(),
        thickness: t,
        eps: e,
    };
    let mut studs = [None; 2];
    let mut layer = None;
    for id in &o.source_ids {
        let p = index.get(id.as_str())?;
        if let Some(y) = axis.rail(p, 0., length) {
            if p.layer_category_override.is_some()
                || !(0.2..0.47).contains(&(y.abs() / t))
                || layer.is_some_and(|l| l != p.layer_name())
                || studs[usize::from(y > 0.)].replace(y).is_some()
            {
                return None;
            }
            layer = Some(p.layer_name());
        }
    }
    let stud_layer = layer?;
    let (group, true) = role(stud_layer)? else {
        return None;
    };
    let [low, high] = [studs[0]?, studs[1]?];
    let (glazing, before) = axis.casing(0., -1., &w.id, openings, index)?;
    let (other, after) = axis.casing(length, 1., &w.id, openings, index)?;
    if glazing != other || !glazing.starts_with(group) {
        return None;
    }
    let mut face = false;
    let mut caps = [false; 2];
    let mut jambs = [false; 2];
    for &mark in marks {
        match mark {
            Mark::Stud(layer, start, end) if layer == stud_layer => {
                let [a, b] = [start, end].map(|v| axis.project(v));
                for (i, x) in [0., length].into_iter().enumerate() {
                    caps[i] |= (a.x - x).abs().max((b.x - x).abs()) <= e
                        && (a.y.min(b.y) - low).abs() <= e
                        && (a.y.max(b.y) - high).abs() <= e;
                }
            }
            Mark::Face(prefix, start, end) if !face && prefix == group => {
                let [a, b] = [start, end].map(|v| axis.project(v));
                face = a.x.min(b.x) <= e
                    && a.x.max(b.x) >= length - e
                    && (a.y - b.y).abs() <= e
                    && (a.y.abs() - 0.5 * t).abs() <= e;
            }
            Mark::Glazing(p) => {
                if segment_iter(&p.shape).any(|(a, b)| {
                    let [a, b] = [a, b].map(|v| axis.project(v));
                    a.x.max(b.x) > e
                        && a.x.min(b.x) < length - e
                        && a.y.min(b.y) < 0.5 * t
                        && a.y.max(b.y) > -0.5 * t
                }) {
                    return None;
                }
                if p.layer_name() == glazing
                    && let Shape::Polyline {
                        points,
                        filled: false,
                        ..
                    } = &p.shape
                {
                    jambs[0] |= axis.matches(points, &before);
                    jambs[1] |= axis.matches(points, &after);
                }
            }
            _ => {}
        }
    }
    (face && caps == [true; 2] && jambs == [true; 2]).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pen(id: &str, layer: &str, shape: Shape) -> Primitive {
        Primitive {
            id: id.into(),
            layer: Some(format!("Floor|A-{layer}")),
            stroke_width: Some(0.25),
            layer_category_override: None,
            shape,
        }
    }

    fn fixture(length: f64, rotated: bool) -> (Wall, Vec<Primitive>, Vec<Opening>) {
        let xy = |x: f64, y: f64| {
            if rotated {
                Point::new(50. - y, 70. - x)
            } else {
                Point::new(x, y)
            }
        };
        let line = |a, b, c, d| Shape::Line {
            start: xy(a, b),
            end: xy(c, d),
        };
        let mut strokes = vec![
            pen("face", "Wall", line(-60., 5., length + 60., 5.)),
            pen("s1", "Stud", line(0., -3.5, length, -3.5)),
            pen("s2", "Stud", line(length, 3.5, 0., 3.5)),
            pen("c1", "Stud", line(0., 3.5, 0., -3.5)),
            pen("c2", "Stud", line(length, -3.5, length, 3.5)),
        ];
        let w = Wall {
            id: "host".into(),
            page: 1,
            start: xy(-60., 0.),
            end: xy(length + 60., 0.),
            thickness: 10.,
            source_ids: vec!["face".into()],
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: true,
        };
        let opening = |serial: usize, x1, x2, evidence, source_ids| Opening {
            id: format!("p1:opening:{serial}"),
            page: 1,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: w.id.clone(),
            host_wall_ids: vec![w.id.clone()],
            start: xy(x1, 0.),
            end: xy(x2, 0.),
            hinge: None,
            swing_observations: vec![],
            physical_jambs: None,
            evidence,
            source_ids,
            requires_review: true,
        };
        let mut observations = vec![opening(
            2,
            0.,
            length,
            OpeningEvidence::FiniteWindowAssembly,
            ["s1", "s2", "c1", "c2"].map(String::from).to_vec(),
        )];
        for (serial, x, step) in [(1, 0., -1.), (3, length, 1.)] {
            let tip = x + 3. * step;
            let end = x + 36. * step;
            let mut ids = vec![];
            for y in [-2.5, -1., 1., 2.5] {
                let id = format!("rail-{serial}-{y}");
                strokes.push(pen(&id, "Window", line(tip, y, end, y)));
                ids.push(id);
            }
            observations.push(opening(
                serial,
                end,
                tip,
                OpeningEvidence::ExplicitWindowFrame,
                ids,
            ));
            strokes.push(pen(
                &format!("jamb-{serial}"),
                "Window",
                Shape::Polyline {
                    points: vec![
                        xy(tip, -2.5),
                        xy(x, -2.5),
                        xy(x, 2.5),
                        xy(tip, 2.5),
                        xy(tip, -2.5),
                    ],
                    closed: false,
                    filled: false,
                },
            ));
        }
        (w, strokes, observations)
    }
    fn run(w: &Wall, strokes: &[Primitive], openings: &mut Vec<Opening>) {
        remove(
            strokes,
            &OnceCell::new(),
            &HashMap::from([(w.id.as_str(), w)]),
            openings,
        );
    }

    #[test]
    fn suppress_only_the_closed_bay_and_keep_original_frame_serials() {
        for (length, rotated) in [(8., false), (46., true)] {
            let (w, strokes, mut openings) = fixture(length, rotated);
            let frames = openings[1..].to_vec();
            run(&w, &strokes, &mut openings);
            assert_eq!(openings, frames);
            run(&w, &strokes, &mut openings);
            assert_eq!(openings, frames);
        }
    }

    #[test]
    fn incomplete_bay_or_frame_never_removes_a_pane() {
        let (w, strokes, observations) = fixture(20., false);
        for i in 0..strokes.len() {
            let mut partial = strokes.clone();
            partial.remove(i);
            let mut openings = observations.clone();
            run(&w, &partial, &mut openings);
            assert_eq!(openings, observations, "missing {}", strokes[i].id);
        }
    }

    #[test]
    fn preserve_glazed_intermediate_pane_and_mismatched_hosts() {
        let (w, mut strokes, mut openings) = fixture(20., false);
        strokes.push(pen(
            "glass",
            "Window",
            Shape::Line {
                start: Point::new(0., 0.),
                end: Point::new(20., 0.),
            },
        ));
        run(&w, &strokes, &mut openings);
        assert_eq!(openings.len(), 3);
        strokes.pop();
        openings[2].host_wall_id = "different".into();
        run(&w, &strokes, &mut openings);
        assert_eq!(openings.len(), 3);
    }
}
