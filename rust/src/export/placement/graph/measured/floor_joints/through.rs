//! Split a through-wall at the axis of a measured butt joint. The entire
//! terminal footprint up to that axis needs opaque structural support.
use super::super::super::assembly::LiningContact;
use super::*;

pub(in super::super) fn through<'a>(
    page: &'a PageScan,
    walls: &HashMap<&str, &'a Wall>,
    links: &[(Point, Point, &'a ConnectionEdge)],
    contacts: &mut Vec<LiningContact<'a>>,
    connected_cores: bool,
) {
    let Some(paint) = &page.placement_paint_ids else {
        return;
    };
    let corners: Vec<_> = page
        .room_annotations
        .iter()
        .filter_map(|r| r.floor_footprint.as_ref())
        .flat_map(|f| f.polygon.iter().map(|&p| (p, f.source_id.as_str())))
        .collect();
    if corners.is_empty() && !connected_cores {
        return;
    }
    let visible: HashSet<_> = paint
        .iter()
        .chain(page.placement_polygon_paint_ids.iter().flatten())
        .collect();
    let mut cells: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            if visible.contains(&p.id)
                && p.layer.as_deref().is_some_and(crate::layers::is_named_wall)
                && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall)
            {
                Some((p.id.as_str(), mitres::quad(&p.shape)?))
            } else {
                None
            }
        })
        .collect();
    if connected_cores {
        cores::remainders(page, &mut cells);
        cores::inscribed(page, walls, &mut cells);
    }
    let mut busy: HashSet<_> = links
        .iter()
        .flat_map(|&(a, b, _)| [point_key(a), point_key(b)])
        .chain(contacts.iter().flat_map(|c| c.ends.map(point_key)))
        .collect();
    let layered: HashMap<_, _> = page
        .placement_decisions
        .iter()
        .flatten()
        .filter(|d| {
            connected_cores
                && d.reason == crate::placement::WallReason::PaintedWallLayersBetweenFaces
        })
        .map(|d| (d.wall_id.as_str(), d.support_source_ids.as_slice()))
        .collect();
    let portals = apertures(page);
    let cavity = connected_cores.then(|| cavity::Layers::new(page));
    let solids: Vec<_> = page
        .walls
        .iter()
        .filter(|w| walls.contains_key(w.id.as_str()) && w.curve.is_none() && w.thickness > 0.)
        .collect();
    let mut budget = 4_000_000usize;
    for &wall in &solids {
        for (tip, far) in [(wall.start, wall.end), (wall.end, wall.start)] {
            if busy.contains(&point_key(tip)) {
                continue;
            }
            let Some(left) = budget.checked_sub(corners.len() + solids.len()) else {
                return;
            };
            budget = left;
            let y = (tip - far).unit();
            let x = Point::new(-y.y, y.x);
            let eps = roundoff(wall);
            let half = wall.thickness * 0.5;
            let floor = corners
                .iter()
                .find(|&&(p, _)| {
                    let d = p - tip;
                    d.dot(y).abs() <= eps
                        && (half - eps..=half * 1.3 + eps).contains(&d.dot(x).abs())
                })
                .map(|&(_, id)| id);
            if floor.is_none() && !connected_cores {
                continue;
            }
            let mut matches = solids.iter().filter_map(|&host| {
                if (host.start - host.end).unit().dot(y).abs() > 1e-10 {
                    return None;
                }
                let hit = on_segment(tip, host.start, host.end).0;
                let depth = (hit - tip).dot(y);
                let leaf = cavity
                    .as_ref()
                    .and_then(|layers| layers.receiving(host, tip, hit));
                ((hit - tip).dot(x).abs() <= eps
                    && depth >= host.thickness * 0.5 - eps
                    && (depth <= host.thickness + eps || leaf.is_some())
                    && (leaf.is_some()
                        || hit.distance(host.start).min(hit.distance(host.end)) > half + eps
                        || (connected_cores
                            && hit.distance(host.start).min(hit.distance(host.end)) >= half - eps)))
                    .then_some((host, hit, depth, leaf))
            });
            let Some((host, hit, depth, leaf)) = matches.next() else {
                continue;
            };
            if matches.next().is_some() || busy.contains(&point_key(hit)) {
                continue;
            }
            let passes = if connected_cores { 3 } else { 2 };
            let Some(left) = budget.checked_sub(cells.len() * passes + portals.len()) else {
                return;
            };
            budget = left;
            if intersects_aperture(
                &portals,
                (tip + hit) * 0.5,
                x,
                y,
                half + eps,
                depth * 0.5 + eps,
            ) {
                continue;
            }
            let s = x * half;
            if let Some(leaf) = leaf {
                let Some(layers) = &cavity else { continue };
                let Some(mut proof) = layers.certify(
                    [tip - s, tip + s, hit + s, hit - s],
                    host,
                    leaf,
                    eps,
                    &mut budget,
                ) else {
                    continue;
                };
                if let Some(id) = floor {
                    proof.push(id);
                } else {
                    let Some(entrance) = cores::entrance(
                        &cells,
                        wall,
                        tip,
                        y * -1.,
                        eps,
                        layered.get(wall.id.as_str()).copied().unwrap_or_default(),
                    ) else {
                        continue;
                    };
                    proof.extend(entrance);
                }
                proof.sort_unstable();
                proof.dedup();
                contacts.push(LiningContact {
                    ends: [tip, hit],
                    walls: [&wall.id, &host.id],
                    sources: proof,
                });
                busy.extend([point_key(tip), point_key(hit)]);
                continue;
            }
            let Some(mut proof) = cover(&cells, tip - s, tip + s, hit - s, eps).or_else(|| {
                // A long facade with a remote bevel is not rectangular.
                // A single convex painted host must contain all four corners.
                cells
                    .iter()
                    .find(|&&(id, q)| {
                        host.source_ids.iter().any(|s| s == id)
                            && [tip - s, tip + s, hit - s, hit + s]
                                .iter()
                                .all(|&p| mitres::inside(q, p))
                    })
                    .map(|&(id, _)| vec![id])
            }) else {
                continue;
            };
            if !host.source_ids.iter().any(|s| proof.contains(&s.as_str())) {
                continue;
            }
            if let Some(source) = floor {
                proof.push(source);
            } else {
                // Without an annotated floor corner, verify a strip of the
                // actual incoming wall on the opposite side of its cut too.
                let Some(entrance) = cores::entrance(
                    &cells,
                    wall,
                    tip,
                    y * -1.,
                    eps,
                    layered.get(wall.id.as_str()).copied().unwrap_or_default(),
                ) else {
                    continue;
                };
                proof.extend(entrance);
                proof.sort_unstable();
                proof.dedup();
            }
            contacts.push(LiningContact {
                ends: [tip, hit],
                walls: [&wall.id, &host.id],
                sources: proof,
            });
            busy.extend([point_key(tip), point_key(hit)]);
        }
    }
}
