//! Dark pixel courses retained as exact subspans of paired measurements.
//! A shared face supplies context only. Never propagate material over a gap.
use super::isolated_course::{occupied, overlap, rect};
use super::{BandIndex, PageScan, WallDecision, WallReason, WallStatus, is_raster};
use crate::{
    model::{Point, Shape, Wall},
    placement::PlacementExtent,
};
use std::collections::HashMap;

const EPS: f64 = 1e-6;
type Faces<'a> = HashMap<&'a str, (Point, Point)>;

#[derive(Clone, Copy)]
struct Run {
    id: usize,
    v: bool,
    lo: f64,
    hi: f64,
    c: f64,
    t: f64,
    ready: bool,
    uninterrupted: bool,
}
impl Run {
    fn length(self) -> f64 {
        self.hi - self.lo
    }
    fn point(self, x: f64) -> Point {
        if self.v {
            Point::new(self.c, x)
        } else {
            Point::new(x, self.c)
        }
    }
    fn shares(self, other: Self, walls: &[Wall]) -> bool {
        walls[self.id]
            .source_ids
            .iter()
            .any(|id| walls[other.id].source_ids.contains(id))
    }
    fn cross(self, other: Self) -> bool {
        self.v != other.v && other.c >= self.lo && other.c <= self.hi
    }
    fn reaches(self, walls: &[Wall], faces: &Faces<'_>, at: f64, px: f64) -> bool {
        walls[self.id].source_ids.iter().any(|s| {
            let Some(&(a, b)) = faces.get(s.as_str()) else {
                return false;
            };
            let [x, y] = if self.v { [a.y, b.y] } else { [a.x, b.x] };
            x.min(y) <= at + px && x.max(y) >= at - px
        })
    }
}

fn runs(page: &PageScan, ds: &[WallDecision], directed: bool) -> Vec<Run> {
    let Some(input) = &page.pdf_input else {
        return vec![];
    };
    let bands = BandIndex::new(input);
    page.walls
        .iter()
        .zip(ds)
        .enumerate()
        .filter_map(|(id, (w, d))| {
            if !is_raster(w)
                || w.id != d.wall_id
                || d.placement_extent.is_some()
                || !d.opening_ids.is_empty()
                || w.curve.is_some()
                || w.source_ids.len() != 2
                || w.source_ids.iter().any(|s| !s.starts_with("raster:face:"))
                || !(d.status == WallStatus::Ready
                    && d.reason == WallReason::ConnectedRasterMaterialFaces
                    || d.status == WallStatus::Review
                        && d.reason == WallReason::RasterFacesNeedReview)
            {
                return None;
            }
            let b = bands.get(w)?;
            if b.start != w.start
                || b.end != w.end
                || b.hatch.is_some()
                || b.width_pixels < 10.
                || b.mean_luma > 8.
                || b.dark_fraction < 0.99
                || b.boundary_coverage.iter().any(|&v| v < 0.97)
            {
                return None;
            }
            let v = w.start.x == w.end.x;
            let [lo, hi, c] = if v {
                [w.start.y, w.end.y, w.start.x]
            } else {
                [w.start.x, w.end.x, w.start.y]
            };
            // All interval operations use ascending coordinates. The
            // measured source retains its original travel direction.
            let (lo, hi) = if directed && hi < lo {
                (hi, lo)
            } else {
                (lo, hi)
            };
            (hi - lo >= 3. * w.thickness).then_some(Run {
                id,
                v,
                lo,
                hi,
                c,
                t: w.thickness,
                ready: d.status == WallStatus::Ready,
                uninterrupted: b.dark_fraction >= 1. - EPS
                    && b.boundary_coverage.iter().all(|&v| v >= 1. - EPS),
            })
        })
        .collect()
}

