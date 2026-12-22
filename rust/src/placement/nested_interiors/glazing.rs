//! Only return the outer jamb limits. Three inset glazing strokes and
//! matching jamb blocks prove the symbol, never a wall cut by themselves.
use crate::model::{LayerKind, PageScan, Point, Primitive, Shape};

type Observation = (Point, Point, Vec<String>);

pub(super) fn observations(page: &PageScan) -> Vec<Observation> {
    collect(&page.primitives)
}

// Work in a local frame measured in through-wall depths.
const EPS: f64 = 0.008;

struct Frame<'a> {
    id: &'a str,
    start: Point,
    end: Point,
    depth: f64,
}

impl<'a> Frame<'a> {
    fn outer(id: &'a str, corners: [Point; 4]) -> Option<Self> {
        let [mut a, mut b, mut c, mut d] = corners;
        if a.distance(b) < a.distance(d) {
            (a, b, c, d) = (b, c, d, a);
        }
        let depth = a.distance(d);
        let along = (b - a).unit();
        if depth <= 1e-8
            || !(1.5..=25.).contains(&(a.distance(b) / depth))
            || (d - a).dot(along).abs() > EPS * depth
            || (c - b).distance(d - a) > EPS * depth
        {
            return None;
        }
        let mut start = (a + d) * 0.5;
        let mut end = (b + c) * 0.5;
        if (start.x, start.y) > (end.x, end.y) {
            std::mem::swap(&mut start, &mut end);
        }
        Some(Self {
            id,
            start,
            end,
            depth,
        })
    }

    fn evidence(
        &self,
        lines: &[(&str, Point, Point)],
        boxes: &[(&str, [Point; 4])],
    ) -> Option<Vec<String>> {
        let axis = (self.end - self.start).unit();
        let length = self.start.distance(self.end) / self.depth;
        let local = |p: Point| {
            let v = (p - self.start) * (1. / self.depth);
            Point::new(axis.dot(v), axis.cross(v))
        };
        let mut panes = Vec::new();
        for &(id, a, b) in lines {
            let (a, b) = (local(a), local(b));
            let (left, right) = (a.x.min(b.x), length - a.x.max(b.x));
            // Sliding leaves stop halfway and their two sets are offset.
            if (a.y - b.y).abs() <= EPS
                && a.y.abs() < 0.35
                && (a.x - b.x).abs() > length * 0.6
                && (0.05..=0.45).contains(&left)
                && (left - right).abs() <= 2. * EPS
            {
                panes.push(((a.y + b.y) * 0.5, left, right, id));
                if panes.len() > 48 {
                    return None;
                }
            }
        }
        panes.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.3.cmp(b.3)));
        panes.dedup_by(|a, b| {
            (a.0 - b.0).abs() < EPS * 0.25 && (a.1 - b.1).abs() < EPS && (a.2 - b.2).abs() < EPS
        });
        let [low, middle, high] = panes.as_slice() else {
            return None;
        };
        let center = middle.0;
        let (a, b) = (center - low.0, high.0 - center);
        if !(0.008..=0.10).contains(&(a + b))
            || a.min(b) < 0.5 * a.max(b)
            || [low, high]
                .iter()
                .any(|p| (p.1 - middle.1).abs() > EPS || (p.2 - middle.2).abs() > EPS)
        {
            return None;
        }
        let mut ids = vec![self.id, low.3, middle.3, high.3];
        let mut jambs = [Vec::new(), Vec::new()];
        for &(id, corners) in boxes {
            let [a, b, c, d] = corners.map(local);
            let (mut lo, mut hi) = (a.x.min(c.x), a.x.max(c.x));
            let depth = (a.y - c.y).abs();
            if !(0.04..=0.45).contains(&(hi - lo))
                || !(0.14..=0.55).contains(&depth)
                || ((a.y + c.y) * 0.5 - center).abs() > 2. * EPS
                || a.y.abs().max(c.y.abs()) > 0.5 + EPS
                || (c - b).distance(d - a) > EPS
                || !(((a.x - b.x).abs() <= EPS && (a.y - d.y).abs() <= EPS)
                    || ((a.y - b.y).abs() <= EPS && (a.x - d.x).abs() <= EPS))
            {
                continue;
            }
            let side = usize::from(lo > length * 0.5);
            let margin = [middle.1, middle.2][side];
            if side == 1 {
                (lo, hi) = (length - hi, length - lo);
            }
            if lo >= -EPS && hi <= margin + EPS {
                jambs[side].push((lo, hi, depth, id));
            }
        }
        // One fixed jamb or a pair of adjacent frame/sash blocks per end.
        // Require the complete chain from both outer edges to the actual ink.
        let mut reference = None::<f64>;
        for (mut blocks, margin) in jambs.into_iter().zip([middle.1, middle.2]) {
            blocks.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.3.cmp(b.3)));
            blocks.dedup_by(|a, b| {
                (a.0 - b.0).abs() <= EPS && (a.1 - b.1).abs() <= EPS && (a.2 - b.2).abs() <= EPS
            });
            if !(1..=2).contains(&blocks.len()) {
                return None;
            }
            let mut edge = 0.;
            for (lo, hi, depth, id) in blocks {
                if (lo - edge).abs() > EPS
                    || (depth - *reference.get_or_insert(depth)).abs() > 2. * EPS
                {
                    return None;
                }
                edge = hi;
                ids.push(id);
            }
            if (edge - margin).abs() > EPS {
                return None;
            }
        }
        Some(ids.into_iter().map(str::to_owned).collect())
    }
}

