//! Additional window returns with interval-level pen receipts. Existing
//! placements (including swing pairs) always have precedence over these.
use super::super::masked_junction_stock::Obstacle;
use super::*;
use crate::model::Opening;

pub(super) type Lookup<'a> = dyn Fn(&str, Point, Point) -> Option<f64> + 'a;

// Identify only padded leaf guards, never threshold or material obstacles.
// aperture_guard emits the threshold first, then its individual leaf guards.
pub(super) fn swing_guards(page: &PageScan, count: usize) -> HashMap<usize, &Opening> {
    let mut offset = 0;
    let mut swings = vec![];
    for o in page.opening_evidence() {
        if o.evidence == OpeningEvidence::CappedLayeredSwing && o.swing_observations.len() == 1 {
            swings.push((offset + 1, o));
        }
        offset += 1 + o.swing_observations.len();
    }
    let Some(first) = count.checked_sub(offset) else {
        return HashMap::new();
    };
    swings.into_iter().map(|(k, o)| (first + k, o)).collect()
}

// A tilted leaf can end entirely inside the jamb while the padding of
// its rectangular guard barely projects beyond the same measured cap.
// Keep the exact shared plane only if there is a native transverse
// closing pen in both receipts. No tolerance applies to the actual leaf.
pub(super) fn clear_at_cap(
    w: &Wall,
    proof: &[String],
    door: &Opening,
    outline: [Point; 4],
    index: &HashMap<&str, &Primitive>,
) -> bool {
    let [leaf] = &door.swing_observations[..] else {
        return false;
    };
    let t = w.thickness;
    let axis = (w.end - w.start).unit();
    let eps = t * 1e-7;
    if outline
        != corners(
            leaf.hinge,
            leaf.closed_tip,
            (leaf.leaf_tolerance * 2.).max(1e-5),
        )
        || t <= 0.
        || (door.end - door.start).unit().dot(axis).abs() < 1. - 1e-10
    {
        return false;
    }
    [(w.start, axis), (w.end, axis * -1.)]
        .into_iter()
        .any(|(tip, inward)| {
            let station = |p: Point| (p - tip).dot(inward);
            let at_cap = tip.distance(door.start).min(tip.distance(door.end)) <= eps;
            at_cap
                && station(leaf.hinge) < -t
                && (-0.005 * t..=0.).contains(&station(leaf.closed_tip))
                && outline.iter().all(|&p| station(p) <= 0.005 * t)
                && proof
                    .iter()
                    .filter(|id| door.source_ids.contains(id))
                    .any(|id| {
                        let Some(q) = index.get(id.as_str()) else {
                            return false;
                        };
                        let Shape::Line { start, end } = q.shape else {
                            return false;
                        };
                        q.stroke_width
                            .is_some_and(|pen| (0.065..0.2).contains(&(pen / t)))
                            && q.layer
                                .as_deref()
                                .and_then(role)
                                .is_some_and(|(_, stud)| !stud)
                            && ((start + end) * 0.5).distance(tip) <= eps
                            && (start.distance(end) - t).abs() <= eps
                            && station(start).abs().max(station(end).abs()) <= eps
                    })
        })
}

