//! A drafting convention for layered walls. Each ply is a trapezoid
//! described by two closed triangles sharing a diagonal. Two neighboring
//! plies must agree on the *entire* join, including their mitred ends.
//! The outer faces must also be retraced as separate ordinary strokes.
//! We use these strokes as physical evidence, never treating a compound
//! fill as opaque or a bounding rectangle as a solid.
use super::{Primitive, Shape, Strip, occluded};
use crate::model::{BodyEvidence, PageScan, Point, Wall};

#[derive(Clone, Copy)]
struct Side {
    at: f64,
    lo: f64,
    hi: f64,
}

fn triangle(p: &Primitive) -> Option<[Point; 3]> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: false,
    } = &p.shape
    else {
        return None;
    };
    let &[a, b, c, d] = points.as_slice() else {
        return None;
    };
    (a == d).then_some([a, b, c])
}

fn ply(ink: &[Primitive], v: bool) -> Option<[Side; 2]> {
    let (s, t) = (&ink[0], &ink[1]);
    let root = s.id.strip_suffix(":subpath:1")?;
    if t.id.strip_suffix(":subpath:2") != Some(root) {
        return None;
    }
    let [a, b, c] = triangle(s)?;
    let [x, y, d] = triangle(t)?;
    if x != b || y != c || (c - b).cross(a - b) * (c - b).cross(d - b) >= 0. {
        return None;
    }
    sides([a, b, c, d], v)
}

fn sides(points: [Point; 4], v: bool) -> Option<[Side; 2]> {
    let mut points = points.map(|p| if v { (p.x, p.y) } else { (p.y, p.x) });
    points.sort_by(|p, q| p.0.total_cmp(&q.0).then(p.1.total_cmp(&q.1)));
    let [(l, h), (l2, k), (r, m), (r2, n)] = points;
    if l != l2 || r != r2 || l >= r || k <= h || n <= m {
        return None;
    }
    Some([
        Side {
            at: l,
            lo: h,
            hi: k,
        },
        Side {
            at: r,
            lo: m,
            hi: n,
        },
    ])
}

fn profile(ink: &[Primitive], i: usize, v: bool, extra: bool) -> Option<Strip> {
    let first = ply(&ink[i..], v)?;
    let mut layers = vec![first];
    let mut j = i + 2;
    if extra {
        // A thin lining ply may use one simple quad instead of two
        // triangles. Some exporters retain both representations.
        if let Shape::Polyline {
            points,
            filled: true,
            closed: true,
        } = &ink.get(j)?.shape
        {
            let &[a, b, c, d] = points.as_slice() else {
                return None;
            };
            if !(a.x == b.x && c.x == d.x
                || a.x == d.x && b.x == c.x
                || a.y == b.y && c.y == d.y
                || a.y == d.y && b.y == c.y)
            {
                return None;
            }
            let painted = sides([a, b, c, d], v)?;
            let retraced = ply(ink.get(j + 1..j + 3)?, v)?;
            let eps = (first[1].at - first[0].at) * 0.001;
            if painted.iter().zip(retraced).any(|(a, b)| {
                (a.at - b.at)
                    .abs()
                    .max((a.lo - b.lo).abs())
                    .max((a.hi - b.hi).abs())
                    > eps
            }) {
                return None;
            }
            j += 1;
        }
        layers.push(ply(ink.get(j..j + 2)?, v)?);
        j += 2;
    }
    layers.push(ply(ink.get(j..j + 2)?, v)?);
    layers.sort_by(|p, q| p[0].at.total_cmp(&q[0].at));
    let l = layers[0][0];
    let r = layers.last()?[1];
    let t = r.at - l.at;
    // Both parts have a meaningful transverse extent and neither ply
    // may end prematurely. Clip each section to the narrow common run.
    let lo = layers.iter().flatten().map(|z| z.lo).fold(l.lo, f64::max);
    let hi = layers.iter().flatten().map(|z| z.hi).fold(l.hi, f64::min);
    if t <= 0.
        || (layers[0][1].at-l.at).min(r.at-layers.last()?[0].at)<0.15*t
        || layers.windows(2).any(|pair|{
            let (s,q)=(pair[0][1],pair[1][0]);
            (s.at-q.at).abs().max((s.lo-q.lo).abs()).max((s.hi-q.hi).abs())>t*0.001
        })
        // A mitre cut through two different plies need not be at 45°.
        // The entire bevel is excluded from the measured common run.
        || layers.iter().flatten().any(|q|lo-q.lo>1.2*t || q.hi-hi>1.2*t)
        || !(8.0..=100.).contains(&((hi - lo) / t))
    {
        return None;
    }
    Some(Strip {
        src: j + 1,
        outline: None,
        v,
        lo,
        hi,
        t,
        axis: (l.at + r.at) / 2.,
    })
}

fn face(ink: &[Primitive], s: Strip, x: f64) -> Option<Vec<usize>> {
    let mut spans = vec![];
    for (i, p) in ink.iter().enumerate().skip(s.src + 1).take(96) {
        if !p.id.ends_with(":subpath:1") {
            continue;
        }
        let mut add = |a, b| {
            let (u, y) = s.xy(a);
            let (w, z) = s.xy(b);
            if y == z && (x - y).abs() <= 0.001 * s.t && u.max(w) > s.lo && u.min(w) < s.hi {
                spans.push((u.min(w), u.max(w), i));
            }
        };
        match &p.shape {
            Shape::Line { start, end } => add(*start, *end),
            Shape::Polyline {
                points,
                closed: false,
                filled: false,
            } if points.len() <= 12 => points.windows(2).for_each(|w| add(w[0], w[1])),
            _ => {}
        }
    }
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut end = s.lo;
    let mut proof = vec![];
    for (a, b, i) in spans {
        if a > end + 0.001 * s.t {
            break;
        }
        if b > end {
            end = b;
            proof.push(i);
        }
        if end >= s.hi - 0.001 * s.t {
            return Some(proof);
        }
    }
    None
}

