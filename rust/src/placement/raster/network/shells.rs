//! A global rectangular grid cannot describe a recessed wing or several
//! independent buildings. Follow the paired faces from each end instead.
//! A break is an adjacency for this check only. No span ever occupies it.
use super::{FRAME_RAILS, PageScan, Point, Span, limit, seat};
use crate::{
    input::raster::matching_rail_gap,
    model::Shape,
    placement::exterior_piers::{corners, overlaps},
};

/// Pair indices are in measurement order, whereas walls are quality sorted.
/// Keep the independent window receipts local to their own two jambs.
pub(super) fn verified_breaks(page: &PageScan) -> Option<Vec<[usize; 2]>> {
    let info = page.pdf_input.as_ref()?;
    let [Some(a), Some(b)] = FRAME_RAILS.map(|id| {
        let p = page.primitives.iter().find(|p| p.id == id)?;
        if let Shape::Line { start, end } = p.shape {
            Some((start, end))
        } else {
            None
        }
    }) else {
        return None;
    };
    let (i, j) = matching_rail_gap(&info.bands, [a, b])?;
    let owner = |k: usize| {
        let band = info.bands.get(k)?;
        let mut hits = page.walls.iter().enumerate().filter(|(_, w)| {
            band.face_source_ids
                .iter()
                .all(|id| w.source_ids.contains(id))
        });
        let first = hits.next()?.0;
        hits.next().is_none().then_some(first)
    };
    std::iter::once([i, j])
        .chain(info.raster_survey_windows.iter().map(|r| r.band_indices))
        .map(|[i, j]| Some([owner(i)?, owner(j)?]))
        .collect()
}

#[derive(Clone, Copy)]
enum End {
    Turn,
    Gap,
}

fn contact(p: Point, q: Point, u: Point, v: Point, t: f64, px: f64) -> Option<End> {
    let d = q - p;
    if u.dot(v).abs() < 0.005 && d.norm() < limit(t, px) * 1.42 {
        return Some(End::Turn);
    }
    (u.dot(v) < 0.
        && u.cross(v).abs() < 0.005
        && d.cross(u).abs().max(d.cross(v).abs()) < 0.1 * t
        && (2.0..=18.).contains(&(d.dot(u) / t))
        && (2.0..=18.).contains(&(-d.dot(v) / t)))
    .then_some(End::Gap)
}

