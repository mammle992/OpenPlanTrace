//! Review-only frames in raster plans with an exterior casing, a projecting
//! centre mark and a dense wall on either side. A projection by itself (e.g.
//! a dimension leader) is never an aperture. Replay measures the very same
//! caps, glazed rail and wall returns from the retained local samples.
use super::pocket_sliding::{overlaps, physical_exclusions, strip};
use crate::{
    input::raster::{PdfInput, PdfRoute, RasterCoursePatch, glazing},
    model::{Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape},
    semantics::{RoutingItem, RoutingKind, Span},
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

const PREFIX: &str = "pixel-cased-window:";
const HALF: usize = 142;
const OUT: usize = 10;
const IN: usize = 37;
const WIDTH: usize = 2 * HALF + 1;
const HEIGHT: usize = OUT + IN + 1;
const AREA: usize = WIDTH * HEIGHT;
const LIMIT: usize = 24;
const ERR: &str = "invalid raster window casing evidence";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindowReceipt {
    pub face_id: String,
    pub vertical: bool,
    pub inward: i32,
    pub casing: usize,
    pub center: usize,
    pub depth: usize,
    pub jambs: [usize; 2],
    pub patch: RasterCoursePatch,
}

#[derive(Clone, Copy)]
struct Face {
    vertical: bool,
    casing: usize,
    a: usize,
    b: usize,
}

// Raster bands retain their native drawing direction, even when a PDF
// quarter turn puts their end before their start. Opposite-axis bands
// therefore tell us whether the *cross* coordinate has been reflected.
// Unrotated scans (including older captures) have increasing bands.
fn reflected_axes(info: &PdfInput) -> [bool; 2] {
    let mut decreasing = [false; 2];
    let mut increasing = [false; 2];
    for b in &info.bands {
        let (axis, a, z) = if b.start.x == b.end.x {
            (1, b.start.y, b.end.y)
        } else if b.start.y == b.end.y {
            (0, b.start.x, b.end.x)
        } else {
            continue;
        };
        decreasing[axis] |= a > z;
        increasing[axis] |= a < z;
    }
    [0, 1].map(|i| decreasing[i] && !increasing[i])
}

fn face(p: &Primitive, scale: [f64; 2], reflected: [bool; 2]) -> Option<Face> {
    let Shape::Line { start, end } = p.shape else {
        return None;
    };
    if !p.id.starts_with("raster:face:") {
        return None;
    }
    let [sx, sy] = scale;
    let vertical = start.x == end.x;
    let (c, a, b) = if vertical {
        (start.x / sx, start.y / sy, end.y / sy)
    } else if start.y == end.y {
        (start.y / sy, start.x / sx, end.x / sx)
    } else {
        return None;
    };
    if !(54.0..=310.0).contains(&(b - a))
        || !(0.0..=32768.).contains(&a)
        || !(0.0..=32768.).contains(&c)
    {
        return None;
    }
    // A reflected column index is N - 1 - floor(x), while the reflected
    // face coordinate c is N - x. At integer c, floor(c) would sample an
    // adjacent column and shift the window centre by half a pixel.
    let casing = if reflected[usize::from(!vertical)] {
        ((c - 1e-7).ceil() as usize).checked_sub(1)?
    } else {
        (c + 1e-7).floor() as usize
    };
    Some(Face {
        vertical,
        casing,
        a: a.round() as usize,
        b: b.round() as usize,
    })
}
impl Face {
    fn bounds(self, center: usize, inward: i32, w: usize, h: usize) -> Option<[usize; 4]> {
        if !matches!(inward, -1 | 1) || center < self.a + 5 || center > self.b.saturating_sub(5) {
            return None;
        }
        let l = center.checked_sub(HALF)?;
        let r = center + HALF + 1;
        let top = self.casing.checked_sub(if inward > 0 { OUT } else { IN })?;
        let bottom = top + HEIGHT;
        let rect = if self.vertical {
            [top, l, bottom, r]
        } else {
            [l, top, r, bottom]
        };
        (rect[2] <= w && rect[3] <= h).then_some(rect)
    }
}

// The centre mark is narrow, extends outside the casing and has clean flanks.
fn marked(mut dark: impl FnMut(isize, usize) -> bool) -> bool {
    (2..=OUT).filter(|&j| dark(0, j)).count() >= 7
        && [-6, 6]
            .into_iter()
            .all(|d| (2..=OUT).filter(|&j| dark(d, j)).count() <= 1)
}
fn measure(p: &RasterCoursePatch, vertical: bool, inward: i32) -> Option<(usize, [usize; 2])> {
    let sample = |i: usize, k: usize| {
        let y = if inward > 0 { k } else { HEIGHT - 1 - k };
        p.neutral_ink[if vertical {
            i * HEIGHT + y
        } else {
            y * WIDTH + i
        }]
    };
    if !marked(|dx, j| sample(HALF.wrapping_add_signed(dx), OUT - j)) {
        return None;
    }
    let ink = |i: usize, j: usize| sample(i, j + OUT);
    let row = |a: usize, b: usize, j: usize| (a..b).filter(|&x| ink(x, j)).count() * 100 / (b - a);
    let centre: Vec<_> = (0..=IN).map(|j| row(HALF - 24, HALF + 24, j)).collect();
    if centre[0] < 80 || (1..=4).filter(|&j| centre[j] <= 18).count() < 2 {
        return None;
    }
    // The third line is the first inner face that returns to clear paper.
    // The width is measured between the jambs, never at projecting sill ends.
    for depth in 17usize..=34 {
        if centre[depth] < 85
            || centre[depth + 3] > 22
            || !(depth / 3..=depth * 2 / 3).any(|j| centre[j] >= 90)
        {
            continue;
        }
        let cap = |positive: bool| {
            (3 * depth / 2..=110.min(4 * depth)).find_map(|delta| {
                let x = if positive { HALF + delta } else { HALF - delta };
                ((0..=depth).filter(|&j| ink(x, j)).count() * 100 >= 85 * (depth + 1)).then_some(x)
            })
        };
        let (Some(a), Some(b)) = (cap(false), cap(true)) else {
            continue;
        };
        if (HALF - a).abs_diff(b - HALF) > depth / 3 || b - a < 3 * depth {
            continue;
        }
        let inside: Vec<_> = (0..=depth).map(|j| row(a + 7, b - 7, j)).collect();
        if inside[0] < 80
            || inside[depth] < 83
            || !(depth / 3..=depth * 2 / 3).any(|j| inside[j] >= 90)
            || !(2..=depth / 3).any(|j| inside[j] < 16)
            || !(depth * 2 / 3..depth).any(|j| inside[j] < 32)
            || (a + 7..b - 7).any(|i| {
                if i.abs_diff(HALF) <= 5 {
                    return false;
                }
                // A projecting sill may end in a second pair of caps.
                // Even if the inner jamb fails to reach the outer sill,
                // its wall-depth return is reason to withhold this span.
                let full = (0..=depth).filter(|&j| ink(i, j)).count() * 100;
                full >= 85 * (depth + 1)
                    || (full >= 75 * (depth + 1)
                        && (5..=depth).filter(|&j| ink(i, j)).count() * 100 >= 85 * (depth - 4))
            })
        {
            continue;
        }
        // Both shoulders must be wall sections. Look for two continuous
        // boundaries with dense or hatched ink between them, and a clear
        // outside offset beyond the return. This excludes table edges.
        let stock = |l: usize, r: usize| {
            let profile: Vec<_> = (0..=depth).map(|j| row(l, r, j)).collect();
            profile[0] < 75
                && profile.iter().sum::<usize>() >= 35 * (depth + 1)
                && (2..=depth / 3).any(|j| profile[j] >= 82)
                && (depth * 2 / 3..=depth).any(|j| profile[j] >= 82)
                && (depth / 3..=depth * 2 / 3)
                    .filter(|&j| profile[j] >= 24)
                    .count()
                    >= depth / 5
        };
        if stock(a - 32, a - 8) && stock(b + 8, b + 32) {
            return Some((depth, [a, b]));
        }
    }
    None
}

fn valid(info: &PdfInput, size: [f64; 2]) -> bool {
    info.route == PdfRoute::Raster
        && info.analysis_revision == 1
        && info.threshold == 174
        && info.source_image_ids.len() == 1
        && [info.render_width, info.render_height]
            .into_iter()
            .all(|n| (256..=32768).contains(&n))
        && size.iter().all(|v| v.is_finite() && *v > 0.)
}
fn nearby(r: &WindowReceipt, vertical: bool, center: usize, casing: usize) -> bool {
    r.vertical == vertical && r.center.abs_diff(center) < 42 && r.casing.abs_diff(casing) <= 36
}

pub(crate) fn collect(
    info: &PdfInput,
    rgba: &[u8],
    eligible: &[bool],
    remaining: &mut usize,
    src: &[Primitive],
    size: [f64; 2],
) -> Vec<WindowReceipt> {
    let mut out = vec![];
    let (w, h) = (info.render_width, info.render_height);
    if !valid(info, size) || rgba.len() != 4 * w * h || eligible.len() != w * h {
        return out;
    }
    let scale = [size[0] / w as f64, size[1] / h as f64];
    let mut probes = 200_000usize;
    let mut patches = 250usize;
    let reflected = reflected_axes(info);
    for source in src {
        let Some(f) = face(source, scale, reflected) else {
            continue;
        };
        for inward in [-1i32, 1] {
            for center in f.a + 5..=f.b - 5 {
                if *remaining < AREA || probes == 0 || patches == 0 || out.len() >= LIMIT {
                    return out;
                }
                probes -= 1;
                let Some(rect) = f.bounds(center, inward, w, h) else {
                    continue;
                };
                let [x, y, u, v] = rect;
                let dark = |dx: isize, j: isize| {
                    let i = center.wrapping_add_signed(dx);
                    let c = f.casing.wrapping_add_signed(j * inward as isize);
                    let k = if f.vertical { i * w + c } else { c * w + i };
                    let rgb = &rgba[k * 4..k * 4 + 3];
                    rgb.iter().all(|&q| q < 174)
                };
                if !marked(|dx, j| dark(dx, -(j as isize)))
                    || out.iter().any(|r| nearby(r, f.vertical, center, f.casing))
                {
                    continue;
                }
                // Reject most leaders and dense lettering without allocating
                // a patch. The retained proof repeats these checks in full.
                let row = |j| (-24..24).filter(|&dx| dark(dx, j)).count();
                if row(0) < 39
                    || (1..=4).filter(|&j| row(j) <= 9).count() < 2
                    || !(17..=34).any(|j| row(j) >= 41 && row(j + 3) <= 11)
                    || !(5..=22).any(|j| row(j) >= 44)
                {
                    continue;
                }
                patches -= 1;
                if !(y..v).all(|j| eligible[j * w + x..j * w + u].iter().all(|&t| t)) {
                    continue;
                }
                let patch = glazing::capture(rgba, w, rect);
                if let Some((depth, ends)) = measure(&patch, f.vertical, inward) {
                    *remaining -= AREA;
                    out.push(WindowReceipt {
                        face_id: source.id.clone(),
                        vertical: f.vertical,
                        inward,
                        casing: f.casing,
                        center,
                        depth,
                        jambs: ends.map(|i| center - HALF + i),
                        patch,
                    });
                }
            }
        }
    }
    out
}
pub(crate) fn verify(info: &PdfInput, src: &[Primitive], size: [f64; 2]) -> Result<(), String> {
    let receipts = &info.raster_cased_windows;
    if receipts.is_empty() {
        return Ok(());
    }
    if receipts.len() > LIMIT || !valid(info, size) {
        return Err(ERR.into());
    }
    let (w, h) = (info.render_width, info.render_height);
    let scale = [size[0] / w as f64, size[1] / h as f64];
    let image = src
        .iter()
        .find(|i| i.id == info.source_image_ids[0])
        .ok_or(ERR)?;
    let Shape::Image { min, max } = image.shape else {
        return Err(ERR.into());
    };
    let reflected = reflected_axes(info);
    for (index, r) in receipts.iter().enumerate() {
        if info.raster_source_ids.binary_search(&r.face_id).is_err() {
            return Err(ERR.into());
        }
        let f = src
            .iter()
            .find(|p| p.id == r.face_id)
            .and_then(|p| face(p, scale, reflected))
            .ok_or(ERR)?;
        let rect = f.bounds(r.center, r.inward, w, h).ok_or(ERR)?;
        let [x, y, u, v] = rect;
        let p = &r.patch;
        if r.vertical != f.vertical
            || r.casing != f.casing
            // Use the same outward pixel rounding as the input image mask.
            || (min.x/size[0]*w as f64).floor() > x as f64
            || (min.y/size[1]*h as f64).floor() > y as f64
            || (max.x/size[0]*w as f64).ceil() < u as f64
            || (max.y/size[1]*h as f64).ceil() < v as f64
            || p.bounds != rect.map(|i| i as u32)
            || p.neutral_ink.len() != AREA
            || p.luma.len() != AREA
            || p.luma
                .iter()
                .zip(&p.neutral_ink)
                .any(|(&v, &ink)| ink && v >= 174)
            || receipts[..index]
                .iter()
                .any(|q| nearby(q, r.vertical, r.center, r.casing))
        {
            return Err(ERR.into());
        }
        let (depth, jambs) = measure(p, f.vertical, r.inward).ok_or(ERR)?;
        if r.depth != depth || r.jambs != jambs.map(|i| r.center - HALF + i) {
            return Err(ERR.into());
        }
    }
    Ok(())
}

fn measured(page: &PageScan) -> Result<Vec<Opening>, String> {
    let Some(info) = &page.pdf_input else {
        return Ok(vec![]);
    };
    if info.raster_cased_windows.is_empty() {
        return Ok(vec![]);
    }
    verify(info, &page.primitives, [page.width, page.height])?;
    let sx = page.width / info.render_width as f64;
    let sy = page.height / info.render_height as f64;
    let mut added: Vec<Opening> = vec![];
    let mut blocked = physical_exclusions(page);
    for o in page.opening_evidence() {
        blocked.push(strip(o.start, o.end, 1.));
        blocked.extend(
            o.swing_observations
                .iter()
                .map(|s| strip(s.hinge, s.closed_tip, (2. * s.leaf_tolerance).max(1.))),
        );
    }
    for r in &info.raster_cased_windows {
        let cross = r.casing as f64 + 0.5 + f64::from(r.inward) * r.depth as f64 * 0.5;
        let [start, end] = r.jambs.map(|j| {
            let along = j as f64 + 0.5;
            if r.vertical {
                Point::new(cross * sx, along * sy)
            } else {
                Point::new(along * sx, cross * sy)
            }
        });
        let frame = strip(
            start,
            end,
            r.depth as f64 * if r.vertical { sx } else { sy },
        );
        if blocked.iter().any(|&b| overlaps(frame, b)) {
            continue;
        }
        blocked.push(frame);
        added.push(Opening {
            id: format!("{PREFIX}{}:{}", page.page_number, added.len() + 1),
            page: page.page_number,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start,
            end,
            hinge: None,
            swing_observations: vec![],
            source_ids: info.source_image_ids.clone(),
            evidence: OpeningEvidence::RasterCasedWindow,
            requires_review: true,
            physical_jambs: None,
        });
    }
    Ok(added)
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
        |o: &Opening| o.id.starts_with(PREFIX) || o.evidence == OpeningEvidence::RasterCasedWindow;
    let first = page
        .openings
        .iter()
        .position(tagged)
        .unwrap_or(page.openings.len());
    let receipts = page
        .pdf_input
        .as_ref()
        .is_some_and(|i| !i.raster_cased_windows.is_empty());
    let routes: Vec<_> = page
        .semantics
        .routing
        .iter()
        .filter(|r| r.entity_id.starts_with(PREFIX))
        .map(|r| serde_json::json!(r))
        .collect();
    let pane = page.window_panes.iter().any(|p| tagged(&p.observation));
    if !receipts && !pane && first == page.openings.len() && routes.is_empty() {
        return Ok(());
    }
    if !enabled || !receipts || pane {
        return Err(ERR.into());
    }
    let base = page.to_mut();
    let saved = base.openings.split_off(first);
    base.semantics
        .routing
        .retain(|r| !r.entity_id.starts_with(PREFIX));
    let windows = measured(base)?;
    if saved != windows
        || windows
            .iter()
            .map(|o| serde_json::json!(route(o)))
            .ne(routes)
    {
        return Err(ERR.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: usize = HALF - 53;
    const RIGHT: usize = HALF + 53;
    fn frame(vertical: bool, inward: i32) -> RasterCoursePatch {
        let mut neutral_ink = vec![false; AREA];
        for x in 0..WIDTH {
            for y in 0..HEIGHT {
                let shoulder = !(LEFT..=RIGHT).contains(&x);
                let dark = if y < OUT {
                    x == HALF
                } else {
                    let j = y - OUT;
                    if shoulder {
                        (5..=21).contains(&j)
                    } else {
                        [0, 11, 12, 24].contains(&j) || ([LEFT, RIGHT].contains(&x) && j <= 24)
                    }
                };
                let k = if inward > 0 { y } else { HEIGHT - 1 - y };
                neutral_ink[if vertical {
                    x * HEIGHT + k
                } else {
                    k * WIDTH + x
                }] = dark;
            }
        }
        RasterCoursePatch {
            bounds: if vertical {
                [0, 0, HEIGHT as u32, WIDTH as u32]
            } else {
                [0, 0, WIDTH as u32, HEIGHT as u32]
            },
            luma: neutral_ink
                .iter()
                .map(|&q| if q { 0 } else { 255 })
                .collect(),
            neutral_ink,
        }
    }
    #[test]
    fn cased_window_uses_jamb_limits_in_four_orientations() {
        for vertical in [true, false] {
            for inward in [-1, 1] {
                assert_eq!(
                    measure(&frame(vertical, inward), vertical, inward),
                    Some((24, [LEFT, RIGHT]))
                );
            }
        }
    }
    #[test]
    fn tables_gaps_and_cross_walls_are_not_glazing() {
        let mut table = frame(false, 1);
        for row in table.neutral_ink.chunks_exact_mut(WIDTH) {
            row[..LEFT].fill(false);
        }
        assert_eq!(measure(&table, false, 1), None);
        let mut passage = frame(false, 1);
        for row in passage
            .neutral_ink
            .chunks_exact_mut(WIDTH)
            .skip(OUT + 11)
            .take(2)
        {
            row[LEFT + 1..RIGHT].fill(false);
        }
        assert_eq!(measure(&passage, false, 1), None);
        let mut crossed = frame(false, 1);
        for row in crossed.neutral_ink.chunks_exact_mut(WIDTH).skip(OUT) {
            row[HALF + 13] = true;
        }
        assert_eq!(measure(&crossed, false, 1), None);
        // A narrower frame inside a projecting sill. Its true jambs
        // terminate at the wall face, five pixels shy of the casing.
        let mut sill = frame(false, 1);
        for row in sill
            .neutral_ink
            .chunks_exact_mut(WIDTH)
            .skip(OUT + 5)
            .take(20)
        {
            row[LEFT + 12] = true;
            row[RIGHT - 12] = true;
        }
        assert_eq!(measure(&sill, false, 1), None);
        let mut uncapped = frame(false, 1);
        for row in uncapped.neutral_ink.chunks_exact_mut(WIDTH) {
            row[RIGHT] = false;
        }
        assert_eq!(measure(&uncapped, false, 1), None);
        let mut unmarked = frame(false, 1);
        unmarked.neutral_ink[..WIDTH * OUT].fill(false);
        assert_eq!(measure(&unmarked, false, 1), None);
    }
    #[test]
    fn raster_window_replay_checks_source_geometry_and_budget() {
        let mut info: PdfInput = serde_json::from_value(serde_json::json!({
            "analysisRevision":1,"route":"raster","threshold":174,
            "vectorPrimitiveCount":0,"sourceImageIds":["image"],"imageCoverage":1.0,
            "renderWidth":400,"renderHeight":400,"rasterSourceIds":["raster:face:1"],"bands":[]
        }))
        .unwrap();
        let source = |name: &str, shape| Primitive {
            id: name.into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape,
        };
        let faces = [
            source(
                "image",
                Shape::Image {
                    min: Point::new(0., 0.),
                    max: Point::new(400., 400.),
                },
            ),
            source(
                "raster:face:1",
                Shape::Line {
                    start: Point::new(140., 200.),
                    end: Point::new(260., 200.),
                },
            ),
        ];
        let mut rgba = vec![255; 400 * 400 * 4];
        let mut eligible = vec![true; 400 * 400];
        let p = frame(false, 1);
        for (y, line) in p.luma.chunks_exact(WIDTH).enumerate() {
            for (x, &gray) in line.iter().enumerate() {
                let k = 4 * ((200 - OUT + y) * 400 + 200 - HALF + x);
                rgba[k..k + 3].fill(gray);
            }
        }
        let size = [400., 400.];
        let mut budget = AREA - 1;
        assert!(collect(&info, &rgba, &eligible, &mut budget, &faces, size).is_empty());
        budget = AREA;
        eligible[400 * 200 + 200] = false;
        assert!(collect(&info, &rgba, &eligible, &mut budget, &faces, size).is_empty());
        eligible.fill(true);
        info.raster_cased_windows = collect(&info, &rgba, &eligible, &mut budget, &faces, size);
        assert_eq!(budget, 0);
        assert_eq!(info.raster_cased_windows.len(), 1);
        assert_eq!(info.raster_cased_windows[0].casing, 200);
        assert!(verify(&info, &faces, size).is_ok());
        assert!(verify(&info, &faces[1..], size).is_err());
        info.raster_cased_windows[0].jambs[0] += 1;
        assert!(verify(&info, &faces, size).is_err());
        info.raster_cased_windows[0].jambs[0] -= 1;
        info.raster_cased_windows[0].center = usize::MAX;
        assert!(verify(&info, &faces, size).is_err());
    }
    #[test]
    fn reflected_window_samples_the_same_column_on_an_exact_pixel_edge() {
        let mut info: PdfInput = serde_json::from_value(serde_json::json!({
            "analysisRevision":1,"route":"raster","threshold":174,
            "vectorPrimitiveCount":0,"sourceImageIds":["image"],"imageCoverage":1.,
            "renderWidth":400,"renderHeight":400,"rasterSourceIds":["raster:face:1"],"bands":[]
        }))
        .unwrap();
        let primitive = |shape| Primitive {
            id: "raster:face:1".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape,
        };
        for vertical in [true, false] {
            let xy = |x, y| {
                if vertical {
                    Point::new(y, x)
                } else {
                    Point::new(x, y)
                }
            };
            let casing = |y| {
                primitive(Shape::Line {
                    start: xy(140., y),
                    end: xy(260., y),
                })
            };
            info.bands = vec![crate::input::raster::RasterBand {
                start: xy(50., 30.),
                end: xy(50., 100.),
                width_pixels: 10.,
                thickness: 10.,
                face_source_ids: ["u".into(), "v".into()],
                hatch: None,
                boundary_coverage: [1.; 2],
                dark_fraction: 0.6,
                mean_luma: 100.,
            }];
            assert_eq!(reflected_axes(&info), [false; 2]);
            assert_eq!(
                face(&casing(200.), [1.; 2], reflected_axes(&info))
                    .unwrap()
                    .casing,
                200
            );
            info.bands[0].start = xy(50., 370.);
            info.bands[0].end = xy(50., 300.);
            let reflected = reflected_axes(&info);
            assert_eq!(face(&casing(200.), [1.; 2], reflected).unwrap().casing, 199);
            assert_eq!(
                face(&casing(200.5), [1.; 2], reflected).unwrap().casing,
                200
            );
            let mut rgba = vec![255; 4 * 400 * 400];
            for (y, line) in frame(false, -1).luma.chunks_exact(WIDTH).enumerate() {
                for (x, &gray) in line.iter().enumerate() {
                    let q = xy((200 - HALF + x) as f64, (199 - IN + y) as f64);
                    let offset = 4 * (q.y as usize * 400 + q.x as usize);
                    rgba[offset..offset + 3].fill(gray);
                }
            }
            let mut image = primitive(Shape::Image {
                min: Point::new(0., 0.),
                max: Point::new(400., 400.),
            });
            image.id = "image".into();
            let src = [image, casing(200.)];
            let mut budget = AREA;
            info.raster_cased_windows = collect(
                &info,
                &rgba,
                &vec![true; 400 * 400],
                &mut budget,
                &src,
                [400.; 2],
            );
            assert_eq!(info.raster_cased_windows.len(), 1);
            assert_eq!(info.raster_cased_windows[0].casing, 199);
            assert_eq!(info.raster_cased_windows[0].depth, 24);
            assert!(verify(&info, &src, [400.; 2]).is_ok());
            info.raster_cased_windows[0].casing += 1;
            assert!(verify(&info, &src, [400.; 2]).is_err());
        }
    }
}
