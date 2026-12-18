//! Connect both legs of a verified corner glazing assembly as a unit.
use super::{
    Aperture, CORNER_GLAZING_THRESHOLD, ConnectionKind, Link, Opening, OpeningEvidence, PageScan,
    Solid, charge, crosses_aperture, push_link,
};
use crate::openings::batt_window_frames::exterior_recovery as recovery;
use std::collections::{HashMap, HashSet};

pub(super) fn append(
    page: &PageScan,
    solids: &[Solid],
    by_wall: &HashMap<&str, Vec<usize>>,
    apertures: &[Aperture<'_>],
    links: &mut Vec<Link>,
    eps: f64,
    work: &mut usize,
) -> Result<(), String> {
    // Corner assemblies were measured and source-replayed as pairs. Only
    // commit both logical thresholds if the final clipped graph still has
    // both terminal stocks and a clear path to the shared return.
    let corners: Vec<_> = page
        .openings
        .iter()
        .filter(|o| {
            o.evidence == OpeningEvidence::AuthoredExteriorBattWindow && o.host_wall_ids.len() == 1
        })
        .collect();
    if corners.is_empty() || !corners.len().is_multiple_of(2) {
        return Ok(());
    }
    charge(
        work,
        page.primitives.len().saturating_add(page.openings.len()),
    )?;
    let mut attached = HashSet::new();
    for link in links.iter() {
        charge(work, link.opening_ids.len().saturating_add(1))?;
        attached.extend(link.opening_ids.iter().cloned());
    }
    let mut source_ids = HashSet::<&String>::new();
    for o in &corners {
        charge(work, o.source_ids.len())?;
        source_ids.extend(&o.source_ids);
    }
    let mut corner_ink = HashMap::new();
    for p in &page.primitives {
        if source_ids.contains(&p.id) {
            corner_ink.insert(p.id.as_str(), p);
        }
    }
    for pair in corners.chunks_exact(2) {
        let [a, b] = [pair[0], pair[1]];
        let terminal = |o: &Opening| -> Option<usize> {
            let [i] = by_wall.get(o.host_wall_id.as_str())?.as_slice() else {
                return None;
            };
            let s = &solids[*i];
            let axis = (o.end - o.start).unit();
            (s.axis().cross(axis).abs() <= 1e-10
                && s.axis_offset.norm() <= eps
                && (s.a.distance(o.start) <= eps && s.axis().dot(axis) < 0.
                    || s.b.distance(o.start) <= eps && s.axis().dot(axis) > 0.))
                .then_some(*i)
        };
        let (Some(i), Some(j)) = (terminal(a), terminal(b)) else {
            continue;
        };
        charge(work, a.source_ids.len().saturating_mul(b.source_ids.len()))?;
        let Some(at) = recovery::corner(a, b, 2. * solids[i].half, eps) else {
            continue;
        };
        charge(work, solids.len().saturating_mul(2))?;
        if attached.contains(a.id.as_str())
            || attached.contains(b.id.as_str())
            || crosses_aperture(a.start, at, apertures, Some(&a.id), eps, work)?
            || crosses_aperture(b.start, at, apertures, Some(&b.id), eps, work)?
            || solids.iter().enumerate().any(|(k, s)| {
                k != i
                    && k != j
                    && pair
                        .iter()
                        .any(|o| s.rect().clip(o.start, at, eps).is_some())
            })
        {
            continue;
        }
        for (o, index, opposite) in [(a, i, b), (b, j, a)] {
            let jamb = recovery::threshold_end(
                o,
                at,
                opposite.start,
                2. * solids[index].half,
                &corner_ink,
            );
            push_link(
                links,
                Link {
                    a: o.start,
                    b: jamb,
                    kind: ConnectionKind::WindowThreshold,
                    wall_ids: vec![o.host_wall_id.clone()],
                    opening_ids: vec![o.id.clone()],
                    source_ids: o.source_ids.clone(),
                    evidence: CORNER_GLAZING_THRESHOLD,
                    anchors: [Some(index), None],
                },
            )?;
            push_link(
                links,
                Link {
                    a: jamb,
                    b: at,
                    kind: ConnectionKind::WindowCornerContact,
                    wall_ids: vec![o.host_wall_id.clone()],
                    opening_ids: vec![o.id.clone()],
                    source_ids: o.source_ids.clone(),
                    evidence: "continuous_perpendicular_frame_returns_no_material",
                    anchors: [None, None],
                },
            )?;
        }
    }
    Ok(())
}
