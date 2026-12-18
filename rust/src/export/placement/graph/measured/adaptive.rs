//! A verified endpoint may contact a physical face. Earlier versions were
//! conservative when the observed axis did not extend to the other axis.
//! Never use page proximity alone, or put material on the connector.
use super::super::assembly::{LiningContact, apertures, intersects_aperture};
use super::{Graph, HashMap, PageScan, Point, Wall, json, point_key, roundoff};
use crate::model::{BodyEvidence, Shape};
use crate::placement::{
    adaptive_faces, composite_stock, dark_stock, framed_stock, outline_stock, rail_stock,
    raster_adaptive, stud_returns, visible_stock,
};

// A hatched partition can stop on a service lining. Two drafted end
// caps, an uninterrupted line behind the cap and a parallel lining
// track independently witnessed by the layered host establish a T.
pub(super) fn additional_contacts<'a>(
    page: &'a PageScan,
    walls: &HashMap<&'a str, &'a Wall>,
) -> Vec<LiningContact<'a>> {
    let active: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, _)| {
            adaptive_faces::is_stock(w)
                && w.body == BodyEvidence::ParallelFaces
                && walls.contains_key(w.id.as_str())
        })
        .collect();
    if active.len() < 2 || active.len() > 128 {
        return vec![];
    }
    let open = protected(page);
    let mut budget = 6_000_000usize;
    let mut out = vec![];
    for &(stem, _) in &active {
        for (tip, other) in [(stem.start, stem.end), (stem.end, stem.start)] {
            let d = (tip - other).unit();
            let mut choices = vec![];
            for &(host, proof) in &active {
                let t = host.thickness;
                let u = (host.end - host.start).unit();
                if d.dot(u).abs() > 1e-7 || !(0.35..0.7).contains(&(stem.thickness / t)) {
                    continue;
                }
                let x = (tip - host.start).dot(u);
                if x < t || x > host.start.distance(host.end) - t {
                    continue;
                }
                let q = host.start + u * x;
                let depth = (q - tip).dot(d);
                if !(0.7..0.96).contains(&(depth / t)) {
                    continue;
                }
                if page.primitives.len() + open.len() > budget {
                    return vec![];
                }
                budget -= page.primitives.len() + open.len();
                if intersects_aperture(
                    &open,
                    (tip + q) * 0.5,
                    u,
                    d,
                    stem.thickness * 0.5,
                    depth * 0.5,
                ) {
                    continue;
                }
                let mut caps = vec![];
                let mut through = None;
                let mut skin = None;
                for s in &page.primitives {
                    let Shape::Line { start, end } = s.shape else {
                        continue;
                    };
                    if s.layer.is_some()
                        || s.layer_category_override.is_some()
                        || !s.id.starts_with("pdf:")
                        || s.id.contains(":clip:")
                    {
                        continue;
                    }
                    let a = start - tip;
                    let b = end - tip;
                    let h = a.dot(d);
                    let eps = roundoff(host).max(roundoff(stem));
                    if (h - b.dot(d)).abs() > eps {
                        continue;
                    }
                    let lo = a.dot(u).min(b.dot(u));
                    let hi = a.dot(u).max(b.dot(u));
                    if h.abs() < eps
                        && (lo + stem.thickness * 0.5).abs() < eps
                        && (hi - stem.thickness * 0.5).abs() < eps
                    {
                        caps.push(s.id.as_str());
                    } else if lo < -t && hi > t {
                        if h.abs() < eps {
                            through = Some(s.id.as_str());
                        } else if (0.04..0.18).contains(&(h / t))
                            && proof.support_source_ids.contains(&s.id)
                        {
                            skin = Some(s.id.as_str());
                        }
                    }
                }
                if let (Some(a), Some(b)) = (through, skin)
                    && caps.len() >= 2
                {
                    caps.extend([a, b]);
                    caps.extend(
                        host.source_ids
                            .iter()
                            .chain(&stem.source_ids)
                            .map(String::as_str),
                    );
                    caps.sort_unstable();
                    caps.dedup();
                    choices.push(LiningContact {
                        ends: [tip, q],
                        walls: [&stem.id, &host.id],
                        sources: caps,
                    });
                }
            }
            if choices.len() == 1 {
                out.extend(choices);
            }
        }
    }
    out
}

