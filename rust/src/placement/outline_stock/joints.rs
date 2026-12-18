//! A three-way interruption in one facing can be a continuous partition
//! behind a T. Verify both back lines and each inside corner independently.
//! These links convey incidence only, never a new physical wall body.
use super::*;
use crate::placement::masked_junction_stock::crosses;

type Tie<'a> = (Point, Vec<(Point, &'a str)>, Vec<&'a str>);

#[derive(Clone, Copy)]
struct Arm<'a> {
    wall: &'a Wall,
    proof: &'a WallDecision,
    tip: Point,
    out: Point,
}

impl Arm<'_> {
    fn lists(&self, id: &str) -> bool {
        self.wall.source_ids.iter().any(|s| s == id)
            || self.proof.support_source_ids.iter().any(|s| s == id)
    }
}

fn joint<'a>(
    stem: Arm<'a>,
    arms: &[Arm<'a>],
    ink: &[Line<'a>],
    basis: Basis,
    blocked: &[[Point; 4]],
) -> Option<Tie<'a>> {
    let u = stem.out;
    let v = Point::new(-u.y, u.x);
    let half = stem.wall.thickness * 0.5;
    let side = |dir: Point| {
        let mut hosts = arms.iter().filter(|a| {
            let at = stem.tip + u * (a.wall.thickness * 0.5) + dir * half;
            at.distance(a.tip) < 1e-8 && (a.out + dir).norm() < 1e-8
        });
        let first = *hosts.next()?;
        hosts.next().is_none().then_some(first)
    };
    let [left, right] = [side(v)?, side(v * (-1.))?];
    let width = left.wall.thickness;
    if !eq(width, right.wall.thickness) {
        return None;
    }
    let hub = stem.tip + u * (width * 0.5);
    let patch = corners(left.tip, right.tip, width);
    if blocked.iter().any(|&b| overlaps(b, patch, 1e-8)) {
        return None;
    }
    let mut stock = None;
    let mut core = None;
    let mut incoming = [None; 2];
    let mut returning = [None; 2];
    let mut interior = Vec::new();
    for line in ink {
        let ends = line
            .ends
            .map(|t| basis.world(xy(line.vertical, t, line.at)));
        if crosses(ends, patch, 1e-8) {
            interior.push((*line, ends));
            if interior.len() > 5 {
                return None;
            }
        }
        let [p, q] = ends.map(|t| t - stem.tip);
        let depth = p.dot(u);
        if left.lists(line.id)
            && right.lists(line.id)
            && eq(depth, q.dot(u))
            && p.dot(v).min(q.dot(v)) < -half
            && p.dot(v).max(q.dot(v)) > half
        {
            if eq(depth, width)
                && [left, right]
                    .iter()
                    .all(|a| a.wall.source_ids.iter().any(|s| s == line.id))
            {
                if stock.replace(*line).is_some() {
                    return None;
                }
            } else if depth > width * 0.55
                && depth < width
                && [left, right]
                    .iter()
                    .all(|a| a.proof.support_source_ids.iter().any(|s| s == line.id))
            {
                if core.replace(*line).is_some() {
                    return None;
                }
            }
        }
        for (i, (host, dir)) in [(left, v), (right, v * (-1.))].into_iter().enumerate() {
            let corner = stem.tip + dir * half;
            let next = if ends[0].distance(corner) < 1e-8 {
                ends[1]
            } else if ends[1].distance(corner) < 1e-8 {
                ends[0]
            } else {
                continue;
            };
            let delta = (next - corner).unit();
            if (delta + u).norm() < 1e-8 && stem.wall.source_ids.iter().any(|id| id == line.id) {
                incoming[i] = Some(*line)
            }
            if (delta - dir).norm() < 1e-8 && host.wall.source_ids.iter().any(|id| id == line.id) {
                returning[i] = Some(*line)
            }
        }
    }
    let (stock, core) = (stock?, core?);
    if core.pen.layer == stock.pen.layer || core.pen.width * 3. > stock.pen.width {
        return None;
    }
    let mut proof = vec![stock.id, core.id];
    // The inside outline has exactly five strokes in this rectangle:
    // one continuous back and two matching elbows. A transverse jamb
    // or an unpaired return prevents the junction.
    if interior.len() != 5 {
        return None;
    }
    for (host, dir) in [(left, v), (right, v * (-1.))] {
        let mut corner = None;
        for &(line, ends) in &interior {
            if line.id == core.id || line.pen != core.pen || !stem.lists(line.id) {
                continue;
            }
            let [a, b] = ends;
            let (inward, far) = if (a - stem.tip).dot(u) > 0. {
                (a, b)
            } else {
                (b, a)
            };
            let x = (inward - stem.tip).dot(dir);
            let depth = (inward - stem.tip).dot(u);
            if x <= 0.
                || x >= half
                || depth <= 0.
                || depth >= width * 0.45
                || (far - stem.tip).dot(u) >= 0.
                || ((inward - far).unit() - u).norm() > 1e-8
            {
                continue;
            }
            if corner.replace((line.id, inward)).is_some() {
                return None;
            }
        }
        let (id, inside) = corner?;
        let mut returns = interior.iter().filter(|(s, ends)| {
            if s.pen != core.pen || !host.lists(s.id) {
                return false;
            }
            let [a, b] = *ends;
            let (at, far) = if a.distance(inside) < 1e-8 {
                (a, b)
            } else {
                (b, a)
            };
            at.distance(inside) < 1e-8
                && ((far - at).unit() - dir).norm() < 1e-8
                && (far - stem.tip).dot(dir) > half
        });
        let other = returns.next()?.0.id;
        if returns.next().is_some() {
            return None;
        }
        proof.extend([id, other]);
    }
    for line in incoming.into_iter().chain(returning) {
        let line = line?;
        if line.pen != stock.pen {
            return None;
        }
        proof.push(line.id)
    }
    proof.sort_unstable();
    proof.dedup();
    Some((
        hub,
        [stem, left, right]
            .into_iter()
            .map(|a| (a.tip, a.wall.id.as_str()))
            .collect(),
        proof,
    ))
}