fn evidence(ink: &[Primitive], i: usize, s: Strip) -> Option<(Vec<usize>, Vec<usize>)> {
    let mut first = face(ink, s, s.axis - s.t / 2.)?;
    let second = face(ink, s, s.axis + s.t / 2.)?;
    if first.iter().any(|i| second.contains(i)) || occluded(ink, s) {
        return None;
    }
    first.extend(second);
    first.sort_unstable();
    first.dedup();
    // A second physical scale cue in the same neighborhood. Isolated
    // meshes, hatch samples and drawing borders are not evidence.
    let mut hinges = vec![];
    let mut proof = (i..=s.src).collect::<Vec<_>>();
    for (i, p) in ink.iter().enumerate() {
        let Shape::Arc {
            center,
            radius,
            sweep,
            ..
        } = p.shape
        else {
            continue;
        };
        let (u, y) = s.xy(center);
        if (4.0..=10.0).contains(&(radius / s.t))
            && (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() < 0.01
            && (s.lo - u).max(u - s.hi).max(0.).hypot(y - s.axis) < 30. * s.t
            && hinges.iter().all(|q: &Point| q.distance(center) > s.t)
        {
            proof.push(i);
            hinges.push(center);
            if hinges.len() == 2 {
                return Some((first, proof));
            }
        }
    }
    None
}

pub(super) fn recover(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    let ink = &page.primitives;
    if ink.len() > 5000
        || ink
            .iter()
            .filter_map(|p| match &p.shape {
                Shape::Polyline { points, .. } => Some(points.len()),
                _ => None,
            })
            .sum::<usize>()
            > 40_000
    {
        return vec![];
    }
    let mut found = vec![];
    for i in 0..ink.len().saturating_sub(3) {
        for v in [true, false] {
            if let Some(s) = profile(ink, i, v, true).or_else(|| profile(ink, i, v, false))
                && let Some((faces, proof)) = evidence(ink, i, s)
            {
                found.push((s, faces, proof));
                if found.len() > 128 {
                    return vec![];
                }
            }
        }
    }
    let mut rows = vec![];
    for (s, faces, support) in &found {
        let peers: Vec<_> = found
            .iter()
            .filter(|(q, _, _)| (s.t - q.t).abs() <= s.t * 0.03 && s.src.abs_diff(q.src) >= 4)
            .collect();
        if peers.len() < 2 || !peers.iter().any(|(q, _, _)| q.v != s.v) {
            continue;
        }
        let sources = faces.iter().map(|&i| ink[i].id.clone()).collect();
        let proof = support
            .iter()
            .chain(peers.iter().flat_map(|(_, ids, _)| ids))
            .map(|&i| ink[i].id.clone())
            .collect();
        rows.push((
            Wall {
                id: String::new(),
                page: page.page_number,
                start: s.point(s.lo),
                end: s.point(s.hi),
                thickness: s.t,
                curve: None,
                body: BodyEvidence::ParallelFaces,
                source_ids: sources,
                requires_review: true,
            },
            proof,
        ));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn common_diagonal_shared_seam_and_both_faces_are_necessary() {
        let p = Point::new;
        let mut v = vec![];
        for (i, (left, right)) in [(0., 1.), (1., 3.)].into_iter().enumerate() {
            let b = p(left, 60.);
            let c = p(right, 0.);
            for (n, points) in [
                vec![p(left, 0.), b, c, p(left, 0.)],
                vec![b, c, p(right, 60.), b],
            ]
            .into_iter()
            .enumerate()
            {
                v.push(Primitive {
                    id: format!("pdf:p1:path:{i}:subpath:{}", n + 1),
                    layer: None,
                    layer_category_override: None,
                    stroke_width: None,
                    shape: Shape::Polyline {
                        points,
                        filled: false,
                        closed: true,
                    },
                });
            }
        }
        let s = profile(&v, 0, true, false).unwrap();
        assert_eq!(s.t, 3.);
        let mut third = v.clone();
        for (n, pts) in [
            vec![p(3., 0.), p(3., 60.), p(4., 0.), p(3., 0.)],
            vec![p(3., 60.), p(4., 0.), p(4., 60.), p(3., 60.)],
        ]
        .into_iter()
        .enumerate()
        {
            let mut prim = v[n].clone();
            prim.id = format!("pdf:p1:path:3:subpath:{}", n + 1);
            prim.shape = Shape::Polyline {
                points: pts,
                closed: true,
                filled: false,
            };
            third.push(prim);
        }
        assert_eq!(profile(&third, 0, true, true).unwrap().t, 4.);
        if let Shape::Polyline { points, .. } = &mut third[4].shape {
            points[0].y += 0.2;
            points[3] = points[0];
        }
        assert!(profile(&third, 0, true, true).is_none());
        assert!(face(&v, s, 0.).is_none());
        v.push(Primitive {
            id: "pdf:p1:path:4:subpath:1".into(),
            layer: None,
            layer_category_override: None,
            stroke_width: None,
            shape: Shape::Line {
                start: p(0., 0.),
                end: p(0., 60.),
            },
        });
        assert!(face(&v, s, 0.).is_some());
        assert!(face(&v, s, 3.).is_none());
        if let Shape::Polyline { points, .. } = &mut v[2].shape {
            points[1].x += 0.01;
        }
        assert!(profile(&v, 0, true, false).is_none());
    }
}
