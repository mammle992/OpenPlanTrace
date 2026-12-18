//! Recover a finite raster wall where an extraction break interrupts its hatch.
use super::super::{hinged_doors::Samples, residual_hatch::Pixels};
use super::{
    BandFootprint, RasterBand, THRESHOLD, bounds, hatch, hatch_quality, native, overlaps,
    protected, section::same_overlap,
};
use crate::{
    input::raster::{
        PdfInput, RasterCoursePatch, RasterHingedDoorReceipt, RasterInterruptedCourseReceipt,
    },
    model::{Point, Primitive, Shape},
};
use std::collections::HashSet;

mod corner_seat;

const MAX_RECEIPTS: usize = 16;
const MAX_WORK: usize = 2_000_000;
const MAX_PATCH: usize = 4_096;
const MAX_PATCH_SIDE: i32 = 128;

fn orient([a, z]: [i32; 2], forward: bool) -> [i32; 2] {
    if forward { [a, z] } else { [-z, -a] }
}

fn native_pair([a, z]: [f64; 2]) -> Option<[i32; 2]> {
    Some([native(a)?, native(z)?])
}

#[derive(Clone, Copy)]
struct Seed {
    vertical: bool,
    forward: bool,
    outward: bool,
    terminal: i32,
    along: [i32; 2],
    cross: [i32; 2],
    pitch: f64,
}

impl Seed {
    fn new(turn: &RasterBand, near: &RasterBand, scale: [f64; 2]) -> Option<Self> {
        let a = BandFootprint::read(turn, scale)?;
        let b = BandFootprint::read(near, scale)?;
        let turn_hatch = turn.hatch.as_ref().filter(|h| hatch_quality(h))?;
        let h = near.hatch.as_ref().filter(|h| hatch_quality(h))?;
        if a.vertical == b.vertical
            || (turn_hatch.mean_pitch_pixels - h.mean_pitch_pixels).abs()
                > h.mean_pitch_pixels * 0.2
        {
            return None;
        }
        let c = native_pair(b.cross)?;
        let near_along = native_pair(b.along)?;
        let arm = native_pair(a.along)?;
        let turn_cross = native_pair(a.cross)?;
        let width = c[1] - c[0];
        if !(18..=40).contains(&width)
            || near_along[1] - near_along[0] < 3 * width
            || arm[1] - arm[0] < 2 * width
        {
            return None;
        }
        let outward = if arm[0] < c[0] - width && (c[0]..(c[0] + width / 2)).contains(&arm[1]) {
            true
        } else if arm[1] > c[1] + width && ((c[1] - width / 2)..=c[1]).contains(&arm[0]) {
            false
        } else {
            return None;
        };
        let forward = if turn_cross[1] < near_along[0] {
            true
        } else if near_along[1] < turn_cross[0] {
            false
        } else {
            return None;
        };
        let terminal = orient(turn_cross, forward)[1];
        let along = orient(near_along, forward);
        if !(1..=width).contains(&(along[0] - terminal)) {
            return None;
        }
        Some(Self {
            vertical: b.vertical,
            forward,
            outward,
            terminal,
            along,
            cross: orient(c, outward),
            pitch: h.mean_pitch_pixels,
        })
    }

    fn span(self, along: [i32; 2], cross: [i32; 2]) -> [i32; 4] {
        bounds(
            self.vertical,
            orient(along, self.forward),
            orient(cross, self.outward),
        )
    }

    fn sample(self, s: Samples<'_>, a: i32, c: i32) -> Option<(u8, bool)> {
        s.at(
            self.vertical,
            if self.forward { a } else { -a - 1 },
            if self.outward { c } else { -c - 1 },
        )
    }

    fn point(self, scale: [f64; 2], along: f64, cross: f64) -> Point {
        let a = if self.forward { along } else { -along };
        let c = if self.outward { cross } else { -cross };
        if self.vertical {
            Point::new(c * scale[0], a * scale[1])
        } else {
            Point::new(a * scale[0], c * scale[1])
        }
    }
}

#[derive(Clone, Copy)]
struct Frame {
    seed: Seed,
    far_cross: [i32; 2],
    far_along: [i32; 2],
    regions: [[i32; 2]; 4],
    across: [i32; 2],
}

