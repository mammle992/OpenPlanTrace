//! Re-measure a fragmented pen against an uninterrupted one, where a colour
//! overlay suppresses neutral ink but leaves the hatching visible.
use super::{
    Face, MAX_BANDS, MAX_FACES, Primitive, RasterBand, Shape, THRESHOLD, hatch,
    parallel_bands_overlap,
    residual_hatch::{Pixels, Seed},
};
use std::collections::BTreeSet;

const BUDGET: usize = 3_000_000;

pub(super) fn append(
    p: &Pixels<'_>,
    faces: &[Face],
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
) {
    let mut work = BUDGET;
    let mut found = Vec::new();
    for (i, &rail) in faces.iter().enumerate() {
        let length = (rail.end - rail.start) as usize;
        if rail.ink_half_width != 0.5 || !(96..=1024).contains(&length) {
            continue;
        }
        let Some(rest) = work.checked_sub(faces.len()) else {
            return;
        };
        work = rest;
        let mut lanes = BTreeSet::new();
        for other in faces {
            let delta = other.coordinate - rail.coordinate;
            if rail.vertical != other.vertical
                || other.ink_half_width != 0.5
                || !(9.0..=28.).contains(&delta.abs())
                || other.end - other.start > length as f64 * 0.5
                || other.start < rail.start
                || other.end > rail.end
            {
                continue;
            }
            // A single surviving row may be either half of the dark pen.
            let at = other.coordinate as usize;
            lanes.insert(at);
            if let Some(previous) = at.checked_sub(1) {
                lanes.insert(previous);
            }
        }
        for lane in lanes {
            // Capped cores skip varying_core's per-column histograms. Bound
            // two cap searches, the edge pass and the local phase profiles
            // by the candidate's measured width, even when it is rejected.
            let span = lane.abs_diff(rail.coordinate as usize) + 4;
            let cost = (length * 4 + span * 2) * span + bands.len();
            let Some(rest) = work.checked_sub(cost) else {
                return;
            };
            work = rest;
            let Some((face, band)) = measure(
                p,
                rail,
                lane,
                &primitives[i],
                primitives.len() + found.len() + 1,
            ) else {
                continue;
            };
            if bands.iter().any(|b| parallel_bands_overlap(b, &band)) {
                continue;
            }
            if found.iter().any(|(_, b)| parallel_bands_overlap(b, &band))
                || primitives.len() + found.len() >= MAX_FACES
                || bands.len() + found.len() >= MAX_BANDS
            {
                return;
            }
            found.push((face, band));
        }
    }
    for (face, band) in found {
        primitives.push(face);
        bands.push(band);
    }
}