// The corner square must be bounded by two independent Ls on each pen.
// Every original rail must turn at the exact endpoint of its counterpart.
// A cap crossing this patch or a gap in even one of the four turns vetoes it.
fn elbow<'a>(
    a: Arm<'a>,
    b: Arm<'a>,
    ink: &[Line<'a>],
    basis: Basis,
    blocked: &[[Point; 4]],
) -> Option<Tie<'a>> {
    let u = a.out;
    let v = b.out;
    let ha = a.wall.thickness * 0.5;
    let hb = b.wall.thickness * 0.5;
    let center = a.tip + u * hb;
    let patch = corners(a.tip, center + u * hb, 2. * ha);
    if blocked.iter().any(|&body| overlaps(body, patch, 1e-8)) {
        return None;
    }
    let mut turns = [None; 8];
    for &s in ink {
        let mut ends = s.ends.map(|t| basis.world(xy(s.vertical, t, s.at)));
        let (arm, normal, half, along, base) = if ((ends[1] - ends[0]).unit().dot(u)).abs() > 0.99 {
            (a, v, ha, hb, 0)
        } else {
            (b, u, hb, ha, 4)
        };
        let d = arm.out;
        if (ends[1] - ends[0]).dot(d) < 0. {
            ends.swap(0, 1)
        }
        let [far, tip] = ends;
        let offset = (tip - center).dot(normal);
        let depth = (tip - center).dot(d);
        let face = arm.wall.source_ids.iter().any(|id| id == s.id);
        let inner = depth < 0.;
        if arm.lists(s.id)
            && (far - center).dot(d) < -along - 1e-8
            && depth.abs() <= along + 1e-8
            && offset.abs() <= half + 1e-8
            && (offset < 0.) == inner
        {
            if face {
                if !eq(offset.abs(), half) || !eq(depth.abs(), along) {
                    return None;
                }
            } else if !(0.3..1.).contains(&(offset.abs() / half))
                || !(0.3..1.).contains(&(depth.abs() / along))
            {
                return None;
            }
            let slot = base + usize::from(inner) * 2 + usize::from(!face);
            if turns[slot].replace((s, tip)).is_some() {
                return None;
            }
        } else if crosses(ends, patch, 1e-8) {
            return None;
        }
    }
    let heavy = turns[0]?.0.pen;
    let light = turns[1]?.0.pen;
    if heavy.layer == light.layer || heavy.width < light.width * 3. {
        return None;
    }
    let mut proof = vec![];
    for i in 0..4 {
        let (a, x) = turns[i]?;
        let (b, y) = turns[i + 4]?;
        if x.distance(y) > 1e-8 || a.pen != b.pen || a.pen != [heavy, light][i % 2] {
            return None;
        }
        proof.extend([a.id, b.id]);
    }
    proof.sort_unstable();
    proof.dedup();
    Some((
        center,
        vec![(a.tip, &a.wall.id), (b.tip, &b.wall.id)],
        proof,
    ))
}

