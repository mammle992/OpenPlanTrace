//! Dense raster walls can contain framed windows whose rails survive the
//! ordinary ink threshold. Exclude only the measured opening. This is a
//! material veto, not a claim that an opening is ready for placement.
use super::residual_hatch::Pixels;

pub(super) fn protect(
    pixels: &Pixels<'_>,
    vertical: bool,
    origin: usize,
    across: std::ops::Range<usize>,
    thickness: f64,
    brightness: &[f64],
    solid: &mut [bool],
) {
    // Only unbroken dark stock with enough samples for separate rails.
    let width = thickness.ceil() as usize;
    // Each flank must still pass the measured material aspect ratio.
    let flank = (thickness * 6.).ceil() as usize;
    if across.len() < 8 || brightness.len() < 2 * flank + 4 * width {
        return;
    }
    let dark = |s: &[f64]| s.iter().all(|&v| v <= 60.);
    let mut cursor = 0;
    while cursor < brightness.len() {
        if brightness[cursor] < 80. {
            cursor += 1;
            continue;
        }
        let start = cursor;
        while cursor < brightness.len() && brightness[cursor] >= 80. {
            cursor += 1;
        }
        let end = cursor;
        let span = end - start;
        if !(4 * width..=(10. * thickness).floor() as usize).contains(&span)
            || start < flank
            || end + flank > brightness.len()
            || !dark(&brightness[start - flank..start])
            || !dark(&brightness[end..end + flank])
            || !solid[start - flank..end + flank].iter().all(|&v| v)
        {
            continue;
        }
        // A darker return at each jamb and a transverse bar between the
        // two lights distinguish a frame from a change in material tone.
        let mid = start + span / 2;
        let pane = brightness[start + span / 4].min(brightness[end - span / 4]);
        let bar = |s: &[f64]| s.iter().any(|&v| v + 24. <= pane);
        let inset = width / 2;
        if pane < 140.
            || !bar(&brightness[start + 1..start + inset])
            || !bar(&brightness[end - inset..end - 1])
            || !bar(&brightness[mid - inset..mid + inset])
        {
            continue;
        }

        let at = |row, col| pixels.index(vertical, origin + row, col);
        let reference = start + span / 4;
        let len = across.len();
        // Require two distinct dark rails between three light channels.
        // Test the very same columns on both sides of the transverse bar.
        let mut count = 0usize;
        for col in across.clone() {
            let v = pixels.luma[at(reference, col)];
            let matches = if count.is_multiple_of(2) {
                v >= 180
            } else {
                v <= 148
            };
            if matches {
                count += 1;
            }
        }
        if count < 5 {
            continue;
        }
        let matches = |row| {
            let delta: usize = across
                .clone()
                .map(|col| {
                    let i = at(row, col);
                    pixels.luma[i].abs_diff(pixels.luma[at(reference, col)]) as usize
                })
                .sum();
            delta <= 12 * len
        };
        let stable = |range: std::ops::Range<usize>| {
            let n = range.len();
            range.filter(|&row| matches(row)).count() * 10 >= n * 9
        };
        // A crop edge or vector knockout must never substitute for glass.
        if stable(start + inset..mid - inset)
            && stable(mid + inset..end - inset)
            && pixels.mask.is_none_or(|mask| {
                (start - width..end + width).all(|row| across.clone().all(|col| mask[at(row, col)]))
            })
        {
            solid[start..end].fill(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 480;
    const W: usize = 10;
    type Rows = [[u8; W]; N];

    fn paired() -> Rows {
        let mut samples = [[8; W]; N];
        for start in [96, 288] {
            samples[start..start + 72].fill([202, 128, 121, 200, 212, 117, 123, 210, 198, 138]);
            for bar in [start + 2, start + 36, start + 69] {
                samples[bar..bar + 2].fill([100; W]);
            }
        }
        samples
    }

    fn run(samples: &Rows, vertical: bool, masked: bool) -> Vec<bool> {
        let (width, height) = if vertical { (W, N) } else { (N, W) };
        let mut luma = vec![0; W * N];
        let mut mask = vec![true; W * N];
        let mut brightness = Vec::new();
        for (row, values) in samples.iter().enumerate() {
            brightness.push(values.iter().map(|&v| f64::from(v)).sum::<f64>() / W as f64);
            for (col, &v) in values.iter().enumerate() {
                let i = if vertical {
                    row * W + col
                } else {
                    col * N + row
                };
                luma[i] = v;
                if masked && row == 113 {
                    mask[i] = false;
                }
            }
        }
        let pixels = Pixels {
            width,
            height,
            luma: &luma,
            ink: &[],
            mask: masked.then_some(&mask),
            scale: [1., 1.],
        };
        let mut solid = vec![true; N];
        protect(&pixels, vertical, 0, 0..W, 12., &brightness, &mut solid);
        solid
    }

    #[test]
    fn removes_only_glazed_intervals_in_either_orientation() {
        for vertical in [false, true] {
            let result = run(&paired(), vertical, false);
            for (i, &is_solid) in result.iter().enumerate() {
                assert_eq!(
                    is_solid,
                    !(96..168).contains(&i) && !(288..360).contains(&i)
                );
            }
        }
    }

    #[test]
    fn requires_jambs_mullion_parallel_rails_and_visible_source() {
        for range in [98..100, 132..134, 165..167] {
            let mut rows = paired();
            let clear = rows[108];
            rows[range].fill(clear);
            assert!(run(&rows, true, false)[..288].iter().all(|v| *v));
        }
        let mut featureless = paired();
        for row in &mut featureless[96..168] {
            if row[0] != 100 {
                row.fill(165);
            }
        }
        let mut short = paired();
        short.rotate_left(42);
        assert!(run(&short, true, false)[..240].iter().all(|v| *v));
        assert!(run(&featureless, false, false)[..288].iter().all(|v| *v));
        assert!(run(&paired(), false, true)[..288].iter().all(|v| *v));
        assert!(run(&[[8; W]; N], true, false).iter().all(|v| *v));
    }
}
