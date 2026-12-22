//! Re-measure an aperture in its own local frame. Neither the survey's
//! supporting rail pair nor a gap alone assigns an opening type.
use super::pocket_sliding::{overlaps, physical_exclusions, strip};
use super::survey_patch::Patch;
use crate::{
    input::raster::{PdfInput, PdfRoute, RasterBand, RasterCoursePatch, glazing},
    model::{Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape},
    semantics::{RoutingItem, RoutingKind, Span},
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

const PREFIX: &str = "survey-window:";
const ERR: &str = "unverified raster survey window";
const LIMIT: usize = 24;
const AREA: usize = 800_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindowReceipt {
    pub band_indices: [usize; 2],
    pub start: Point,
    pub end: Point,
    pub patch: Patch,
}

#[derive(Clone, Copy)]
struct Gap {
    origin: Point,
    axis: Point,
    width: f64,
    length: f64,
    step: f64,
    scale: [f64; 2],
}

// Compact blocks inside a break can be connector plates. If such a block
// would carry a jamb, require a wall continuing at its far end. A short
// corner stub has that support even when it is narrower than the opening.
fn supported_jamb(bands: &[RasterBand], index: usize, tip: Point) -> bool {
    let band = &bands[index];
    let width = band.thickness;
    let len = band.start.distance(band.end);
    if len >= 4. * width {
        return true;
    }
    let far = if band.start == tip {
        band.end
    } else {
        band.start
    };
    let axis = (far - tip).unit();
    bands.iter().enumerate().any(|(j, b)| {
        if j == index
            || b.start.distance(b.end) < 2. * width
            || !(0.6..=2.).contains(&(b.thickness / width))
        {
            return false;
        }
        let v = (b.end - b.start).unit();
        if axis.dot(v).abs() < 0.06 {
            let t = (far - b.start).dot(v);
            (far - b.start).cross(v).abs() <= 0.8 * b.thickness
                && t >= -0.75 * width
                && t <= b.start.distance(b.end) + 0.75 * width
        } else {
            axis.cross(v).abs() < 0.02
                && b.start.distance(far).min(b.end.distance(far)) < 0.2 * width
                && (b.start + b.end - far - far).dot(axis) > 0.
        }
    })
}

impl Gap {
    fn between(bands: &[RasterBand], [i, j]: [usize; 2], scale: [f64; 2]) -> Option<Self> {
        let (a, b) = (bands.get(i)?, bands.get(j)?);
        let width = (a.thickness + b.thickness) * 0.5;
        let (u, v) = ((a.end - a.start).unit(), (b.end - b.start).unit());
        if i >= j
            || u.cross(v).abs() > 0.01
            || (a.thickness - b.thickness).abs() > 0.15 * width
            || [a, b].iter().any(|r| {
                r.hatch.is_some()
                    || r.start.distance(r.end) < 1.8 * width
                    || r.boundary_coverage.iter().any(|c| *c < 0.90)
            })
        {
            return None;
        }
        let mut corners = [
            (a.start, b.start),
            (a.start, b.end),
            (a.end, b.start),
            (a.end, b.end),
        ];
        corners.sort_by(|(a, b), (c, d)| a.distance(*b).total_cmp(&c.distance(*d)));
        let (origin, q) = corners[0];
        let length = origin.distance(q);
        let axis = (q - origin).unit();
        let step = scale[0].min(scale[1]);
        if !(2.2..=20.).contains(&(length / width))
            || !(12. ..=150.).contains(&(width / step))
            || length / step > 1600.
            || (q - origin).cross(u).abs() > 0.09 * width
            || (a.start + a.end - origin - origin).dot(axis) >= 0.
            || (b.start + b.end - q - q).dot(axis) <= 0.
            || !supported_jamb(bands, i, origin)
            || !supported_jamb(bands, j, q)
        {
            return None;
        }
        let interval = strip(origin, q, width * 0.90);
        if bands.iter().enumerate().any(|(k, c)| {
            k != i && k != j && overlaps(interval, strip(c.start, c.end, c.thickness))
        }) {
            return None;
        }
        Some(Self {
            origin,
            axis,
            width,
            length,
            step,
            scale,
        })
    }

    fn point(self, t: f64, y: f64) -> Point {
        self.origin + self.axis * t + Point::new(-self.axis.y, self.axis.x) * y
    }

    fn bounds(self, w: usize, h: usize) -> Option<[usize; 4]> {
        let pad = self.width * 0.84;
        let a = self.origin;
        let b = self.point(self.length, 0.);
        let [sx, sy] = self.scale;
        let bounds = [
            ((a.x.min(b.x) - pad) / sx).floor(),
            ((a.y.min(b.y) - pad) / sy).floor(),
            ((a.x.max(b.x) + pad) / sx).ceil(),
            ((a.y.max(b.y) + pad) / sy).ceil(),
        ];
        let [x, y, r, d] = bounds;
        if x < 0.
            || y < 0.
            || r > w as f64
            || d > h as f64
            || r <= x
            || d <= y
            || (r - x) * (d - y) > 300_000.
        {
            return None;
        }
        Some(bounds.map(|q| q as usize))
    }

    fn measure(self, p: &RasterCoursePatch) -> Option<[Point; 2]> {
        let [x, y, r, d] = p.bounds.map(|n| n as usize);
        let unit = self.step;
        let raw = |along: f64, across: f64| {
            let q = self.point(along, across);
            let (u, v) = (
                (q.x / self.scale[0]) as usize,
                (q.y / self.scale[1]) as usize,
            );
            if u < x || v < y || u >= r || v >= d {
                return 255;
            }
            let k = (v - y) * (r - x) + u - x;
            let value = p.luma[k];
            if value < 174 && !p.neutral_ink[k] {
                255
            } else {
                value
            }
        };
        let half = (0.42 * self.width / unit).floor() as i32;
        let stations = 2 * half + 1;
        let cross = |t: f64| {
            (-half..=half)
                .filter(|&i| raw(t, i as f64 * unit) < 203)
                .count() as i32
        };
        // On both sides require stock outside the opening: either two
        // sustained faces or a filled cut. Find its actual transverse cap.
        let jamb = |end: f64, inward: f64| {
            let n = (0.33 * self.width / unit).ceil() as i32;
            let mut faces = 0;
            let mut solid = 0;
            for i in 0..n {
                let t = end - inward * (self.width * 0.33 + i as f64 * unit);
                let pen = |side: f64| {
                    (-2..=2).any(|k| raw(t, side * (0.5 * self.width + k as f64 * unit)) < 210)
                };
                faces += i32::from(pen(-1.) && pen(1.));
                solid += i32::from(cross(t) * 10 >= stations * 8);
            }
            if solid.max(faces) * 5 < n * 4 {
                return None;
            }
            let m = (0.27 * self.width / unit).ceil() as i32;
            let cap = |k: i32| cross(end + inward * k as f64 * unit) * 100 >= stations * 76;
            let last = (-m..=m).rev().find(|&k| cap(k))?;
            let mut first = last;
            while first > -m && cap(first - 1) {
                first -= 1;
            }
            if last == m {
                return None;
            }
            let pos = if solid * 5 >= n * 4 {
                if first > 0 {
                    return None;
                }
                last as f64 + 0.5
            } else {
                if first == -m || last - first > m {
                    return None;
                }
                (first + last) as f64 * 0.5
            };
            Some(end + inward * unit * pos)
        };
        let a = jamb(0., 1.)?;
        let b = jamb(self.length, -1.)?;
        let start = a + 0.14 * self.width;
        let stop = b - 0.14 * self.width;
        let samples = ((stop - start) / unit).ceil() as usize;
        if samples < 24 {
            return None;
        }
        // Find separate persistent tracks across the entire opening, including
        // stations close to both jambs. A narrow muntin may cross them, but a
        // full-depth pier, text block or bank of closely spaced bars may not.
        let count = stations as usize;
        let mut totals = vec![0usize; count];
        let mut white = vec![0usize; count];
        let mut misses = vec![0usize; count];
        let mut missing_total = vec![0usize; count];
        let mut longest = vec![0usize; count];
        let mut row = vec![255u8; count + 2];
        let mut pier = 0;
        for i in 0..samples {
            let t = start + (stop - start) * (i as f64 + 0.5) / samples as f64;
            let mut dense = 0;
            for k in 0..count {
                let g = raw(t, (k as i32 - half) as f64 * unit);
                row[k + 1] = g;
                totals[k] += (255 - g) as usize;
                white[k] += usize::from(g >= 238);
                dense += usize::from(g < 213);
            }
            if dense * 5 > count * 4 {
                pier += 1;
                if pier as f64 * unit > self.width * 0.13 {
                    return None;
                }
            } else {
                pier = 0;
            }
            for k in 0..count {
                if row[k..k + 3].iter().any(|&g| g <= 231) {
                    misses[k] = 0;
                } else {
                    misses[k] += 1;
                    missing_total[k] += 1;
                    longest[k] = longest[k].max(misses[k]);
                }
            }
        }
        let mut peaks = vec![];
        let supported = |i: usize| {
            longest[i] <= 2.max(samples / 100)
                && missing_total[i] * 20 <= samples
                && totals[i] >= samples * 11
        };
        let mut at = 0;
        while at < count {
            if !supported(at) {
                at += 1;
                continue;
            }
            let first = at;
            let mut peak = at;
            while at < count && supported(at) {
                if totals[at] > totals[peak] {
                    peak = at;
                }
                at += 1;
            }
            if (at - first) as f64 * unit > 0.2 * self.width + 2. * unit {
                return None;
            }
            peaks.push(peak);
        }
        let [lo, mid, hi]: [usize; 3] = peaks.try_into().ok()?;
        if !(0.39..=0.85).contains(&((hi - lo) as f64 * unit / self.width))
            || (mid as i32 - half).abs() as f64 * unit > self.width * 0.15
            || (lo + hi).abs_diff(mid * 2) as f64 * unit > 0.16 * self.width
        {
            return None;
        }
        for (l, h) in [(lo, mid), (mid, hi)] {
            if (h - l) as f64 * unit < 0.17 * self.width
                || !white[l + 1..h].iter().any(|w| w * 10 >= samples * 9)
            {
                return None;
            }
        }
        Some([self.point(a, 0.), self.point(b, 0.)])
    }
}

fn scale(info: &PdfInput, size: [f64; 2]) -> Option<[f64; 2]> {
    if info.route != PdfRoute::Raster
        || info.analysis_revision != 1
        || info.vector_primitive_count != 0
        || info.threshold != 174
        || info.source_image_ids.len() != 1
        || !(2..=128).contains(&info.bands.len())
        || !size.iter().all(|x| x.is_finite() && *x > 0.)
        || ![info.render_width, info.render_height]
            .iter()
            .all(|n| (64..=32768).contains(n))
    {
        return None;
    }
    let scale = [
        size[0] / info.render_width as f64,
        size[1] / info.render_height as f64,
    ];
    (scale[0].min(scale[1]) > 1e-9 && (0.97..=1.03).contains(&(scale[0] / scale[1])))
        .then_some(scale)
}

pub(crate) fn collect(
    info: &PdfInput,
    rgba: &[u8],
    eligible: &[bool],
    remaining: &mut usize,
    size: [f64; 2],
) -> Vec<WindowReceipt> {
    let mut out = vec![];
    let Some(scale) = scale(info, size) else {
        return out;
    };
    let (w, h) = (info.render_width, info.render_height);
    if rgba.len() != w * h * 4 || eligible.len() != w * h {
        return out;
    }
    let mut work = 3_000_000;
    let mut budget = AREA.min(*remaining);
    for i in 0..info.bands.len() {
        for j in i + 1..info.bands.len() {
            let Some(g) = Gap::between(&info.bands, [i, j], scale) else {
                continue;
            };
            let Some(rect) = g.bounds(w, h) else {
                continue;
            };
            let [x, y, r, d] = rect;
            let area = (r - x) * (d - y);
            if out.len() >= LIMIT || area > work {
                return out;
            }
            work -= area;
            if area > budget
                || (y..d).any(|row| eligible[row * w + x..row * w + r].contains(&false))
            {
                continue;
            }
            let patch = glazing::capture(rgba, w, rect);
            if let Some([start, end]) = g.measure(&patch) {
                let Some(patch) = Patch::pack(&patch) else {
                    continue;
                };
                out.push(WindowReceipt {
                    band_indices: [i, j],
                    start,
                    end,
                    patch,
                });
                budget -= area;
                *remaining -= area;
            }
        }
    }
    out
}

pub(crate) fn verify(info: &PdfInput, src: &[Primitive], size: [f64; 2]) -> Result<(), String> {
    let items = &info.raster_survey_windows;
    if items.is_empty() {
        return Ok(());
    }
    let scale = scale(info, size).ok_or(ERR)?;
    if items.len() > LIMIT {
        return Err(ERR.into());
    }
    let image = src
        .iter()
        .find(|p| p.id == info.source_image_ids[0])
        .ok_or(ERR)?;
    let Shape::Image { min, max } = image.shape else {
        return Err(ERR.into());
    };
    let mut budget = AREA;
    for (i, a) in items.iter().enumerate() {
        let g = Gap::between(&info.bands, a.band_indices, scale).ok_or(ERR)?;
        let rect = g.bounds(info.render_width, info.render_height).ok_or(ERR)?;
        let [x, y, r, d] = rect;
        let area = (r - x) * (d - y);
        budget = budget.checked_sub(area).ok_or(ERR)?;
        if a.patch.bounds != rect.map(|q| q as u32) || a.patch.samples() != Some(area) {
            return Err(ERR.into());
        }
        let p = a.patch.unpack().ok_or(ERR)?;
        if i > 0 && a.band_indices <= items[i - 1].band_indices
            || (min.x / scale[0]).floor() > x as f64
            || (min.y / scale[1]).floor() > y as f64
            || (max.x / scale[0]).ceil() < r as f64
            || (max.y / scale[1]).ceil() < d as f64
            || p.luma
                .iter()
                .zip(&p.neutral_ink)
                .any(|(&v, &ink)| ink && v >= 174)
            || g.measure(&p) != Some([a.start, a.end])
        {
            return Err(ERR.into());
        }
    }
    Ok(())
}

fn measured(page: &PageScan) -> Result<Vec<Opening>, String> {
    let mut windows = vec![];
    let Some(info) = &page.pdf_input else {
        return Ok(windows);
    };
    if info.raster_survey_windows.is_empty() {
        return Ok(windows);
    }
    verify(info, &page.primitives, [page.width, page.height])?;
    let mut blocked = physical_exclusions(page);
    for o in page.opening_evidence() {
        blocked.push(strip(o.start, o.end, 1.));
        blocked.extend(
            o.swing_observations
                .iter()
                .map(|s| strip(s.hinge, s.closed_tip, (2. * s.leaf_tolerance).max(1.))),
        );
    }
    let host = |b: &RasterBand| {
        let mut matches = page.walls.iter().filter(|w| {
            w.curve.is_none()
                && w.source_ids.len() == 2
                && b.face_source_ids.iter().all(|id| w.source_ids.contains(id))
                && ((w.start == b.start && w.end == b.end)
                    || (w.end == b.start && w.start == b.end))
                && (w.thickness - b.thickness).abs() < 1e-6
        });
        let w = matches.next()?;
        matches.next().is_none().then(|| w.id.clone())
    };
    for r in &info.raster_survey_windows {
        let [a, b] = r.band_indices.map(|i| &info.bands[i]);
        let (Some(first), Some(last)) = (host(a), host(b)) else {
            continue;
        };
        let w = 0.5 * (a.thickness + b.thickness);
        let area = strip(r.start, r.end, w);
        if first == last || blocked.iter().any(|&s| overlaps(area, s)) {
            continue;
        }
        blocked.push(area);
        let mut source_ids = info.source_image_ids.clone();
        source_ids.extend(a.face_source_ids.iter().chain(&b.face_source_ids).cloned());
        windows.push(Opening {
            id: format!("{PREFIX}p{}:{}", page.page_number, windows.len() + 1),
            page: page.page_number,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: first.clone(),
            host_wall_ids: vec![first, last],
            start: r.start,
            end: r.end,
            hinge: None,
            swing_observations: vec![],
            source_ids,
            evidence: OpeningEvidence::RasterSurveyWindow,
            requires_review: true,
            physical_jambs: None,
        });
    }
    Ok(windows)
}

fn route(o: &Opening) -> RoutingItem {
    RoutingItem {
        kind: RoutingKind::WindowCandidate,
        entity_id: o.id.clone(),
        source_ids: o.source_ids.clone(),
        span: Some(Span {
            start: o.start,
            end: o.end,
        }),
        curve: None,
        room_ids: vec![],
        usable_for_routing: false,
        requires_review: true,
    }
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let windows = measured(page)?;
    page.semantics.routing.extend(windows.iter().map(route));
    page.openings.extend(windows);
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let tagged =
        |o: &Opening| o.evidence == OpeningEvidence::RasterSurveyWindow || o.id.starts_with(PREFIX);
    let first = page
        .openings
        .iter()
        .position(tagged)
        .unwrap_or(page.openings.len());
    let receipts = page
        .pdf_input
        .as_ref()
        .is_some_and(|i| !i.raster_survey_windows.is_empty());
    let n = page
        .semantics
        .routing
        .len()
        .checked_sub(page.openings.len() - first)
        .ok_or(ERR)?;
    if page.semantics.routing[..n]
        .iter()
        .any(|q| q.entity_id.starts_with(PREFIX))
    {
        return Err(ERR.into());
    }
    let pane = page.window_panes.iter().any(|p| tagged(&p.observation));
    if !receipts && !pane && first == page.openings.len() {
        return Ok(());
    }
    if !enabled || !receipts || pane {
        return Err(ERR.into());
    }
    let base = page.to_mut();
    let saved = base.openings.split_off(first);
    let routes = base.semantics.routing.split_off(n);
    let windows = measured(base)?;
    if windows != saved
        || windows
            .iter()
            .map(|o| serde_json::json!(route(o)))
            .ne(routes.iter().map(|r| serde_json::json!(r)))
    {
        return Err(ERR.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Unequal panes in a frame with minimal wall returns on each side.
    fn check(damage: usize) -> bool {
        let view = Gap {
            origin: Point::new(40., 40.),
            axis: Point::new(1., 0.),
            width: 40.,
            length: 180.,
            step: 1.,
            scale: [1.; 2],
        };
        let (w, h) = (260, 80);
        let mut patch = RasterCoursePatch {
            bounds: [0, 0, w, h],
            luma: vec![255; (w * h) as usize],
            neutral_ink: vec![false; (w * h) as usize],
        };
        for x in 0..w {
            for y in 0..h {
                let shoulder = (x <= 40 || x >= 220) && (20..60).contains(&y);
                let jamb = x == 40 || x == 219;
                let pane = (40..220).contains(&x) && matches!(y, 27 | 39 | 51);
                let mullion = x == 103 && (27..52).contains(&y);
                let erased = match damage {
                    1 => x >= 216,
                    2 => (131..151).contains(&x),
                    3 => y == 39 && !shoulder,
                    5 => x % 8 == 0 && pane,
                    _ => false,
                };
                let extra_ink = match damage {
                    4 => (98..121).contains(&x) && (20..60).contains(&y),
                    6 => (40..220).contains(&x) && y == 45,
                    7 => (40..220).contains(&x) && x % 6 <= 2 && (27..52).contains(&y),
                    _ => false,
                };
                let color = if erased {
                    255
                } else if shoulder || jamb || mullion || extra_ink {
                    30
                } else if pane {
                    215
                } else {
                    255
                };
                let idx = (w * y + x) as usize;
                patch.luma[idx] = color;
                patch.neutral_ink[idx] = color < 174;
            }
        }
        view.measure(&patch).is_some()
    }

    #[test]
    fn requires_both_shoulders_and_a_complete_frame() {
        assert!(check(0));
        for failure in 1..=7 {
            assert!(!check(failure), "damage {failure}");
        }
    }

    #[test]
    fn opposing_returns_must_face_each_other_without_skipping_a_pier() {
        let band = |a, b, y| RasterBand {
            start: Point::new(a, y),
            end: Point::new(b, y),
            thickness: 20.,
            width_pixels: 20.,
            face_source_ids: Default::default(),
            boundary_coverage: [1.; 2],
            hatch: None,
            mean_luma: 30.,
            dark_fraction: 1.,
        };
        let mut bands = vec![band(110., 20., 50.), band(430., 340., 50.)];
        let visible = |bs: &[RasterBand], pair| Gap::between(bs, pair, [1.; 2]).is_some();
        assert!(visible(&bands, [0, 1]));
        bands.push(band(175., 265., 50.));
        assert!(!visible(&bands, [0, 1]));
        assert!(visible(&bands, [0, 2]));
        assert!(visible(&bands, [1, 2]));
        bands[2] = band(175., 265., 54.);
        assert!(!visible(&bands, [0, 2]));
        assert!(!visible(&bands, [1, 2]));
        bands[2] = band(175., 220., 50.);
        assert!(!visible(&bands, [0, 2]));
        assert!(!visible(&bands, [1, 2]));
        let mut corner = band(220., 220., 50.);
        corner.end.y = 170.;
        bands.push(corner);
        assert!(visible(&bands, [0, 2]));
    }
}