// The replayed proof of a return contains the parent face pair only
// when two independent outside corner rails meet at a measured miter.
pub(super) fn elbows<'a>(g: &mut Graph<'a>, page: &'a PageScan) {
    let skew: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, _)| {
            let d = (w.end - w.start).unit();
            adaptive_faces::is_stock(w)
                && w.body == BodyEvidence::ParallelFaces
                && w.source_ids.len() == 2
                && d.x.abs().min(d.y.abs()) > 0.05
        })
        .collect();
    if skew.len() < 2 || skew.len() > 128 {
        return;
    }
    let open = protected(page);
    if open.len().saturating_mul(skew.len()) > 1_000_000 {
        return;
    }
    for (i, &(arm, proof)) in skew.iter().enumerate() {
        let n = (arm.end - arm.start).unit();
        let mut parents = skew.iter().filter(|(w, _)| {
            w.id != arm.id
                && w.source_ids
                    .iter()
                    .all(|s| proof.support_source_ids.contains(s))
        });
        let Some(&(anchor, _)) = parents.next() else {
            continue;
        };
        if parents.next().is_some() {
            continue;
        }
        let t = anchor.thickness;
        let d = (anchor.end - anchor.start).unit();
        let v = arm.start - anchor.start;
        let a = v.dot(n);
        let b = -v.dot(d);
        if d.dot(n).abs() > 1e-7
            || !(0.45..0.58).contains(&(a / t))
            || !(0.44..0.84).contains(&(b / t))
        {
            continue;
        }
        let elbow = anchor.start - d * b;
        if g.at.contains_key(&point_key(elbow))
            || intersects_aperture(&open, elbow, d, n, b.max(t * 0.5), a.max(t * 0.5))
        {
            continue;
        }
        let [Some(first), Some(last)] = [anchor, arm].map(|w| {
            let &p = g.at.get(&point_key(w.start))?;
            (g.vertices[p].degree == 1 && g.solids.contains(&(w.id.as_str(), p))).then_some(p)
        }) else {
            continue;
        };
        let mid = g.node(elbow);
        for (from, to) in [(first, mid), (mid, last)] {
            if let Some(row) = g.link(from, to, &[]) {
                row["connectionId"] =
                    json!(format!("p{}:splayed-return:{}", page.page_number, i + 1));
                row["connectionKind"] = json!("SourceBackedLiningContact");
                row["materialWallIds"] = json!([anchor.id, arm.id]);
                row["sourceIds"] = json!(proof.support_source_ids);
            }
        }
    }
}

fn direct(w: &Wall) -> bool {
    adaptive_faces::is_stock(w)
        || dark_stock::is_stock(w)
        || raster_adaptive::is_stock(w)
        || framed_stock::is_stock(w)
        || stud_returns::is_stock(w)
        || rail_stock::is_stock(w)
        || composite_stock::is_stock(w)
        || visible_stock::is_stock(w)
}
fn meets(stem: &Wall, tip: Point, other: Point, host: &Wall, open: &[[Point; 2]]) -> Option<Point> {
    let dir = (tip - other).unit();
    let axis = (host.end - host.start).unit();
    let eps = roundoff(stem).max(roundoff(host));
    if let Some(q) = dark_stock::shoulder_contact(stem, tip, host, eps) {
        return (!intersects_aperture(
            open,
            (tip + q) * 0.5,
            axis,
            (q - tip).unit(),
            eps,
            tip.distance(q) * 0.5,
        ))
        .then_some(q);
    }
    if dir.dot(axis).abs() > 1e-7 {
        return None;
    }
    let t = (tip - host.start).dot(axis);
    let len = host.start.distance(host.end);
    if t < -eps || t > len + eps {
        return None;
    }
    let q = if t <= eps {
        host.start
    } else if t >= len - eps {
        host.end
    } else {
        host.start + axis * t
    };
    let depth = (q - tip).dot(dir);
    // Permit only CAD floating point rounding at a whole face.
    if (depth - host.thickness * 0.5).abs() > eps || depth <= eps {
        return None;
    }
    if intersects_aperture(
        open,
        (tip + q) * 0.5,
        axis,
        dir,
        stem.thickness * 0.5 - eps,
        depth * 0.5,
    ) {
        return None;
    }
    Some(q)
}
fn protected(page: &PageScan) -> Vec<[Point; 2]> {
    let mut open = apertures(page);
    for c in &page.frame_axis {
        open.push([c.opening.start, c.opening.end]);
    }
    open
}
pub(super) fn contacts<'a>(
    page: &'a PageScan,
    walls: &HashMap<&'a str, &'a Wall>,
) -> Vec<LiningContact<'a>> {
    let active = page
        .walls
        .iter()
        .filter(|w| direct(w) && walls.contains_key(w.id.as_str()))
        .collect::<Vec<_>>();
    if active.is_empty() || active.len() > 512 {
        return vec![];
    }
    let open = protected(page);
    if open.len().saturating_mul(active.len()) > 1_000_000 {
        return vec![];
    }
    let mut out = vec![];
    for &stem in &active {
        for (tip, other) in [(stem.start, stem.end), (stem.end, stem.start)] {
            let mut options = active
                .iter()
                .copied()
                .filter(|host| host.id != stem.id)
                .filter_map(|host| meets(stem, tip, other, host, &open).map(|p| (host, p)));
            let Some((host, p)) = options.next() else {
                continue;
            };
            if options.next().is_some() {
                continue;
            }
            let mut sources = stem
                .source_ids
                .iter()
                .chain(&host.source_ids)
                .map(String::as_str)
                .collect::<Vec<_>>();
            sources.sort_unstable();
            sources.dedup();
            if sources.is_empty() {
                continue;
            }
            out.push(LiningContact {
                ends: [tip, p],
                walls: [&stem.id, &host.id],
                sources,
            });
        }
    }
    out
}

