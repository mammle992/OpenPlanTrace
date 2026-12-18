//! Corroborate a skew divider from two independent fills, full face strokes
//! and a transverse filled wall at BOTH ends. Use finite support instead of
//! whichever endpoint happened to be snapped first in the node graph.
use super::*;
use crate::model::BodyEvidence;

fn skew(w: &Wall) -> bool {
    let v = w.end - w.start;
    w.body == BodyEvidence::FilledBody
        && w.curve.is_none()
        && w.thickness > 0.
        && v.norm() > 8. * w.thickness
        && v.x.abs().min(v.y.abs()) > w.thickness
        && (4..=12).contains(&w.source_ids.len())
}

fn support(w: &Wall, t: Point, host: &Wall) -> bool {
    if host.id == w.id
        || host.curve.is_some()
        || host.body != BodyEvidence::FilledBody
        || !(0.9..=1.1).contains(&(host.thickness / w.thickness))
    {
        return false;
    }
    let u = (host.end - host.start).unit();
    let along = (t - host.start).dot(u);
    let depth = (t - host.start).cross(u).abs();
    (w.end - w.start).unit().dot(u).abs() < 0.004
        && along >= 2. * w.thickness
        && along <= host.start.distance(host.end) - 2. * w.thickness
        && (depth - host.thickness * 0.5).abs() <= 0.02 * host.thickness
}

pub(super) fn proof(page: &PageScan, w: &Wall) -> Option<Vec<String>> {
    if !skew(w) {
        return None;
    }
    let [a, b, c, d] = corners(w.start, w.end, w.thickness);
    let near = |p: Point, q: Point| p.distance(q) <= 1e-5 * w.thickness;
    let mut proof = vec![];
    let mut rails = [false; 2];
    let mut winding = [false; 2];
    for p in &page.primitives {
        if p.layer.is_some()
            || p.layer_category_override.is_some()
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
            || !w.source_ids.contains(&p.id)
        {
            continue;
        }
        match &p.shape {
            Shape::Line { start, end } => {
                for (i, (x, y)) in [(a, b), (c, d)].into_iter().enumerate() {
                    if (near(*start, x) && near(*end, y)) || (near(*start, y) && near(*end, x)) {
                        rails[i] = true;
                        proof.push(p.id.clone());
                    }
                }
            }
            Shape::Polyline {
                points,
                closed: true,
                filled: true,
            } => {
                let ps = match points.as_slice() {
                    [p, q, r, s] => [*p, *q, *r, *s],
                    [p, q, r, s, end] if near(*p, *end) => [*p, *q, *r, *s],
                    _ => continue,
                };
                if ![a, b, c, d].iter().all(|x| ps.iter().any(|y| near(*x, *y))) {
                    continue;
                }
                let [x, y, z, k] = ps;
                if (x.distance(z) - y.distance(k)).abs() > 1e-5 * w.thickness
                    || (y - x).dot(z - y).abs() > 1e-5 * w.thickness.powi(2)
                {
                    continue;
                }
                winding[((y - x).cross(z - y) > 0.) as usize] = true;
                proof.push(p.id.clone());
            }
            _ => {}
        }
    }
    if rails != [true, true] || winding != [true, true] {
        return None;
    }
    for t in [w.start, w.end] {
        let mut hosts = page.walls.iter().filter(|b| support(w, t, b));
        let h = hosts.next()?;
        if hosts.next().is_some()
            || h.source_ids.is_empty()
            || h.source_ids.len() > 8
            || h.source_ids.iter().any(|id| w.source_ids.contains(id))
        {
            return None;
        }
        proof.extend(h.source_ids.iter().cloned());
    }
    Some(proof)
}

pub(super) fn select(page: &PageScan, initial: &[WallDecision]) -> Vec<Row> {
    let candidates = page
        .walls
        .iter()
        .zip(initial)
        .filter(|(w, d)| {
            d.status == WallStatus::Review
                && d.reason == WallReason::ConnectedWallNeedsReview
                && skew(w)
        })
        .map(|(w, _)| w)
        .collect::<Vec<_>>();
    if candidates
        .len()
        .saturating_mul(page.primitives.len() + page.walls.len() * 2)
        > WORK / 2
    {
        return vec![];
    }
    candidates
        .into_iter()
        .filter_map(|w| proof(page, w).map(|p| (w.clone(), p)))
        .collect()
}
