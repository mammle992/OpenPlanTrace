//! Place only the individually visible ends of an insulated exterior course.
use super::{super::batt_body_with_phase, *};
use crate::{
    input::partition_batt_fragments::{Receipt, short_pier},
    model::Point,
};

const MAX_WORK: usize = 1_000_000;

fn terminal_cap<'a>(
    lines: &[Rail<'a>],
    frame: &Frame,
    station: f64,
    eps: f64,
    eligible: impl Fn(&str) -> bool,
) -> Option<[&'a str; 2]> {
    let half = frame.half;
    let segments = lines
        .iter()
        .filter_map(|line| {
            let [(a, u), (b, v)] = line.ends.map(|p| frame.local(p));
            let (lo, hi) = (u.min(v), u.max(v));
            let clipped = (lo.max(-half), hi.min(half));
            (line.stroked
                && eligible(line.id)
                && close(a, station, eps)
                && close(b, station, eps)
                && lo >= -1.9 * half
                && hi <= 1.9 * half
                && clipped.1 - clipped.0 > eps)
                .then_some((clipped.0, clipped.1, line.id))
        })
        .collect();
    // A jamb rail can continue into the narrow lining. Only its intersection
    // with the original painted footprint supports the core terminal.
    cap_pair(segments, -half, half, eps)
}

fn span(frame: &Frame, corners: &[Point; 4], eps: f64) -> Option<(f64, f64)> {
    let local = corners.map(|p| frame.local(p));
    let (lo, hi) = local
        .iter()
        .map(|&(x, _)| x)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
            (lo.min(x), hi.max(x))
        });
    if !corners.iter().all(|p| p.finite())
        || lo < -eps
        || hi > frame.length + eps
        || hi <= lo + eps
        || ![lo, hi].into_iter().all(|along| {
            [-frame.half, frame.half].into_iter().all(|across| {
                local
                    .iter()
                    .any(|&(x, y)| close(x, along, eps) && close(y, across, eps))
            })
        })
    {
        return None;
    }
    Some((lo, hi))
}

struct Proposal {
    body: Wall,
    support: Vec<String>,
    outline: [Point; 4],
}

