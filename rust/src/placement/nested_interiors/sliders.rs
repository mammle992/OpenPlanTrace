//! A pair of staggered glazed leaves inside a single through-frame.
//! Require both depth-spanning jambs, all four sash ends and both sets
//! of rails. The measured limits only protect the threshold.
use crate::model::{LayerKind, PageScan, Point, Primitive, Shape};

type Observation = (Point, Point, Vec<String>);
type Rect<'a> = (&'a str, [Point; 4]);
type Stroke<'a> = (&'a str, Point, Point);
// Local coordinates measured in frame depths.
const EPS: f64 = 0.009;

pub(super) fn observations(page: &PageScan) -> Vec<Observation> {
    collect(&page.primitives)
}

fn frame([mut a, mut b, mut c, mut d]: [Point; 4]) -> Option<(Point, Point, f64)> {
    if a.distance(b) < a.distance(d) {
        (a, b, c, d) = (b, c, d, a)
    }
    let depth = a.distance(d);
    if depth < 1e-8
        || !(3.5..=16.).contains(&(a.distance(b) / depth))
        || (c - b).distance(d - a) > EPS * depth
        || (b - a).unit().dot(d - a).abs() > EPS * depth
    {
        return None;
    }
    let mut left = (a + d) * 0.5;
    let mut right = (b + c) * 0.5;
    if (left.x, left.y) > (right.x, right.y) {
        std::mem::swap(&mut left, &mut right)
    }
    Some((left, right, depth))
}