// One uninterrupted party wall with two balanced, separated piers at
// BOTH ends. The paired piers must have one common measured raster face
// at each end. An independent thick cross-wall is required at midspan.
fn spine(w: Run, all: &[Run], walls: &[Wall], faces: &Faces<'_>, px: f64) -> Option<Vec<Run>> {
    if !w.uninterrupted || w.length() < 48. * w.t {
        return None;
    }
    let cross = |r: Run| w.cross(r) && (0.75..=1.25).contains(&(r.t / w.t));
    let mut proof = vec![w];
    for end in [w.lo, w.hi] {
        let mut piers = all.iter().copied().filter(|&r| {
            cross(r)
                && (end - r.c).abs() <= 0.6 * r.t
                && r.length() >= 6. * r.t
                && ((w.c - r.hi).max(r.lo - w.c) / w.t >= 4.)
                && (w.c - r.hi).max(r.lo - w.c) <= 12. * w.t
        });
        let a = piers.next()?;
        let b = piers.next()?;
        if piers.next().is_some()
            || !a.shares(b, walls)
            || !a.reaches(walls, faces, w.c, px)
            || (a.hi < w.c) == (b.hi < w.c)
            || (a.lo + b.hi - 2. * w.c).abs() > w.t * 0.3
            || (b.lo + a.hi - 2. * w.c).abs() > w.t * 0.3
        {
            return None;
        }
        proof.extend([a, b]);
    }
    let middle = all.iter().copied().find(|&r| {
        cross(r)
            && (r.c - (w.lo + w.hi) * 0.5).abs() <= w.t
            && (w.c - r.hi).max(r.lo - w.c).abs() <= 4. * w.t
            && r.length() >= 3.5 * r.t
            && r.reaches(walls, faces, w.c, px)
    })?;
    proof.push(middle);
    Some(proof)
}

// A complete side course has equal-width end piers, a common face across
// two matched apertures and a different paired transverse return. Each end
// intersects a source rail carrying independently Ready wall material.
fn course(
    w: Run,
    all: &[Run],
    walls: &[Wall],
    faces: &Faces<'_>,
    px: f64,
) -> Option<(Vec<Run>, Vec<Run>)> {
    if !w.uninterrupted || w.length() < 24. * w.t {
        return None;
    }
    let mut pieces = vec![w];
    let mut anchors = vec![];
    let mut gaps = [0.; 2];
    for (side, gap) in gaps.iter_mut().enumerate() {
        let mut piers = all.iter().copied().filter(|&p| {
            let g = if side == 0 { w.lo - p.hi } else { p.lo - w.hi };
            !p.ready
                && p.uninterrupted
                && p.v == w.v
                && (p.c - w.c).abs() < px
                && (p.t - w.t).abs() < px
                && p.shares(w, walls)
                && (4. ..=10.).contains(&(g / w.t))
                && p.length() >= 4. * w.t
        });
        let mut p = piers.next()?;
        if piers.next().is_some() {
            return None;
        }
        *gap = if side == 0 { w.lo - p.hi } else { p.lo - w.hi };
        let end = if side == 0 { p.lo } else { p.hi };
        let distance = |r: Run| (w.c - r.hi).max(r.lo - w.c);
        let anchor = all
            .iter()
            .copied()
            .filter(|r| {
                r.ready
                    && r.v != w.v
                    && (r.t - w.t).abs() <= px * 2.
                    && (r.c - end).abs() <= r.t * 0.5 + px
                    && distance(*r) <= 1.5 * w.length()
                    && r.reaches(walls, faces, w.c, px)
            })
            .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))?;
        // Trim a corner already owned by the perpendicular material.
        if anchor.lo <= w.c && anchor.hi >= w.c {
            if side == 0 {
                p.lo = p.lo.max(anchor.c + 0.5 * anchor.t)
            } else {
                p.hi = p.hi.min(anchor.c - 0.5 * anchor.t)
            }
        }
        anchors.push(anchor);
        pieces.push(p);
    }
    if (gaps[0] - gaps[1]).abs() > 3. * px
        || !pieces[1].shares(pieces[2], walls)
        || !anchors.iter().any(|a| a.lo <= w.c && a.hi >= w.c)
    {
        return None;
    }
    let arm = all.iter().copied().find(|r| {
        !r.ready
            && w.cross(*r)
            && (r.c - w.lo).min(w.hi - r.c) > 6. * w.t
            && r.length() >= 15. * r.t
            && (0.45..0.85).contains(&(r.t / w.t))
            && ((w.c - r.hi).max(r.lo - w.c) + w.t * 0.5).abs() <= px
    })?;
    // A short divider between title cells can produce two black turns.
    // Require a separate, matching long side of the same building, with
    // both transverse source rails continuing to its location.
    let opposed = all.iter().copied().find(|other| {
        other.uninterrupted
            && other.v == w.v
            && (other.t - w.t).abs() <= px
            && (other.lo - w.lo).abs() <= 2. * px
            && (other.hi - w.hi).abs() <= 2. * px
            && (other.c - w.c).abs() >= 24. * w.t
            && anchors.iter().all(|r| r.reaches(walls, faces, other.c, px))
    })?;
    // A narrower return might back a counter. Use only its T contact
    // for context and leave its actual height and placement unresolved.
    anchors.push(arm);
    anchors.push(opposed);
    Some((pieces, anchors))
}

