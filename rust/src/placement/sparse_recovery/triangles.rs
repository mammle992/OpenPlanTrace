//! Some CAD exports split each filled wall rectangle across its diagonal.
//! Use only fully visible pairs. Missing stock may corroborate a run but
//! is never included in a placement.
use super::{BodyEvidence, PageScan, Point, Primitive, Shape, Wall};
use crate::model::LayerKind;
use std::collections::HashSet;

#[derive(Clone, Copy)]
struct Half<'a> {
    source: usize,
    ink: &'a str,
    layer: Option<&'a str>,
    elbow: Point,
    long: Point,
    short: Point,
}

impl<'a> Half<'a> {
    fn read(source: usize, p: &'a Primitive) -> Option<Self> {
        let (_, ink) = p.id.rsplit_once(":opt:sampled-rgb:")?;
        if !p.id.starts_with("pdf:")
            || ink.len() != 48
            || !ink.bytes().all(|c| c.is_ascii_hexdigit())
            || !matches!(p.layer_kind(), LayerKind::Unknown | LayerKind::Wall)
        {
            return None;
        }
        let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
        else {
            return None;
        };
        if !(points.len() == 3 || points.len() == 4 && points.first() == points.last())
            || !points.iter().all(|p| p.finite())
        {
            return None;
        }
        for i in 0..3 {
            let elbow = points[i];
            let mut long = points[(i + 1) % 3];
            let mut short = points[(i + 2) % 3];
            if long.distance(elbow) < short.distance(elbow) {
                std::mem::swap(&mut long, &mut short);
            }
            let t = elbow.distance(short);
            let length = elbow.distance(long);
            if t >= 1.
                && (4.0..=120.).contains(&(length / t))
                && (short - elbow).dot(long - elbow).abs() <= t * t * 1e-5
            {
                return Some(Self {
                    source,
                    ink,
                    layer: p.layer.as_deref(),
                    elbow,
                    long,
                    short,
                });
            }
        }
        None
    }

    fn complement(self, b: Self) -> bool {
        let eps = self.elbow.distance(self.short) * 1e-6;
        self.ink == b.ink
            && self.layer == b.layer
            && self.long.distance(b.short) <= eps
            && self.short.distance(b.long) <= eps
            && (self.long + self.short - self.elbow).distance(b.elbow) <= eps
    }
}

#[derive(Clone, Copy)]
struct Body<'a> {
    sources: [usize; 2],
    ink: &'a str,
    layer: Option<&'a str>,
    start: Point,
    end: Point,
    axis: Point,
    t: f64,
    length: f64,
}

fn bodies<'a>(primitives: &'a [Primitive], visible: &[String]) -> Vec<Body<'a>> {
    let ids: HashSet<_> = visible.iter().map(String::as_str).collect();
    let halves = primitives
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            if !ids.contains(p.id.as_str()) {
                return None;
            }
            Half::read(i, p)
        })
        .take(1025)
        .collect::<Vec<_>>();
    if halves.len() > 1024 {
        return vec![];
    }
    // Reject ambiguous diagonals, including duplicated triangles.
    let mates = halves
        .iter()
        .map(|a| {
            let mut hits = halves.iter().enumerate().filter(|(_, b)| a.complement(**b));
            let (j, _) = hits.next()?;
            hits.next().is_none().then_some(j)
        })
        .collect::<Vec<_>>();
    let mut out = vec![];
    for (i, &a) in halves.iter().enumerate() {
        let Some(j) = mates[i] else { continue };
        if j <= i || mates[j] != Some(i) {
            continue;
        }
        let start = (a.elbow + a.short) * 0.5;
        let end = (a.long + halves[j].elbow) * 0.5;
        out.push(Body {
            sources: [a.source, halves[j].source],
            ink: a.ink,
            layer: a.layer,
            start,
            end,
            axis: (end - start).unit(),
            length: start.distance(end),
            t: a.short.distance(a.elbow),
        });
    }
    out
}

