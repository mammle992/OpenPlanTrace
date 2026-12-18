//! Finish the incidence of already placed wall cores. Neither the distance
//! between their ends nor the enclosing floor alone is evidence of contact.
//! Require continuous opaque material at the two cuts and between them.
use super::*;

#[cfg(test)]
mod tests;

fn structural(p: &crate::model::Primitive) -> bool {
    p.layer.as_deref().is_some_and(crate::layers::is_named_wall)
        && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall)
}

pub(super) fn remainders<'a>(page: &'a PageScan, cells: &mut Vec<Cell<'a>>) {
    // A trimmed core can be authoritative at one end while the original
    // rectangle is obscured at the other. Use only the surviving rectangle.
    if page.placement_paint_remainders.is_empty()
        && page.pocket_stock.is_empty()
        && page.short_pocket_cuts.is_empty()
    {
        return;
    }
    let walls: HashSet<_> = page
        .primitives
        .iter()
        .filter(|p| structural(p))
        .map(|p| &p.id)
        .collect();
    cells.extend(
        page.placement_paint_remainders
            .iter()
            .filter(|r| walls.contains(&r.source_id))
            .map(|r| (r.source_id.as_str(), r.outline)),
    );
    // A pocket receipt certifies only the distal solid. The longer
    // original fill would bridge the channel inside the door.
    cells.extend(
        page.pocket_stock
            .iter()
            .filter(|r| walls.contains(&r.paint_source_id))
            .map(|r| (r.paint_source_id.as_str(), r.outline)),
    );
    // A short heel has already been validated and, where necessary,
    // clipped to the unobscured subset during placement. Never use the
    // original paint extending behind the moving panel.
    if !page.short_pocket_cuts.is_empty() {
        let cuts: HashSet<_> = page
            .short_pocket_cuts
            .iter()
            .map(|c| c.stock_source_id.as_str())
            .collect();
        for pair in crate::placement::slider::pairs(page) {
            let Some(back) = pair.back else { continue };
            let Some(source) = back
                .source_ids
                .iter()
                .find(|s| cuts.contains(s.as_str()) && walls.contains(*s))
            else {
                continue;
            };
            let dir = (back.end - back.start).unit();
            let side = Point::new(-dir.y, dir.x) * (back.thickness * 0.5);
            cells.push((
                source.as_str(),
                [
                    back.start - side,
                    back.end - side,
                    back.end + side,
                    back.start + side,
                ],
            ));
        }
    }
}

/// A rectangular stock may be inscribed in a chamfered fill, or have an
/// extra authored vertex along a face. Certify only the placed rectangle,
/// never the polygon's bounding box. A convex polygon is the intersection
/// of its edge half-planes. All corners must satisfy every half-plane.
fn contains_stock(points: &[Point], stock: [Point; 4], eps: f64) -> bool {
    if !(3..=32).contains(&points.len()) {
        return false;
    }
    let mut sign = 0.;
    for (i, &a) in points.iter().enumerate() {
        let edge = points[(i + 1) % points.len()] - a;
        if edge.norm() <= eps {
            continue;
        }
        let axis = edge.unit();
        for &p in &stock {
            let distance = axis.cross(p - a);
            if distance.abs() <= eps {
                continue;
            }
            if sign == 0. {
                sign = distance.signum();
            }
            if sign * distance < 0. {
                return false;
            }
        }
    }
    sign != 0.
}

pub(super) fn inscribed<'a>(
    page: &'a PageScan,
    ready: &HashMap<&str, &'a Wall>,
    cells: &mut Vec<Cell<'a>>,
) {
    let Some(ids) = &page.placement_polygon_paint_ids else {
        return;
    };
    let ids: HashSet<_> = ids.iter().collect();
    let paint: HashMap<_, _> = page
        .primitives
        .iter()
        .filter_map(|p| {
            if !ids.contains(&p.id) || !structural(p) {
                return None;
            }
            let crate::model::Shape::Polyline {
                points,
                closed: true,
                filled: true,
            } = &p.shape
            else {
                return None;
            };
            Some((p.id.as_str(), points.as_slice()))
        })
        .collect();
    for w in &page.walls {
        if !ready.contains_key(w.id.as_str()) || w.curve.is_some() || w.thickness <= 0. {
            continue;
        }
        let dir = (w.end - w.start).unit();
        let side = Point::new(-dir.y, dir.x) * (w.thickness * 0.5);
        let stock = [w.start - side, w.end - side, w.end + side, w.start + side];
        for id in &w.source_ids {
            let Some(points) = paint.get(id.as_str()) else {
                continue;
            };
            if contains_stock(points, stock, roundoff(w)) {
                cells.push((id.as_str(), stock));
                break;
            }
        }
    }
}

