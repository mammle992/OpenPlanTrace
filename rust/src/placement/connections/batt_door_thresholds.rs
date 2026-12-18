//! Link a recessed hinged frame between two independently placed batt hosts.
use super::{
    Aperture, ConnectionKind, Link, OpeningEvidence, OpeningKind, PageScan, Point, Solid,
    WallReason, WallStatus,
    batt_thresholds::{cap, matches_outline, stroke},
    charge, crosses_aperture, ids,
};
use crate::{
    layers::named_exterior_wall,
    model::{Primitive, Shape},
    placement::exterior_piers::{corners, overlaps},
};
use std::collections::{HashMap, HashSet};

const MAX_WORK: usize = 350_000;
pub(super) const EVIDENCE: &str = "authored_recessed_batt_door_threshold_no_material";

fn segment(p: &Primitive) -> Option<[Point; 2]> {
    let Shape::Line { start, end } = p.shape else {
        return None;
    };
    (!p.id.contains(":clip:")).then_some([start, end])
}

struct Stock<'a> {
    anchor: usize,
    layer: &'a str,
    source: &'a str,
    split: bool,
    support: &'a [String],
}

fn stocks<'a>(
    page: &'a PageScan,
    solids: &[Solid],
    eps: f64,
    work: &mut usize,
) -> Result<Vec<Stock<'a>>, String> {
    let mut stock = Vec::new();
    let Some(decisions) = page.placement_decisions.as_ref() else {
        return Ok(stock);
    };
    for (anchor, s) in solids.iter().enumerate() {
        let w = &page.walls[s.wall];
        let d = &decisions[s.wall];
        if d.status != WallStatus::Ready
            || d.reason != WallReason::SourceBoundedExteriorCore
            || !super::super::exterior_cores::is_finite_batt(w)
        {
            continue;
        }
        charge(
            work,
            page.material_tiles.len() + page.partition_batt_fragments.len(),
        )?;
        let full = page.material_tiles.iter().filter_map(|t| {
            (d.support_source_ids.contains(&t.id) && matches_outline(s, &t.outline, eps))
                .then_some((t, false))
        });
        let divided = page.partition_batt_fragments.iter().filter_map(|r| {
            (d.support_source_ids.contains(&r.tile.id)
                && r.visible_fragments
                    .iter()
                    .any(|outline| matches_outline(s, outline, eps)))
            .then_some((&r.tile, true))
        });
        let mut matches = full.chain(divided).filter_map(|(t, split)| {
            t.layer.as_deref().map(|layer| Stock {
                anchor,
                layer,
                source: &t.id,
                split,
                support: &d.support_source_ids,
            })
        });
        if let Some(first) = matches.next()
            && matches.next().is_none()
        {
            stock.push(first);
        }
    }
    Ok(stock)
}

fn terminal(s: &Solid, axis: Point, eps: f64) -> Option<Point> {
    let direction = s.b - s.a;
    (direction.cross(axis).abs() <= eps).then_some(if direction.dot(axis) > 0. { s.b } else { s.a })
}

fn rails<'a>(
    lines: &[&'a Primitive],
    a: Point,
    b: Point,
    half: f64,
    layer: &'_ str,
    eps: f64,
    setback: bool,
) -> Option<[&'a Primitive; 2]> {
    let axis = (b - a).unit();
    let length = a.distance(b);
    let rail = |sign| {
        lines.iter().copied().find(|p| {
            if named_exterior_wall(p) != Some(layer) {
                return false;
            }
            let Some([u, v]) = segment(p).map(|q| q.map(|x| x - a)) else {
                return false;
            };
            let [x, y] = [u.dot(axis), v.dot(axis)];
            let [n, m] = [axis.cross(u) * sign, axis.cross(v) * sign];
            let at_lane = if setback {
                (half - eps..=half + eps).contains(&n)
            } else {
                (half - eps..=3. * half + eps).contains(&n)
            };
            x.min(y).abs() <= eps
                && (x.max(y) - length).abs() <= eps
                && (n - m).abs() <= eps
                && at_lane
        })
    };
    Some([rail(-1.)?, rail(1.)?])
}

