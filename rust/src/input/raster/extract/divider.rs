//! Recover a long solid divider when branches have fragmented one boundary.
//! The surviving face locates the search only. Measure both edges again in
//! the existing pixel plane and require continuous dark stock between them.
use super::{
    Face, MAX_BANDS, MAX_FACES, Primitive, RasterBand, Shape, parallel_bands_overlap,
    residual_hatch::Pixels,
};
use std::collections::BTreeMap;

fn measure(
    px: &Pixels<'_>,
    seed: Face,
    bands: &[RasterBand],
    budget: &mut usize,
) -> Option<RasterBand> {
    let v = seed.vertical;
    let (limit, across, pixel, step) = if v {
        (px.height, px.width, px.scale[0], px.scale[1])
    } else {
        (px.width, px.height, px.scale[1], px.scale[0])
    };
    let first = seed.start.ceil() as usize;
    let last = (seed.end.floor() as usize).min(limit);
    let n = last.saturating_sub(first);
    let max = (across.min(limit) / 40).clamp(8, 100);
    let near = seed.coordinate.round() as usize;
    if seed.ink_half_width > 0. || n < 192.max(limit / 3) || near < 7 || near + 7 >= across {
        return None;
    }
    *budget = budget.checked_sub(n * (max * 8 + 16) + bands.len() * 2)?;
    let ink = |t, u| px.ink[px.index(v, t, u)];
    let observed = |t, u| px.mask.is_none_or(|m| m[px.index(v, t, u)]);
    let mut counts = BTreeMap::new();
    // Estimate the most frequent pair of observed transitions, ignoring T's.
    for t in first..last {
        let (a, b) = (near - 4, near + 3);
        let mut l = match (ink(t, a), ink(t, b)) {
            (true, false) => a,
            (false, true) => b,
            _ => continue,
        };
        let mut r = l + 1;
        while l > 0 && r - l <= max && ink(t, l - 1) {
            l -= 1;
        }
        while r < across && r - l <= max && ink(t, r) {
            r += 1;
        }
        if l > 0
            && r < across
            && (7..=max).contains(&(r - l))
            && near.abs_diff(l).min(near.abs_diff(r)) <= 2
            && observed(t, l - 1)
            && observed(t, r)
        {
            *counts.entry((l, r)).or_insert(0usize) += 1;
        }
    }
    let ((l, r), votes) = counts.into_iter().max_by_key(|&(_, k)| k)?;
    let w = r - l;
    if votes * 5 < n * 3 || n < w * 20 || l < w || r + w >= across {
        return None;
    }
    // Follow continuous material only. Even an isolated light pixel
    // inside the core interrupts the run. Edge antialiasing is tolerated.
    let solid = |t: usize| {
        (l + 1..r - 1).all(|u| ink(t, u) && observed(t, u))
            && (l..r).filter(|&u| ink(t, u)).count() + 1 >= w
    };
    // The surviving edge may continue past a return while the opposite
    // edge steps away. Keep only the longest uninterrupted interval and
    // require it to explain at least nine tenths of the original face.
    // A short unsupported tail can never bridge an interior cut.
    let mut start = first;
    let mut end = first;
    let mut run = first;
    for t in first..last {
        if !solid(t) {
            run = t + 1;
        } else if t + 1 - run > end - start {
            start = run;
            end = t + 1;
        }
    }
    if (end - start) * 10 < n * 9 || n - (end - start) > w * 4 {
        return None;
    }
    // Compute all material statistics on the final retained pixels.
    let mut lo = start;
    let mut hi = end;
    for b in bands {
        let (x, y, at, far) = if v {
            (b.start.x, b.end.x, b.start.y, b.end.y)
        } else {
            (b.start.y, b.end.y, b.start.x, b.end.x)
        };
        if at != far
            || x.min(y) > l as f64 * pixel
            || x.max(y) < r as f64 * pixel
            || b.thickness > w as f64 * pixel * 1.5
        {
            continue;
        }
        let half = b.thickness * 0.5;
        if (at - start as f64 * step).abs() <= half + step * 2. {
            lo = lo.max(((at + half) / step).round() as usize);
        }
        if (at - end as f64 * step).abs() <= half + step * 2. {
            hi = hi.min(((at - half) / step).round().max(0.) as usize);
        }
    }
    let length = hi.checked_sub(lo)?;
    if length as f64 * step <= 15. * w as f64 * pixel {
        return None;
    }
    let mut edges = [0usize; 2];
    let mut sum = 0u64;
    let mut dark = 0usize;
    let mut crossings = Vec::new();
    let mut through = 0;
    for t in start..end {
        if !observed(t, l - 1) || !observed(t, r) || !observed(t, l) || !observed(t, r - 1) {
            return None;
        }
        if (lo..hi).contains(&t) {
            for u in l..r {
                dark += usize::from(ink(t, u));
                sum += u64::from(px.luma[px.index(v, t, u)]);
            }
            for (i, x) in [l, r].into_iter().enumerate() {
                edges[i] += usize::from((x - 1..=x + 1).any(|u| {
                    ink(t, u - 1) == (i == 1)
                        && ink(t, u) == (i == 0)
                        && observed(t, u - 1)
                        && observed(t, u)
                }));
            }
        }
        if (l - w..l)
            .chain(r..r + w)
            .all(|u| observed(t, u) && ink(t, u))
        {
            through += 1;
            if through == (w / 4).max(3) && crossings.last().is_none_or(|&p| t - p > 2 * w) {
                crossings.push(t);
            }
        } else {
            through = 0;
        }
    }
    let area = (length * w) as f64;
    let center = (l + r) as f64 * 0.5;
    let boundary_coverage = edges.map(|e| e as f64 / length as f64);
    if crossings.len() < 3
        || boundary_coverage.iter().any(|&x| x < 0.8)
        || dark as f64 / area < 0.975
        || sum as f64 / area > 45.
    {
        return None;
    }
    let band = RasterBand {
        start: px.point(v, lo as f64, center),
        end: px.point(v, hi as f64, center),
        face_source_ids: Default::default(),
        thickness: w as f64 * pixel,
        width_pixels: w as f64,
        mean_luma: sum as f64 / area,
        dark_fraction: dark as f64 / area,
        boundary_coverage,
        hatch: None,
    };
    let mut anchors = Vec::new();
    let (lo, hi) = (lo as f64, hi as f64);
    *budget = budget.checked_sub(bands.len() * crossings.len())?;
    for b in bands {
        if parallel_bands_overlap(&band, b) {
            return None;
        }
        let (x, y, at) = if v {
            (b.start.x, b.end.x, b.start.y)
        } else {
            (b.start.y, b.end.y, b.start.x)
        };
        if (if v { b.end.y } else { b.end.x }) != at
            || x.min(y) > l as f64 * pixel
            || x.max(y) < r as f64 * pixel
        {
            continue;
        }
        let half = b.thickness * 0.5;
        if b.hatch.is_some()
            || b.mean_luma > 55.
            || b.dark_fraction < 0.95
            || b.face_source_ids
                .iter()
                .any(|s| !s.starts_with("raster:face:"))
            || x.min(y) > (l - w) as f64 * pixel
            || x.max(y) < (r + w) as f64 * pixel
            || b.thickness < band.thickness * 0.3
            || b.thickness > band.thickness * 1.5
        {
            continue;
        }
        if crossings
            .iter()
            .any(|&t| (t as f64 * step - at).abs() <= b.thickness + step)
        {
            anchors.push((at, half, x.min(y), x.max(y)));
        }
    }
    anchors
        .retain(|&(at, half, _, _)| at + half + step >= lo * step && at - half - step <= hi * step);
    // Reject repeated table rules. Require separate levels and a genuine
    // change in the lateral span of the transverse wall network.
    *budget = budget.checked_sub(anchors.len() * anchors.len())?;
    if !anchors.iter().any(|&(a, _, x0, x1)| {
        anchors.iter().any(|&(b, _, y0, y1)| {
            (b - a).abs() >= band.thickness * 4.
                && (x0 - y0).abs().max((x1 - y1).abs()) >= band.thickness * 1.5
        })
    }) || (hi - lo) * step <= 15. * band.thickness
    {
        return None;
    }
    Some(band)
}

