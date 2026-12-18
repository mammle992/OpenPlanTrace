//! A faint hinged leaf may disappear from the neutral pen inventory when
//! the room is tinted. Seed at a retained frame rail instead. Both rails,
//! a clear passage, two material stops, a finite contrasting leaf and its
//! quarter-circle must agree. These receipts never seed additional stock.
use super::{
    Face, MAX_RECEIPTS, MAX_WORK, Mark, Pixels, RasterHingedDoorReceipt, Samples, THRESHOLD,
    Verified, arc_score, charge,
};
use crate::input::raster::RasterFramedDoorReceipt;
use std::collections::HashSet;

pub(super) fn read(r: &RasterFramedDoorReceipt) -> Option<Mark> {
    let pair = |[a, b]: [u32; 2]| (a <= 32768 && b <= 32768).then_some([a as i32, b as i32]);
    Some(Mark {
        vertical: r.vertical,
        rough: pair(r.rough_jambs)?,
        cross: pair(r.cross)?,
        leaf: pair(r.leaf)?,
        hinge_at_high: r.hinge_at_high,
        opens_high: r.opens_high,
    })
}

#[derive(Clone, Copy)]
struct Frame<'a> {
    p: Samples<'a>,
    vertical: bool,
    axis: i32,
    hinge: i32,
    out: i32,
}