fn intersects_image(page: &PageScan, a: Point, b: Point, normal: Point) -> bool {
    let clip = [a - normal, a + normal, b - normal, b + normal];
    let left = clip.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let right = clip.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let top = clip.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let bottom = clip.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    page.primitives.iter().any(|p| {
        matches!(p.shape, Shape::Image { min, max }
            if left < max.x && min.x < right && top < max.y && min.y < bottom)
    })
}

fn candidate(
    page: &PageScan,
    solids: &[Solid],
    apertures: &[Aperture],
    aperture: &Aperture<'_>,
    stock: &[Stock<'_>],
    native: &HashMap<&str, &Primitive>,
    eps: f64,
    work: &mut usize,
) -> Result<Option<Link>, String> {
    let o = aperture.opening;
    let [swing] = o.swing_observations.as_slice() else {
        return Ok(None);
    };
    let Some(arc) = native.get(swing.arc_source_id.as_str()) else {
        return Ok(None);
    };
    let Some(layer) = named_exterior_wall(arc) else {
        return Ok(None);
    };
    if !matches!(arc.shape, Shape::Arc { sweep, .. } if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() < 0.12)
        || !swing.open_leaf_source_ids.iter().any(|id| {
            native
                .get(id.as_str())
                .is_some_and(|p| named_exterior_wall(p) == Some(layer) && stroke(p).is_some())
        })
    {
        return Ok(None);
    }
    let swing_base = swing.closed_tip - swing.hinge;
    let mut axis = (aperture.rect.b - aperture.rect.a).unit();
    if axis.dot(swing_base) < 0. {
        axis = axis * -1.;
    }
    charge(work, stock.len().saturating_mul(stock.len()))?;
    let mut pairs = Vec::new();
    for near in stock.iter().filter(|r| !r.split && r.layer == layer) {
        let s = &solids[near.anchor];
        let Some(a) = terminal(s, axis, eps) else {
            continue;
        };
        let hinge = swing.hinge - a;
        let depth = hinge.dot(axis);
        if !(eps..=3. * s.half).contains(&depth) || hinge.cross(axis).abs() > 2. * s.half {
            continue;
        }
        for far in stock.iter().filter(|r| r.split && r.layer == layer) {
            let t = &solids[far.anchor];
            let Some(b) = terminal(t, axis * -1., eps) else {
                continue;
            };
            let tip_gap = (b - swing.closed_tip).dot(axis);
            if (b - a).cross(axis).abs() <= eps
                && (s.half - t.half).abs() <= eps
                && (eps..=8. * s.half).contains(&tip_gap)
            {
                pairs.push((near, far, a, b));
            }
        }
    }
    let [(near, far, a, b)] = pairs.as_slice() else {
        return Ok(None);
    };
    let [a, b] = [*a, *b];
    let half = solids[near.anchor].half;
    // The swing's flat projected base is only part of the recess. Use the
    // batt axis for exact source stations, after proving the door's direction.
    let axis = (b - a).unit();
    let allowed_drift = (swing.closed_tip - swing.hinge).norm() * 0.025;
    if (swing.closed_tip - swing.hinge).cross(axis).abs() > allowed_drift {
        return Ok(None);
    }
    charge(work, page.primitives.len().saturating_mul(4))?;
    let lines: Vec<_> = page
        .primitives
        .iter()
        .filter(|p| named_exterior_wall(p) == Some(layer))
        .collect();
    let opening_ink: Vec<_> = o
        .source_ids
        .iter()
        .filter_map(|id| native.get(id.as_str()).copied())
        .filter(|p| named_exterior_wall(p) == Some(layer))
        .collect();
    let far_ink: Vec<_> = far
        .support
        .iter()
        .filter_map(|id| native.get(id.as_str()).copied())
        .collect();
    let Some(far_cap) = cap(&far_ink, b, axis, half, eps) else {
        return Ok(None);
    };
    let mut rebates = Vec::new();
    let max_rebate = (swing.hinge - a).dot(axis).min(2. * half);
    let mut stations: Vec<_> = opening_ink
        .iter()
        .copied()
        .filter_map(stroke)
        .filter_map(|[p, q]| {
            let local = (p - a).dot(axis);
            (local > eps
                && local < max_rebate
                && ((p - q).dot(axis)).abs() <= eps
                && ((p - a).cross(axis).min((q - a).cross(axis)) < half - eps)
                && ((p - a).cross(axis).max((q - a).cross(axis)) > -half + eps))
                .then_some(local)
        })
        .collect();
    stations.sort_by(f64::total_cmp);
    stations.dedup_by(|u, v| (*u - *v).abs() <= eps);
    charge(
        work,
        stations.len().saturating_mul(lines.len()).saturating_mul(8),
    )?;
    for station in stations {
        let recessed = a + axis * station;
        let Some(continuation) = rails(&lines, a, recessed, half, layer, eps, true) else {
            continue;
        };
        let Some(casing) = rails(&lines, recessed, b, half, layer, eps, false) else {
            continue;
        };
        let Some(near_cap) = cap(&lines, recessed, axis, half, eps) else {
            continue;
        };
        if casing.iter().any(|p| stroke(p).is_some()) {
            rebates.push((continuation, casing, near_cap));
        }
    }
    let [(continuation, casing, near_cap)] = rebates.as_slice() else {
        return Ok(None);
    };
    charge(work, page.primitives.len() + solids.len() + apertures.len())?;
    let rough = corners(a, b, half * 2.);
    if intersects_image(page, a, b, Point::new(-axis.y, axis.x) * (3. * half))
        || solids.iter().enumerate().any(|(i, solid)| {
            let r = solid.rect();
            i != near.anchor
                && i != far.anchor
                && overlaps(rough, corners(r.a, r.b, r.half * 2.), eps)
        })
        || apertures.iter().any(|other| {
            let s = other.rect;
            o.id != other.opening.id
                && s.half > eps
                && overlaps(rough, corners(s.a, s.b, s.half * 2.), eps)
        })
        || crosses_aperture(a, b, apertures, Some(&o.id), eps, work)?
    {
        return Ok(None);
    }
    Ok(Some(Link {
        a,
        b,
        kind: ConnectionKind::DoorThreshold,
        wall_ids: ids([near.anchor, far.anchor].map(|i| page.walls[solids[i].wall].id.clone())),
        opening_ids: vec![o.id.clone()],
        source_ids: ids(o.source_ids.iter().cloned().chain(
            [near.source, far.source]
                .into_iter()
                .chain(far_cap)
                .chain(near_cap.iter().copied())
                .chain(continuation.iter().chain(casing).map(|p| p.id.as_str()))
                .map(str::to_owned),
        )),
        evidence: EVIDENCE,
        anchors: [Some(near.anchor), Some(far.anchor)],
    }))
}

pub(super) fn append(
    page: &PageScan,
    solids: &[Solid],
    apertures: &[Aperture],
    links: &mut Vec<Link>,
    eps: f64,
    work: &mut usize,
) -> bool {
    if page.partition_batt_fragments.is_empty() {
        return true;
    }
    let budget = (*work / 4).min(MAX_WORK);
    let mut remaining = budget;
    let mut collect = || -> Result<Vec<Link>, String> {
        charge(&mut remaining, page.primitives.len() + links.len())?;
        let native: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
        let resolved: HashSet<_> = links
            .iter()
            .filter(|l| l.kind == ConnectionKind::DoorThreshold)
            .flat_map(|l| l.opening_ids.iter().map(String::as_str))
            .collect();
        let stock = stocks(page, solids, eps, &mut remaining)?;
        let mut additions = Vec::new();
        for a in apertures.iter().filter(|a| {
            a.opening.kind == OpeningKind::Door
                && a.opening.evidence == OpeningEvidence::FiniteJambSwing
                && !resolved.contains(a.opening.id.as_str())
        }) {
            additions.extend(candidate(
                page,
                solids,
                apertures,
                a,
                &stock,
                &native,
                eps,
                &mut remaining,
            )?);
        }
        let mut incidence = HashMap::new();
        for edge in &additions {
            for p in [edge.a, edge.b] {
                *incidence.entry(super::point_key(p)).or_insert(0) += 1;
            }
        }
        additions.retain(|l| {
            [l.a, l.b]
                .iter()
                .all(|p| incidence[&super::point_key(*p)] == 1)
        });
        Ok(additions)
    };
    let additions = collect();
    *work -= budget - remaining;
    let Ok(additions) = additions else {
        return false;
    };
    if links.len().saturating_add(additions.len()) > super::MAX_EDGES {
        return false;
    }
    links.extend(additions);
    true
}
