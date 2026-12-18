//! Two named floor finishes may meet with no wall. Preserve both measured
//! surfaces inside the one graph face. Never infer a new wall from a finish.
use super::*;
use crate::placement::enclosures::simple_ring;
use crate::room_labels::RoomAnnotation;

fn sides(p: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    p.iter().copied().zip(p.iter().copied().cycle().skip(1))
}

fn area(p: &[Point]) -> f64 {
    sides(p)
        .map(|(a, b)| (a - p[0]).cross(b - p[0]))
        .sum::<f64>()
        .abs()
        * 0.5
}

fn contained(p: &[Point], face: &[Point]) -> bool {
    p.iter().all(|&a| inside(a, face))
        && sides(p).all(|(a, b)| {
            sides(face).all(|(x, y)| {
                let c = (b - a).cross(x - a);
                let d = (b - a).cross(y - a);
                let u = (y - x).cross(a - x);
                let v = (y - x).cross(b - x);
                c * d > 0.
                    || u * v > 0.
                    || a.x.min(b.x) > x.x.max(y.x)
                    || x.x.min(y.x) > a.x.max(b.x)
                    || a.y.min(b.y) > x.y.max(y.y)
                    || x.y.min(y.y) > a.y.max(b.y)
            })
        })
}

// A full common edge, disjoint interiors on opposite sides and a wide,
// unobstructed opening. A short point contact is never sufficient.
fn open_seam(a: &[Point], b: &[Point], t: f64, walls: &[crate::model::Wall]) -> bool {
    let eps = 0.001 * t;
    for (x, y) in sides(a) {
        let len = x.distance(y);
        if len < 4. * t
            || !sides(b).any(|(p, q)| {
                (p.distance(x) <= eps && q.distance(y) <= eps)
                    || (p.distance(y) <= eps && q.distance(x) <= eps)
            })
        {
            continue;
        }
        let d = (y - x).unit();
        let left = |p: Point| d.cross(p - x);
        // Extrapolating a rounded end plane beyond its finite edge can
        // magnify a small angular error. Bound that growth by the ratio
        // of the off-edge projection to the observed common length.
        let tolerance = |p: Point| {
            let along = (p - x).dot(d);
            eps * (1. + ((-along).max(along - len).max(0.) / len).min(1.))
        };
        if ![1., -1.].into_iter().any(|s| {
            a.iter().all(|&p| s * left(p) >= -tolerance(p))
                && b.iter().all(|&p| s * left(p) <= tolerance(p))
        }) {
            continue;
        }
        // Include withheld axes. A missing separator is not evidence for an
        // open space just because the placement graph happens to be closed.
        return !walls.iter().any(|w| {
            let [l, r] = [w.start, w.end].map(|p| (p - x).dot(d));
            let [u, v] = [left(w.start), left(w.end)];
            if l.min(r) >= len - t || l.max(r) <= t || u.min(v) > t || u.max(v) < -t {
                return false;
            }
            if (v - u).abs() <= (r - l).abs() * 0.05 {
                return true;
            }
            // A perpendicular fitting can stop at the finish. Only a
            // genuine crossing or an axis along the seam divides it.
            if u.min(v) >= -eps || u.max(v) <= eps {
                return false;
            }
            let cut = l + (r - l) * (-u / (v - u));
            cut > t && cut < len - t
        });
    }
    false
}

pub(super) fn verify(
    page: &PageScan,
    tags: &[&RoomAnnotation],
    f: &Face,
    t: f64,
    work: &mut usize,
) -> Option<Value> {
    let [x, y] = tags else {
        return None;
    };
    let a = x.floor_footprint.as_ref()?;
    let b = y.floor_footprint.as_ref()?;
    let [p, q] = [&a.polygon, &b.polygon];
    if a.source_id == b.source_id
        || t <= 0.
        || !(4..=128).contains(&p.len())
        || !(4..=128).contains(&q.len())
        || x.area_source_ids.is_empty()
        || y.area_source_ids.is_empty()
        || x.area_source_ids
            .iter()
            .any(|id| y.area_source_ids.contains(id))
    {
        return None;
    }
    let n = p.len() + q.len();
    charge(work, n * (2 * f.polygon.len() + n * 3) + page.walls.len())?;
    for (u, r) in [(x, p), (y, q)] {
        if !simple_ring(r, t * 1e-7) || !inside(u.anchor, r) || !contained(r, &f.polygon) {
            return None;
        }
    }
    let [u, v] = [area(p), area(q)];
    if !((0.88..=1.).contains(&((u + v) / f.area))
        && (0.98..=1.02).contains(&((u / x.area_square_meters) / (v / y.area_square_meters)))
        && open_seam(p, q, t, &page.walls))
    {
        return None;
    }
    let mut zones = Vec::new();
    for (tag, floor) in [(x, a), (y, b)] {
        let mut row = json!({"floorSourceId":floor.source_id,"polygon":floor.polygon,
            "printedAreaSquareMeters":tag.area_square_meters,"areaSourceIds":tag.area_source_ids,
            "label":tag.label, "labelSourceId":tag.label_source_id});
        if tag.label.is_none()
            && let Some((text, id)) = footprint_label(page, tag, f, work)
            && !text.contains('�')
        {
            row["label"] = json!(text);
            row["labelSourceId"] = json!(id);
        }
        zones.push(row);
    }
    Some(Value::Array(zones))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn floor_changes_need_a_full_clear_seam_and_disjoint_interiors() {
        let rect = |x: f64, y: f64| {
            [
                Point::new(x, 0.),
                Point::new(x + 10., 0.),
                Point::new(x + 10., y),
                Point::new(x, y),
            ]
        };
        let a = rect(0., 10.);
        assert!(open_seam(&a, &rect(10.0002, 10.), 1., &[]));
        for b in [rect(10.1, 10.), rect(10., 9.), a, rect(9.6, 10.)] {
            assert!(!open_seam(&a, &b, 1., &[]));
        }
        let (_, mut w, _) = crate::openings::physical_jambs::tests::fixture();
        w.start = Point::new(10., 8.);
        w.end = Point::new(10., 2.);
        let check =
            |w: &crate::model::Wall| open_seam(&a, &rect(10., 10.), 1., std::slice::from_ref(w));
        assert!(!check(&w));
        w.start = Point::new(4., 5.);
        w.end = Point::new(10., 5.);
        assert!(check(&w));
        w.end = Point::new(11., 5.);
        assert!(!check(&w));
    }
}
