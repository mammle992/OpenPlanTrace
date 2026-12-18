//! The partition through an insulated assembly can own the full painted
//! depth. Reuse exact seams and transverse returns without placing extra wall.
use super::super::assembly::{apertures, intersects_aperture};
use super::*;
use crate::{
    model::{LayerKind, Shape},
    placement::WallReason,
};

type Links<'a> = [(Point, Point, &'a ConnectionEdge)];

#[cfg(test)]
mod tests {
    use super::super::super::tests::fixture;
    use super::*;
    use crate::model::Primitive;

    #[test]
    fn return_needs_both_core_rails_and_both_frame_caps_on_structural_layer() {
        let p = Point::new;
        let mut page = fixture(&[
            ("stem", p(30., 10.), p(12., 10.)),
            ("arm", p(10., 30.), p(10., 12.5)),
        ]);
        let observe = |page: &PageScan| {
            let end = |i: usize| {
                let w = &page.walls[i];
                End {
                    wall: w,
                    at: i,
                    tip: w.end,
                    dir: (w.end - w.start).unit(),
                }
            };
            rails(page, end(0), end(1), p(10., 10.), "Walls", 1e-10).is_some()
        };
        for y in [7.5, 8., 12., 12.5] {
            page.primitives.push(Primitive {
                id: y.to_string(),
                layer: Some("Walls".into()),
                layer_category_override: None,
                stroke_width: Some(0.2),
                shape: Shape::Line {
                    start: p(8., y),
                    end: p(12., y),
                },
            });
        }
        assert!(observe(&page));
        for i in 0..4 {
            let mut broken = page.clone();
            broken.primitives[i].layer = Some("Wardrobes".into());
            assert!(!observe(&broken));
            broken.primitives.remove(i);
            assert!(!observe(&broken));
        }
        page.walls[0].end.x += 0.05;
        assert!(!observe(&page));
    }
}

