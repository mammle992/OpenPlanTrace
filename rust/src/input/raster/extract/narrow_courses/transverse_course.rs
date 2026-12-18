//! Measured stock between two earlier, source-authenticated wall courses.
use super::super::{hinged_doors::Samples, residual_hatch::Pixels};
use super::{
    BandFootprint, RasterBand, THRESHOLD, bounds, hatch, hatch_quality, native, overlaps,
    protected, section::same_overlap, verified_corner_courses, verified_jamb_returns,
};
use crate::{
    input::raster::{
        PdfInput, RasterCornerCourseReceipt, RasterCoursePatch, RasterHingedDoorReceipt,
        RasterJambReturnReceipt, RasterJambStockReceipt, RasterTransverseCourseReceipt,
    },
    model::{Point, Primitive},
};

const MAX_PATCH: usize = 4_096;
const MAX_SIDE: i32 = 128;
const MAX_RECEIPTS: usize = 16;
const MAX_WORK: usize = 2_000_000;

#[derive(Clone, Copy)]
struct Direction(bool);

impl Direction {
    fn span(self, [a, z]: [i32; 2]) -> [i32; 2] {
        if self.0 { [a, z] } else { [-z, -a] }
    }

    fn cell(self, v: i32) -> i32 {
        if self.0 { v } else { -v - 1 }
    }

    fn point(self, v: f64) -> f64 {
        if self.0 { v } else { -v }
    }
}

#[derive(Clone, Copy)]
struct NativeBand {
    vertical: bool,
    along: [i32; 2],
    cross: [i32; 2],
}

impl NativeBand {
    fn read(b: &RasterBand, scale: [f64; 2]) -> Option<Self> {
        let b = BandFootprint::read(b, scale)?;
        let [a, z] = b.along.map(native);
        let [x, y] = b.cross.map(native);
        Some(Self {
            vertical: b.vertical,
            along: [a?, z?],
            cross: [x?, y?],
        })
    }

    fn from_patch(p: &RasterCoursePatch, vertical: bool) -> Option<Self> {
        let k = usize::from(vertical);
        let [x, y, u, v] = p.bounds.map(|n| (n <= 32_768).then_some(n as i32));
        let a = [x?, y?, u?, v?];
        let along = [a[k], a[k + 2]];
        let cross = [a[1 - k], a[3 - k]];
        (along[0] < along[1] && cross[0] < cross[1]).then_some(Self {
            vertical,
            along,
            cross,
        })
    }
}

struct Inputs<'a> {
    bands: &'a [RasterBand],
    jambs: &'a [RasterJambStockReceipt],
    west: &'a [RasterJambReturnReceipt],
    east: &'a [RasterCornerCourseReceipt],
    scale: [f64; 2],
}

#[derive(Clone, Copy)]
struct Seed {
    vertical: bool,
    longitudinal: Direction,
    transverse: Direction,
    west_end: i32,
    east_inside: i32,
    cross: [i32; 2],
    slab_end: i32,
    pitch: f64,
}

impl Inputs<'_> {
    fn seed(&self, west_index: usize, east_index: usize) -> Option<(Seed, &RasterBand)> {
        let w = self.west.get(west_index)?;
        let j = self.jambs.get(w.jamb_stock_index)?;
        let west = self.bands.get(j.return_band_index)?;
        let p = NativeBand::read(west, self.scale)?;
        let h = west.hatch.as_ref().filter(|h| hatch_quality(h))?;
        let cap = BandFootprint::read(self.bands.get(w.incoming_band_index)?, self.scale)?;
        let corner = self.east.get(east_index)?;
        let old_ne = NativeBand::read(self.bands.get(corner.incoming_band_index)?, self.scale)?;
        let patch = NativeBand::from_patch(&corner.body, !p.vertical)?;
        if p.vertical == old_ne.vertical || cap.vertical != old_ne.vertical {
            return None;
        }
        let longitudinal = if p.along[1] < patch.cross[0] {
            Direction(true)
        } else if patch.cross[1] < p.along[0] {
            Direction(false)
        } else {
            return None;
        };
        let transverse = if old_ne.along[1] < patch.along[0] {
            Direction(true)
        } else if patch.along[1] < old_ne.along[0] {
            Direction(false)
        } else {
            return None;
        };
        let cross = transverse.span(p.cross);
        if transverse.span(patch.along)[0] != cross[1] {
            return None;
        }
        let cap_tip = native(cap.along[usize::from(transverse.0)])?;
        let slab_end = if transverse.0 { cap_tip } else { -cap_tip };
        let width = cross[1] - cross[0];
        let east_inside = longitudinal.span(patch.cross)[0] + 1;
        let west_end = longitudinal.span(p.along)[1];
        if !(16..=36).contains(&width)
            || east_inside - west_end > MAX_SIDE * 2
            || east_inside - west_end < 4 * width
            || slab_end - cross[0] < 5
            || cross[1] - slab_end < 9
        {
            return None;
        }
        Some((
            Seed {
                vertical: p.vertical,
                longitudinal,
                transverse,
                west_end,
                east_inside,
                cross,
                slab_end,
                pitch: h.mean_pitch_pixels,
            },
            west,
        ))
    }
}

