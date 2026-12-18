//! Sparse raster door symbols. Require two interrupted rails with material
//! on both jambs, a separately visible radial leaf and a contrasting sweep.
//! Patches are copied from the existing threshold pass, never re-rendered.
use super::pocket_sliding::{overlaps, physical_exclusions, strip};
use crate::{
    input::raster::{PdfInput, RasterBand, RasterCoursePatch},
    model::*,
    semantics::{RoutingItem, RoutingKind, Span},
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

const PREFIX: &str = "pixel-swing:";
const ERR: &str = "raster swing differs from retained source evidence";
// One luma byte and one neutral-ink flag per sample. Even uncompressed
// numeric JSON stays below 1 MB per eligible sheet.
const LIMIT: usize = 96000;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    seed: Seed,
    pub patch: RasterCoursePatch,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Seed {
    vertical: bool,
    cross: [i32; 2],
    // Half-open interruption of each face.
    cuts: [[i32; 2]; 2],
    reversed: bool,
    positive: bool,
    quarter: bool,
}
impl Seed {
    fn ends(self) -> [i32; 2] {
        [0, 1].map(|i| (self.cuts[0][i] + self.cuts[1][i]) / 2)
    }
    fn xy<T>(self, a: T, c: T) -> [T; 2] {
        if self.vertical { [c, a] } else { [a, c] }
    }
    fn point(self, a: f64, c: f64, s: [f64; 2]) -> Point {
        let [x, y] = self.xy(a, c);
        Point::new(x * s[0], y * s[1])
    }
    fn params(self) -> (f64, f64, f64, f64, f64) {
        let [lo, hi] = self.ends();
        let h = if self.reversed { -1. } else { 1. };
        let side = if self.positive { 1. } else { -1. };
        // A full leaf pivots inside the jamb pen. The diagonal symbol
        // instead starts at the exposed frame corner.
        let o =
            self.cross[self.positive as usize] as f64 - if self.quarter { 4. * side } else { 0. };
        let r = (hi - lo) as f64 - if self.quarter { 2. } else { 0. };
        (if self.reversed { hi } else { lo } as f64, o, h, side, r)
    }
    fn bounds(self, dim: [usize; 2]) -> Option<[u32; 4]> {
        let [x, y] = self.cross;
        if self
            .cross
            .into_iter()
            .chain(self.cuts.into_iter().flatten())
            .any(|n| !(0..=3200).contains(&n))
        {
            return None;
        }
        let [[a, b], [c, e]] = self.cuts;
        if !(12..=26).contains(&(y - x))
            || (a - c).abs() > 12
            || (b - e).abs() > 12
            || [b - a, e - c].iter().any(|l| !(65..=150).contains(l))
        {
            return None;
        }
        let [lo, hi] = self.ends();
        if (hi - lo) * 10 < (y - x) * 33 {
            return None;
        }
        let extent = if self.quarter {
            hi - lo + 11
        } else {
            (hi - lo) * 3 / 4 + 11
        };
        let [u, v] = self.xy(a.min(c) - 23, x - if self.positive { 1 } else { extent });
        let [i, j] = self.xy(b.max(e) + 23, y + if self.positive { extent } else { 2 });
        (u >= 0 && v >= 0 && i <= dim[0] as i32 && j <= dim[1] as i32)
            .then_some([u as _, v as _, i as _, j as _])
    }
    // Every candidate must have an original, independent raster-face primitive
    // ending at a jamb. Traced or guessed continuations cannot serve as one.
    fn witness(self, pr: &[Primitive], s: [f64; 2]) -> Option<&str> {
        pr.iter().find_map(|p| {
            if !p.id.starts_with("raster:face:") {
                return None;
            }
            let Shape::Line { start, end } = p.shape else {
                return None;
            };
            let [a, x] = self.xy(start.x / s[0], start.y / s[1]);
            let [b, y] = self.xy(end.x / s[0], end.y / s[1]);
            (x == y
                && b - a >= 29.5
                && self.cross.into_iter().zip(self.cuts).any(|(k, [lo, hi])| {
                    // A flared casing can offset the cut in both directions.
                    // Corroborate the same face; never borrow the opposite jamb.
                    (x - k as f64).abs() <= 6.1
                        && ((b - lo as f64).abs() <= 7.1 || (a - hi as f64).abs() <= 7.1)
                }))
            .then_some(p.id.as_str())
        })
    }
    // Reject isolated arcs, filled bars and thin unbacked frame rails.
    // This is also applied to retained pixels on every source replay.
    fn score(self, get: impl Fn(i32, i32) -> bool) -> Option<i32> {
        let [x, y] = self.cross;
        let [lo, hi] = self.ends();
        for (c, [a, b]) in self.cross.into_iter().zip(self.cuts) {
            if get(a, c)
                || get(b - 1, c)
                || (a - 23..a).chain(b..b + 23).any(|i| !get(i, c))
                || (a..b).filter(|&i| get(i, c)).count() as i32 * 100 >= 42 * (b - a)
            {
                return None;
            }
        }
        let density = |a, b| {
            let mut n = 0;
            for i in a..b {
                for j in x..=y {
                    n += i32::from(get(i, j));
                }
            }
            100 * n / ((b - a) * (y - x + 1))
        };
        if density(lo - 21, lo - 6) < 42
            || density(hi + 6, hi + 21) < 42
            || density(lo + 7, hi - 7) > 44
        {
            return None;
        }
        let (h, o, d, side, r) = self.params();
        let ink = |a: f64, c: f64| get(a.round() as _, c.round() as _);
        let rad = if self.quarter {
            std::f64::consts::FRAC_PI_2
        } else {
            std::f64::consts::FRAC_PI_6
        };
        let (sn, cs) = rad.sin_cos();
        let mut leaf = 0;
        for i in 0..20 {
            let u = r * (0.10 + 0.85 * i as f64 / 19.);
            if (-3..=3).any(|j| {
                ink(
                    h + d * u * cs + sn * j as f64,
                    o + side * u * sn - side * d * cs * j as f64,
                )
            }) {
                leaf += 1
            }
        }
        if leaf < 18 {
            return None;
        }
        let mut arc = 0;
        let mut surround = 0;
        let mut positions = [f64::NAN; 24];
        for i in 0..24 {
            let angle = 0.112 + (if self.quarter { 1.48 } else { 0.70 } - 0.112) * i as f64 / 23.;
            let (sn, cs) = angle.sin_cos();
            let hit = |j: i32| ink(h + d * cs * (r + j as f64), o + side * sn * (r + j as f64));
            if (-3..=3).any(hit) {
                arc += 1
            }
            if !self.quarter && (i < 3 || (10..14).contains(&i) || i >= 21) {
                let (sum, count) = (-5..=5)
                    .filter(|j| hit(*j))
                    .fold((0, 0), |(sum, n), j| (sum + j, n + 1));
                if count > 0 {
                    positions[i] = r + sum as f64 / count as f64;
                }
            }
            surround += i32::from(hit(-9)) + i32::from(hit(9));
        }
        if !self.quarter && !curved(&mut positions) {
            return None;
        }
        (arc >= 21 && surround <= 17).then_some((leaf + arc) * 8 - surround)
    }
    fn same(self, q: Self) -> bool {
        self.vertical == q.vertical
            && (self.cross[0] - q.cross[0]).abs() < 22
            && self
                .ends()
                .iter()
                .zip(q.ends())
                .all(|(a, b)| (a - b).abs() <= 18)
    }
}
// For a short swing the tolerance corridor can also contain a straight
// furniture edge. Measure the actual bow of the ink relative to the chord.
// Three local medians tolerate a thin label crossing the sweep.
fn curved(samples: &mut [f64; 24]) -> bool {
    fn median(v: &mut [f64]) -> Option<f64> {
        v.sort_unstable_by(f64::total_cmp);
        let count = v.iter().take_while(|s| s.is_finite()).count();
        if count < 2 {
            return None;
        }
        Some((v[(count - 1) / 2] + v[count / 2]) / 2.)
    }
    let (Some(a), Some(m), Some(b)) = (
        median(&mut samples[..3]),
        median(&mut samples[10..14]),
        median(&mut samples[21..]),
    ) else {
        return false;
    };
    let half_angle = (0.70_f64 - 0.112) * 10.5 / 23.;
    m - (a + b) * 0.5 * half_angle.cos() >= 1.3
}
fn view<T: Copy>(v: bool, a: T, c: T) -> [T; 2] {
    if v { [c, a] } else { [a, c] }
}
pub(crate) fn collect(
    dim: [usize; 2],
    s: [f64; 2],
    ink: &[bool],
    luma: &[u8],
    pr: &[Primitive],
    bands: &[RasterBand],
) -> Vec<Receipt> {
    if dim.into_iter().any(|v| v > 3200 || v < 100)
        || ink.len() != dim[0] * dim[1]
        || ink.len() != luma.len()
        || pr.len() > 4000
        || bands.len() > 512
        || !bands
            .iter()
            .any(|b| b.face_source_ids[0].starts_with("raster:trace:"))
    {
        return vec![];
    }
    // Only search lanes nominated by a measured face. The 23-pixel
    // support runs must be uninterrupted on both sides of the opening.
    let mut found = vec![];
    let mut budget = 15_000_000usize;
    for v in [false, true] {
        let [n, m] = view(v, dim[0] as i32, dim[1] as i32);
        let get = |a, c| {
            let [x, y] = view(v, a, c);
            ink[y as usize * dim[0] + x as usize]
        };
        let mut near = vec![false; m as usize];
        for p in pr {
            let Shape::Line { start, end } = p.shape else {
                continue;
            };
            let [a, x] = view(v, start.x / s[0], start.y / s[1]);
            let [b, y] = view(v, end.x / s[0], end.y / s[1]);
            if x == y && b - a >= 29.5 {
                let c = x.round() as i32;
                for j in (c - 7).max(0)..=(c + 7).min(m - 1) {
                    near[j as usize] = true;
                }
            }
        }
        let mut gaps = vec![Vec::new(); m as usize];
        for c in 0..m {
            if !near[c as usize] {
                continue;
            }
            let mut prior = None;
            let mut a = 0;
            while a < n {
                if !get(a, c) {
                    a += 1;
                    continue;
                }
                let start = a;
                while a < n && get(a, c) {
                    a += 1
                }
                if a - start >= 23 {
                    if let Some(z) = prior
                        && (65..=150).contains(&(start - z))
                    {
                        gaps[c as usize].push([z, start]);
                    }
                    prior = Some(a);
                }
            }
        }
        for x in 0..m {
            for &a in &gaps[x as usize] {
                for y in x + 12..=(x + 26).min(m - 1) {
                    for &b in &gaps[y as usize] {
                        let mut seed = Seed {
                            vertical: v,
                            cross: [x, y],
                            cuts: [a, b],
                            reversed: false,
                            positive: false,
                            quarter: false,
                        };
                        if (a[0] - b[0]).abs() > 12 || (a[1] - b[1]).abs() > 12 {
                            continue;
                        }
                        let Some(left) = budget.checked_sub(55_000 + pr.len()) else {
                            return vec![];
                        };
                        budget = left;
                        if seed.witness(pr, s).is_none() {
                            continue;
                        }
                        for dir in 0..8 {
                            seed.reversed = dir & 1 != 0;
                            seed.positive = dir & 2 != 0;
                            seed.quarter = dir & 4 != 0;
                            if seed.bounds(dim).is_some()
                                && let Some(score) = seed.score(get)
                            {
                                found.push((std::cmp::Reverse(score), seed));
                            }
                        }
                    }
                }
            }
        }
    }
    found.sort_unstable();
    let mut out: Vec<Receipt> = vec![];
    let mut left = LIMIT;
    for &(_, seed) in &found {
        if out.iter().any(|p| p.seed.same(seed))
            || found.iter().any(|(_, q)| {
                q.same(seed)
                    && (q.reversed != seed.reversed
                        || q.positive != seed.positive
                        || q.quarter != seed.quarter)
            })
        {
            continue;
        }
        let Some(bounds) = seed.bounds(dim) else {
            continue;
        };
        let [x, y, u, v] = bounds;
        let n = ((u - x) * (v - y)) as usize;
        if n > left || out.len() >= 10 {
            continue;
        }
        let mut patch = RasterCoursePatch {
            bounds,
            luma: Vec::with_capacity(n),
            neutral_ink: Vec::with_capacity(n),
        };
        for j in y..v {
            let i = j as usize * dim[0] + x as usize;
            patch.luma.extend_from_slice(&luma[i..i + (u - x) as usize]);
            patch
                .neutral_ink
                .extend_from_slice(&ink[i..i + (u - x) as usize]);
        }
        left -= n;
        out.push(Receipt { seed, patch })
    }
    out.sort_unstable_by_key(|r| r.seed);
    out
}
pub(crate) fn verify(info: &PdfInput, pr: &[Primitive], size: [f64; 2]) -> Result<(), String> {
    let dim = [info.render_width, info.render_height];
    let s = [size[0] / dim[0] as f64, size[1] / dim[1] as f64];
    let mut left = LIMIT;
    if info.pixel_swings.is_empty() {
        return Ok(());
    }
    if info.pixel_swings.len() > 10
        || info.analysis_revision != 1
        || info.threshold != 174
        || dim.iter().any(|n| !(100..=3200).contains(n))
        || s.iter().any(|v| !v.is_finite() || *v <= 0.)
        || info.route != crate::input::raster::PdfRoute::Raster
        || info.source_image_ids.len() != 1
        || info.bands.len() > 512
        || !info
            .bands
            .iter()
            .any(|b| b.face_source_ids[0].starts_with("raster:trace:"))
        || !info.raster_hinged_doors.is_empty()
        || !info.raster_framed_doors.is_empty()
        || !info.raster_window_frames.is_empty()
        || !info.raster_course_receipts.is_empty()
        || info.bands.iter().any(|b| b.hatch.is_some())
    {
        return Err(ERR.into());
    }
    let Some(Primitive {
        shape: Shape::Image { min, max },
        ..
    }) = pr.iter().find(|p| p.id == info.source_image_ids[0])
    else {
        return Err(ERR.into());
    };
    for (i, r) in info.pixel_swings.iter().enumerate() {
        let p = &r.patch;
        let [x, y, u, v] = r.seed.bounds(dim).ok_or(ERR)?;
        let n = ((u - x) * (v - y)) as usize;
        left = left.checked_sub(n).ok_or(ERR)?;
        let face = r.seed.witness(pr, s).ok_or(ERR)?;
        if info
            .raster_source_ids
            .binary_search_by(|key| key.as_str().cmp(face))
            .is_err()
            || min.x > x as f64 * s[0]
            || min.y > y as f64 * s[1]
            || max.x < u as f64 * s[0]
            || max.y < v as f64 * s[1]
            || p.bounds != [x, y, u, v]
            || p.neutral_ink.len() != n
            || p.luma.len() != n
            || p.neutral_ink
                .iter()
                .zip(&p.luma)
                .any(|(&ink, &lum)| ink && lum >= info.threshold)
            || info.pixel_swings[..i]
                .iter()
                .any(|q| q.seed >= r.seed || q.seed.same(r.seed))
        {
            return Err(ERR.into());
        }
        let get = |a, c| {
            let [i, j] = r.seed.xy(a, c);
            if i < x as i32 || j < y as i32 || i >= u as i32 || j >= v as i32 {
                return false;
            }
            p.neutral_ink[(j as usize - y as usize) * (u - x) as usize + i as usize - x as usize]
        };
        r.seed.score(get).ok_or(ERR)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn seed(quarter: bool) -> Seed {
        Seed {
            vertical: true,
            cross: [64, 80],
            cuts: [[90, 190], [90, 190]],
            reversed: false,
            positive: true,
            quarter,
        }
    }
    fn sample(s: Seed, arc: bool, leaf: bool, a: i32, c: i32) -> bool {
        if !(90..190).contains(&a) && (64..=80).contains(&c) {
            return true;
        }
        if (64..=80).contains(&c) {
            return false;
        }
        let (h, o, d, side, r) = s.params();
        let x = (a as f64 - h) * d;
        let y = (c as f64 - o) * side;
        let phi = if s.quarter {
            std::f64::consts::FRAC_PI_2
        } else {
            std::f64::consts::FRAC_PI_6
        };
        (arc && (x.hypot(y) - r).abs() < 1.5 && y.atan2(x) < phi + 0.18)
            || (leaf && (x * phi.sin() - y * phi.cos()).abs() < 1.5 && x.hypot(y) <= r)
    }
    #[test]
    fn short_arc_and_full_quarter_both_require_leaf_and_contrasting_arc() {
        for quarter in [true, false] {
            let s = seed(quarter);
            assert!(s.score(|a, c| sample(s, true, true, a, c)).is_some());
            assert!(s.score(|a, c| sample(s, true, false, a, c)).is_none());
            assert!(s.score(|a, c| sample(s, false, true, a, c)).is_none());
            assert!(
                s.score(|a, c| sample(s, true, true, a, c) || c > 80)
                    .is_none()
            );
            assert!(
                s.score(|a, c| sample(s, true, true, a, c) || (64..=80).contains(&c))
                    .is_none()
            );
            assert!(
                s.score(|a, c| sample(s, true, true, a, c) && a != 86)
                    .is_none()
            );
        }
    }
    #[test]
    fn straight_edge_through_the_radial_tolerance_is_not_a_swing() {
        let s = seed(false);
        // A tangent at the middle of the expected arc shifted inwards
        // by two pixels lies inside the search corridor on every ray.
        let (sin, cos) = 0.406_f64.sin_cos();
        let chord = |a, c| {
            sample(s, false, true, a, c)
                || (c > 80 && (((a - 90) as f64 * cos + (c - 80) as f64 * sin) - 98.).abs() <= 1.)
        };
        assert!(s.score(chord).is_none());
        let mut radial = [100.; 24];
        assert!(curved(&mut radial));
        radial[..3].fill(f64::NAN);
        assert!(!curved(&mut radial));
    }
    #[test]
    fn same_face_must_reach_the_reported_cut() {
        let s = Seed {
            cuts: [[90, 190], [101, 201]],
            ..seed(false)
        };
        let mut line = Primitive {
            id: "raster:face:4".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Line {
                start: Point::new(64., 10.),
                end: Point::new(64., 101.),
            },
        };
        assert!(s.witness(std::slice::from_ref(&line), [1., 1.]).is_none());
        line.shape = Shape::Line {
            start: Point::new(64., 10.),
            end: Point::new(64., 90.),
        };
        assert_eq!(
            s.witness(std::slice::from_ref(&line), [1., 1.]),
            Some("raster:face:4")
        );
        line.id = "raster:trace:4".into();
        assert!(s.witness(&[line], [1., 1.]).is_none());
    }
    #[test]
    fn patch_is_finite_and_covers_both_jambs() {
        let mut s = seed(false);
        assert_eq!(s.bounds([3200, 2500]), Some([63, 67, 166, 213]));
        s.vertical = false;
        assert_eq!(s.bounds([3200, 2500]), Some([67, 63, 213, 166]));
        s.positive = false;
        assert_eq!(s.bounds([3200, 2500]), None);
        s.cross = [i32::MIN, i32::MAX];
        assert_eq!(s.bounds([3200, 2500]), None);
    }
}
fn route(o: &Opening) -> RoutingItem {
    RoutingItem {
        kind: RoutingKind::DoorPassageCandidate,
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
fn detect(page: &PageScan) -> Result<Vec<Opening>, String> {
    let Some(info) = &page.pdf_input else {
        return Ok(vec![]);
    };
    if info.pixel_swings.is_empty() {
        return Ok(vec![]);
    }
    verify(info, &page.primitives, [page.width, page.height])?;
    let [image] = info.source_image_ids.as_slice() else {
        return Ok(vec![]);
    };
    let s = [
        page.width / info.render_width as f64,
        page.height / info.render_height as f64,
    ];
    let mut blocked = physical_exclusions(page);
    blocked.extend(page.opening_evidence().map(|o| strip(o.start, o.end, 1.)));
    let mut result = vec![];
    for r in &info.pixel_swings {
        let q = r.seed;
        let [lo, hi] = q.ends();
        let c = (q.cross[0] + q.cross[1]) as f64 / 2.;
        let (start, end) = (q.point(lo as f64, c, s), q.point(hi as f64, c, s));
        let body = strip(
            start,
            end,
            (q.cross[1] - q.cross[0]) as f64 * s[(!q.vertical) as usize],
        );
        if blocked.iter().any(|&p| overlaps(p, body)) {
            continue;
        }
        blocked.push(body);
        let (h, o, d, side, radius) = q.params();
        let angle = if q.quarter {
            std::f64::consts::FRAC_PI_2
        } else {
            std::f64::consts::FRAC_PI_6
        };
        let hinge = q.point(h, o, s);
        result.push(Opening {
            id: format!("{PREFIX}{}:{}", page.page_number, result.len() + 1),
            page: page.page_number,
            kind: OpeningKind::Door,
            operation: "Hinged".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start,
            end,
            hinge: Some(hinge),
            swing_observations: vec![SwingObservation {
                arc_source_id: image.clone(),
                segment_source_ids: vec![],
                hinge,
                closed_tip: q.point(h + d * radius, o, s),
                open_tip: q.point(
                    h + d * radius * angle.cos(),
                    o + side * radius * angle.sin(),
                    s,
                ),
                leaf_tolerance: s[0].max(s[1]) * 3.,
                open_leaf_source_ids: vec![image.clone()],
                closed_leaf_source_ids: vec![],
            }],
            source_ids: vec![
                image.clone(),
                q.witness(&page.primitives, s).ok_or(ERR)?.to_owned(),
            ],
            evidence: OpeningEvidence::RasterPixelSwing,
            requires_review: true,
            physical_jambs: None,
        });
    }
    Ok(result)
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let o = detect(page)?;
    page.semantics.routing.extend(o.iter().map(route));
    page.openings.extend(o);
    Ok(())
}
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let first = page
        .openings
        .iter()
        .position(|o| o.evidence == OpeningEvidence::RasterPixelSwing || o.id.starts_with(PREFIX))
        .unwrap_or(page.openings.len());
    let count = page.openings.len() - first;
    let n = page.semantics.routing.len().checked_sub(count).ok_or(ERR)?;
    if page.semantics.routing[..n]
        .iter()
        .any(|q| q.entity_id.starts_with(PREFIX))
    {
        return Err(ERR.into());
    }
    if !enabled {
        return if count > 0
            || page
                .pdf_input
                .as_ref()
                .is_some_and(|p| !p.pixel_swings.is_empty())
        {
            Err(ERR.into())
        } else {
            Ok(())
        };
    }
    if count == 0 {
        return if detect(page)?.is_empty() {
            Ok(())
        } else {
            Err(ERR.into())
        };
    }
    let p = page.to_mut();
    let doors = p.openings.split_off(first);
    let routing = p.semantics.routing.split_off(n);
    if doors != detect(p)?
        || serde_json::to_value(routing).map_err(|_| ERR)?
            != serde_json::to_value(doors.iter().map(route).collect::<Vec<_>>()).map_err(|_| ERR)?
    {
        return Err(ERR.into());
    }
    Ok(())
}
