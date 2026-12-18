//! Project verified glazing into an already clear gap without modifying a wall.
use super::{
    WallStatus, effective_wall,
    exterior_piers::{corners, overlaps},
    masked_junction_stock::occupied,
    raster_adaptive,
};
use crate::{
    input::raster::glazing,
    model::{Opening, OpeningEvidence, OpeningKind, PageScan},
    semantics::{RoutingItem, RoutingKind, Span},
};
use std::borrow::Cow;

const PREFIX: &str = "pixel-glazing:";
pub(crate) fn is_glazing(o: &Opening) -> bool {
    o.evidence == OpeningEvidence::RasterWindowFrame
        && o.kind == OpeningKind::Window
        && o.id.starts_with(PREFIX)
}

fn openings(page: &PageScan) -> Result<Vec<Opening>, String> {
    let Some(info) = page.pdf_input.as_ref() else {
        return Ok(vec![]);
    };
    let proofs = glazing::verify(info, &page.primitives, [page.width, page.height])?;
    if proofs.is_empty() {
        return Ok(vec![]);
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let blocked = occupied(page, &ready);
    let mut marked = vec![];
    let mut out = vec![];
    for proof in proofs {
        let [a, b] = proof.tips;
        let axis = (b - a).unit();
        let eps = 128. * f64::EPSILON * a.norm().max(b.norm()).max(1.);
        let host = |before: bool| {
            let mut found = ready.iter().filter(|(w, _)| {
                raster_adaptive::is_stock(w)
                    && w.curve.is_none()
                    && (w.thickness - proof.width).abs() < proof.width * 0.20
                    && (w.end - w.start).unit().dot(axis) > 0.995
                    && (if before {
                        w.end.distance(a)
                    } else {
                        w.start.distance(b)
                    }) <= eps
            });
            let first = &found.next()?.0;
            found.next().is_none().then_some(first)
        };
        let (Some(left), Some(right)) = (host(true), host(false)) else {
            continue;
        };
        let (start, end) = (left.end, right.start);
        let area = corners(start, end, left.thickness.max(right.thickness));
        if left.id == right.id
            || blocked.iter().any(|o| {
                o.host != Some(left.id.as_str())
                    && o.host != Some(right.id.as_str())
                    && overlaps(area, o.outline, eps)
            })
            || marked.iter().any(|&r| overlaps(area, r, eps))
        {
            continue;
        }
        marked.push(area);
        out.push(Opening {
            id: format!("{PREFIX}{}:{}", page.page_number, out.len() + 1),
            page: page.page_number,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: left.id.clone(),
            host_wall_ids: vec![left.id.clone(), right.id.clone()],
            start,
            end,
            hinge: None,
            swing_observations: vec![],
            source_ids: proof.images,
            evidence: OpeningEvidence::RasterWindowFrame,
            requires_review: true,
            physical_jambs: None,
        });
    }
    Ok(out)
}

fn route(o: &Opening) -> RoutingItem {
    RoutingItem {
        kind: RoutingKind::WindowCandidate,
        entity_id: o.id.clone(),
        source_ids: o.source_ids.clone(),
        span: Some(Span {
            start: o.start,
            end: o.end,
        }),
        curve: None,
        room_ids: vec![],
        usable_for_routing: false,
        requires_review: true,
    }
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let measured = openings(page)?;
    page.semantics.routing.extend(measured.iter().map(route));
    page.openings.extend(measured);
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let first = page
        .openings
        .iter()
        .position(|o| o.id.starts_with(PREFIX))
        .unwrap_or(page.openings.len());
    let receipts = page
        .pdf_input
        .as_ref()
        .is_some_and(|i| !i.raster_glazing.is_empty());
    let saved_routes: Vec<_> = page
        .semantics
        .routing
        .iter()
        .filter(|r| r.entity_id.starts_with(PREFIX))
        .map(|r| serde_json::json!(r))
        .collect();
    let pane = page
        .window_panes
        .iter()
        .any(|p| p.observation.id.starts_with(PREFIX));
    if !receipts && !pane && first == page.openings.len() && saved_routes.is_empty() {
        return Ok(());
    }
    if !enabled || pane || !receipts || !page.openings[first..].iter().all(is_glazing) {
        return Err("invalid pixel glazing inventory or schema".into());
    }
    let base = page.to_mut();
    let saved = base.openings.split_off(first);
    base.semantics
        .routing
        .retain(|r| !r.entity_id.starts_with(PREFIX));
    let measured = openings(base)?;
    if measured != saved
        || measured
            .iter()
            .map(|o| serde_json::json!(route(o)))
            .ne(saved_routes)
    {
        return Err("projected pixel glazing disagrees with the source frame or hosts".into());
    }
    Ok(())
}
