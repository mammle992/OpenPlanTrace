//! Follow two ink transitions simultaneously in the source raster. An
//! assembly supplies one orthogonal frame, without rotating the bitmap.
//! Each emitted strip must then pass a separate full-resolution ink test.
use super::super::residual_hatch::Pixels;
use super::{MAX_FACES, Point, Primitive, RasterBand, Ribbon, Shape};
use crate::input::raster::{MAX_INCLINED_SLOPE, measured_axis_allowed};

struct Run {
    track: Ribbon,
    slope: f64,
    width: f64,
}

impl Run {
    fn fit(mut track: Ribbon) -> Option<Self> {
        track.trim_caps();
        let n = track.edges.len();
        let w = track.width();
        if n < 2 * w {
            return None;
        }
        // Remove end-cap bleed from the direction estimate. Fit the whole
        // series of pixel steps, rather than the two terminal samples.
        let m = w.div_ceil(5);
        let center = (n - 1) as f64 * 0.5;
        let mut xy = 0.;
        let mut xx = 0.;
        let mut mid = 0.;
        let mut width = 0.;
        for i in m..n - m {
            let x = i as f64 - center;
            xx += x * x;
            xy += x * track.mid(i);
            mid += track.mid(i);
            width += (track.edges[i][1] - track.edges[i][0]) as f64;
        }
        let slope = xy / xx;
        mid /= (n - 2 * m) as f64;
        width /= (n - 2 * m) as f64;
        if slope.abs() > MAX_INCLINED_SLOPE
            || (m..n - m).any(|i| {
                let [a, b] = track.edges[i];
                ((b - a) as f64 - width).abs() > (0.08 * width).max(3.5)
                    || (track.mid(i) - mid - slope * (i as f64 - center)).abs()
                        > (0.04 * width).max(2.)
            })
        {
            return None;
        }
        let slope = if track.vertical { -slope } else { slope };
        Some(Self {
            track,
            slope,
            width,
        })
    }
}

fn runs(p: &Pixels<'_>, vertical: bool, out: &mut Vec<Run>) -> Option<()> {
    let size = p.width.min(p.height);
    let (along, across) = if vertical {
        (p.height, p.width)
    } else {
        (p.width, p.height)
    };
    let min = (size / 95).max(12);
    let max = size / 14;
    let mut active: Vec<Ribbon> = vec![];
    let mut next = vec![];
    let mut remaining = 65_536usize;
    for t in 0..=along {
        let dark = |s: usize| p.ink[p.index(vertical, t, s)];
        let mut s = 0;
        while t < along && s < across {
            if !dark(s) {
                s += 1;
                continue;
            }
            let a = s;
            while s < across && dark(s) {
                s += 1;
            }
            if a < 2 || s + 2 > across || !(min..=max).contains(&(s - a)) {
                continue;
            }
            remaining = remaining.checked_sub(1)?;
            if next.len() >= 48 {
                return None;
            }
            let mut r = if let Some(k) = active.iter().position(|r| {
                let [x, y] = r.edges[r.edges.len() - 1];
                a.abs_diff(x) <= 4 && s.abs_diff(y) <= 4
            }) {
                active.swap_remove(k)
            } else {
                Ribbon {
                    vertical,
                    first: t,
                    edges: vec![],
                }
            };
            r.edges.push([a, s]);
            next.push(r);
        }
        for r in active.drain(..) {
            if r.edges.len() >= r.width() * 2
                && let Some(run) = Run::fit(r)
            {
                out.push(run);
                if out.len() > 32 {
                    return None;
                }
            }
        }
        std::mem::swap(&mut next, &mut active);
    }
    Some(())
}

#[derive(Clone, Copy)]
struct Piece {
    lo: f64,
    hi: f64,
    axis: f64,
    width: f64,
    coverage: [f64; 2],
}

struct Course {
    axis: f64,
    width: f64,
    pieces: Vec<Piece>,
}