// Repeated L ends of paired bays. Both members of the second return
// must already be placed, and the second jamb after the interruption
// must be on its same source face. Never mirror or synthesize material.
fn paired_return(
    w: Run,
    all: &[Run],
    walls: &[Wall],
    faces: &Faces<'_>,
    px: f64,
) -> Option<(Vec<Run>, Vec<Run>)> {
    if w.length() < 24. * w.t {
        return None;
    }
    let gauge = |r: Run| (r.t - w.t).abs() <= px;
    let mut opposed = all.iter().copied().filter(|&r| {
        r.ready
            && r.v == w.v
            && gauge(r)
            && (w.lo - r.lo).abs() <= px
            && (w.hi - r.hi).abs() <= px
            && (w.c - r.c).abs() >= 20. * w.t
    });
    let other = opposed.next()?;
    if opposed.next().is_some() {
        return None;
    }
    let mut bases = all.iter().copied().filter(|&r| {
        !r.ready
            && gauge(r)
            && w.cross(r)
            && r.length() >= 12. * w.t
            && r.lo < w.c
            && r.hi > w.c
            && ((r.c - w.lo).min(w.hi - r.c) - r.t * 0.5).abs() <= px
            && (w.c - r.lo).min(r.hi - w.c) >= w.t
            && (w.c - r.lo).min(r.hi - w.c) <= 3. * w.t
    });
    let base = bases.next()?;
    if bases.next().is_some() {
        return None;
    }
    let pair = all.iter().copied().find(|&r| {
        r.ready
            && gauge(r)
            && base.shares(r, walls)
            && r.v == base.v
            && (r.c - base.c).abs() <= px
            && (r.lo + base.hi - other.c - w.c).abs() <= 0.6 * w.t
            && (r.hi + base.lo - other.c - w.c).abs() <= 0.6 * w.t
            && (r.lo - base.hi).max(base.lo - r.hi) >= 4. * w.t
            && r.lo < other.c
            && r.hi > other.c
    })?;
    let low = base.c - w.lo < w.hi - base.c;
    let jamb = all.iter().copied().find(|&r| {
        let gap = if low { r.lo - w.hi } else { w.lo - r.hi };
        r.ready
            && r.v == w.v
            && gauge(r)
            && (r.c - other.c).abs() <= px
            && r.shares(other, walls)
            && (4. ..=12.).contains(&(gap / w.t))
    })?;
    let beyond = if low { jamb.lo + w.t } else { jamb.hi - w.t };
    if !w.reaches(walls, faces, beyond, px) {
        return None;
    }
    let mut trimmed = w;
    if low {
        trimmed.lo = base.c + base.t * 0.5
    } else {
        trimmed.hi = base.c - base.t * 0.5
    }
    Some((vec![trimmed, base], vec![other, pair, jamb]))
}

