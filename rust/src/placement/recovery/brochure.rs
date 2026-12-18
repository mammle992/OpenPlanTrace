//! A second native path sometimes traces every vertex of a wall silhouette,
//! including each return at the windows. Use the common geometry of both
//! contours. This does not add an opacity receipt to the paint inventory.
use super::{PageScan, Point, Row, Shape, WORK, fills};
use crate::{
    finish_visibility::{VisibilityStatus, VisiblePanel},
    model::Primitive,
    placement::slabs,
};
use std::collections::{HashMap, HashSet};

fn path(id: &str, prefix: &str) -> Option<u64> {
    let n = id
        .strip_prefix(prefix)?
        .strip_suffix(":subpath:1")?
        .parse()
        .ok()?;
    (n > 0).then_some(n)
}

fn contour(p: &Primitive, filled: bool) -> Option<&[Point]> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: ink,
    } = &p.shape
    else {
        return None;
    };
    if *ink != filled
        || p.layer.is_some()
        || p.layer_category_override.is_some()
        || !(4..=97).contains(&points.len())
    {
        return None;
    }
    let end = points.len() - usize::from(points.first() == points.last());
    (4..=96).contains(&end).then_some(&points[..end])
}

fn pair(a: &[Point], b: &[Point]) -> Vec<[Point; 4]> {
    if a.len() != b.len() || a.is_empty() {
        return vec![];
    }
    let delta = a
        .iter()
        .zip(b)
        .map(|(a, b)| a.distance(*b))
        .fold(0., f64::max);
    let outlines = slabs::inscribed(b);
    let mut out = vec![];
    for [p, _, q, _] in slabs::inscribed(a) {
        // All vertices of the two contours, not just their bounding boxes,
        // must agree within rounding error at this section's own scale.
        let tol = 0.001 * (q.x - p.x).min(q.y - p.y);
        if delta > tol {
            continue;
        }
        let mut matches = outlines
            .iter()
            .filter(|[s, _, t, _]| p.distance(*s) <= tol && q.distance(*t) <= tol);
        let Some([s, _, t, _]) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            continue;
        }
        let x = p.x.max(s.x);
        let y = p.y.max(s.y);
        let r = q.x.min(t.x);
        let d = q.y.min(t.y);
        out.push([
            Point::new(x, y),
            Point::new(r, y),
            Point::new(r, d),
            Point::new(x, d),
        ]);
    }
    let n = out.len();
    let mut widened = vec![false; n];
    for i in 0..n {
        for j in i + 1..n {
            if widened[i] || widened[j] {
                continue;
            }
            let Some(gap) = between(out[i], out[j]) else {
                continue;
            };
            let overlap = out
                .iter()
                .enumerate()
                .filter(|(_, r)| intersects(**r, gap))
                .collect::<Vec<_>>();
            // A wider, short part of the same body is superseded only
            // where the whole station is contained longitudinally.
            if overlap
                .iter()
                .any(|(k, r)| *k >= n || widened[*k] || !wider_return(gap, **r))
            {
                continue;
            }
            if enclosed(a, gap) && enclosed(b, gap) {
                for (index, _) in overlap {
                    widened[index] = true;
                }
                out.push(gap);
            }
        }
    }
    out.into_iter()
        .enumerate()
        .filter_map(|(i, r)| (i >= n || !widened[i]).then_some(r))
        .collect()
}

fn wider_return([a, _, b, _]: [Point; 4], [c, _, d, _]: [Point; 4]) -> bool {
    if b.y - a.y > b.x - a.x {
        c.y >= a.y && d.y <= b.y && c.x <= a.x && d.x >= b.x && d.x - c.x <= 1.15 * (b.x - a.x)
    } else {
        c.x >= a.x && d.x <= b.x && c.y <= a.y && d.y >= b.y && d.y - c.y <= 1.15 * (b.y - a.y)
    }
}

fn intersects([a, _, b, _]: [Point; 4], [c, _, d, _]: [Point; 4]) -> bool {
    a.x < d.x && b.x > c.x && a.y < d.y && b.y > c.y
}

// Where the contour thickens around a return, a station sweep can omit
// the intervening body. Only propose the two runs' exact common width.
fn between(a: [Point; 4], b: [Point; 4]) -> Option<[Point; 4]> {
    let v = a[2].y - a[0].y > a[2].x - a[0].x;
    let xy = |p: Point| if v { Point::new(p.y, p.x) } else { p };
    let (a0, a1, b0, b1) = (xy(a[0]), xy(a[2]), xy(b[0]), xy(b[2]));
    let width = (a1.y - a0.y).min(b1.y - b0.y);
    let x = a1.x.min(b1.x);
    let y = a0.x.max(b0.x);
    let l = a0.y.max(b0.y);
    let r = a1.y.min(b1.y);
    if y - x < 2. * width
        || y - x > (a1.x - a0.x).min(b1.x - b0.x)
        || (a0.y - b0.y).abs().max((a1.y - b1.y).abs()) > 0.01 * width
    {
        return None;
    }
    let p = xy(Point::new(x, l));
    let q = xy(Point::new(y, r));
    Some([p, Point::new(q.x, p.y), q, Point::new(p.x, q.y)])
}

