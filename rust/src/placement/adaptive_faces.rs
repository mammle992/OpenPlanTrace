//! Two layerless CAD conventions. For a textured partition, the texture
//! locates a possible core but only drafted faces determine the geometry.
//! For a broad pen plan, the visible ink is already the wall thickness.
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
    painted_rectangle,
};
use crate::model::{BodyEvidence, PageScan, Point, Shape, Wall};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashSet},
};
mod broad;
mod returns;
mod skew;
#[cfg(test)]
pub(crate) use super::painted_junctions::tests::fixture as face_fixture;
#[cfg(test)]
mod tests;

const PREFIX: &str = "structural-face:";
const LIMIT: usize = 6_000_000;
const MEDIAN_PROFILE_REVISION: u8 = 72;
pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}
#[derive(Clone, Copy)]
struct Line<'a> {
    a: Point,
    b: Point,
    id: &'a str,
}

#[derive(Clone, Copy)]
struct Rail<'a> {
    a: f64,
    b: f64,
    h: f64,
    id: &'a str,
}

struct Body<'a> {
    a: Point,
    b: Point,
    t: f64,
    sources: Vec<&'a str>,
    support: BTreeSet<&'a str>,
    kind: BodyEvidence,
}
impl Body<'_> {
    fn axis(&self) -> Point {
        (self.b - self.a).unit()
    }
    fn quad(&self) -> [Point; 4] {
        corners(self.a, self.b, self.t)
    }
}

fn texture<'a>(id: &'a str, min: Point, max: Point, lines: &[Line<'a>]) -> Option<Body<'a>> {
    let span = max - min;
    let t = span.x.min(span.y);
    let len = span.x.max(span.y);
    if t <= 1e-6 || !(2.25..=90.).contains(&(len / t)) {
        return None;
    }
    let u = if span.x > span.y {
        Point::new(1., 0.)
    } else {
        Point::new(0., 1.)
    };
    let side = Point::new(-u.y, u.x);
    let origin = (min + max - u * len) * 0.5;
    let local = |p: Point| {
        let v = p - origin;
        Point::new(u.dot(v), u.cross(v))
    };
    let mut faces = [vec![], vec![]];
    let mut ticks = [vec![], vec![]];
    let mut oblique = vec![];
    for l in lines {
        let [p, q] = [l.a, l.b].map(local);
        let (a, b) = (p.x.min(q.x), p.x.max(q.x));
        if a > len || b < 0. || p.y.min(q.y) > t || p.y.max(q.y) < -t {
            continue;
        }
        let h = (p.y + q.y) * 0.5;
        let i = usize::from(h > 0.);
        let dy = (p.y - q.y).abs();
        if dy < t * 1e-5
            && (0.36..=0.69).contains(&(h.abs() / t))
            && b.min(len) - a.max(0.) > 0.53 * len
        {
            if faces[i].len() >= 32 {
                return None;
            }
            faces[i].push(Rail {
                a,
                b,
                h: h.abs(),
                id: l.id,
            });
        } else if (0.025..=0.22).contains(&((b - a) / t))
            && (0.02..=0.22).contains(&(dy / t))
            && (0.37..=0.70).contains(&(h.abs() / t))
            && a >= 0.
            && b <= len
        {
            ticks[i].push((a, (p.x - q.x) * (p.y - q.y) > 0., l.id));
        } else if dy > 4. * t && p.y.min(q.y) < -t && p.y.max(q.y) > t && b - a > 0.05 * dy {
            oblique.push((p, q, l.id));
        }
    }
    let mut proof = BTreeSet::from([id]);
    let mut lo: f64 = 0.;
    let mut hi = len;
    let mut inner = vec![];
    for side in faces {
        // Quantized image edges need not coincide with the pen. Find the
        // innermost full run, then a separate outside finish on that side.
        let core = side
            .iter()
            .filter(|r| r.h <= 0.52 * t && r.a.abs() < 0.28 * t && (r.b - len).abs() < 0.28 * t)
            .min_by(|a, b| a.h.total_cmp(&b.h))?;
        let skin = side
            .iter()
            .filter(|r| r.h >= 0.53 * t && (0.075..=0.22).contains(&((r.h - core.h) / t)))
            .min_by(|a, b| {
                (a.a.abs() + (a.b - len).abs()).total_cmp(&(b.a.abs() + (b.b - len).abs()))
            })?;
        for r in [core, skin] {
            lo = lo.max(r.a);
            hi = hi.min(r.b);
            proof.insert(r.id);
        }
        inner.push(*core);
    }
    // At a splayed corner stop inside the crossing face, not inside
    // the bounding box of the image mapped over the join.
    for (p, q, key) in oblique {
        let x = |y: f64| p.x + (q.x - p.x) * (y - p.y) / (q.y - p.y);
        let [a, b] = [x(-inner[0].h), x(inner[1].h)];
        if a.min(b) < t * 2. && a.max(b) > 0. {
            lo = lo.max(a.max(b));
            proof.insert(key);
        }
        if a.max(b) > len - t * 2. && a.min(b) < len {
            hi = hi.min(a.min(b));
            proof.insert(key);
        }
    }
    let width = inner[0].h + inner[1].h;
    if hi - lo < 2. * width || hi - lo < 0.54 * len {
        return None;
    }
    // Independent oblique hatching on both skins, distributed over the
    // span, distinguishes a repeated section from panel and table symbols.
    let hatched = |dir: bool| -> Option<BTreeSet<&'a str>> {
        let mut ids = BTreeSet::new();
        for marks in &ticks {
            let mut last = lo - t;
            let mut count = 0;
            let mut sorted: Vec<_> = marks
                .iter()
                .filter(|(x, d, _)| *d == dir && *x >= lo && *x <= hi)
                .collect();
            sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
            for &&(x, _, key) in &sorted {
                if x - last > 2.6 * t {
                    return None;
                }
                if x - last > 0.35 * t {
                    ids.insert(key);
                    last = x;
                    count += 1;
                }
            }
            if count < 2 || hi - last > 1.7 * t {
                return None;
            }
        }
        Some(ids)
    };
    proof.extend(hatched(false).or_else(|| hatched(true))?);
    let center = origin + side * ((inner[1].h - inner[0].h) * 0.5);
    Some(Body {
        a: center + u * lo,
        b: center + u * hi,
        t: width,
        sources: vec![inner[0].id, inner[1].id],
        support: proof,
        kind: BodyEvidence::ParallelFaces,
    })
}

