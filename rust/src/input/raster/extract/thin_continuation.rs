//! Recover a resampled face beside a retained, hatched partition. A rejected
//! stroke cannot enter general face pairing or extend past an empty section.
use super::{
    Face, MAX_BANDS, MAX_FACES, Primitive, RasterBand, Shape, hatch, parallel_bands_overlap,
    residual_hatch::{Pixels, Seed},
};
use std::collections::HashMap;

const MAX_WORK: usize = 2_000_000;

pub(super) fn append(
    p: &Pixels<'_>,
    faces: &[Face],
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
    pens: &[Face],
    receipts: &[crate::input::raster::RasterCourseReceipt],
) {
    // Until the final source filter, each primitive has the same index as
    // its measured face. Stage additions separately to retain that invariant.
    if faces.len() != primitives.len() {
        return;
    }
    let by_id: HashMap<_, _> = primitives
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    let mut work = MAX_WORK;
    let mut found = Vec::new();
    let mut corrections = Vec::new();
    for (index, anchor) in bands.iter().enumerate() {
        let Some(pattern) = anchor.hatch.as_ref() else {
            continue;
        };
        if pattern.crossing_count < 8
            || pattern.stationary_correlation > -0.2
            || pattern.diagonal_support < 0.6
            || anchor.width_pixels > 64.
        {
            continue;
        }
        for (side, id) in anchor.face_source_ids.iter().enumerate() {
            let Some(&i) = by_id.get(id.as_str()) else {
                return;
            };
            let Some(&rail) = faces.get(i) else { return };
            let axis = usize::from(rail.vertical);
            let endpoints = [anchor.start, anchor.end].map(|pt| {
                ((if rail.vertical { pt.y } else { pt.x }) / p.scale[axis]).round() as usize
            });
            for (direction, at) in endpoints.into_iter().enumerate() {
                let forward = direction == 1;
                let reach = if forward {
                    rail.end - at as f64
                } else {
                    at as f64 - rail.start
                };
                if reach < 24. || !(0.5..=2.5).contains(&rail.ink_half_width) {
                    continue;
                }
                let Some(remaining) = work.checked_sub(pens.len()) else {
                    return;
                };
                work = remaining;
                for &pen in pens {
                    let offset =
                        (rail.coordinate - pen.coordinate) * if side == 1 { 1. } else { -1. };
                    if pen.vertical != rail.vertical
                        || offset < 8.
                        || offset > anchor.width_pixels
                        || pen.start >= at as f64
                        || pen.end <= at as f64
                    {
                        continue;
                    }
                    let len = if forward {
                        (rail.end.min(pen.end) as usize).saturating_sub(at)
                    } else {
                        at.saturating_sub(rail.start.max(pen.start) as usize)
                    };
                    if len < 24 || len as f64 > 24. * anchor.width_pixels {
                        continue;
                    }
                    let Some(rest) =
                        work.checked_sub((len + 256) * 4 * (offset as usize + 6) + bands.len())
                    else {
                        return;
                    };
                    work = rest;
                    let Some((mut face, band)) = measure(
                        p,
                        [rail, pen],
                        side,
                        at,
                        forward,
                        len,
                        [
                            primitives[i].clone(),
                            Primitive {
                                id: format!("raster:face:{}", primitives.len() + found.len() + 1),
                                ..primitives[i].clone()
                            },
                        ],
                    ) else {
                        continue;
                    };
                    let Some(h) = band.hatch.as_ref() else {
                        continue;
                    };
                    if (h.mean_pitch_pixels - pattern.mean_pitch_pixels).abs()
                        > pattern.mean_pitch_pixels * 0.25
                        || bands
                            .iter()
                            .any(|other| parallel_bands_overlap(other, &band))
                    {
                        continue;
                    }
                    if found
                        .iter()
                        .any(|(_, other)| parallel_bands_overlap(other, &band))
                        || bands.len() + found.len() >= MAX_BANDS
                        || primitives.len() + found.len() >= MAX_FACES
                    {
                        return;
                    }
                    if !receipts
                        .iter()
                        .any(|r| r.return_band_index == index || r.band_indices.contains(&index))
                        && !corrections.iter().any(|(old, _)| *old == index)
                        && let Some((longer, corrected)) = refine_boundary(
                            p,
                            [rail, pen],
                            side,
                            endpoints,
                            [primitives[i].clone(), face.clone()],
                            anchor,
                            &band,
                            bands,
                            &mut work,
                        )
                    {
                        face = longer;
                        corrections.push((index, corrected));
                    }
                    found.push((face, band));
                }
            }
        }
    }
    for (index, corrected) in corrections {
        bands[index] = corrected;
    }
    for (source, band) in found {
        primitives.push(source);
        bands.push(band);
    }
}