impl Frame {
    fn new(seed: Seed, band: &RasterBand, scale: [f64; 2]) -> Option<Self> {
        let far = BandFootprint::read(band, scale)?;
        let h = band.hatch.as_ref().filter(|h| hatch_quality(h))?;
        if far.vertical != seed.vertical
            || (h.mean_pitch_pixels - seed.pitch).abs() > seed.pitch * 0.2
        {
            return None;
        }
        let c = orient(native_pair(far.cross)?, seed.outward);
        let a = orient(native_pair(far.along)?, seed.forward);
        let width = c[1] - c[0];
        let margin = (4. * seed.pitch).ceil() as i32;
        let interruption = a[0] - seed.along[1];
        if c[1] != seed.cross[1]
            || !(1..=width / 3).contains(&(c[0] - seed.cross[0]))
            || a[1] - a[0] < 3 * width
            || !(2 * margin..=4 * width).contains(&interruption)
        {
            return None;
        }
        Some(Self {
            seed,
            far_cross: c,
            far_along: a,
            regions: [
                [seed.terminal, seed.along[1]],
                [seed.along[1] - margin, a[0] + margin],
                a,
                [a[1] - margin, a[1] + 2 * margin],
            ],
            across: [seed.cross[0] - 2, seed.cross[1]],
        })
    }

    fn boxes(self) -> [[i32; 4]; 4] {
        self.regions.map(|a| self.seed.span(a, self.across))
    }

    fn measure(
        self,
        r: &RasterInterruptedCourseReceipt,
        dims: [usize; 2],
        doors: &[RasterHingedDoorReceipt],
    ) -> Option<Measure> {
        let boxes = self.boxes();
        if boxes.into_iter().any(|b| !valid(b, dims)) {
            return None;
        }
        let [p0, p1, p2]: &[RasterCoursePatch; 3] = r.core_patches.as_slice().try_into().ok()?;
        let patches = [p0, p1, p2, &r.stop_patch];
        let s = [
            Samples::from_patch(p0, boxes[0])?,
            Samples::from_patch(p1, boxes[1])?,
            Samples::from_patch(p2, boxes[2])?,
            Samples::from_patch(&r.stop_patch, boxes[3])?,
        ];
        if !patches.windows(2).all(|p| same_overlap(p[0], p[1])) {
            return None;
        }
        let [f0, f1] = [self.across[0], self.across[0] + 1];
        let sample = |p, a, c| self.seed.sample(p, a, c).unwrap_or((0, false));
        let lit = |p, a, c| sample(p, a, c).0 >= 210;
        let floor = (self.seed.terminal..self.seed.along[0]).find(|&a| {
            [a, a + 1]
                .into_iter()
                .all(|t| lit(s[0], t, f0) && lit(s[0], t, f1))
        })?;
        let wall_end = self.far_along[1];
        let search = (2. * self.seed.pitch).ceil() as i32;
        let crossing = (wall_end - search..wall_end + search).find(|&a| {
            [a, a + 1].into_iter().all(|t| {
                [f0, f1, f1 + 1]
                    .into_iter()
                    .all(|c| sample(s[3], t, c).0 < THRESHOLD)
            })
        })?;
        let stop = crossing - 1;
        let as_measured = [
            [floor, self.regions[0][1]],
            self.regions[1],
            [self.regions[2][0], stop],
        ];
        if stop <= self.regions[1][1] || stop > wall_end || floor >= self.seed.along[0] {
            return None;
        }
        let cells = |c, check: &dyn Fn((u8, bool)) -> bool| {
            s[..3]
                .iter()
                .zip(as_measured)
                .all(|(&p, a)| (a[0]..a[1]).all(|y| check(sample(p, y, c))))
        };
        let pinch = self.far_cross[0];
        let inner = (pinch - 2..=pinch + 2)
            .rev()
            .find(|&x| cells(x, &|(_, neutral)| neutral))?;
        let nominal = self.far_cross[1] - pinch;
        let outward = (inner + (nominal / 2).max(8)..self.across[1] - 2).find(|&x| {
            cells(x, &|(l, _)| l < THRESHOLD)
                && cells(x + 2, &|(l, _)| l >= 200)
                && s[..3].iter().zip(as_measured).all(|(&p, a)| {
                    let count = (a[0]..a[1]).filter(|&y| sample(p, y, x).1).count();
                    count as f64 >= 0.9 * f64::from(a[1] - a[0])
                })
        })?;
        let aperture_window = (3. * self.seed.pitch).floor().max(8.) as i32;
        let end = self.regions[3][1];
        if !(crossing + 2..=end - aperture_window).any(|a| {
            (a..a + aperture_window).all(|t| {
                [inner - 1, inner, inner + 1]
                    .into_iter()
                    .all(|c| lit(s[3], t, c))
            })
        }) {
            return None;
        }
        for (i, range) in as_measured.into_iter().enumerate() {
            let a = orient(range, self.seed.forward);
            let c = orient([inner + 1, outward], self.seed.outward);
            let [x, y, u, v] = boxes[i];
            let k = if self.seed.vertical { [y, x] } else { [x, y] };
            let p = hatch::measure(
                &patches[i].luma,
                (u - x) as usize,
                (v - y) as usize,
                self.seed.vertical,
                (a[0] - k[0]) as usize,
                (a[1] - k[0]) as usize,
                (c[0] - k[1]) as usize,
                (c[1] - k[1]) as usize,
                [0.5, 0.5],
                None,
            )?;
            if !hatch_quality(&p)
                || (p.mean_pitch_pixels - self.seed.pitch).abs() > self.seed.pitch * 0.2
            {
                return None;
            }
        }
        let body = self.seed.span([floor, stop], [inner, outward + 1]);
        if protected(body, doors) {
            return None;
        }
        Some(Measure {
            along: [floor, stop],
            cross: [inner, outward + 1],
            body,
        })
    }
}

