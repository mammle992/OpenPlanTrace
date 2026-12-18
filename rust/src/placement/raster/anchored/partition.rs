//! Recover only the material common to measured faces. Every trace must
//! be backed over its full length by two ordinary source rails.
use super::*;
mod thin;
pub(crate) use thin::thin_stock;
#[cfg(test)]
mod tests;

fn pair<'a>(piece: Part, lines: &[Line<'a>], px: f64) -> Option<[Line<'a>; 2]> {
    let find = |sign: f64| {
        lines.iter().copied().find(|(_, r)| {
            r.v == piece.axis.v
                && r.spans(piece.axis.lo, 1e-6)
                && r.spans(piece.axis.hi, 1e-6)
                && ((r.c - piece.axis.c) * sign - 0.5 * piece.width).abs() <= px
        })
    };
    Some([find(-1.)?, find(1.)?])
}

// Measure a common core rather than shifting ink from one strip to another.
fn align(chain: &mut [Part]) -> Option<()> {
    let low = chain
        .iter()
        .map(|p| p.axis.c - 0.5 * p.width)
        .fold(f64::NEG_INFINITY, f64::max);
    let high = chain
        .iter()
        .map(|p| p.axis.c + 0.5 * p.width)
        .fold(f64::INFINITY, f64::min);
    if chain.iter().any(|p| high - low < 0.80 * p.width) {
        return None;
    }
    for p in chain {
        p.axis.c = (high + low) * 0.5;
        p.width = high - low;
    }
    Some(())
}

fn divider<'a>(mut g: [Part; 3], lines: &[Line<'a>], px: f64) -> Option<Proof<'a>> {
    let [a, m, b] = g;
    let t = m.width;
    if a.trace
        || !m.trace
        || b.trace
        || g.iter().any(|&p| !m.same(p, px))
        || a.axis.hi != m.axis.lo
        || b.axis.lo != m.axis.hi
        || b.axis.hi - a.axis.lo < 20. * t
        || m.axis.len() < 5. * t
        || a.axis.len().min(b.axis.len()) < 3. * t
    {
        return None;
    }
    let faces = pair(m, lines, 2. * px)?;
    let mut support = vec![faces[0].0, faces[1].0];
    for (k, sign) in [(0, 1.), (2, -1.)] {
        let p = &mut g[k];
        let tip = if k == 0 { p.axis.lo } else { p.axis.hi };
        // A transverse wall has an outer rail crossing the axis and a
        // second inner rail ending on our face, with a long common run.
        let &(outer, r) = lines.iter().find(|(_, r)| {
            r.v != m.axis.v
                && r.spans(p.axis.c, 0.)
                && ((r.c - tip) * sign).abs() < t
                && (r.c - tip) * sign < 0.
                && r.len() >= 5. * t
        })?;
        let &(inner, s) = lines.iter().find(|(_, s)| {
            s.v == r.v
                && (0.78 * t..=1.32 * t).contains(&((s.c - r.c) * sign))
                && s.hi.min(r.hi) - s.lo.max(r.lo) > 3. * t
                && ((s.lo - p.axis.c).abs().min((s.hi - p.axis.c).abs()) - p.width * 0.5).abs()
                    <= 0.3 * t
        })?;
        support.extend([outer, inner]);
        if k == 0 {
            p.axis.lo = p.axis.lo.max(s.c);
        } else {
            p.axis.hi = p.axis.hi.min(s.c);
        }
    }
    align(&mut g)?;
    let lo = faces[0].1.c.max(g[0].axis.c - g[0].width * 0.5);
    let hi = faces[1].1.c.min(g[0].axis.c + g[0].width * 0.5);
    if hi - lo < 0.8 * t {
        return None;
    }
    for p in &mut g {
        p.axis.c = (lo + hi) * 0.5;
        p.width = hi - lo;
    }
    Some(Proof {
        pieces: g.to_vec(),
        support,
    })
}

impl Rail {
    fn mirrored(mut self, vertical: bool, along: bool, across: bool) -> Self {
        let (flip_lane, flip_extent) = if self.v == vertical {
            (across, along)
        } else {
            (along, across)
        };
        if flip_lane {
            self.c = -self.c;
        }
        if flip_extent {
            (self.lo, self.hi) = (-self.hi, -self.lo);
        }
        self
    }
}