pub(super) fn entrance<'a>(
    cells: &[Cell<'a>],
    wall: &Wall,
    tip: Point,
    inward: Point,
    eps: f64,
    layered: &[String],
) -> Option<Vec<&'a str>> {
    let side = Point::new(-inward.y, inward.x) * (wall.thickness * 0.5);
    let depth = (wall.thickness * 0.2).min(wall.start.distance(wall.end) * 0.5);
    let proof = cover(
        cells,
        tip - side,
        tip + side,
        tip - side + inward * depth,
        eps,
    )?;
    wall.source_ids
        .iter()
        .chain(layered)
        .any(|s| proof.contains(&s.as_str()))
        .then_some(proof)
}

fn elbow(a: Arm, b: Arm) -> Option<Point> {
    if a.dir.dot(b.dir).abs() > 1e-10 {
        return None;
    }
    let x = (a.tip - b.tip).dot(a.dir);
    let y = (b.tip - a.tip).dot(b.dir);
    if !(0.39..=0.66).contains(&(x / b.wall.thickness))
        || !(0.39..=0.66).contains(&(y / a.wall.thickness))
    {
        return None;
    }
    Some(a.tip - a.dir * x)
}

fn opposite(a: Arm, b: Arm) -> bool {
    let w = a.wall.thickness.min(b.wall.thickness);
    let gap = (a.tip - b.tip).dot(a.dir);
    a.dir.dot(b.dir) < -1. + 1e-12
        && gap > 0.
        && gap <= 1.2 * w
        && (a.tip - b.tip).cross(a.dir).abs() <= 0.001 * w
}

fn contact<'a>(cells: &[Cell<'a>], portals: &[[Point; 2]], a: Arm, b: Arm) -> Option<Vec<&'a str>> {
    let eps = roundoff(a.wall).max(roundoff(b.wall));
    let x = a.dir;
    let y = Point::new(-x.y, x.x);
    let center = (a.tip + b.tip) * 0.5;
    let depth = (a.tip - b.tip).dot(x) * 0.5;
    let width = (a.tip - b.tip).dot(y).abs() * 0.5;
    let (origin, across, along, half) = if let Some(hub) = elbow(a, b) {
        (hub, a.tip, b.tip, width)
    } else if opposite(a, b) {
        // A tiny difference in finish thickness may shift an axis. Use
        // the narrower core's exact width and alignment for the proof.
        let thin = if a.wall.thickness <= b.wall.thickness {
            a
        } else {
            b
        };
        let half = thin.wall.thickness * 0.5;
        let base = thin.tip - y * half;
        (
            base,
            base + y * (2. * half),
            base - thin.dir * (2. * depth),
            half + width,
        )
    } else {
        return None;
    };
    if intersects_aperture(portals, center, x, y, depth + eps, half + eps) {
        return None;
    }
    let mut proof = cover(cells, origin, across, along, eps)?;
    for arm in [a, b] {
        proof.extend(entrance(cells, arm.wall, arm.tip, arm.dir, eps, &[])?);
    }
    proof.sort_unstable();
    proof.dedup();
    Some(proof)
}