pub(super) fn recover(
    px: &Pixels<'_>,
    faces: &[Face],
    primitives: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
) {
    if bands.len() < 2 || bands.len() > 2048 {
        return;
    }
    let mut budget = 8_000_000;
    for &seed in faces {
        if primitives.len() + 2 > MAX_FACES || bands.len() >= MAX_BANDS {
            break;
        }
        let Some(mut b) = measure(px, seed, bands, &mut budget) else {
            continue;
        };
        let offset = if seed.vertical {
            crate::model::Point::new(b.thickness * 0.5, 0.)
        } else {
            crate::model::Point::new(0., b.thickness * 0.5)
        };
        b.face_source_ids = [-1., 1.].map(|sign| {
            let id = format!("raster:divider:{}", primitives.len() + 1);
            primitives.push(Primitive {
                id: id.clone(),
                layer: None,
                stroke_width: None,
                layer_category_override: None,
                shape: Shape::Line {
                    start: b.start + offset * sign,
                    end: b.end + offset * sign,
                },
            });
            id
        });
        bands.push(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_solid_ink_and_independent_crossings_in_both_orientations() {
        let n = 400;
        for v in [false, true] {
            let mut ink = vec![false; n * n];
            let idx = |t: usize, u: usize| if v { t * n + u } else { u * n + t };
            for t in 40..360 {
                for u in 160..168 {
                    ink[idx(t, u)] = true;
                }
            }
            let mut bands = vec![];
            let luma = vec![0; n * n];
            let pixels = Pixels {
                ink: &[],
                luma: &luma,
                width: n,
                height: n,
                scale: [1., 1.],
                mask: None,
            };
            for at in [40, 100, 155, 229] {
                for t in at..at + 4 {
                    for u in 104..210 {
                        ink[idx(t, u)] = true;
                    }
                }
                let point = |u| pixels.point(v, at as f64 + 2., u);
                bands.push(RasterBand {
                    face_source_ids: ["raster:face:1".into(), "raster:face:2".into()],
                    start: point(104.),
                    end: point(210.),
                    thickness: 4.,
                    width_pixels: 4.,
                    dark_fraction: 1.,
                    mean_luma: 0.,
                    boundary_coverage: [1., 1.],
                    hatch: None,
                });
            }
            let face = Face {
                vertical: v,
                start: 40.,
                end: 360.,
                coordinate: 168.,
                ink_half_width: 0.,
            };
            let check = |ink: &[bool], b: &[RasterBand]| {
                measure(
                    &Pixels {
                        ink,
                        luma: &luma,
                        width: n,
                        height: n,
                        scale: [1., 1.],
                        mask: None,
                    },
                    face,
                    b,
                    &mut 1_000_000,
                )
            };
            // Repeated full-width rules alone can also be a table.
            assert!(check(&ink, &bands).is_none());
            for t in 100..104 {
                for u in 104..125 {
                    ink[idx(t, u)] = false;
                }
            }
            bands[1].start = pixels.point(v, 102., 125.);
            let b = check(&ink, &bands).unwrap();
            assert_eq!(b.start, pixels.point(v, 44., 164.));
            assert_eq!(b.end, pixels.point(v, 360., 164.));
            assert!(check(&ink, &bands[..1]).is_none());
            bands.push(b);
            assert!(check(&ink, &bands).is_none());
            bands.pop();
            ink[idx(200, 164)] = false;
            assert!(check(&ink, &bands).is_none());
        }
    }
}
