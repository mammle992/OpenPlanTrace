//! A frame may end at a short pier, too short to seed a wall by aspect
//! ratio. Only complete an already witnessed wall profile. Use the actual
//! jamb, never the nominal frame (often slightly offset by the PDF writer).
use super::{
    PageScan, Point, Row, Shape, Wall, corners,
    framed_profiles::{Frame, frame},
    junctions, overlaps,
};
use crate::{
    model::{inside, segment_iter},
    placement::masked_junction_stock::crosses,
};
use std::collections::HashMap;

const EPS: f64 = 1e-8;

fn xy(p: Point, vertical: bool) -> Point {
    if vertical { Point::new(p.y, p.x) } else { p }
}

// Work in the longitudinal direction from the jamb into the contour.
// Both faces must start at the same station and run away from the frame.
fn pier(shape: &Shape, f: Frame, left: bool, anchor: &Wall, rows: &[Row]) -> Option<Wall> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: true,
    } = shape
    else {
        return None;
    };
    let sign = if left { -1. } else { 1. };
    let x = if left { f.lo } else { f.hi };
    let at = |p| xy(p, f.vertical);
    let n = points.len();
    let pt = |i: usize| at(points[i % n]);
    let mut caps = (0..n).filter_map(|i| {
        let (a, b) = (pt(i), pt(i + 1));
        let t = (a.y - b.y).abs();
        let axis = (a.y + b.y) * 0.5;
        if a.x != b.x || (a.x - x).abs() >= 0.06 * t {
            return None;
        }
        // PDF exporters often split a face at a construction station.
        let reach = |step: usize, from: usize, y: f64| {
            (1..n)
                .map(|k| pt(from + step * k))
                .take_while(|p| p.y == y)
                .last()
                .map_or(0., |p| (p.x - a.x) * sign)
        };
        let l = reach(n - 1, i, a.y);
        let r = reach(1, i + 1, b.y);
        ((1.8..=3.8).contains(&(t / f.depth))
            && (axis - f.axis).abs() < 0.04 * t
            && l.min(r) > 0.15 * t)
            .then_some((a.x, axis, t, l.min(r), l.max(r)))
    });
    let (j, axis, t, inner, outer) = caps.next()?;
    if caps.next().is_some() || inner >= 2.2 * t || outer > 6. * t {
        return None;
    }
    let station = |x: f64| (x - j) * sign;
    let mut continuation = false;
    let mut branches = vec![];
    for (w, _) in rows {
        if w.source_ids != anchor.source_ids {
            continue;
        }
        let (a, b) = (at(w.start), at(w.end));
        if a.y == b.y && (a.y - axis).abs() < EPS && w.thickness == t {
            let gap = station(a.x).min(station(b.x)) - inner;
            // A short recess between collinear sections must have the
            // gauge of a returning partition. Junction replay checks
            // visibility of that recess separately before filling it.
            continuation |= (0.21..=0.44).contains(&(gap / t));
        }
        if a.x == b.x
            && ((a.y - axis).abs().min((b.y - axis).abs()) - 0.5 * t).abs() < EPS
            && (a.y - axis) * (b.y - axis) > 0.
        {
            let start = station(a.x) - w.thickness * 0.5;
            let stop = start + w.thickness;
            if start >= inner - EPS && stop <= outer + EPS {
                branches.push((start, stop, w.thickness / t));
            }
        }
    }
    let length = if continuation && inner > t {
        inner
    } else if branches.iter().any(|&(l, r, width)| {
        (l - inner).abs() < EPS && (r - outer).abs() < EPS && (0.97..=1.03).contains(&width)
    }) && inner >= 0.5 * t
    {
        // Leave the corner cell for the existing two-arm receipt.
        inner
    } else if branches.len() >= 2
        && outer > t
        && branches.iter().all(|&(_, _, w)| (0.21..=0.44).contains(&w))
        && segment_iter(shape).any(|(a, b)| {
            let (a, b) = (at(a), at(b));
            a.x == b.x
                && (station(a.x) - outer).abs() < EPS
                && (a.y.min(b.y) - (axis - 0.5 * t)).abs() < EPS
                && (a.y.max(b.y) - (axis + 0.5 * t)).abs() < EPS
        })
    {
        // Opposing terminal edges and two independently placed stems.
        // Keep the full through section, including both stem contacts.
        outer
    } else {
        return None;
    };
    let k = j + length * sign;
    let start = at(Point::new(j.min(k), axis));
    let end = at(Point::new(j.max(k), axis));
    section(shape, points, start, end, t, anchor, rows)
}