#[derive(Clone, Copy)]
struct Frame {
    seed: Seed,
    lead_end: i32,
    first_raw: [i32; 2],
    second_raw: [i32; 2],
    end: i32,
    split: i32,
}

impl Frame {
    fn new(
        seed: Seed,
        west: &RasterBand,
        mid: &RasterBand,
        far: &RasterBand,
        scale: [f64; 2],
    ) -> Option<Self> {
        let c = NativeBand::read(mid, scale)?;
        let d = NativeBand::read(far, scale)?;
        let m = mid.hatch.as_ref().filter(|h| hatch_quality(h))?;
        let f = far.hatch.as_ref().filter(|h| hatch_quality(h))?;
        let i = usize::from(seed.transverse.0);
        if c.vertical != seed.vertical
            || d.vertical != seed.vertical
            || mid.face_source_ids[i] != west.face_source_ids[i]
            || far.face_source_ids[i] != west.face_source_ids[i]
            || (m.mean_pitch_pixels - seed.pitch).abs() > seed.pitch * 0.2
            || (f.mean_pitch_pixels - seed.pitch).abs() > seed.pitch * 0.2
        {
            return None;
        }
        let width = seed.cross[1] - seed.cross[0];
        let extended = seed.transverse.span(d.cross);
        if seed.transverse.span(c.cross) != seed.cross
            || extended[1] != seed.cross[1]
            || !(0..=1).contains(&(seed.cross[0] - extended[0]))
        {
            return None;
        }
        let first_raw = seed.longitudinal.span(c.along);
        let second_raw = seed.longitudinal.span(d.along);
        let head_gap = first_raw[0] - seed.west_end;
        let handoff = second_raw[0] - first_raw[1];
        let end = second_raw[1];
        if !(8..=width).contains(&head_gap)
            || handoff < 1
            || f64::from(handoff) > seed.pitch * 2.
            || first_raw[1] - first_raw[0] < 2 * width
            || second_raw[1] - second_raw[0] < 2 * width
            || !(1..=width / 2).contains(&(seed.east_inside - end))
        {
            return None;
        }
        let split = second_raw[0] + ((4. * seed.pitch).ceil() as i32);
        Some(Self {
            seed,
            lead_end: first_raw[0] - 1,
            first_raw,
            second_raw,
            end,
            split,
        })
    }

    fn rect(self, a: [i32; 2], c: [i32; 2]) -> [i32; 4] {
        bounds(
            self.seed.vertical,
            self.seed.longitudinal.span(a),
            self.seed.transverse.span(c),
        )
    }

    fn at(self, s: Samples<'_>, a: i32, c: i32) -> Option<(u8, bool)> {
        s.at(
            self.seed.vertical,
            self.seed.longitudinal.cell(a),
            self.seed.transverse.cell(c),
        )
    }

    fn ink(self, s: Samples<'_>, a: i32, c: i32) -> bool {
        self.at(s, a, c).is_some_and(|(v, _)| v < THRESHOLD)
    }

    fn rails(self, s: Samples<'_>, t: i32) -> bool {
        let [_, floor] = self.seed.cross;
        [
            self.seed.slab_end - 3,
            self.seed.slab_end - 2,
            floor - 2,
            floor - 1,
        ]
        .into_iter()
        .all(|c| self.ink(s, t, c))
    }

    fn neutral_rails(self, s: Samples<'_>, t: i32) -> bool {
        let upper = self.seed.slab_end - 3;
        let lower = self.seed.cross[1] - 2;
        [upper, lower].into_iter().all(|r| {
            [r, r + 1]
                .into_iter()
                .any(|c| self.at(s, t, c).is_some_and(|(_, neutral)| neutral))
        })
    }

