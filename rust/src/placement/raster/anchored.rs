//! Context for fragmented stock in monochrome raster plans. A trace is
//! never sufficient on its own. Every decision is a subset of an original
//! measured strip, with additional independent, non-trace ink witnesses.
pub(crate) mod apertures;
pub(crate) mod outlined;
mod partition;
pub(crate) mod surveyed;
pub(crate) use partition::{select_partition, thin_stock};

use super::isolated_course::{occupied, overlap, rect};
use super::{BandIndex, PageScan, WallDecision, WallReason, WallStatus, is_raster};
use crate::{
    input::raster::PdfRoute,
    model::{Point, Shape, Wall},
    placement::PlacementExtent,
};

#[derive(Clone, Copy)]
struct Rail {
    v: bool,
    c: f64,
    lo: f64,
    hi: f64,
}
impl Rail {
    // Involutive change of coordinates. Work from the first measured pixel
    // toward the last, even when the display reverses that direction.
    fn in_frame(mut self, reversed: [bool; 2]) -> Self {
        if reversed[self.v as usize] {
            (self.lo, self.hi) = (-self.hi, -self.lo);
        }
        if reversed[(!self.v) as usize] {
            self.c = -self.c;
        }
        self
    }

    fn new(a: Point, b: Point) -> Self {
        if a.x == b.x {
            Self {
                v: true,
                c: a.x,
                lo: a.y.min(b.y),
                hi: a.y.max(b.y),
            }
        } else {
            Self {
                v: false,
                c: a.y,
                lo: a.x.min(b.x),
                hi: a.x.max(b.x),
            }
        }
    }
    fn len(self) -> f64 {
        self.hi - self.lo
    }
    fn point(self, t: f64) -> Point {
        if self.v {
            Point::new(self.c, t)
        } else {
            Point::new(t, self.c)
        }
    }
    fn spans(self, t: f64, eps: f64) -> bool {
        self.lo <= t + eps && self.hi >= t - eps
    }
}
#[derive(Clone, Copy)]
struct Part {
    id: usize,
    axis: Rail,
    width: f64,
    trace: bool,
    dark: bool,
    dense: bool,
}
impl Part {
    fn same(self, b: Self, px: f64) -> bool {
        self.axis.v == b.axis.v
            && self.dark == b.dark
            && (self.axis.c - b.axis.c).abs() <= 2. * px
            && (self.width - b.width).abs() <= 4.1 * px
    }
}
type Line<'a> = (&'a str, Rail);

fn observations(page: &PageScan, ds: &[WallDecision]) -> Vec<Part> {
    let Some(p) = &page.pdf_input else {
        return vec![];
    };
    let bands = BandIndex::new(p);
    let mut out = vec![];
    for (id, (w, d)) in page.walls.iter().zip(ds).enumerate() {
        if !is_raster(w)
            || d.wall_id != w.id
            || d.status != WallStatus::Review
            || d.reason != WallReason::RasterFacesNeedReview
            || d.placement_extent.is_some()
            || !d.opening_ids.is_empty()
            || w.curve.is_some()
            || w.source_ids.len() != 2
        {
            continue;
        }
        let Some(b) = bands.get(w) else { continue };
        if w.source_ids
            .iter()
            .any(|s| s.starts_with("raster:trace:inclined-"))
        {
            continue;
        }
        let trace = w.source_ids.iter().all(|s| s.starts_with("raster:trace:"));
        if !(trace || w.source_ids.iter().all(|s| s.starts_with("raster:face:")))
            || b.start != w.start
            || b.end != w.end
            || b.hatch.is_some()
            || b.width_pixels < 12.
            || b.boundary_coverage
                .iter()
                .any(|&v| v < if trace { 0.845 } else { 0.98 })
        {
            continue;
        }
        let dark = b.dark_fraction >= 0.76 && b.mean_luma <= 60.;
        let shaded =
            (0.28..=0.66).contains(&b.dark_fraction) && (85. ..=182.).contains(&b.mean_luma);
        if !dark && !shaded || (trace && shaded && (b.dark_fraction < 0.35 || b.mean_luma > 155.)) {
            continue;
        }
        let axis = Rail::new(w.start, w.end);
        if axis.len() >= 1.8 * w.thickness {
            out.push(Part {
                id,
                axis,
                width: w.thickness,
                trace,
                dark,
                dense: b.dark_fraction >= 0.90 && b.mean_luma <= 26.,
            })
        }
    }
    out
}