fn derive(page: &PageScan, revision: u8) -> Vec<(Wall, Vec<String>)> {
    let Some(info) = &page.pdf_input else {
        return vec![];
    };
    if info.route == crate::input::raster::PdfRoute::Raster {
        return vec![];
    }
    let ids: HashSet<_> = info.source_image_ids.iter().collect();
    let broad = page
        .finish_visibility
        .as_ref()
        .is_some_and(|f| !f.broad_strokes.is_empty());
    if ids.is_empty() && !broad {
        return vec![];
    }
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|x| &x.wall.source_ids)
        .chain(page.objects.iter().flat_map(|x| &x.source_ids))
        .collect();
    let mut lines = vec![];
    let mut images = vec![];
    for p in &page.primitives {
        if p.layer.is_some()
            || p.layer_category_override.is_some()
            || excluded.contains(&p.id)
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        match p.shape {
            Shape::Line { start: a, end: b } => lines.push(Line { a, b, id: &p.id }),
            Shape::Image { min, max } if ids.contains(&p.id) => {
                images.push((p.id.as_str(), min, max))
            }
            _ => {}
        }
    }
    let mut potential = vec![];
    if images.len().saturating_mul(lines.len()) <= LIMIT {
        for (id, min, max) in images {
            if let Some(b) = texture(id, min, max, &lines) {
                potential.push(b);
            }
        }
    }
    if potential.len() > 512 {
        return vec![];
    }
    let mut proposals = vec![];
    for c in &potential {
        let peers: Vec<_> = potential
            .iter()
            .filter(|b| (b.t / c.t - 1.).abs() < 0.10)
            .collect();
        if peers.len() >= 4 && peers.iter().any(|b| b.axis().dot(c.axis()).abs() < 1e-5) {
            proposals.push(Body {
                a: c.a,
                b: c.b,
                t: c.t,
                sources: c.sources.clone(),
                support: c.support.clone(),
                kind: c.kind,
            });
        }
    }
    if !proposals.is_empty() {
        proposals.extend(skew::runs(
            page,
            &lines,
            revision >= MEDIAN_PROFILE_REVISION,
        ));
    }
    if broad {
        proposals.extend(broad::runs(page, &lines));
    }
    if proposals.is_empty() || proposals.len() > 512 {
        return vec![];
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let mut guards: Vec<_> = occupied(page, &ready)
        .into_iter()
        .map(|x| x.outline)
        .collect();
    guards.extend(
        super::bearing_spine_stock::material_contacts(page)
            .into_iter()
            .map(|x| x.outline),
    );
    guards.extend(page.pocket_stock.iter().map(|p| p.pocket_outline));
    guards.extend(
        page.short_pocket_cuts
            .iter()
            .flat_map(|p| [p.rough, p.chase]),
    );
    if guards.len().saturating_mul(proposals.len()) > LIMIT {
        return vec![];
    }
    // Two runs meeting at a T share a small corner patch. Keep the
    // through stock and shorten only the incoming tip to its actual face.
    let mut out = vec![];
    for (i, c) in proposals.iter().enumerate() {
        let axis = c.axis();
        let len = c.a.distance(c.b);
        let (mut lo, mut hi) = (0_f64, len);
        let mut proof = c.support.clone();
        for (j, b) in proposals.iter().enumerate() {
            if i == j || !overlaps(c.quad(), b.quad(), 1e-7) {
                continue;
            }
            if axis.dot(b.axis()).abs() > 1e-6 {
                hi = 0.;
                break;
            }
            let at = (b.a - c.a).dot(axis);
            let x = at.min(len - at);
            let p = (c.a - b.a).dot(b.axis());
            let y = p.min(b.a.distance(b.b) - p);
            if x > y + 1e-7 || ((x - y).abs() <= 1e-7 && i < j) {
                continue;
            }
            if x > b.t {
                hi = 0.;
                break;
            }
            if at < len * 0.5 {
                lo = lo.max(at + b.t * 0.5)
            } else {
                hi = hi.min(at - b.t * 0.5)
            }
            proof.extend(b.sources.iter().copied());
        }
        if hi - lo < 2. * c.t {
            continue;
        }
        let wall = Wall {
            id: format!("{PREFIX}{}:{}", page.page_number, i + 1),
            page: page.page_number,
            start: c.a + axis * lo,
            end: c.a + axis * hi,
            thickness: c.t,
            body: c.kind,
            curve: None,
            source_ids: c.sources.iter().map(|s| s.to_string()).collect(),
            requires_review: true,
        };
        let q = corners(wall.start, wall.end, wall.thickness);
        if guards
            .iter()
            .any(|&o| overlaps(q, o, 1e-7) || beside_ready_wall(&wall, o))
        {
            continue;
        }
        guards.push(q);
        out.push((wall, proof.into_iter().map(str::to_owned).collect()));
    }
    if revision >= 65 {
        returns::add(
            page.page_number,
            &lines,
            &mut out,
            &mut guards,
            proposals.len(),
            revision >= MEDIAN_PROFILE_REVISION,
        );
    }
    out
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    apply(page, MEDIAN_PROFILE_REVISION)
}

