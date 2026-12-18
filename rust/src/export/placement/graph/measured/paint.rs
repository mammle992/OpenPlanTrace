//! Source-backed, non-material incidence through finite painted wall facings.
use super::super::assembly::{LiningContact, apertures, intersects_aperture};
use crate::{
    model::{BodyEvidence, LayerKind, PageScan, Point, Shape, Wall, on_segment},
    placement::{connections::ConnectionKind, painted_rectangle, roundoff},
};
use std::collections::{HashMap, HashSet};

#[cfg(test)]
mod tests;

struct Strip<'a> {
    id: &'a str,
    layer: &'a str,
    corners: [Point; 4],
}

struct Frame {
    origin: Point,
    x: Point,
    y: Point,
    half: f64,
    depth: f64,
    eps: f64,
}

impl Frame {
    /// Project only four complete, ordered corners in this wall frame.
    /// A diagonal, a notch or an incomplete transverse strip is not a seal.
    fn band(&self, strip: &Strip) -> Option<[f64; 4]> {
        let vertices = strip.corners.map(|p| {
            let d = p - self.origin;
            [d.dot(self.x), d.dot(self.y)]
        });
        let bounds = |i| {
            vertices
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
                    (a.min(v[i]), b.max(v[i]))
                })
        };
        let (l, r) = bounds(0);
        let (a, b) = bounds(1);
        if l > -self.half + self.eps || r < self.half - self.eps || b - a <= self.eps {
            return None;
        }
        let mut seen = 0u8;
        for [x, y] in vertices {
            let i = usize::from((x - r).abs() <= self.eps);
            let j = usize::from((y - b).abs() <= self.eps);
            if (x - [l, r][i]).abs() > self.eps || (y - [a, b][j]).abs() > self.eps {
                return None;
            }
            seen |= 1 << (i + 2 * j);
        }
        (seen == 15).then_some([l, r, a, b])
    }

    fn blocked(&self, segments: &[[Point; 2]]) -> bool {
        intersects_aperture(
            segments,
            self.origin + self.y * (self.depth * 0.5),
            self.x,
            self.y,
            self.half + self.eps,
            self.depth * 0.5 + self.eps,
        )
    }
}

struct Axis<'a, 'index> {
    w: &'a Wall,
    core: &'index Strip<'a>,
    proof: Vec<&'index Strip<'a>>,
    ends: [Point; 2],
    free: [bool; 2],
}

fn seal<'a>(
    frame: &Frame,
    stem: &Axis<'a, '_>,
    host: &Axis<'a, '_>,
    page: &'a PageScan,
) -> Option<Vec<&'a str>> {
    let eps = frame.eps;
    let [left, right, from, to] = frame.band(stem.core)?;
    if (left + frame.half).abs() > eps
        || (right - frame.half).abs() > eps
        || from >= -eps
        || to.abs() > eps
    {
        return None;
    }
    let [_, _, face, back] = frame.band(host.core)?;
    if face <= eps
        || (face + host.w.thickness * 0.5 - frame.depth).abs() > eps
        || (back - face - host.w.thickness).abs() > eps
    {
        return None;
    }
    let mut evidence = vec![stem.core.id, host.core.id];
    let mut bands = Vec::new();
    for strip in &host.proof {
        if strip.id == stem.core.id
            || strip.id == host.core.id
            || (strip.layer != stem.core.layer && strip.layer != host.core.layer)
        {
            continue;
        }
        let Some([_, _, lo, hi]) = frame.band(strip) else {
            continue;
        };
        if hi > eps && lo < face - eps {
            bands.push((lo, hi, strip.id))
        }
    }
    bands.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut end = 0.;
    for (lo, hi, id) in bands {
        if lo < -eps && end == 0. {
            // A facing overlapping the stem needs an independent cap exactly
            // on the cut plane. An overlap alone cannot attest incidence.
            let cap = page.primitives.iter().find(|p| {
                if p.layer.as_deref() != Some(stem.core.layer)
                    || !p.stroke_width.is_some_and(|w| w > 0.)
                    || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
                {
                    return false;
                }
                let Shape::Line { start, end } = p.shape else {
                    return false;
                };
                let off = frame.x * frame.half;
                let [a, b] = [frame.origin - off, frame.origin + off];
                (start.distance(a) <= eps && end.distance(b) <= eps)
                    || (start.distance(b) <= eps && end.distance(a) <= eps)
            })?;
            evidence.push(cap.id.as_str());
        } else if (lo - end).abs() > eps {
            return None;
        }
        evidence.push(id);
        end = hi;
    }
    if (end - face).abs() > eps {
        return None;
    }
    evidence.sort_unstable();
    evidence.dedup();
    Some(evidence)
}

