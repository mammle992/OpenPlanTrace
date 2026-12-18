//! A diagonal facade may already have a proved seam between its own
//! terminals. Split it only where an authored mitred partition shares its
//! full end face with one of the seam's unobscured structural polygons.
use super::*;
use crate::{model::Shape, placement::WallReason};

pub(super) fn quad(shape: &Shape) -> Option<[Point; 4]> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: true,
    } = shape
    else {
        return None;
    };
    match points.as_slice() {
        [a, b, c, d] if a != d => Some([*a, *b, *c, *d]),
        [a, b, c, d, e] if a == e => Some([*a, *b, *c, *d]),
        _ => None,
    }
}

pub(super) fn inside(q: [Point; 4], p: Point) -> bool {
    // Require convexity so that a segment between contained points is
    // itself contained. Allow points exactly on the shared edge.
    let mut sign = 0.;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let c = q[(i + 2) % 4];
        let cross = (b - a).cross(c - a);
        if i == 0 {
            sign = cross.signum();
        }
        if sign * cross <= 0. || sign * (b - a).cross(p - a) < 0. {
            return false;
        }
    }
    true
}

fn shared_face(a: [Point; 4], b: [Point; 4], tip: Point, hub: Point, width: f64, eps: f64) -> bool {
    if !inside(a, tip) || !inside(b, hub) {
        return false;
    }
    let axis = (hub - tip).unit();
    (0..4).any(|i| {
        let (u, v) = (a[i], a[(i + 1) % 4]);
        (0..4).any(|j| b[j] == u && (b[(j + 1) % 4] == v || b[(j + 3) % 4] == v))
            && ((u - v).cross(axis).abs() - width).abs() <= eps
            && ((u + v - tip * 2.).cross(axis)).abs() <= eps
            && (u - tip).cross(v - tip) * (u - hub).cross(v - hub) < 0.
    })
}

#[test]
fn mitre_requires_a_full_shared_face_and_material_on_both_sides() {
    let p = Point::new;
    let stock = [p(0., 0.), p(12., 0.), p(10., 4.), p(0., 4.)];
    let contact = [p(12., 0.), p(18., 0.), p(16., 4.), p(10., 4.)];
    let valid = |q, hub| shared_face(stock, q, p(10., 2.), hub, 4., 1e-12);
    assert!(valid(contact, p(14., 2.)));
    assert!(!valid(contact, p(18., 2.)));
    let mut gap = contact;
    gap[3].x += 1e-7;
    assert!(!valid(gap, p(14., 2.)));
    let mut fold = contact;
    fold[2] = p(13., 1.);
    assert!(!valid(fold, p(14., 2.)));
}

pub(super) fn attach<'a>(
    g: &mut Graph<'a>,
    page: &'a PageScan,
    arms: &[Arm<'a>],
    links: &[(Point, Point, &'a ConnectionEdge)],
    incident: &HashMap<Key, Vec<usize>>,
    portals: &[[Point; 2]],
    replaced: &mut HashSet<&'a str>,
) {
    let Some(ids) = &page.placement_polygon_paint_ids else {
        return;
    };
    let decisions: HashMap<_, _> = page
        .placement_decisions
        .iter()
        .flatten()
        .filter(|d| d.reason == WallReason::SourceBoundedInteriorMitreStock)
        .map(|d| (d.wall_id.as_str(), d))
        .collect();
    if decisions.is_empty() {
        return;
    }
    let fills: HashSet<_> = ids
        .iter()
        .chain(
            page.placement_contact_paint
                .iter()
                .filter(|p| p.occluder_source_ids.is_empty())
                .map(|p| &p.source_id),
        )
        .collect();
    let cells: HashMap<_, _> = page
        .primitives
        .iter()
        .filter_map(|p| {
            (fills.contains(&p.id)
                && p.layer.as_deref().is_some_and(crate::layers::is_named_wall)
                && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall))
                .then(|| Some((p.id.as_str(), quad(&p.shape)?)))?
        })
        .collect();
    let at: HashMap<_, _> = arms.iter().map(|&a| (point_key(a.tip), a)).collect();
    let mut budget = 1_000_000usize;
    for &stem in arms {
        let Some(decision) = decisions.get(stem.wall.id.as_str()) else {
            continue;
        };
        let [source] = stem.wall.source_ids.as_slice() else {
            continue;
        };
        let Some(&stock) = cells.get(source.as_str()) else {
            continue;
        };
        if incident.contains_key(&point_key(stem.tip)) || g.vertices[stem.at].degree != 1 {
            continue;
        }
        let Some(left) = budget.checked_sub(links.len() + portals.len()) else {
            return;
        };
        budget = left;
        let mut found = None;
        for &(a, b, e) in links {
            if e.kind != ConnectionKind::MaterialContact
                || !e.opening_ids.is_empty()
                || e.wall_ids.len() != 2
                || replaced.contains(e.id.as_str())
                || a.distance(stem.tip) > 3. * stem.wall.thickness
                || b.distance(stem.tip) > 3. * stem.wall.thickness
            {
                continue;
            }
            let [Some(&l), Some(&r)] = [a, b].map(|p| at.get(&point_key(p))) else {
                continue;
            };
            if [l, r].iter().any(|arm| {
                g.vertices[arm.at].degree != 1
                    || !e.wall_ids.contains(&arm.wall.id)
                    || !incident
                        .get(&point_key(arm.tip))
                        .is_some_and(|v| v.len() == 1)
                    || !arm
                        .wall
                        .source_ids
                        .iter()
                        .any(|p| decision.support_source_ids.contains(p))
            }) || l.dir.dot(r.dir) > -0.999
                || stem.dir.dot(l.dir).abs() > 0.85
            {
                continue;
            }
            let k = (stem.tip - a).cross(stem.dir) / (b - a).cross(stem.dir);
            if !(0.1..0.9).contains(&k) {
                continue;
            }
            let hub = a + (b - a) * k;
            let reach = (stem.tip - hub).dot(stem.dir);
            if reach <= 0.
                || reach > l.wall.thickness
                || g.at.contains_key(&point_key(hub))
                || !e.source_ids.iter().any(|i| {
                    cells.get(i.as_str()).is_some_and(|&cell| {
                        shared_face(
                            stock,
                            cell,
                            stem.tip,
                            hub,
                            stem.wall.thickness,
                            roundoff(stem.wall),
                        )
                    })
                })
            {
                continue;
            }
            if found.replace((hub, l, r, e)).is_some() {
                found = None;
                break;
            }
        }
        let Some((center, l, r, e)) = found else {
            continue;
        };
        let axis = stem.dir;
        if intersects_aperture(
            portals,
            (center + stem.tip) * 0.5,
            axis,
            Point::new(-axis.y, axis.x),
            center.distance(stem.tip) * 0.5,
            stem.wall.thickness * 0.5,
        ) {
            continue;
        }
        let mut sources: Vec<_> = e.source_ids.iter().map(String::as_str).collect();
        sources.push(source.as_str());
        seams::hub(g, center, [l, r, stem], &format!("mitre:{}", e.id), sources);
        replaced.insert(e.id.as_str());
    }
}