/// When the exterior core was drawn with an inner lining, two independent
/// boundaries must meet on the lining face. Require a matching end cap on the
/// partition and an exterior face on that same plane, plus a parallel rail
/// whose distance to the main core matches a measured insulation course.
pub(super) fn lined_terminals<'a>(
    page: &'a PageScan,
    walls: &HashMap<&str, &'a Wall>,
) -> Vec<super::super::assembly::LiningContact<'a>> {
    use super::super::assembly::LiningContact;
    if page.material_tiles.is_empty() {
        return vec![];
    }
    let apertures = apertures(page);
    let mut stems = Vec::new();
    let mut hosts = Vec::new();
    for d in page.placement_decisions.iter().flatten() {
        let Some(&wall) = walls.get(d.wall_id.as_str()) else {
            continue;
        };
        if wall.curve.is_some() || wall.thickness <= 0. {
            continue;
        }
        match d.reason {
            WallReason::SourceBoundedMeasuredFlank | WallReason::SourceBoundedInteriorCore => {
                stems.push(wall)
            }
            WallReason::SourceBoundedExteriorCore => hosts.push((wall, d)),
            _ => {}
        }
    }
    let mut work = 4_000_000usize;
    let mut contacts = Vec::new();
    for stem in stems {
        for (a, other) in [(stem.start, stem.end), (stem.end, stem.start)] {
            let Some(left) = work.checked_sub(hosts.len()) else {
                return vec![];
            };
            work = left;
            let dir = (a - other).unit();
            let axis = Point::new(-dir.y, dir.x);
            let half = stem.thickness * 0.5;
            let mut found = None;
            for &(host, d) in &hosts {
                let eps = roundoff(host).max(roundoff(stem));
                let (hit, _) = on_segment(a, host.start, host.end);
                let depth = a.distance(hit);
                if (hit - a).dot(dir) <= 0.
                    || (hit - a).cross(dir).abs() > eps
                    || (host.end - host.start).dot(dir).abs() > eps
                    || !(0.5 * host.thickness..=host.thickness).contains(&depth)
                    || hit.distance(host.start).min(hit.distance(host.end)) <= half + eps
                {
                    continue;
                }
                let Some(left) = work.checked_sub(
                    apertures.len()
                        + page.primitives.len()
                        + page.material_tiles.len() * 2
                        + d.support_source_ids.len(),
                ) else {
                    return vec![];
                };
                work = left;
                if intersects_aperture(
                    &apertures,
                    (a + hit) * 0.5,
                    axis,
                    dir,
                    half + eps,
                    depth * 0.5 + eps,
                ) {
                    continue;
                }
                let support: HashSet<_> = d.support_source_ids.iter().collect();
                let face = depth - host.thickness * 0.5;
                let Some(core) = page.material_tiles.iter().find(|t| {
                    support.contains(&t.id)
                        && t.layer
                            .as_deref()
                            .is_some_and(crate::layers::is_named_exterior_wall)
                        && t.outline.iter().all(|&p| {
                            let across = (p - hit).dot(dir).abs();
                            (across - 0.5 * host.thickness).abs() <= eps
                                && host.start.distance(hit).min(host.end.distance(hit)) > half
                                && on_segment(p, host.start, host.end).0.distance(p) <= across + eps
                        })
                }) else {
                    continue;
                };
                let mut cap = None;
                let mut lining = None;
                let mut rail = None;
                for p in &page.primitives {
                    let Shape::Line { start, end } = p.shape else {
                        continue;
                    };
                    if p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall {
                        continue;
                    }
                    let [u, v] = [start - a, end - a];
                    let lo = u.dot(axis).min(v.dot(axis));
                    let hi = u.dot(axis).max(v.dot(axis));
                    let y = u.dot(dir);
                    if (y - v.dot(dir)).abs() > eps || lo > -half + eps || hi < half - eps {
                        continue;
                    }
                    if p.layer == core.layer {
                        if y.abs() <= eps {
                            lining = Some(p.id.as_str());
                        }
                        if y > eps
                            && y < face * 0.3
                            && p.stroke_width.is_some_and(|w| w > 0.)
                            && (lo + hit.distance(host.start).max(hit.distance(host.end)))
                                .abs()
                                .min(
                                    (lo + hit.distance(host.start).min(hit.distance(host.end)))
                                        .abs(),
                                )
                                <= eps
                            && (hi - lo - host.start.distance(host.end)).abs() <= eps
                        {
                            if rail.is_some() {
                                rail = None;
                                break;
                            }
                            rail = Some((y, p.id.as_str()));
                        }
                    } else if y.abs() <= eps
                        && (lo + half).abs() <= eps
                        && (hi - half).abs() <= eps
                        && p.layer.as_deref().is_some_and(crate::layers::is_named_wall)
                        && p.stroke_width.is_some_and(|w| w > 0.)
                    {
                        cap = Some(p.id.as_str());
                    }
                }
                let (Some(cap), Some(lining), Some((y, rail))) = (cap, lining, rail) else {
                    continue;
                };
                let Some(tile) = page.material_tiles.iter().find(|t| {
                    t.layer == core.layer
                        && ((t.across.norm() - (face - y)).abs() <= host.thickness * 3e-5)
                }) else {
                    continue;
                };
                let contact = LiningContact {
                    ends: [a, hit],
                    walls: [&stem.id, &host.id],
                    sources: vec![cap, lining, rail, &core.id, &tile.id],
                };
                if found.replace(contact).is_some() {
                    found = None;
                    break;
                }
            }
            contacts.extend(found);
        }
    }
    contacts
}

/// The seam across a masked exterior names the transverse insulation tile.
/// Split both axes only when that same tile is a verified placed partition.
pub(super) fn crossings<'a>(
    page: &'a PageScan,
    walls: &HashMap<&str, &'a Wall>,
    links: &Links<'a>,
) -> HashMap<&'a str, (&'a str, Point)> {
    let mut out = HashMap::new();
    let tiles: HashSet<_> = page.material_tiles.iter().map(|t| t.id.as_str()).collect();
    if tiles.is_empty() {
        return out;
    }
    let mut owners = HashMap::new();
    for d in page.placement_decisions.iter().flatten() {
        if d.reason != WallReason::SourceBoundedInsulatedPartition {
            continue;
        }
        let Some(&w) = walls.get(d.wall_id.as_str()) else {
            continue;
        };
        for id in &d.support_source_ids {
            if tiles.contains(id.as_str()) {
                owners
                    .entry(id.as_str())
                    .and_modify(|v| *v = None)
                    .or_insert(Some(w));
            }
        }
    }
    for &(a, b, e) in links {
        if e.kind != ConnectionKind::MaskedStockContact
            || !e.opening_ids.is_empty()
            || e.wall_ids.len() != 2
        {
            continue;
        }
        let mut through = e
            .source_ids
            .iter()
            .filter_map(|id| owners.get(id.as_str()).copied().flatten());
        let Some(w) = through.next() else { continue };
        let p = (a + b) * 0.5;
        let eps = roundoff(w);
        let (q, t) = on_segment(p, w.start, w.end);
        if through.next().is_none()
            && w.curve.is_none()
            && t > 0.
            && t < 1.
            && p.distance(q) <= eps
            && (b - a).dot((w.end - w.start).unit()).abs() <= eps
            && a.distance(b) >= w.thickness
            && a.distance(b) <= 1.5 * w.thickness
        {
            out.insert(e.id.as_str(), (w.id.as_str(), p));
        }
    }
    out
}

