//! Measured hinged thresholds can split two complete framed sections.
//! Certify the two flanks as a pair, never the material under the swing.
use super::super::{exterior_piers::aperture_guard, masked_junction_stock::material_obstacles};
use super::*;
use crate::{
    model::{Opening, OpeningKind},
    openings,
};

fn unique<T>(mut list: impl Iterator<Item = T>) -> Option<T> {
    let item = list.next()?;
    list.next().is_none().then_some(item)
}

fn flank(
    o: &Opening,
    rails: &[Rail<'_>],
    vertical: bool,
    low: bool,
    x: f64,
    y: f64,
) -> Option<Row> {
    let has = |id: &str| o.source_ids.iter().any(|s| s == id);
    let cap = unique(rails.iter().copied().filter(|r| {
        !r.stud
            && r.vertical != vertical
            && has(r.id)
            && (r.a.y - x).abs() < 1e-6
            && (r.b.y - x).abs() < 1e-6
            && ((r.a.x + r.b.x) * 0.5 - y).abs() < 1e-6
    }))?;
    let t = cap.b.x - cap.a.x;
    if !cap.visible(t) || !(4.0..=10.).contains(&(o.start.distance(o.end) / t)) {
        return None;
    }
    let side = |pos: f64| {
        unique(rails.iter().copied().filter(|r| {
            let tip = r.end(!low);
            r.group == cap.group
                && !r.stud
                && r.vertical == vertical
                && has(r.id)
                && r.visible(t)
                && (tip.x - x).abs() < 1e-6
                && (tip.y - pos).abs() < 1e-6
                && (r.a.y - r.b.y).abs() < 1e-6
        }))
    };
    let a = side(cap.a.x)?;
    let b = side(cap.b.x)?;
    let stud = unique(rails.iter().copied().filter(|r| {
        r.group == cap.group
            && r.stud
            && r.vertical != vertical
            && r.visible(t)
            && (r.a.y - x).abs() < 1e-6
            && (r.b.y - x).abs() < 1e-6
            && (0.07..0.22).contains(&((r.a.x - cap.a.x) / t))
            && (0.07..0.22).contains(&((cap.b.x - r.b.x) / t))
    }))?;
    let jamb = Some(Jamb {
        both_casings_visible: false,
        depth: 0.,
        x,
        casing: cap.id,
        stud: stud.id,
    });
    let run = Run {
        l: a.a.x.max(b.a.x),
        r: a.b.x.min(b.b.x),
        t,
        y,
        vertical,
        ends: if low { [None, jamb] } else { [jamb, None] },
    };
    if run.r - run.l < 1.05 * t {
        return None;
    }
    let host = Wall {
        id: String::new(),
        page: o.page,
        start: orient(Point::new(run.l, y), vertical),
        end: orient(Point::new(run.r, y), vertical),
        curve: None,
        thickness: t,
        source_ids: vec![a.id.into(), b.id.into()],
        body: BodyEvidence::ParallelFaces,
        requires_review: true,
    };
    let (wall, mut proof) = run.propose(&host, rails)?;
    if wall.start.distance(host.start) > 1e-6
        || wall.end.distance(host.end) > 1e-6
        || wall
            .source_ids
            .iter()
            .any(|id| !rails.iter().any(|r| r.id == id && r.visible(t)))
    {
        return None;
    }
    let obs = o.swing_observations.first()?;
    proof.push(obs.arc_source_id.clone());
    proof.extend(obs.open_leaf_source_ids.iter().cloned());
    proof.sort_unstable();
    proof.dedup();
    Some((wall, proof))
}

fn pair(o: &Opening, rails: &[Rail<'_>]) -> Option<[Row; 2]> {
    let vertical = o.start.x == o.end.x;
    let [a, b] = [o.start, o.end].map(|p| orient(p, vertical));
    if a.y != b.y || a.x == b.x {
        return None;
    }
    let left = flank(o, rails, vertical, true, a.x.min(b.x), a.y)?;
    let right = flank(o, rails, vertical, false, a.x.max(b.x), a.y)?;
    if (left.0.thickness - right.0.thickness).abs() > 1e-6 {
        return None;
    }
    Some([left, right])
}

// Recover the matching guard for a validated swing. Hinge calibration
// can be a fraction of the casing width away from the solid end plane.
// Only the arc envelope is exempted, never a second shape or the threshold.
pub(in crate::placement) fn swing_bounds(p: &Primitive) -> Option<(Point, Point)> {
    let Shape::Arc {
        center,
        radius,
        start_angle,
        sweep,
    } = p.shape
    else {
        return None;
    };
    let (mut a, mut b) = (center, center);
    let mut add = |angle: f64| {
        let v = center + Point::new(angle.cos(), angle.sin()) * radius;
        a.x = a.x.min(v.x);
        a.y = a.y.min(v.y);
        b.x = b.x.max(v.x);
        b.y = b.y.max(v.y);
    };
    add(start_angle);
    add(start_angle + sweep);
    for i in 0..4 {
        let angle = i as f64 * std::f64::consts::FRAC_PI_2;
        if ((angle - start_angle) * sweep.signum()).rem_euclid(std::f64::consts::TAU) <= sweep.abs()
        {
            add(angle);
        }
    }
    Some((a, b))
}

pub(super) fn append(
    page: &PageScan,
    rails: &[Rail<'_>],
    protected: &[Guard<'_>],
    work: &mut usize,
    accepted: &mut Vec<Row>,
) -> Option<()> {
    if !page
        .openings
        .iter()
        .any(|o| o.evidence == OpeningEvidence::WallGapSwing)
    {
        return Some(());
    }
    let src = page
        .primitives
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect::<HashMap<_, _>>();
    let ready = page
        .walls
        .iter()
        .zip(page.placement_decisions.as_deref()?)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let occupied = material_obstacles(page, &ready);
    let gaps = aperture_guard(page);
    let mut pairs = vec![];
    for o in &page.openings {
        if o.kind != OpeningKind::Door
            || o.evidence != OpeningEvidence::WallGapSwing
            || o.host_wall_ids.len() != 2
            || o.source_ids.len() > 16
            || o.physical_jambs.is_some()
            || !openings::layered_swing::measured_leaf(o, &src)
            || !openings::validate_swing_sources(o, &src)
        {
            continue;
        }
        let Some(rem) = work.checked_sub(
            rails.len() * 52 + 2 * (occupied.len() + accepted.len() + protected.len() + gaps.len()),
        ) else {
            return Some(());
        };
        *work = rem;
        let Some(rows) = pair(o, rails) else {
            continue;
        };
        let obs = &o.swing_observations[0];
        let envelope = swing_bounds(src.get(obs.arc_source_id.as_str())?)?;
        let Some(arc) = unique(
            protected
                .iter()
                .enumerate()
                .filter_map(|(i, (b, _))| (*b == envelope).then_some(i)),
        ) else {
            continue;
        };
        let Some(offset) = page
            .opening_evidence()
            .scan(0, |n, v| {
                let i = *n;
                *n += 1 + v.swing_observations.len();
                Some((v.id.as_str(), i))
            })
            .find_map(|(id, i)| (id == o.id).then_some(i))
        else {
            continue;
        };
        let t = rows[0].0.thickness;
        let axis = (o.end - o.start).unit();
        let cal = [obs.hinge, obs.closed_tip].map(|p| (p - o.start).dot(axis));
        if cal
            .iter()
            .any(|&v| v < -0.09 * t || v > o.start.distance(o.end) + 0.09 * t)
        {
            continue;
        }
        if rows.iter().any(|(w, _)| {
            let outline = corners(w.start, w.end, w.thickness);
            let hits = |b| overlaps(outline, b, 1e-8) || beside_ready_wall(w, b);
            protected
                .iter()
                .enumerate()
                .any(|(i, &(bounds, _))| i != arc && obstructs(w, bounds, false))
                || occupied.iter().any(|v| hits(v.outline))
                || accepted
                    .iter()
                    .any(|(v, _)| hits(corners(v.start, v.end, v.thickness)))
                || gaps
                    .iter()
                    .enumerate()
                    .any(|(i, &g)| i != offset + 1 && overlaps(outline, g, 1e-8))
        }) {
            continue;
        }
        pairs.push(rows);
    }
    let Some(rem) = work.checked_sub(pairs.len().saturating_mul(pairs.len()).saturating_mul(4))
    else {
        return Some(());
    };
    *work = rem;
    let shapes = pairs
        .iter()
        .map(|r| {
            r.each_ref()
                .map(|(w, _)| corners(w.start, w.end, w.thickness))
        })
        .collect::<Vec<_>>();
    for (i, rows) in pairs.into_iter().enumerate() {
        if rows.iter().any(|(w, _)| {
            shapes.iter().enumerate().any(|(j, p)| {
                i != j
                    && p.iter().any(|&b| {
                        overlaps(corners(w.start, w.end, w.thickness), b, 1e-8)
                            || beside_ready_wall(w, b)
                    })
            })
        }) {
            continue;
        }
        for (mut w, proof) in rows {
            w.id = format!("{PREFIX}{}:{}", page.page_number, accepted.len() + 1);
            accepted.push((w, proof));
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(v: bool, scale: f64) -> (Opening, Vec<Rail<'static>>) {
        let pos = |x, y| orient(Point::new(x * scale, y * scale), v);
        let mut opening = crate::openings::physical_jambs::tests::fixture().2;
        opening.start = pos(60., 30.);
        opening.end = pos(120., 30.);
        opening.evidence = OpeningEvidence::WallGapSwing;
        opening.source_ids.clear();
        let mut rails = vec![];
        let mut line = |id: &'static str, stud: bool, perp: bool, x, y, u, z| {
            rails.push(Rail {
                id,
                group: "Architecture",
                stud,
                pen: Some(if stud { 0.24 * scale } else { 1.2 * scale }),
                vertical: v != perp,
                a: Point::new(x * scale, y * scale),
                b: Point::new(u * scale, z * scale),
            });
            if !stud {
                opening.source_ids.push(id.to_owned());
            }
        };
        for (x, u, ids) in [
            (
                20.,
                60.,
                [
                    "left-a", "left-b", "left-c", "left-d", "left-e", "left-f", "left-g", "left-h",
                ],
            ),
            (
                120.,
                160.,
                [
                    "right-a", "right-b", "right-c", "right-d", "right-e", "right-f", "right-g",
                    "right-h",
                ],
            ),
        ] {
            line(ids[0], false, false, x, 25., u, 25.);
            line(ids[1], false, false, x, 35., u, 35.);
            line(ids[2], true, false, x, 26.5, u, 26.5);
            line(ids[3], true, false, x, 33.5, u, 33.5);
            for (i, k) in [(4, x), (6, u)] {
                line(ids[i], false, true, 25., k, 35., k);
                line(ids[i + 1], true, true, 26.5, k, 33.5, k);
            }
        }
        (opening, rails)
    }

    #[test]
    fn paired_runs_stop_exactly_at_both_caps_and_keep_all_source_proof() {
        for (v, s) in [(true, 0.25), (false, 1.), (true, 4.)] {
            let (o, rails) = fixture(v, s);
            let [(a, _), (b, _)] = pair(&o, &rails).unwrap();
            assert_eq!(a.end, o.start);
            assert_eq!(b.start, o.end);
            assert_eq!(a.source_ids.len(), 4);
            assert_eq!(b.source_ids.len(), 4);
            for k in 0..rails.len() {
                let mut missing = rails.clone();
                missing.remove(k);
                assert!(pair(&o, &missing).is_none(), "missing evidence {k}");
            }
        }
    }

    #[test]
    fn unmatched_axis_hidden_rail_duplicate_cap_or_moved_threshold_veto_both_sides() {
        let (mut o, mut rails) = fixture(false, 1.);
        rails.push(rails[6]);
        assert!(pair(&o, &rails).is_none());
        rails.pop();
        rails[3].pen = None;
        assert!(pair(&o, &rails).is_none());
        let (_, mut rails) = fixture(false, 1.);
        rails[2].group = "Furnishing";
        assert!(pair(&o, &rails).is_none());
        let (_, rails) = fixture(false, 1.);
        o.start.x += 0.1;
        assert!(pair(&o, &rails).is_none());
        o.start.x -= 0.1;
        o.end.y += 0.04;
        assert!(pair(&o, &rails).is_none());
    }
}
