//! A dark cap alone can be the end of a cabinet, table or door. Require matching
//! wall shoulders and five longitudinal rails with clear glazing between them.
//! Work on the original render, retaining only the small strip used as evidence.
use super::{PdfInput, Pixels, Point, Primitive, Samples, Shape, THRESHOLD, charge, rect};
use crate::input::raster::RasterWindowFrameReceipt;

const MAX_FRAMES: usize = 32;
const MAX_WORK: usize = 12_000_000;
const MAX_CAPS: usize = 4096;
const CAP: u8 = 154;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Frame {
    vertical: bool,
    caps: [i32; 2],
    cross: [i32; 2],
}
impl Frame {
    fn bounds(self) -> Option<[i32; 4]> {
        let [a, b] = self.caps;
        let [c, d] = self.cross;
        let w = d - c;
        let length = b - a;
        (a >= 9
            && c >= 4
            && (22..=44).contains(&w)
            && (36..=210).contains(&length)
            && length * 4 >= w * 5
            && length <= w * 6)
            .then(|| rect(self.vertical, [a - 9, b + 10], [c - 4, d + 4]))
    }
    fn overlaps(self, other: Self) -> bool {
        let [a, b, c, d] = rect(self.vertical, self.caps, self.cross);
        let [x, y, u, v] = rect(other.vertical, other.caps, other.cross);
        a.max(x) < c.min(u) && b.max(y) < d.min(v)
    }
}

// Find complete transverse dark strokes. A single pass in memory order
// covers both orientations, regardless of colour tint on the inner rails.
fn caps(p: &Pixels<'_>) -> Option<Vec<(bool, i32, i32, i32)>> {
    let mut out = Vec::new();
    if p.width > 32768 || p.height > 32768 || p.width < 24 || p.height < 24 {
        return None;
    }
    for (i, &l) in p.luma.iter().enumerate() {
        if l > CAP {
            continue;
        }
        let x = i % p.width;
        let y = i / p.width;
        for (v, a, c, stride, limit) in [(true, y, x, 1, p.width), (false, x, y, p.width, p.height)]
        {
            if c < 3
                || c + 22 >= limit
                || p.luma[i - stride] <= CAP
                || p.luma[i + 21 * stride] > CAP
            {
                continue;
            }
            let mut d = c + 1;
            while d < limit && d - c <= 44 && p.luma[i + (d - c) * stride] <= CAP {
                d += 1;
            }
            if (22..=44).contains(&(d - c)) {
                out.push((v, c as i32, d as i32, a as i32));
                if out.len() > MAX_CAPS {
                    return None;
                }
            }
        }
    }
    out.sort_unstable();
    Some(out)
}