#[derive(Clone, Copy)]
struct End<'a> {
    wall: &'a Wall,
    at: usize,
    tip: Point,
    dir: Point,
}

/// Collect exact inside and outside facing strokes across the jamb width.
/// Their ends must meet the flank faces. A setback needs the short return
/// strokes as well. This deliberately does not join merely nearby endpoints.
fn rails<'a>(
    page: &'a PageScan,
    stem: End,
    arm: End,
    center: Point,
    layer: &str,
    eps: f64,
) -> Option<Vec<&'a str>> {
    let depth = center.distance(arm.tip);
    let half = 0.5 * stem.wall.thickness;
    let tip = (stem.tip - center).dot(stem.dir);
    let offset = 0.5 * arm.wall.thickness;
    let mut ids = [None; 4];
    let mut returns = [None; 4];
    for p in &page.primitives {
        if p.layer.as_deref() != Some(layer)
            || !p.stroke_width.is_some_and(|w| w > 0.)
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
        {
            continue;
        }
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let [a, b] = [start - center, end - center];
        let y = a.dot(arm.dir);
        if (b.dot(arm.dir) - y).abs() > eps {
            continue;
        }
        let x = a.dot(stem.dir);
        let z = b.dot(stem.dir);
        for (i, d) in [-depth, -half, half, depth].into_iter().enumerate() {
            // Finish returns can be asymmetric by one quantization unit.
            // The core faces and the full transverse span stay exact.
            let tol = if i == 3 {
                stem.wall.thickness * 3e-5
            } else {
                eps
            };
            if (y - d).abs() > tol {
                continue;
            }
            if (x.min(z) + offset).abs() <= eps && (x.max(z) - offset).abs() <= eps {
                ids[i] = Some(p.id.as_str());
            }
            if (x.min(z) - tip).abs() <= eps && (x.max(z) + offset).abs() <= eps {
                returns[i] = Some(p.id.as_str());
            }
        }
    }
    let mut result = ids.into_iter().collect::<Option<Vec<_>>>()?;
    if -tip > offset + eps {
        result.extend([returns[1]?, returns[2]?]);
    }
    Some(result)
}