// Transform the observed transitions to coordinates along and across the
// fitted direction. Compare the edges at their own sample stations.
fn courses(group: &[Run], v: bool, u: Point, n: Point) -> Option<Vec<Course>> {
    let mut pieces = vec![];
    for run in group.iter().filter(|r| r.track.vertical == v) {
        let r = &run.track;
        let at = |t: f64, s: f64| {
            if v {
                Point::new(s, t)
            } else {
                Point::new(t, s)
            }
        };
        let count = r.edges.len();
        let width = run.width * at(0., 1.).dot(n);
        let skip = r.width().div_ceil(5);
        let range = skip..count - skip;
        let axis = range
            .clone()
            .map(|i| at((r.first + i) as f64 + 0.5, r.mid(i)).dot(n))
            .sum::<f64>()
            / range.len() as f64;
        let coverage = [0, 1].map(|j| {
            let target = axis + (j as f64 - 0.5) * width;
            range
                .clone()
                .filter(|&i| {
                    let pt = at((r.first + i) as f64 + 0.5, r.edges[i][j] as f64);
                    (pt.dot(n) - target).abs() <= 2.25f64.max(0.05 * width)
                })
                .count() as f64
                / range.len() as f64
        });
        if coverage.iter().any(|&c| c < 0.94) {
            return None;
        }
        pieces.push(Piece {
            lo: at(r.first as f64, r.mid(0)).dot(u),
            hi: at((r.first + count) as f64, r.mid(count - 1)).dot(u),
            axis,
            width,
            coverage,
        });
    }
    pieces.sort_by(|a, b| a.axis.total_cmp(&b.axis));
    let mut rows: Vec<Course> = vec![];
    for piece in pieces {
        if let Some(last) = rows.last_mut()
            && (last.axis - piece.axis).abs() <= 0.06 * last.width
        {
            if (last.width - piece.width).abs() > 0.08 * last.width {
                return None;
            }
            last.pieces.push(piece);
        } else {
            rows.push(Course {
                axis: piece.axis,
                width: piece.width,
                pieces: vec![piece],
            });
        }
    }
    if !(2..=3).contains(&rows.len()) {
        return None;
    }
    for row in &mut rows {
        row.pieces.sort_by(|a, b| a.lo.total_cmp(&b.lo));
        let weight = row.pieces.iter().map(|s| s.hi - s.lo).sum::<f64>();
        row.axis = row
            .pieces
            .iter()
            .map(|s| s.axis * (s.hi - s.lo))
            .sum::<f64>()
            / weight;
        row.width = row
            .pieces
            .iter()
            .map(|s| s.width)
            .fold(f64::INFINITY, f64::min);
    }
    if rows
        .windows(2)
        .any(|w| w[1].axis - w[0].axis < 4. * w[0].width.max(w[1].width))
    {
        return None;
    }
    Some(rows)
}

// Verify the entire oriented rectangle on the original pixel grid.
// Reject single-pixel erasures too. No inpainting or inferred fill.
fn support(p: &Pixels<'_>, a: Point, b: Point, half: f64, budget: &mut usize) -> Option<f64> {
    let d = (b - a).unit();
    let extent = a.distance(b);
    let l = Point::new(
        a.x.min(b.x) - half * d.y.abs(),
        a.y.min(b.y) - half * d.x.abs(),
    );
    let h = Point::new(
        a.x.max(b.x) + half * d.y.abs(),
        a.y.max(b.y) + half * d.x.abs(),
    );
    if l.x < 1. || l.y < 1. || h.x >= (p.width - 1) as f64 || h.y >= (p.height - 1) as f64 {
        return None;
    }
    let xs = l.x.floor() as usize..h.x.ceil() as usize;
    let ys = l.y.floor() as usize..h.y.ceil() as usize;
    *budget = budget.checked_sub(xs.len() * ys.len())?;
    let (mut gray, mut count) = (0usize, 0usize);
    for y in ys {
        for x in xs.clone() {
            let q = Point::new(x as f64 + 0.5, y as f64 + 0.5) - a;
            if q.cross(d).abs() <= half && (0. ..=extent).contains(&q.dot(d)) {
                let idx = y * p.width + x;
                if !p.ink[idx] {
                    return None;
                }
                gray += p.luma[idx] as usize;
                count += 1;
            }
        }
    }
    let mean = gray as f64 / count as f64;
    (mean <= 100.).then_some(mean)
}

