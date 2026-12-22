//! Check for two separate, sustained fine rails in an actual break. A pair
//! corroborates an interrupted shell. It never fills or classifies the gap.
use super::{Point, RasterBand, residual_hatch::Pixels};

const BINS: usize = 8;

#[derive(Default, Clone, Copy)]
struct Profile {
    hits: [usize; BINS],
    missed: usize,
    longest_break: usize,
    // Prefer the actual line of maximum contrast to a tolerant neighbor.
    contrast: usize,
    white: usize,
}

impl Profile {
    fn rail(self, samples: usize) -> bool {
        self.hits.iter().sum::<usize>() * 10 >= samples * 9
            && self.hits.iter().all(|n| n * 100 >= 72 * (samples / BINS))
            && self.longest_break <= 2.max(samples / 100)
            && self.contrast >= samples * 10
    }
}

fn survey(
    p: &Pixels<'_>,
    from: Point,
    to: Point,
    thickness: f64,
    budget: &mut usize,
) -> Option<[(Point, Point); 2]> {
    let axis = (to - from).unit();
    let normal = Point::new(-axis.y, axis.x);
    let [sx, sy] = p.scale;
    let step = (normal.x * sx).hypot(normal.y * sy);
    let half = (0.44 * thickness / step).floor() as usize;
    if !(4..=128).contains(&half) {
        return None;
    }
    let a = from + (to - from) * 0.08;
    let b = to - (to - from) * 0.08;
    let length = ((b.x - a.x) / sx).hypot((b.y - a.y) / sy);
    if !(24. ..=8192.).contains(&length) {
        return None;
    }
    let samples = (length.ceil() as usize).div_ceil(BINS) * BINS;
    let width = half * 2 + 1;
    *budget = budget.checked_sub(samples * width)?;
    let mut columns = vec![Profile::default(); width];
    let mut dark = vec![false; width + 2];
    let offset = |i: usize| normal * ((i as f64 - half as f64) * step);
    for t in 0..samples {
        let station = a + (b - a) * ((t as f64 + 0.5) / samples as f64);
        for (i, column) in columns.iter_mut().enumerate() {
            let q = station + offset(i);
            let x = q.x / sx;
            let y = q.y / sy;
            if !(0. ..p.width as f64).contains(&x) || !(0. ..p.height as f64).contains(&y) {
                return None;
            }
            let idx = y as usize * p.width + x as usize;
            let luma = p.luma[idx];
            // Thin ink diluted by resampling can miss the material threshold.
            dark[i + 1] = p.ink[idx] || luma <= 230;
            column.contrast += (255 - luma) as usize;
            column.white += usize::from(luma >= 238);
        }
        for (i, column) in columns.iter_mut().enumerate() {
            // A one-pixel search admits quantization of the transverse sample,
            // never an unsupported jump to the next longitudinal station.
            if dark[i] || dark[i + 1] || dark[i + 2] {
                column.hits[t * BINS / samples] += 1;
                column.missed = 0;
            } else {
                column.missed += 1;
                column.longest_break = column.longest_break.max(column.missed);
            }
        }
    }
    let mut rails = vec![];
    let mut at = 0;
    while at < width {
        if !columns[at].rail(samples) {
            at += 1;
            continue;
        }
        let first = at;
        let mut peak = at;
        while at < width && columns[at].rail(samples) {
            if columns[at].contrast > columns[peak].contrast {
                peak = at;
            }
            at += 1;
        }
        if (at - first) as f64 <= (0.20 * thickness / step + 2.) {
            rails.push(peak);
        }
    }
    for pair in rails.windows(2) {
        let [i, j] = [pair[0], pair[1]];
        let spacing = (j - i) as f64 * step;
        if spacing >= 0.20 * thickness
            && columns[i + 1..j]
                .iter()
                .any(|q| q.white * 10 >= 9 * samples)
        {
            return Some([i, j].map(|k| (a + offset(k), b + offset(k))));
        }
    }
    None
}