struct Proof<'a> {
    pieces: Vec<Part>,
    support: Vec<&'a str>,
}

// An inner face persists across the aperture, while the two outer faces
// end and restart at the jambs. Keep a short erosion at the frame on both
// sides because a low-resolution edge may include part of a jamb pen.
fn interrupted<'a>(g: &[Part], lines: &[Line<'a>], walls: &[Wall], px: f64) -> Option<Proof<'a>> {
    let pair = g
        .iter()
        .copied()
        .filter(|p| p.trace && p.axis.len() >= 10. * p.width)
        .collect::<Vec<_>>();
    let &[mut a, mut b] = pair.as_slice() else {
        return None;
    };
    if !a.dark || g.len() < 3 || !g.iter().any(|x| !x.trace) {
        return None;
    }
    let t = a.width.max(b.width);
    let gap = b.axis.lo - a.axis.hi;
    if !(4. * t..=10. * t).contains(&gap) || (a.axis.len() - b.axis.len()).abs() > t {
        return None;
    }
    let &(common, rail) = lines.iter().find(|(_, r)| {
        r.v == a.axis.v
            && r.spans(a.axis.lo, px)
            && r.spans(b.axis.hi, px)
            && ((r.c - a.axis.c).abs() - a.width * 0.5).abs() < 4. * px
            && ((r.c - b.axis.c).abs() - b.width * 0.5).abs() < 2. * px
    })?;
    if !g.iter().any(|p| {
        !p.trace
            && (3. * t..=10. * t).contains(&(a.axis.lo - p.axis.hi))
            && walls[p.id].source_ids.iter().any(|s| s == common)
    }) {
        return None;
    }
    let mut support = vec![common];
    for (p, at_end) in [(a, true), (b, false)] {
        let tip = if at_end { p.axis.hi } else { p.axis.lo };
        let &(outer, _) = lines.iter().find(|(id, r)| {
            let stop = if at_end { r.hi } else { r.lo };
            r.v == p.axis.v
                && !support.contains(id)
                && r.hi.min(p.axis.hi) - r.lo.max(p.axis.lo) >= 0.9 * p.axis.len()
                && (r.c - p.axis.c) * (rail.c - p.axis.c) < 0.
                && r.spans(tip, px)
                && ((r.c - p.axis.c).abs() - p.width * 0.5).abs() < 2. * px
                && (stop - tip).abs() < t * 0.5
        })?;
        support.push(outer);
    }
    // Also require an independently measured transverse wall return.
    let &(cross, _) = lines.iter().find(|(_, r)| {
        r.v != rail.v
            && r.len() >= 4. * t
            && (r.c - rail.lo).abs().min((r.c - rail.hi).abs()) < px * 3.
            && r.spans(rail.c, px)
    })?;
    support.push(cross);
    let inset = 0.35 * t;
    a.axis.lo += inset;
    a.axis.hi -= inset;
    b.axis.lo += inset;
    Some(Proof {
        pieces: vec![a, b],
        support,
    })
}

