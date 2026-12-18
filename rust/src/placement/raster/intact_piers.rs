//! Mixed scans can lose a measured turn when an opaque native shape
//! obscures part of a raster wall. Recover only the independent, intact
//! strips. The occluder is never a wall, a support edge or a gap fill.
use super::{
    BandIndex, corroborated_hatch, is_raster,
    isolated_course::{occupied, overlap, rect},
};
use crate::{
    input::raster::{PdfRoute, RasterBand},
    model::{PageScan, Point, Primitive, Shape, Wall},
    placement::{WallDecision, WallReason, WallStatus, painted_rectangle},
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[cfg(test)]
mod tests;

type Body = [Point; 4];
type Lines<'a> = BTreeMap<&'a str, [Point; 2]>;

// Axis-aligned measured source boxes only. Never infer an occluder from
// an image bounding box, an unpainted outline, a label or a symbol layer.
fn mask(p: &Primitive, q: Body) -> Option<Body> {
    if p.layer_category_override.is_some() || p.layer.is_some() {
        return None;
    }
    let a = q[1] - q[0];
    let b = q[3] - q[0];
    (a.x * a.y == 0. && b.x * b.y == 0. && a.dot(b) == 0. && (q[1] + b).distance(q[2]) <= 1e-7)
        .then_some(q)
}

fn pitch(b: &RasterBand) -> Option<f64> {
    let h = b.hatch.as_ref()?;
    (corroborated_hatch(b)
        && h.contrast >= 60.
        && h.pitch_cv <= 0.20
        && h.stationary_correlation <= -0.5
        && h.diagonal_support >= 0.65)
        .then_some(h.mean_pitch_pixels)
}

struct Piers<'a> {
    axis: Point,
    base: Point,
    extent: [f64; 2],
    width: f64,
    pitch: f64,
    common: &'a str,
    source_ids: BTreeSet<&'a str>,
    bodies: Vec<Body>,
}

impl<'a> Piers<'a> {
    fn measure(
        page: &'a PageScan,
        candidates: &[usize],
        bands: &BandIndex,
        lines: &Lines,
        pixel: f64,
    ) -> Option<Self> {
        let first = &page.walls[*candidates.first()?];
        let mut shared = first.source_ids.iter().filter(|id| {
            candidates
                .iter()
                .all(|&i| page.walls[i].source_ids.contains(id))
        });
        let common = shared.next()?.as_str();
        if shared.next().is_some() {
            return None;
        }
        let [a, b] = *lines.get(common)?;
        let axis = (b - a).unit();
        if a == b || axis.x * axis.y != 0. {
            return None;
        }
        let mut widths: Vec<_> = candidates
            .iter()
            .map(|&i| page.walls[i].thickness)
            .collect();
        widths.sort_by(f64::total_cmp);
        let width = widths[widths.len() / 2];
        let reference = pitch(bands.get(first)?)?;
        let normal = Point::new(-axis.y, axis.x);
        let base = a + normal * ((first.start - a).dot(normal).signum() * width * 0.5);
        let mut bodies = Vec::new();
        let mut ranges = Vec::new();
        let mut source_ids = BTreeSet::from([common]);
        for &i in candidates {
            let w = &page.walls[i];
            let band = bands.get(w)?;
            let opposite = w
                .source_ids
                .iter()
                .find(|id| id.as_str() != common)?
                .as_str();
            let [c, d] = *lines.get(opposite)?;
            let u = (w.start - base).dot(axis);
            let v = (w.end - base).dot(axis);
            let (lo, hi) = (u.min(v), u.max(v));
            let x = (c - base).dot(axis);
            let y = (d - base).dot(axis);
            if !source_ids.insert(opposite)
                || (pitch(band)? - reference).abs() > 0.12 * reference
                || (w.thickness - width).abs() > 0.20 * width
                || (w.start - base).dot(normal).abs() > 0.1 * width
                || (w.end - w.start).dot(normal).abs() > 1e-7
                || (c - d).dot(normal).abs() > 1e-7
                || ((c - a).dot(normal).abs() - w.thickness).abs() > 2. * pixel
                || (c - w.start).dot(normal) * (a - w.start).dot(normal) >= 0.
                || lo < -pixel
                || hi > a.distance(b) + pixel
                || lo < x.min(y) - pixel
                || hi > x.max(y) + pixel
                || hi - lo < 2. * pixel
            {
                return None;
            }
            let full = band.start == w.start && band.end == w.end;
            ranges.push((lo, hi, full));
            bodies.push(rect(w.start, w.end, w.thickness)?);
        }
        ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
        let extent = [ranges[0].0, ranges.last()?.1];
        if extent[1] - extent[0] < 12. * width {
            return None;
        }
        // A clipped terminal is allowed only if it abuts a full measured
        // band. It never counts towards the three independent spans.
        let mut full_runs = 0;
        for (i, &(lo, hi, full)) in ranges.iter().enumerate() {
            let prev = i.checked_sub(1).and_then(|k| ranges.get(k));
            let next = ranges.get(i + 1);
            let gap = prev.map(|p| lo - p.1);
            if gap.is_some_and(|d| !(-1e-7..=6. * width).contains(&d)) {
                return None;
            }
            if full && gap.is_none_or(|d| d > width) {
                full_runs += 1;
            }
            if !full
                && !prev.is_some_and(|p| p.2 && (lo - p.1).abs() < 1e-7)
                && !next.is_some_and(|p| p.2 && (p.0 - hi).abs() < 1e-7)
            {
                return None;
            }
        }
        (full_runs >= 3).then_some(Self {
            axis,
            base,
            extent,
            width,
            pitch: reference,
            common,
            source_ids,
            bodies,
        })
    }