// A raster edge is quantized by the sampling grid. A percentage-only
// margin needlessly removes material on a broad wall and can consume
// most of a thin divider. Allow a wider measurement only after verifying
// the complete enlarged rectangle. A less regular face can retain the
// original conservative inset if the first pass fails at its fringe.
fn measured_core(
    p: &Pixels<'_>,
    a: Point,
    b: Point,
    width: f64,
    budget: &mut usize,
) -> Option<(f64, f64)> {
    let inset = (0.045 * width).clamp(1.25, 2.1);
    let conservative = (0.045 * width).max(2.35);
    for pad in [inset, conservative] {
        let half = 0.5 * width - pad;
        if half * 2. < 0.75 * width {
            return None;
        }
        if let Some(mean) = support(p, a, b, half, budget) {
            return Some((half * 2., mean));
        }
    }
    None
}

type Observation = (Point, Point, f64, [f64; 2], f64);

fn assembly(p: &Pixels<'_>, tracks: &[Run], allow_free_end: bool) -> Option<Vec<Observation>> {
    if tracks.len() < 5 {
        return None;
    }
    let weight = |r: &Run| (r.track.edges.len() as f64).powi(2);
    let slope = tracks.iter().map(|r| r.slope * weight(r)).sum::<f64>()
        / tracks.iter().map(weight).sum::<f64>();
    if tracks.iter().any(|r| (r.slope - slope).abs() > 0.012) {
        return None;
    }
    let x = Point::new(1., slope).unit();
    let y = Point::new(-x.y, x.x);
    let rows = courses(tracks, false, x, y)?;
    let cols = courses(tracks, true, y, x)?;
    if rows.len() + cols.len() > 5 {
        return None;
    }
    let mut out = vec![];
    let mut breaks = 0;
    let mut detached = 0;
    let mut opposing = false;
    let mut padded = false;
    let mut shortest = f64::INFINITY;
    let mut longest = 0f64;
    let mut budget = 12_000_000usize;
    let thick = rows[0].width;
    for (along, across, u, n, size) in [
        (&rows, &cols, x, y, p.width),
        (&cols, &rows, y, x, p.height),
    ] {
        let low = &across[0];
        let high = across.last()?;
        let span = high.axis - low.axis;
        // A compact cabinet or symbol is not a shell. Both independent
        // directions must cover substantial page and wall-relative spans.
        if span < 0.16 * size as f64 || span < 12. * thick {
            return None;
        }
        padded |= span < 0.38 * size as f64;
        shortest = shortest.min(span);
        longest = longest.max(span);
        let mut interrupted_sides = 0;
        for (i, row) in along.iter().enumerate() {
            let outside = i == 0 || i + 1 == along.len();
            let minimum = if outside { 0.9 } else { 0.50 };
            if !(minimum..=1.10).contains(&(row.width / thick)) {
                return None;
            }
            let tol = (row.width * 0.18).max(4.);
            let mut pieces = row.pieces.clone();
            // A stem next to an erased joint starts at its own cap. Only
            // extend to an intersection if the full dark-core test succeeds.
            let first = pieces.first_mut()?;
            let start = first.lo - low.axis - 0.5 * low.width;
            if start.abs() <= tol && (!allow_free_end || start <= 0.5) {
                first.lo = low.axis + if outside { 0.065 * low.width } else { 0. };
            } else if allow_free_end && start > 0.5 && start <= low.width {
                first.lo += 3.;
                detached += 1;
            } else {
                return None;
            }
            let last = pieces.last_mut()?;
            let end = high.axis - last.hi - 0.5 * high.width;
            if end.abs() <= tol && (!allow_free_end || end <= 0.5) {
                last.hi = high.axis - if outside { 0.065 * high.width } else { 0. };
            } else if allow_free_end && end > 0.5 && end <= high.width {
                last.hi -= 3.;
                detached += 1;
            } else {
                return None;
            }
            // At a T the crossing strip consumed the transverse stations.
            // Only merge the two observed halves around an independently
            // found divider, with its width and position both reproduced.
            if across.len() == 3 {
                let d = &across[1];
                let k = pieces.windows(2).position(|q| {
                    (q[0].hi - d.axis + 0.5 * d.width).abs() <= tol
                        && (q[1].lo - d.axis - 0.5 * d.width).abs() <= tol
                });
                if k.is_none()
                    && allow_free_end
                    && pieces
                        .iter()
                        .any(|q| q.lo < d.axis - d.width && q.hi > d.axis + d.width)
                {
                    // A continuous host already spans this axis. The
                    // disconnected stem must have a separately observed cap.
                } else {
                    let k = k?;
                    let next = pieces.remove(k + 1);
                    pieces[k].hi = next.hi;
                    for j in 0..2 {
                        pieces[k].coverage[j] = pieces[k].coverage[j].min(next.coverage[j]);
                    }
                }
            }
            // Count cut sides only after removing the junction footprints.
            // Multiple gaps on one side still establish just one witness.
            if outside && pieces.len() > 1 {
                interrupted_sides += 1;
            }
            for k in 1..pieces.len() {
                let gap = pieces[k].lo - pieces[k - 1].hi;
                if !(1.5..=20.).contains(&(gap / row.width)) {
                    return None;
                }
                if outside {
                    breaks += 1;
                }
                // Reserve terminal uncertainty on both sides. Ink contact
                // with an aperture symbol cannot lengthen the stock.
                // Include one extra pixel of uncertainty at a free end
                // compared with either long face. A tapered cut may only
                // be consumed up to the last full section of dark pixels.
                let guard = (0.10 * row.width).clamp(3., 4.5);
                pieces[k - 1].hi -= guard;
                pieces[k].lo += guard;
            }
            for piece in pieces {
                let a = u * piece.lo + n * row.axis;
                let b = u * piece.hi + n * row.axis;
                if piece.hi - piece.lo < 1.8 * row.width {
                    return None;
                }
                let (width, mean) = measured_core(p, a, b, row.width, &mut budget)?;
                out.push((a, b, width, piece.coverage, mean));
            }
        }
        opposing |= interrupted_sides == 2;
    }
    // A padded drawing or a tilt beyond the previous measurement range
    // needs independent opposite cuts and substantial width-relative
    // dimensions on both axes to distinguish the shell from a frame.
    if (padded || !measured_axis_allowed(x, 80))
        && (!opposing || shortest < 14. * thick || longest < 24. * thick)
    {
        return None;
    }
    (breaks > 0 && (!allow_free_end || (detached == 1 && opposing))).then_some(out)
}

