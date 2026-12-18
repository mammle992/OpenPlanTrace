//! A partition can stop at the inside finish of an insulated facade. Trace
//! the finite layers from its drawn end cap to a single placed exterior core.
//! This only establishes incidence. No stock is projected through the finish.
use super::super::assembly::{LiningContact, apertures, intersects_aperture};
use super::*;
use crate::{
    model::{LayerKind, Shape},
    placement::{WallDecision, WallReason, insulation::MaterialTile},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
struct Stroke<'a> {
    id: &'a str,
    layer: &'a str,
    a: Point,
    b: Point,
}

struct Patch {
    tip: Point,
    along: Point,
    out: Point,
    half: f64,
    eps: f64,
}

impl Patch {
    fn local(&self, p: Point) -> Point {
        let v = p - self.tip;
        Point::new(v.dot(self.along), v.dot(self.out))
    }

    // Require all four distinct corners. A slanted edge at the end of
    // the host must never be extended via its bounding rectangle.
    fn covers(&self, t: &MaterialTile, lo: f64, hi: f64) -> bool {
        if t.repeat.unit().dot(self.out).abs() > 1e-9
            || (t.across.norm() - (hi - lo)).abs() > (hi - lo) * 0.0001
        {
            return false;
        }
        let pts = t.outline.map(|p| self.local(p));
        let left = pts.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let right = pts.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
        left <= -self.half + self.eps
            && right >= self.half - self.eps
            && [left, right].iter().all(|&x| {
                [lo, hi].iter().all(|&y| {
                    pts.iter()
                        .any(|p| (p.x - x).abs() <= self.eps && (p.y - y).abs() <= self.eps)
                })
            })
    }

    fn full(&self, s: Stroke) -> bool {
        (s.a.y - s.b.y).abs() <= self.eps
            && s.a.x.min(s.b.x) <= -self.half + self.eps
            && s.a.x.max(s.b.x) >= self.half - self.eps
    }

    // Trace both structural faces all the way to their common authored
    // end. The cap is often split into lining, batt and lining pieces.
    fn cap<'a>(&self, lines: &[Stroke<'a>], stem: &Wall, proof: &mut Vec<&'a str>) -> Option<f64> {
        let mut rails = vec![];
        for x in [-self.half, self.half] {
            let s = lines.iter().find(|s| {
                (s.a.x - x).abs() <= self.eps
                    && (s.b.x - x).abs() <= self.eps
                    && s.a.y.min(s.b.y) < -self.eps
                    && s.a.y.max(s.b.y) >= -self.eps
                    && stem.source_ids.iter().any(|id| id == s.id)
            })?;
            rails.push(*s);
        }
        let plane = rails[0].a.y.max(rails[0].b.y);
        let layer = rails[0].layer;
        if rails[1].layer != layer
            || (rails[1].a.y.max(rails[1].b.y) - plane).abs() > self.eps
            || crate::layers::is_named_exterior_wall(layer)
        {
            return None;
        }
        proof.extend(rails.iter().map(|s| s.id));
        let mut parts: Vec<_> = lines
            .iter()
            .filter(|s| {
                s.layer == layer
                    && (s.a.y - plane).abs() <= self.eps
                    && (s.b.y - plane).abs() <= self.eps
                    && s.a.x.min(s.b.x) >= -self.half - self.eps
                    && s.a.x.max(s.b.x) <= self.half + self.eps
            })
            .collect();
        parts.sort_unstable_by(|s, t| s.a.x.min(s.b.x).total_cmp(&t.a.x.min(t.b.x)));
        let mut at = -self.half;
        for s in parts {
            if s.a.x.min(s.b.x) > at + self.eps {
                return None;
            }
            if s.a.x.max(s.b.x) > at {
                proof.push(s.id);
                at = s.a.x.max(s.b.x);
            }
        }
        (at >= self.half - self.eps).then_some(plane)
    }
}

