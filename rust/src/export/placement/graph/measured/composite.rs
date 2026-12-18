//! Follow visible, layered wall cores through a measured corner. The
//! projections below only add incidence. They cannot grow a physical span.
use super::super::assembly::{LiningContact, apertures, intersects_aperture};
use super::{Graph, HashMap, PageScan, Point, Wall, json, point_key};
use crate::model::Shape;
use crate::placement::composite_stock;
use std::collections::HashSet;

struct Core<'a> {
    id: &'a str,
    layer: Option<&'a str>,
    ring: &'a [Point],
}
type Bands<'a> = HashMap<&'a str, Vec<Core<'a>>>;

fn stock<'a>(
    page: &'a PageScan,
    walls: &HashMap<&'a str, &'a Wall>,
) -> Option<(Vec<&'a Wall>, Bands<'a>)> {
    let list: Vec<_> = page
        .walls
        .iter()
        .filter(|w| {
            composite_stock::is_stock(w) && w.curve.is_none() && walls.contains_key(w.id.as_str())
        })
        .collect();
    if !(2..=192).contains(&list.len()) {
        return None;
    }
    let paint = &page.finish_visibility.as_ref()?.composite_paint_ids;
    let map: HashMap<_, _> = page
        .primitives
        .iter()
        .filter(|p| paint.binary_search(&p.id).is_ok())
        .map(|p| (p.id.as_str(), p))
        .collect();
    let mut bands = Bands::new();
    for &w in &list {
        let d = (w.end - w.start).unit();
        if w.source_ids.len() > 256 {
            return None;
        }
        for id in &w.source_ids {
            let Some(p) = map.get(id.as_str()) else {
                continue;
            };
            let Shape::Polyline {
                points,
                filled: true,
                ..
            } = &p.shape
            else {
                continue;
            };
            if !(4..=10).contains(&points.len()) {
                continue;
            }
            let mut heights = points.iter().map(|&p| d.cross(p - w.start));
            let (lo, hi) = heights
                .by_ref()
                .fold((f64::MAX, f64::MIN), |(a, b), h| (a.min(h), b.max(h)));
            if lo < -0.08 * w.thickness
                && hi > 0.08 * w.thickness
                && (hi - lo) <= w.thickness * 1.005
            {
                bands.entry(&w.id).or_default().push(Core {
                    id,
                    layer: p.layer.as_deref(),
                    ring: points,
                });
            }
        }
    }
    Some((list, bands))
}

// Use signed half planes of an authored convex polygon. The tolerance
// accounts for independent rounding of the two CAD plies at their seam.
fn covers(r: &[Point], p: Point, eps: f64) -> bool {
    let (mut pos, mut neg) = (false, false);
    for i in 0..r.len() {
        let a = r[i];
        let axis = r[(i + 1) % r.len()] - a;
        if axis.norm() < 1e-9 {
            continue;
        }
        let z = axis.unit().cross(p - a);
        pos |= z > eps;
        neg |= z < -eps;
    }
    pos != neg
}

pub(super) fn through<'a>(
    page: &'a PageScan,
    walls: &HashMap<&'a str, &'a Wall>,
    lining: &mut Vec<LiningContact<'a>>,
) {
    let Some((list, bands)) = stock(page, walls) else {
        return;
    };
    let open = apertures(page);
    if open.len().saturating_mul(list.len()) > 500_000 {
        return;
    }
    for &w in &list {
        let Some(stems) = bands.get(w.id.as_str()) else {
            continue;
        };
        for (tip, away) in [(w.start, w.end), (w.end, w.start)] {
            if lining.iter().any(|l| l.ends.contains(&tip)) {
                continue;
            }
            let d = (tip - away).unit();
            let mut candidates = Vec::new();
            for &host in &list {
                let axis = (host.end - host.start).unit();
                if axis.dot(d).abs() > 1e-7 {
                    continue;
                }
                let x = (tip - host.start).dot(axis);
                let t = host.thickness;
                if x < 0.48 * w.thickness || x > host.start.distance(host.end) - 0.48 * w.thickness
                {
                    continue;
                }
                let q = host.start + axis * x;
                let eps = 0.002 * t.min(w.thickness);
                let depth = d.dot(q - tip);
                if (depth - t * 0.5).abs() > eps {
                    continue;
                }
                let Some(main) = bands
                    .get(host.id.as_str())
                    .and_then(|bs| bs.iter().find(|b| covers(b.ring, q, eps)))
                else {
                    continue;
                };
                let Some(stem) = stems
                    .iter()
                    .find(|b| b.id != main.id && covers(b.ring, tip - d * w.thickness * 0.15, eps))
                else {
                    continue;
                };
                if intersects_aperture(
                    &open,
                    (q + tip) * 0.5,
                    axis,
                    d,
                    w.thickness * 0.49,
                    depth * 0.5,
                ) {
                    continue;
                }
                candidates.push(LiningContact {
                    walls: [&w.id, &host.id],
                    ends: [tip, q],
                    sources: vec![stem.id, main.id],
                });
            }
            if candidates.len() == 1 {
                lining.push(candidates.pop().unwrap());
            }
        }
    }
}

