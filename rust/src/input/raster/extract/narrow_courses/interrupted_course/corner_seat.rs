//! Optional measured shoulder on the head of an already verified course.
use super::super::{BandFootprint, Samples, THRESHOLD, protected};
use super::{Frame, Measure, native_pair, orient};
use crate::{
    input::raster::{RasterBand, RasterHingedDoorReceipt, RasterInterruptedCourseReceipt},
    model::Point,
};

/// Gaps require paired neutral ink. The first retained body row must still
/// give dark support for every seat cell, with at least one neutral witness.
fn ink_seats(
    gap: [i32; 2],
    shared: [i32; 2],
    sample: impl Fn(i32, i32) -> Option<(u8, bool)>,
) -> bool {
    let [lo, hi] = gap;
    let [left, right] = shared;
    let lanes = left..right;
    (lo..hi).all(|a| {
        lanes
            .clone()
            .all(|c| sample(a, c).is_some_and(|(v, neutral)| neutral && v < THRESHOLD))
    }) && lanes
        .clone()
        .all(|c| sample(hi, c).is_some_and(|(v, _)| v < THRESHOLD))
        && lanes
            .into_iter()
            .any(|c| sample(hi, c).is_some_and(|(_, neutral)| neutral))
}

pub(super) fn path(
    frame: Frame,
    stock: Measure,
    turn: &RasterBand,
    r: &RasterInterruptedCourseReceipt,
    scale: [f64; 2],
    doors: &[RasterHingedDoorReceipt],
) -> Option<[Point; 5]> {
    let seed = frame.seed;
    let prior = BandFootprint::read(turn, scale)?;
    let arm = orient(native_pair(prior.along)?, seed.outward);
    let cap = orient(native_pair(prior.cross)?, seed.forward);
    let gap = [cap[1], stock.along[0]];
    let shared = [stock.cross[0].max(arm[0]), stock.cross[1].min(arm[1])];
    let max_gap = (seed.pitch.floor() as i32).min(3);
    let max_overlap = ((stock.cross[1] - stock.cross[0]) / 4).max(2);
    if prior.vertical == seed.vertical
        || cap[1] != seed.terminal
        || !(1..=max_gap).contains(&(gap[1] - gap[0]))
        || !(2..=max_overlap).contains(&(shared[1] - shared[0]))
        || protected(seed.span(gap, shared), doors)
    {
        return None;
    }
    // The old Ready wall certifies the first two legs and its outgoing
    // face. The head patch covers the full free interval and new cap.
    let head = Samples::from_patch(r.core_patches.first()?, frame.boxes()[0])?;
    if !ink_seats(gap, shared, |a, c| seed.sample(head, a, c)) {
        return None;
    }
    let point = |a: f64, c: f64| seed.point(scale, a, c);
    let shared_axis = f64::from(shared[0] + shared[1]) * 0.5;
    let old_axis = f64::from(cap[0] + cap[1]) * 0.5;
    let body_axis = f64::from(stock.cross[0] + stock.cross[1]) * 0.5;
    let old_tip = if seed.outward { turn.end } else { turn.start };
    Some([
        old_tip,
        point(old_axis, shared_axis),
        point(f64::from(gap[0]), shared_axis),
        point(f64::from(gap[1]), shared_axis),
        point(f64::from(gap[1]), body_axis),
    ])
}

#[cfg(test)]
mod tests {
    use super::ink_seats;

    #[test]
    fn measured_two_pixel_shoulder_requires_neutral_ink_and_a_dense_cap() {
        let source = [
            [(40, true), (130, true)],
            [(40, true), (130, true)],
            [(68, true), (150, false)],
        ];
        let accepted = |cells: [[(u8, bool); 2]; 3]| {
            ink_seats([0, 2], [0, 2], |a, c| {
                cells.get(a as usize)?.get(c as usize).copied()
            })
        };
        assert!(accepted(source));
        for (a, c, pixel) in [
            (0, 0, (240, false)),
            (1, 1, (130, false)),
            (2, 1, (200, false)),
            (2, 0, (68, false)),
        ] {
            let mut changed = source;
            changed[a][c] = pixel;
            assert!(!accepted(changed));
        }
        assert!(!ink_seats([0, 2], [0, 2], |_, _| None));
    }
}