// Some PDFs expand a batt tile to separate native segments. Compare a
// complete central repeat to an independently measured tile on the same
// wall layer. Quantization tolerance applies to hatch strokes only.
fn expanded<'a>(
    lines: &[Stroke<'a>],
    tile: &MaterialTile,
    lo: f64,
    hi: f64,
    half: f64,
    work: &mut usize,
) -> Option<Vec<&'a str>> {
    let width = hi - lo;
    let pitch = tile.repeat.norm();
    let eps = width * 0.0002;
    if pitch <= eps
        || pitch > half * 2.
        || (width - tile.across.norm()).abs() > eps
        || !(6..=128).contains(&tile.strokes.len())
    {
        return None;
    }
    let mut strokes = vec![];
    for s in lines {
        if s.a.y.min(s.b.y) >= lo - eps
            && s.a.y.max(s.b.y) <= hi + eps
            && s.a.x.abs().max(s.b.x.abs()) <= half + eps
            && (s.a.y - s.b.y).abs() > eps
            && (s.a.x - s.b.x).abs() > eps
        {
            if strokes.len() == 256 {
                return None;
            }
            strokes.push(s);
        }
    }
    let strokes_match = |p: Point, q: Point, s: &Stroke| {
        (s.a.distance(p) <= eps && s.b.distance(q) <= eps)
            || (s.b.distance(p) <= eps && s.a.distance(q) <= eps)
    };
    for direction in [1., -1.] {
        for (origin, scale) in [(hi, -width), (lo, width)] {
            let map = |p: Point| Point::new((p.x - 0.5) * pitch * direction, origin + p.y * scale);
            let [u, v] = tile.strokes[0].map(map);
            for s in &strokes {
                let shift = Point::new((s.a.x + s.b.x - u.x - v.x) * 0.5, 0.);
                if shift.x.abs() + pitch * 0.5 > half + eps
                    || !strokes_match(u + shift, v + shift, s)
                {
                    continue;
                }
                *work = work.checked_sub(tile.strokes.len() * strokes.len())?;
                let found: Option<Vec<_>> = tile
                    .strokes
                    .iter()
                    .map(|segment| {
                        let [a, b] = segment.map(map);
                        strokes
                            .iter()
                            .find(|s| strokes_match(a + shift, b + shift, s))
                            .map(|s| s.id)
                    })
                    .collect();
                if found.is_some() {
                    return found;
                }
            }
        }
    }
    None
}

fn prove<'a>(
    page: &'a PageScan,
    src: &[Stroke<'a>],
    patch: &Patch,
    (stem, stem_decision): (&Wall, &WallDecision),
    host: &Wall,
    decision: &WallDecision,
    depth: f64,
    work: &mut usize,
) -> Option<Vec<&'a str>> {
    let face = depth - host.thickness * 0.5;
    let eps = patch.eps;
    *work = work.checked_sub(
        src.len()
            + page.material_tiles.len() * 3
            + decision.support_source_ids.len()
            + stem.source_ids.len()
            + host.source_ids.len(),
    )?;
    let support: HashSet<_> = decision.support_source_ids.iter().collect();
    let core = page.material_tiles.iter().find(|t| {
        support.contains(&t.id)
            && t.layer
                .as_deref()
                .is_some_and(crate::layers::is_named_exterior_wall)
            && patch.covers(t, face, face + host.thickness)
    })?;
    let layer = core.layer.as_deref()?;
    let mut lines = vec![];
    for s in src {
        let a = patch.local(s.a);
        let b = patch.local(s.b);
        if a.x.min(b.x) <= patch.half + eps
            && a.x.max(b.x) >= -patch.half - eps
            && a.y.min(b.y) <= face + eps
            && a.y.max(b.y) >= -eps
        {
            if lines.len() >= 512 {
                return None;
            }
            lines.push(Stroke { a, b, ..*s });
        }
    }
    let mut proof = vec![core.id.as_str()];
    let cap = patch.cap(&lines, stem, &mut proof)?;
    lines.retain(|s| s.layer == layer);
    let mut rails: Vec<_> = lines
        .iter()
        .filter(|&&s| patch.full(s) && s.a.y >= -eps && s.a.y <= face + eps)
        .copied()
        .collect();
    // Require the actual inner face of the selected exterior stock.
    // A coincident line from an unrelated outline is insufficient.
    if !rails
        .iter()
        .any(|s| (s.a.y - face).abs() <= eps && host.source_ids.iter().any(|id| id == s.id))
    {
        return None;
    }
    rails.sort_by(|a, b| a.a.y.total_cmp(&b.a.y).then(a.id.cmp(b.id)));
    proof.extend(rails.iter().map(|s| s.id));
    rails.dedup_by(|a, b| (a.a.y - b.a.y).abs() <= eps);
    if !(3..=4).contains(&rails.len())
        || rails[0].a.y.abs() > eps
        || (rails.last()?.a.y - face).abs() > eps
    {
        return None;
    }
    let lo = rails[rails.len() - 2].a.y;
    let width = face - lo;
    // A thin finish, optional crosshatched ply and a deeper insulated
    // service course. No inferred depth or fixed drawing scale.
    if width <= eps || rails[1].a.y > width * 0.5 || (rails.len() == 3 && cap.abs() > eps) {
        return None;
    }
    if rails.len() == 4 {
        let first = rails[1].a.y;
        if lo - first > width * 0.5 || (cap - lo).abs() > eps {
            return None;
        }
        // Here the physical stem ends before its drawn cap. Both break
        // planes must be the ones that certified the shortened placement.
        let extent = stem_decision.placement_extent.as_ref()?;
        if ![0., cap].into_iter().all(|y| {
            lines.iter().any(|&s| {
                patch.full(s)
                    && (s.a.y - y).abs() <= eps
                    && extent.source_ids.iter().any(|id| id == s.id)
            })
        }) {
            return None;
        }
        let mut marks = lines.iter().filter(|s| {
            (s.a.y.min(s.b.y) - first).abs() <= eps
                && (s.a.y.max(s.b.y) - lo).abs() <= eps
                && s.a.x.abs().max(s.b.x.abs()) < patch.half + eps
                && (s.a.x - s.b.x).abs() > eps
        });
        let a = marks.next()?;
        let b = marks.find(|b| {
            ((a.a.x + a.b.x) - (b.a.x + b.b.x)).abs() > (lo - first)
                && (a.a - a.b).unit().cross((b.a - b.b).unit()).abs() < 0.005
        })?;
        proof.extend([a.id, b.id]);
    }
    if let Some(t) = page
        .material_tiles
        .iter()
        .find(|t| t.layer == core.layer && support.contains(&t.id) && patch.covers(t, lo, face))
    {
        proof.push(&t.id);
    } else {
        let mut found = None;
        for t in page
            .material_tiles
            .iter()
            .filter(|t| t.layer == core.layer && (t.across.norm() - width).abs() < width * 0.0002)
        {
            *work = work.checked_sub(lines.len() * 4)?;
            if let Some(mut strokes) = expanded(&lines, t, lo, face, patch.half, work) {
                strokes.push(&t.id);
                found = Some(strokes);
                break;
            }
        }
        proof.extend(found?);
    }
    proof.sort_unstable();
    proof.dedup();
    Some(proof)
}