pub(super) fn returns<'a>(
    g: &mut Graph<'a>,
    page: &'a PageScan,
    walls: &HashMap<&str, &'a Wall>,
    links: &Links<'a>,
) {
    if page.material_tiles.is_empty() {
        return;
    }
    let occupied: HashSet<_> = links
        .iter()
        .flat_map(|&(a, b, _)| [point_key(a), point_key(b)])
        .collect();
    let tiles: HashMap<_, _> = page
        .material_tiles
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    let mut stems = Vec::new();
    let mut arms = Vec::new();
    // Only the outside end of the full-width back can return into a
    // transverse insulated partition. The moving leaf and side rails cannot.
    let pocket_backs: HashSet<_> = crate::placement::slider::pairs(page)
        .into_iter()
        .filter(|pair| {
            pair.opening.evidence == crate::model::OpeningEvidence::SignedGlazedPocketDoor
        })
        .filter_map(|pair| pair.back.map(|w| (w.id.as_str(), point_key(w.end))))
        .collect();
    for d in page.placement_decisions.iter().flatten() {
        let Some(&wall) = walls.get(d.wall_id.as_str()) else {
            continue;
        };
        if wall.curve.is_some() || wall.thickness <= 0. {
            continue;
        }
        for (tip, other) in [(wall.start, wall.end), (wall.end, wall.start)] {
            let Some(&at) = g.at.get(&point_key(tip)) else {
                continue;
            };
            if !g.solids.contains(&(wall.id.as_str(), at))
                || g.vertices[at].degree != 1
                || occupied.contains(&point_key(tip))
            {
                continue;
            }
            let end = End {
                wall,
                at,
                tip,
                dir: (tip - other).unit(),
            };
            match d.reason {
                WallReason::SourceBoundedInteriorCore
                | WallReason::SourceBoundedInsulatedPartition => {
                    let mut found = d
                        .support_source_ids
                        .iter()
                        .filter_map(|id| tiles.get(id.as_str()));
                    if let Some(tile) = found.next()
                        && found.next().is_none()
                        && let Some(layer) = tile
                            .layer
                            .as_deref()
                            .filter(|s| crate::layers::is_named_wall(s))
                    {
                        stems.push((end, layer, tile.id.as_str()));
                    }
                }
                WallReason::SourceBoundedMeasuredFlank
                | WallReason::TiledInsulationBetweenFaces => arms.push(end),
                WallReason::SourceBoundedSlidingFrame
                    if pocket_backs.contains(&(wall.id.as_str(), point_key(tip))) =>
                {
                    arms.push(end)
                }
                _ => {}
            }
        }
    }
    let mut work = 4_000_000usize;
    let apertures = apertures(page);
    for (i, (stem, layer, tile)) in stems.into_iter().enumerate() {
        let Some(left) = work.checked_sub(arms.len()) else {
            return;
        };
        work = left;
        let mut sides = [None, None];
        let mut conflict = false;
        for &arm in &arms {
            if stem.dir.dot(arm.dir).abs() > 1e-8 {
                continue;
            }
            let eps = roundoff(stem.wall).max(roundoff(arm.wall));
            let run = (arm.tip - stem.tip).dot(stem.dir);
            let center = stem.tip + stem.dir * run;
            let depth = (center - arm.tip).dot(arm.dir);
            if !(0.4 * arm.wall.thickness..=0.65 * arm.wall.thickness).contains(&run)
                || !(0.51 * stem.wall.thickness..=0.75 * stem.wall.thickness).contains(&depth)
            {
                continue;
            }
            let Some(left) = work.checked_sub(page.primitives.len() + apertures.len()) else {
                return;
            };
            work = left;
            let side = usize::from(arm.dir.cross(stem.dir) > 0.);
            let Some(ids) = rails(page, stem, arm, center, layer, eps) else {
                continue;
            };
            if intersects_aperture(
                &apertures,
                center,
                stem.dir,
                arm.dir,
                run + eps,
                depth + eps,
            ) || sides[side].replace((arm, center, ids)).is_some()
            {
                conflict = true;
                break;
            }
        }
        if conflict || g.vertices[stem.at].degree != 1 {
            continue;
        }
        let mut proof = sides.into_iter().flatten();
        let Some((arm, center, mut ids)) = proof.next() else {
            continue;
        };
        if g.vertices[arm.at].degree != 1 || g.at.contains_key(&point_key(center)) {
            continue;
        }
        ids.push(tile);
        let id = format!("p{}:insulated-return:{}", page.page_number, i + 1);
        if let Some((other, p, extra)) = proof.next() {
            if center.distance(p) > roundoff(stem.wall)
                || g.vertices[other.at].degree != 1
                || other.wall.id == arm.wall.id
                || (arm.tip.distance(center) - other.tip.distance(center)).abs()
                    > stem.wall.thickness * 3e-5
            {
                continue;
            }
            ids.extend(extra);
            ids.sort_unstable();
            ids.dedup();
            let hub = g.node(center);
            let ends = [stem, arm, other];
            for (i, end) in ends.iter().enumerate() {
                if let Some(row) = g.link(end.at, hub, &[]) {
                    row["connectionId"] = json!(id);
                    row["connectionKind"] = json!("SourceBackedPartitionT");
                    row["materialWallIds"] = json!([0, 1, 2].map(|j| &ends[(i + j) % 3].wall.id));
                    row["sourceIds"] = json!(ids);
                }
            }
        } else if let Some(row) = g.link(stem.at, arm.at, &[]) {
            row["connectionId"] = json!(id);
            row["connectionKind"] = json!("SourceBackedLiningContact");
            row["materialWallIds"] = json!([stem.wall.id, arm.wall.id]);
            row["sourceIds"] = json!(ids);
        }
    }
}
