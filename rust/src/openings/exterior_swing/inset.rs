//! A closed leaf can look like a narrow four-sided window. Require the
//! separately drawn open leaf, swing, casing and both rebated jambs.
use super::{
    BodyEvidence, Casing, MAX_WORK, Opening, OpeningEvidence, OpeningKind, PageScan, Point,
    Primitive, Shape, cap, casing, line, named_exterior_wall,
};
use crate::model::Wall;
use std::collections::{HashMap, HashSet};

fn candidate(o: &Opening) -> bool {
    o.kind == OpeningKind::Window
        && o.evidence == OpeningEvidence::FiniteWindowAssembly
        && o.source_ids.len() == 4
        && o.host_wall_ids.len() == 1
}

fn segment_matches([a, b]: [Point; 2], p: Point, q: Point, eps: f64) -> bool {
    a.distance(p).max(b.distance(q)) <= eps || a.distance(q).max(b.distance(p)) <= eps
}

// Verify all four sides in the casing's own coordinates. In particular,
// both short jamb strokes must stop at exactly the same inner rail.
fn nested(
    c: &Casing<'_>,
    hinge: Point,
    closed: Point,
    sides: &[[Point; 2]],
    caps: [[Point; 2]; 2],
) -> bool {
    let sign = c.local(hinge).y.signum();
    let local = |v| {
        let p = c.local(v);
        Point::new(p.x, sign * p.y)
    };
    let eps = c.width * 0.004;
    let (mut x0, mut x1, mut y0, mut y1) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for &v in sides.iter().flatten() {
        let p = local(v);
        x0 = x0.min(p.x);
        x1 = x1.max(p.x);
        y0 = y0.min(p.y);
        y1 = y1.max(p.y);
    }
    let slack = hinge.distance(closed) * 0.02;
    if !(eps < y0
        && y0 + eps * 2. < y1
        && y1 + eps < local(hinge).y.min(local(closed).y)
        && (x0 - local(hinge).x).abs() <= slack
        && (x1 - local(closed).x).abs() <= slack)
    {
        return false;
    }
    if !caps
        .iter()
        .all(|cap| cap.iter().any(|&v| (local(v).y - y0).abs() <= eps))
    {
        return false;
    }
    let corners = [
        Point::new(x0, y0),
        Point::new(x1, y0),
        Point::new(x1, y1),
        Point::new(x0, y1),
    ];
    (0..4).all(|i| {
        sides
            .iter()
            .any(|s| segment_matches(s.map(local), corners[i], corners[(i + 1) % 4], eps))
    })
}

pub(crate) fn leaf_insets(
    primitives: &[Primitive],
    walls: &HashMap<&str, &Wall>,
    openings: &[Opening],
) -> HashSet<String> {
    if !openings.iter().any(candidate) {
        return HashSet::new();
    }
    let mut sources = HashMap::new();
    let mut lines = HashMap::<&str, Vec<&Primitive>>::new();
    let mut arcs = vec![];
    for p in primitives {
        let Some(layer) = named_exterior_wall(p) else {
            continue;
        };
        match p.shape {
            Shape::Line { .. } => {
                sources.insert(p.id.as_str(), (layer, p));
                lines.entry(layer).or_default().push(p);
            }
            Shape::Arc { sweep, .. }
                if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() < 0.035 =>
            {
                arcs.push((layer, p))
            }
            _ => {}
        }
    }
    let mut removed = HashSet::new();
    let mut work = MAX_WORK;
    for o in openings.iter().filter(|o| candidate(o)) {
        let Some(host) = walls.get(o.host_wall_id.as_str()) else {
            continue;
        };
        if host.body != BodyEvidence::ParallelFaces || host.curve.is_some() {
            continue;
        }
        let Some(&(layer, _)) = sources.get(o.source_ids[0].as_str()) else {
            continue;
        };
        let sides: Vec<_> = o
            .source_ids
            .iter()
            .filter_map(|id| {
                let &(l, p) = sources.get(id.as_str())?;
                (l == layer).then(|| line(p))?
            })
            .collect();
        if sides.len() != 4 {
            continue;
        }
        let ink = &lines[layer];
        if arcs.len() > work {
            return HashSet::new();
        }
        work -= arcs.len();
        let mut matches = 0;
        for &(name, arc) in &arcs {
            if name != layer {
                continue;
            }
            let Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } = arc.shape
            else {
                unreachable!()
            };
            let at = |a: f64| center + Point::new(a.cos(), a.sin()) * radius;
            let (a, b) = (at(start_angle), at(start_angle + sweep));
            for [closed, open] in [[a, b], [b, a]] {
                if !segment_matches([o.start, o.end], center, closed, radius * 0.02) {
                    continue;
                }
                let cost = ink
                    .len()
                    .saturating_mul(2)
                    .saturating_add(host.source_ids.len());
                if cost > work {
                    return HashSet::new();
                }
                work -= cost;
                if !ink.iter().any(|s| {
                    s.stroke_width.is_some()
                        && line(s)
                            .is_some_and(|ab| segment_matches(ab, center, open, radius * 0.005))
                }) {
                    continue;
                }
                let near = |p: &Primitive| {
                    line(p).is_some_and(|[u, v]| {
                        (radius * 1.02..=radius * 1.16).contains(&u.distance(v))
                            && (v - u).unit().dot((closed - center).unit()).abs() > 0.9999
                            && (u + v).distance(center + closed) < radius
                    })
                };
                let rails: Vec<_> = ink.iter().copied().filter(|p| near(p)).collect();
                let cost = rails
                    .len()
                    .saturating_mul(host.source_ids.len().saturating_add(rails.len()));
                if cost > work {
                    return HashSet::new();
                }
                work -= cost;
                for (i, first) in rails.iter().enumerate() {
                    if !host.source_ids.contains(&first.id) {
                        continue;
                    }
                    for (j, second) in rails.iter().enumerate() {
                        if i == j || (j < i && host.source_ids.contains(&second.id)) {
                            continue;
                        }
                        let Some(c) = casing(first, second, center, closed, layer) else {
                            continue;
                        };
                        if c.local(open).y * c.local(center).y <= 0.
                            || c.local(open).y.abs() <= c.width
                        {
                            continue;
                        }
                        if ink.len() > work / 2 {
                            return HashSet::new();
                        }
                        work -= ink.len() * 2;
                        let get_cap = |at| line(sources.get(cap(&c, at, center, ink)?)?.1);
                        let (Some(left), Some(right)) =
                            (get_cap(0.), get_cap(c.start.distance(c.end)))
                        else {
                            continue;
                        };
                        if nested(&c, center, closed, &sides, [left, right]) {
                            matches += 1;
                        }
                    }
                }
            }
        }
        if matches == 1 {
            removed.insert(o.id.clone());
        }
    }
    removed
}

