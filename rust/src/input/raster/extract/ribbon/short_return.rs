//! A short end can leave a single exposed face where a full-length
//! detector requires two. Look for a second face only in the bounded
//! rectangle between that witness and the measured perpendicular return.
use super::super::residual_hatch::Pixels;
use super::{Point, Primitive, RasterBand, Shape};

fn observe(p: &Pixels<'_>, a: Point, b: Point, t: f64) -> Option<RasterBand> {
    let v = a.x == b.x;
    let [dx, dy] = if v { [p.scale[1], p.scale[0]] } else { p.scale };
    let u = (b - a).unit();
    let n = if v {
        Point::new(1., 0.)
    } else {
        Point::new(0., 1.)
    };
    let len = a.distance(b);
    let width = t / dy;
    if !(10. ..=160.).contains(&width) || !(2.5..=5.).contains(&(len / t)) {
        return None;
    }
    let (along, across) = if v {
        (p.height, p.width)
    } else {
        (p.width, p.height)
    };
    let center = a.dot(n) / dy;
    let first = (center - width * 0.5 + 0.5).floor() as usize;
    let last = (center + width * 0.5 - 0.5).ceil() as usize;
    if first < 2 || last >= across - 2 || first >= last {
        return None;
    }
    // From the free end toward the perpendicular host, verify the core
    // at every sample. At the host only the two transitions may disappear.
    let mut sum = 0u64;
    let mut count = 0;
    let mut faces = 0;
    let mut stable = 0;
    let sign = if v { u.y } else { u.x };
    let at = if v { a.y / dx } else { a.x / dx };
    let samples = (len / dx).floor() as usize;
    if !(12..=1000).contains(&samples) {
        return None;
    }
    for k in 3..samples {
        let i = (at + sign * (k as f64 + 0.5)).floor() as usize;
        if i >= along {
            return None;
        }
        let inside = |j| p.index(v, i, j);
        for j in first..last {
            let index = inside(j);
            if !p.ink[index] || p.mask.is_some_and(|mask| !mask[index]) {
                return None;
            }
            sum += u64::from(p.luma[index]);
            count += 1;
        }
        if (samples - k) as f64 > t / dx {
            let pad = (width * 0.18).ceil() as usize;
            if first < pad || last + pad >= across {
                return None;
            }
            faces += 1;
            if !p.ink[inside(first - pad)] && !p.ink[inside(last + pad)] {
                stable += 1;
            }
        }
    }
    let mean = sum as f64 / count as f64;
    if mean > 64. || faces < 10 || faces != stable {
        return None;
    }
    let start = a + u * (3. * dx);
    Some(RasterBand {
        start,
        end: b,
        thickness: t,
        width_pixels: width,
        dark_fraction: 1.,
        mean_luma: mean,
        boundary_coverage: [1.; 2],
        hatch: None,
        face_source_ids: [
            "raster:trace:return:1".into(),
            "raster:trace:return:2".into(),
        ],
    })
}

pub(in crate::input::raster::extract) fn collect(
    p: &Pixels<'_>,
    sources: &mut Vec<Primitive>,
    bands: &mut Vec<RasterBand>,
) {
    if !(4..=8).contains(&bands.len())
        || sources.len() > 128
        || p.width.min(p.height) < 128
        || p.ink.len() > 9_000_000
        || !(0.999..=1.001).contains(&(p.scale[0] / p.scale[1]))
        || bands.iter().any(|b| {
            b.hatch.is_some()
                || b.dark_fraction < 0.985
                || b.mean_luma > 64.
                || !b
                    .face_source_ids
                    .iter()
                    .all(|id| id.starts_with("raster:face:"))
        })
    {
        return;
    }
    let px = p.scale[0].max(p.scale[1]);
    let mut additions = vec![];
    for s in sources.iter().filter(|s| {
        s.id.starts_with("raster:face:") && !bands.iter().any(|b| b.face_source_ids.contains(&s.id))
    }) {
        let Shape::Line { start, end } = s.shape else {
            continue;
        };
        for (a, b) in [(start, end), (end, start)] {
            let u = (b - a).unit();
            let n = Point::new(-u.y, u.x);
            for band in bands.iter() {
                let t = band.thickness;
                let shift = (band.start - a).dot(n);
                if (shift.abs() - t * 0.5).abs() > px
                    || (band.end - band.start).unit().cross(u).abs() > 1e-8
                {
                    continue;
                }
                let gap = (a - band.start).dot(u).min((a - band.end).dot(u));
                if !(2. ..=12.).contains(&(gap / t)) {
                    continue;
                }
                let host = b + n * shift;
                if !bands.iter().any(|h| {
                    (h.end - h.start).unit().dot(u).abs() < 1e-8
                        && host.distance(h.start).min(host.distance(h.end)) <= 2. * px
                }) {
                    continue;
                }
                if let Some(extra) = observe(p, a + n * shift, host, t) {
                    additions.push(extra);
                    if additions.len() > 1 {
                        return;
                    }
                }
            }
        }
    }
    let Some(b) = additions.pop() else {
        return;
    };
    let n = if b.start.x == b.end.x {
        Point::new(1., 0.)
    } else {
        Point::new(0., 1.)
    };
    for (i, id) in b.face_source_ids.iter().enumerate() {
        let offset = n * ((i as f64 - 0.5) * b.thickness);
        sources.push(Primitive {
            id: id.clone(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Line {
                start: b.start + offset,
                end: b.end + offset,
            },
        });
    }
    bands.push(b);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_dark_return_needs_both_transitions_and_continuous_source_ink() {
        let mut ink = vec![false; 128 * 128];
        for y in 34..46 {
            ink[128 * y + 20..128 * y + 68].fill(true);
        }
        let observed = |ink: &[bool], mask: Option<&[bool]>, reversed: bool| {
            let gray = vec![24; ink.len()];
            let p = Pixels {
                width: 128,
                height: 128,
                scale: [1.; 2],
                luma: &gray,
                ink,
                mask,
            };
            let (a, b) = if reversed { (68., 20.) } else { (20., 68.) };
            observe(&p, Point::new(a, 40.), Point::new(b, 40.), 12.)
        };
        for rev in [false, true] {
            let wall = observed(&ink, None, rev).unwrap();
            assert_eq!(wall.start.distance(wall.end), 45.);
            let mut mask = vec![true; ink.len()];
            mask[40 * 128 + 41] = false;
            assert!(observed(&ink, Some(&mask), rev).is_none());
            let mut broken = ink.clone();
            broken[40 * 128 + 41] = false;
            assert!(observed(&broken, None, rev).is_none());
            assert!(observed(&vec![true; ink.len()], None, rev).is_none());
        }
    }
}