pub(in super::super) fn cores<'a>(
    g: &mut Graph<'a>,
    page: &'a PageScan,
    walls: &HashMap<&str, &'a Wall>,
    structural_contacts: bool,
) {
    let Some(paint) = &page.placement_paint_ids else {
        return;
    };
    let visible: HashSet<_> = paint.iter().collect();
    let mut cells: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            if visible.contains(&p.id) && structural(p) {
                Some((p.id.as_str(), painted_rectangle(&p.shape)?))
            } else {
                None
            }
        })
        .collect();
    remainders(page, &mut cells);
    inscribed(page, walls, &mut cells);
    if cells.is_empty() {
        return;
    }
    let partners = seams::split_cells(page, &mut cells);
    let portals = apertures(page);
    let mut arms = Vec::new();
    for wall in &page.walls {
        if !walls.contains_key(wall.id.as_str()) || wall.curve.is_some() || wall.thickness <= 0. {
            continue;
        }
        for (tip, end) in [(wall.start, wall.end), (wall.end, wall.start)] {
            let Some(&at) = g.at.get(&point_key(tip)) else {
                continue;
            };
            if g.vertices[at].degree == 1 && g.solids.contains(&(wall.id.as_str(), at)) {
                arms.push(Arm {
                    wall,
                    at,
                    tip,
                    dir: (end - tip).unit(),
                });
            }
        }
    }
    let Some(mut work) = 6_000_000usize.checked_sub(arms.len().saturating_pow(2)) else {
        return;
    };
    let mut choices = vec![Vec::new(); arms.len()];
    let mut pairs = Vec::new();
    for (i, &a) in arms.iter().enumerate() {
        for (j, &b) in arms.iter().enumerate().skip(i + 1) {
            if a.at == b.at || a.wall.id == b.wall.id || (elbow(a, b).is_none() && !opposite(a, b))
            {
                continue;
            }
            let Some(left) = work.checked_sub(cells.len() * 3 + portals.len()) else {
                return;
            };
            work = left;
            let Some(mut ids) = contact(&cells, &portals, a, b) else {
                continue;
            };
            for k in 0..ids.len() {
                if let Some(&partner) = partners.get(ids[k]) {
                    ids.push(partner);
                }
            }
            choices[i].push(j);
            choices[j].push(i);
            pairs.push((i, j, ids));
        }
    }
    let layered: HashMap<_, _> = page
        .placement_decisions
        .iter()
        .flatten()
        .filter(|d| {
            structural_contacts
                && d.reason == crate::placement::WallReason::PaintedWallLayersBetweenFaces
        })
        .map(|d| (d.wall_id.as_str(), d.support_source_ids.as_slice()))
        .collect();
    // Two proved quadrants of a T share one exact hub. Never draw a
    // triangle by routing each incident pair independently.
    for (serial, (i, j, mut ids)) in pairs.iter().cloned().enumerate() {
        let (a, b) = (arms[i], arms[j]);
        if g.vertices[a.at].degree != 1 || g.vertices[b.at].degree != 1 {
            continue;
        }
        let id = format!("p{}:core-seam:{}", page.page_number, serial + 1);
        if choices[i].len() == 1 && choices[j].len() == 1 {
            // A layered stem has face strokes as its source and the core
            // fills as support. A complete transverse bearing patch may
            // split an otherwise unique, already proven collinear seam.
            if !layered.is_empty()
                && opposite(a, b)
                && (a.tip - b.tip).cross(a.dir).abs() <= roundoff(a.wall)
                && let Some(left) = work.checked_sub(arms.len())
            {
                work = left;
                let mut stems = arms.iter().enumerate().filter_map(|(k, &s)| {
                    let support = *layered.get(s.wall.id.as_str())?;
                    let hub = elbow(s, a)?;
                    (choices[k].is_empty()
                        && g.vertices[s.at].degree == 1
                        && elbow(s, b)?.distance(hub) <= roundoff(s.wall)
                        && !g.at.contains_key(&point_key(hub)))
                    .then_some((s, hub, support))
                });
                if let Some((stem, hub, support)) = stems.next()
                    && stems.next().is_none()
                    && let Some(left) = work.checked_sub(cells.len() * 2 + portals.len())
                {
                    work = left;
                    let eps = roundoff(stem.wall);
                    let half = stem.wall.thickness * 0.5;
                    let side = a.dir * half;
                    if !intersects_aperture(
                        &portals,
                        (stem.tip + hub) * 0.5,
                        a.dir,
                        stem.dir,
                        half + eps,
                        stem.tip.distance(hub) * 0.5 + eps,
                    ) && let Some(mut patch) =
                        cover(&cells, stem.tip - side, stem.tip + side, hub - side, eps)
                        && let Some(entry) =
                            entrance(&cells, stem.wall, stem.tip, stem.dir, eps, support)
                    {
                        patch.extend(entry);
                        for k in 0..patch.len() {
                            if let Some(&partner) = partners.get(patch[k]) {
                                patch.push(partner);
                            }
                        }
                        ids.extend(patch);
                        seams::hub(g, hub, [stem, a, b], &id, ids);
                        continue;
                    }
                }
            }
            if let Some(row) = g.link(a.at, b.at, &[]) {
                row["connectionId"] = json!(id);
                row["connectionKind"] = json!("SourceBackedLiningContact");
                row["materialWallIds"] = json!([a.wall.id, b.wall.id]);
                row["sourceIds"] = json!(ids);
            }
            continue;
        }
        for (i, j) in [(i, j), (j, i)] {
            let (a, b) = (arms[i], arms[j]);
            let Some(hub) = elbow(a, b) else { continue };
            if choices[i].len() != 2 || g.at.contains_key(&point_key(hub)) {
                continue;
            }
            let Some(&k) = choices[i].iter().find(|&&k| k != j) else {
                continue;
            };
            let c = arms[k];
            if g.vertices[c.at].degree != 1
                || !opposite(b, c)
                || !elbow(a, c).is_some_and(|other| other.distance(hub) <= roundoff(a.wall))
                || choices[j].iter().any(|&n| n != i && n != k)
                || choices[k].iter().any(|&n| n != i && n != j)
            {
                continue;
            }
            let Some((_, _, proof)) = pairs
                .iter()
                .find(|(l, r, _)| (*l, *r) == (i.min(k), i.max(k)))
            else {
                continue;
            };
            ids.extend(proof);
            seams::hub(g, hub, [a, b, c], &id, ids);
            break;
        }
    }
}