pub(super) fn contacts<'a>(
    page: &'a PageScan,
    walls: &HashMap<&str, &'a Wall>,
    links: &[(Point, Point, &ConnectionEdge)],
    existing: &[LiningContact],
) -> Vec<LiningContact<'a>> {
    use WallReason::*;
    if page.material_tiles.is_empty() {
        return vec![];
    }
    let mut stems = vec![];
    let mut hosts = vec![];
    for d in page.placement_decisions.iter().flatten() {
        let Some(&w) = walls.get(d.wall_id.as_str()) else {
            continue;
        };
        if w.curve.is_some() || w.thickness <= 0. {
            continue;
        }
        match d.reason {
            SourceBoundedExteriorCore => hosts.push((w, d)),
            SourceBoundedInsulatedPartition
            | SourceBoundedMeasuredFlank
            | SourceBoundedVisibleInsulationAssembly
            | SourceBoundedInteriorCore => stems.push((w, d)),
            _ => {}
        }
    }
    if hosts.is_empty() || stems.is_empty() {
        return vec![];
    }
    let src: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            let Shape::Line { start: a, end: b } = p.shape else {
                return None;
            };
            let layer = p.layer.as_deref()?;
            if (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
                || !crate::layers::is_named_wall(layer)
            {
                return None;
            }
            Some(Stroke {
                id: &p.id,
                a,
                b,
                layer,
            })
        })
        .collect();
    let mut blockers = apertures(page);
    blockers.extend(links.iter().map(|&(a, b, _)| [a, b]));
    blockers.extend(existing.iter().map(|c| c.ends));
    let mut work = 4_000_000usize;
    let mut out = vec![];
    for (stem, stem_decision) in stems {
        for (tip, far) in [(stem.start, stem.end), (stem.end, stem.start)] {
            let Some(left) = work.checked_sub(hosts.len() + blockers.len() + walls.len()) else {
                return vec![];
            };
            work = left;
            let outwards = (tip - far).unit();
            let along = Point::new(-outwards.y, outwards.x);
            let half = stem.thickness * 0.5;
            let mut candidates = hosts.iter().filter_map(|&(host, d)| {
                let eps = roundoff(stem).max(roundoff(host));
                let (hit, _) = on_segment(tip, host.start, host.end);
                let depth = (hit - tip).dot(outwards);
                ((hit - tip).dot(along).abs() <= eps
                    && (host.end - host.start).dot(outwards).abs() <= eps
                    && depth > host.thickness * 0.5 + eps
                    && depth <= host.thickness * 1.2
                    && hit.distance(host.start).min(hit.distance(host.end)) >= half - eps)
                    .then_some((host, d, hit, depth, eps))
            });
            let Some((host, d, hit, depth, eps)) = candidates.next() else {
                continue;
            };
            let at = (tip + hit) * 0.5;
            let touches = |segments: &[[Point; 2]]| {
                intersects_aperture(segments, at, along, outwards, half - eps, depth * 0.5 + eps)
            };
            if candidates.next().is_some()
                || touches(&blockers)
                || walls
                    .values()
                    .any(|w| w.id != host.id && w.id != stem.id && touches(&[[w.start, w.end]]))
            {
                continue;
            }
            let patch = Patch {
                tip,
                along,
                out: outwards,
                half,
                eps,
            };
            if let Some(sources) = prove(
                page,
                &src,
                &patch,
                (stem, stem_decision),
                host,
                d,
                depth,
                &mut work,
            ) {
                out.push(LiningContact {
                    ends: [tip, hit],
                    walls: [&stem.id, &host.id],
                    sources,
                });
            }
        }
    }
    out
}
