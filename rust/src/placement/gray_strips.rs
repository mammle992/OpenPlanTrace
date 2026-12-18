//! Some CAD exports divide a single opaque wall at each T-junction.
//! Require exact tiling, visible independent face pens and closed ends.
//! An outlined cabinet or an elevation alone is insufficient evidence.
use super::{
    WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    masked_junction_stock::occupied,
};
use crate::{
    finish_visibility::VisibilityStatus,
    model::{BodyEvidence, PageScan, Point, Primitive, Shape, Wall},
};
use std::collections::HashSet;
type Row = (Wall, Vec<String>);
const EPS: f64 = 1e-6;
fn oriented(p: Point, v: bool) -> Point {
    if v { Point::new(p.y, p.x) } else { p }
}

#[derive(Clone, Copy)]
struct Tile<'a> {
    id: &'a str,
    pts: [Point; 4],
}
#[derive(Clone, Copy)]
struct Block<'a> {
    id: &'a str,
    low: f64,
    high: f64,
    start: [f64; 2],
    end: [f64; 2],
}
impl<'a> Tile<'a> {
    fn block(self, v: bool) -> Option<Block<'a>> {
        let mut pts = self.pts.map(|a| oriented(a, v));
        pts.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
        let [a, b, c, d] = pts;
        let t = c.y - a.y;
        if a.y != b.y
            || c.y != d.y
            || t <= EPS
            || b.x - a.x < 1.5 * t
            || d.x - c.x < 1.5 * t
            || (a.x - c.x).abs() > 0.8 * t
            || (b.x - d.x).abs() > 0.8 * t
        {
            return None;
        }
        Some(Block {
            id: self.id,
            low: a.y,
            high: c.y,
            start: [a.x, c.x],
            end: [b.x, d.x],
        })
    }
}

#[derive(Clone, Copy)]
struct Rail<'a> {
    id: &'a str,
    a: Point,
    b: Point,
    pen: f64,
}
impl<'a> Rail<'a> {
    fn line(p: &'a Primitive) -> Option<Self> {
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let pen = p.stroke_width?;
        (pen > 0. && (start.x == end.x || start.y == end.y)).then_some(Self {
            id: &p.id,
            a: start,
            b: end,
            pen,
        })
    }
}

// Work in coordinates local to a single side or end. A side pen may
// disappear at a branch, but the entire interruption must be backed
// by another independently visible solid finishing exactly on that side.
fn side<'a>(
    x: f64,
    y: f64,
    sign: f64,
    vertical: bool,
    len: f64,
    t: f64,
    cap: bool,
    ids: &[String],
    tiles: &[Tile<'a>],
    rails: &[Rail<'a>],
    proof: &mut Vec<&'a str>,
    pen: &mut Option<f64>,
) -> Option<usize> {
    let mut intervals = vec![];
    for r in rails {
        if !(0.04..=0.16).contains(&(r.pen / t)) {
            continue;
        }
        let [a, b] = [r.a, r.b].map(|p| oriented(p, vertical));
        if (a.y - y).abs() > EPS || (b.y - y).abs() > EPS {
            continue;
        }
        let l = a.x.min(b.x) - x;
        let h = a.x.max(b.x) - x;
        if h <= EPS || l >= len - EPS || l < -1.1 * t || h > len + 1.1 * t {
            continue;
        }
        if cap && (l.abs() > EPS || (h - len).abs() > EPS) {
            continue;
        }
        if (r.pen - *pen.get_or_insert(r.pen)).abs() > EPS {
            return None;
        }
        intervals.push((l.max(0.), h.min(len), r.id, false));
    }
    for tile in tiles {
        let pts = tile.pts.map(|p| oriented(p, vertical));
        if pts.iter().any(|p| (p.y - y) * sign < -EPS)
            || !pts.iter().any(|p| (p.y - y) * sign > 0.5 * t)
            || ids.iter().any(|k| k == tile.id)
        {
            continue;
        }
        for j in 0..4 {
            let [a, b] = [pts[j], pts[(j + 1) % 4]];
            if (a.y - y).abs() > EPS || (b.y - y).abs() > EPS {
                continue;
            }
            let l = (a.x.min(b.x) - x).max(0.);
            let h = (a.x.max(b.x) - x).min(len);
            if h - l >= 0.5 * t && (cap || h - l <= 2. * t) {
                intervals.push((l, h, tile.id, true));
            }
        }
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.3.cmp(&b.3)));
    let mut ink = 0.;
    let mut to = 0_f64;
    let mut end = 0_f64;
    let mut touches = 0;
    for (l, h, id, fill) in intervals {
        if l > end + EPS {
            return None;
        }
        if !fill {
            ink += (h - l.max(to)).max(0.);
            to = to.max(h);
        }
        if h > end + EPS {
            proof.push(id);
            if fill {
                touches += 1;
            }
            end = h;
        }
    }
    (end >= len - EPS && (cap || ink >= 0.9 * len)).then_some(touches)
}