pub(super) fn tees<'a>(g: &mut Graph<'a>, page: &'a PageScan) {
    for (i, (center, arms, sources)) in outline_stock::contacts(page).into_iter().enumerate() {
        if arms.len() != 3 || sources.is_empty() || g.at.contains_key(&point_key(center)) {
            continue;
        }
        let Some(nodes) = arms
            .iter()
            .map(|(p, id)| {
                let v = *g.at.get(&point_key(*p))?;
                (g.solids.contains(&(*id, v)) && g.vertices[v].degree == 1).then_some(v)
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let hub = g.node(center);
        for (j, v) in nodes.into_iter().enumerate() {
            if let Some(row) = g.link(v, hub, &[]) {
                row["connectionId"] = json!(format!("p{}:rail-tee:{}", page.page_number, i + 1));
                row["connectionKind"] = json!("SourceBackedPartitionT");
                row["materialWallIds"] =
                    json!([arms[j].1, arms[(j + 1) % 3].1, arms[(j + 2) % 3].1]);
                row["sourceIds"] = json!(sources);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Primitive;

    #[test]
    fn a_return_links_nonmaterial_arms_only_once_and_only_with_both_root_faces() {
        let (mut page, mut ds) = adaptive_faces::face_fixture(0., 1., false);
        let mut root = page.walls[0].clone();
        let d = Point::new(0.6, 0.8);
        let n = Point::new(0.8, -0.6);
        root.id = "structural-face:1:1".into();
        root.start = Point::new(80., 90.);
        root.end = root.start + d * 89.;
        root.source_ids = vec!["left".into(), "right".into()];
        root.body = BodyEvidence::ParallelFaces;
        let elbow = root.start - d * 5.;
        let mut arm = root.clone();
        arm.id = "structural-face:1:2".into();
        arm.start = elbow + n * 5.;
        arm.end = elbow + n * 40.;
        arm.source_ids = vec!["outer".into(), "inner".into()];
        ds[0].wall_id = root.id.clone();
        let mut proof = ds[0].clone();
        proof.wall_id = arm.id.clone();
        proof.support_source_ids = root.source_ids.clone();
        ds.push(proof);
        page.placement_decisions = Some(ds);
        page.walls = vec![root, arm];
        let check = |p: &PageScan| {
            let mut g = Graph::default();
            for w in &p.walls {
                let a = g.node(w.start);
                let b = g.node(w.end);
                g.run(a, b, &w.id, &[]);
            }
            elbows(&mut g, p);
            elbows(&mut g, p);
            assert_eq!(
                g.edges
                    .iter()
                    .filter(|e| e["contributesWallMaterial"] == true)
                    .count(),
                2
            );
            g.edges
                .iter()
                .filter(|e| e["contributesWallMaterial"] == false)
                .count()
        };
        assert_eq!(check(&page), 2);
        page.placement_decisions.as_mut().unwrap()[1]
            .support_source_ids
            .pop();
        assert_eq!(check(&page), 0);
    }

    #[test]
    fn a_service_lining_needs_the_host_track_and_both_actual_end_caps() {
        let (mut page, mut ds) = adaptive_faces::face_fixture(0., 1., false);
        let p = Point::new;
        let mut host = page.walls[0].clone();
        host.start = p(80., 10.);
        host.end = p(80., 100.);
        host.id = "structural-face:1:1".into();
        host.body = BodyEvidence::ParallelFaces;
        let mut stem = host.clone();
        stem.id = "structural-face:1:2".into();
        stem.start = p(20., 50.);
        stem.end = p(72., 50.);
        stem.thickness = 4.;
        ds[0].wall_id = host.id.clone();
        ds[0].support_source_ids = vec!["pdf:skin".into()];
        let mut decision = ds[0].clone();
        decision.wall_id = stem.id.clone();
        ds.push(decision);
        page.placement_decisions = Some(ds);
        page.walls = vec![host, stem];
        let track = |id: &str, x, a, b| Primitive {
            id: format!("pdf:{id}"),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Line {
                start: p(x, a),
                end: p(x, b),
            },
        };
        page.primitives = vec![
            track("through", 72., 10., 100.),
            track("end", 72., 48., 52.),
            track("back", 72., 48., 52.),
            track("skin", 73., 10., 100.),
        ];
        let count = |page: &PageScan| {
            let ready = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
            additional_contacts(page, &ready).len()
        };
        assert_eq!(count(&page), 1);
        page.primitives[3] = track("skin", 73., 10., 43.);
        assert_eq!(count(&page), 0);
        page.primitives[3] = track("skin", 73., 10., 100.);
        page.primitives[2] = track("back", 72., 48., 53.);
        assert_eq!(count(&page), 0);
    }
}