pub(super) fn framed(p: &Pixels<'_>, bands: &[RasterBand]) -> Option<[(Point, Point); 2]> {
    if p.mask.is_some() || !(2..=64).contains(&bands.len()) {
        return None;
    }
    let mut budget = 4_000_000;
    for (i, a) in bands.iter().enumerate() {
        let axis = (a.end - a.start).unit();
        for b in &bands[i + 1..] {
            let t = (a.thickness + b.thickness) * 0.5;
            if (a.thickness - b.thickness).abs() > 0.15 * t
                || axis.cross((b.end - b.start).unit()).abs() > 0.01
            {
                continue;
            }
            let [first, last] = if (b.end - b.start).dot(axis) >= 0. {
                [b.start, b.end]
            } else {
                [b.end, b.start]
            };
            let (from, to) = if (first - a.end).dot(axis) > 0. {
                (a.end, first)
            } else {
                (last, a.start)
            };
            let gap = (to - from).dot(axis);
            if !(1.5 * t..=24. * t).contains(&gap) || (to - from).cross(axis).abs() > 0.15 * t {
                continue;
            }
            // A longer chord skipping a short middle pier is not one gap.
            if bands.iter().any(|r| {
                let mid = (r.end + r.start) * 0.5 - from;
                (0. ..gap).contains(&mid.dot(axis))
                    && mid.cross(axis).abs() < t
                    && axis.cross((r.end - r.start).unit()).abs() <= 0.01
            }) {
                continue;
            }
            if let Some(rails) = survey(p, from, to, t, &mut budget) {
                return Some(rails);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(a: f64, b: f64) -> RasterBand {
        RasterBand {
            start: Point::new(a, 30.5),
            end: Point::new(b, 30.5),
            thickness: 20.,
            width_pixels: 20.,
            boundary_coverage: [1.; 2],
            face_source_ids: Default::default(),
            hatch: None,
            mean_luma: 255.,
            dark_fraction: 0.,
        }
    }

    fn check(
        bands: &[RasterBand],
        paint: impl Fn(usize, usize) -> u8,
    ) -> Option<[(Point, Point); 2]> {
        let (width, height) = (240, 64);
        let luma: Vec<_> = (0..width * height)
            .map(|i| paint(i % width, i / width))
            .collect();
        let ink: Vec<_> = luma.iter().map(|&v| v < 174).collect();
        let p = Pixels {
            width,
            height,
            luma: &luma,
            ink: &ink,
            mask: None,
            scale: [1., 1.],
        };
        framed(&p, bands)
    }

    #[test]
    fn returns_actual_faint_lines_inside_the_gap() {
        let rails = check(&[band(10., 70.), band(230., 170.)], |x, y| {
            if (70..170).contains(&x) && matches!(y, 25 | 35) {
                221
            } else {
                255
            }
        })
        .unwrap();
        for ((a, b), y) in rails.into_iter().zip([25.5, 35.5]) {
            assert_eq!((a.x, a.y, b.x, b.y), (78., y, 162., y));
        }
    }

    #[test]
    fn rejects_labels_broken_or_merged_lines_and_solid_ink() {
        for kind in 0..5 {
            assert!(
                check(&[band(10., 70.), band(170., 230.)], |x, y| {
                    let dark = match kind {
                        0 => y == 30,
                        1 => matches!(y, 25 | 35) && !(117..123).contains(&x),
                        2 => matches!(y, 25 | 35) && x % 8 < 5,
                        3 => (25..=35).contains(&y),
                        _ => matches!(y, 29 | 31),
                    };
                    if dark { 0 } else { 255 }
                })
                .is_none()
            );
        }
    }

    #[test]
    fn requires_aligned_flanks_and_a_single_open_interval() {
        let paint = |_: usize, y| if matches!(y, 25 | 35) { 0 } else { 255 };
        let mut far = band(170., 230.);
        far.start.y += 6.;
        far.end.y += 6.;
        assert!(check(&[band(10., 70.), far], paint).is_none());
        assert!(check(&[band(10., 70.), band(170., 230.), band(95., 145.)], paint).is_none());
    }
}
