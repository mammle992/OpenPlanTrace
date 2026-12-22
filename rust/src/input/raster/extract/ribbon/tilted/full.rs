//! A common tilt is estimated from both faces of each uninterrupted run.
//! Test the fit against the original pen samples between the two caps.
use super::{MAX_FACES, Pair, Pixels, Primitive, RasterBand, Shape, supported_pairs, trace_limit};
use crate::input::raster::{MAX_INCLINED_SLOPE, measured_axis_allowed};
use crate::model::Point;

const SHALLOW_LIMIT: f64 = 0.085;

// The old, shallow fit keeps priority. When only a steeper fit survives,
// require two separate cuts between capped turns on distant parallel
// sides. Multiple slots on the same side do not supply a second witness.
fn opposing_cuts(pairs: &[Pair<'_>], tilt: f64) -> bool {
    let mut cuts: Vec<(bool, f64, f64)> = Vec::new();
    for q in pairs {
        if pairs.iter().any(|r| q.corner(1, r))
            || !pairs
                .iter()
                .any(|r| q.facing(1, r) && !pairs.iter().any(|s| r.corner(0, s)))
        {
            continue;
        }
        let (t, u) = q.tip(1);
        let slope = if q.vertical() { -tilt } else { tilt };
        let intercept = u - slope * t;
        if cuts.iter().any(|&(vertical, other, width)| {
            vertical == q.vertical() && (intercept - other).abs() >= 12. * q.width.max(width)
        }) {
            return true;
        }
        cuts.push((q.vertical(), intercept, q.width));
    }
    false
}

struct Fit {
    // In station coordinates t is the long pixel axis, u the cross axis.
    // Rotating the image a quarter turn swaps the two.
    intercept: f64,
    slope: f64,
    spacing: f64,
    support: [f64; 2],
    dark: f64,
    mean: f64,
}

impl Fit {
    fn measure(q: &Pair<'_>, tilt: f64, p: &Pixels<'_>, budget: &mut usize) -> Option<Self> {
        let v = q.vertical();
        let slope = if v { -tilt } else { tilt };
        let [start, end] = q.ends;
        let range = start + 4..end - 4;
        let count = range.len() as f64;
        let mut intercepts = [0.; 2];
        for t in range.clone() {
            let coords = q.cross(t);
            for j in 0..2 {
                intercepts[j] += coords[j] - slope * (t as f64 + 0.5);
            }
        }
        let intercepts = intercepts.map(|x| x / count);
        let spacing = intercepts[1] - intercepts[0];
        if spacing < 11.5 {
            return None;
        }
        *budget = budget.checked_sub(range.len() * (spacing.ceil() as usize + 8))?;
        let mut covered = [0; 2];
        let mut gray = 0_u64;
        let mut dark = 0_usize;
        let mut total = 0_usize;
        for t in range {
            let predicted = intercepts.map(|x| x + slope * (t as f64 + 0.5));
            for j in 0..2 {
                let e = q.edges[j];
                let [lo, hi] = e.edges[t - e.first];
                let delta = (predicted[j] - e.mid(t - e.first)).abs();
                if delta > 3. || (hi - lo) as f64 > spacing * 0.28 {
                    return None;
                }
                if predicted[j] + 1. >= lo as f64 && predicted[j] <= hi as f64 + 1. {
                    covered[j] += 1;
                }
            }
            // Require a separate white interior at each station. Do not
            // accept two rails enclosing another pen, hatch or filled slab.
            let from = (predicted[0] + 0.22 * spacing).ceil() as usize;
            let to = (predicted[1] - 0.22 * spacing).floor() as usize;
            if to <= from || to > if v { p.width } else { p.height } {
                return None;
            }
            let before = dark;
            for u in from..to {
                let i = p.index(v, t, u);
                gray += p.luma[i] as u64;
                dark += usize::from(p.ink[i]);
            }
            if (dark - before) * 4 > to - from {
                return None;
            }
            total += to - from;
        }
        let support = covered.map(|n| n as f64 / count);
        let dark = dark as f64 / total as f64;
        let mean = gray as f64 / total as f64;
        if support.iter().any(|&r| r < 0.95) || dark > 0.04 || mean < 230. {
            return None;
        }
        Some(Self {
            intercept: (intercepts[0] + intercepts[1]) * 0.5,
            slope,
            spacing,
            support,
            dark,
            mean,
        })
    }

    fn endpoint(&self, i: usize, q: &Pair<'_>, pairs: &[Pair<'_>], fits: &[Self]) -> Option<f64> {
        let mut returns = pairs
            .iter()
            .zip(fits)
            .filter(|(other, _)| q.corner(i, other));
        let t = q.ends[i] as f64;
        let sign = if i == 0 { -1. } else { 1. };
        let Some((_, other)) = returns.next() else {
            // A facing, capped terminal was verified by supported_pairs.
            // The inner of the two endpoints already loses half the skew
            // across the width. Keep another sample plus a small buffer for
            // resampling at the cut, without discarding the entire cap.
            let margin = 1.0 + 0.25 * self.slope.abs() * self.spacing;
            return Some(t - sign * margin);
        };
        if returns.next().is_some() {
            return None;
        }
        // At a turn the inside pen stops first. Only go to the crossing
        // axis if both pen endpoints straddle the independently fitted turn.
        let crossing =
            (other.intercept + other.slope * self.intercept) / (1. - self.slope * other.slope);
        let reach = q.edges.map(|e| {
            let tip = (e.first + i * e.edges.len()) as f64;
            sign * (tip - crossing)
        });
        let tolerance = 3. + self.slope.abs() * self.spacing;
        if (crossing - t).abs() > self.spacing * 0.75
            || reach[0].max(reach[1]) < -tolerance
            || reach[0].min(reach[1]) > tolerance
        {
            return None;
        }
        Some(crossing)
    }
}