// Put the joint at the low end of each axis, leaving the source frame
// and the order of observed faces unchanged.
fn timber<'a>(
    mut side: [Part; 2],
    mut arm: [Part; 2],
    lines: &[Line<'a>],
    px: f64,
) -> Option<Proof<'a>> {
    let v = side[0].axis.v;
    let t = side[0].width;
    let flip = |a: [Part; 2], cross: f64| {
        if ((a[0].axis.lo - cross) - 0.5 * t).abs() <= 2. * px {
            Some(false)
        } else if ((cross - a[1].axis.hi) - 0.5 * t).abs() <= 2. * px {
            Some(true)
        } else {
            None
        }
    };
    if v == arm[0].axis.v {
        return None;
    }
    let along = flip(side, arm[0].axis.c)?;
    let across = flip(arm, side[0].axis.c)?;
    if !along && !across {
        return timber_normalized(side, arm, lines, px);
    }
    let mirror = |p: &mut Part| p.axis = p.axis.mirrored(v, along, across);
    side.iter_mut().chain(&mut arm).for_each(mirror);
    if along {
        side.swap(0, 1);
    }
    if across {
        arm.swap(0, 1);
    }
    let reflected = lines
        .iter()
        .map(|(id, r)| (*id, r.mirrored(v, along, across)))
        .collect::<Vec<_>>();
    let mut proof = timber_normalized(side, arm, &reflected, px)?;
    proof.pieces.iter_mut().for_each(mirror);
    Some(proof)
}

// A divided external run and a long paired return form a T. Two
// independent inset rails must actually be present in the interruption.
// Keep a jamb allowance on both sides and never fill the break.
fn timber_normalized<'a>(
    mut side: [Part; 2],
    mut arm: [Part; 2],
    lines: &[Line<'a>],
    px: f64,
) -> Option<Proof<'a>> {
    let [a, b] = side;
    let [u, v] = arm;
    let t = a.width;
    let gap = b.axis.lo - a.axis.hi;
    if !a.same(b, px)
        || !u.same(v, px)
        || a.axis.v == u.axis.v
        || side
            .iter()
            .chain(&arm)
            .any(|p| p.trace || p.axis.len() < 3.4 * t || (p.width - t).abs() > 0.06 * t)
        || !(1.9 * t..=4.5 * t).contains(&gap)
        || !(0. ..=0.6 * t).contains(&(v.axis.lo - u.axis.hi))
        || v.axis.hi - u.axis.lo < 9. * t
        || (u.axis.lo - a.axis.c - t * 0.5).abs() > px
        || (a.axis.lo - u.axis.c - u.width * 0.5).abs() > px
    {
        return None;
    }
    let common = |p: Part, q: Part| {
        lines.iter().copied().find(|(_, r)| {
            r.v == p.axis.v
                && r.spans(p.axis.lo, px)
                && r.spans(q.axis.hi, px)
                && ((p.axis.c - r.c) - 0.5 * p.width).abs() < px
                && ((q.axis.c - r.c) - 0.5 * q.width).abs() <= 1.5 * px
        })
    };
    let (exterior, _) = common(a, b)?;
    let (back, _) = common(u, v)?;
    let mut support = vec![exterior, back];
    for sign in [-1., 1.] {
        let &(id, _) = lines.iter().find(|(_, r)| {
            r.v == a.axis.v
                && (0.08 * t..=0.34 * t).contains(&((r.c - a.axis.c) * sign))
                && (r.lo - a.axis.hi).abs() <= 0.35 * t
                && (r.hi - b.axis.lo).abs() <= 0.35 * t
                && (r.lo + r.hi - a.axis.hi - b.axis.lo).abs() <= 0.15 * t
                && r.len() >= 0.7 * gap
        })?;
        support.push(id);
        // The wall continues on the opposite side of this junction.
        let &(id, _) = lines.iter().find(|(_, r)| {
            r.v == a.axis.v
                && ((r.c - a.axis.c) * sign - 0.5 * t).abs() <= 2. * px
                && (r.hi - (u.axis.c - u.width * 0.5)).abs() < 0.2 * t
                && r.len() >= 2. * t
        })?;
        support.push(id);
    }
    let &(id, stop) = lines.iter().find(|(_, r)| {
        r.v != a.axis.v
            && r.len() > 4. * t
            && (r.lo - a.axis.c - 0.5 * t).abs() <= 2. * px
            && (b.axis.hi - r.c).abs() < 0.4 * t
    })?;
    support.push(id);
    side[0].axis.hi -= 0.2 * t;
    side[1].axis.lo += 0.2 * t;
    side[1].axis.hi = side[1].axis.hi.min(stop.c);
    arm[0].axis.lo = arm[0].axis.lo.max(a.axis.c + t * 0.5);
    align(&mut side)?;
    align(&mut arm)?;
    Some(Proof {
        pieces: side.into_iter().chain(arm).collect(),
        support,
    })
}