pub(crate) fn validate_observations(page: &PageScan) -> Result<(), String> {
    let walls = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    if !leaf_insets(&page.primitives, &walls, &page.openings).is_empty() {
        return Err("window observation duplicates an exterior door leaf".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(turn: bool) -> (Vec<Primitive>, Wall, Opening) {
        let point = |x, y| {
            if turn {
                Point::new(50. - 2. * y, 8. + 2. * x)
            } else {
                Point::new(x, y)
            }
        };
        let mut ink = Vec::new();
        for (id, x, y, u, v) in [
            ("rail", 0., 6., 46., 6.),
            ("back", 0., -6., 46., -6.),
            ("jamb", 0., 2., 0., 5.5),
            ("stop", 46., 5.5, 46., 2.),
            ("a", 2., 2., 44., 2.),
            ("b", 44., 4., 2., 4.),
            ("c", 44., 4., 44., 2.),
            ("d", 2., 2., 2., 4.),
            ("leaf", 1.5, 48.5, 1.5, 5.5),
        ] {
            ink.push(Primitive {
                id: id.into(),
                layer: Some("A-WALL-EXTERNAL".to_owned()),
                stroke_width: Some(0.15),
                layer_category_override: None,
                shape: Shape::Line {
                    start: point(x, y),
                    end: point(u, v),
                },
            });
        }
        let quarter = std::f64::consts::FRAC_PI_2;
        ink.push(Primitive {
            id: "arc".into(),
            layer: ink[0].layer.clone(),
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Arc {
                center: point(1.5, 5.5),
                radius: if turn { 86. } else { 43. },
                start_angle: if turn { quarter * 2. } else { quarter },
                sweep: -quarter,
            },
        });
        let wall = Wall {
            id: "host".into(),
            page: 1,
            body: BodyEvidence::ParallelFaces,
            start: point(-50., 5.),
            end: point(100., 5.),
            source_ids: vec!["rail".into()],
            thickness: 2.,
            curve: None,
            requires_review: true,
        };
        let o = Opening {
            id: "observed".into(),
            page: 1,
            kind: OpeningKind::Window,
            operation: "Fixed".into(),
            host_wall_id: wall.id.clone(),
            host_wall_ids: vec![wall.id.clone()],
            start: point(44., 5.),
            end: point(2., 5.),
            source_ids: ["a", "b", "c", "d"].map(String::from).to_vec(),
            evidence: OpeningEvidence::FiniteWindowAssembly,
            requires_review: true,
            hinge: None,
            physical_jambs: None,
            swing_observations: vec![],
        };
        (ink, wall, o)
    }

    #[test]
    fn identifies_only_leaf_on_shared_host_across_rotations() {
        for turn in [false, true] {
            let (ink, w, o) = scene(turn);
            let shift = (o.start - o.end) * 1.2;
            let neighbor = Opening {
                id: "sidelight".into(),
                start: o.start + shift,
                end: o.end + shift,
                ..o.clone()
            };
            let authored = Opening {
                id: "frame".into(),
                evidence: OpeningEvidence::AuthoredWindowFrame,
                ..o.clone()
            };
            assert_eq!(
                leaf_insets(
                    &ink,
                    &HashMap::from([("host", &w)]),
                    &[o, neighbor, authored]
                ),
                HashSet::from(["observed".to_owned()])
            );
        }
    }

    #[test]
    fn keeps_observation_when_leaf_casing_or_source_proof_is_incomplete() {
        let (ink, mut w, o) = scene(false);
        let keep = |source: &[Primitive], wall: &Wall| {
            assert!(
                leaf_insets(
                    source,
                    &HashMap::from([("host", wall)]),
                    std::slice::from_ref(&o)
                )
                .is_empty()
            )
        };
        for i in 0..ink.len() {
            let mut incomplete = ink.clone();
            incomplete.remove(i);
            keep(&incomplete, &w);
        }
        let mut ambiguous = ink.clone();
        ambiguous.push(Primitive {
            id: "other".into(),
            ..ink.last().unwrap().clone()
        });
        keep(&ambiguous, &w);
        let mut mismatched = ink.clone();
        mismatched[2].shape = Shape::Line {
            start: Point::new(0., 2.5),
            end: Point::new(0., 5.5),
        };
        keep(&mismatched, &w);
        w.source_ids.clear();
        keep(&ink, &w);
    }
}