fn propose(
    index: usize,
    receipt: &Receipt,
    page: u32,
    lines: &[Rail<'_>],
    short_piers: bool,
) -> Option<[Proposal; 2]> {
    let tile = &receipt.tile;
    let repeat = tile.repeat.norm();
    let body = batt_body_with_phase(tile, page, index, 2., 0.001).or_else(|| {
        let body = batt_body_with_phase(tile, page, index, 1.5, 0.0015)?;
        (short_piers && short_pier(body.start.distance(body.end), repeat, body.thickness))
            .then_some(body)
    })?;
    let frame = Frame::new(&body);
    let eps = roundoff(&body);
    let width = body.thickness;
    let [a, b] = &receipt.visible_fragments;
    if receipt.masks.is_empty() || !(0.75 * width..=1.3 * width).contains(&repeat) {
        return None;
    }
    let (a0, a1) = span(&frame, a, eps)?;
    let (b0, b1) = span(&frame, b, eps)?;
    let [first, last] = if a0 < b0 {
        [(a, a0, a1), (b, b0, b1)]
    } else {
        [(b, b0, b1), (a, a0, a1)]
    };
    let obscured = last.1 - first.2;
    let cell = repeat.max(width);
    let min_visible = if short_piers && short_pier(frame.length, repeat, width) {
        0.25 * cell
    } else {
        2. * repeat
    };
    if !close(first.1, 0., eps)
        || !close(last.2, frame.length, eps)
        || !(eps..=width).contains(&obscured)
        || [first, last]
            .iter()
            .any(|(_, lo, hi)| hi - lo < min_visible)
    {
        return None;
    }
    let independent = |id: &str| draw_path(id) != draw_path(&tile.id);
    // A later partition can hide the width of one authored rail. Retain
    // its geometry only as corroboration, and still require the opposing
    // source rail and both jamb caps to be independently visible strokes.
    let side = |offset| {
        lines
            .iter()
            .filter(|line| independent(line.id))
            .filter_map(|line| {
                let [(a, u), (b, v)] = line.ends.map(|p| frame.local(p));
                (close(a.min(b), 0., eps)
                    && close(a.max(b), frame.length, eps)
                    && close(u, offset, eps)
                    && close(v, offset, eps))
                .then_some((line.id, line.stroked))
            })
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
    };
    let (lo, first_visible) = side(-frame.half)?;
    let (hi, last_visible) = side(frame.half)?;
    if (!first_visible && !last_visible) || draw_path(lo) == draw_path(hi) {
        return None;
    }
    let start_cap = terminal_cap(lines, &frame, 0., eps, independent)?;
    let end_cap = terminal_cap(lines, &frame, frame.length, eps, independent)?;
    let mut support = [lo, hi]
        .into_iter()
        .chain(start_cap)
        .chain(end_cap)
        .map(str::to_owned)
        .chain(std::iter::once(tile.id.clone()))
        .chain(receipt.masks.iter().map(|mask| mask.source_id.clone()))
        .collect::<Vec<_>>();
    support.sort_unstable();
    support.dedup();
    let mut faces = vec![lo.to_owned(), hi.to_owned()];
    faces.sort_unstable();
    Some([first, last].map(|(outline, start, end)| {
        let mut fragment = body.clone();
        fragment.id = format!(
            "{PREFIX}{page}:split:{}:{}",
            index + 1,
            1 + usize::from(start > eps)
        );
        fragment.start = frame.origin + frame.axis * start;
        fragment.end = frame.origin + frame.axis * end;
        fragment.source_ids.clone_from(&faces);
        Proposal {
            body: fragment,
            support: support.clone(),
            outline: *outline,
        }
    }))
}

pub(super) fn append(page: &mut PageScan, short_piers: bool) -> Result<(), String> {
    let receipts = &page.partition_batt_fragments;
    if receipts.is_empty() {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing partition-split batt decisions")?;
    if page.walls.len() != decisions.len() {
        return Err("invalid partition-split batt decisions".into());
    }
    // A small, optional proof should not force a broad source search on a
    // text- or symbol-heavy PDF. Ordinary placement remains available.
    if receipts.len().saturating_mul(
        page.primitives
            .len()
            .saturating_add(page.walls.len().saturating_mul(2))
            .saturating_add(receipts.len().saturating_mul(4)),
    ) > MAX_WORK
    {
        return Ok(());
    }
    let mut ink: HashMap<&str, Vec<Rail<'_>>> = HashMap::new();
    for p in &page.primitives {
        let Some(layer) = structural_layer(p) else {
            continue;
        };
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        if p.id.contains(":clip:") {
            continue;
        }
        ink.entry(layer).or_default().push(Rail {
            id: &p.id,
            ends: [start, end],
            stroked: p.stroke_width.is_some_and(|w| w.is_finite() && w > 0.),
        });
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(decisions)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let occupied = occupied(page, &ready);
    let proposals: Vec<_> = receipts
        .iter()
        .enumerate()
        .filter_map(|(i, receipt)| {
            let lines = ink.get(receipt.tile.layer.as_deref()?)?;
            propose(i, receipt, page.page_number, lines, short_piers)
        })
        .filter(|pair| {
            // Keep the two ends of a single stock proof together. If one
            // overlaps an opening or another body, withhold the entire pair.
            !pair.iter().any(|p| {
                occupied
                    .iter()
                    .any(|guard| overlaps(p.outline, guard.outline, roundoff(&p.body)))
            })
        })
        .collect();
    let mut conflicting = vec![false; proposals.len()];
    for (i, a) in proposals.iter().enumerate() {
        for (j, b) in proposals.iter().enumerate().skip(i + 1) {
            if a.iter().any(|a| {
                b.iter().any(|b| {
                    overlaps(
                        a.outline,
                        b.outline,
                        roundoff(&a.body).max(roundoff(&b.body)),
                    )
                })
            }) {
                conflicting[i] = true;
                conflicting[j] = true;
            }
        }
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing partition-split batt decisions")?;
    for (pair, conflict) in proposals.into_iter().zip(conflicting) {
        if conflict {
            continue;
        }
        for Proposal { body, support, .. } in pair {
            let decision = WallDecision {
                wall_id: body.id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("p{}:{}", page.page_number, body.id),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![],
                support_source_ids: support,
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            };
            page.semantics.routing.push(wall_route(&body));
            page.walls.push(body);
            decisions.push(decision);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        input::partition_batt_fragments::PartitionMask, placement::insulation::MaterialTile,
    };

    #[test]
    fn placement_stops_at_both_partition_faces_and_keeps_the_original_jambs() {
        let p = Point::new;
        let outline = |a, b| [p(a, 0.), p(b, 0.), p(b, 8.), p(a, 8.)];
        let mut receipt = Receipt {
            tile: MaterialTile {
                id: "pdf:p1:path:1:subpath:1:material".into(),
                layer: Some("Exterior Walls".into()),
                outline: outline(0., 90.),
                origin: p(0., 0.),
                repeat: p(8., 0.),
                across: p(0., 8.),
                strokes: vec![],
            },
            visible_fragments: [outline(0., 26.), outline(33., 90.)],
            partition_layer: "Interior Walls".into(),
            masks: vec![PartitionMask {
                source_id: "pdf:p1:path:8:subpath:1".into(),
                outline: outline(26., 33.),
            }],
        };
        let rail = |id, ends, stroked| Rail { id, ends, stroked };
        let mut lines = [
            rail("face-a", [p(0., 0.), p(90., 0.)], false),
            rail("face-b", [p(0., 8.), p(90., 8.)], true),
            rail("cap-a-left", [p(0., -2.), p(0., 3.)], true),
            rail("cap-a-right", [p(0., 3.), p(0., 8.)], true),
            rail("cap-b-left", [p(90., 0.), p(90., 3.)], true),
            rail("cap-b-right", [p(90., 3.), p(90., 8.)], true),
        ];
        let stations = propose(0, &receipt, 1, &lines, false)
            .unwrap()
            .map(|p| [p.body.start.x, p.body.end.x]);
        assert_eq!(stations, [[0., 26.], [33., 90.]]);
        lines[3].ends[0].y += 0.01;
        assert!(propose(0, &receipt, 1, &lines, false).is_none());
        lines[3].ends[0].y -= 0.01;
        lines[1].stroked = false;
        assert!(propose(0, &receipt, 1, &lines, false).is_none());
        lines[1].stroked = true;
        receipt.visible_fragments[0] = outline(0., 15.9);
        assert!(propose(0, &receipt, 1, &lines, true).is_none());

        receipt.tile.outline = outline(0., 13.);
        receipt.visible_fragments = [outline(0., 2.5), outline(9.5, 13.)];
        lines[0].ends[1].x = 13.;
        lines[1].ends[1].x = 13.;
        for cap in &mut lines[4..] {
            cap.ends[0].x = 13.;
            cap.ends[1].x = 13.;
        }
        assert!(propose(0, &receipt, 1, &lines, false).is_none());
        let stations = propose(0, &receipt, 1, &lines, true)
            .unwrap()
            .map(|p| [p.body.start.x, p.body.end.x]);
        assert_eq!(stations, [[0., 2.5], [9.5, 13.]]);
        lines[4].stroked = false;
        assert!(propose(0, &receipt, 1, &lines, true).is_none());
    }
}