#[derive(Clone, Copy)]
struct Measure {
    along: [i32; 2],
    cross: [i32; 2],
    body: [i32; 4],
}

fn valid([x, y, u, v]: [i32; 4], dims: [usize; 2]) -> bool {
    x >= 0
        && y >= 0
        && u as usize <= dims[0]
        && v as usize <= dims[1]
        && (1..=MAX_PATCH_SIDE).contains(&(u - x))
        && (1..=MAX_PATCH_SIDE).contains(&(v - y))
        && ((u - x) * (v - y)) as usize <= MAX_PATCH
}

pub(in crate::input::raster::extract) fn collect_interrupted_courses(
    pixels: &Pixels<'_>,
    bands: &[RasterBand],
    doors: &[RasterHingedDoorReceipt],
) -> Vec<RasterInterruptedCourseReceipt> {
    collect(pixels, bands, doors).unwrap_or_default()
}

fn collect(
    pixels: &Pixels<'_>,
    bands: &[RasterBand],
    doors: &[RasterHingedDoorReceipt],
) -> Option<Vec<RasterInterruptedCourseReceipt>> {
    let mut work = MAX_WORK;
    let mut result: Vec<(Measure, RasterInterruptedCourseReceipt)> = vec![];
    let scale = pixels.scale;
    let dims = [pixels.width, pixels.height];
    let s = Samples::from_pixels(pixels);
    let thick: Vec<_> = bands
        .iter()
        .enumerate()
        .filter(|(_, b)| b.hatch.as_ref().is_some_and(hatch_quality))
        .collect();
    for &(turn_band_index, turn) in &thick {
        work = work.checked_sub(thick.len())?;
        for &(near_band_index, near) in &thick {
            let Some(seed) = Seed::new(turn, near, scale) else {
                continue;
            };
            work = work.checked_sub(thick.len())?;
            for &(far_band_index, far) in &thick {
                let Some(f) = Frame::new(seed, far, scale) else {
                    continue;
                };
                let bounds = f.boxes();
                if bounds.into_iter().any(|b| !valid(b, dims)) {
                    continue;
                }
                work = work.checked_sub(
                    bounds
                        .into_iter()
                        .map(|[x, y, u, v]| ((u - x) * (v - y)) as usize)
                        .sum::<usize>()
                        * 12,
                )?;
                let [a, b, c, d] = bounds;
                let [Some(first), Some(middle), Some(last), Some(stop_patch)] =
                    [a, b, c, d].map(|rect| s.capture(rect))
                else {
                    continue;
                };
                let receipt = RasterInterruptedCourseReceipt {
                    turn_band_index,
                    near_band_index,
                    far_band_index,
                    core_patches: vec![first, middle, last],
                    stop_patch,
                };
                if let Some(m) = f.measure(&receipt, dims, doors) {
                    result.push((m, receipt));
                    if result.len() > MAX_RECEIPTS {
                        return None;
                    }
                }
            }
        }
    }
    Some(
        result
            .iter()
            .enumerate()
            .filter(|&(i, (m, _))| {
                !result
                    .iter()
                    .enumerate()
                    .any(|(j, (other, _))| i != j && overlaps(m.body, other.body))
            })
            .map(|(_, (_, r))| r.clone())
            .collect(),
    )
}