// Two full-depth returns share a transverse back. The inside face must
// reach BOTH corner stations uninterrupted. Even then the opposite face
// must be observed separately over each piece we want to place.
fn bay<'a>(
    mut left: Part,
    mut right: Part,
    group: &[Part],
    lines: &[Line<'a>],
    px: f64,
    side: f64,
) -> Option<Proof<'a>> {
    let t = left.width;
    let length = right.axis.c - left.axis.c;
    if left.axis.v != right.axis.v
        || !(12. * t..=32. * t).contains(&length)
        || (right.width - t).abs() > px * 1.5
        || left.axis.len().min(right.axis.len()) < 5.5 * t
        || left.axis.len().max(right.axis.len()) > 0.6 * length
    {
        return None;
    }
    let tip = |p: Part, sign: f64| if sign > 0. { p.axis.hi } else { p.axis.lo };
    if (tip(left, -side) - tip(right, -side)).abs() > px
        || (tip(left, side) - tip(right, side)).abs() > 0.4 * t
    {
        return None;
    }
    let lo = left.axis.c + 0.5 * t;
    let hi = right.axis.c - 0.5 * right.width;
    let &(inner, r) = lines.iter().find(|(_, r)| {
        r.v != left.axis.v
            && (r.c - tip(left, side)).abs() <= px
            && (r.lo - lo).abs() <= 2. * px
            && (r.hi - hi).abs() <= 0.6 * t
    })?;
    let mut strips: Vec<_> = group
        .iter()
        .copied()
        .filter(|p| {
            p.axis.v == r.v
                && (p.width - t).abs() <= 0.15 * t
                && ((p.axis.c - r.c) * side - t * 0.5).abs() <= px * 1.5
                && p.axis.lo >= lo - t
                && p.axis.hi <= hi + t
        })
        .collect();
    strips.sort_unstable_by(|a, b| a.axis.lo.total_cmp(&b.axis.lo));
    if strips.len() < 2
        || strips[0].axis.len().max(strips.last()?.axis.len()) < 0.5 * length
        || strips[0].axis.lo > lo + px
        || strips.last()?.axis.hi < hi - px
        || strips
            .windows(2)
            .any(|g| !(0. ..=2. * t).contains(&(g[1].axis.lo - g[0].axis.hi)))
        || strips.iter().map(|p| p.axis.len()).sum::<f64>() < 0.85 * (hi - lo)
    {
        return None;
    }
    let mut support = vec![inner];
    // Both outside corner rails need to meet the wall shoulders.
    for (end, sign) in [(lo - t, -1.), (hi + right.width, 1.)] {
        let &(id, _) = lines.iter().find(|(_, q)| {
            q.v == r.v
                && ((q.c - r.c) * side - t).abs() <= 2.1 * px
                && q.spans(end, px)
                && (if sign > 0. { q.hi - end } else { end - q.lo }).abs() <= t
                && q.len() > 2.5 * t
        })?;
        support.push(id);
    }
    for p in [&mut left, &mut right] {
        // Shorten at the junction and at the possible post on the open end.
        if side > 0. {
            p.axis.lo += t;
            p.axis.hi = p.axis.hi.min(r.c);
        } else {
            p.axis.hi -= t;
            p.axis.lo = p.axis.lo.max(r.c);
        }
    }
    strips[0].axis.lo = lo.max(strips[0].axis.lo);
    let last = strips.last_mut()?;
    last.axis.hi = hi.min(last.axis.hi);
    if strips.iter().any(|p| p.axis.len() < t) {
        return None;
    }
    align(&mut strips)?;
    strips.extend([left, right]);
    Some(Proof {
        pieces: strips,
        support,
    })
}

pub(crate) fn select_partition(page: &PageScan, ds: &mut [WallDecision]) {
    select_oriented(page, ds, false)
}