/// A nearby cabinet outline can be mistaken for a wall face when a wider
/// candidate borrows its neighbour's hatching. Correct it only if the new
/// axis continues to an independently measured strip on the other side,
/// with an uninterrupted paper channel separating the false edge.
#[allow(clippy::too_many_arguments)]
fn refine_boundary(
    p: &Pixels<'_>,
    pair: [Face; 2],
    side: usize,
    [lo, hi]: [usize; 2],
    sources: [Primitive; 2],
    anchor: &RasterBand,
    continuation: &RasterBand,
    bands: &[RasterBand],
    work: &mut usize,
) -> Option<(Primitive, RasterBand)> {
    let [rail, pen] = pair;
    let len = hi.checked_sub(lo)?;
    if !(24..=512).contains(&len)
        || pen.start > lo as f64
        || pen.end < hi as f64
        || rail.start > lo as f64
        || rail.end < hi as f64
    {
        return None;
    }
    *work = work.checked_sub(bands.len() + (len + 256) * 4 * (anchor.width_pixels as usize + 6))?;
    let vertical = rail.vertical;
    let project = |pt: crate::model::Point| {
        if vertical {
            pt.x / p.scale[0]
        } else {
            pt.y / p.scale[1]
        }
    };
    let axis = project(continuation.start);
    let along = |pt: crate::model::Point| {
        if vertical {
            pt.y / p.scale[1]
        } else {
            pt.x / p.scale[0]
        }
    };
    let far = if along(continuation.end).round() as usize == lo {
        hi
    } else {
        lo
    };
    if !bands.iter().any(|other| {
        other.face_source_ids[side] == anchor.face_source_ids[side]
            && (project(other.start) - axis).abs() < 1e-6
            && (other.width_pixels - continuation.width_pixels).abs() <= 3.
            && along(other.start).round() <= far as f64
            && along(other.end).round() >= far as f64
            && (if far == hi {
                along(other.end) - far as f64
            } else {
                far as f64 - along(other.start)
            }) >= continuation.width_pixels * 2.
    }) {
        return None;
    }
    let old = anchor.hatch.as_ref()?;
    let width = anchor.width_pixels - continuation.width_pixels;
    let separation = width - 2. * old.face_ink_half_widths_pixels[1 - side];
    if separation < 2. || separation.fract() != 0. {
        return None;
    }
    let from = if side == 1 {
        project(anchor.start) - anchor.width_pixels * 0.5 + 2. * old.face_ink_half_widths_pixels[0]
    } else {
        axis + continuation.width_pixels * 0.5
    };
    let first = from.round() as usize;
    let end = first.checked_add(separation as usize)?;
    if end > (if vertical { p.width } else { p.height })
        || hi > (if vertical { p.height } else { p.width })
    {
        return None;
    }
    if !(lo..hi).all(|t| {
        (first..end).all(|c| {
            let i = p.index(vertical, t, c);
            p.luma[i] >= 200 && p.mask.is_none_or(|m| m[i])
        })
    }) {
        return None;
    }
    let (mut face, corrected) = measure(p, pair, side, lo, true, len, sources)?;
    let new = corrected.hatch.as_ref()?;
    if new.mean_pitch_pixels != old.mean_pitch_pixels
        || new.crossing_count != old.crossing_count
        || new.diagonal_support < 0.6
        || corrected.start.distance(corrected.end) != anchor.start.distance(anchor.end)
    {
        return None;
    }
    let Shape::Line { start, end } = &mut face.shape else {
        return None;
    };
    let [x, y] =
        [continuation.start, continuation.end].map(|pt| if vertical { pt.y } else { pt.x });
    if vertical {
        start.y = start.y.min(x);
        end.y = end.y.max(y)
    } else {
        start.x = start.x.min(x);
        end.x = end.x.max(y)
    }
    Some((face, corrected))
}