pub(crate) fn select(page: &PageScan, ds: &mut [WallDecision], directed: bool) {
    let Some(info) = page.pdf_input.as_ref() else {
        return;
    };
    if !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || page.walls.len() > 1024
        || ds.len() != page.walls.len()
        || !page.objects.is_empty()
        || page
            .withheld_walls
            .iter()
            .flatten()
            .any(|w| w.furniture_outline.is_some())
    {
        return;
    }
    let all = runs(page, ds, directed);
    if all.len() < 5
        || !all
            .iter()
            .any(|r| !r.ready && r.length() >= (0.2 * page.width.min(page.height)).max(24. * r.t))
    {
        return;
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    let walls = &page.walls;
    let faces: Faces = page
        .primitives
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Line { start, end } if p.id.starts_with("raster:face:") => {
                Some((p.id.as_str(), (start, end)))
            }
            _ => None,
        })
        .collect();
    let mut blocked = occupied(page, ds);
    for w in all
        .iter()
        .copied()
        .filter(|r| !r.ready && r.length() >= 0.2 * page.width.min(page.height))
    {
        let (parts, evidence) = if let Some(proof) = spine(w, &all, walls, &faces, px) {
            (vec![w], proof)
        } else if let Some((parts, proof)) = course(w, &all, walls, &faces, px) {
            (parts, proof)
        } else if let Some((parts, proof)) = paired_return(w, &all, walls, &faces, px) {
            (parts, proof)
        } else {
            continue;
        };
        let mut bodies = vec![];
        if !parts.iter().all(|&r| {
            let Some(body) = rect(r.point(r.lo), r.point(r.hi), r.t) else {
                return false;
            };
            if ds[r.id].status != WallStatus::Review
                || blocked
                    .iter()
                    .chain(&bodies)
                    .any(|&x| overlap(body, x, EPS))
            {
                return false;
            }
            bodies.push(body);
            true
        }) {
            continue;
        }
        blocked.extend(bodies);
        let mut sources = parts
            .iter()
            .chain(&evidence)
            .flat_map(|r| walls[r.id].source_ids.iter().cloned())
            .collect::<Vec<_>>();
        sources.sort();
        sources.dedup();
        for r in &parts {
            let x = &walls[r.id];
            let d = &mut ds[r.id];
            d.status = WallStatus::Ready;
            d.reason = WallReason::SourceBoundedRasterSupport;
            d.support_source_ids.clone_from(&sources);
            let (start, end) = if directed && (x.start.x > x.end.x || x.start.y > x.end.y) {
                (r.point(r.hi), r.point(r.lo))
            } else {
                (r.point(r.lo), r.point(r.hi))
            };
            if start != x.start || end != x.end {
                d.placement_extent = Some(PlacementExtent {
                    start,
                    end,
                    thickness: Some(x.thickness),
                    source_ids: sources.clone(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyEvidence;
    fn run(id: usize, v: bool, lo: f64, hi: f64, c: f64, t: f64, ready: bool) -> Run {
        Run {
            id,
            v,
            lo,
            hi,
            c,
            t,
            ready,
            uninterrupted: true,
        }
    }
    fn walls(runs: &[Run], names: &[&str]) -> Vec<Wall> {
        runs.iter()
            .zip(names)
            .map(|(r, id)| Wall {
                id: format!("pixel-band:1:{}", r.id),
                start: r.point(r.lo),
                end: r.point(r.hi),
                thickness: r.t,
                page: 1,
                curve: None,
                source_ids: vec![id.to_string(), format!("other-{}", r.id)],
                requires_review: true,
                body: BodyEvidence::ParallelFaces,
            })
            .collect()
    }
    #[test]
    fn trims_the_owned_corner_only_and_keeps_both_apertures() {
        let runs = [
            run(0, true, 100., 400., 60., 10., false),
            run(1, true, 0., 40., 60., 10., false),
            run(2, true, 460., 500., 60., 10., false),
            run(3, false, 55., 155., 5., 10., true),
            run(4, false, 200., 300., 495., 10., true),
            run(5, false, 55., 180., 215., 6., false),
            run(6, true, 100., 400., 440., 10., false),
        ];
        let walls = walls(
            &runs,
            &[
                "side", "side", "side", "top", "bottom", "return", "opposite",
            ],
        );
        let mut faces = Faces::from([
            ("top", (Point::new(55., 0.), Point::new(445., 0.))),
            ("bottom", (Point::new(55., 500.), Point::new(445., 500.))),
        ]);
        let prove = |r: &[Run], f: &Faces<'_>| course(r[0], r, &walls, f, 0.5);
        let (pieces, _) = prove(&runs, &faces).unwrap();
        assert_eq!(
            pieces.iter().map(|p| (p.lo, p.hi)).collect::<Vec<_>>(),
            [(100., 400.), (10., 40.), (460., 500.)]
        );
        let mut possible_glazing = runs;
        possible_glazing[0].uninterrupted = false;
        assert!(prove(&possible_glazing, &faces).is_none());
        let mut skewed = runs;
        skewed[2].lo -= 8.;
        assert!(prove(&skewed, &faces).is_none());
        assert!(prove(&runs[..6], &faces).is_none(), "no opposite wall");
        let mut elevation = runs;
        elevation[5].c = 2.;
        assert!(prove(&elevation, &faces).is_none(), "missing internal T");
        faces.remove("top");
        assert!(prove(&runs, &faces).is_none(), "detached title cells");
    }

    #[test]
    fn paired_bay_requires_real_stock_and_an_independent_far_jamb() {
        let mut r = [
            run(0, true, 0., 300., 90., 10., false),
            run(1, false, 75., 230., 5., 10., false),
            run(2, true, 0., 300., 490., 10., true),
            run(3, false, 350., 505., 5., 10., true),
            run(4, true, 360., 440., 490., 10., true),
        ];
        let walls = walls(
            &r,
            &["observed", "common", "opposite", "common", "opposite"],
        );
        let mut faces = Faces::from([("observed", (Point::new(85., 0.), Point::new(85., 420.)))]);
        let prove = |rs: &[Run], f: &Faces<'_>| paired_return(rs[0], rs, &walls, f, 0.5);
        let (pieces, _) = prove(&r, &faces).unwrap();
        assert_eq!((pieces[0].lo, pieces[0].hi), (10., 300.));
        assert!(prove(&r[..4], &faces).is_none());
        r[2].hi -= 4.;
        assert!(prove(&r, &faces).is_none());
        r[2].hi += 4.;
        faces.clear();
        assert!(prove(&r, &faces).is_none());
    }

    #[test]
    fn interrupted_or_detached_grid_cannot_masquerade_as_a_spine() {
        let mut r = [
            run(0, true, 0., 600., 250., 10., false),
            run(1, false, 110., 180., 5., 10., false),
            run(2, false, 320., 390., 5., 10., false),
            run(3, false, 110., 180., 595., 10., false),
            run(4, false, 320., 390., 595., 10., false),
            run(5, false, 270., 310., 300., 10., false),
        ];
        let walls = walls(&r, &["spine", "top", "top", "bottom", "bottom", "cross"]);
        let rail = |y| (Point::new(110., y), Point::new(390., y));
        let mut faces = Faces::from([
            ("top", rail(0.)),
            ("cross", rail(305.)),
            ("bottom", rail(600.)),
        ]);
        assert!(spine(r[0], &r, &walls, &faces, 0.5).is_some());
        r[0].uninterrupted = false;
        assert!(spine(r[0], &r, &walls, &faces, 0.5).is_none());
        r[0].uninterrupted = true;
        r[4].lo += 12.;
        assert!(spine(r[0], &r, &walls, &faces, 0.5).is_none());
        r[4].lo -= 12.;
        faces.remove("cross");
        assert!(spine(r[0], &r, &walls, &faces, 0.5).is_none());
    }
}