// Try the same proof with the opposite return as the reference. A scan
// can differ by a pixel in thickness between the two ends of the bay.
// Reflect observations and witnesses together, then restore the drawing
// coordinates before checking obstacles or publishing physical stock.
fn reflect(r: Rail) -> Rail {
    r.mirrored(r.v, true, true)
}
fn select_oriented(page: &PageScan, ds: &mut [WallDecision], reflected: bool) {
    let Some(info) = page.pdf_input.as_ref() else {
        return;
    };
    if info.route != PdfRoute::Raster
        || !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || !page.objects.is_empty()
        || page.walls.len() != ds.len()
        || ds.len() > 512
        || page.primitives.len() > 12000
        || ds.iter().any(|d| d.status == WallStatus::Ready)
        || page
            .withheld_walls
            .iter()
            .flatten()
            .any(|w| w.furniture_outline.is_some())
    {
        return;
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    let index = BandIndex::new(info);
    let mut candidates = Vec::new();
    let mut returns = Vec::new();
    for (id, (w, d)) in page.walls.iter().zip(ds.iter()).enumerate() {
        if d.wall_id != w.id
            || d.status != WallStatus::Review
            || d.reason != WallReason::RasterFacesNeedReview
            || !is_raster(w)
            || w.curve.is_some()
            || !d.opening_ids.is_empty()
            || d.placement_extent.is_some()
            || w.source_ids.len() != 2
            || w.source_ids[0] == w.source_ids[1]
            || w.start.x != w.end.x && w.start.y != w.end.y
        {
            continue;
        }
        let trace = w.source_ids.iter().all(|s| s.starts_with("raster:trace:"));
        if !trace && !w.source_ids.iter().all(|s| s.starts_with("raster:face:")) {
            continue;
        }
        let Some(b) = index.get(w) else { continue };
        let axis = Rail::new(w.start, w.end);
        if b.start != w.start
            || b.end != w.end
            || w.thickness != b.thickness
            || b.hatch.is_some()
            || b.width_pixels < 12.
        {
            continue;
        }
        let piece = Part {
            id,
            axis,
            width: w.thickness,
            trace,
            dark: false,
            dense: false,
        };
        if !trace
            && b.width_pixels >= 14.
            && axis.len() >= 2. * w.thickness
            && b.boundary_coverage.iter().all(|&r| r >= 0.96)
            && (0.5..=0.76).contains(&b.dark_fraction)
            && (60. ..=125.).contains(&b.mean_luma)
        {
            returns.push(piece);
        }
        if axis.len() < 3. * w.thickness
            || b.boundary_coverage.iter().any(|&r| r < 0.98)
            || !(0.30..=0.57).contains(&b.dark_fraction)
            || !(105. ..=176.).contains(&b.mean_luma)
        {
            continue;
        }
        candidates.push(piece);
    }
    if candidates.len().max(returns.len()) > 64 || candidates.len() < 3 && returns.len() < 4 {
        return;
    }
    let mut lines: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Line { start, end }
                if p.id.starts_with("raster:face:") && (start.x == end.x || start.y == end.y) =>
            {
                Some((p.id.as_str(), Rail::new(start, end)))
            }
            _ => None,
        })
        .collect();
    if reflected {
        if returns.len() < 4 {
            return;
        }
        for p in &mut returns {
            p.axis = reflect(p.axis);
        }
        for (_, r) in &mut lines {
            *r = reflect(*r);
        }
        candidates.clear();
    }
    let mut proofs = Vec::new();
    for &l in &returns {
        for &r in &returns {
            for side in [-1., 1.] {
                if let Some(mut proof) = bay(l, r, &returns, &lines, px, side) {
                    if reflected {
                        for p in &mut proof.pieces {
                            p.axis = reflect(p.axis);
                        }
                    }
                    proofs.push(proof);
                }
            }
        }
    }
    let mut pairs = Vec::new();
    for &a in candidates.iter().filter(|p| !p.trace) {
        for &b in candidates
            .iter()
            .filter(|p| !p.trace && a.same(**p, px) && a.axis.hi <= p.axis.lo)
        {
            if a.width >= 24. * px && b.axis.lo - a.axis.hi <= 4.5 * a.width {
                pairs.push([a, b]);
            }
            for &m in candidates
                .iter()
                .filter(|p| p.trace && p.axis.lo == a.axis.hi && p.axis.hi == b.axis.lo)
            {
                if let Some(proof) = divider([a, m, b], &lines, px) {
                    proofs.push(proof);
                }
            }
        }
    }
    if pairs.len() <= 64 {
        for &side in &pairs {
            for &arm in &pairs {
                if let Some(proof) = timber(side, arm, &lines, px) {
                    proofs.push(proof);
                }
            }
        }
    }
    let mut blocked = occupied(page, ds);
    for proof in proofs {
        let mut bodies = Vec::new();
        let mut ids: Vec<String> = proof.support.into_iter().map(String::from).collect();
        if !proof.pieces.iter().all(|p| {
            if ds[p.id].status != WallStatus::Review {
                return false;
            }
            let Some(body) = rect(p.axis.point(p.axis.lo), p.axis.point(p.axis.hi), p.width) else {
                return false;
            };
            if blocked
                .iter()
                .chain(&bodies)
                .any(|&q| overlap(body, q, 1e-6))
            {
                return false;
            }
            bodies.push(body);
            ids.extend(page.walls[p.id].source_ids.iter().cloned());
            true
        }) {
            continue;
        }
        blocked.extend(bodies);
        ids.sort();
        ids.dedup();
        for p in proof.pieces {
            let d = &mut ds[p.id];
            d.status = WallStatus::Ready;
            d.reason = WallReason::SourceBoundedRasterAnchors;
            d.support_source_ids.clone_from(&ids);
            d.placement_extent = Some(PlacementExtent {
                start: p.axis.point(p.axis.lo),
                end: p.axis.point(p.axis.hi),
                thickness: Some(p.width),
                source_ids: page.walls[p.id].source_ids.clone(),
            });
        }
    }
}
