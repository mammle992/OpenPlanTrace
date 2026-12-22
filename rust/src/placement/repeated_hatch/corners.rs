//! A measured crosshatched return can own one shared square of material.
//! Work in units of wall thickness, with the inside vertex at (0,0) and
//! the outside vertex at (1,1). No extrapolation beyond the native faces.
use super::{
    BodyEvidence, PageScan, Point, Primitive, Shape, Wall, WallReason, WallStatus, native,
};
use crate::placement::{
    effective_wall, exterior_piers::overlaps, masked_junction_stock::occupied, stroked::CornerJoint,
};

const EPS: f64 = 1e-6;
const WORK: usize = 4_000_000;

#[cfg(test)]
mod tests;

struct Turn {
    origin: Point,
    u: Point,
    v: Point,
    width: f64,
}

impl Turn {
    fn new([a, b]: [&Wall; 2], [i, j]: [usize; 2]) -> Option<Self> {
        let width = a.thickness;
        if !(width > 1e-5 && (width - b.thickness).abs() < EPS * width) {
            return None;
        }
        let tip = |w: &Wall, k: usize| {
            let ends = [w.start, w.end];
            (ends[k], ends[k] - ends[1 - k])
        };
        let (p, up) = tip(a, i);
        let (q, vq) = tip(b, j);
        let (u, v) = (up.unit(), vq.unit());
        let origin = p - v * (width * 0.5);
        (up.norm().min(vq.norm()) >= 4. * width
            && u.dot(v).abs() <= EPS
            && origin.distance(q - u * (width * 0.5)) <= EPS * width)
            .then_some(Self {
                origin,
                u,
                v,
                width,
            })
    }

    fn polygon(&self) -> [Point; 4] {
        let o = self.origin;
        let (x, y) = (self.u * self.width, self.v * self.width);
        [o, o + x, o + x + y, o + y]
    }

    fn local(&self, p: Point) -> Point {
        let d = p - self.origin;
        Point::new(d.dot(self.u) / self.width, d.dot(self.v) / self.width)
    }

