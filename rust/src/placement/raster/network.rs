//! Verify the whole survey before releasing a single measured interval.
//! Work in the frame of the printing, without resampling the source. Breaks
//! are witnesses for a course, never requests for extra wall material.
use super::{BandIndex, WallDecision, WallReason, WallStatus, is_raster};
use crate::{
    input::raster::{FRAME_RAILS, PdfRoute, RasterBand},
    model::{PageScan, Point},
    placement::PlacementExtent,
};
mod shells;

const SOLID: &str = "raster:trace:inclined-solid:";
const HOLLOW: &str = "raster:trace:inclined-outline:";
const LEVEL: &str = "raster:trace:outline:";

struct Course {
    axis: f64,
    thickness: f64,
    spans: Vec<usize>,
}

#[derive(Clone, Copy)]
struct Span {
    a: Point,
    b: Point,
    t: f64,
}

impl Span {
    fn limits(self, u: Point) -> [f64; 2] {
        let (a, b) = (u.dot(self.a), u.dot(self.b));
        [a.min(b), a.max(b)]
    }
}

/// Group opposite faces only when both ends agree with the measured axis.
/// A second parallel strip, an oblique crossing or an overlapping span
/// invalidates the survey rather than being absorbed into the nearest wall.
fn courses(runs: &[Span], u: Point, n: Point, width: f64) -> Option<Vec<Course>> {
    let mut rows = Vec::<Course>::new();
    for (i, s) in runs.iter().enumerate() {
        let v = (s.b - s.a).unit();
        if u.dot(v).abs() <= 0.005 {
            continue;
        }
        if n.dot(v).abs() > 0.005 {
            return None;
        }
        let axis = n.dot((s.a + s.b) * 0.5);
        let row = if let Some(r) = rows
            .iter_mut()
            .find(|r| (r.axis - axis).abs() <= 0.10 * s.t)
        {
            r
        } else {
            rows.push(Course {
                axis,
                thickness: s.t,
                spans: vec![],
            });
            rows.last_mut()?
        };
        if !(0.9..=1.1).contains(&(s.t / row.thickness))
            || [s.a, s.b]
                .iter()
                .any(|p| (n.dot(*p) - row.axis).abs() > 0.10 * s.t)
        {
            return None;
        }
        row.spans.push(i);
    }
    rows.sort_by(|a, b| a.axis.total_cmp(&b.axis));
    if !(2..=3).contains(&rows.len()) || rows.windows(2).any(|r| r[1].axis - r[0].axis < 4. * width)
    {
        return None;
    }
    for r in &mut rows {
        r.spans
            .sort_by(|&a, &b| runs[a].limits(u)[0].total_cmp(&runs[b].limits(u)[0]));
        for pair in r.spans.windows(2) {
            let gap = runs[pair[1]].limits(u)[0] - runs[pair[0]].limits(u)[1];
            if !(1.5..=24.).contains(&(gap / r.thickness)) {
                return None;
            }
        }
    }
    Some(rows)
}

fn limit(t: f64, px: f64) -> f64 {
    0.15 * t + px.min(0.05 * t) + 1e-9 * t
}