fn evidence(
    (left, right, depth): (Point, Point, f64),
    strokes: &[Stroke<'_>],
    boxes: &[Rect<'_>],
    frame_id: &str,
) -> Option<Vec<String>> {
    let axis = (right - left).unit();
    let local = |p: Point| {
        let v = (p - left) * (1. / depth);
        Point::new(axis.dot(v), axis.cross(v))
    };
    let len = left.distance(right) / depth;
    let mid = len * 0.5;
    let mut rails = [Vec::new(), Vec::new()];
    for &(id, p, q) in strokes {
        let (a, b) = (local(p), local(q));
        let (lo, hi) = (a.x.min(b.x), a.x.max(b.x));
        if (a.y - b.y).abs() > EPS
            || a.y.abs().max(b.y.abs()) > 0.5 + EPS
            || !(0.32 * len..0.5 * len).contains(&(hi - lo))
        {
            continue;
        }
        let side = usize::from(lo > mid);
        let (outer, inner) = if side == 0 {
            (lo, mid - hi)
        } else {
            (len - hi, lo - mid)
        };
        if (0.10..=0.54).contains(&outer) && (0.03..=0.18).contains(&inner) {
            rails[side].push(((a.y + b.y) * 0.5, outer, inner, id));
            if rails[side].len() > 3 {
                return None;
            }
        }
    }
    for lines in &mut rails {
        if lines.len() != 3 {
            return None;
        }
        lines.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    }
    let width = rails[0][2].0 - rails[0][0].0;
    let cap = rails[0][0].1 - width;
    let mid_gap = rails[0][0].2;
    if !(0.09..=0.28).contains(&width)
        || !(0.025..=0.18).contains(&cap)
        || (width - 2. * mid_gap).abs() > EPS
        || ((rails[0][1].0 - rails[1][1].0).abs() - width).abs() > EPS
    {
        return None;
    }
    let mut ids = vec![frame_id.to_owned()];
    // Each leaf has three uniformly spaced lines. One outer rail sits
    // flush to the face, and the panels meet at a common depth.
    let mut required = Vec::with_capacity(6);
    for (side, lines) in rails.iter().enumerate() {
        let y = lines[0].0;
        for (i, &(offset, outer, inner, id)) in lines.iter().enumerate() {
            if (offset - y - width * i as f64 * 0.5).abs() > EPS
                || (outer - width - cap).abs() > EPS
                || (inner - mid_gap).abs() > EPS
            {
                return None;
            }
            ids.push(id.to_owned())
        }
        let x = if side == 0 { 0. } else { len - cap };
        let end = if side == 0 { cap } else { len - cap - width };
        required.extend([
            [x, -0.5, x + cap, 0.5],
            [end, y, end + width, y + width],
            [mid - mid_gap, y, mid + mid_gap, y + width],
        ]);
    }
    if (rails[0][0].0.min(rails[1][0].0) + 0.5).abs() > EPS
        && (rails[0][2].0.max(rails[1][2].0) - 0.5).abs() > EPS
    {
        return None;
    }
    let mut found = [None; 6];
    for &(id, corners) in boxes {
        let [a, b, c, d] = corners.map(local);
        if (c - b).distance(d - a) > EPS
            || !(((a.x - b.x).abs() <= EPS && (a.y - d.y).abs() <= EPS)
                || ((a.y - b.y).abs() <= EPS && (a.x - d.x).abs() <= EPS))
        {
            continue;
        }
        let edges = [a.x.min(c.x), a.y.min(c.y), a.x.max(c.x), a.y.max(c.y)];
        for (i, expected) in required.iter().enumerate() {
            if expected
                .iter()
                .zip(edges)
                .all(|(x, y)| (x - y).abs() <= EPS)
                && found[i].replace(id).is_some()
            {
                return None;
            }
        }
    }
    for id in found {
        ids.push(id?.to_owned())
    }
    Some(ids)
}

fn collect(primitives: &[Primitive]) -> Vec<Observation> {
    let mut boxes = Vec::new();
    let mut lines = Vec::new();
    for p in primitives {
        match &p.shape {
            Shape::Line { start, end } if eligible(p) => lines.push((p.id.as_str(), *start, *end)),
            Shape::Polyline {
                points,
                closed,
                filled: false,
            } => {
                let corners = match points.as_slice() {
                    [a, b, c, d] if *closed => [*a, *b, *c, *d],
                    [a, b, c, d, e] if a == e => [*a, *b, *c, *d],
                    _ => continue,
                };
                if eligible(p) {
                    boxes.push((p.id.as_str(), corners))
                }
            }
            _ => (),
        }
    }
    if boxes.len() < 7 || lines.len() < 6 {
        return Vec::new();
    }
    let mut budget = 8_000_000usize;
    let mut hits: Vec<Observation> = Vec::new();
    for &(id, corners) in &boxes {
        let Some((a, b, depth)) = frame(corners) else {
            continue;
        };
        let Some(next) = budget.checked_sub(lines.len() + boxes.len()) else {
            return Vec::new();
        };
        budget = next;
        if let Some(ids) = evidence((a, b, depth), &lines, &boxes, id)
            && !hits
                .iter()
                .any(|(p, q, _)| a.distance(*p).max(b.distance(*q)) <= EPS * depth)
        {
            hits.push((a, b, ids))
        }
    }
    hits
}

fn eligible(p: &Primitive) -> bool {
    matches!(
        p.layer_kind(),
        LayerKind::Unknown | LayerKind::Wall | LayerKind::Door
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(scale: f64, hand: f64, offset: f64) -> Vec<Primitive> {
        let at = |x, y| {
            Point::new(125., -30.)
                + Point::new(0.6 * x + 0.8 * y * hand, 0.8 * x - 0.6 * y * hand) * scale
        };
        let mut shapes = Vec::new();
        for (x, y, w, h) in [
            (0., 0., 6., 1.),
            (0., 0., 0.06, 1.),
            (5.94, 0., 0.06, 1.),
            (0.06, 0., 0.2, 0.2),
            (2.9, 0., 0.2, 0.2),
            (2.9, offset, 0.2, 0.2),
            (5.74, offset, 0.2, 0.2),
        ] {
            shapes.push(Shape::Polyline {
                points: vec![at(x, y), at(x, y + h), at(x + w, y + h), at(x + w, y)],
                closed: true,
                filled: false,
            })
        }
        for i in 0..3 {
            let y = i as f64 * 0.1;
            shapes.push(Shape::Line {
                start: at(0.26, y),
                end: at(2.9, y),
            });
            shapes.push(Shape::Line {
                start: at(5.74, y + offset),
                end: at(3.1, y + offset),
            });
        }
        shapes
            .into_iter()
            .enumerate()
            .map(|(i, shape)| Primitive {
                id: i.to_string(),
                layer: None,
                layer_category_override: None,
                stroke_width: None,
                shape,
            })
            .collect()
    }
    #[test]
    fn recover_shared_limits_all_strokes_measured() {
        for (scale, hand) in [(20., 1.), (3., -1.)] {
            let mut parts = fixture(scale, hand, 0.2);
            parts.reverse();
            let found = collect(&parts);
            assert_eq!(found.len(), 1);
            let (a, b, ids) = &found[0];
            assert!((a.distance(*b) - 6. * scale).abs() < 1e-7);
            assert_eq!(ids.len(), 13);
        }
    }
    #[test]
    fn reject_incomplete_or_unstaggered_symbols() {
        let parts = fixture(4., 1., 0.2);
        for i in 0..parts.len() {
            let mut copy = parts.clone();
            copy.remove(i);
            assert!(collect(&copy).is_empty());
        }
        assert!(collect(&fixture(4., -1., 0.)).is_empty());
        let mut parts = parts;
        parts[1].layer = Some("FURN".into());
        assert!(collect(&parts).is_empty());
    }
}