    fn proof(&self, primitives: &[Primitive], walls: [&Wall; 2]) -> Option<Vec<String>> {
        let mut faces = [[false; 2]; 2];
        let mut pens = [false; 2];
        let mut rising = Vec::new();
        let mut falling = Vec::new();
        let mut ids = Vec::new();
        let mut pen = None;
        for item in primitives {
            let stroke = item.stroke_width.unwrap_or(0.) / self.width;
            let pad = stroke * 0.5 + EPS;
            let Shape::Line { start, end } = item.shape else {
                if let Some(b) = crate::semantics::bounds(&item.shape) {
                    let pts = [
                        b.min,
                        b.max,
                        Point::new(b.min.x, b.max.y),
                        Point::new(b.max.x, b.min.y),
                    ];
                    if touches(&pts.map(|p| self.local(p)), pad) {
                        return None;
                    }
                }
                continue;
            };
            let [mut a, mut b] = [start, end].map(|p| self.local(p));
            if !touches(&[a, b], pad) {
                continue;
            }
            if !native(item) || ids.len() >= 20 || !(0. ..=0.25).contains(&stroke) {
                return None;
            }
            ids.push(item.id.clone());
            if (a.x - b.x).abs() <= EPS || (a.y - b.y).abs() <= EPS {
                // Both inner faces must terminate at the re-entrant vertex,
                // and both outer faces at the opposite vertex. A cap,
                // extra rail, or coincident second wall vetoes the join.
                let side = usize::from((a.x - b.x).abs() <= EPS);
                if side == 1 {
                    a = Point::new(a.y, a.x);
                    b = Point::new(b.y, b.x);
                }
                if a.x > b.x {
                    std::mem::swap(&mut a, &mut b);
                }
                let edge = usize::from(b.y > 0.5);
                let z = edge as f64;
                if faces[side][edge]
                    || a.x > -4. + EPS
                    || b.distance(Point::new(z, z)) > EPS
                    || !walls[side].source_ids.contains(&item.id)
                {
                    return None;
                }
                faces[side][edge] = true;
                pens[side] |= stroke > 0.;
                continue;
            }
            if a.x > b.x {
                std::mem::swap(&mut a, &mut b);
            }
            let d = b - a;
            if !(0.002..=0.15).contains(&stroke)
                || (stroke - *pen.get_or_insert(stroke)).abs() > EPS
                || (d.x - d.y.abs()).abs() > EPS
            {
                return None;
            }
            if d.y > 0. {
                // Each of these strokes crosses one seam, from an inner
                // face on one arm to the outside face of the other.
                if (a.x.max(a.y)).abs() > EPS
                    || (d.x - 1.).abs() > EPS
                    || a.x.min(a.y) >= -EPS
                    || b.x.min(b.y) <= EPS
                {
                    return None;
                }
                rising.push(a.x - a.y);
            } else {
                if (a.y - 1.).abs() > EPS || (b.x - 1.).abs() > EPS {
                    return None;
                }
                falling.push(a.x + a.y);
            }
        }
        if faces != [[true; 2]; 2] || !pens.into_iter().all(|p| p) {
            return None;
        }
        rising.sort_by(f64::total_cmp);
        falling.sort_by(f64::total_cmp);
        let [through, outer] = falling[..] else {
            return None;
        };
        // One counterstroke must cross BOTH seams. Its neighbour inside
        // the square gives an independent measurement of the hatch pitch.
        let pitch = outer - through;
        if !(EPS..1. - EPS).contains(&through)
            || !(1. + EPS..2. - EPS).contains(&outer)
            || !(0.55..=1.6).contains(&pitch)
            || through - pitch > 0.016
            || outer + pitch < 2. - 0.016
            || *rising.first()? >= -EPS
            || *rising.last()? <= EPS
            || !rising
                .windows(2)
                .all(|r| ((r[1] - r[0]) - pitch).abs() <= 0.016)
            || rising[0] - pitch > -1. + 0.016
            || rising.last()? + pitch < 1. - 0.016
        {
            return None;
        }
        ids.sort();
        (!ids.windows(2).any(|pair| pair[0] == pair[1])).then_some(ids)
    }
}

// Separating axes of the square and a line (or transformed bounding box).
fn touches(pts: &[Point], pad: f64) -> bool {
    let separated = |axis: Point| {
        let radius = (0.5 + pad) * (axis.x.abs() + axis.y.abs());
        let project = |p: &Point| (*p - Point::new(0.5, 0.5)).dot(axis);
        pts.iter().all(|p| project(p) > radius) || pts.iter().all(|p| project(p) < -radius)
    };
    if separated(Point::new(1., 0.)) || separated(Point::new(0., 1.)) {
        return false;
    }
    if pts.len() == 2 {
        let d = pts[1] - pts[0];
        return !separated(Point::new(-d.y, d.x));
    }
    !separated(pts[2] - pts[0]) && !separated(pts[3] - pts[0])
}

struct Candidate {
    pair: [usize; 2],
    joint: CornerJoint,
}

fn candidates(page: &PageScan, replay: bool) -> Vec<Candidate> {
    let mut budget = WORK;
    bounded(page, replay, &mut budget).unwrap_or_default()
}