impl Frame<'_> {
    fn luma(self, a: i32, c: i32) -> Option<i32> {
        Some(i32::from(self.p.at(self.vertical, a, c)?.0))
    }

    fn stroke(self, k: i32) -> Option<bool> {
        let c = self.hinge + self.out * k;
        let ink = self.luma(self.axis, c)?;
        Some(
            ink <= 210
                && self.luma(self.axis - 3, c)? >= ink + 20
                && self.luma(self.axis + 3, c)? >= ink + 20,
        )
    }

    fn leaf(self) -> Option<i32> {
        let mut run = 0;
        let mut supported = 0;
        for k in 1..=150 {
            let c = self.hinge + self.out * k;
            if self.stroke(k)? {
                supported += 1;
                run = k;
            } else if k > run + 1 {
                break;
            }
            // At the tangent the arc occupies one of the flanks.
            if k > run && self.luma(self.axis, c)? < i32::from(THRESHOLD) {
                run = k;
            }
        }
        ((34..=144).contains(&run)
            && supported * 100 >= run * 94
            && self.luma(self.axis, self.hinge + (run + 2) * self.out)?
                >= self.luma(self.axis, self.hinge + run * self.out)? + 24)
            .then_some(run)
    }

    fn rail(self, along: [i32; 2], c: i32, work: &mut usize) -> Option<(i32, i32)> {
        let [a, b] = along;
        charge(work, ((b - a) * 3) as usize)?;
        let mut contrast = 0;
        let mut count = 0;
        let mut neutral = 0;
        for i in a..b {
            let (l, n) = self.p.at(self.vertical, i, c)?;
            if l >= THRESHOLD {
                if (i - a + 1 - count) * 5 > b - a {
                    return None;
                }
                continue;
            }
            let delta = (self.luma(i, c - 2)? + self.luma(i, c + 2)?) / 2 - i32::from(l);
            if delta >= 22 {
                count += 1;
                contrast += delta;
                neutral += i32::from(n);
            }
        }
        (count * 5 >= (b - a) * 4).then_some((contrast, neutral))
    }

    // Use the clear core between the two pens, excluding their antialiasing.
    fn section(self, axis: i32, core: [i32; 2]) -> Option<(i32, i32)> {
        let mut sum = 0;
        let mut dark = 0;
        for c in core[0]..core[1] {
            let l = self.luma(axis, c)?;
            sum += l;
            dark += i32::from(l < 184);
        }
        Some((sum / (core[1] - core[0]), dark))
    }

    fn cap(self, i: i32, d: i32, core: [i32; 2]) -> Option<bool> {
        let n = core[1] - core[0];
        let (mean, dark) = self.section(i, core)?;
        if dark * 3 < n * 2 || mean > 174 {
            return Some(false);
        }
        let (inside, _) = self.section(i - d, core)?;
        if inside < mean + 28 || inside < 185 {
            return Some(false);
        }
        let mut stock = 0;
        let mut ink = 0;
        for j in 0..5 {
            for c in core[0] - 2..core[1] + 2 {
                let (l, neutral) = self.p.at(self.vertical, i + j * d, c)?;
                stock += i32::from(l < THRESHOLD);
                ink += i32::from(neutral);
            }
        }
        Some(stock >= (n + 4) * 3 && ink >= n)
    }

    fn measure(
        self,
        radius: i32,
        toward: i32,
        work: &mut usize,
    ) -> Option<(Mark, Verified, [i32; 2])> {
        let axis = self.axis;
        let hinge = self.hinge;
        let end = axis + toward * radius;
        let along = [axis.min(end) + 5, axis.max(end) - 5];
        let (_, left) = self.rail(along, hinge, work)?;
        let mut m = Mark {
            vertical: self.vertical,
            rough: [0; 2],
            cross: [0; 2],
            leaf: [axis, hinge + self.out * radius],
            hinge_at_high: toward < 0,
            opens_high: self.out > 0,
        };
        // A curved sweep is much rarer than paired rails on ruled drawings.
        // Reject a missing arc before searching every possible frame width.
        charge(work, 120)?;
        let score = arc_score(self.p, m, hinge, radius)?;
        let mut best = None;
        for width in 8..=(radius / 3).min(32) {
            let c = hinge - self.out * width;
            if let Some((s, right)) = self.rail(along, c, work)
                && (left + right) * 2 >= along[1] - along[0]
                && best.is_none_or(|(score, _)| s > score)
            {
                best = Some((s, c));
            }
        }
        let (_, other) = best?;
        let cross = [hinge.min(other), hinge.max(other) + 1];
        let core = [cross[0] + 2, cross[1] - 2];
        let width = cross[1] - cross[0];
        m.cross = cross;
        charge(work, (width * (radius * 10 + 160)) as usize)?;
        let reach = (width / 2).clamp(4, 12);
        let near =
            (2..=reach).find(|&k| self.cap(axis - toward * k, -toward, core) == Some(true))?;
        // The latch pen may be up to two pixels beyond the sampled tangent.
        // It cannot simultaneously be the stop behind that pen.
        let far = (3..=(radius * 3 / 5).min(162 - radius - near))
            .find(|&k| self.cap(end + toward * k, toward, core) == Some(true))?;
        let cap_a = axis - toward * near;
        let cap_b = end + toward * far;
        m.rough = [cap_a.min(cap_b) + 1, cap_a.max(cap_b)];
        m.bounds()?;
        let n = core[1] - core[0];
        let mut filled = 0;
        let mut blocked = 0;
        for a in m.rough[0] + 2..m.rough[1] - 2 {
            let (_, d) = self.section(a, core)?;
            filled += d;
            blocked += i32::from(d * 4 >= n * 3);
        }
        if filled * 7 > n * (m.rough[1] - m.rough[0]) || blocked > 6 {
            return None;
        }
        // Close the active leaf at the independently observed frame stroke.
        // A wider assembly may have a partial-height divider at that point.
        let mut latch = None;
        for a in end - 2..=end + 2 {
            let (mean, d) = self.section(a, core)?;
            let penalty = (a - end).abs() * 4;
            if d * 4 >= n * 3 && mean <= 176 && latch.is_none_or(|(q, _)| mean + penalty < q) {
                latch = Some((mean + penalty, a));
            }
        }
        let active_end = if far <= reach + 3 {
            latch?.1
        } else {
            let (mean, d) = self.section(end, core)?;
            if far * 4 < radius || d * 5 < n * 2 || mean > 196 || score < 1500 {
                return None;
            }
            // A wider frame needs both rails all the way to its remote
            // stop. Never borrow a far hatch beyond a blank strip.
            for i in 1..far {
                let a = end + toward * i;
                if self.luma(a, hinge)? >= i32::from(THRESHOLD)
                    || self.luma(a, other)? >= i32::from(THRESHOLD)
                {
                    return None;
                }
            }
            end
        };
        // Keep the half-open pixel interval between the two jamb pens.
        // Including the low pen would add one solid pixel on reflection.
        let active = [axis.min(active_end) + 1, axis.max(active_end)];
        if active[0] <= m.rough[0] || active[1] >= m.rough[1] {
            return None;
        }
        for i in active[0]..active[1] {
            if self.section(i, core)?.1 == n {
                return None;
            }
        }
        Some((m, Verified { hinge, score }, active))
    }
}