pub(crate) struct VerifiedRasterInterruptedCourse {
    pub start: Point,
    pub end: Point,
    pub thickness: f64,
    pub turn_start: Point,
    pub turn_end: Point,
    pub turn_thickness: f64,
    pub turn_sources: [String; 2],
    pub source_ids: Vec<String>,
    pub corner_seat: Option<[Point; 5]>,
}

pub(crate) fn verified_interrupted_courses(
    info: &PdfInput,
    sources: &[Primitive],
    width: f64,
    height: f64,
) -> Result<Vec<VerifiedRasterInterruptedCourse>, String> {
    let rows = &info.raster_interrupted_courses;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let dims = [info.render_width, info.render_height];
    let fail = || {
        "raster interrupted course disagrees with its measured rails, hatch or terminal".to_string()
    };
    let key = |r: &RasterInterruptedCourseReceipt| {
        [r.turn_band_index, r.near_band_index, r.far_band_index]
    };
    if !info.allows_raster_recovery()
        || info.threshold != THRESHOLD
        || dims.contains(&0)
        || rows.len() > MAX_RECEIPTS
        || rows.windows(2).any(|p| key(&p[0]) >= key(&p[1]))
    {
        return Err(fail());
    }
    let scale = [width / dims[0] as f64, height / dims[1] as f64];
    let ids: HashSet<_> = sources.iter().map(|p| p.id.as_str()).collect();
    let mut seen = vec![];
    let mut result = vec![];
    for r in rows {
        let bands =
            [r.turn_band_index, r.near_band_index, r.far_band_index].map(|i| info.bands.get(i));
        let [Some(turn), Some(near), Some(far)] = bands else {
            return Err(fail());
        };
        let seed = Seed::new(turn, near, scale).ok_or_else(fail)?;
        let f = Frame::new(seed, far, scale).ok_or_else(fail)?;
        let m = f
            .measure(r, dims, &info.raster_hinged_doors)
            .ok_or_else(fail)?;
        if seen.iter().any(|&q| overlaps(q, m.body)) {
            return Err(fail());
        }
        seen.push(m.body);
        let center = f64::from(m.cross[0] + m.cross[1]) * 0.5;
        let [mut start, mut end] = m.along.map(|t| seed.point(scale, f64::from(t), center));
        if !seed.forward {
            std::mem::swap(&mut start, &mut end);
        }
        let mut source_ids: Vec<_> = [turn, near, far]
            .into_iter()
            .flat_map(|b| b.face_source_ids.iter())
            .cloned()
            .collect();
        if source_ids.iter().any(|s| !ids.contains(s.as_str())) {
            return Err(fail());
        }
        let [x, y, u, v] = m.body;
        let body_lo = Point::new(f64::from(x) * scale[0], f64::from(y) * scale[1]);
        let body_hi = Point::new(f64::from(u) * scale[0], f64::from(v) * scale[1]);
        let image_ids: HashSet<_> = info.source_image_ids.iter().map(String::as_str).collect();
        let images=sources.iter().filter(|p|image_ids.contains(p.id.as_str()) && matches!(p.shape,
            Shape::Image {min,max} if min.x<=body_lo.x && min.y<=body_lo.y && max.x>=body_hi.x && max.y>=body_hi.y
        )).map(|p|p.id.clone()).collect::<Vec<_>>();
        if images.is_empty() {
            return Err(fail());
        }
        source_ids.extend(images);
        source_ids.sort_unstable();
        source_ids.dedup();
        result.push(VerifiedRasterInterruptedCourse {
            start,
            end,
            thickness: f64::from(m.cross[1] - m.cross[0]) * scale[usize::from(!seed.vertical)],
            turn_start: turn.start,
            turn_end: turn.end,
            turn_thickness: turn.thickness,
            turn_sources: turn.face_source_ids.clone(),
            source_ids,
            corner_seat: corner_seat::path(f, m, turn, r, scale, &info.raster_hinged_doors),
        });
    }
    Ok(result)
}