fn collect(primitives: &[Primitive]) -> Vec<Observation> {
    let mut boxes = Vec::new();
    let mut lines = Vec::new();
    for p in primitives {
        if !matches!(
            p.layer_kind(),
            LayerKind::Wall | LayerKind::Window | LayerKind::Unknown
        ) {
            continue;
        }
        match &p.shape {
            Shape::Line { start, end } => lines.push((p.id.as_str(), *start, *end)),
            Shape::Polyline {
                points,
                closed,
                filled: false,
            } => match points.as_slice() {
                [a, b, c, d] if *closed => boxes.push((p.id.as_str(), [*a, *b, *c, *d])),
                [a, b, c, d, e] if a == e => boxes.push((p.id.as_str(), [*a, *b, *c, *d])),
                _ => {}
            },
            _ => {}
        }
    }
    if lines.len() < 3 || boxes.len() < 3 {
        return vec![];
    }
    let mut remaining = 16_000_000usize;
    let mut found: Vec<Observation> = Vec::new();
    for &(id, corners) in &boxes {
        let Some(f) = Frame::outer(id, corners) else {
            continue;
        };
        let Some(next) = remaining.checked_sub(lines.len() + boxes.len()) else {
            return vec![];
        };
        remaining = next;
        if found
            .iter()
            .any(|(a, b, _)| a.distance(f.start).max(b.distance(f.end)) <= EPS * f.depth)
        {
            continue;
        }
        if let Some(ids) = f.evidence(&lines, &boxes) {
            found.push((f.start, f.end, ids));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(scale: f64, split: bool) -> Vec<Primitive> {
        let pos = |x: f64, y: f64| {
            Point::new(15., -25.) + Point::new(4. * x - 3. * y, 3. * x + 4. * y) * scale
        };
        let mut out = Vec::new();
        let mut add = |shape| {
            out.push(Primitive {
                id: format!("s{}", out.len()),
                layer: None,
                stroke_width: None,
                layer_category_override: None,
                shape,
            })
        };
        let rect = |x, y, u, v| Shape::Polyline {
            points: vec![pos(x, y), pos(u, y), pos(u, v), pos(x, v)],
            closed: true,
            filled: false,
        };
        add(rect(0., -0.5, 4., 0.5));
        for y in [0.09, 0.11, 0.13] {
            add(Shape::Line {
                start: pos(3.8, y),
                end: pos(0.2, y),
            });
        }
        if split {
            for x in [0., 0.1, 3.8, 3.9] {
                add(rect(x, -0.05, x + 0.1, 0.27));
            }
        } else {
            add(rect(0., -0.05, 0.2, 0.27));
            add(rect(3.8, -0.05, 4., 0.27));
        }
        out
    }

    #[test]
    fn one_full_span_from_rotated_sash_with_duplicate_ink() {
        for (scale, split) in [(0.25, true), (50., false)] {
            let mut items = symbol(scale, split);
            let mut second = items.clone();
            for p in &mut second {
                p.id.push('b');
                if let Shape::Polyline { points, .. } = &mut p.shape {
                    points.reverse();
                }
            }
            items.extend(second);
            let hits = collect(&items);
            assert_eq!(hits.len(), 1);
            let (a, b, ids) = &hits[0];
            assert!(a.distance(Point::new(15., -25.)) < 1e-7);
            assert!((a.distance(*b) - 20. * scale).abs() < 1e-7);
            assert_eq!(ids.len(), if split { 8 } else { 6 });
        }
    }

    #[test]
    fn incomplete_or_unrelated_symbols_are_rejected() {
        let src = symbol(8., true);
        for i in 0..src.len() {
            let mut missing = src.clone();
            missing.remove(i);
            assert!(collect(&missing).is_empty());
        }
        let mut furniture = src.clone();
        furniture[0].layer = Some("FURNITURE".into());
        assert!(collect(&furniture).is_empty());
        let mut slider = src.clone();
        for p in &mut slider[1..4] {
            if let Shape::Line { start, end } = &mut p.shape {
                *start = (*start + *end) * 0.5;
            }
        }
        for mut p in src[1..4].iter().cloned() {
            if let Shape::Line { start, end } = &mut p.shape {
                *end = (*start + *end) * 0.5;
                *end = *end + Point::new(-3., 4.);
                *start = *start + Point::new(-3., 4.);
            }
            p.id.push('b');
            slider.push(p);
        }
        assert!(collect(&slider).is_empty());
    }
}