/// Trim a returning wall to the finite face, accounting for its own width
/// at a slightly imperfect right angle. A through run never grows to meet it.
fn seat(s: &mut Span, host: Span, start: bool, stem: bool, turn: bool, px: f64) -> Option<()> {
    let u = if start {
        (s.a - s.b).unit()
    } else {
        (s.b - s.a).unit()
    };
    let v = (host.b - host.a).unit();
    let p = if start { &mut s.a } else { &mut s.b };
    let sin = u.cross(v);
    if u.dot(v).abs() > 0.012 {
        return None;
    }
    let d = (host.a - *p).cross(v) / sin;
    let at = *p + u * d;
    let edge = (at - host.a).dot(v).min((host.b - at).dot(v));
    if d.abs() > limit(host.t, px)
        || (turn && edge.abs() > limit(s.t, px))
        || (!turn && edge < 0.55 * s.t)
    {
        return None;
    }
    let pad = if stem {
        (host.t + s.t * u.dot(v).abs()) * 0.5 / sin.abs()
    } else {
        // A fitted intersection is only known to the nearest sample.
        // Leave half a pixel on the inside of the supporting end.
        0.5 * px
    };
    *p = *p + u * (d - pad).min(0.);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(angle: f64) -> Vec<Span> {
        let v = Point::new(angle.cos(), angle.sin());
        let p = |x, y| Point::new(55., 65.) + v * x + Point::new(-v.y, v.x) * y;
        let span = |x, y, r, b| Span {
            a: p(x, y),
            b: p(r, b),
            t: 10.,
        };
        vec![
            span(0., 0., 85., 0.),
            span(160., 0., 410., 0.),
            span(0., 250., 180., 250.),
            span(270., 250., 410., 250.),
            span(0., 0., 0., 250.),
            span(410., 250., 410., 0.),
        ]
    }

    #[test]
    fn trims_only_inside_both_turns_and_keeps_the_breaks() {
        for angle in [0., 0.047, -0.069, std::f64::consts::FRAC_PI_2 + 0.01] {
            let spans = rectangle(angle);
            let placed = fit(&spans, Point::new(540., 420.), 0.2).unwrap();
            for (before, after) in spans.iter().zip(&placed) {
                let u = (before.b - before.a).unit();
                assert!((after.a - before.a).dot(u) >= -1e-8);
                assert!((after.b - before.b).dot(u) <= 1e-8);
                assert!((after.a - before.a).cross(u).abs() < 1e-8);
            }
            assert_eq!(placed[0].b, spans[0].b);
            assert_eq!(placed[1].a, spans[1].a);
            assert_eq!(placed[2].b, spans[2].b);
            assert_eq!(placed[3].a, spans[3].a);
        }
    }

    #[test]
    fn rejects_a_missing_seat_duplicate_incompatible_width_or_plain_frame() {
        let size = Point::new(560., 400.);
        let mut s = rectangle(0.);
        let ok = |v: &[Span]| fit(v, size, 0.2).is_some();
        s[0].a.x += 2.5;
        assert!(!ok(&s));
        s = rectangle(0.);
        s.push(s[0]);
        assert!(!ok(&s));
        s.pop();
        s[1].t = 7.;
        assert!(!ok(&s));
        s[1].t = 10.;
        s[0].b = s[1].b;
        s.remove(1);
        assert!(!ok(&s));
    }

    #[test]
    fn detached_short_insert_needs_an_independent_return() {
        let mut s = rectangle(0.);
        s.push(Span {
            a: Point::new(160., 65.),
            b: Point::new(187., 65.),
            t: 10.,
        });
        assert!(isolated_insert(6, &s));
        assert!(!isolated_insert(0, &s));
        s.push(Span {
            a: Point::new(170., 65.),
            b: Point::new(170., 170.),
            t: 10.,
        });
        assert!(!isolated_insert(6, &s));
    }

    #[test]
    fn measured_setback_does_not_close_or_discard_opposite_walls() {
        let mut s = rectangle(0.);
        let size = Point::new(560., 400.);
        s[4].a.y += 9.;
        assert!(fit(&s, size, 0.2).is_none());
        let placed = fit_survey(&s, size, 0.2, true).unwrap();
        assert_eq!(placed[4].a, s[4].a);
        assert_eq!(placed[1].a, s[1].a);
        s[4].a.y += 30.;
        assert!(fit_survey(&s, size, 0.2, true).is_none());
    }

    #[test]
    fn a_frame_cannot_be_replayed_against_a_pier_or_a_different_break() {
        use crate::input::raster::matching_rail_gap;
        let b = |lo, hi| RasterBand {
            start: Point::new(lo, 20.),
            end: Point::new(hi, 20.),
            thickness: 10.,
            width_pixels: 50.,
            boundary_coverage: [1., 1.],
            mean_luma: 31.,
            dark_fraction: 1.,
            hatch: None,
            face_source_ids: Default::default(),
        };
        let rail = |y| (Point::new(108., y), Point::new(192., y));
        let pair = [rail(17.), rail(20.)];
        let mut bands = vec![b(10., 100.), b(200., 280.)];
        assert_eq!(matching_rail_gap(&bands, pair), Some((0, 1)));
        for other in [
            rail(17.2),
            rail(27.),
            (Point::new(107., 20.), Point::new(192., 20.)),
        ] {
            assert!(matching_rail_gap(&bands, [pair[0], other]).is_none());
        }
        bands.push(b(130., 160.));
        assert!(matching_rail_gap(&bands, pair).is_none());
    }
}

#[cfg(test)]
fn fit(runs: &[Span], page_size: Point, px: f64) -> Option<Vec<Span>> {
    fit_survey(runs, page_size, px, false)
}