// A dense return interrupted by a notation. The far end of the trace
// lands on a measured pair of transverse faces. Stop at the near face,
// and retain all breaks in the actual observations.
fn return_course<'a>(g: &[Part], lines: &[Line<'a>], walls: &[Wall], px: f64) -> Option<Proof<'a>> {
    let &[a, b, mut z] = g else { return None };
    let t = z.width;
    if a.trace
        || b.trace
        || !z.trace
        || g.iter()
            .any(|p| !p.dense || (p.width - t).abs() > px || (p.axis.c - z.axis.c).abs() > px)
        || !(0. ..=0.5 * t).contains(&(b.axis.lo - a.axis.hi))
        || !(0. ..=3. * t).contains(&(z.axis.lo - b.axis.hi))
        || b.axis.hi - a.axis.lo < 8. * t
        || z.axis.len() < 10. * t
    {
        return None;
    }
    let common = walls[a.id]
        .source_ids
        .iter()
        .find(|s| walls[b.id].source_ids.contains(s))?;
    let &(id, rail) = lines.iter().find(|(id, r)| {
        *id == common.as_str()
            && r.v == a.axis.v
            && r.spans(a.axis.lo, px)
            && r.spans(b.axis.hi, px)
    })?;
    let &(start, _) = lines.iter().find(|(_, r)| {
        r.v != rail.v
            && r.spans(a.axis.c, 0.)
            && (r.c - rail.lo).abs() <= 2. * px
            && (r.c - a.axis.lo).abs() <= (4. * t).min(0.2 * (z.axis.hi - a.axis.lo))
            && r.len() >= 2.5 * t
    })?;
    let mut support = vec![id, start];
    let terminal = z.axis.hi;
    for side in [-1., 1.] {
        let &(end, r) = lines.iter().find(|(_, r)| {
            r.v != rail.v
                && r.spans(z.axis.c, 0.)
                && (0.3 * t..=0.6 * t).contains(&((r.c - terminal) * side))
                && r.len() >= if side < 0. { 6. * t } else { 2. * t }
        })?;
        support.push(end);
        if side < 0. {
            z.axis.hi = r.c;
        }
    }
    // Witness both faces of this trace at the near end and the
    // opposite face of the original pen at the far end.
    let sign = (rail.c - z.axis.c).signum();
    for (tip, side) in [(z.axis.lo, sign), (z.axis.lo, -sign), (z.axis.hi, -sign)] {
        let &(id, _) = lines.iter().find(|(_, r)| {
            r.v == rail.v
                && r.len() >= 0.8 * t
                && ((r.c - z.axis.c) * side - 0.5 * t).abs() <= px
                && r.spans(tip, t)
        })?;
        support.push(id);
    }
    Some(Proof {
        pieces: vec![a, b, z],
        support,
    })
}

// Multiple opposite face fragments corroborate a continuous common pen.
// Require returns on both ends and a different parallel stroke on either
// side of the body. A lone divided glazing rail has no such backing.
fn shared<'a>(g: &[Part], lines: &[Line<'a>], walls: &[Wall], px: f64) -> Option<Proof<'a>> {
    if g.len() < 4 || g.iter().any(|p| p.trace || p.dark) {
        return None;
    }
    let first = g[0];
    let last = *g.last()?;
    let t = first.width;
    if last.axis.hi - first.axis.lo < 18. * t
        || g.windows(2).any(|r| {
            let d = r[1].axis.lo - r[0].axis.hi;
            !(0. ..=3. * px).contains(&d) || (r[1].width - t).abs() > px
        })
    {
        return None;
    }
    let common = walls[first.id]
        .source_ids
        .iter()
        .find(|s| g.iter().all(|p| walls[p.id].source_ids.contains(s)))?;
    // Require genuinely divided faces, not the same pair chopped into
    // multiple overlapping observations by a source mask.
    let mut divided = g
        .iter()
        .filter_map(|p| walls[p.id].source_ids.iter().find(|s| *s != common));
    let opposite = divided.next()?;
    if !divided.any(|id| id != opposite) {
        return None;
    }
    let &(name, r) = lines.iter().find(|(s, r)| {
        *s == common.as_str()
            && r.v == first.axis.v
            && r.spans(first.axis.lo, px)
            && r.spans(last.axis.hi, px)
    })?;
    let mut support = vec![name];
    let reach = (3. * t).min(0.15 * (last.axis.hi - first.axis.lo));
    for (end, tip) in [(r.lo, first.axis.lo), (r.hi, last.axis.hi)] {
        let &(id, _) = lines.iter().find(|(_, p)| {
            p.v != r.v
                && (p.c - end).abs() <= t
                && (p.c - tip).abs() <= reach
                && p.spans(first.axis.c, 0.5 * t)
                && p.len() >= 2. * t
        })?;
        support.push(id);
    }
    for side in [-1., 1.] {
        let mut backing: Vec<_> = lines
            .iter()
            .copied()
            .filter(|(_, p)| {
                p.v == r.v
                    && (t..=1.6 * t).contains(&((p.c - first.axis.c) * side))
                    && p.lo < last.axis.hi
                    && p.hi > first.axis.lo
            })
            .collect();
        backing.sort_unstable_by(|a, b| a.1.lo.total_cmp(&b.1.lo));
        let mut from = first.axis.lo;
        let mut covered = 0.;
        for (id, pen) in backing {
            let hi = pen.hi.min(last.axis.hi);
            if hi > from {
                covered += hi - from.max(pen.lo);
                support.push(id);
                from = hi;
            }
        }
        if covered < 4. * t {
            return None;
        }
    }
    Some(Proof {
        pieces: g.to_vec(),
        support,
    })
}