    fn halo(self) -> [i32; 2] {
        [self.seed.cross[0] - 1, self.seed.cross[1] + 1]
    }

    fn head_bounds(self) -> [i32; 4] {
        let start = self.seed.west_end - ((8. * self.seed.pitch).ceil() as i32).max(28);
        self.rect([start, self.lead_end], self.halo())
    }

    fn main_start(self, s: Samples<'_>) -> Option<i32> {
        let top = self.seed.cross[0];
        (self.first_raw[0]..=self.first_raw[0] + self.seed.pitch.ceil() as i32).find(|&a| {
            let l = self.at(s, a, top - 1).map_or(0, |(l, _)| l);
            let p = self.at(s, a, top).map_or(255, |(l, _)| l);
            l >= 210 && l.saturating_sub(p) >= 32 && p < THRESHOLD && self.rails(s, a)
        })
    }

    fn body_bounds(self, start: i32) -> [[i32; 4]; 2] {
        [
            self.rect([start, self.split], self.halo()),
            self.rect([self.split, self.end], self.halo()),
        ]
    }

    fn short_bounds(self, start: i32) -> [i32; 4] {
        self.rect([self.lead_end - 1, start + 1], self.halo())
    }

    fn corner_bounds(self) -> [i32; 4] {
        self.rect(
            [self.end - 1, self.seed.east_inside + 4],
            [self.seed.slab_end - 3, self.seed.cross[1] + 2],
        )
    }

    fn phase(self, p: &RasterCoursePatch, bb: [i32; 4], along: [i32; 2]) -> bool {
        let [x, y, u, v] = bb;
        let [l, h] = self
            .seed
            .transverse
            .span([self.seed.slab_end, self.seed.cross[1] - 2]);
        let [a, z] = self.seed.longitudinal.span(along);
        let (t, c) = if self.seed.vertical { (y, x) } else { (x, y) };
        hatch::measure(
            &p.luma,
            (u - x) as usize,
            (v - y) as usize,
            self.seed.vertical,
            (a - t) as usize,
            (z - t) as usize,
            (l - c) as usize,
            (h - c) as usize,
            [0.5, 0.5],
            None,
        )
        .is_some_and(|h| {
            hatch_quality(&h)
                && (h.mean_pitch_pixels - self.seed.pitch).abs() <= self.seed.pitch * 0.2
        })
    }

    fn head(self, p: &RasterCoursePatch, old: &RasterJambReturnReceipt) -> Option<i32> {
        let bb = self.head_bounds();
        let s = Samples::from_patch(p, bb)?;
        if !old.course_patches.iter().any(|q| same_overlap(p, q)) {
            return None;
        }
        let [top, floor] = self.seed.cross;
        let a = self.seed.west_end;
        let dense = self.seed.slab_end - 2;
        let all = |t, c| self.at(s, t, c).is_some_and(|(_, ink)| ink);
        let retained =
            (top..dense).find(|&c| (c..=dense).all(|y| (a..self.lead_end).all(|t| all(t, y))))?;
        if retained > self.seed.slab_end - 4
            || (a..self.lead_end).any(|t| !self.rails(s, t) || self.ink(s, t, floor))
        {
            return None;
        }
        let [x, y, u, v] = bb;
        let along = if self.seed.vertical { [y, v] } else { [x, u] };
        if !self.phase(p, bb, self.seed.longitudinal.span(along)) {
            return None;
        }
        let c = (self.seed.slab_end + floor - 2) / 2;
        let sample = |t| {
            [c - 1, c, c + 1]
                .iter()
                .map(|&r| u16::from(self.at(s, t, r).map_or(255, |(luma, _)| luma)))
                .sum::<u16>()
        };
        let mut sorted = (a..self.lead_end).map(sample).collect::<Vec<_>>();
        sorted.sort_unstable();
        let low = sorted[sorted.len() / 10];
        let high = sorted[sorted.len() * 9 / 10];
        let limit = (low + high) / 2;
        let runs = (a..self.lead_end)
            .filter(|&i| sample(i) < limit && (i == a || sample(i - 1) >= limit))
            .count();
        (high - low >= 96
            && runs >= 3
            && runs as f64 >= (self.lead_end - a) as f64 / (1.7 * self.seed.pitch))
            .then_some(retained)
    }

