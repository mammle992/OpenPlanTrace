//! Retain the two independently authored white triangles at a wall mitre.
use super::{
    Cover, Frame, Graphics, Index, MaterialTile, Point, Receipt, Rect, Subpath, batt_corner,
    corners, source_order,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_TRIANGLES: usize = 512;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PaintedTriangle {
    pub source_id: String,
    pub points: [Point; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Mitre {
    pub touching_paint_source_id: String,
    pub triangles: [PaintedTriangle; 2],
}

/// A painted junction cell between two independent tiled wall bodies. This
/// receipt attaches to already-placed stock and never creates a wall itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BattMitre {
    pub batt_source_ids: [String; 2],
    pub triangles: [PaintedTriangle; 2],
}

pub(super) struct Triangle {
    pub(super) order: u64,
    pub(super) layer: String,
    pub(super) points: [Point; 3],
}

#[derive(Default)]
pub(super) struct PaintTracker {
    triangles: Vec<Triangle>,
    exhausted: bool,
}

impl PaintTracker {
    pub(super) fn candidates(&self) -> &[Triangle] {
        if self.exhausted { &[] } else { &self.triangles }
    }

    pub(super) fn capture_batt_mitres(
        &self,
        page: u32,
        bounds: Rect,
        covers: &[Cover],
        tiles: &[MaterialTile],
        limit: usize,
    ) -> Vec<Receipt> {
        if limit == 0 || self.candidates().len() < 2 {
            return vec![];
        }
        self.measure_batt_mitres(page, bounds, covers, tiles, limit)
            .unwrap_or_default()
    }

    fn measure_batt_mitres(
        &self,
        page: u32,
        bounds: Rect,
        covers: &[Cover],
        tiles: &[MaterialTile],
        limit: usize,
    ) -> Option<Vec<Receipt>> {
        let candidates: Vec<_> = tiles
            .iter()
            .filter_map(|t| {
                let layer = t
                    .layer
                    .as_deref()
                    .filter(|s| crate::layers::is_named_exterior_wall(s))?;
                Some((t, layer, batt_corner::batt_body(t)?))
            })
            .collect();
        if candidates.len() < 2 || candidates.len() > 128 {
            return Some(vec![]);
        }
        let mut work = super::WORK_LIMIT;
        let triangle_index = Index::build(
            bounds,
            self.triangles.iter().map(|t| Rect::points(&t.points)),
            &mut work,
        )?;
        let cover_index = Index::build(bounds, covers.iter().map(|c| Some(c.bounds)), &mut work)?;
        let mut output = Vec::new();
        let mut used = HashSet::new();
        for (i, &(first, layer, a)) in candidates.iter().enumerate() {
            work = work.checked_sub(candidates.len() - i - 1)?;
            for &(second, same_layer, b) in &candidates[i + 1..] {
                if layer != same_layer {
                    continue;
                }
                let Some((cell, eps)) = corner_square(a, b) else {
                    continue;
                };
                let extent = Rect::points(&cell)?;
                let nearby = triangle_index.near(extent, &mut work)?;
                work = work.checked_sub(4 * nearby.len())?;
                let mut pair = nearby.into_iter().filter_map(|j| {
                    let t = &self.triangles[j];
                    (t.layer == layer).then_some(())?;
                    Some((t, mask(&cell, &t.points, eps)?))
                });
                let Some(((p, x), (q, y))) = pair.next().zip(pair.next()) else {
                    continue;
                };
                if pair.next().is_some() || !complementary(x, y) {
                    continue;
                }
                let f = Frame::new(cell)?;
                let area = f.range(cell);
                let hits = cover_index.near(extent, &mut work)?;
                work = work.checked_sub(hits.len())?;
                if hits.into_iter().any(|j| {
                    let c = covers[j];
                    c.order > p.order.min(q.order)
                        && c.order != p.order
                        && c.order != q.order
                        && f.range(corners(c.bounds))
                            .overlap(area, if c.eraser { -eps } else { eps })
                }) {
                    continue;
                }
                let [p, q] = if p.order < q.order { [p, q] } else { [q, p] };
                if output.len() >= limit || !used.insert(p.order) || !used.insert(q.order) {
                    return None;
                }
                let source = |t: &Triangle| format!("pdf:p{page}:path:{}:subpath:1", t.order / 2);
                output.push(Receipt {
                    paint_source_id: format!("{}:batt-mitre", source(p)),
                    layer: layer.to_owned(),
                    outline: cell,
                    pen_width: 0.,
                    face_source_ids: Default::default(),
                    facing_source_ids: Default::default(),
                    mitres: vec![],
                    batt_corner: None,
                    batt_mitre: Some(BattMitre {
                        batt_source_ids: [first.id.clone(), second.id.clone()],
                        triangles: [p, q].map(|t| PaintedTriangle {
                            source_id: source(t),
                            points: t.points,
                        }),
                    }),
                });
            }
        }
        Some(output)
    }

    pub(super) fn observe(&mut self, order: u64, subs: &[Subpath], g: &Graphics, layer: &str) {
        if self.exhausted {
            return;
        }
        let [sub] = subs else { return };
        if sub.curves != 0 {
            return;
        }
        // The opaque fill operator implicitly closes a triangle.
        let points = match sub.ps.as_slice() {
            &[a, b, c] => [a, b, c],
            &[a, b, c, end] if a == end => [a, b, c],
            _ => return,
        };
        if !points.iter().all(|p| p.finite()) || !g.contains_footprint(&points) {
            return;
        }
        self.triangles.push(Triangle {
            order,
            layer: layer.to_owned(),
            points,
        });
        self.exhausted = self.triangles.len() > MAX_TRIANGLES;
    }

    pub(super) fn attach(
        &self,
        page: u32,
        covers: &[Cover],
        cover_index: &Index,
        receipts: &mut [Receipt],
        work: usize,
    ) {
        if self.exhausted || self.triangles.len() < 2 || receipts.len() < 2 {
            return;
        }
        if let Some(proofs) = self.measure(page, covers, cover_index, receipts, work) {
            let mut counts = vec![0; receipts.len()];
            for (owner, _) in &proofs {
                counts[*owner] += 1;
                if counts[*owner] > 2 {
                    return;
                }
            }
            for (owner, proof) in proofs {
                receipts[owner].mitres.push(proof);
            }
        }
    }

    fn measure(
        &self,
        page: u32,
        covers: &[Cover],
        cover_index: &Index,
        receipts: &[Receipt],
        mut work: usize,
    ) -> Option<Vec<(usize, Mitre)>> {
        let mut proofs = Vec::new();
        let mut used = HashSet::new();
        for (i, owner) in receipts.iter().enumerate() {
            work = work.checked_sub(receipts.len() - i - 1)?;
            for mate in &receipts[i + 1..] {
                let Some((outline, eps)) = square(owner, mate) else {
                    continue;
                };
                work = work.checked_sub(4 * self.triangles.len())?;
                let mut entries = self.triangles.iter().filter_map(|t| {
                    (t.layer == owner.layer).then_some(())?;
                    Some((t, mask(&outline, &t.points, eps)?))
                });
                let Some(((a, x), (b, y))) = entries.next().zip(entries.next()) else {
                    continue;
                };
                if entries.next().is_some() || !complementary(x, y) || a.order == b.order {
                    continue;
                }
                let frame = Frame::new(outline)?;
                let bounds = Rect::points(&outline)?;
                let hits = cover_index.near(bounds, &mut work)?;
                work = work.checked_sub(hits.len())?;
                let area = frame.range(outline);
                if hits.into_iter().any(|k| {
                    let cover = covers[k];
                    cover.order > a.order.min(b.order)
                        && cover.order != a.order
                        && cover.order != b.order
                        && frame
                            .range(corners(cover.bounds))
                            .overlap(area, if cover.eraser { -eps } else { eps })
                }) {
                    continue;
                }
                if !used.insert(a.order) || !used.insert(b.order) {
                    return None;
                }
                proofs.push((
                    i,
                    Mitre {
                        touching_paint_source_id: mate.paint_source_id.clone(),
                        triangles: [a, b].map(|t| PaintedTriangle {
                            source_id: format!("pdf:p{page}:path:{}:subpath:1", t.order / 2),
                            points: t.points,
                        }),
                    },
                ));
            }
        }
        Some(proofs)
    }
}

/// The abutting end planes of two perpendicular cores determine the only
/// possible missing mitre cell. The cell still needs both source fills.
fn square(a: &Receipt, b: &Receipt) -> Option<([Point; 4], f64)> {
    if a.layer != b.layer {
        return None;
    }
    corner_square(a.body()?, b.body()?)
}

pub(super) fn corner_square(
    ([a0, a1], wa): ([Point; 2], f64),
    ([b0, b1], wb): ([Point; 2], f64),
) -> Option<([Point; 4], f64)> {
    let u = (a1 - a0).unit();
    let v = (b1 - b0).unit();
    let eps = wa.min(wb) * 1e-5;
    // Use the wall pairing's profile tolerance for stock width. Cell
    // vertices and both end planes still have to match at roundoff.
    if u.dot(v).abs() > 1e-7 || (wa - wb).abs() > wa.min(wb) * 0.001 {
        return None;
    }
    let at = (b0 - a0).cross(v) / u.cross(v);
    let center = a0 + u * at;
    let reaches = |start: Point, end: Point, axis: Point, half: f64| {
        let p = (start - center).dot(axis);
        let q = (end - center).dot(axis);
        p * q > 0. && (p.abs().min(q.abs()) - half).abs() <= eps
    };
    if !reaches(a0, a1, u, wb * 0.5) || !reaches(b0, b1, v, wa * 0.5) {
        return None;
    }
    let up = u * (wb * 0.5);
    let across = v * (wa * 0.5);
    Some((
        [
            center - up - across,
            center + up - across,
            center + up + across,
            center - up + across,
        ],
        eps,
    ))
}

pub(super) fn mask(outline: &[Point; 4], points: &[Point; 3], eps: f64) -> Option<u8> {
    let value = points.iter().try_fold(0u8, |mask, p| {
        let index = outline.iter().position(|q| p.distance(*q) <= eps)?;
        Some(mask | (1 << index))
    })?;
    (value.count_ones() == 3).then_some(value)
}

pub(super) fn complementary(x: u8, y: u8) -> bool {
    matches!(x & y, 0b0101 | 0b1010) && x | y == 0b1111
}

pub(crate) fn outline(owner: &Receipt, mate: &Receipt, proof: &Mitre) -> Option<[Point; 4]> {
    let (outline, eps) = square(owner, mate)?;
    let [a, b] = &proof.triangles;
    complementary(
        mask(&outline, &a.points, eps)?,
        mask(&outline, &b.points, eps)?,
    )
    .then_some(outline)
}

pub(crate) fn batt_outline(
    receipt: &Receipt,
    a: &MaterialTile,
    b: &MaterialTile,
) -> Option<[Point; 4]> {
    let proof = receipt.batt_mitre.as_ref()?;
    if a.id != proof.batt_source_ids[0]
        || b.id != proof.batt_source_ids[1]
        || a.id == b.id
        || a.layer.as_deref()? != receipt.layer
        || b.layer.as_deref()? != receipt.layer
        || !crate::layers::is_named_exterior_wall(&receipt.layer)
    {
        return None;
    }
    let (cell, eps) = corner_square(batt_corner::batt_body(a)?, batt_corner::batt_body(b)?)?;
    let [first, second] = &proof.triangles;
    (complementary(
        mask(&cell, &first.points, eps)?,
        mask(&cell, &second.points, eps)?,
    ) && cell
        .iter()
        .zip(receipt.outline)
        .all(|(x, y)| x.distance(y) <= eps))
    .then_some(cell)
}

pub(super) fn validate_batt(page: u32, receipt: &Receipt, tiles: &[MaterialTile]) -> bool {
    let Some(proof) = receipt.batt_mitre.as_ref() else {
        return false;
    };
    let [first, second] = &proof.triangles;
    let mut id = first.source_id.clone();
    id.push_str(":batt-mitre");
    if receipt.batt_corner.is_some()
        || !receipt.mitres.is_empty()
        || receipt.pen_width != 0.
        || receipt.paint_source_id != id
        || !receipt
            .face_source_ids
            .iter()
            .chain(&receipt.facing_source_ids)
            .all(String::is_empty)
        || !source_order(page, &first.source_id)
            .zip(source_order(page, &second.source_id))
            .is_some_and(|(a, b)| a < b)
    {
        return false;
    }
    let a = tiles.iter().find(|t| t.id == proof.batt_source_ids[0]);
    let b = tiles.iter().find(|t| t.id == proof.batt_source_ids[1]);
    a.zip(b)
        .is_some_and(|(a, b)| batt_outline(receipt, a, b).is_some())
}

pub(super) fn validate(page: u32, receipts: &[Receipt]) -> Result<(), String> {
    let mut used = HashSet::new();
    let mut pairs = HashSet::new();
    let walls = receipts
        .iter()
        .map(|r| &r.paint_source_id)
        .collect::<HashSet<_>>();
    for (i, owner) in receipts.iter().enumerate() {
        let linked_triangles = owner
            .batt_corner
            .as_ref()
            .map(|proof| &proof.triangles)
            .or_else(|| owner.batt_mitre.as_ref().map(|proof| &proof.triangles));
        if linked_triangles.is_some_and(|triangles| {
            triangles
                .iter()
                .any(|t| walls.contains(&t.source_id) || !used.insert(&t.source_id))
        }) {
            return Err("reused native exterior junction paint".into());
        }
        if owner.mitres.len() > 2 {
            return Err("exterior white stock has too many mitres".into());
        }
        for proof in &owner.mitres {
            let Some(mate) = receipts[i + 1..]
                .iter()
                .find(|r| r.paint_source_id == proof.touching_paint_source_id)
            else {
                return Err("invalid exterior white stock mitre mate".into());
            };
            if outline(owner, mate, proof).is_none()
                || !pairs.insert((&owner.paint_source_id, &mate.paint_source_id))
                || !proof.triangles.iter().all(|t| {
                    source_order(page, &t.source_id).is_some()
                        && !walls.contains(&t.source_id)
                        && used.insert(&t.source_id)
                })
            {
                return Err("invalid exterior white stock mitre proof".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_two_complementary_triangles_cover_the_mitre() {
        let p = Point::new;
        let outline = [p(0., 0.), p(4., 0.), p(4., 4.), p(0., 4.)];
        let t = |points| mask(&outline, &points, 1e-7).unwrap();
        let a = t([outline[0], outline[1], outline[2]]);
        assert!(complementary(a, t([outline[0], outline[2], outline[3]])));
        assert!(!complementary(a, t([outline[0], outline[1], outline[3]])));
        assert!(mask(&outline, &[outline[0], outline[2], p(0., 3.9)], 1e-7).is_none());
    }
}
