//! A verified pocket face can certify the short distal seat at a real T joint.
use super::*;
use crate::input::pocket_stock;

pub(super) fn has_inputs(page: &PageScan) -> bool {
    page.pocket_stock.iter().any(|r| {
        r.authored_faces
            .as_ref()
            .is_some_and(|f| f.continuation.is_some())
    })
}

pub(super) fn is_seat(w: &Wall) -> bool {
    w.id.strip_prefix(PREFIX).is_some_and(|id| {
        id.split_once(':')
            .is_some_and(|(_, d)| d.starts_with("pocket:"))
    })
}

fn cap_and_tail(
    frame: Frame,
    seed_length: f64,
    cap: Paint<'_>,
    tail: Paint<'_>,
) -> Option<[f64; 2]> {
    let near = frame.extent(cap.footprint)?;
    let far = frame.extent(tail.footprint)?;
    if !frame.core(near) || !frame.core(far) || tail.layer != cap.layer || tail.id == cap.id {
        return None;
    }
    let [a, b] = near[0];
    if !(0.85 * frame.width..=1.12 * frame.width).contains(&(b - a))
        || far[0][1] - far[0][0] < 2.0 * frame.width
    {
        return None;
    }
    ((frame.eq(a, seed_length) && frame.eq(b, far[0][0]))
        || (frame.eq(b, 0.) && frame.eq(a, far[0][1])))
    .then_some([a, b])
}

fn source_center_tolerance(frame: Frame, cap: Paint<'_>) -> f64 {
    // PDF real operands are binary32 before the input transform promotes them.
    // Limit a world-coordinate tick to a tiny fraction of the authored core.
    let ulp = |v: f64| {
        let v = v.abs() as f32;
        f64::from(v.next_up() - v)
    };
    let native = cap
        .footprint
        .iter()
        .map(|p| frame.axis.x.abs() * ulp(p.x) + frame.axis.y.abs() * ulp(p.y))
        .fold(0., f64::max);
    frame.eps.max(native.min(frame.width * 3e-5))
}