// Traced diagonal infill alternates with directly measured strips.
// Require both original faces over the assembly, plus material on the
// perpendicular stop. Do not interpolate over a break in the scan.
fn textured<'a>(g: &[Part], lines: &[Line<'a>], px: f64) -> Option<Proof<'a>> {
    if g.len() < 5
        || g.iter().any(|x| x.dark)
        || g.iter().filter(|x| x.trace).count() < 2
        || g.iter().filter(|x| !x.trace).count() < 3
    {
        return None;
    }
    let first = g[0];
    let last = *g.last()?;
    let t = first.width;
    let length = last.axis.hi - first.axis.lo;
    if length < 20. * t
        || g.windows(2).any(|r| {
            let gap = r[1].axis.lo - r[0].axis.hi;
            !(-1e-6..=t).contains(&gap) || (r[0].trace && r[1].trace)
        })
    {
        return None;
    }
    let mut support = vec![];
    let mut total = 0.;
    // Good aggregate coverage can hide a trace dangling past both faces.
    // Demand a continuous local face run for each inferred piece as well.
    let mut witnessed: Vec<_> = g.iter().map(|p| !p.trace).collect();
    for side in [-1., 1.] {
        let mut spans: Vec<_> = lines
            .iter()
            .copied()
            .filter(|(_, r)| {
                r.v == first.axis.v
                    && ((r.c - first.axis.c) * side - t * 0.5).abs() <= 2. * px
                    && r.hi > first.axis.lo
                    && r.lo < last.axis.hi
            })
            .collect();
        spans.sort_by(|a, b| a.1.lo.total_cmp(&b.1.lo));
        let mut from = first.axis.lo;
        let mut covered = 0.;
        for (id, r) in spans {
            for (p, seen) in g.iter().zip(&mut witnessed) {
                let overlap = r.hi.min(p.axis.hi) - r.lo.max(p.axis.lo);
                if overlap >= p.width {
                    *seen = true;
                }
            }
            let hi = r.hi.min(last.axis.hi);
            if hi > from {
                covered += hi - from.max(r.lo);
                from = hi;
                support.push(id)
            }
        }
        if covered < 0.6 * length {
            return None;
        }
        total += covered;
    }
    if total < 1.43 * length || !witnessed.into_iter().all(|v| v) {
        return None;
    }
    let &(cap, _) = lines.iter().find(|(_, r)| {
        r.v != first.axis.v
            && r.len() >= 3. * t
            && r.spans(last.axis.c, px)
            && (last.axis.hi - r.c).abs() <= 1.1 * t
    })?;
    support.push(cap);
    let mut pieces = g.to_vec();
    if !first.trace {
        // A short leading wall above a swing may include the jamb.
        // Its measured companion trace starts safely beyond this point.
        pieces.remove(0);
    } else {
        let &(id, _) = lines.iter().find(|(_, r)| {
            r.v != first.axis.v
                && r.spans(first.axis.c, px)
                && (r.c - first.axis.lo).abs() <= px * 2.
        })?;
        support.push(id);
    }
    Some(Proof { pieces, support })
}