/// Require disjoint simple circuits of right-angle returns. Every endpoint
/// gets exactly one neighbor. A competing parallel skin, T, branch, crossing
/// or intervening pier is a reason to leave the survey alone.
pub(super) fn fit(
    runs: &[Span],
    page: Point,
    px: f64,
    frames: &[[usize; 2]],
) -> Option<(Vec<Span>, Vec<bool>)> {
    let n = runs.len();
    if !(6..=64).contains(&n) || frames.is_empty() || px <= 0. || !px.is_finite() {
        return None;
    }
    let mut placed = runs.to_vec();
    let mut adjacent = vec![Vec::new(); n];
    let mut gaps = Vec::new();
    let axis = |r: Span| (r.b - r.a).unit();
    let major = axis(runs[0]);
    // Two detached wings can line up on the page. A face that already
    // terminates against a perpendicular return is not a free jamb across
    // the space between buildings. Keep competing turns ambiguous.
    let seated: Vec<_> = runs
        .iter()
        .enumerate()
        .map(|(i, &r)| {
            [r.a, r.b].map(|p| {
                runs.iter().enumerate().any(|(j, &other)| {
                    i != j
                        && axis(r).dot(axis(other)).abs() < 0.005
                        && p.distance(other.a).min(p.distance(other.b))
                            < limit(r.t.min(other.t), px) * 1.42
                })
            })
        })
        .collect();
    for (i, &r) in runs.iter().enumerate() {
        let a = axis(r);
        if r.a.distance(r.b) < 2.5 * r.t || a.dot(major).abs().min(a.cross(major).abs()) > 0.005 {
            return None;
        }
        for (p, start, u) in [(r.a, true, a * -1.), (r.b, false, a)] {
            let mut hit = None;
            for (j, &other) in runs.iter().enumerate() {
                if i == j {
                    continue;
                }
                let b = axis(other);
                let t = r.t.min(other.t);
                for (side, (q, v)) in [(other.a, b * -1.), (other.b, b)].into_iter().enumerate() {
                    if let Some(kind) = contact(p, q, u, v, t, px)
                        && (!matches!(kind, End::Gap)
                            || !(seated[i][usize::from(!start)] || seated[j][side]))
                        && hit.replace((j, q, kind)).is_some()
                    {
                        return None;
                    }
                }
            }
            let (j, q, kind) = hit?;
            adjacent[i].push(j);
            match kind {
                End::Turn => {
                    let stem = a.cross(major).abs() > 0.5;
                    seat(&mut placed[i], runs[j], start, stem, true, px)?;
                }
                End::Gap if i < j => {
                    // The missing interval must be empty, including its
                    // shoulders. A wall across either face vetoes recovery.
                    let blank = corners(p, q, r.t.max(runs[j].t));
                    if runs.iter().enumerate().any(|(k, s)| {
                        k != i && k != j && overlaps(blank, corners(s.a, s.b, s.t), 1e-7)
                    }) {
                        return None;
                    }
                    gaps.push([i, j]);
                }
                End::Gap => {}
            }
        }
        if adjacent[i][0] == adjacent[i][1] {
            return None;
        }
    }
    for (i, &r) in runs.iter().enumerate() {
        for (j, &s) in runs.iter().enumerate().skip(i + 1) {
            if adjacent[i].contains(&j) {
                continue;
            }
            if overlaps(
                corners(r.a, r.b, 2. * r.t),
                corners(s.a, s.b, 2. * s.t),
                1e-7,
            ) {
                return None;
            }
        }
    }
    let mut visited = vec![false; n];
    let mut accepted = vec![false; n];
    for seed in 0..n {
        if visited[seed] {
            continue;
        }
        let mut group = Vec::new();
        let mut next = vec![seed];
        while let Some(i) = next.pop() {
            if !visited[i] {
                visited[i] = true;
                group.push(i);
                next.extend(adjacent[i].iter().copied());
            }
        }
        let mut breaks = 0;
        let mut framed = false;
        for &[i, j] in &gaps {
            if group.contains(&i) {
                breaks += 1;
                framed |= frames.contains(&[i, j]) || frames.contains(&[j, i]);
            }
        }
        // A closed inner rectangle could be a table or a cabinet. Its
        // outline cannot borrow aperture evidence from the outer circuit.
        if !framed || breaks < 2 || group.len() < breaks + 4 {
            continue;
        }
        let width = group.iter().map(|&i| runs[i].t).fold(0., f64::max);
        let mut length = 0.;
        for &i in &group {
            let s = runs[i];
            if s.t < 0.9 * width {
                return None;
            }
            length += s.a.distance(s.b);
        }
        let mut perimeter = 0.;
        for u in [major, Point::new(-major.y, major.x)] {
            let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
            for &i in &group {
                let [lo, hi] = runs[i].limits(u);
                min = min.min(lo);
                max = max.max(hi);
            }
            if max - min < 14. * width
                || max - min < 0.22 * (u.x.abs() * page.x + u.y.abs() * page.y)
            {
                return None;
            }
            perimeter += 2. * (max - min);
        }
        if length < 0.65 * perimeter {
            return None;
        }
        for i in group {
            accepted[i] = true;
        }
    }
    accepted.contains(&true).then_some((placed, accepted))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wing(x: f64, angle: f64) -> Vec<Span> {
        let point = |a, b| {
            Point::new(
                x + a * angle.cos() - b * angle.sin(),
                30. + b * angle.cos() + a * angle.sin(),
            )
        };
        [
            (0., 0., 72., 0.),
            (152., 0., 382., 0.),
            (382., 0., 382., 170.),
            (382., 170., 302., 170.),
            (236., 170., 148., 170.),
            (148., 170., 148., 320.),
            (148., 320., 0., 320.),
            (0., 320., 0., 0.),
        ]
        .map(|(a, b, c, d)| Span {
            a: point(a, b),
            b: point(c, d),
            t: 10.,
        })
        .to_vec()
    }
    #[test]
    fn recessed_shell_preserves_both_unmeasured_intervals() {
        for angle in [0., -0.04, 0.075] {
            let mut runs = wing(50., angle);
            let r = &mut runs[1];
            std::mem::swap(&mut r.a, &mut r.b);
            let (placed, sel) = fit(&runs, Point::new(510., 420.), 0.2, &[[0, 1]]).unwrap();
            assert!(sel.into_iter().all(|x| x));
            assert_eq!(placed[0].b, runs[0].b);
            assert_eq!(placed[1].b, runs[1].b);
            assert_eq!(placed[3].b, runs[3].b);
            assert_eq!(placed[4].a, runs[4].a);
            for (i, r) in runs.iter().enumerate() {
                let u = (r.b - r.a).unit();
                assert!((placed[i].a - r.a).dot(u) >= -1e-7 && (placed[i].b - r.b).dot(u) <= 1e-7);
            }
        }
    }
    #[test]
    fn detached_wing_needs_its_own_frame() {
        let mut runs = wing(35., 0.);
        runs.extend(wing(500., 0.));
        let size = Point::new(920., 400.);
        let (_, sel) = fit(&runs, size, 0.2, &[[0, 1]]).unwrap();
        assert!(sel[..8].iter().all(|x| *x) && sel[8..].iter().all(|x| !*x));
        let (_, both) = fit(&runs, size, 0.2, &[[0, 1], [12, 11]]).unwrap();
        assert!(both.into_iter().all(|x| x));
    }
    #[test]
    fn no_unframed_loop_furniture_crossing_or_missing_corner() {
        let mut runs = wing(35., 0.);
        let size = Point::new(450., 400.);
        let ok = |s: &[Span]| fit(s, size, 0.2, &[[0, 1]]).is_some();
        assert!(!ok(&runs[1..]));
        assert!(fit(&runs, size, 0.2, &[[1, 2]]).is_none());
        let u = |a, b, c, d| Span {
            a: Point::new(a, b),
            b: Point::new(c, d),
            t: 8.,
        };
        runs.extend([
            u(70., 60., 145., 60.),
            u(145., 60., 145., 145.),
            u(145., 145., 70., 145.),
            u(70., 145., 70., 60.),
        ]);
        let (_, sel) = fit(&runs, size, 0.2, &[[0, 1]]).unwrap();
        assert!(sel[8..].iter().all(|x| !*x));
        runs[8].a.y = 10.;
        runs[8].b.y = 10.;
        runs[9].a.y = 10.;
        runs[11].b.y = 10.;
        assert!(!ok(&runs));
        runs.truncate(8);
        runs.push(runs[4]);
        assert!(!ok(&runs));
        runs.pop();
        runs[2].b.y -= 3.;
        assert!(!ok(&runs));
    }
}