pub(crate) fn contacts(page: &PageScan) -> Vec<Tie<'_>> {
    junctions(page, false)
}

pub(crate) fn elbows(page: &PageScan) -> Vec<Tie<'_>> {
    junctions(page, true)
}

fn junctions(page: &PageScan, corners_only: bool) -> Vec<Tie<'_>> {
    let mut arms = vec![];
    for (w, d) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if d.status != WallStatus::Ready
            || d.reason != WallReason::SourceBoundedOutlineStock
            || d.wall_id != w.id
            || !w.id.starts_with(PREFIX)
            || d.placement_extent.is_some()
            || w.curve.is_some()
        {
            continue;
        }
        for (tip, other) in [(w.start, w.end), (w.end, w.start)] {
            arms.push(Arm {
                wall: w,
                proof: d,
                tip,
                out: (tip - other).unit(),
            });
        }
    }
    if arms.len() < if corners_only { 4 } else { 6 } {
        return vec![];
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let Some(basis) = Basis::for_page(page) else {
        return vec![];
    };
    let Some(ink) = lines(page, basis) else {
        return vec![];
    };
    let mut blocked: Vec<_> = occupied(page, &ready)
        .into_iter()
        .map(|o| o.outline)
        .collect();
    // A frame can move the observed line from an open leaf to its actual
    // threshold. Keep both observations out of the junction patch.
    blocked.extend(
        page.frame_axis
            .iter()
            .map(|c| corners(c.opening.start, c.opening.end, c.depth.max(1e-5))),
    );
    if arms
        .len()
        .saturating_mul(ink.len() + blocked.len() + arms.len())
        > 2_000_000
    {
        return vec![];
    }
    if corners_only {
        let mut out = vec![];
        let mut work = 2_000_000usize;
        for (i, &a) in arms.iter().enumerate() {
            for &b in &arms[i + 1..] {
                if a.out.dot(b.out).abs() > 1e-8
                    || (a.tip + a.out * (b.wall.thickness * 0.5))
                        .distance(b.tip + b.out * (a.wall.thickness * 0.5))
                        > 1e-8
                {
                    continue;
                }
                let Some(remaining) = work.checked_sub(ink.len() + blocked.len()) else {
                    return vec![];
                };
                work = remaining;
                if let Some(link) = elbow(a, b, &ink, basis, &blocked) {
                    out.push(link)
                }
            }
        }
        return out;
    }
    arms.iter()
        .filter_map(|&stem| joint(stem, &arms, &ink, basis, &blocked))
        .collect()
}