pub(crate) fn select(page: &PageScan, ds: &mut [WallDecision], directed: bool) {
    let Some(info) = page.pdf_input.as_ref() else {
        return;
    };
    if info.route != PdfRoute::Raster
        || !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || page.walls.len() != ds.len()
        || page.walls.len() > 512
        || page.primitives.len() > 12000
        || !page.objects.is_empty()
        || page
            .withheld_walls
            .iter()
            .flatten()
            .any(|w| w.furniture_outline.is_some())
    {
        return;
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    let mut all = observations(page, ds);
    if all.len() < 3 || all.len() > 128 {
        return;
    }
    // A jamb and the pier before it have a direction. Sorting by the
    // displayed position alone exchanges them on a reflected axis.
    let mut reversed = [false; 2];
    if directed {
        for v in [false, true] {
            let mut directions = info.bands.iter().filter_map(|b| {
                if v && b.start.x == b.end.x {
                    Some(b.start.y > b.end.y)
                } else if !v && b.start.y == b.end.y {
                    Some(b.start.x > b.end.x)
                } else {
                    None
                }
            });
            reversed[v as usize] = directions.next() == Some(true) && directions.all(|r| r);
        }
        for p in &mut all {
            p.axis = p.axis.in_frame(reversed);
        }
    }
    let lines: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Line { start, end } if p.id.starts_with("raster:face:") => {
                Some((p.id.as_str(), Rail::new(start, end).in_frame(reversed)))
            }
            _ => None,
        })
        .collect();
    let mut blocked = occupied(page, ds);
    for &first in &all {
        let mut g: Vec<_> = all.iter().copied().filter(|p| p.same(first, px)).collect();
        g.sort_unstable_by(|a, b| a.axis.lo.total_cmp(&b.axis.lo).then(a.id.cmp(&b.id)));
        if !first.dark {
            let Some(pos) = g.iter().position(|p| p.id == first.id) else {
                continue;
            };
            if pos > 0 && first.axis.lo - g[pos - 1].axis.hi <= first.width {
                continue;
            }
            g.drain(..pos);
            if let Some(cut) = g
                .windows(2)
                .position(|r| r[1].axis.lo - r[0].axis.hi > first.width)
            {
                g.truncate(cut + 1);
            }
        }
        if g.len() < 3 || g[0].id != first.id {
            continue;
        }
        let Some(mut proof) = interrupted(&g, &lines, &page.walls, px)
            .or_else(|| return_course(&g, &lines, &page.walls, px))
            .or_else(|| textured(&g, &lines, px))
            .or_else(|| shared(&g, &lines, &page.walls, px))
        else {
            continue;
        };
        for p in &mut proof.pieces {
            p.axis = p.axis.in_frame(reversed);
        }
        let mut bodies = vec![];
        if !proof.pieces.iter().all(|p| {
            let Some(body) = rect(p.axis.point(p.axis.lo), p.axis.point(p.axis.hi), p.width) else {
                return false;
            };
            if ds[p.id].status != WallStatus::Review
                || blocked
                    .iter()
                    .chain(&bodies)
                    .any(|&q| overlap(body, q, 1e-6))
            {
                return false;
            }
            bodies.push(body);
            true
        }) {
            continue;
        }
        blocked.extend(bodies);
        let mut ids = proof
            .support
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        for p in &g {
            ids.extend(page.walls[p.id].source_ids.iter().cloned());
        }
        ids.sort();
        ids.dedup();
        for p in proof.pieces {
            let d = &mut ds[p.id];
            let w = &page.walls[p.id];
            d.status = WallStatus::Ready;
            d.reason = WallReason::SourceBoundedRasterAnchors;
            d.support_source_ids.clone_from(&ids);
            let (start, end) = if reversed[p.axis.v as usize] {
                (p.axis.point(p.axis.hi), p.axis.point(p.axis.lo))
            } else {
                (p.axis.point(p.axis.lo), p.axis.point(p.axis.hi))
            };
            if w.start != start || w.end != end {
                d.placement_extent = Some(PlacementExtent {
                    start,
                    end,
                    thickness: Some(p.width),
                    source_ids: ids.clone(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rail(v: bool, c: f64, lo: f64, hi: f64) -> Rail {
        Rail { v, c, lo, hi }
    }
    fn piece(id: usize, lo: f64, hi: f64, trace: bool, dark: bool) -> Part {
        Part {
            id,
            axis: rail(false, 100., lo, hi),
            width: 10.,
            trace,
            dark,
            dense: dark,
        }
    }
    fn walls(g: &[Part]) -> Vec<Wall> {
        g.iter()
            .map(|p| Wall {
                id: format!("pixel-band:1:{}", p.id),
                page: 1,
                start: p.axis.point(p.axis.lo),
                end: p.axis.point(p.axis.hi),
                thickness: p.width,
                curve: None,
                source_ids: vec![
                    if p.trace { "trace" } else { "rail" }.to_owned(),
                    format!("other-{}", p.id),
                ],
                requires_review: true,
                body: crate::model::BodyEvidence::ParallelFaces,
            })
            .collect()
    }
    #[test]
    fn reflected_return_has_the_same_directed_trim_and_cross_station() {
        for v in [false, true] {
            let r = rail(v, 33., 17., 97.);
            let mut reversed = [false; 2];
            reversed[v as usize] = true;
            let mut local = r.in_frame(reversed);
            assert_eq!((local.lo, local.hi, local.c), (-97., -17., 33.));
            local.lo += 3.;
            let restored = local.in_frame(reversed);
            assert_eq!((restored.lo, restored.hi, restored.c), (17., 94., 33.));
            assert_eq!(r.in_frame([true, true]).c, -33.);
        }
    }
    #[test]
    fn interrupted_requires_a_previous_real_wall_and_independent_jambs() {
        let g = [
            piece(0, 0., 40., false, true),
            piece(1, 80., 210., true, true),
            piece(2, 260., 390., true, true),
        ];
        let mut w = walls(&g);
        let lines = [
            ("rail", rail(false, 105., 0., 390.)),
            ("corner", rail(true, 0., 85., 155.)),
            ("outer_a", rail(false, 95., 80., 210.)),
            ("outer_b", rail(false, 95., 260., 390.)),
        ];
        let proof = interrupted(&g, &lines, &w, 0.5).unwrap();
        assert_eq!(proof.pieces.len(), 2);
        assert!(
            proof.pieces[0].axis.lo > 80.
                && proof.pieces[0].axis.hi < 210.
                && proof.pieces[1].axis.lo > 260.
        );
        assert!(interrupted(&g, &lines[..3], &w, 0.5).is_none());
        let mut wrong = lines;
        wrong[3].0 = wrong[2].0;
        assert!(
            interrupted(&g, &wrong, &w, 0.5).is_none(),
            "reused opposing rail"
        );
        wrong = lines;
        wrong[2].1 = rail(false, 95., 209., 380.);
        assert!(
            interrupted(&g, &wrong, &w, 0.5).is_none(),
            "a long inward line cannot support the wall"
        );
        wrong[2].1 = rail(false, 95., 100., 210.);
        assert!(
            interrupted(&g, &wrong, &w, 0.5).is_none(),
            "an incomplete opposing face"
        );
        w[0].source_ids.clear();
        assert!(
            interrupted(&g, &lines, &w, 0.5).is_none(),
            "unsupported pair of dark traces"
        );
    }
    #[test]
    fn returned_dense_strip_stops_at_the_far_wall_and_preserves_the_notation_gap() {
        let mut g = [
            piece(0, 30., 80., false, true),
            piece(1, 82., 120., false, true),
            piece(2, 140., 250., true, true),
        ];
        let w = walls(&g);
        let lines = [
            ("rail", rail(false, 95., 0., 130.)),
            ("corner", rail(true, 0., 85., 115.)),
            ("near", rail(false, 95., 138., 160.)),
            ("opposite", rail(false, 105., 141., 155.)),
            ("far", rail(false, 105., 215., 241.)),
            ("inner", rail(true, 245., 85., 155.)),
            ("outer", rail(true, 255., 85., 115.)),
        ];
        let proof = return_course(&g, &lines, &w, 0.5).unwrap();
        assert_eq!(proof.pieces[2].axis.hi, 245.);
        assert_eq!(
            (proof.pieces[1].axis.hi, proof.pieces[2].axis.lo),
            (120., 140.)
        );
        assert!(
            return_course(&g, &lines[..6], &w, 0.5).is_none(),
            "unpaired terminal"
        );
        let mut remote = lines;
        remote[0].1.lo = -500.;
        remote[1].1.c = -500.;
        assert!(
            return_course(&g, &remote, &w, 0.5).is_none(),
            "remote corner on extended source line"
        );
        g[2].dense = false;
        assert!(
            return_course(&g, &lines, &w, 0.5).is_none(),
            "pale interior"
        );
    }
    #[test]
    fn divided_rail_alone_is_not_structural() {
        let mut g = [
            piece(0, 0., 65., false, false),
            piece(1, 66., 131., false, false),
            piece(2, 132., 197., false, false),
            piece(3, 198., 263., false, false),
        ];
        let w = walls(&g);
        let lines = [
            ("rail", rail(false, 95., 0., 263.)),
            ("near", rail(true, 0., 85., 115.)),
            ("far", rail(true, 263., 85., 115.)),
            ("lower", rail(false, 87., 27., 90.)),
            ("upper", rail(false, 113., 113., 162.)),
        ];
        assert!(shared(&g, &lines, &w, 0.5).is_some());
        let mut remote = lines;
        remote[0].1.hi = 900.;
        remote[2].1.c = 900.;
        assert!(shared(&g, &remote, &w, 0.5).is_none(), "remote corner");
        remote[3].1 = rail(false, 87., 600., 650.);
        remote[4].1 = rail(false, 113., 600., 650.);
        assert!(
            shared(&g, &remote, &w, 0.5).is_none(),
            "remote corner and backing"
        );
        remote[..3].copy_from_slice(&lines[..3]);
        assert!(
            shared(&g, &remote, &w, 0.5).is_none(),
            "only remote backing"
        );
        remote[3].1.lo = 250.;
        remote[4].1.lo = 250.;
        assert!(
            shared(&g, &remote, &w, 0.5).is_none(),
            "backing too short after clipping"
        );
        let mut repeated = walls(&g);
        for member in &mut repeated {
            member.source_ids[1] = "copied".into();
        }
        assert!(
            shared(&g, &lines, &repeated, 0.5).is_none(),
            "same two source rails repeated"
        );
        assert!(shared(&g, &lines[..4], &w, 0.5).is_none(), "unbacked frame");
        g[3].axis.lo += 12.;
        assert!(shared(&g, &lines, &w, 0.5).is_none(), "unobserved gap");
    }
    #[test]
    fn alternating_hatched_faces_need_both_sides_and_a_physical_stop() {
        let mut g = [
            piece(0, 0., 70., true, false),
            piece(1, 70., 111., false, false),
            piece(2, 111., 166., true, false),
            piece(3, 166., 212., false, false),
            piece(4, 215., 275., false, false),
        ];
        let lines = [
            ("near", rail(true, 0., 85., 115.)),
            ("far", rail(true, 280., 85., 125.)),
            ("face_a", rail(false, 95., 0., 240.)),
            ("face_b", rail(false, 105., 66., 275.)),
        ];
        assert_eq!(textured(&g, &lines, 0.5).unwrap().pieces.len(), 5);
        let mut unsupported = lines;
        unsupported[2].1.lo = 69.;
        unsupported[2].1.hi = 275.;
        unsupported[3].1.lo = 69.;
        assert!(
            textured(&g, &unsupported, 0.5).is_none(),
            "strong total coverage cannot certify a trace beyond both faces"
        );
        assert!(
            textured(&g, &lines[..3], 0.5).is_none(),
            "one-sided drawing line"
        );
        assert!(
            textured(&g, &lines[1..], 0.5).is_none(),
            "uncapped leading trace"
        );
        g[3].axis.lo += 12.;
        assert!(textured(&g, &lines, 0.5).is_none(), "aperture");
    }
}
