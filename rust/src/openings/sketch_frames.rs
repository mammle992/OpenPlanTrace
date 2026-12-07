//! Reject a schematic rectangle outside an uninterrupted authored wall.
use crate::model::*;
use std::collections::HashMap;

const EPS: f64 = 1e-6;

pub(super) fn is_sketch(p: &Primitive) -> bool {
    let name = p
        .layer_name()
        .trim_matches(|c: char| c.is_whitespace() || c == '-');
    p.layer_category_override.is_none()
        && (name.eq_ignore_ascii_case("skisse") || name.eq_ignore_ascii_case("sketch"))
}

pub(super) fn outside_authored_wall(
    opening: &Opening,
    primitives: &HashMap<&str, &Primitive>,
    walls: &HashMap<&str, &Wall>,
) -> bool {
    if opening.evidence != OpeningEvidence::FiniteWindowAssembly
        || opening.source_ids.len() != 4
        || opening.host_wall_ids.len() != 1
    {
        return false;
    }
    let Some(wall) = walls.get(opening.host_wall_id.as_str()) else {
        return false;
    };
    if wall.curve.is_some() || wall.thickness <= EPS {
        return false;
    }
    let source = |id: &str| primitives.get(id).copied();
    let frame = opening
        .source_ids
        .iter()
        .map(|id| source(id).filter(|p| is_sketch(p)))
        .collect::<Option<Vec<_>>>();
    let Some(frame) = frame else { return false };
    let axis = (wall.end - wall.start).unit();
    let local = |p: Point| {
        let delta = p - wall.start;
        Point::new(delta.dot(axis), axis.cross(delta))
    };
    let mut outline = Vec::new();
    for p in frame {
        let Shape::Line { start, end } = p.shape else {
            return false;
        };
        outline.push([local(start), local(end)]);
    }
    let range = |axis: fn(Point) -> f64| {
        outline
            .iter()
            .flatten()
            .copied()
            .map(axis)
            .fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], p| {
                [lo.min(p), hi.max(p)]
            })
    };
    let [x0, x1] = range(|p| p.x);
    let [y0, y1] = range(|p| p.y);
    let half = wall.thickness * 0.5;
    if x1 - x0 <= EPS || y1 - y0 <= EPS || (y0 <= half + EPS && y1 >= -half - EPS) {
        return false;
    }
    let corners = [
        Point::new(x0, y0),
        Point::new(x1, y0),
        Point::new(x1, y1),
        Point::new(x0, y1),
    ];
    if !(0..4).all(|i| {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        outline.iter().any(|&[c, d]| {
            (a.distance(c) <= EPS && b.distance(d) <= EPS)
                || (a.distance(d) <= EPS && b.distance(c) <= EPS)
        })
    }) {
        return false;
    }
    let rails: Vec<_> = wall
        .source_ids
        .iter()
        .filter_map(|id| source(id))
        .filter(|p| super::physical_jambs::structural(p))
        .filter_map(|p| match p.shape {
            Shape::Line { start, end } => Some((p, local(start), local(end))),
            _ => None,
        })
        .filter(|&(_, a, b)| a.x.min(b.x) <= x0 - half && a.x.max(b.x) >= x1 + half)
        .collect();
    let on_face =
        |a: Point, b: Point, face: f64| (a.y - face).abs() <= EPS && (b.y - face).abs() <= EPS;
    rails.iter().any(|&(p, a, b)| {
        on_face(a, b, half)
            && rails
                .iter()
                .any(|&(q, c, d)| p.layer == q.layer && on_face(c, d, -half))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, layer: &str, start: Point, end: Point) -> Primitive {
        Primitive {
            id: id.into(),
            layer: Some(layer.into()),
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Line { start, end },
        }
    }

    #[test]
    fn an_offset_sketch_frame_needs_both_unbroken_structural_faces() {
        let p = Point::new;
        let wall = Wall {
            id: "wall".into(),
            page: 1,
            start: p(0., 10.),
            end: p(100., 10.),
            thickness: 4.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["near".into(), "far".into()],
            requires_review: true,
        };
        let mut source = vec![
            line("near", "Interior wall", p(0., 8.), p(100., 8.)),
            line("far", "Interior wall", p(0., 12.), p(100., 12.)),
        ];
        let corners = [p(20., 13.), p(40., 13.), p(40., 15.), p(20., 15.)];
        source.extend((0..4).map(|i| {
            line(
                &format!("frame{i}"),
                "- Skisse",
                corners[i],
                corners[(i + 1) % 4],
            )
        }));
        let frame = Opening {
            id: "false frame".into(),
            page: 1,
            kind: OpeningKind::Window,
            operation: "Fixed".into(),
            host_wall_id: "wall".into(),
            host_wall_ids: vec!["wall".into()],
            start: p(20., 10.),
            end: p(40., 10.),
            hinge: None,
            swing_observations: vec![],
            source_ids: (0..4).map(|i| format!("frame{i}")).collect(),
            evidence: OpeningEvidence::FiniteWindowAssembly,
            requires_review: true,
            physical_jambs: None,
        };
        let inspect = |source: &[Primitive]| {
            outside_authored_wall(
                &frame,
                &source.iter().map(|p| (p.id.as_str(), p)).collect(),
                &HashMap::from([("wall", &wall)]),
            )
        };
        assert!(inspect(&source));
        source[1].shape = Shape::Line {
            start: p(0., 12.),
            end: p(20., 12.),
        };
        assert!(!inspect(&source));
        source[1] = line("far", "Interior wall", p(0., 12.), p(100., 12.));
        source[2].layer = Some("Windows".into());
        assert!(!inspect(&source));
    }
}