fn verify(p: Samples<'_>, f: Frame, work: &mut usize) -> Option<i32> {
    let [a, b] = f.caps;
    let [c, d] = f.cross;
    let w = d - c;
    let sample = |x, y| p.at(f.vertical, x, y);
    // Reject hatched runs before the more expensive shoulder traversal.
    // Inward paper at either end must be visibly lighter than its cap.
    charge(work, 16)?;
    for (at, side) in [(a, -1), (b, 1)] {
        let mut light = 0;
        for i in 1..=8 {
            light += i32::from(sample(at - side * 4, c + i * w / 9)?.0);
        }
        if light < 8 * 184 {
            return None;
        }
    }
    charge(work, (w * 28) as usize)?;
    let mut score = 0;
    for (at, side) in [(a, -1), (b, 1)] {
        let mut shoulder = 0;
        let mut cap = 0;
        let mut light = 0;
        let mut neutral = 0;
        let mut adjacent = 0;
        for y in c..d {
            let (l, n) = sample(at, y)?;
            if l > CAP {
                return None;
            }
            neutral += i32::from(n);
            cap += i32::from(l);
            adjacent += i32::from(sample(at - side, y)?.0);
            light += i32::from(sample(at - side * 4, y)?.0);
            for i in 3..=8 {
                shoulder += i32::from(sample(at + side * i, y)?.0 < THRESHOLD);
            }
        }
        if cap > 135 * w
            || adjacent < cap
            || neutral * 4 < w
            || light < 195 * w
            || shoulder * 5 < w * 6
        {
            return None;
        }
        score += light - cap;
    }
    // A divider can cross the glass, so measure the mean profile between
    // the frame stops and require local contrast on both sides of each rail.
    let inset = (w / 3).max(7);
    let len = b - a - 2 * inset;
    charge(work, ((w + 8) * len) as usize)?;
    let mut profile = [0i32; 52];
    for y in c - 4..d + 4 {
        let mut value = 0;
        for x in a + inset..b - inset {
            value += i32::from(sample(x, y)?.0);
        }
        profile[(y - c + 4) as usize] = value / len;
    }
    let mut peaks = [0i32; 5];
    let mut count = 0;
    for i in 2..=(w + 5) as usize {
        let level = profile[i];
        if level > 221 || level >= profile[i - 1] || level > profile[i + 1] {
            continue;
        }
        // A resampled rail can cover three pixels. Test a symmetric
        // shoulder on each side, suppressing weaker adjacent responses.
        let left = profile[i - 2].max(profile[i.saturating_sub(3)]);
        let right = profile[i + 2].max(profile[(i + 3).min((w + 7) as usize)]);
        if level > profile[i - 2] || level > profile[i + 2] {
            continue;
        }
        let flank = left.min(right);
        if flank < level + 18 {
            continue;
        }
        if count == 5 {
            return None;
        }
        peaks[count] = i as i32 - 4;
        count += 1;
    }
    let [lo, l, m, r, hi] = peaks;
    // Raster resampling can give a pen two equally dark samples. Compare
    // rail spacing in half pixels so the earlier sample does not bias it.
    let center = |y: i32| {
        let i = (y + 4) as usize;
        y * 2 + i32::from(profile[i] == profile[i + 1])
    };
    let first = center(m) - center(l);
    let last = center(r) - center(m);
    if count != 5
        || lo > 2
        || hi < w - 3
        || (first - last).abs() > 4
        || !(w * 10..=w * 24).contains(&(first * 50))
        || !(w * 10..=w * 24).contains(&(last * 50))
        || (l - lo) * 5 < w
        || (hi - r) * 5 < w
    {
        return None;
    }
    for pair in peaks.windows(2) {
        let i = (pair[0] + 5) as usize;
        let j = (pair[1] + 4) as usize;
        // A tinted or faint scan can be darker than plain white paper.
        // Require clear glass relative to the brighter of its two rails,
        // while keeping a floor against dense stock and shaded furniture.
        let clear = 205.max(profile[i - 1].max(profile[j]) + 24);
        if profile[i..j].iter().copied().max()? < clear {
            return None;
        }
    }
    // A few dark furniture strokes can lower the mean. Each of the five
    // physical rails must persist on both sides of a possible mullion.
    charge(work, (15 * len) as usize)?;
    for peak in peaks {
        let y = c + peak;
        for part in 0..3 {
            let start = a + inset + len * part / 3;
            let end = a + inset + len * (part + 1) / 3;
            let mut seen = 0;
            for x in start..end {
                if sample(x, y)?.0 < 224 || sample(x, y - 1)?.0 < 224 || sample(x, y + 1)?.0 < 224 {
                    seen += 1;
                }
            }
            if seen * 4 < (end - start) * 3 {
                return None;
            }
        }
    }
    Some(score)
}

// A resampled pen may occupy several whole rows after its darkest sample.
// Step into clear paper on either side, accounting for the inclusive high
// pixel. Keep a one-sample margin around each cap centre.
fn glazing_span(samples: Samples<'_>, f: Frame) -> Option<[i32; 2]> {
    let [a, b] = f.caps;
    let [c, d] = f.cross;
    let reveal = |edge, sign| {
        for offset in 1..=4 {
            let mut luma = 0;
            let row = edge + sign * offset;
            for y in c..d {
                luma += i32::from(samples.at(f.vertical, row, y)?.0);
            }
            if luma >= 195 * (d - c) {
                return Some(row);
            }
        }
        None
    };
    Some([reveal(a, 1)?.max(a + 2), (reveal(b, -1)? + 1).min(b - 2)])
}