// A fully measured end set back from a support can be retained as a
// free end. Never let an inferred joint extend its physical footprint.
fn fit_survey(runs: &[Span], page_size: Point, px: f64, allow_free_end: bool) -> Option<Vec<Span>> {
    let mut width: f64 = 0.;
    let mut longest = 0.;
    let mut u = Point::default();
    for r in runs {
        let len = r.a.distance(r.b);
        if !len.is_finite() || !r.t.is_finite() || r.t <= 0. || len < 1.8 * r.t {
            return None;
        }
        width = width.max(r.t);
        if len > longest {
            u = (r.b - r.a).unit();
            longest = len;
        }
    }
    let v = Point::new(-u.y, u.x);
    let rows = courses(runs, u, v, width)?;
    let cols = courses(runs, v, u, width)?;
    // Each additional divider must have two independent T seats. With
    // dividers on both axes, the central crossing is ambiguous.
    if rows.len() + cols.len() > 5 {
        return None;
    }
    let mut placed = runs.to_vec();
    let mut interrupted = 0;
    let mut assigned = 0;
    let mut free_ends = 0;
    let sides = [
        cols.last()?.axis - cols.first()?.axis,
        rows.last()?.axis - rows.first()?.axis,
    ];
    let opposing = [&rows, &cols]
        .iter()
        .any(|set| set[0].spans.len() > 1 && set[set.len() - 1].spans.len() > 1);
    let padded =
        opposing && sides[0].min(sides[1]) >= 14. * width && sides[0].max(sides[1]) >= 24. * width;
    for (along, across, axis, host_direction) in [(&rows, &cols, u, true), (&cols, &rows, v, false)]
    {
        let lo = across.first()?;
        let hi = across.last()?;
        let size = hi.axis - lo.axis;
        let page_axis = axis.x.abs() * page_size.x + axis.y.abs() * page_size.y;
        if size < 12. * width || size < (if padded { 0.16 } else { 0.36 }) * page_axis {
            return None;
        }
        for (k, r) in along.iter().enumerate() {
            let outer = k == 0 || k + 1 == along.len();
            let min_t = if outer { 0.83 } else { 0.46 };
            if r.thickness < min_t * width {
                return None;
            }
            let mut covered = 0.;
            for &i in &r.spans {
                let [a, b] = runs[i].limits(axis);
                covered += b - a;
                assigned += 1;
            }
            if covered < 0.50 * size {
                return None;
            }
            if outer && r.spans.len() > 1 {
                interrupted += 1;
            }
            for (host, i, first) in [(lo, *r.spans.first()?, true), (hi, *r.spans.last()?, false)] {
                let mut candidates = host.spans.iter().filter(|&&j| {
                    let [a, b] = runs[j].limits(if host_direction { v } else { u });
                    a <= r.axis + limit(r.thickness, px) && r.axis <= b + limit(r.thickness, px)
                });
                let Some(&index) = candidates.next() else {
                    if allow_free_end
                        && opposing
                        && outer
                        && host.spans.iter().any(|&j| {
                            let [a, b] = runs[j].limits(if host_direction { v } else { u });
                            let setback = (a - r.axis).max(r.axis - b);
                            (0.5 * r.thickness..=1.6 * r.thickness).contains(&setback)
                        })
                    {
                        free_ends += 1;
                        continue;
                    }
                    return None;
                };
                let other = runs[index];
                if candidates.next().is_some() {
                    return None;
                }
                let start = ((runs[i].b - runs[i].a).dot(axis) > 0.) == first;
                if allow_free_end && opposing {
                    let [a, b] = runs[i].limits(axis);
                    let setback = if first { a - host.axis } else { host.axis - b };
                    if (0.5 * other.t..=1.6 * other.t).contains(&setback) {
                        free_ends += 1;
                        continue;
                    }
                }
                seat(
                    &mut placed[i],
                    other,
                    start,
                    !outer || !host_direction,
                    outer,
                    px,
                )?;
            }
        }
    }
    // Two voids on different sides distinguish interrupted walls from
    // a single notched frame. Never manufacture an opening classification.
    (assigned == runs.len() && interrupted >= 2 && free_ends <= 2).then_some(placed)
}

fn isolated_insert(i: usize, runs: &[Span]) -> bool {
    let r = runs[i];
    let len = r.a.distance(r.b);
    if len >= 4. * r.t {
        return false;
    }
    let u = (r.b - r.a).unit();
    let mut sides = [false; 2];
    for (j, q) in runs.iter().enumerate() {
        if i == j {
            continue;
        }
        let v = (q.b - q.a).unit();
        if u.dot(v).abs() < 0.01 {
            for p in [q.a, q.b] {
                let x = (p - r.a).dot(u);
                if x >= -0.2 * q.t && x <= len + 0.2 * q.t && (p - r.a).cross(u).abs() <= 0.55 * r.t
                {
                    return false;
                }
            }
        } else if u.cross(v).abs() < 0.01 && (q.a - r.a).cross(u).abs() <= 0.15 * r.t {
            let [a, b] = q.limits(u);
            sides[0] |= b < r.a.dot(u);
            sides[1] |= a > r.b.dot(u);
        }
    }
    sides == [true, true]
}