impl Body<'_> {
    // A full-width butt joint. A corner merely grazing a side cannot
    // provide a return. This works in the local axis even on rotated plans.
    fn butt(self, end: Point, side: Self) -> bool {
        let d = end - side.start;
        let along = d.dot(side.axis);
        self.axis.dot(side.axis).abs() < 1e-5
            && (d.cross(side.axis).abs() - 0.5 * side.t).abs() < 0.01 * self.t
            && along.min(side.length - along) >= 0.48 * self.t
            && ((self.start + self.end) * 0.5 - side.start).cross(side.axis) * d.cross(side.axis)
                > 0.
    }

    fn aligned_gap(self, b: Self) -> Option<f64> {
        if self.axis.cross(b.axis).abs() > 1e-5
            || (b.start - self.start).cross(self.axis).abs() > self.t * 0.04
        {
            return None;
        }
        let a = (b.start - self.start).dot(self.axis);
        let z = (b.end - self.start).dot(self.axis);
        let gap = (a.min(z) - self.length).max(-a.max(z));
        Some(gap / self.t.max(b.t))
    }

    // A translated PDF path and a path authored in page coordinates
    // may land a few ULPs apart after decoding f32 operands. Trim only
    // the butt end to the actual face. Never move a jamb outward.
    fn trim_butt(self, end: Point, side: Self) -> Point {
        if !self.butt(end, side) {
            return end;
        }
        let depth = 0.5 * side.t - (end - side.start).cross(side.axis).abs()
            + 0.5 * self.t * self.axis.dot(side.axis).abs();
        let tol = (end.x.abs().max(end.y.abs()) * f64::from(f32::EPSILON)).min(1e-4);
        if depth <= 0. || depth > tol {
            return end;
        }
        let inward = ((self.start + self.end) * 0.5 - end).unit();
        end + inward * (depth / inward.cross(side.axis).abs())
    }
}

#[derive(Default)]
struct Links {
    adjacent: Vec<usize>,
    returns: Vec<usize>,
    opening: bool,
    tee: bool,
}

fn network(bodies: &[Body<'_>]) -> Vec<Links> {
    let mut graph = (0..bodies.len())
        .map(|_| Links::default())
        .collect::<Vec<_>>();
    for (i, &a) in bodies.iter().enumerate() {
        for (j, &b) in bodies.iter().enumerate() {
            if i == j || a.ink != b.ink || a.layer != b.layer {
                continue;
            }
            let same = a.t.min(b.t) >= 0.93 * a.t.max(b.t);
            if same && let Some(gap) = a.aligned_gap(b) {
                // Only a narrow crossing or a plausible opening can relate
                // disjoint bodies. A transverse cap breaks the latter run.
                if (0.4..=1.1).contains(&gap) || (2.25..=12.).contains(&gap) {
                    graph[i].adjacent.push(j);
                }
                continue;
            }
            if a.t.min(b.t) < 0.44 * a.t.max(b.t) {
                continue;
            }
            let end = [a.start, a.end].into_iter().find(|&p| a.butt(p, b));
            if end.is_none() && !b.butt(b.start, a) && !b.butt(b.end, a) {
                continue;
            }
            graph[i].returns.push(j);
            if same {
                graph[i].adjacent.push(j);
                if let Some(p) = end {
                    let position = (p - b.start).dot(b.axis);
                    graph[i].tee |= position.min(b.length - position) > a.t * 2.;
                }
            }
        }
    }
    // Two separate diagrams can have coincident axes. Do not associate
    // runs across an apparent opening closed off by a transverse wall.
    let caps = bodies
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            [a.start, a.end].map(|p| graph[i].returns.iter().any(|&j| a.butt(p, bodies[j])))
        })
        .collect::<Vec<_>>();
    for (i, g) in graph.iter_mut().enumerate() {
        let a = bodies[i];
        g.opening = false;
        g.adjacent.retain(|&j| {
            let b = bodies[j];
            if a.aligned_gap(b).is_some_and(|gap| gap >= 2.25) {
                let toward =
                    |u: Body<'_>, v: Body<'_>| usize::from((v.start - u.start).dot(u.axis) > 0.);
                if caps[i][toward(a, b)] || caps[j][toward(b, a)] {
                    return false;
                }
                g.opening = true;
            }
            true
        });
    }
    graph
}

