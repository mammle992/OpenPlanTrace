//! Bind an intact measured frame to existing material. A frame is a gap:
//! neither its centreline nor the leaf is a physical wall.
use super::{Frame, PageScan, Point, Wall};
use crate::placement::{WallReason, WallStatus, connections::v78};
use std::borrow::Cow;

enum Seat<'a> {
    None,
    Unique(&'a str),
    Ambiguous,
}

/// An endpoint may support two different openings on *opposite* ends of
/// the same pier. Resolve each end independently, without reserving a wall
/// globally or choosing the closest of several competing bodies.
fn terminal<'a>(
    walls: impl Iterator<Item = &'a Wall>,
    point: Point,
    outward: Point,
    depth: f64,
) -> Seat<'a> {
    // Quantization of PDF coordinates and measured pen centres. Bound this
    // by section depth so a large page origin cannot authorize a longer gap.
    let eps =
        (4.0 * f64::from(f32::EPSILON) * point.norm().max(depth)).clamp(depth * 1e-5, depth * 1e-4);
    let mut seat = Seat::None;
    for w in walls {
        if w.curve.is_some() || (w.thickness - depth).abs() > depth * 0.005 {
            continue;
        }
        let (tip, far) = if (w.end - w.start).dot(outward) > 0. {
            (w.start, w.end)
        } else {
            (w.end, w.start)
        };
        let axis = far - tip;
        if tip.distance(point) > eps
            || axis.dot(outward) <= eps
            || axis.cross(outward).abs() > eps
            || axis.unit().cross(outward).abs() > 1e-4
        {
            continue;
        }
        if !matches!(seat, Seat::None) {
            return Seat::Ambiguous;
        }
        seat = Seat::Unique(&w.id);
    }
    seat
}

pub(super) fn pair(page: &PageScan, ready: &[Cow<'_, Wall>], frame: &Frame) -> Vec<String> {
    let Some(ds) = page.placement_decisions.as_deref() else {
        return vec![];
    };
    if ready.len() < 2
        || !frame.t.is_finite()
        || frame.t <= 0.
        || ds
            .iter()
            .any(|d| d.status == WallStatus::Ready && d.reason != WallReason::RepeatedLayerSection)
    {
        return vec![];
    }
    // The caller already checked the full frame rectangle against every
    // effective solid and conflicting opening, including oblique obstacles.
    let at = |point: Point, other: Point| {
        let outward = (point - other).unit();
        match terminal(ready.iter().map(AsRef::as_ref), point, outward, frame.t) {
            Seat::Unique(id) => Some(id.to_owned()),
            Seat::Ambiguous => None,
            Seat::None => v78::corner_host(page, point, outward, frame.t),
        }
    };
    match (at(frame.a, frame.b), at(frame.b, frame.a)) {
        (Some(a), Some(b)) if a != b => vec![a, b],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyEvidence;
    fn pier(id: &str, a: Point, b: Point) -> Wall {
        Wall {
            id: id.into(),
            page: 1,
            start: a,
            end: b,
            thickness: 5.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec![],
            requires_review: true,
        }
    }
    #[test]
    fn pier_can_bear_two_frames_in_either_drawing_direction() {
        let a = Point::new(220., 315.);
        let d = Point::new(-0.8, 0.6);
        let b = a + d * 2.;
        for w in [pier("p", a, b), pier("p", b, a)] {
            assert!(matches!(
                terminal([&w].into_iter(), a + d * 0.00002, d, 5.),
                Seat::Unique("p")
            ));
            assert!(matches!(
                terminal([&w].into_iter(), b, d * -1., 5.),
                Seat::Unique("p")
            ));
        }
    }
    #[test]
    fn no_nearest_wall_choice_across_gaps_offsets_or_duplicates() {
        let a = Point::new(45., 10.);
        let d = Point::new(1., 0.);
        let w = pier("one", a, a + d * 8.);
        let x = pier("two", a, a + d * 3.);
        assert!(matches!(
            terminal([&w, &x].into_iter(), a, d, 5.),
            Seat::Ambiguous
        ));
        for (tip, axis, t) in [
            (a, d, 6.),
            (a - d * 0.01, d, 5.),
            (a, d * -1., 5.),
            (a, Point::new(0., 1.), 5.),
            (Point::new(45., 10.03), d, 5.),
        ] {
            assert!(matches!(
                terminal([&w].into_iter(), tip, axis, t),
                Seat::None
            ));
        }
    }
}