pub(in crate::input::raster::extract) fn collect(
    p: &Pixels<'_>,
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
) {
    let [sx, sy] = p.scale;
    if p.mask.is_some()
        || !bands.is_empty()
        || p.ink.len() > 9_000_000
        || p.width.min(p.height) < 240
        || !(0.999..=1.001).contains(&(sx / sy))
        || primitives.len() + 64 > MAX_FACES
    {
        return;
    }
    let mut tracks = vec![];
    for vertical in [false, true] {
        if runs(p, vertical, &mut tracks).is_none() {
            return;
        }
    }
    let Some(spans) = assembly(p, &tracks, false).or_else(|| assembly(p, &tracks, true)) else {
        return;
    };
    let scaled = |v: Point| Point::new(v.x * sx, v.y * sy);
    let mut faces = Vec::new();
    let mut measured = Vec::new();
    // The fitted direction in pixel coordinates and the emitted one can
    // differ after the page dimensions have been rounded. Validate the
    // final axes and both faces before committing any part of the survey.
    for (a, b, width_pixels, boundary_coverage, mean_luma) in spans {
        let (start, end) = (scaled(a), scaled(b));
        let d = (end - start).unit();
        if !measured_axis_allowed(d, crate::model::CURRENT_REVISION) {
            return;
        }
        let mut normal = Point::new(-d.y, d.x);
        if d.y.abs() > d.x.abs() {
            normal = normal * (-1.);
        }
        let thickness = width_pixels * scaled(normal).norm();
        let inside = |q: Point| {
            q.finite()
                && (0. ..=p.width as f64 * sx).contains(&q.x)
                && (0. ..=p.height as f64 * sy).contains(&q.y)
        };
        if !(thickness > 0. && thickness.is_finite())
            || [start, end].iter().any(|&q| {
                let offset = normal * (0.5 * thickness);
                !inside(q + offset) || !inside(q - offset)
            })
        {
            return;
        }
        let face_source_ids = [-0.5, 0.5].map(|side| {
            let offset = normal * (side * thickness);
            let id = format!(
                "raster:trace:inclined-solid:{}",
                primitives.len() + faces.len() + 1
            );
            faces.push(Primitive {
                id: id.clone(),
                layer: None,
                stroke_width: None,
                layer_category_override: None,
                shape: Shape::Line {
                    start: start + offset,
                    end: end + offset,
                },
            });
            id
        });
        measured.push(RasterBand {
            face_source_ids,
            start,
            end,
            thickness,
            width_pixels,
            dark_fraction: 1.,
            mean_luma,
            boundary_coverage,
            hatch: None,
        });
    }
    primitives.extend(faces);
    bands.extend(measured);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing(slope: f64, divider: bool, erase: bool, interrupted: bool) -> Vec<RasterBand> {
        let (width, height) = (848, 592);
        let u = Point::new(1., slope).unit();
        let ink: Vec<bool> = (0..width * height)
            .map(|i| {
                let q = Point::new((i % width) as f64 - 423.5, (i / width) as f64 - 295.5);
                let (x, y) = (q.dot(u), u.cross(q));
                let horizontal = x.abs() <= 307. && (y.abs() - 183.).abs() <= 12.;
                let vertical = y.abs() <= 183. && (x.abs() - 307.).abs() <= 12.;
                let partition = divider && y.abs() <= 183. && (x + 53.).abs() <= 9.;
                let clear = interrupted && y.abs() < 42.;
                let missing = erase && i == 113 * width + 424;
                (!missing && horizontal) || (!clear && (vertical || partition))
            })
            .collect();
        let luma: Vec<_> = ink.iter().map(|b| if *b { 39 } else { 255 }).collect();
        let p = Pixels {
            width,
            height,
            ink: &ink,
            luma: &luma,
            mask: None,
            scale: [1., 1.],
        };
        let mut bands = vec![];
        let mut faces = vec![];
        collect(&p, &mut faces, &mut bands);
        assert_eq!(faces.len(), 2 * bands.len());
        if !bands.is_empty() && !measured_axis_allowed(u, 80) {
            use crate::input::raster::{PdfInput, validate_for_revision};
            let mut ids = faces.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
            ids.sort();
            let mut info: PdfInput = serde_json::from_value(serde_json::json!({
                "analysisRevision":1,"route":"raster","vectorPrimitiveCount":0,
                "sourceImageIds":["bitmap"],"imageCoverage":1.0,
                "renderWidth":width,"renderHeight":height,"threshold":174,
                "rasterSourceIds":ids,"bands":[]
            }))
            .unwrap();
            info.bands = bands.clone();
            let (w, h) = (width as f64, height as f64);
            faces.push(Primitive {
                id: "bitmap".into(),
                layer: None,
                stroke_width: None,
                layer_category_override: None,
                shape: Shape::Image {
                    min: Point::new(0., 0.),
                    max: Point::new(w, h),
                },
            });
            validate_for_revision(&info, &faces, w, h, 81).unwrap();
            assert!(validate_for_revision(&info, &faces, w, h, 80).is_err());
        }
        bands
    }

    #[test]
    fn preserves_turns_tee_and_interruptions_at_both_skews() {
        for slope in [-0.085, 0., 0.07] {
            let u = Point::new(1., slope).unit();
            for divider in [false, true] {
                let bands = drawing(slope, divider, false, true);
                assert_eq!(bands.len(), if divider { 8 } else { 6 });
                for b in bands {
                    assert!(b.boundary_coverage.into_iter().all(|c| c >= 0.94));
                    let a = b.start - Point::new(424., 296.);
                    let z = b.end - Point::new(424., 296.);
                    if (z - a).unit().dot(u).abs() < 0.01 {
                        assert!(u.cross(a) > 42. || u.cross(z) < -42.);
                        if a.dot(u).abs() < 100. {
                            assert!((a.dot(u) + 53.).abs() < 0.5);
                            assert!((u.cross(a).abs().max(u.cross(z).abs()) - 183.).abs() < 0.5);
                        }
                    } else {
                        assert!((u.cross(a).abs() - 183.).abs() < 0.5);
                        assert!(a.dot(u) > -307. && z.dot(u) < 307.);
                    }
                }
            }
        }
    }
    #[test]
    fn rejects_plain_rectangles_and_single_pixel_breaks() {
        assert!(drawing(0., false, false, false).is_empty());
        assert!(drawing(0., true, true, true).is_empty());
    }
    #[test]
    fn padded_sheet_requires_two_opposite_interrupted_sides() {
        let (width, height) = (1200, 900);
        for (left, right, expected) in [(true, true, 6), (true, false, 0), (false, false, 0)] {
            let ink: Vec<_> = (0..width * height)
                .map(|i| {
                    let (x, y) = (i % width, i / width);
                    let h = (320..880).contains(&x)
                        && ((290..310).contains(&y) || (590..610).contains(&y));
                    let v = (300..600).contains(&y)
                        && ((310..330).contains(&x) || (870..890).contains(&x));
                    let clear = (400..490).contains(&y) && if x < 600 { left } else { right };
                    h || v && !clear
                })
                .collect();
            let luma = vec![31; width * height];
            let p = Pixels {
                width,
                height,
                scale: [1.; 2],
                ink: &ink,
                luma: &luma,
                mask: None,
            };
            let mut bands = vec![];
            collect(&p, &mut vec![], &mut bands);
            assert_eq!(bands.len(), expected);
        }
    }
    #[test]
    fn pixel_margin_retains_thin_partitions_and_obeys_partial_erasure() {
        let (width, height) = (120, 80);
        let mut ink = vec![true; width * height];
        let luma = vec![32; width * height];
        let inspect = |ink: &[bool], thickness| {
            let p = Pixels {
                width,
                height,
                ink,
                luma: &luma,
                mask: None,
                scale: [1.; 2],
            };
            let mut budget = 20_000;
            measured_core(
                &p,
                Point::new(10., 40.),
                Point::new(105., 40.),
                thickness,
                &mut budget,
            )
        };
        assert_eq!(inspect(&ink, 16.).unwrap().0, 13.5);
        assert_eq!(inspect(&ink, 60.).unwrap().0, 55.8);
        ink[12 * width + 52] = false;
        assert!(inspect(&ink, 60.).unwrap().0 < 55.);
        ink[39 * width + 52] = false;
        assert!(inspect(&ink, 60.).is_none());
    }
    #[test]
    fn does_not_emit_an_unrepresentable_inclination_or_invent_a_margin() {
        assert!(drawing(10_f64.to_radians().tan(), false, false, true).is_empty());
        let p = Pixels {
            width: 48,
            height: 48,
            scale: [1.; 2],
            ink: &[true; 2304],
            luma: &[0; 2304],
            mask: None,
        };
        let mut budget = 4_000;
        assert!(support(&p, Point::new(2., 3.), Point::new(45., 4.), 4., &mut budget).is_none());
        assert!(
            support(
                &p,
                Point::new(2., 15.),
                Point::new(45., 16.),
                4.,
                &mut budget
            )
            .is_some()
        );
    }

    #[test]
    fn steep_solid_turns_preserve_both_cuts_and_legacy_validation_limits() {
        for degrees in [-7.3_f64, 6.5] {
            let slope = degrees.to_radians().tan();
            let u = Point::new(1., slope).unit();
            let bands = drawing(slope, false, false, true);
            assert_eq!(bands.len(), 6);
            for b in bands {
                let axis = (b.end - b.start).unit();
                assert!(measured_axis_allowed(axis, 81));
                assert!(!measured_axis_allowed(axis, 80));
                if axis.dot(u).abs() < 0.01 {
                    let [a, z] = [b.start, b.end].map(|p| u.cross(p - Point::new(424., 296.)));
                    assert!(a > 42. || z < -42.);
                }
            }
            assert!(drawing(slope, false, true, true).is_empty());
            assert!(drawing(slope, false, false, false).is_empty());
        }
    }
}