    /// The perpendicular band must terminate at the far end of the mask.
    /// Its outside face continues behind the mask and overlaps the pier
    /// centre. A separate visible end stroke resumes the shared pier face.
    fn context(
        &self,
        mask: Body,
        turn: &Wall,
        band: &RasterBand,
        lines: &Lines<'a>,
        pixel: f64,
    ) -> Option<&'a str> {
        if (pitch(band)? - self.pitch).abs() > self.pitch * 0.12
            || (turn.thickness - self.width).abs() > self.width * 0.25 + pixel
            || turn.start != band.start
            || turn.end != band.end
            || turn.start.distance(turn.end) < 3. * turn.thickness
            || (turn.end - turn.start).unit().dot(self.axis).abs() > 1e-7
            || turn
                .source_ids
                .iter()
                .any(|s| self.source_ids.contains(s.as_str()))
        {
            return None;
        }
        let along = |p: Point| (p - self.base).dot(self.axis);
        let cross = |p: Point| (p - self.base).cross(self.axis);
        let [lo, hi] = limits(mask.map(along));
        let [left, right] = limits(mask.map(cross));
        let width = right - left;
        if (width - self.width).abs() > self.width * 0.25 + pixel
            || left > -self.width * 0.5
            || right < self.width * 0.5
            || !(1.5 * width..=5. * width).contains(&(hi - lo))
        {
            return None;
        }
        let (far, sign) = if lo > self.extent[1] && lo - self.extent[1] <= 4. * self.width {
            (hi, 1.)
        } else if hi < self.extent[0] && self.extent[0] - hi <= 4. * self.width {
            (lo, -1.)
        } else {
            return None;
        };
        let dist = (along(turn.start) - far) * sign;
        let [a, b] = limits([cross(turn.start), cross(turn.end)]);
        if !(0.0..=0.5 * turn.thickness).contains(&dist)
            || !((0.0..=3. * pixel).contains(&(a - right))
                || (0.0..=3. * pixel).contains(&(left - b)))
        {
            return None;
        }
        let mut outer = None;
        for id in &turn.source_ids {
            let [a, b] = *lines.get(id.as_str())?;
            let [u, v] = limits([cross(a), cross(b)]);
            if (along(a) - along(b)).abs() < 1e-7
                && u <= 0.
                && v >= 0.
                && ((along(a) - along(turn.start)) * sign - 0.5 * turn.thickness).abs() <= pixel
            {
                outer = Some(along(a));
            }
        }
        let outside = outer?;
        let common = cross(lines.get(self.common)?[0]);
        let mut end = lines.iter().filter(|(_, s)| {
            let [a, b] = **s;
            let [near, away] = limits([(along(a) - far) * sign, (along(b) - far) * sign]);
            (cross(a) - cross(b)).abs() <= 1e-7
                && (cross(a) - common).abs() <= 1.5 * pixel
                && (0.0..=3. * pixel).contains(&near)
                && away >= (outside - far) * sign
                && away < 2. * turn.thickness
        });
        let id = *end.next()?.0;
        end.next().is_none().then_some(id)
    }
}

fn limits<const N: usize>(v: [f64; N]) -> [f64; 2] {
    [
        v.into_iter().fold(f64::INFINITY, f64::min),
        v.into_iter().fold(f64::NEG_INFINITY, f64::max),
    ]
}