fn measure(
    p: &Pixels<'_>,
    rail: Face,
    lane: usize,
    source: &Primitive,
    number: usize,
) -> Option<(Primitive, RasterBand)> {
    let vertical = rail.vertical;
    let cross = rail.coordinate as usize;
    let side = usize::from(lane < cross);
    let [a, b] = [rail.start as usize, rail.end as usize];
    let [lo, hi] = if side == 0 {
        [cross + 2, lane]
    } else {
        [lane + 2, cross.checked_sub(1)?]
    };
    let width = hi.checked_sub(lo)?;
    let [outer, wide, inner] = if side == 0 {
        [cross.checked_sub(1)?, lane + 2, lane]
    } else {
        [cross + 1, lane.checked_sub(1)?, lane + 1]
    };
    if width < 7
        || outer.max(wide) >= (if vertical { p.width } else { p.height })
        || b > (if vertical { p.height } else { p.width })
        || b.saturating_sub(a) < 10 * (width + 4)
    {
        return None;
    }
    let intensity = |t, c| p.luma[p.index(vertical, t, c)];
    let cap = |t| (lo..hi).all(|c| intensity(t, c) < 128);
    let margin = width + 4;
    let left = (a..a + margin).find(|&t| cap(t));
    let right = (b - margin..b).rev().find(|&t| cap(t));
    let along = match (left, right) {
        (Some(t), None) => [t, b],
        (None, Some(t)) => [a, t + 1],
        _ => return None,
    };
    let mut colour = 0;
    let mut blocked = 0;
    let mut support = 0;
    let n = along[1] - along[0];
    for t in along[0]..along[1] {
        let at = |c| p.index(vertical, t, c);
        if !p.ink[at(cross)]
            || intensity(t, inner) >= THRESHOLD
            || p.mask
                .is_some_and(|m| (outer.min(wide)..=outer.max(wide)).any(|c| !m[at(c)]))
            || !(lo..hi).any(|c| intensity(t, c) < THRESHOLD)
        {
            return None;
        }
        blocked += usize::from(intensity(t, outer) < THRESHOLD || intensity(t, wide) < THRESHOLD);
        colour += usize::from(!p.ink[at(inner)]);
        support +=
            usize::from(intensity(t, lane) < THRESHOLD && intensity(t, lane + 1) < THRESHOLD);
    }
    if blocked * 10 > n || colour * 4 < n || support * 10 < n * 9 {
        return None;
    }
    let across = lane as f64 + 1.;
    let pen = Face {
        coordinate: across,
        ink_half_width: 1.,
        start: along[0] as f64,
        end: along[1] as f64,
        ..rail
    };
    let mut pair = [rail, pen];
    pair.swap(0, side);
    let h = hatch::capped_core(p, vertical, along, [lo, hi], pair.map(|f| f.ink_half_width))?;
    if h.stationary_correlation > -0.65
        || h.diagonal_support < 0.55
        || h.crossing_count < 16
        || h.pitch_cv > 0.25
        || h.longitudinal_coverage < 0.90
    {
        return None;
    }
    let face = Primitive {
        id: format!("raster:tinted:{number}"),
        shape: Shape::Line {
            start: p.point(vertical, pen.start, across),
            end: p.point(vertical, pen.end, across),
        },
        ..source.clone()
    };
    let mut sources = [source.clone(), face.clone()];
    sources.swap(0, side);
    let mut band = p.band(
        Seed {
            indices: [0, 1],
            along,
            interior: [lo, hi],
            min_length: 96,
        },
        &pair,
        &sources,
        h,
    );
    // Coverage is measured on both tinted pen rows here, unlike the neutral mask.
    band.boundary_coverage[1 - side] = support as f64 / n as f64;
    Some((face, band))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;

    fn candidate(gap: bool, painted: bool, flat: bool, cap: bool) -> Option<RasterBand> {
        let (width, height) = (224, 32);
        let mut luma = vec![255; width * height];
        let mut ink = vec![false; width * height];
        let mut mask = vec![true; width * height];
        for x in 8..208 {
            luma[5 * width + x] = 55;
            ink[5 * width + x] = true;
            luma[16 * width + x] = 75;
            luma[17 * width + x] = 96;
            if gap && (84..112).contains(&x) {
                continue;
            }
            if painted && x == 120 {
                mask[9 * width + x] = false;
            }
            let phase = x % 8;
            let at = phase.min(8 - phase) * 2;
            for i in 0..9usize {
                if flat || i.abs_diff(at) <= 1 || cap && x == 8 {
                    luma[(7 + i) * width + x] = 90;
                }
            }
        }
        let pixels = Pixels {
            width,
            height,
            ink: &ink,
            luma: &luma,
            mask: Some(&mask),
            scale: [1., 1.],
        };
        let rail = Face {
            vertical: false,
            coordinate: 5.5,
            ink_half_width: 0.5,
            start: 8.,
            end: 208.,
        };
        let source = Primitive {
            id: "raster:face:1".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Line {
                start: Point::new(8., 5.5),
                end: Point::new(208., 5.5),
            },
        };
        measure(&pixels, rail, 16, &source, 2).map(|(_, b)| b)
    }

    #[test]
    fn requires_measured_cap_and_repetition_on_the_tinted_span() {
        let b = candidate(false, false, false, true).expect("independent hatch and cap");
        assert_eq!((b.start.x, b.end.x, b.width_pixels), (8., 208., 13.));
        assert!(candidate(false, false, false, false).is_none());
        assert!(candidate(false, false, true, true).is_none());
    }
    #[test]
    fn intact_pens_never_override_a_blank_door_or_authored_mask() {
        assert!(candidate(true, false, false, true).is_none());
        assert!(candidate(false, true, false, true).is_none());
    }
}