fn measure(
    p: &Pixels<'_>,
    [rail, pen]: [Face; 2],
    side: usize,
    at: usize,
    forward: bool,
    len: usize,
    mut sources: [Primitive; 2],
) -> Option<(Primitive, RasterBand)> {
    // A two-column fringe of a single-pixel trace must vary in unison,
    // with independent background evidence just beyond it.
    let vertical = rail.vertical;
    let central = pen.coordinate as usize;
    let outward = if side == 1 { -1 } else { 1 };
    let edge = central.checked_add_signed(outward * 3)?;
    let (major, limit) = if vertical {
        (p.height, p.width)
    } else {
        (p.width, p.height)
    };
    if at > major
        || len > (if forward { major - at } else { at })
        || central >= limit
        || rail.coordinate as usize >= limit
    {
        return None;
    }
    let fringe = [
        central.checked_add_signed(outward)?,
        central.checked_add_signed(outward * 2)?,
    ];
    let inner = if side == 1 {
        [
            central + 1,
            ((rail.coordinate - rail.ink_half_width) as usize).checked_sub(1)?,
        ]
    } else {
        [
            (rail.coordinate + rail.ink_half_width) as usize + 1,
            central,
        ]
    };
    let outside = if side == 1 {
        (rail.coordinate + rail.ink_half_width) as usize
    } else {
        ((rail.coordinate - rail.ink_half_width) as usize).checked_sub(1)?
    };
    if edge >= limit
        || outside >= limit
        || inner[1] > limit
        || inner[1].saturating_sub(inner[0]) < 7
    {
        return None;
    }
    let mut n = 0;
    let mut fringe_hits = 0;
    let mut blocked = 0;
    for k in 0..len {
        let t = if forward { at + k } else { at - k - 1 };
        let idx = |c| p.index(vertical, t, c);
        let ink = |c| p.ink[idx(c)];
        if !ink(central)
            || !ink(rail.coordinate as usize)
            || !(inner[0]..inner[1]).any(ink)
            || p.mask
                .is_some_and(|m| (edge.min(outside)..=edge.max(outside)).any(|c| !m[idx(c)]))
        {
            break;
        }
        if ink(fringe[0]) != ink(fringe[1]) {
            return None;
        }
        n += 1;
        fringe_hits += usize::from(ink(fringe[0]));
        blocked += usize::from(ink(edge) || ink(outside));
    }
    if n < 24 || fringe_hits * 5 < n || fringe_hits * 10 > n * 9 || blocked * 10 > n {
        return None;
    }
    let along = if forward { [at, at + n] } else { [at - n, at] };
    let mut pair = [
        rail,
        Face {
            coordinate: pen.coordinate + outward as f64,
            ink_half_width: 1.5,
            ..pen
        },
    ];
    sources[1].shape = Shape::Line {
        start: p.point(vertical, along[0] as f64, pair[1].coordinate),
        end: p.point(vertical, along[1] as f64, pair[1].coordinate),
    };
    pair.swap(0, side);
    sources.swap(0, side);
    let h = hatch::measure(
        p.luma,
        p.width,
        p.height,
        vertical,
        along[0],
        along[1],
        inner[0],
        inner[1],
        pair.map(|f| f.ink_half_width),
        p.mask,
    )?;
    // Use the same phase separation as residual_hatch. Sampling a narrow
    // core can attenuate both shifted peaks while preserving their contrast
    // against the unshifted response.
    if h.crossing_count < 8
        || h.stationary_correlation > -0.2
        || h.diagonal_support - h.stationary_correlation < 0.95
    {
        return None;
    }
    let band = p.band(
        Seed {
            indices: [0, 1],
            along,
            interior: inner,
            min_length: 24,
        },
        &pair,
        &sources,
        h,
    );
    Some((sources[1 - side].clone(), band))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;

    // Two identical intermittent columns flank a continuous pen. The
    // uninterrupted opposite rail is shared with a previously measured wall.
    fn scenario(
        gap: bool,
        mask: bool,
        hatching: bool,
        duplicate: bool,
        cabinet: Option<bool>,
    ) -> Vec<RasterBand> {
        let (width, height) = (240, 48);
        let mut luma = vec![255; width * height];
        let mut eligible = vec![true; width * height];
        for x in 0..width {
            let mut dark = |y| luma[y * width + x] = 45;
            dark(12);
            dark(27);
            if cabinet.is_some() && (160..200).contains(&x) {
                dark(5);
                if cabinet == Some(false) {
                    dark(8);
                }
            }
            if x % 8 < 5 {
                dark(10);
                dark(11);
            }
            if gap && (40..80).contains(&x) {
                continue;
            }
            if mask && (40..80).contains(&x) {
                eligible[20 * width + x] = false;
            }
            let phase = x % 8;
            let at = phase.min(8 - phase) * 3;
            for y in 0..13usize {
                if !hatching || y.abs_diff(at) <= 1 {
                    dark(13 + y);
                }
            }
        }
        let ink = luma.iter().map(|&v| v < 174).collect::<Vec<_>>();
        let p = Pixels {
            width,
            height,
            luma: &luma,
            ink: &ink,
            mask: mask.then_some(&eligible),
            scale: [1., 1.],
        };
        let pen = Face {
            vertical: false,
            coordinate: 12.5,
            start: 0.,
            end: 200.,
            ink_half_width: 0.5,
        };
        let faces = [
            Face {
                coordinate: 10.5,
                start: 160.,
                ..pen
            },
            Face {
                coordinate: 27.5,
                end: 240.,
                ..pen
            },
        ];
        let mut primitives: Vec<_> = faces
            .iter()
            .enumerate()
            .map(|(index, face)| Primitive {
                id: format!("raster:face:{}", index + 1),
                shape: Shape::Line {
                    start: Point::new(face.start, face.coordinate),
                    end: Point::new(face.end, face.coordinate),
                },
                layer: None,
                stroke_width: None,
                layer_category_override: None,
            })
            .collect();
        let anchor = RasterBand {
            start: Point::new(160., 19.),
            end: Point::new(200., 19.),
            width_pixels: 18.,
            thickness: 18.,
            face_source_ids: [primitives[0].id.clone(), primitives[1].id.clone()],
            boundary_coverage: [1., 1.],
            dark_fraction: 0.5,
            mean_luma: 140.,
            hatch: Some(super::super::RasterHatch {
                mean_pitch_pixels: 4.,
                pitch_cv: 0.,
                crossing_count: 10,
                diagonal_support: 0.9,
                stationary_correlation: -0.7,
                contrast: 100.,
                longitudinal_coverage: 0.96,
                face_ink_half_widths_pixels: [0.5, 0.5],
            }),
        };
        let mut bands = vec![anchor.clone()];
        if cabinet.is_some() {
            bands[0].start.y = 16.5;
            bands[0].end.y = 16.5;
            bands[0].thickness = 23.;
            bands[0].width_pixels = 23.;
            bands.push(RasterBand {
                start: Point::new(200., 19.),
                end: Point::new(240., 19.),
                hatch: None,
                ..anchor.clone()
            });
        }
        if duplicate {
            bands.push(RasterBand {
                start: Point::new(24., 19.),
                end: Point::new(88., 19.),
                hatch: None,
                ..anchor
            });
        }
        let n = bands.len();
        append(&p, &faces, &mut primitives, &mut bands, &[pen], &[]);
        assert_eq!(primitives.len() - 2, bands.len() - n);
        if cabinet.is_some() {
            bands
        } else {
            bands.split_off(n)
        }
    }
    fn continuation(gap: bool, mask: bool, hatching: bool, duplicate: bool) -> Vec<RasterBand> {
        scenario(gap, mask, hatching, duplicate, None)
    }
    #[test]
    fn cabinet_edge_is_excluded_only_across_a_completely_clear_channel() {
        for clear in [true, false] {
            let walls = scenario(false, false, true, false, Some(clear));
            assert_eq!(walls.len(), 3);
            assert_eq!(walls[0].width_pixels, if clear { 18. } else { 23. });
            assert_eq!(walls[0].start.x, walls[2].end.x);
            assert_eq!(walls[0].end.x, walls[1].start.x);
        }
    }
    #[test]
    fn two_column_fringe_requires_new_local_hatch_and_clear_ownership() {
        let recovered = continuation(false, false, true, false);
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].start, Point::new(0., 19.));
        assert_eq!(recovered[0].end, Point::new(160., 19.));
        assert!(continuation(false, false, false, false).is_empty());
        assert!(continuation(false, false, true, true).is_empty());
    }
    #[test]
    fn continuous_rails_never_bridge_an_opening_or_vector_mask() {
        for (gap, mask) in [(true, false), (false, true)] {
            let recovered = continuation(gap, mask, true, false);
            assert_eq!(recovered.len(), 1);
            assert_eq!(recovered[0].start.x, 80.);
            assert_eq!(recovered[0].end.x, 160.);
        }
    }
}