pub(super) fn verify(p: Samples<'_>, m: Mark, work: &mut usize) -> Option<(Verified, [i32; 2])> {
    let f = Frame {
        p,
        vertical: m.vertical,
        axis: m.leaf[0],
        hinge: if m.opens_high {
            m.cross[1] - 1
        } else {
            m.cross[0]
        },
        out: if m.opens_high { 1 } else { -1 },
    };
    let (expected, proof, active) =
        f.measure(f.leaf()?, if m.hinge_at_high { -1 } else { 1 }, work)?;
    (m == expected).then_some((proof, active))
}

pub(in super::super) fn collect(
    pixels: &Pixels<'_>,
    faces: &[Face],
    existing: &[RasterHingedDoorReceipt],
) -> Vec<RasterFramedDoorReceipt> {
    let p = Samples::from_pixels(pixels);
    let mut work = MAX_WORK;
    let mut seen = HashSet::new();
    let mut choices = Vec::new();
    for face in faces
        .iter()
        .filter(|f| f.end - f.start >= 32. && f.ink_half_width <= 2.)
    {
        let hinge = face.coordinate.floor() as i32;
        for out in [-1, 1] {
            for axis in face.start as i32 - 5..face.end as i32 + 5 {
                if charge(&mut work, 5).is_none() {
                    return vec![];
                }
                let f = Frame {
                    p,
                    vertical: face.vertical,
                    axis,
                    hinge,
                    out,
                };
                if f.stroke(4) != Some(true)
                    || f.stroke(12) != Some(true)
                    || !seen.insert((f.vertical, axis, hinge, out))
                {
                    continue;
                }
                // Centered thick pen coordinates can differ by one pixel
                // from the rail that actually meets the leaf.
                for candidate in [hinge, hinge - 1, hinge + 1] {
                    let f = Frame {
                        hinge: candidate,
                        ..f
                    };
                    if charge(&mut work, 600).is_none() {
                        return vec![];
                    }
                    let Some(radius) = f.leaf() else { continue };
                    for toward in [-1, 1] {
                        let Some((m, proof, active)) = f.measure(radius, toward, &mut work) else {
                            continue;
                        };
                        if existing
                            .iter()
                            .any(|r| Mark::from_receipt(r).is_some_and(|old| m.overlaps(old)))
                        {
                            continue;
                        }
                        choices.push((m, proof, active));
                        if choices.len() > MAX_RECEIPTS * 8 {
                            return vec![];
                        }
                    }
                }
            }
        }
    }
    if work == 0 {
        return vec![];
    }
    let mut kept = Vec::new();
    choices.sort_unstable_by(|(m, p, _), (n, q, _)| q.score.cmp(&p.score).then(m.cmp(n)));
    for &(m, _, active) in &choices {
        if choices
            .iter()
            .any(|(n, _, _)| m.overlaps(*n) && !m.same_opening(*n))
            || kept.iter().any(|(n, _)| m.overlaps(*n))
        {
            continue;
        }
        kept.push((m, active));
    }
    if kept.len() > MAX_RECEIPTS {
        return vec![];
    }
    kept.sort_unstable();
    kept.into_iter()
        .filter_map(|(m, active)| {
            let patch = p.capture(m.bounds()?)?;
            let crop = Samples::from_patch(&patch, m.bounds()?)?;
            let (_, checked) = verify(crop, m, &mut work)?;
            (active == checked).then_some(RasterFramedDoorReceipt {
                vertical: m.vertical,
                rough_jambs: m.rough.map(|x| x as u32),
                active_jambs: active.map(|x| x as u32),
                cross: m.cross.map(|x| x as u32),
                leaf: m.leaf.map(|x| x as u32),
                hinge_at_high: m.hinge_at_high,
                opens_high: m.opens_high,
                patch,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 180;

    // Synthetic room tint covers the entire leaf. Only the frame and its
    // shoulders contribute neutral ink, so a neutral leaf trace cannot seed it.
    fn drawing(side_panel: bool) -> Vec<u8> {
        let mut luma = vec![245; N * N];
        let mut put = |x: usize, y: usize, v| luma[N * y + x] = v;
        let stop = if side_panel { 141 } else { 113 };
        for x in 9..=156 {
            for y in 33..=45 {
                if x < 36 || x >= stop || x == 40 || x == 108 || y == 33 || y == 45 {
                    put(x, y, 65);
                }
            }
        }
        for y in 46..=113 {
            put(40, y, 186);
        }
        for k in 0..=900 {
            let (s, c) = (k as f64 * 0.1).to_radians().sin_cos();
            put(
                40 + (68. * s).round() as usize,
                45 + (68. * c).round() as usize,
                115,
            );
        }
        luma
    }

    fn inspect(
        luma: &[u8],
        mask: Option<&[bool]>,
        vertical: bool,
        flipped: bool,
    ) -> Vec<RasterFramedDoorReceipt> {
        let ink: Vec<_> = luma.iter().map(|&v| v < 100).collect();
        let pixels = Pixels {
            width: N,
            height: N,
            luma,
            ink: &ink,
            mask,
            scale: [1.; 2],
        };
        let face = Face {
            vertical,
            coordinate: if flipped { 134.5 } else { 45.5 },
            start: 12.,
            end: 168.,
            ink_half_width: 0.5,
        };
        collect(&pixels, &[face], &[])
    }

    #[test]
    fn active_leaf_and_whole_frame_remain_distinct_in_either_orientation() {
        for panel in [false, true] {
            let original = drawing(panel);
            for vertical in [false, true] {
                for flipped in [false, true] {
                    let mut source = vec![0; N * N];
                    for (i, &v) in original.iter().enumerate() {
                        let k = if flipped { N * N - i - 1 } else { i };
                        source[if vertical { k % N * N + k / N } else { k }] = v;
                    }
                    let records = inspect(&source, None, vertical, flipped);
                    assert_eq!(
                        records.len(),
                        1,
                        "panel={panel} vertical={vertical} flipped={flipped}"
                    );
                    let r = &records[0];
                    let stop = if panel { 141 } else { 113 };
                    assert_eq!(
                        r.rough_jambs,
                        if flipped {
                            [180 - stop, 144]
                        } else {
                            [36, stop]
                        }
                    );
                    assert_eq!(r.active_jambs, if flipped { [72, 139] } else { [41, 108] });
                    assert_eq!(r.hinge_at_high, flipped);
                    assert_eq!(r.opens_high, !flipped);
                }
            }
        }
    }

    #[test]
    fn reject_furniture_outlines_missing_stops_opaque_material_and_incomplete_source() {
        let original = drawing(false);
        for (x0, x1, y0, y1, tone) in [
            (48, 112, 55, 116, 245), // no swing
            (38, 44, 56, 106, 245),  // no leaf
            (113, 160, 32, 46, 245), // no stock behind latch
            (8, 36, 32, 46, 245),    // no stock behind hinge
            (36, 113, 32, 35, 245),  // no opposite rail
            (107, 111, 34, 45, 245), // no latch
            (53, 92, 34, 45, 50),    // solid across passage
            (70, 71, 34, 45, 50),    // one-pixel crossbar
        ] {
            let mut source = original.clone();
            for y in y0..y1 {
                source[y * N + x0..y * N + x1].fill(tone);
            }
            assert!(
                inspect(&source, None, false, false).is_empty(),
                "region {x0},{y0} accepted"
            );
        }
        let mut mask = vec![true; N * N];
        mask[N * 91 + 81] = false;
        assert!(inspect(&original, Some(&mask), false, false).is_empty());
    }
}