pub(in crate::input::raster::extract) fn collect(p: &Pixels<'_>) -> Vec<RasterWindowFrameReceipt> {
    let Some(candidates) = caps(p) else {
        return vec![];
    };
    let s = Samples::from_pixels(p);
    let mut work = MAX_WORK;
    let mut found = Vec::new();
    for (i, &(vertical, c, d, first)) in candidates.iter().enumerate() {
        for &(v, e, h, second) in &candidates[i + 1..] {
            if v != vertical || e > c + 2 {
                break;
            }
            if charge(&mut work, 8).is_none() {
                return vec![];
            }
            if (d - h).abs() > 2 {
                continue;
            }
            let f = Frame {
                vertical,
                caps: [first.min(second), first.max(second)],
                cross: [e, d.min(h)],
            };
            let Some([_, _, x, y]) = f.bounds() else {
                continue;
            };
            if x as usize > p.width || y as usize > p.height {
                continue;
            }
            if let Some(score) = verify(s, f, &mut work) {
                found.push((std::cmp::Reverse(score), f));
                if found.len() > MAX_FRAMES * 8 {
                    return vec![];
                }
            }
        }
    }
    if work == 0 {
        return vec![];
    }
    found.sort_unstable();
    let mut chosen = Vec::new();
    for &(_, f) in &found {
        if chosen.iter().any(|&g| f.overlaps(g))
            || found.iter().any(|&(_, g)| {
                f.overlaps(g)
                    && (g.vertical != f.vertical
                        || (g.caps[0] - f.caps[0]).abs() > 3
                        || (g.caps[1] - f.caps[1]).abs() > 3)
            })
        {
            continue;
        }
        chosen.push(f);
    }
    if chosen.len() > MAX_FRAMES {
        return vec![];
    }
    chosen.sort_unstable();
    chosen
        .into_iter()
        .filter_map(|f| {
            Some(RasterWindowFrameReceipt {
                vertical: f.vertical,
                caps: f.caps.map(|x| x as u32),
                cross: f.cross.map(|x| x as u32),
                patch: s.capture(f.bounds()?)?,
            })
        })
        .collect()
}

pub(crate) struct VerifiedWindowFrame {
    pub start: Point,
    pub end: Point,
    pub wall_thickness: f64,
    pub source_ids: Vec<String>,
}