pub(super) fn contacts<'a>(page: &'a PageScan, ready: &HashSet<&str>) -> Vec<LiningContact<'a>> {
    let (Some(pass), Some(paint)) = (&page.exterior_connections, &page.placement_paint_ids) else {
        return Vec::new();
    };
    if paint.is_empty() {
        return Vec::new();
    }
    let visible: HashSet<_> = paint.iter().collect();
    let remainder: HashMap<_, _> = page
        .placement_paint_remainders
        .iter()
        .filter(|r| r.annotation_mask.is_none())
        .map(|r| (&r.source_id, r.outline))
        .collect();
    let mut strips = HashMap::new();
    for p in &page.primitives {
        if !visible.contains(&p.id) && !remainder.contains_key(&p.id) {
            continue;
        }
        let Some(layer) = p
            .layer
            .as_deref()
            .filter(|s| crate::layers::is_named_wall(s))
        else {
            continue;
        };
        if p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall {
            continue;
        }
        let Some(original) = painted_rectangle(&p.shape) else {
            continue;
        };
        let corners = remainder.get(&p.id).copied().unwrap_or(original);
        strips.insert(
            &p.id,
            Strip {
                id: &p.id,
                layer,
                corners,
            },
        );
    }
    let nodes: HashMap<_, _> = pass.nodes.iter().map(|n| (&n.id, n)).collect();
    let decisions: HashMap<_, _> = page
        .placement_decisions
        .iter()
        .flatten()
        .map(|d| (&d.wall_id, d))
        .collect();
    let walls: HashMap<_, _> = page
        .walls
        .iter()
        .filter(|w| {
            ready.contains(w.id.as_str())
                && w.curve.is_none()
                && w.thickness > 0.
                && w.body == BodyEvidence::FilledBody
        })
        .map(|w| (&w.id, w))
        .collect();
    let mut axes = Vec::new();
    let mut segments = Vec::new();
    let mut work = 4_000_000usize;
    for e in &pass.edges {
        let (Some(&a), Some(&b)) = (nodes.get(&e.start_node_id), nodes.get(&e.end_node_id)) else {
            return Vec::new();
        };
        let ends = [a.position, b.position];
        segments.push((e, ends));
        if e.kind != ConnectionKind::Wall || !e.contributes_wall_material {
            continue;
        }
        let [id] = e.wall_ids.as_slice() else {
            continue;
        };
        let (Some(&w), Some(&d)) = (walls.get(id), decisions.get(id)) else {
            continue;
        };
        let [src] = w.source_ids.as_slice() else {
            continue;
        };
        let Some(core) = strips.get(src) else {
            continue;
        };
        if ends
            .iter()
            .any(|&p| on_segment(p, w.start, w.end).0.distance(p) > roundoff(w))
        {
            continue;
        }
        let Some(remaining) = work.checked_sub(d.support_source_ids.len()) else {
            return Vec::new();
        };
        work = remaining;
        let proof = d
            .support_source_ids
            .iter()
            .filter_map(|id| strips.get(id))
            .collect();
        let free = [a, b].map(|n| n.degree == 1 && (n.position == w.start || n.position == w.end));
        axes.push(Axis {
            w,
            core,
            proof,
            ends,
            free,
        });
    }
    let apertures = apertures(page);
    let mut accepted = Vec::new();
    let mut boxes = Vec::new();
    for stem in &axes {
        for i in 0..2 {
            if !stem.free[i] {
                continue;
            }
            let Some(remaining) = work.checked_sub(axes.len()) else {
                return Vec::new();
            };
            work = remaining;
            let mut found = None;
            let tip = stem.ends[i];
            let dir = (tip - stem.ends[i ^ 1]).unit();
            let half = stem.w.thickness * 0.5;
            for host in &axes {
                if host.w.id == stem.w.id {
                    continue;
                }
                let [a, b] = host.ends;
                let eps = roundoff(stem.w).max(roundoff(host.w));
                let hit = on_segment(tip, a, b).0;
                let depth = (hit - tip).dot(dir);
                if depth <= 0.5 * host.w.thickness
                    || depth > host.w.thickness
                    || (hit - tip).cross(dir).abs() > eps
                    || (a - b).dot(dir).abs() > eps
                    || hit.distance(a).min(hit.distance(b)) <= half + eps
                {
                    continue;
                }
                let charge =
                    page.primitives.len() + segments.len() + apertures.len() + host.proof.len();
                let Some(remaining) = work.checked_sub(charge) else {
                    return Vec::new();
                };
                work = remaining;
                let f = Frame {
                    origin: tip,
                    x: Point::new(-dir.y, dir.x),
                    y: dir,
                    half,
                    depth,
                    eps,
                };
                if f.blocked(&apertures)
                    || segments.iter().any(|(e, s)| {
                        !(e.kind == ConnectionKind::Wall
                            && (e.wall_ids.contains(&stem.w.id) || e.wall_ids.contains(&host.w.id)))
                            && f.blocked(std::slice::from_ref(s))
                    })
                {
                    continue;
                }
                let Some(sources) = seal(&f, stem, host, page) else {
                    continue;
                };
                let link = LiningContact {
                    ends: [tip, hit],
                    walls: [&stem.w.id, &host.w.id],
                    sources,
                };
                if found.replace((link, f)).is_some() {
                    found = None;
                    break;
                }
            }
            if let Some((link, f)) = found {
                boxes.push(f);
                accepted.push(link);
            }
        }
    }
    // Two individually supported proposals can still compete for the same
    // receiving patch. Withhold both, independent of source iteration order.
    if accepted.len().saturating_pow(2) > work {
        return Vec::new();
    }
    let mut blocked = vec![false; accepted.len()];
    for i in 0..accepted.len() {
        for j in 0..i {
            if boxes[i].blocked(&[accepted[j].ends]) || boxes[j].blocked(&[accepted[i].ends]) {
                blocked[i] = true;
                blocked[j] = true;
            }
        }
    }
    accepted
        .into_iter()
        .zip(blocked)
        .filter_map(|(link, blocked)| (!blocked).then_some(link))
        .collect()
}