    fn verify(
        self,
        r: &RasterTransverseCourseReceipt,
        west: &RasterJambReturnReceipt,
        east: &RasterCornerCourseReceipt,
        image: [usize; 2],
        doors: &[RasterHingedDoorReceipt],
    ) -> Option<Measured> {
        if !valid(self.head_bounds(), image) || !valid(self.corner_bounds(), image) {
            return None;
        }
        let p = r.short_seat.bounds.map(|v| v as i32);
        if !valid(p, image) {
            return None;
        }
        let s = Samples::from_patch(&r.short_seat, p)?;
        let start = self.main_start(s)?;
        if !(1..=self.seed.pitch.floor() as i32).contains(&(start - self.lead_end))
            || p != self.short_bounds(start)
            || !same_overlap(&r.short_seat, &r.head)
            || !same_overlap(&r.short_seat, &r.body[0])
        {
            return None;
        }
        if !(self.lead_end..=start).all(|t| {
            self.rails(s, t) && self.neutral_rails(s, t) && !self.ink(s, t, self.seed.cross[1])
        }) {
            return None;
        }
        let head_top = self.head(&r.head, west)?;
        let mut used = vec![
            self.rect(
                [self.seed.west_end, self.lead_end],
                [head_top, self.seed.cross[1]],
            ),
            self.rect([start, self.end], self.seed.cross),
            p,
            self.corner_bounds(),
        ];
        let bb = self.body_bounds(start);
        if bb.into_iter().any(|q| !valid(q, image)) {
            return None;
        }
        for (part, (extent, along)) in r.body.iter().zip(
            bb.into_iter()
                .zip([[start, self.split], [self.split, self.end]]),
        ) {
            let t = Samples::from_patch(part, extent)?;
            if !(along[0]..along[1]).all(|a| {
                self.rails(t, a)
                    && self.neutral_rails(t, a)
                    && self.ink(t, a, self.seed.cross[0])
                    && !self.ink(t, a, self.seed.cross[1])
            }) || !self.phase(part, extent, along)
            {
                return None;
            }
        }
        let offset = ((3. * self.seed.pitch).ceil() as i32).max(12);
        let near = self.first_raw[1] - offset;
        let far = self.second_raw[0] + offset;
        if near < start || far > self.split || !self.phase(&r.body[0], bb[0], [near, far]) {
            return None;
        }
        let k = Samples::from_patch(&r.corner_seat, self.corner_bounds())?;
        // The two earlier body witnesses bound this unfilled seat. Luma
        // preserves the continuous lower pen under the printed overlay.
        if !same_overlap(&r.corner_seat, &r.body[1])
            || !same_overlap(&r.corner_seat, &east.north_seat)
            || !(self.end - 1..=self.seed.east_inside + 2).all(|t| self.rails(k, t))
            || !self.ink(k, self.seed.east_inside + 2, self.seed.cross[1])
        {
            return None;
        }
        used.extend(bb);
        if used.into_iter().any(|q| protected(q, doors)) {
            return None;
        }
        Some(Measured { start, head_top })
    }
}

#[derive(Clone, Copy)]
struct Measured {
    start: i32,
    head_top: i32,
}

fn valid([x, y, u, v]: [i32; 4], image: [usize; 2]) -> bool {
    x >= 0
        && y >= 0
        && u as usize <= image[0]
        && v as usize <= image[1]
        && (1..=MAX_SIDE).contains(&(u - x))
        && (1..=MAX_SIDE).contains(&(v - y))
        && ((u - x) * (v - y)) as usize <= MAX_PATCH
}

#[allow(clippy::too_many_arguments)]
pub(in crate::input::raster::extract) fn collect_transverse_courses(
    pixels: &Pixels<'_>,
    bands: &[RasterBand],
    doors: &[RasterHingedDoorReceipt],
    jamb_stocks: &[RasterJambStockReceipt],
    jamb_returns: &[RasterJambReturnReceipt],
    corner_courses: &[RasterCornerCourseReceipt],
) -> Vec<RasterTransverseCourseReceipt> {
    collect(
        pixels,
        bands,
        doors,
        jamb_stocks,
        jamb_returns,
        corner_courses,
    )
    .unwrap_or_default()
}