pub(crate) fn select(page: &PageScan, decisions: &mut [WallDecision]) {
    let Some(input) = page.pdf_input.as_ref().filter(|r| {
        r.route == PdfRoute::Mixed
            && r.allows_raster_recovery()
            && r.render_width > 0
            && r.render_height > 0
    }) else {
        return;
    };
    let Some(paint) = &page.placement_paint_ids else {
        return;
    };
    if paint.is_empty() || page.walls.len() > 2048 || decisions.len() != page.walls.len() {
        return;
    }
    let painted: HashSet<_> = paint.iter().collect();
    let mut masks = Vec::new();
    let mut excluded = Vec::new();
    for p in page.primitives.iter().filter(|p| painted.contains(&p.id)) {
        if let Some(q) = painted_rectangle(&p.shape) {
            if let Some(body) = mask(p, q) {
                masks.push((p.id.as_str(), body));
            } else {
                excluded.push(q);
            }
        }
    }
    if masks.is_empty() {
        return;
    }
    let pixel =
        (page.width / input.render_width as f64).max(page.height / input.render_height as f64);
    let native: HashSet<_> = input.raster_source_ids.iter().collect();
    let lines: Lines = page
        .primitives
        .iter()
        .filter_map(|p| {
            let Shape::Line { start, end } = p.shape else {
                return None;
            };
            native
                .contains(&p.id)
                .then_some((p.id.as_str(), [start, end]))
        })
        .collect();
    let mut groups = BTreeMap::<String, Vec<usize>>::new();
    let mut turns = Vec::new();
    for (i, d) in decisions.iter().enumerate() {
        let w = &page.walls[i];
        if !is_raster(w)
            || w.curve.is_some()
            || d.placement_extent.is_some()
            || !d.opening_ids.is_empty()
        {
            continue;
        }
        if d.status == WallStatus::Review
            && d.reason == WallReason::RasterFacesNeedReview
            && d.component_wall_count >= 3
        {
            groups.entry(d.component_id.clone()).or_default().push(i);
        } else if d.status == WallStatus::Ready
            && d.reason == WallReason::ConnectedRasterMaterialFaces
        {
            turns.push(i);
        }
    }
    if groups.is_empty() || turns.is_empty() {
        return;
    }
    let bands = BandIndex::new(input);
    let mut blocked = occupied(page, decisions);
    blocked.extend(excluded);
    blocked.extend(
        page.objects
            .iter()
            .filter_map(|o| o.footprint.as_ref().map(|f| f.polygon)),
    );
    blocked.extend(
        page.withheld_walls
            .iter()
            .flatten()
            .filter_map(|w| w.furniture_outline),
    );
    let mut work = 5_000_000usize;
    let mut accepted = Vec::new();
    for ids in groups.into_values() {
        if ids.len() != decisions[ids[0]].component_wall_count {
            continue;
        }
        let Some(piers) = Piers::measure(page, &ids, &bands, &lines, pixel) else {
            continue;
        };
        let cost = (ids.len() + masks.len())
            .saturating_mul(blocked.len() + masks.len())
            .saturating_add(
                masks
                    .len()
                    .saturating_mul(turns.len())
                    .saturating_mul(lines.len() + 1),
            );
        let Some(left) = work.checked_sub(cost) else {
            return;
        };
        work = left;
        if piers.bodies.iter().any(|p| {
            blocked.iter().any(|&q| overlap(*p, q, 1e-7))
                || masks.iter().any(|&(_, q)| overlap(*p, q, 1e-7))
        }) {
            continue;
        }
        let mut contexts = Vec::new();
        for &(source, mask) in &masks {
            if blocked.iter().any(|&q| overlap(mask, q, 1e-7)) {
                continue;
            }
            for &i in &turns {
                let w = &page.walls[i];
                if let Some(band) = bands.get(w)
                    && let Some(edge) = piers.context(mask, w, band, &lines, pixel)
                {
                    contexts.push((source, i, edge));
                }
            }
        }
        let &[(source, turn, edge)] = contexts.as_slice() else {
            continue;
        };
        let mut proof = piers.source_ids;
        proof.extend([source, edge]);
        proof.extend(page.walls[turn].source_ids.iter().map(String::as_str));
        let proof: Vec<_> = proof.into_iter().map(str::to_owned).collect();
        blocked.extend(piers.bodies);
        accepted.push((ids, turn, proof));
    }
    for (ids, turn, proof) in accepted {
        for &i in &ids {
            let d = &mut decisions[i];
            d.status = WallStatus::Ready;
            d.reason = WallReason::SourceBoundedRasterPartition;
            d.support_source_ids.clone_from(&proof);
            d.support_wall_ids = vec![page.walls[turn].id.clone()];
        }
    }
}