fn section(
    shape: &Shape,
    points: &[Point],
    start: Point,
    end: Point,
    t: f64,
    anchor: &Wall,
    rows: &[Row],
) -> Option<Wall> {
    let rect = corners(start, end, t);
    // The parent proof already requires a single simple contour. Reject
    // any notch entering the open rectangle, however short its edge.
    if !inside((start + end) * 0.5, points)
        || segment_iter(shape).any(|(a, b)| crosses([a, b], rect, EPS))
        || rows
            .iter()
            .any(|(w, _)| overlaps(rect, corners(w.start, w.end, w.thickness), EPS))
    {
        return None;
    }
    Some(Wall {
        start,
        end,
        thickness: t,
        ..anchor.clone()
    })
}

// A local widening (e.g. a service return) can interrupt the decomposition
// of the outside wall even though its outer face is a single long PDF edge.
// Inscribe only the established core between exactly matching sections.
fn through(shape: &Shape, a: &Wall, b: &Wall, rows: &[Row]) -> Option<Wall> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: true,
    } = shape
    else {
        return None;
    };
    let t = a.thickness;
    let u = (a.end - a.start).unit();
    let join = b.start - a.end;
    if a.source_ids != b.source_ids
        || t != b.thickness
        || u.cross(join).abs() > EPS
        || u.dot((b.end - b.start).unit()) < 1. - EPS
        || u.dot(join) <= 1.05 * t
        || u.dot(join) > 4. * t
        || a.start.distance(a.end).min(b.start.distance(b.end)) < 3. * t
        || !segment_iter(shape).any(|(p, q)| {
            let offset = u.cross(p - a.end);
            let l = u.dot(p - a.end);
            let r = u.dot(q - a.end);
            (offset.abs() - 0.5 * t).abs() < EPS
                && u.cross(p - q).abs() < EPS
                && l.min(r) <= -t
                && l.max(r) >= join.norm() + t
        })
    {
        return None;
    }
    section(shape, points, a.end, b.start, t, a, rows)
}

pub(crate) fn proposed(page: &PageScan, rows: &[Row]) -> Vec<Row> {
    if rows.is_empty() || rows.len() >= 256 || page.primitives.len() > 4096 {
        return vec![];
    }
    let ink = &page.primitives;
    let ids: HashMap<_, _> = ink
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id.as_str(), i))
        .collect();
    let mut work = super::WORK;
    let mut frames = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Row> = vec![];
    for (w, proof) in rows {
        let id = &w.source_ids[0];
        let Some(&source) = ids.get(id.as_str()) else {
            return vec![];
        };
        for (b, _) in rows {
            if w.source_ids == b.source_ids {
                let Some(leftover) = work.checked_sub(rows.len() + 192) else {
                    return vec![];
                };
                work = leftover;
                if let Some(p) = through(&ink[source].shape, w, b, rows) {
                    out.push((p, proof.clone()));
                }
            }
        }
        // A contour may have qualified in more than one framed group.
        // Check each group once, including shared outside returns.
        if !seen.insert(proof) {
            continue;
        }
        for key in proof {
            let Some(&i) = ids.get(key.as_str()) else {
                return vec![];
            };
            let Some(f) = *frames.entry(i).or_insert_with(|| frame(i, ink, &mut work)) else {
                continue;
            };
            if !f.sources.iter().all(|&n| proof.contains(&ink[n].id)) {
                continue;
            }
            let mut tried = std::collections::HashSet::new();
            for (anchor, _) in rows {
                let id = &anchor.source_ids[0];
                if !proof.contains(id) || !tried.insert(id) {
                    continue;
                }
                let Some(&source) = ids.get(id.as_str()) else {
                    return vec![];
                };
                for left in [false, true] {
                    let Some(leftover) = work.checked_sub(2 * rows.len() + out.len() + 256) else {
                        return vec![];
                    };
                    work = leftover;
                    if let Some(p) = pier(&ink[source].shape, f, left, anchor, rows) {
                        if out.iter().any(|(q, _)| p == *q) {
                            continue;
                        }
                        if out.iter().any(|(q, _)| {
                            overlaps(
                                corners(p.start, p.end, p.thickness),
                                corners(q.start, q.end, q.thickness),
                                EPS,
                            )
                        }) {
                            return vec![];
                        }
                        out.push((p, proof.clone()));
                    }
                }
            }
        }
    }
    if work == 0 || out.len() + rows.len() > 256 {
        return vec![];
    }
    out
}