fn collect(
    pixels: &Pixels<'_>,
    bands: &[RasterBand],
    doors: &[RasterHingedDoorReceipt],
    jamb_stocks: &[RasterJambStockReceipt],
    west: &[RasterJambReturnReceipt],
    east: &[RasterCornerCourseReceipt],
) -> Option<Vec<RasterTransverseCourseReceipt>> {
    if west.is_empty() || east.is_empty() {
        return Some(vec![]);
    }
    let inputs = Inputs {
        bands,
        jambs: jamb_stocks,
        west,
        east,
        scale: pixels.scale,
    };
    let s = Samples::from_pixels(pixels);
    let image = [pixels.width, pixels.height];
    let mut work = MAX_WORK;
    let mut result = Vec::new();
    let mut occupied = Vec::new();
    for (i, w) in west.iter().enumerate() {
        let mut choice: Option<([i32; 4], RasterTransverseCourseReceipt)> = None;
        let mut ambiguous = false;
        'ends: for (j, e) in east.iter().enumerate() {
            let Some((seed, old)) = inputs.seed(i, j) else {
                continue;
            };
            work = work.checked_sub(bands.len())?;
            for (m, mid) in bands.iter().enumerate() {
                let Some(native) = NativeBand::read(mid, pixels.scale) else {
                    continue;
                };
                let begin = seed.longitudinal.span(native.along)[0] - seed.west_end;
                if native.vertical != seed.vertical
                    || !(8..=seed.cross[1] - seed.cross[0]).contains(&begin)
                {
                    continue;
                }
                work = work.checked_sub(bands.len())?;
                for (f, far) in bands.iter().enumerate() {
                    let Some(frame) = Frame::new(seed, old, mid, far, pixels.scale) else {
                        continue;
                    };
                    let Some(start) = frame.main_start(s) else {
                        continue;
                    };
                    let [a, b] = frame.body_bounds(start);
                    let boxes = [
                        frame.head_bounds(),
                        a,
                        b,
                        frame.short_bounds(start),
                        frame.corner_bounds(),
                    ];
                    if boxes.into_iter().any(|q| !valid(q, image)) {
                        continue;
                    }
                    work = work.checked_sub(
                        boxes
                            .into_iter()
                            .map(|[x, y, u, v]| (u - x) * (v - y))
                            .sum::<i32>() as usize
                            * 12,
                    )?;
                    let [
                        Some(head),
                        Some(first),
                        Some(second),
                        Some(short_seat),
                        Some(corner_seat),
                    ] = boxes.map(|rect| s.capture(rect))
                    else {
                        continue;
                    };
                    let r = RasterTransverseCourseReceipt {
                        jamb_return_index: i,
                        corner_course_index: j,
                        middle_band_index: m,
                        far_band_index: f,
                        head,
                        body: [first, second],
                        short_seat,
                        corner_seat,
                    };
                    if frame.verify(&r, w, e, image, doors).is_none() {
                        continue;
                    }
                    if choice.is_some() {
                        ambiguous = true;
                        break 'ends;
                    }
                    choice = Some((frame.rect([seed.west_end, frame.end], seed.cross), r));
                }
            }
        }
        if !ambiguous
            && let Some((q, r)) = choice
            && !occupied.iter().any(|&x| overlaps(x, q))
        {
            occupied.push(q);
            result.push(r);
        }
    }
    (result.len() <= MAX_RECEIPTS).then_some(result)
}

pub(crate) struct VerifiedTransverseBody {
    pub start: Point,
    pub end: Point,
    pub thickness: f64,
}

pub(crate) struct VerifiedRasterTransverseCourse {
    pub west: VerifiedTransverseBody,
    pub east: VerifiedTransverseBody,
    pub head: VerifiedTransverseBody,
    pub body: VerifiedTransverseBody,
    pub west_cap: Vec<Point>,
    pub short_seat: Vec<Point>,
    pub corner_seat: Vec<Point>,
    pub source_ids: Vec<String>,
}