fn append_v64(page: &mut PageScan) -> Result<(), String> {
    apply(page, 64)
}

fn append_v65(page: &mut PageScan) -> Result<(), String> {
    apply(page, 65)
}

fn apply(page: &mut PageScan, revision: u8) -> Result<(), String> {
    let additions = derive(page, revision);
    if additions.is_empty() {
        return Ok(());
    }
    let ds = page
        .placement_decisions
        .as_mut()
        .ok_or("missing structural face decisions")?;
    if ds.len() != page.walls.len() {
        return Err("misaligned structural decisions".into());
    }
    for (w, support_source_ids) in additions {
        ds.push(WallDecision {
            wall_id: w.id.clone(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedStructuralFaces,
            component_id: format!("p{}:{}", page.page_number, w.id),
            component_wall_count: 1,
            junction_node_ids: vec![],
            support_wall_ids: vec![],
            support_source_ids,
            opening_ids: vec![],
            room_ids: vec![],
            placement_extent: None,
        });
        page.semantics
            .routing
            .push(crate::semantics::wall_route(&w));
        page.walls.push(w);
    }
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, revision: u8) -> Result<(), String> {
    super::grouped_hosts::rewind_frames(
        page,
        revision >= 64,
        PREFIX,
        |p| !derive(p, revision).is_empty(),
        match revision {
            0..=64 => append_v64,
            65..MEDIAN_PROFILE_REVISION => append_v65,
            _ => append,
        },
        "structural wall faces differ from visible ink and backing",
    )
}