fn chain<'a>(
    run: &[Block<'a>],
    v: bool,
    tiles: &[Tile<'a>],
    rails: &[Rail<'a>],
    page: u32,
) -> Option<Row> {
    let (first, last) = (run.first()?, run.last()?);
    let (low, high) = (first.low, first.high);
    let (x, e) = (first.start[0], last.end[0]);
    let t = high - low;
    if run.len() > 32 || first.start[1] != x || last.end[1] != e || e - x < 12. * t {
        return None;
    }
    let ids: Vec<_> = run.iter().map(|b| b.id.to_owned()).collect();
    let mut proof = vec![];
    let mut pen = None;
    let mut contacts = 0;
    for (a, b, s, dir, len, cap) in [
        (x, low, -1., v, e - x, false),
        (x, high, 1., v, e - x, false),
        (low, x, -1., !v, t, true),
        (low, e, 1., !v, t, true),
    ] {
        contacts += side(
            a, b, s, dir, len, t, cap, &ids, tiles, rails, &mut proof, &mut pen,
        )?;
    }
    if contacts < 2 || proof.len() > 96 {
        return None;
    }
    proof.sort_unstable();
    proof.dedup();
    let at = |s| oriented(Point::new(s, (high + low) * 0.5), v);
    Some((
        Wall {
            id: String::new(),
            page,
            start: at(x),
            end: at(e),
            curve: None,
            thickness: t,
            source_ids: ids,
            body: BodyEvidence::FilledBody,
            requires_review: true,
        },
        proof.into_iter().map(str::to_owned).collect(),
    ))
}

// The same structural stock must recur in both directions. Require a
// constellation of independent two-sided assemblies on this plan, and
// exclude patches that touch another proposed body on the same axis.
fn select(page: &PageScan) -> Option<Vec<Row>> {
    page.pdf_input.as_ref()?;
    let inv = page.finish_visibility.as_ref()?;
    let inventory = &inv.neutral_strip_ids;
    if inv.status != VisibilityStatus::Available || !(12..=2048).contains(&inventory.len()) {
        return None;
    }
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut tiles = vec![];
    let mut rails = vec![];
    for p in &page.primitives {
        if p.layer.is_some()
            || p.layer_category_override.is_some()
            || excluded.contains(&p.id)
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        if let Some(r) = Rail::line(p) {
            rails.push(r);
        }
        if let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
            && inventory.binary_search(&p.id).is_ok()
            && (points.len() == 4 || points.len() == 5 && points.first() == points.last())
        {
            tiles.push(Tile {
                id: &p.id,
                pts: points[..4].try_into().ok()?,
            });
        }
    }
    if tiles.len() < 12 || tiles.len().checked_mul(rails.len() + tiles.len() * 4)? > 2_000_000 {
        return None;
    }
    let mut candidates = vec![];
    for v in [false, true] {
        let mut blocks: Vec<_> = tiles.iter().filter_map(|a| a.block(v)).collect();
        blocks.sort_by(|a, b| {
            a.low
                .total_cmp(&b.low)
                .then(a.high.total_cmp(&b.high))
                .then(a.start[0].total_cmp(&b.start[0]))
        });
        let mut from = 0;
        for i in 0..blocks.len() {
            let a = blocks[i];
            if blocks
                .get(i + 1)
                .is_some_and(|b| a.low == b.low && a.high == b.high && a.end == b.start)
            {
                continue;
            }
            if let Some(r) = chain(&blocks[from..=i], v, &tiles, &rails, page.page_number) {
                candidates.push(r);
            }
            from = i + 1;
        }
    }
    if !(3..=256).contains(&candidates.len()) {
        return None;
    }
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.as_deref()?)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let blocked = occupied(page, &ready);
    let bodies: Vec<_> = candidates
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect();
    if bodies.len().checked_mul(blocked.len())? > 1_000_000 {
        return None;
    }
    let mut selected = vec![];
    for (i, (mut w, proof)) in candidates.into_iter().enumerate() {
        let hit = |b| overlaps(bodies[i], b, 1e-8) || beside_ready_wall(&w, b);
        if blocked.iter().any(|a| hit(a.outline))
            || bodies.iter().enumerate().any(|(j, &b)| i != j && hit(b))
        {
            continue;
        }
        w.id = format!("neutral-strip:{}:{}", page.page_number, selected.len() + 1);
        selected.push((w, proof));
    }
    let vertical = selected
        .iter()
        .filter(|(w, _)| w.start.x == w.end.x)
        .count();
    if selected.len() < 3 || vertical == 0 || vertical == selected.len() {
        return None;
    }
    Some(selected)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn supported(
        vertical: bool,
        missing: bool,
        gap: f64,
        duplicate: bool,
        short_cap: bool,
        rotation: f64,
    ) -> Option<Row> {
        let pt = |x, y| oriented(Point::new(x * rotation, y * rotation), vertical);
        let tile = |id, x, y, z, f| Tile {
            id,
            pts: [pt(x, y), pt(x, f), pt(z, f), pt(z, y)],
        };
        let tiles = [
            tile("long", 0., 0., 40., 2.),
            tile("a", 10., 2., 12., 6.),
            tile("b", 18., -3., 20., 0.),
        ];
        let r = |id, x, y, z, f| Rail {
            id,
            pen: 0.2 * rotation,
            a: pt(x, y),
            b: pt(z, f),
        };
        let mut rails = vec![
            r("a", 0., 0., 18., 0.),
            r("b", 20., 0., 40., 0.),
            r("c", 0., 2., 10., 2.),
            r("d", 12. + gap, 2., 40., 2.),
            r("first", 0., 0., 0., 2.),
            r("last", 40., 0., 40., if short_cap { 1.9 } else { 2. }),
        ];
        if missing {
            rails.remove(1);
        }
        if duplicate {
            rails.extend_from_within(0..2);
        }
        chain(&[tiles[0].block(vertical)?], vertical, &tiles, &rails, 3)
    }
    #[test]
    fn interrupted_ink_needs_an_exact_branch_and_two_closed_ends() {
        for v in [false, true] {
            for scale in [0.25, 1., 10.] {
                let (w, proof) = supported(v, false, 0., false, false, scale).unwrap();
                assert_eq!(w.thickness, 2. * scale);
                assert!(proof.iter().any(|p| p == "first"));
                assert!(supported(v, true, 0., true, false, scale).is_none());
                assert!(supported(v, false, 0.05, false, false, scale).is_none());
                assert!(supported(v, false, 0., false, true, scale).is_none());
            }
        }
    }
}
pub(super) fn derive(page: &PageScan) -> Vec<Row> {
    select(page).unwrap_or_default()
}