fn seam(a: &[Point], b: &[Point], hub: Point, d: Point, t: f64) -> bool {
    let e = t * 0.002;
    for i in 0..a.len() {
        let u = a[i];
        let v = a[(i + 1) % a.len()];
        if u.distance(v) < 0.36 * t
            || !(0.67..0.75).contains(&(v - u).unit().dot(d).abs())
            || crate::model::on_segment(hub, u, v).0.distance(hub) > e
        {
            continue;
        }
        if (0..b.len()).any(|j| {
            let x = b[j];
            let y = b[(j + 1) % b.len()];
            (u.distance(x) <= e && v.distance(y) <= e) || (v.distance(x) <= e && u.distance(y) <= e)
        }) {
            return true;
        }
    }
    false
}

pub(super) fn elbows<'a>(
    g: &mut Graph<'a>,
    page: &'a PageScan,
    walls: &HashMap<&'a str, &'a Wall>,
) {
    let Some((list, bands)) = stock(page, walls) else {
        return;
    };
    let open = apertures(page);
    let mut ends = Vec::new();
    for w in list {
        let Some(cores) = bands.get(w.id.as_str()) else {
            continue;
        };
        for (p, other) in [(w.start, w.end), (w.end, w.start)] {
            let Some(&n) = g.at.get(&point_key(p)) else {
                continue;
            };
            if g.vertices[n].degree == 1 && g.solids.contains(&(w.id.as_str(), n)) {
                ends.push((w, cores, p, (p - other).unit(), n));
            }
        }
    }
    let mut pairs = Vec::new();
    let mut used = HashSet::new();
    let mut ambiguous = HashSet::new();
    let mut budget = 4_000_000usize;
    for (i, &(a, ca, p, d, x)) in ends.iter().enumerate() {
        for &(b, cb, q, f, y) in &ends[i + 1..] {
            let t = a.thickness.max(b.thickness);
            if a.id == b.id
                || (a.thickness - b.thickness).abs() > 0.005 * t
                || d.dot(f).abs() > 1e-7
                || ((q - p).dot(d) - b.thickness * 0.5).abs() > 0.002 * t
                || ((p - q).dot(f) - a.thickness * 0.5).abs() > 0.002 * t
            {
                continue;
            }
            let h = p + d * (q - p).dot(d);
            if g.at.contains_key(&point_key(h)) {
                continue;
            }
            let Some(left) = budget.checked_sub(open.len() + ca.len() * cb.len() * 100) else {
                return;
            };
            budget = left;
            if intersects_aperture(&open, h, d, f, 0.49 * t, 0.49 * t) {
                continue;
            }
            let Some(proof) = ca.iter().find_map(|u| {
                cb.iter()
                    .find(|v| {
                        u.layer == v.layer
                            && u.id != v.id
                            && covers(u.ring, p, 0.002 * t)
                            && covers(v.ring, q, 0.002 * t)
                            && seam(u.ring, v.ring, h, d, t)
                    })
                    .map(|v| [u.id, v.id])
            }) else {
                continue;
            };
            for k in [point_key(h), point_key(p), point_key(q)] {
                if !used.insert(k) {
                    ambiguous.insert(k);
                }
            }
            pairs.push(([x, y], h, [&a.id, &b.id], proof));
        }
    }
    for (i, (vertices, h, ids, proof)) in pairs.into_iter().enumerate() {
        if ambiguous.contains(&point_key(h))
            || vertices
                .iter()
                .any(|&v| ambiguous.contains(&point_key(g.vertices[v].position)))
        {
            continue;
        }
        let center = g.node(h);
        let page = g.page;
        for v in vertices {
            if let Some(row) = g.link(v, center, &[]) {
                row["connectionId"] = json!(format!("p{page}:composite-joint:{}", i + 1));
                row["connectionKind"] = json!("SourceBackedLiningContact");
                row["materialWallIds"] = json!(ids);
                row["sourceIds"] = json!(proof);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_shared_core_diagonal_supports_the_joint() {
        for scale in [0.125, 1., 50.] {
            let p = |x, y| Point::new(4. + x * scale, 6. + y * scale);
            let a = [p(-2., -2.), p(2., 2.), p(2., 32.), p(-2., 32.)];
            let mut b = [p(-2., -2.), p(2., 2.), p(33., 2.), p(33., -2.)];
            let d = Point::new(1., 0.);
            assert!(seam(&a, &b, p(0., 0.), d, 6. * scale));
            assert!(covers(&a, p(0., 2.), 1e-6));
            assert!(!covers(&a, p(2., 0.), 1e-6));
            assert!(!seam(&a, &b, p(3., 0.), d, 6. * scale));
            b[1] = p(2., 2.1);
            assert!(!seam(&a, &b, p(0., 0.), d, 6. * scale));
        }
    }
}