fn bounded(page: &PageScan, replay: bool, budget: &mut usize) -> Result<Vec<Candidate>, String> {
    let Some(ds) = &page.placement_decisions else {
        return Ok(vec![]);
    };
    if ds.len() != page.walls.len() || ds.len() > 4096 || page.primitives.len() > 80_000 {
        return Ok(vec![]);
    }
    let selected: Vec<_> = page
        .walls
        .iter()
        .zip(ds)
        .enumerate()
        .filter_map(|(i, (w, d))| {
            (d.status == WallStatus::Ready
                && d.reason == WallReason::SourceBoundedWallSection
                && w.body == BodyEvidence::ParallelFaces
                && w.curve.is_none()
                && w.source_ids.len() <= 16
                && d.placement_extent.is_none()
                && (!replay || !d.support_wall_ids.is_empty()))
            .then_some(i)
        })
        .collect();
    if !(2..=128).contains(&selected.len()) {
        return Ok(vec![]);
    }
    let exhausted = "measured hatch corner evidence budget exceeded";
    *budget = budget
        .checked_sub(selected.len() * selected.len() * 4 + ds.len() + page.primitives.len())
        .ok_or(exhausted)?;
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let obstacles = occupied(page, &ready);
    let cost = page.primitives.iter().fold(obstacles.len() + 1, |n, p| {
        n.saturating_add(match &p.shape {
            Shape::Polyline { points, .. } => points.len() + 1,
            _ => 1,
        })
    });
    let mut proposals = vec![];
    for (k, &i) in selected.iter().enumerate() {
        for &j in &selected[k + 1..] {
            let pair = [i, j];
            let walls = pair.map(|index| &page.walls[index]);
            if replay
                && (!ds[i].support_wall_ids.contains(&walls[1].id)
                    || !ds[j].support_wall_ids.contains(&walls[0].id))
            {
                continue;
            }
            for ends in [[0, 0], [0, 1], [1, 0], [1, 1]] {
                let Some(turn) = Turn::new(walls, ends) else {
                    continue;
                };
                *budget = budget.checked_sub(cost).ok_or(exhausted)?;
                let polygon = turn.polygon();
                if obstacles.iter().any(|o| overlaps(o.outline, polygon, 1e-7)) {
                    continue;
                }
                let Some(source_ids) = turn.proof(&page.primitives, walls) else {
                    continue;
                };
                if replay
                    && !pair.iter().all(|&index| {
                        source_ids
                            .iter()
                            .all(|id| ds[index].support_source_ids.contains(id))
                    })
                {
                    continue;
                }
                proposals.push(Candidate {
                    pair,
                    joint: CornerJoint {
                        wall_ids: walls.map(|w| w.id.clone()),
                        source_ids,
                        polygon,
                        adds_material: true,
                        contact_points: None,
                        ends,
                    },
                });
                if proposals.len() > 128 {
                    return Err(exhausted.into());
                }
            }
        }
    }
    // Reject both competing proofs rather than choosing by discovery order.
    let unique: Vec<_> = proposals
        .iter()
        .enumerate()
        .map(|(i, c)| {
            !proposals
                .iter()
                .enumerate()
                .any(|(j, other)| i != j && overlaps(c.joint.polygon, other.joint.polygon, 1e-7))
        })
        .collect();
    Ok(proposals
        .into_iter()
        .zip(unique)
        .filter_map(|(c, keep)| keep.then_some(c))
        .collect())
}

// v82 records reciprocal witnesses in the replayed measured-section decisions.
// Earlier scans have no such evidence and must retain their original topology.
pub(in crate::placement) fn record(page: &mut PageScan) {
    let turns = candidates(page, false);
    let Some(ds) = &mut page.placement_decisions else {
        return;
    };
    for c in turns {
        for side in 0..2 {
            let d = &mut ds[c.pair[side]];
            d.support_wall_ids.push(c.joint.wall_ids[1 - side].clone());
            d.support_source_ids
                .extend(c.joint.source_ids.iter().cloned());
            d.support_source_ids.sort();
            d.support_source_ids.dedup();
        }
    }
}

pub(in crate::placement) fn project(page: &PageScan, out: &mut Vec<CornerJoint>) {
    // Physical export simply withholds uncertain material on exhaustion.
    let _ = project_with_budget(page, out, WORK);
}

pub(in crate::placement) fn project_with_budget(
    page: &PageScan,
    out: &mut Vec<CornerJoint>,
    budget: usize,
) -> Result<usize, String> {
    let mut remaining = budget.min(WORK);
    for c in bounded(page, true, &mut remaining)? {
        if !out
            .iter()
            .any(|other| overlaps(other.polygon, c.joint.polygon, 1e-7))
        {
            out.push(c.joint);
        }
    }
    Ok(remaining)
}