impl Run<'_> {
    // A cap can finish inside the face stroke. Only accept a shortfall
    // smaller than a quarter pen on one side, with all four longitudinal
    // pens explicitly terminating at that station and an exact stud cap.
    pub(super) fn inset_cap<'a>(
        &self,
        rails: &[Rail<'a>],
        wall: [Rail<'a>; 2],
        stud: [Rail<'a>; 2],
        left: bool,
    ) -> Option<[Rail<'a>; 2]> {
        let x = if left { self.l } else { self.r };
        let e = 1e-6 * self.t;
        if !wall
            .iter()
            .chain(&stud)
            .all(|q| q.visible(self.t) && (q.end(left).x - x).abs() <= e)
        {
            return None;
        }
        let mut caps = rails.iter().copied().filter(|q| {
            if q.group != wall[0].group
                || q.stud
                || q.vertical == self.vertical
                || !q.visible(self.t)
                || (q.a.y - x).abs().max((q.b.y - x).abs()) > e
            {
                return false;
            }
            let a = q.a.x - wall[0].at(x);
            let b = wall[1].at(x) - q.b.x;
            a.min(b).abs() <= e
                && a.max(b) > 0.018 * self.t
                && a.max(b) < q.pen.unwrap_or(0.) * 0.25
                && q.a.x < stud[0].at(x)
                && q.b.x > stud[1].at(x)
        });
        let w = caps.next()?;
        let mut cross = rails.iter().copied().filter(|q| {
            q.group == wall[0].group
                && q.stud
                && q.vertical != self.vertical
                && q.visible(self.t)
                && (q.a.y - x).abs().max((q.b.y - x).abs()) <= e
                && (q.a.x - stud[0].at(x))
                    .abs()
                    .max((q.b.x - stud[1].at(x)).abs())
                    <= e
        });
        let s = cross.next()?;
        (caps.next().is_none() && cross.next().is_none()).then_some([w, s])
    }

    // Non-portal symbols arrive without a source in the generic guard.
    // Resolve exactly one filled path whose *entire* bounding box agrees.
    fn matching_symbol<'a>(
        &self,
        page: &'a PageScan,
        bounds: (Point, Point),
    ) -> Option<&'a Primitive> {
        let mut paths = page.primitives.iter().filter(|p| {
            let Shape::Polyline {
                points,
                filled: true,
                closed: true,
            } = &p.shape
            else {
                return false;
            };
            if !matches!(points.len(), 3..=8)
                || p.layer_category_override.is_some()
                || !p.id.starts_with("pdf:")
                || p.id.contains(":clip:")
                || matches!(
                    p.layer_kind(),
                    crate::model::LayerKind::Door | crate::model::LayerKind::Window
                )
            {
                return false;
            }
            let mut a = points[0];
            let mut b = points[0];
            for v in points {
                a.x = a.x.min(v.x);
                a.y = a.y.min(v.y);
                b.x = b.x.max(v.x);
                b.y = b.y.max(v.y);
            }
            bounds == (a, b)
        });
        let hit = paths.next()?;
        paths.next().is_none().then_some(hit)
    }

    // A tiny reference point can touch the edge of the outer finish.
    // Keep both stud lines, but reduce the symmetric thickness to avoid
    // all of the mark. Never let this rule suppress an opening or image.
    fn crop_edge(&self, w: &mut Wall, shape: &Primitive, bounds: (Point, Point)) -> bool {
        let t = w.thickness;
        if !shape
            .layer_name()
            .split(|c: char| !c.is_alphanumeric())
            .any(|s| s.eq_ignore_ascii_case("xref"))
            || bounds.0.distance(bounds.1) > 0.025 * t
        {
            return false;
        }
        let [a, b] = [bounds.0, bounds.1].map(|v| orient(v, self.vertical));
        let y = orient(w.start, self.vertical).y;
        let gap = (a.y - y).max(y - b.y);
        if gap < 0.49 * t || gap >= 0.5 * t {
            return false;
        }
        w.thickness = gap * 2.;
        !obstructs(w, bounds, false)
    }
    // The two stud pens sometimes finish together just inside the
    // casing, beyond a complete transverse stud cap. The cap and casing
    // still set the outer limit. No part of the overrun is material.
    pub(super) fn in_casing(
        &self,
        j: Jamb<'_>,
        cap: Rail<'_>,
        stud: [Rail<'_>; 2],
        left: bool,
    ) -> bool {
        let e = 1e-6 * self.t;
        let [a, b] = stud.map(|q| q.end(left).x);
        let depth = if left { j.x - a } else { a - j.x };
        self.ends.iter().flatten().count() == 1
            && j.both_casings_visible
            && cap.visible(self.t)
            && (a - b).abs() <= e
            && depth > 0.
            && depth <= 0.20 * self.t
            && depth <= j.depth * 0.5
            && (cap.a.y - j.x).abs().max((cap.b.y - j.x).abs()) <= e
    }

    // Some corners are cut at the stud intersection instead of mitred.
    // In this case the wall and the stud both terminate at the other
    // stud. Trim the available run to the transverse wall face.
    pub(super) fn interleaved<'a>(
        &self,
        rails: &[Rail<'a>],
        wall: [Rail<'a>; 2],
        stud: [Rail<'a>; 2],
        left: bool,
    ) -> Option<[Rail<'a>; 2]> {
        let x = if left { self.l } else { self.r };
        let e = 1e-6 * self.t;
        for k in 0..2 {
            let inner = stud[k].end(left);
            let outer = wall[k].end(left);
            let inset = (inner.y - outer.y).abs();
            if (inner.x - x).abs() > e
                || (outer.x - x).abs() > e
                || (stud[1 - k].end(left).x - x).abs() < 0.5 * self.t
                || (wall[1 - k].end(left).x - x).abs() < 0.5 * self.t
            {
                continue;
            }
            let find = |is_stud: bool| {
                let mut legs = rails.iter().copied().filter(|q| {
                    if q.group != wall[k].group
                        || q.stud != is_stud
                        || q.vertical == self.vertical
                        || q.b.x - q.a.x < self.t
                        || (q.a.y - q.b.y).abs() > e
                    {
                        return false;
                    }
                    let point = orient(q.end(k == 1), true);
                    let station = if is_stud {
                        x
                    } else if left {
                        x + inset
                    } else {
                        x - inset
                    };
                    point.distance(Point::new(station, inner.y)) <= e
                });
                let one = legs.next()?;
                legs.next().is_none().then_some(one)
            };
            if let (Some(w), Some(s)) = (find(false), find(true)) {
                return Some([w, s]);
            }
        }
        None
    }
    // A slightly skew threshold projects a corner beyond its cap. Trim
    // stock at the outermost corner and still test every guard afterwards.
    pub(super) fn clear_thresholds(&self, w: &mut Wall, obstacles: &[Obstacle<'_>]) {
        let [mut a, mut b] = [w.start, w.end].map(|p| orient(p, self.vertical));
        let t = w.thickness;
        let max = t * 0.0125;
        for o in obstacles {
            if o.host.is_some() {
                continue;
            }
            let p = o.outline.map(|p| orient(p, self.vertical));
            let axis = (p[1] - p[0]).unit();
            if axis.y.abs() > 0.01 || (p[0].distance(p[3]) - t).abs() > 0.15 * t {
                continue;
            }
            let base = (p[0] + p[3]) * 0.5;
            let tip = (p[1] + p[2]) * 0.5;
            let low = p.iter().map(|z| z.x).fold(f64::INFINITY, f64::min);
            let high = p.iter().map(|z| z.x).fold(f64::NEG_INFINITY, f64::max);
            let on_face = |end: Point| {
                [base, tip]
                    .iter()
                    .any(|q| (q.x - end.x).abs() <= max && (q.y - end.y).abs() <= 0.51 * t)
            };
            if on_face(a) && high <= self.l + max {
                a.x = a.x.max(high);
            } else if on_face(b) && low >= self.r - max {
                b.x = b.x.min(low);
            }
        }
        w.start = orient(a, self.vertical);
        w.end = orient(b, self.vertical);
    }
    pub(super) fn verify_local<'a>(
        &self,
        wall: &mut [Rail<'a>; 2],
        stud: &mut [Rail<'a>; 2],
        width: &Lookup<'_>,
    ) -> Option<()> {
        let left = wall
            .iter()
            .chain(stud.iter())
            .fold(self.l, |x, q| x.max(q.a.x));
        let right = wall
            .iter()
            .chain(stud.iter())
            .fold(self.r, |x, q| x.min(q.b.x));
        if right <= left || left - self.l > self.t * 0.018 || self.r - right > self.t * 0.018 {
            return None;
        }
        for q in stud.iter_mut().chain(wall.iter_mut()) {
            if q.pen.is_some() {
                continue;
            }
            let point = |x| orient(Point::new(x, q.at(x)), self.vertical);
            q.pen = width(q.id, point(left), point(right));
        }
        // Two independent continuous interior pens must be verified for
        // every added interval. A nearby corner alone cannot replace them.
        if !stud.iter().all(|q| q.visible(self.t)) {
            return None;
        }
        Some(())
    }

    fn dimension_tick<'a>(
        &self,
        page: &'a PageScan,
        tip: &Primitive,
        bounds: (Point, Point),
    ) -> Option<&'a Primitive> {
        let t = self.t;
        let [a, b] = [bounds.0, bounds.1].map(|q| orient(q, self.vertical));
        let mid = (a + b) * 0.5;
        let side = (mid.y - self.y).signum();
        if !tip
            .layer_name()
            .split(|c: char| !c.is_alphanumeric())
            .any(|s| s.eq_ignore_ascii_case("dimensions"))
            || a.distance(b) > 0.025 * t
            || ((b.x - a.x) - (b.y - a.y)).abs() > 1e-6 * t
            || !(0.32..0.43).contains(&((mid.y - self.y).abs() / t))
            || mid.x <= self.l + t
            || mid.x >= self.r - t
        {
            return None;
        }
        // A tiny square datum must be centred on the verified stud pen.
        // Match the transverse dimension baseline by its equal offsets.
        let mut lines = page.primitives.iter().filter(|p| {
            let Shape::Line { start, end } = p.shape else {
                return false;
            };
            if p.layer != tip.layer
                || p.layer_category_override.is_some()
                || !p.id.starts_with("pdf:")
                || p.id.contains(":clip:")
            {
                return false;
            }
            let [u, v] = [start, end].map(|z| orient(z, self.vertical));
            let dx = (u.x - mid.x).abs();
            let dy = ((u.y - mid.y) * side).min((v.y - mid.y) * side);
            u.x == v.x
                && (0.65..1.).contains(&(dx / t))
                && (dx + dy).abs() < 1e-6 * t
                && ((u.y - mid.y) * side).max((v.y - mid.y) * side) > 4. * t
                && u.x > self.l
                && u.x < self.r
        });
        let line = lines.next()?;
        lines.next().is_none().then_some(line)
    }

    fn restore(
        &self,
        page: &PageScan,
        host: &Wall,
        rails: &[Rail<'_>],
        protected: &[Guard<'_>],
        obstacles: &[Obstacle<'_>],
        width: &Lookup<'_>,
    ) -> Option<Row> {
        let (mut w, mut proof) = self.measure(host, rails, false, Some(width))?;
        self.stop_at_ink(&mut w, protected);
        self.clear_thresholds(&mut w, obstacles);
        let mut hits = protected.iter().filter(|q| obstructs(&w, q.0, false));
        if let Some(&(bounds, arrow)) = hits.next() {
            if hits.next().is_some() {
                return None;
            }
            let tip = arrow.or_else(|| self.matching_symbol(page, bounds))?;
            if !self.crop_edge(&mut w, tip, bounds) {
                let shaft = leaders::local_shaft(page, tip, self).or_else(|| {
                    let p = orient((bounds.0 + bounds.1) * 0.5, self.vertical);
                    if !rails.iter().any(|r| {
                        r.stud
                            && r.vertical == self.vertical
                            && w.source_ids.iter().any(|s| s == r.id)
                            && (r.at(p.x) - p.y).abs() < 1e-6 * self.t
                    }) {
                        return None;
                    }
                    self.dimension_tick(page, tip, bounds)
                })?;
                proof.push(shaft.id.clone());
            }
            proof.push(tip.id.clone());
            proof.sort_unstable();
            proof.dedup();
        }
        Some((w, proof))
    }
}

pub(super) fn extend(
    page: &PageScan,
    runs: &[(&Wall, Run<'_>)],
    rails: &[Rail<'_>],
    protected: &[Guard<'_>],
    obstacles: &[Obstacle<'_>],
    accepted: &mut Vec<Row>,
    width: &Lookup<'_>,
) {
    let mut work = LIMIT;
    let mut candidates = vec![];
    for &(host, run) in runs {
        let Some(left) = work.checked_sub(
            rails.len() * 12
                + protected.len() * 2
                + page.primitives.len()
                + obstacles.len()
                + accepted.len(),
        ) else {
            return;
        };
        work = left;
        let Some((w, proof)) = run.restore(page, host, rails, protected, obstacles, width) else {
            continue;
        };
        let outline = corners(w.start, w.end, w.thickness);
        let hits = |other| overlaps(outline, other, 1e-8) || beside_ready_wall(&w, other);
        if obstacles.iter().any(|o| hits(o.outline))
            || accepted
                .iter()
                .any(|(v, _)| hits(corners(v.start, v.end, v.thickness)))
        {
            continue;
        }
        candidates.push((w, proof, outline));
    }
    if candidates.len().saturating_mul(candidates.len()) > work {
        return;
    }
    for (i, (w, proof, outline)) in candidates.iter().enumerate() {
        if candidates.iter().enumerate().any(|(j, (_, _, b))| {
            i != j && (overlaps(*outline, *b, 1e-8) || beside_ready_wall(w, *b))
        }) {
            continue;
        }
        let mut wall = w.clone();
        wall.id = format!("{PREFIX}{}:{}", page.page_number, accepted.len() + 1);
        accepted.push((wall, proof.clone()));
    }
}