pub(crate) fn verified_window_frames(
    info: &PdfInput,
    sources: &[Primitive],
    width: f64,
    height: f64,
) -> Result<Vec<VerifiedWindowFrame>, String> {
    let frames = &info.raster_window_frames;
    if frames.is_empty() {
        return Ok(vec![]);
    }
    let err = || "raster window disagrees with source caps, wall shoulders or glazing".to_string();
    if !info.allows_raster_recovery()
        || info.threshold != THRESHOLD
        || frames.len() > MAX_FRAMES
        || !(1..=32768).contains(&info.render_width)
        || !(1..=32768).contains(&info.render_height)
        || !width.is_finite()
        || width <= 0.
        || !height.is_finite()
        || height <= 0.
    {
        return Err(err());
    }
    let sx = width / info.render_width as f64;
    let sy = height / info.render_height as f64;
    let mut previous = Vec::new();
    let mut work = MAX_WORK;
    let mut out = Vec::new();
    for r in frames {
        if r.caps.into_iter().chain(r.cross).any(|k| k > 32768) {
            return Err(err());
        }
        let f = Frame {
            vertical: r.vertical,
            caps: r.caps.map(|v| v as i32),
            cross: r.cross.map(|v| v as i32),
        };
        let bounds = f.bounds().ok_or_else(err)?;
        let [x, y, u, v] = bounds;
        if u as usize > info.render_width
            || v as usize > info.render_height
            || previous.iter().any(|&g| g >= f || f.overlaps(g))
        {
            return Err(err());
        }
        let samples = Samples::from_patch(&r.patch, bounds).ok_or_else(err)?;
        verify(samples, f, &mut work).ok_or_else(err)?;
        previous.push(f);
        let mut source_ids: Vec<_> = sources
            .iter()
            .filter_map(|p| {
                let Shape::Image { min, max } = p.shape else {
                    return None;
                };
                (info.source_image_ids.binary_search(&p.id).is_ok()
                    && min.x.max(x as f64 * sx) < max.x.min(u as f64 * sx)
                    && min.y.max(y as f64 * sy) < max.y.min(v as f64 * sy))
                .then_some(p.id.clone())
            })
            .collect();
        source_ids.sort_unstable();
        source_ids.dedup();
        if source_ids.is_empty() {
            return Err(err());
        }
        let center = (f.cross[0] + f.cross[1]) as f64 * 0.5;
        let point = |a: i32| {
            if f.vertical {
                Point::new(center * sx, a as f64 * sy)
            } else {
                Point::new(a as f64 * sx, center * sy)
            }
        };
        let [start, end] = glazing_span(samples, f).ok_or_else(err)?;
        out.push(VerifiedWindowFrame {
            start: point(start),
            end: point(end),
            wall_thickness: (f.cross[1] - f.cross[0]) as f64 * if f.vertical { sx } else { sy },
            source_ids,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 180;

    fn drawing() -> Vec<u8> {
        let mut pixels = vec![250; N * N];
        for y in 50..80 {
            for x in 10..165 {
                let value = if x == 25 || x == 151 {
                    90
                } else if !(25..=151).contains(&x) && (x + y) % 3 == 0 {
                    120
                } else if [50, 58, 63, 68, 79].contains(&y) {
                    180
                } else if x == 88 {
                    // A thin mullion divides the lights in this assembly.
                    140
                } else {
                    250
                };
                pixels[N * y + x] = value;
            }
        }
        pixels
    }

    fn scan(pixels: &[u8], mask: Option<&[bool]>) -> Vec<RasterWindowFrameReceipt> {
        let ink: Vec<_> = pixels.iter().map(|&v| v < THRESHOLD).collect();
        collect(&Pixels {
            width: N,
            height: N,
            luma: pixels,
            ink: &ink,
            mask,
            scale: [1.; 2],
        })
    }
    #[test]
    fn cap_pair_and_rails_identify_one_complete_frame_in_both_orientations() {
        let pixels = drawing();
        for vertical in [true, false] {
            let source: Vec<_> = (0..N * N)
                .map(|i| {
                    if vertical {
                        pixels[i % N * N + i / N]
                    } else {
                        pixels[i]
                    }
                })
                .collect();
            let receipts = scan(&source, None);
            assert_eq!(receipts.len(), 1);
            let r = &receipts[0];
            assert_eq!(r.vertical, vertical);
            assert_eq!(r.caps, [25, 151]);
            assert_eq!(r.cross, [50, 80]);
            let f = Frame {
                vertical,
                caps: [25, 151],
                cross: [50, 80],
            };
            let bounds = f.bounds().unwrap();
            let mut work = MAX_WORK;
            let sample = Samples::from_patch(&r.patch, bounds).unwrap();
            assert!(verify(sample, f, &mut work).is_some());
            assert!(verify(sample, f, &mut 0).is_none());
            let mut forged = r.patch.clone();
            forged.luma.fill(230);
            forged.neutral_ink.fill(false);
            let sample = Samples::from_patch(&forged, bounds).unwrap();
            assert!(verify(sample, f, &mut work).is_none());
        }
    }
    #[test]
    fn tinted_glazing_needs_local_contrast_and_clear_paper() {
        for (rail, gap, accepted) in [(180, 214, true), (194, 214, false), (156, 201, false)] {
            let mut drawing = drawing();
            for y in 50..80 {
                for x in 26..151 {
                    if x != 88 {
                        drawing[y * N + x] = if [50, 58, 63, 68, 79].contains(&y) {
                            rail
                        } else {
                            gap
                        };
                    }
                }
            }
            assert_eq!(scan(&drawing, None).len(), usize::from(accepted));
        }
    }
    #[test]
    fn broad_cap_ends_on_first_light_row() {
        let mut source = drawing();
        for y in 50..80 {
            source[y * N + 26..y * N + 28].fill(100);
        }
        let f = Frame {
            vertical: false,
            caps: [25, 151],
            cross: [50, 80],
        };
        let mut receipts = scan(&source, None);
        assert_eq!(receipts.len(), 1);
        let patch = receipts.pop().unwrap().patch;
        let sample = Samples::from_patch(&patch, f.bounds().unwrap()).unwrap();
        assert_eq!(glazing_span(sample, f), Some([28, 149]));
    }
    #[test]
    fn missing_stock_partial_rails_tables_and_incomplete_regions_are_not_windows() {
        for (x0, x1, y0, y1, tone) in [
            (10, 25, 50, 80, 250),
            (152, 165, 50, 80, 250), // missing shoulders
            (24, 27, 50, 80, 250),
            (150, 153, 50, 80, 250), // missing caps
            (26, 151, 63, 64, 250),  // door or missing rail
            (37, 65, 63, 64, 250),   // partial rail with a plausible mean
            (26, 151, 51, 79, 250),  // empty box
            (26, 151, 51, 79, 80),   // filled wall
            (26, 151, 73, 74, 155),  // extra rail
        ] {
            let mut source = drawing();
            for y in y0..y1 {
                source[y * N + x0..y * N + x1].fill(tone);
            }
            assert!(scan(&source, None).is_empty(), "region {x0} {y0}");
        }
        let mut mask = vec![true; N * N];
        mask[60 * N + 110] = false;
        assert!(scan(&drawing(), Some(&mask)).is_empty());
    }
}