pub(super) fn derive(page: &PageScan, main: &[Candidate]) -> Option<Vec<Candidate>> {
    if !has_inputs(page) {
        return Some(vec![]);
    }
    let bodies = pocket_stock::verified(page)?;
    let allowed: HashSet<_> = page
        .placement_paint_ids
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let native = page
        .primitives
        .iter()
        .filter(|p| allowed.contains(p.id.as_str()))
        .filter_map(Paint::native)
        .collect::<Vec<_>>();
    let by_id: HashMap<_, _> = native.iter().map(|&p| (p.id, p)).collect();
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, d)| d.status == WallStatus::Ready && !is_seat(w))
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let mut guarded = guard(page, &ready);
    guarded.extend(main.iter().flat_map(|c| c.bridge_material.iter().copied()));
    guarded.extend(crate::openings::pocket_sliding::protected_cuts(page).ok()?);
    let mut work = MAX_WORK;
    let mut found = Vec::new();
    for (receipt, footprint) in page.pocket_stock.iter().zip(bodies) {
        let Some(proof) = receipt
            .authored_faces
            .as_ref()
            .and_then(|f| f.continuation.as_ref())
        else {
            continue;
        };
        let [cap_id, tail_id, ..] = proof.stock_source_ids.as_slice() else {
            continue;
        };
        let [Some(&cap), Some(&tail)] = [by_id.get(cap_id.as_str()), by_id.get(tail_id.as_str())]
        else {
            continue;
        };
        let original = page
            .primitives
            .iter()
            .find(|p| p.id == receipt.paint_source_id)?;
        if original.layer.as_deref() != Some(cap.layer) {
            continue;
        }
        let seed = unique(ready.iter().filter(|(w, d)| {
            d.reason == WallReason::SourceBoundedPocketStock
                && d.wall_id == w.id
                && w.curve.is_none()
                && w.source_ids.contains(&receipt.paint_source_id)
                && d.support_source_ids.contains(cap_id)
                && d.support_source_ids.contains(tail_id)
                && receipt
                    .face_source_ids
                    .iter()
                    .all(|id| w.source_ids.contains(id))
        }));
        let Some((w, _)) = seed else {
            continue;
        };
        let Some(frame) = Frame::wall(w) else {
            continue;
        };
        let seed_length = w.start.distance(w.end);
        if !frame
            .extent(footprint)
            .is_some_and(|s| frame.core(s) && frame.pair(s[0], [0., seed_length]))
        {
            continue;
        }
        let Some(gap) = cap_and_tail(frame, seed_length, cap, tail) else {
            continue;
        };
        charge(&mut work, native.len().saturating_add(ready.len()))?;
        let margin = 3.0 * frame.width;
        let local = native
            .iter()
            .filter(|p| p.layer == cap.layer)
            .filter_map(|&paint| {
                let position = frame.extent(paint.footprint)?;
                let [[a, b], [l, h]] = position;
                (a <= gap[1] + margin && b >= gap[0] - margin && l <= margin && h >= -margin)
                    .then_some(Local { paint, position })
            })
            .collect::<Vec<_>>();
        let others = ready
            .iter()
            .filter(|(p, _)| p.id != w.id && !is_stock(p))
            .map(|(p, _)| p.as_ref());
        let center_eps = source_center_tolerance(frame, cap);
        let lateral = branches(frame, gap, &local, others, center_eps, &mut work)?;
        if lateral.len() != 1 {
            continue;
        }
        let mut sources = vec![receipt.paint_source_id.as_str(), tail.id];
        sources.extend(receipt.face_source_ids.iter().map(String::as_str));
        sources.extend(receipt.authored_source_ids());
        if let Some(mut c) = propose(
            page.page_number,
            frame,
            gap,
            vec![cap],
            lateral,
            &[w],
            &guarded,
            &sources,
            &mut work,
        ) {
            c.joints[0].eps = center_eps;
            found.push(c);
        }
    }

    charge(&mut work, found.len().saturating_pow(2))?;
    let conflicts = found
        .iter()
        .map(|a| {
            found.iter().any(|b| {
                !std::ptr::eq(a, b)
                    && std::iter::once(&a.material)
                        .chain(&a.bridge_material)
                        .any(|&a| {
                            std::iter::once(&b.material)
                                .chain(&b.bridge_material)
                                .any(|&b| overlaps(a, b, 1e-7))
                        })
            })
        })
        .collect::<Vec<_>>();
    let mut kept = found
        .into_iter()
        .zip(conflicts)
        .filter_map(|(c, bad)| (!bad).then_some(c))
        .collect::<Vec<_>>();
    kept.sort_unstable_by(|a, b| a.wall.source_ids.cmp(&b.wall.source_ids));
    for (i, c) in kept.iter_mut().enumerate() {
        c.wall.id = format!("{PREFIX}{}:pocket:{}", page.page_number, i + 1);
        c.joints[0].joint.wall_ids[1] = c.wall.id.clone();
    }
    Some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(frame: Frame, [a, b]: [f64; 2], id: &str) -> Paint<'_> {
        Paint {
            id,
            layer: "Internal bearing wall",
            footprint: frame.footprint([a, b]),
        }
    }

    #[test]
    fn a_large_source_ordinate_never_widens_the_stock_or_its_end_planes() {
        let at_origin = Frame {
            origin: Point::new(0., 0.),
            axis: Point::new(0., 1.),
            width: 4.,
            eps: 8e-5,
        };
        let translated = Frame {
            origin: Point::new(1700., 1500.),
            ..at_origin
        };
        let ordinary = fixture(at_origin, [20., 24.], "cap");
        let farther = fixture(translated, [20., 24.], "cap");
        assert_eq!(source_center_tolerance(at_origin, ordinary), at_origin.eps);
        let allowance = source_center_tolerance(translated, farther);
        assert!(allowance > translated.eps && allowance <= translated.width * 3e-5);
        let near_tail = fixture(
            translated,
            [24. + (translated.eps + allowance) * 0.5, 36.],
            "tail",
        );
        assert!(cap_and_tail(translated, 20., farther, near_tail).is_none());
    }

    #[test]
    fn the_first_square_needs_a_same_width_contiguous_distal_tail() {
        let frame = Frame {
            origin: Point::new(5., 11.),
            axis: Point::new(0., 1.),
            width: 4.,
            eps: 1e-5,
        };
        let cap = fixture(frame, [20., 24.], "square");
        assert_eq!(
            cap_and_tail(frame, 20., cap, fixture(frame, [24., 36.], "tail")),
            Some([20., 24.])
        );
        assert_eq!(
            cap_and_tail(frame, 20., cap, fixture(frame, [24.1, 36.], "gap")),
            None
        );
        assert_eq!(
            cap_and_tail(frame, 20., cap, fixture(frame, [20.1, 35.], "overlap")),
            None
        );
        let mut rival = fixture(frame, [24., 36.], "rival");
        rival.layer = "Internal bearing second wall";
        assert_eq!(cap_and_tail(frame, 20., cap, rival), None);
        let mirrored_cap = fixture(frame, [-4., 0.], "square");
        assert_eq!(
            cap_and_tail(
                frame,
                20.,
                mirrored_cap,
                fixture(frame, [-14., -4.], "tail")
            ),
            Some([-4., 0.])
        );
    }
}
