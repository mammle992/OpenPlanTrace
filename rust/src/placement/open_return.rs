//! A pair of thin, folded outlines around free-standing posts can depict
//! a roof or deck perimeter. Without independent material evidence keep
//! the entire three-sided return in review.
use super::{WallDecision, WallReason, WallStatus};
use crate::model::{PageScan, Point, Primitive, Shape};
use std::collections::BTreeMap;

fn post(p: &Primitive) -> Option<(Point, f64, f64)> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: false,
    } = &p.shape
    else {
        return None;
    };
    let [a, b, c, d] = points.as_slice() else {
        return None;
    };
    let size = a.distance(*b);
    let pen = p.stroke_width?;
    if size <= 0.
        || pen <= 0.
        || (a.distance(*d) - size).abs() > 0.03 * size
        || (*a + *c - *b - *d).norm() > 0.01 * size
        || (*b - *a).unit().dot((*d - *a).unit()).abs() > 0.01
    {
        return None;
    }
    Some(((*a + *c) * 0.5, size, pen))
}

fn flanked(path: [Point; 4], t: f64, pen: f64, posts: &[(Point, f64, f64)]) -> bool {
    let [a, b, c, d] = path;
    let axis = (c - b).unit();
    let depth = (a - b).unit();
    if t <= 0.
        || b.distance(c) < 12. * t
        || !(2.0..=12.).contains(&(a.distance(b) / t))
        || (a - b - d + c).norm() > t * 0.05
        || axis.dot(depth).abs() > 0.01
        || t < 12. * pen
    {
        return false;
    }
    let mut sides = [None, None];
    for &(pt, size, weight) in posts {
        if weight < 1.5 * pen || !(0.4..=1.3).contains(&(size / t)) {
            continue;
        }
        for (i, (at, dir)) in [(b, axis), (c, axis * (-1.))].into_iter().enumerate() {
            let v = pt - at;
            // Check clearance to the edge of the post. A centre-distance
            // cutoff tied only to the outline thickness misses smaller posts.
            let inset = |u: Point| {
                let distance = v.dot(u);
                let projected_half = size * 0.5 * (u.x.abs() + u.y.abs());
                distance > projected_half + t * 0.08 && distance < t * 1.7
            };
            if inset(dir) && inset(depth) {
                if sides[i].is_some() {
                    return false;
                }
                sides[i] = Some((size, v.dot(depth)));
            }
        }
    }
    matches!(sides,[Some((s,x)),Some((u,y))] if (s-u).abs()<0.04*t && (x-y).abs()<0.04*t)
}
pub(super) fn withhold(page: &PageScan, ds: &mut [WallDecision]) {
    let mut groups = BTreeMap::new();
    for (i, d) in ds.iter().enumerate() {
        if d.status == WallStatus::Ready
            && d.reason == WallReason::ContrastingBentWallFaces
            && d.support_source_ids.len() == 2
            && d.opening_ids.is_empty()
        {
            groups
                .entry(&d.support_source_ids)
                .or_insert_with(Vec::new)
                .push(i)
        }
    }
    if groups.is_empty() {
        return;
    }
    let posts = page.primitives.iter().filter_map(post).collect::<Vec<_>>();
    if posts.len() < 2 || groups.len().saturating_mul(posts.len()) > 1_000_000 {
        return;
    }
    let by_id: std::collections::HashMap<_, _> =
        page.primitives.iter().map(|p| (&p.id, p)).collect();
    let mut hold = vec![];
    for (sources, ids) in groups {
        if ids.len() != 3 {
            continue;
        }
        let t = page.walls[ids[0]].thickness;
        if ids
            .iter()
            .any(|&i| (page.walls[i].thickness - t).abs() > t * 0.01)
        {
            continue;
        }
        if sources.iter().any(|k| {
            let Some(p) = by_id.get(k) else { return false };
            let Shape::Polyline {
                points,
                closed: false,
                filled: false,
            } = &p.shape
            else {
                return false;
            };
            let Ok(path) = points.as_slice().try_into() else {
                return false;
            };
            p.stroke_width
                .is_some_and(|pen| flanked(path, t, pen, &posts))
        }) {
            hold.extend(ids)
        }
    }
    for i in hold {
        ds[i].status = WallStatus::Review;
        ds[i].reason = WallReason::DetachedPostOutline;
    }
}
#[test]
fn both_returns_need_separate_aligned_post_outlines() {
    let p = Point::new;
    let path = [p(40., 0.), p(0., 0.), p(0., 195.), p(40., 195.)];
    let posts = [(p(8., 8.), 6., 0.8), (p(8., 187.), 6., 0.8)];
    assert!(flanked(path, 10., 0.35, &posts));
    assert!(flanked(
        path,
        10.,
        0.35,
        &[posts[0], (p(8., 190.4), 6., 0.8)]
    ));
    assert!(!flanked(
        path,
        10.,
        0.35,
        &[posts[0], (p(8., 192.4), 6., 0.8)]
    ));
    assert!(!flanked(path, 10., 0.35, &posts[..1]));
    assert!(!flanked(
        path,
        10.,
        0.35,
        &[posts[0], (p(9., 187.), 6., 0.8)]
    ));
    assert!(!flanked(path, 10., 0.8, &posts));
}