pub(super) fn select(page: &PageScan, rows: &[Row]) -> Vec<Row> {
    let Some(v) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    proposed(page, rows)
        .into_iter()
        .filter(|(w, _)| v.profile_sections.iter().any(|s| junctions::matches(s, w)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyEvidence;

    fn row(start: Point, end: Point, thickness: f64) -> Row {
        (
            Wall {
                id: String::new(),
                page: 1,
                start,
                end,
                thickness,
                curve: None,
                body: BodyEvidence::FilledBody,
                source_ids: vec!["contour".into()],
                requires_review: true,
            },
            vec![],
        )
    }

    fn fill(points: Vec<Point>) -> Shape {
        Shape::Polyline {
            points,
            closed: true,
            filled: true,
        }
    }

    #[test]
    fn return_stops_at_jamb_even_when_rail_is_offset() {
        for vertical in [false, true] {
            for scale in [0.125, 1., 4.5] {
                let p = |x, y| xy(Point::new(x, y) * scale, vertical);
                let frame = Frame {
                    sources: [0; 4],
                    vertical,
                    lo: 60.25 * scale,
                    hi: 95. * scale,
                    axis: 5. * scale,
                    depth: 4. * scale,
                };
                let profile = fill(vec![
                    p(0., 0.),
                    p(60., 0.),
                    p(60., 10.),
                    p(44., 10.),
                    p(44., 40.),
                    p(41., 40.),
                    p(41., 10.),
                    p(0., 10.),
                ]);
                let rows = [
                    row(p(0., 5.), p(41., 5.), 10. * scale),
                    row(p(42.5, 10.), p(42.5, 40.), 3. * scale),
                ];
                let added = pier(&profile, frame, true, &rows[0].0, &rows).unwrap();
                assert_eq!((added.start, added.end), (p(44., 5.), p(60., 5.)));
                assert!(pier(&profile, frame, false, &rows[0].0, &rows).is_none());
                assert!(pier(&profile, frame, true, &rows[1].0, &rows[1..]).is_none());
                let frame = Frame {
                    lo: 63. * scale,
                    ..frame
                };
                assert!(pier(&profile, frame, true, &rows[0].0, &rows).is_none());
            }
        }
    }

    #[test]
    fn a_straight_outside_edge_cannot_excuse_a_notch_or_different_profile() {
        let p = Point::new;
        let mut points = vec![
            p(0., 0.),
            p(110., 0.),
            p(110., 10.),
            p(65., 10.),
            p(65., 18.),
            p(40., 18.),
            p(40., 10.),
            p(0., 10.),
        ];
        let rows = [
            row(p(0., 5.), p(40., 5.), 10.),
            row(p(65., 5.), p(110., 5.), 10.),
        ];
        let (a, b) = (&rows[0].0, &rows[1].0);
        let added = through(&fill(points.clone()), a, b, &rows).unwrap();
        assert_eq!((added.start, added.end), (a.end, b.start));
        let mut other = b.clone();
        other.source_ids = vec!["other".into()];
        assert!(through(&fill(points.clone()), a, &other, &rows).is_none());
        points.splice(5..5, [p(54., 18.), p(54., 9.99), p(53., 9.99), p(53., 18.)]);
        assert!(through(&fill(points), a, b, &rows).is_none());
    }

    #[test]
    fn short_stock_between_two_openings_needs_both_stems() {
        let p = Point::new;
        let profile = fill(vec![
            p(0., 0.),
            p(35., 0.),
            p(35., 10.),
            p(30., 10.),
            p(30., 55.),
            p(27., 55.),
            p(27., 10.),
            p(7., 10.),
            p(7., 55.),
            p(4., 55.),
            p(4., 10.),
            p(0., 10.),
        ]);
        let rows = [
            row(p(5.5, 10.), p(5.5, 55.), 3.),
            row(p(28.5, 10.), p(28.5, 55.), 3.),
        ];
        let frame = Frame {
            sources: [0; 4],
            vertical: false,
            lo: 35.,
            hi: 70.,
            axis: 5.,
            depth: 4.,
        };
        let added = pier(&profile, frame, true, &rows[0].0, &rows).unwrap();
        assert_eq!((added.start, added.end), (p(0., 5.), p(35., 5.)));
        assert!(pier(&profile, frame, true, &rows[0].0, &rows[..1]).is_none());
    }
}