fn structural(bodies: &[Body<'_>], graph: &[Links]) -> Vec<bool> {
    let mut seen = vec![false; bodies.len()];
    let mut keep = seen.clone();
    for seed in 0..bodies.len() {
        if seen[seed] {
            continue;
        }
        let mut stack = vec![seed];
        let mut group = vec![];
        while let Some(i) = stack.pop() {
            if seen[i] {
                continue;
            }
            seen[i] = true;
            group.push(i);
            stack.extend(graph[i].adjacent.iter().copied().filter(|&j| !seen[j]));
        }
        // Require an interrupted plan-scale network with a partition
        // meeting a wall away from its ends. Plain boxes and tables fail.
        if group.len() < 4
            || !group.iter().any(|&i| graph[i].opening)
            || !group.iter().any(|&i| graph[i].tee)
        {
            continue;
        }
        let mut long = group
            .iter()
            .map(|&i| bodies[i])
            .filter(|b| b.length >= 15. * b.t);
        let Some(first) = long.next() else { continue };
        if !long.any(|b| first.axis.dot(b.axis).abs() < 1e-5) {
            continue;
        }
        for i in group {
            keep[i] = !graph[i].returns.is_empty() || graph[i].adjacent.len() >= 2;
        }
    }
    keep
}

pub(super) fn recover(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    let Some(visible) = page.placement_polygon_paint_ids.as_deref() else {
        return vec![];
    };
    let strips = bodies(&page.primitives, visible);
    let links = network(&strips);
    let keep = structural(&strips, &links);
    let mut rows = vec![];
    for (i, &b) in strips.iter().enumerate() {
        if !keep[i] {
            continue;
        }
        let ids = |s: Body<'_>| s.sources.map(|id| page.primitives[id].id.clone());
        let support = links[i]
            .returns
            .iter()
            .chain(&links[i].adjacent)
            .take(4)
            .flat_map(|&j| ids(strips[j]))
            .collect();
        let mut start = b.start;
        let mut end = b.end;
        for &j in &links[i].returns {
            if keep[j] {
                start = b.trim_butt(start, strips[j]);
                end = b.trim_butt(end, strips[j]);
            }
        }
        rows.push((
            Wall {
                id: String::new(),
                page: page.page_number,
                start,
                end,
                thickness: b.t,
                body: BodyEvidence::FilledBody,
                curve: None,
                source_ids: ids(b).to_vec(),
                requires_review: true,
            },
            support,
        ));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(x: f64, y: f64, w: f64, h: f64) -> [Primitive; 2] {
        // Rotate the drawing away from both page axes.
        let p = |x, y| Point::new(0.8 * x - 0.6 * y + 150., 0.6 * x + 0.8 * y + 70.);
        let [a, b, c, d] = [p(x, y), p(x + w, y), p(x + w, y + h), p(x, y + h)];
        [vec![a, b, c, a], vec![d, c, a]].map(|points| Primitive {
            id: String::new(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Polyline {
                points,
                closed: true,
                filled: true,
            },
        })
    }

    fn identify(paths: &mut [Primitive]) -> Vec<String> {
        paths
            .iter_mut()
            .enumerate()
            .map(|(i, p)| {
                p.id = format!("pdf:p1:path:{}:subpath:1:opt:sampled-rgb:{:048x}", i + 1, 0);
                p.id.clone()
            })
            .collect()
    }

    #[test]
    fn requires_visible_unique_complements_of_one_paint() {
        let mut paths = draw(1., 1., 30., 2.).to_vec();
        let ids = identify(&mut paths);
        assert_eq!(bodies(&paths, &ids).len(), 1);
        assert!(bodies(&paths, &ids[..1]).is_empty());
        paths[0].id.pop();
        paths[0].id.push('1');
        let ids = paths.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert!(bodies(&paths, &ids).is_empty());
        paths.push(paths[1].clone());
        let ids = identify(&mut paths);
        assert!(bodies(&paths, &ids).is_empty());
    }

    #[test]
    fn trim_subpoint_butt_only_inward() {
        for depth in [-0.000004, 0., 0.000004, 0.01] {
            let mut paths = [draw(0., 0., 70., 2.), draw(12., 2. - depth, 2., 52.)].concat();
            let ids = identify(&mut paths);
            let runs = bodies(&paths, &ids);
            let [a, b] = [runs[0], runs[1]];
            let p = [b.start, b.end]
                .into_iter()
                .find(|&p| b.butt(p, a))
                .unwrap();
            let new = b.trim_butt(p, a);
            let expected = if depth > 0. && depth < 1e-4 {
                depth
            } else {
                0.
            };
            assert!((new.distance(p) - expected).abs() < 1e-9);
            assert!(new.distance((b.start + b.end) * 0.5) <= b.length * 0.5 + 1e-9);
        }
    }

    #[test]
    fn interrupted_plan_has_two_jambs_without_a_bridge() {
        let mut paths = [
            draw(0., 0., 60., 2.),
            draw(70., 0., 40., 2.),
            draw(0., 2., 2., 50.),
            draw(108., 2., 2., 50.),
            draw(34., 2., 2., 45.),
            // A remote closed box and two isolated bars of matching ink.
            draw(10., 90., 90., 2.),
            draw(10., 92., 2., 40.),
            draw(98., 92., 2., 40.),
            draw(10., 132., 90., 2.),
            draw(200., 0., 40., 2.),
            draw(246., 0., 40., 2.),
        ]
        .concat();
        paths.reverse();
        let ids = identify(&mut paths);
        let runs = bodies(&paths, &ids);
        let keep = structural(&runs, &network(&runs));
        let picked = runs
            .iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(r, _)| r)
            .collect::<Vec<_>>();
        assert_eq!(picked.len(), 5);
        assert!((picked[3].aligned_gap(*picked[4]).unwrap() - 5.).abs() < 1e-7);
        // Losing one half of the partition eliminates the T evidence.
        let missing = bodies(&paths, &ids[13..]);
        assert!(!structural(&missing, &network(&missing)).contains(&true));
    }
}