// For a simple orthogonal contour, center inclusion and no boundary
// entering the open rectangle prove containment of the whole section.
fn enclosed(poly: &[Point], [a, _, b, _]: [Point; 4]) -> bool {
    let mid = (a + b) * 0.5;
    let mut inside = false;
    for (&p, &q) in poly.iter().zip(poly.iter().cycle().skip(1)) {
        if (p.x != q.x && p.y != q.y)
            || (p.x.min(q.x) < b.x
                && p.x.max(q.x) > a.x
                && p.y.min(q.y) < b.y
                && p.y.max(q.y) > a.y)
        {
            return false;
        }
        if (p.y > mid.y) != (q.y > mid.y) && p.x > mid.x {
            inside = !inside
        }
    }
    inside
}

struct Cover {
    order: usize,
    min: Point,
    max: Point,
    image: bool,
}

fn cover(order: usize, p: &Primitive) -> Option<Cover> {
    let (min, max, image) = match &p.shape {
        Shape::Image { min, max } => (*min, *max, true),
        Shape::Polyline {
            filled: true,
            points,
            ..
        } => {
            let mut lo = *points.first()?;
            let mut hi = lo;
            for pt in points {
                lo.x = lo.x.min(pt.x);
                lo.y = lo.y.min(pt.y);
                hi.x = hi.x.max(pt.x);
                hi.y = hi.y.max(pt.y);
            }
            (lo, hi, false)
        }
        _ => return None,
    };
    Some(Cover {
        order,
        min,
        max,
        image,
    })
}

impl Cover {
    fn blocks(&self, order: usize, [a, _, b, _]: [Point; 4]) -> bool {
        // Unknown filled shapes may mask an aperture even if its hinge
        // symbol was missed. Exclude images in either paint order.
        (self.image || self.order > order)
            && self.min.x < b.x
            && self.max.x > a.x
            && self.min.y < b.y
            && self.max.y > a.y
    }
}

fn exposed(order: usize, mut r: [Point; 4], masks: &[Cover]) -> Option<[Point; 4]> {
    // Dimension arrows can touch an outer face. Keep only the common
    // full-length interior under tiny edge intrusions. Never bridge a mask.
    let width = r[2].x - r[0].x;
    let height = r[2].y - r[0].y;
    let vertical = height > width;
    let normal = |p: Point| if vertical { p.x } else { p.y };
    let (mut a, mut b) = (normal(r[0]), normal(r[2]));
    for m in masks.iter().filter(|m| m.blocks(order, r)) {
        if m.image {
            return None;
        }
        if normal(m.min) <= a {
            a = a.max(normal(m.max))
        } else if normal(m.max) >= b {
            b = b.min(normal(m.min))
        } else {
            return None;
        }
        if b - a < 0.99 * width.min(height) {
            return None;
        }
    }
    if vertical {
        r[0].x = a;
        r[3].x = a;
        r[1].x = b;
        r[2].x = b;
    } else {
        r[0].y = a;
        r[1].y = a;
        r[2].y = b;
        r[3].y = b;
    }
    Some(r)
}

fn separate(order: usize, r: [Point; 4], masks: &[Cover]) -> Vec<[Point; 4]> {
    if let Some(c) = exposed(order, r, masks) {
        return vec![c];
    }
    // One interior crossing may interrupt a long run. Withhold its
    // entire axial extent on both faces and require two long remnants.
    let mut hits = masks.iter().filter(|m| m.blocks(order, r));
    let Some(m) = hits.next() else { return vec![] };
    if m.image || hits.next().is_some() {
        return vec![];
    }
    let mut a = r;
    let mut b = r;
    let w = r[2].x - r[0].x;
    let h = r[2].y - r[0].y;
    if h > w {
        if m.min.y - r[0].y < 3. * w || r[2].y - m.max.y < 3. * w || m.max.y - m.min.y > 2. * w {
            return vec![];
        }
        a[2].y = m.min.y;
        a[3].y = m.min.y;
        b[0].y = m.max.y;
        b[1].y = m.max.y;
    } else {
        if m.min.x - r[0].x < 3. * h || r[2].x - m.max.x < 3. * h || m.max.x - m.min.x > 2. * h {
            return vec![];
        }
        a[1].x = m.min.x;
        a[2].x = m.min.x;
        b[0].x = m.max.x;
        b[3].x = m.max.x;
    }
    vec![a, b]
}

