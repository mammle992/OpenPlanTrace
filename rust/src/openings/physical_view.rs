//! Publish physical cuts after frozen observation stages, with replayable proof.
use crate::{
    model::{Opening, OpeningEvidence, PageScan},
    semantics::RoutingKind,
};

// An inset lane is a measured door symbol. The outer frame is a separate
// pair of measured jambs and confers no material authority on that lane.
fn corrections(
    page: &PageScan,
    openings: &[Opening],
    revision: u8,
) -> Result<Vec<super::physical_jambs::PhysicalJambCorrection>, String> {
    let mut changes = super::physical_jambs::proposals(&page.primitives, &page.walls, openings)?;
    if revision >= 59 {
        let mut frames = super::rebated_swing::corrections(page, openings)?;
        if revision >= 60 {
            frames.extend(crate::placement::grouped_hosts::corrections(
                page, openings,
            )?);
        }
        if !frames.is_empty() {
            let mut seen: std::collections::HashSet<_> =
                changes.iter().map(|c| &c.opening_id).collect();
            if frames.iter().any(|c| !seen.insert(&c.opening_id)) {
                return Err("competing physical jamb measurements".into());
            }
            changes.extend(frames);
        }
    }
    Ok(changes)
}

pub(crate) fn apply(page: &mut PageScan) -> Result<(), String> {
    let revision = crate::model::native_scan_revision(crate::model::CURRENT_NATIVE_SCAN)
        .expect("published native scan revision");
    let changes = corrections(page, &page.openings, revision)?;
    for change in changes {
        let opening = page
            .openings
            .iter_mut()
            .find(|o| o.id == change.opening_id)
            .ok_or("physical jamb proposal references missing opening")?;
        opening.start = change.start;
        opening.end = change.end;
        opening.physical_jambs = Some(change.evidence);
        for route in &mut page.semantics.routing {
            if route.entity_id == opening.id && route.kind == RoutingKind::DoorPassageCandidate {
                if let Some(span) = route.span.as_mut() {
                    span.start = opening.start;
                    span.end = opening.end;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn validate(page: &PageScan, observed: &PageScan, revision: u8) -> Result<(), String> {
    let mut expected = observed.openings.clone();
    // Full-frame portals are discovered after physical jamb refinement. Replay
    // the same earlier input before checking the final ordered opening list.
    let mut full_frames = vec![];
    expected.retain(|o| {
        if matches!(
            o.evidence,
            OpeningEvidence::ExteriorFrameGap | OpeningEvidence::AuthoredInteriorGap
        ) {
            full_frames.push(o.clone());
            false
        } else {
            true
        }
    });
    let changes = corrections(observed, &expected, revision)?;
    for change in changes {
        let opening = expected
            .iter_mut()
            .find(|o| o.id == change.opening_id)
            .ok_or("physical jamb replay references missing opening")?;
        opening.start = change.start;
        opening.end = change.end;
        opening.physical_jambs = Some(change.evidence);
    }
    expected.extend(full_frames);
    if expected != page.openings {
        return Err(format!(
            "physical jamb cuts disagree with source evidence on page {}",
            page.page_number
        ));
    }
    Ok(())
}