pub(crate) fn collect_full(
    p: &Pixels<'_>,
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
) {
    if p.mask.is_some() || p.ink.len() > 9_000_000 || !bands.is_empty() {
        return;
    }
    let mut tracks = vec![];
    for v in [false, true] {
        if trace_limit(
            [p.width, p.height],
            p.ink,
            v,
            &mut tracks,
            true,
            MAX_INCLINED_SLOPE,
        )
        .is_none()
        {
            return;
        }
    }
    let (pairs, extended) = if let Some(pairs) = supported_pairs(&tracks, p, SHALLOW_LIMIT) {
        (pairs, false)
    } else {
        if tracks
            .iter()
            .filter(|t| t.fit_limit(SHALLOW_LIMIT).is_none())
            .count()
            < 2
        {
            return;
        }
        let Some(pairs) = supported_pairs(&tracks, p, MAX_INCLINED_SLOPE) else {
            return;
        };
        (pairs, true)
    };
    if pairs.len() > 64 || pairs.len() * 2 + primitives.len() > MAX_FACES {
        return;
    }
    let mut sum = 0.;
    let mut weight = 0.;
    for q in &pairs {
        let length = (q.ends[1] - q.ends[0]) as f64;
        sum += q.tilt * length * length;
        weight += length * length;
    }
    let tilt = sum / weight;
    if tilt.abs() < 0.005
        || pairs.iter().any(|q| (q.tilt - tilt).abs() > 0.008)
        || (extended && !opposing_cuts(&pairs, tilt))
    {
        return;
    }
    let mut budget = 8_000_000;
    let Some(fits) = pairs
        .iter()
        .map(|q| Fit::measure(q, tilt, p, &mut budget))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let mut faces = vec![];
    let mut measured = vec![];
    for (q, fit) in pairs.iter().zip(&fits) {
        let v = q.vertical();
        let [Some(lo), Some(hi)] = [0, 1].map(|i| fit.endpoint(i, q, &pairs, &fits)) else {
            return;
        };
        if hi - lo < 3.5 * fit.spacing {
            return;
        }
        let [start, end] = [lo, hi].map(|t| p.point(v, t, fit.intercept + t * fit.slope));
        let axis = (end - start).unit();
        if !measured_axis_allowed(axis, crate::model::CURRENT_REVISION) {
            return;
        }
        let normal = if v {
            Point::new(axis.y, -axis.x)
        } else {
            Point::new(-axis.y, axis.x)
        };
        let width_pixels = fit.spacing / fit.slope.hypot(1.);
        let thickness = width_pixels * (normal.x * p.scale[0]).hypot(normal.y * p.scale[1]);
        // Reject a cropped turn rather than projecting either face beyond
        // the source image. Keep the whole assembly provisional until this
        // has passed for both sides of every fitted run.
        let delta = normal * (thickness * 0.5);
        if [start, end].iter().any(|pt| {
            pt.x < delta.x.abs()
                || pt.y < delta.y.abs()
                || pt.x + delta.x.abs() > p.width as f64 * p.scale[0]
                || pt.y + delta.y.abs() > p.height as f64 * p.scale[1]
        }) {
            return;
        }
        let face_source_ids = [-0.5, 0.5].map(|side| {
            let offset = normal * (side * thickness);
            let id = format!("raster:trace:inclined-outline:{}", faces.len() + 1);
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
            dark_fraction: fit.dark,
            mean_luma: fit.mean,
            boundary_coverage: fit.support,
            hatch: None,
        });
    }
    primitives.extend(faces);
    bands.extend(measured);
}