fn supported(b: &RasterBand, prefix: &str) -> bool {
    b.hatch.is_none()
        && b.width_pixels >= 10.
        && b.boundary_coverage.iter().all(|&v| v >= 0.94)
        && b.face_source_ids.iter().all(|id| id.starts_with(prefix))
        && if prefix == SOLID {
            b.dark_fraction == 1. && b.mean_luma <= 100.
        } else {
            b.dark_fraction <= 0.04 && b.mean_luma >= 230.
        }
}

pub(crate) fn recover(page: &PageScan, ds: &mut [WallDecision], revision: u8) {
    let Some(info) = page.pdf_input.as_ref() else {
        return;
    };
    let current = revision >= 80;
    let mixed = revision >= 84 && info.route == PdfRoute::Mixed;
    if !(mixed || info.route == PdfRoute::Raster && info.vector_primitive_count == 0)
        || !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || !(6..=64).contains(&ds.len())
        || ds.len() != page.walls.len()
        || ds.len() != info.bands.len()
        || !FRAME_RAILS
            .iter()
            .all(|id| info.raster_source_ids.iter().any(|s| s == id))
        || !page.openings.is_empty()
        || !page.objects.is_empty()
        || page.withheld_walls.iter().flatten().next().is_some()
    {
        return;
    }
    let Some(prefix) = [SOLID, HOLLOW, LEVEL]
        .into_iter()
        .find(|p| info.bands[0].face_source_ids[0].starts_with(p))
    else {
        return;
    };
    let index = BandIndex::new(info);
    if mixed && (prefix != LEVEL || !info.raster_parallel_strips.is_empty()) {
        return;
    }
    let mut ids = FRAME_RAILS.map(str::to_owned).to_vec();
    let mut runs = vec![];
    for (w, d) in page.walls.iter().zip(ds.iter()) {
        if w.id != d.wall_id
            || !is_raster(w)
            || w.source_ids.len() != 2
            || w.curve.is_some()
            || d.status != WallStatus::Review
            || d.reason != WallReason::RasterFacesNeedReview
            || d.placement_extent.is_some()
            || !d.opening_ids.is_empty()
        {
            return;
        }
        let Some(b) = index.get(w) else { return };
        if b.start != w.start
            || b.end != w.end
            || b.thickness != w.thickness
            || !supported(b, prefix)
        {
            return;
        }
        ids.extend(b.face_source_ids.iter().cloned());
        runs.push(Span {
            a: w.start,
            b: w.end,
            t: w.thickness,
        });
    }
    ids.sort();
    ids.dedup();
    if ids.len() != 2 * runs.len() + FRAME_RAILS.len() {
        return;
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    let size = Point::new(page.width, page.height);
    let mut selected = vec![true; runs.len()];
    let Some(placed) = fit_survey(&runs, size, px, current && prefix == SOLID).or_else(|| {
        if revision < 84 || prefix == SOLID {
            return None;
        }
        let verified = shells::verified_breaks(page)?;
        let (placed, accepted) = shells::fit(&runs, size, px, &verified)?;
        selected = accepted;
        Some(placed)
    }) else {
        return;
    };
    // An unframed inner outline is neither a support for an outer turn
    // nor part of the material network. Preserve its review decision.
    if selected.contains(&false) {
        ids.retain(|id| {
            !page
                .walls
                .iter()
                .zip(&selected)
                .any(|(w, &included)| !included && w.source_ids.contains(id))
        });
    }
    for (i, ((w, d), s)) in page.walls.iter().zip(ds).zip(placed).enumerate() {
        // A small detached piece between two breaks can be a connector
        // plate. It does not invalidate either independently seated flank.
        if !selected[i] || current && isolated_insert(i, &runs) {
            continue;
        }
        d.status = WallStatus::Ready;
        d.reason = WallReason::SourceBoundedRasterNetwork;
        d.support_source_ids.clone_from(&ids);
        if w.start != s.a || w.end != s.b {
            d.placement_extent = Some(PlacementExtent {
                start: s.a,
                end: s.b,
                thickness: Some(s.t),
                source_ids: ids.clone(),
            });
        }
    }
}
