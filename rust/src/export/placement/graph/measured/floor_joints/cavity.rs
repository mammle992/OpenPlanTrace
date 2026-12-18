//! A cavity has one placement axis and one or more measured plies. Accept a
//! contact from the opposite side only when a continuous painted patch spans
//! both plies, including their seam and any oblique end cuts.
use super::*;
use crate::{
    model::Shape,
    placement::{WallReason, wall_layers},
};

struct Fill<'a> {
    id: &'a str,
    points: &'a [Point],
    low: Point,
    high: Point,
}
pub(super) struct Layers<'a> {
    leaf: HashMap<&'a str, &'a Wall>,
    paint: Vec<Fill<'a>>,
}

impl<'a> Layers<'a> {
    pub(super) fn new(page: &'a PageScan) -> Self {
        let leaf: HashMap<_, _> = wall_layers::layers(page)
            .filter(|l| l.decision.reason == WallReason::SourceBoundedCavityWallLeaf)
            .map(|l| (l.owner_id, l.wall))
            .collect();
        if leaf.is_empty() {
            return Self {
                leaf,
                paint: vec![],
            };
        }
        let cert: HashSet<_> = page
            .placement_paint_ids
            .iter()
            .flatten()
            .chain(page.placement_polygon_paint_ids.iter().flatten())
            .chain(
                page.placement_contact_paint
                    .iter()
                    .filter(|r| r.occluder_source_ids.is_empty())
                    .map(|r| &r.source_id),
            )
            .collect();
        let paint = page
            .primitives
            .iter()
            .filter_map(|p| {
                if !cert.contains(&p.id)
                    || !p.layer.as_deref().is_some_and(crate::layers::is_named_wall)
                    || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
                {
                    return None;
                }
                let Shape::Polyline {
                    points,
                    filled: true,
                    closed: true,
                } = &p.shape
                else {
                    return None;
                };
                let points = if points.first() == points.last() {
                    points.get(..points.len().checked_sub(1)?)?
                } else {
                    points.as_slice()
                };
                if !(3..=16).contains(&points.len()) {
                    return None;
                }
                let (low, high) = bounds(points);
                Some(Fill {
                    id: &p.id,
                    points,
                    low,
                    high,
                })
            })
            .collect();
        Self { leaf, paint }
    }

    pub(super) fn receiving(&self, owner: &Wall, tip: Point, hit: Point) -> Option<&'a Wall> {
        let leaf = *self.leaf.get(owner.id.as_str())?;
        let range = tip.distance(hit);
        let cross = (hit - tip).unit();
        let dist = (leaf.start - tip).dot(cross);
        let eps = roundoff(owner);
        if dist < leaf.thickness * 0.5 - eps
            || dist > leaf.thickness + eps
            || range > 2.6 * owner.thickness
            || range - dist < (owner.thickness + leaf.thickness) * 0.5 - eps
            || (leaf.end - leaf.start).unit().dot(cross).abs() > 1e-10
            || hit.distance(owner.start).min(hit.distance(owner.end)) <= eps
        {
            return None;
        }
        Some(leaf)
    }

    pub(super) fn certify(
        &self,
        patch: [Point; 4],
        host: &Wall,
        leaf: &Wall,
        eps: f64,
        budget: &mut usize,
    ) -> Option<Vec<&'a str>> {
        *budget = budget.checked_sub(self.paint.len())?;
        let (lo, hi) = bounds(&patch);
        let mut ids = vec![];
        let mut remaining = vec![patch.to_vec()];
        for cell in &self.paint {
            if cell.high.x <= lo.x + eps
                || cell.high.y <= lo.y + eps
                || cell.low.x >= hi.x - eps
                || cell.low.y >= hi.y - eps
            {
                continue;
            }
            if ids.len() >= 32 {
                return None;
            }
            *budget = budget.checked_sub(cell.points.len() * remaining.len() * 32)?;
            let mut next = vec![];
            let mut used = false;
            for poly in remaining {
                used |= subtract(poly, cell.points, eps, &mut next)?;
                if next.len() > 48 {
                    return None;
                }
            }
            if used {
                ids.push(cell.id);
            }
            remaining = next;
            if remaining.is_empty() {
                break;
            }
        }
        (remaining.is_empty()
            && [host, leaf]
                .iter()
                .all(|w| w.source_ids.iter().any(|s| ids.contains(&s.as_str()))))
        .then_some(ids)
    }
}

fn bounds(p: &[Point]) -> (Point, Point) {
    p.iter().fold((p[0], p[0]), |(a, b), q| {
        (
            Point::new(a.x.min(q.x), a.y.min(q.y)),
            Point::new(b.x.max(q.x), b.y.max(q.y)),
        )
    })
}

// Clip a convex remainder against one source cell. Every outside piece
// stays in the residual union until another certified cell covers it.
fn subtract(
    mut poly: Vec<Point>,
    fill: &[Point],
    eps: f64,
    out: &mut Vec<Vec<Point>>,
) -> Option<bool> {
    let sign = fill
        .iter()
        .skip(1)
        .zip(fill.iter().skip(2))
        .map(|(&a, &b)| (a - fill[0]).cross(b - fill[0]))
        .sum::<f64>()
        .signum();
    for (i, &a) in fill.iter().enumerate() {
        let axis = (fill[(i + 1) % fill.len()] - a).unit() * sign;
        let d = |p: Point| axis.cross(p - a);
        if axis.norm() < 0.99 || fill.iter().any(|&p| d(p) < -eps) {
            return None;
        }
        if poly.iter().all(|&p| d(p) >= -eps) {
            continue;
        }
        if poly.iter().all(|&p| d(p) <= eps) {
            out.push(poly);
            return Some(false);
        }
        let mut keep = vec![];
        let mut outside = vec![];
        for (j, &p) in poly.iter().enumerate() {
            let q = poly[(j + 1) % poly.len()];
            let (x, y) = (d(p), d(q));
            if x >= 0. {
                keep.push(p);
            }
            if x <= 0. {
                outside.push(p);
            }
            if (x < 0. && y > 0.) || (x > 0. && y < 0.) {
                let split = p + (q - p) * (x / (x - y));
                keep.push(split);
                outside.push(split);
            }
        }
        if keep.len() < 3 || outside.len() < 3 {
            return None;
        }
        out.push(outside);
        poly = keep;
    }
    Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_sloped_faces_must_cover_every_part_of_the_contact() {
        let p = Point::new;
        let patch = vec![p(1., 1.), p(8., 1.), p(8., 4.), p(1., 4.)];
        let one = [p(0., 0.), p(2., 0.), p(6., 5.), p(0., 5.)];
        let other = |gap: f64| [p(2. + gap, 0.), p(6. + gap, 5.), p(9., 5.), p(9., 0.)];
        let residual = |gap: f64| {
            let mut left = vec![];
            assert_eq!(subtract(patch.clone(), &one, 1e-12, &mut left), Some(true));
            assert_eq!(left.len(), 1);
            let mut last = vec![];
            assert_eq!(
                subtract(left.pop().unwrap(), &other(gap), 1e-12, &mut last),
                Some(true)
            );
            last
        };
        assert!(residual(0.).is_empty());
        assert!(!residual(0.00001).is_empty());
    }

    #[test]
    fn concave_source_cannot_hide_a_notch() {
        let p = Point::new;
        let patch = vec![p(1., 1.), p(8., 1.), p(8., 4.), p(1., 4.)];
        let notched = [p(0., 0.), p(8., 0.), p(6., 3.), p(8., 5.), p(0., 5.)];
        assert!(subtract(patch, &notched, 1e-12, &mut vec![]).is_none());
    }
}