pub(super) fn select(page: &PageScan) -> Vec<Row> {
    if page.pdf_input.is_none()
        || !page
            .finish_visibility
            .as_ref()
            .is_some_and(|v| v.status == VisibilityStatus::Available)
        || page.primitives.len() > 20_000
    {
        return vec![];
    }
    let prefix = format!("pdf:p{}:path:", page.page_number);
    let detected: HashSet<&str> = page
        .walls
        .iter()
        .filter(|w| !w.id.starts_with(super::PREFIX))
        .flat_map(|w| w.source_ids.iter().map(String::as_str))
        .collect();
    let mut cells = vec![];
    let mut traces = HashMap::new();
    let mut work = 0usize;
    let mut anchors = 0;
    for (i, w) in page.primitives.windows(2).enumerate() {
        let (fill, stroke) = (&w[0], &w[1]);
        let (Some(p), Some(q)) = (contour(fill, true), contour(stroke, false)) else {
            continue;
        };
        let Some(id) = path(&fill.id, &prefix) else {
            continue;
        };
        let Some(next) = id.checked_add(1) else {
            continue;
        };
        if Some(next) != path(&stroke.id, &prefix) {
            continue;
        }
        work += p.len() * p.len() + q.len() * q.len();
        if work > WORK / 4 {
            return vec![];
        }
        let sections = pair(p, q);
        if sections.is_empty() {
            continue;
        }
        if p.len() >= 8
            && (detected.contains(fill.id.as_str()) || detected.contains(stroke.id.as_str()))
        {
            anchors += 1;
        }
        traces.insert(fill.id.as_str(), stroke.id.as_str());
        for r in sections {
            cells.push((i, r));
            if cells.len() > 1024 {
                return vec![];
            }
        }
    }
    // Require independent complex contours already recognized by the wall
    // detector. Repeated rectangles in a furniture schedule cannot seed this.
    if anchors < 3 || traces.len() < 4 {
        return vec![];
    }
    let covers = page
        .primitives
        .iter()
        .enumerate()
        .filter(|(_, p)| !traces.contains_key(p.id.as_str()))
        .filter_map(|(i, p)| cover(i, p))
        .collect::<Vec<_>>();
    if work + 2 * cells.len() * covers.len() > WORK {
        return vec![];
    }
    let mut observed = vec![];
    for (i, r) in cells {
        for corners in separate(i, r, &covers) {
            observed.push(VisiblePanel {
                source_ids: vec![page.primitives[i].id.clone()],
                corners,
            });
        }
    }
    // The shared selector also requires two distinct repeated thicknesses,
    // both axes, a genuine intersection, and no competing parallel face.
    let mut rows = fills::select_observed(page, &observed);
    for (w, proof) in &mut rows {
        for id in &w.source_ids {
            if let Some(trace) = traces.get(id.as_str()) {
                proof.push((*trace).to_owned());
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path_with_return() -> Vec<Point> {
        [
            (0., 0.),
            (80., 0.),
            (80., 4.),
            (38., 4.),
            (38., 28.),
            (36., 28.),
            (36., 4.),
            (0., 4.),
        ]
        .map(|(x, y)| Point::new(x, y))
        .to_vec()
    }
    #[test]
    fn common_material_stops_at_observed_jamb() {
        let p = path_with_return();
        let mut q = p.clone();
        q[1].x -= 0.0004;
        q[2].x -= 0.0004;
        let r = pair(&p, &q);
        assert_eq!(r.len(), 3);
        assert!(r.iter().all(|s| s[2].x <= q[1].x));
        q[4].x -= 0.5;
        assert!(pair(&p, &q).is_empty());
        assert!(pair(&p, &q[..7]).is_empty());
    }
    #[test]
    fn strict_later_cover_and_image_veto() {
        let p = path_with_return();
        let r = pair(&p, &p)
            .into_iter()
            .find(|b| b[2].y - b[0].y > b[2].x - b[0].x)
            .unwrap();
        let mut c = Cover {
            order: 4,
            min: r[0],
            max: r[2],
            image: false,
        };
        assert!(c.blocks(2, r));
        assert!(exposed(2, r, std::slice::from_ref(&c)).is_none());
        assert!(!c.blocks(6, r));
        c.max.x = r[0].x + 0.01;
        assert_eq!(
            exposed(2, r, std::slice::from_ref(&c)).unwrap()[0].x,
            c.max.x
        );
        c.image = true;
        assert!(exposed(2, r, std::slice::from_ref(&c)).is_none());
        assert!(c.blocks(6, r));
        c.min.x = r[2].x;
        assert!(!c.blocks(6, r));
        assert_eq!(path("pdf:p1:path:2:subpath:1:clip:1", "pdf:p1:path:"), None);
    }
    #[test]
    fn a_true_notch_or_cover_never_becomes_a_continuous_wall() {
        let poly = path_with_return();
        let r = [
            Point::new(0., 0.),
            Point::new(80., 0.),
            Point::new(80., 4.),
            Point::new(0., 4.),
        ];
        assert!(enclosed(&poly, r));
        let mut clipped = poly.clone();
        clipped[4].y = 2.;
        clipped[5].y = 2.;
        assert!(!enclosed(&clipped, r));
        let c = Cover {
            image: false,
            order: 9,
            min: Point::new(28., 3.),
            max: Point::new(32., 8.),
        };
        let halves = separate(1, r, &[c]);
        assert_eq!(halves.len(), 2);
        assert_eq!(halves[0][2].x, 28.);
        assert_eq!(halves[1][0].x, 32.);
    }
}