pub(crate) fn verified_transverse_courses(
    info: &PdfInput,
    sources: &[Primitive],
    page_width: f64,
    page_height: f64,
) -> Result<Vec<VerifiedRasterTransverseCourse>, String> {
    let records = &info.raster_transverse_courses;
    if records.is_empty() {
        return Ok(vec![]);
    }
    if !info.allows_raster_recovery()
        || info.threshold != THRESHOLD
        || info.render_width == 0
        || info.render_height == 0
        || records.len() > MAX_RECEIPTS
        || records
            .windows(2)
            .any(|q| q[0].jamb_return_index >= q[1].jamb_return_index)
    {
        return Err("invalid transverse course inventory".into());
    }
    let w = verified_jamb_returns(info, sources, page_width, page_height)?;
    let e = verified_corner_courses(info, sources, page_width, page_height)?;
    let image = [info.render_width, info.render_height];
    let scale = [page_width / image[0] as f64, page_height / image[1] as f64];
    let inputs = Inputs {
        bands: &info.bands,
        jambs: &info.raster_jamb_stocks,
        west: &info.raster_jamb_returns,
        east: &info.raster_corner_courses,
        scale,
    };
    let failure =
        || "raster transverse course disagrees with its measured body or seats".to_string();
    let mut used = Vec::new();
    let mut result = Vec::new();
    for r in records {
        let (seed, old) = inputs
            .seed(r.jamb_return_index, r.corner_course_index)
            .ok_or_else(failure)?;
        let mid = info.bands.get(r.middle_band_index).ok_or_else(failure)?;
        let far = info.bands.get(r.far_band_index).ok_or_else(failure)?;
        let f = Frame::new(seed, old, mid, far, scale).ok_or_else(failure)?;
        let mw = w.get(r.jamb_return_index).ok_or_else(failure)?;
        let me = e.get(r.corner_course_index).ok_or_else(failure)?;
        let m = f
            .verify(
                r,
                &inputs.west[r.jamb_return_index],
                &inputs.east[r.corner_course_index],
                image,
                &info.raster_hinged_doors,
            )
            .ok_or_else(failure)?;
        let q = f.rect([seed.west_end, f.end], seed.cross);
        if used.iter().any(|&x| overlaps(x, q)) {
            return Err(failure());
        }
        used.push(q);
        let xy = |a: f64, c: f64| {
            let a = seed.longitudinal.point(a);
            let c = seed.transverse.point(c);
            if seed.vertical {
                Point::new(c * scale[0], a * scale[1])
            } else {
                Point::new(a * scale[0], c * scale[1])
            }
        };
        let short_y = f64::from(m.head_top + seed.cross[1]) * 0.5;
        let mid_y = f64::from(seed.cross[0] + seed.cross[1]) * 0.5;
        let lead = f64::from(f.lead_end);
        let b = f64::from(m.start);
        let a = f64::from(seed.west_end);
        let z = f64::from(f.end);
        let tip = f64::from(seed.cross[1]);
        let half_rail = f64::from(seed.slab_end) - 2.5;
        let lip = tip - 1.5;
        let turn = f64::from(seed.east_inside) + 2.5;
        let normalize = |[a, b]: [f64; 2], y: f64, h: f64| {
            let [start, end] = if seed.longitudinal.0 {
                [xy(a, y), xy(b, y)]
            } else {
                [xy(b, y), xy(a, y)]
            };
            VerifiedTransverseBody {
                start,
                end,
                thickness: h * scale[usize::from(!seed.vertical)],
            }
        };
        let head = normalize([a, lead], short_y, f64::from(seed.cross[1] - m.head_top));
        let body = normalize([b, z], mid_y, f64::from(seed.cross[1] - seed.cross[0]));
        let east_top = *me.north_path.last().ok_or_else(failure)?;
        let old_end = [mw.start, mw.end][usize::from(seed.longitudinal.0)];
        let mut source_ids = mw.source_ids.clone();
        source_ids.extend(
            me.source_ids
                .iter()
                .chain(&mid.face_source_ids)
                .chain(&far.face_source_ids)
                .cloned(),
        );
        source_ids.sort_unstable();
        source_ids.dedup();
        result.push(VerifiedRasterTransverseCourse {
            west: VerifiedTransverseBody {
                start: mw.start,
                end: mw.end,
                thickness: mw.thickness,
            },
            east: VerifiedTransverseBody {
                start: me.start,
                end: me.end,
                thickness: me.thickness,
            },
            head,
            body,
            west_cap: vec![old_end, xy(a, short_y)],
            short_seat: vec![
                xy(lead, short_y),
                xy(lead, half_rail),
                xy(b, half_rail),
                xy(b, mid_y),
            ],
            corner_seat: vec![
                xy(z, mid_y),
                xy(z, lip),
                xy(turn, lip),
                xy(turn, tip),
                east_top,
            ],
            source_ids,
        });
    }
    Ok(result)
}
