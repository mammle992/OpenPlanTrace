//! Seat verified raster observations on final, free jambs. The observed
//! frame remains intact. Its wall-to-wall threshold is a logical edge only.
use super::*;
use crate::{input::raster::PdfRoute, model::PageScan};

fn kind(o: &Value) -> Option<&'static str> {
    match (o["evidence"].as_str()?, o["kind"].as_str()?) {
        ("RasterSurveyWindow", "Window") => Some("WindowThreshold"),
        ("RasterSurveyDoor", "Door") => Some("DoorThreshold"),
        _ => None,
    }
}

pub(in crate::export) fn eligible(page: &PageScan, openings: &[Value]) -> bool {
    // Receipts and matching wall sources are replayed by survey_windows
    // and survey_doors before exporting. Never infer a type from a gap.
    page.pdf_input.as_ref().is_some_and(|i| {
        i.route == PdfRoute::Raster
            && i.vector_primitive_count == 0
            && i.source_image_ids.len() == 1
            && (!i.raster_survey_windows.is_empty() || !i.survey_doors.is_empty())
    }) && openings
        .iter()
        .any(|o| kind(o).is_some() && rows(&o["placementHostWallIds"]).len() == 2)
}

struct Proposal {
    index: usize,
    nodes: [usize; 2],
    edge: Value,
    threshold: Value,
    outline: [Point; 4],
}

fn propose(
    data: &Evidence,
    nodes: &[Value],
    index: usize,
    o: &Value,
    half_pixel: f64,
    work: &mut usize,
) -> Option<Proposal> {
    let kind = kind(o)?;
    let id = o["id"].as_str()?;
    if o.get("placementThreshold").is_some() || o["hostWallIds"] != o["placementHostWallIds"] {
        return None;
    }
    let hosts = ids(&o["placementHostWallIds"])?;
    let [first, last] = hosts.as_slice() else {
        return None;
    };
    let mut a = &data.stock[*data.bodies.get(first)?];
    let mut b = &data.stock[*data.bodies.get(last)?];
    let sources = ids(&o["sourceIds"])?;
    if [a, b]
        .iter()
        .any(|body| body.sources.len() != 2 || !body.sources.iter().all(|s| sources.contains(s)))
    {
        return None;
    }
    let observed = Axis::read(o)?;
    let u = observed.u();
    if (a.axis.ordered(u).0 - b.axis.ordered(u).0).dot(u) > 0. {
        std::mem::swap(&mut a, &mut b);
    }
    let start = a.axis.ordered(u).1;
    let end = b.axis.ordered(u).0;
    // A visible cap can be inset from its structural jamb. Limit extrapolation
    // to a fifth of the thinner return plus half a sample for edge rounding.
    // The detector's wider search radius only establishes frame identity.
    // Doors require exact tips.
    let inset = if kind == "WindowThreshold" {
        0.2 * a.width.min(b.width) + half_pixel
    } else {
        0.
    };
    if !observed.aligned(Axis(start, end), EPS)
        || [observed.0 - start, end - observed.1]
            .iter()
            .any(|d| d.dot(u) < -EPS || d.norm() > inset + EPS)
    {
        return None;
    }
    let free_tip = |p: Point| {
        let mut matching = nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| point(&n["position"]).is_some_and(|q| p.distance(q) <= EPS));
        let (i, node) = matching.next()?;
        (matching.next().is_none() && node["degree"] == 1).then_some(i)
    };
    let tips = [free_tip(start)?, free_tip(end)?];
    let edge = json!({
        "startNodeId":nodes[tips[0]]["id"], "endNodeId":nodes[tips[1]]["id"],
        "connectionKind":kind,"connectionId":format!("survey-threshold:{id}"),
        "materialWallIds":[a.id, b.id], "openingIds":[id], "wallIds":[],
        "contributesWallMaterial":false
    });
    let threshold = json!({"start":start,"end":end});
    let mut proposed = o.clone();
    proposed["placementThreshold"] = threshold.clone();
    // Share the integration host's strict tip, width, alignment, material
    // and junction-footprint checks before modifying a single graph edge.
    let cut = data.candidate(&proposed, Some(&edge), work).ok()?;
    Some(Proposal {
        index,
        nodes: tips,
        edge,
        threshold,
        outline: cut.outline,
    })
}

pub(in crate::export) fn attach(
    graph: &mut Value,
    ready: &[&str],
    barriers: &[Value],
    corners: &[Value],
    openings: &mut [Value],
    half_pixel: f64,
) {
    let data = Evidence::from_parts(graph, ready, barriers, corners, &mut vec![]);
    let nodes = rows(&graph["nodes"]);
    if data.incomplete || openings.len() > 256 || nodes.len() > 4096 {
        return;
    }
    let mut work = 8_000_000;
    let proposals: Vec<_> = openings
        .iter()
        .enumerate()
        .filter_map(|(i, o)| propose(&data, nodes, i, o, half_pixel, &mut work))
        .collect();
    // Resolve as a set. Two claims on a tip or intersecting cuts invalidate
    // both, irrespective of scan order. Even an unseated symbol can veto.
    for p in &proposals {
        if proposals.iter().any(|q| {
            q.index != p.index
                && (q.nodes.iter().any(|n| p.nodes.contains(n))
                    || intersects(&p.outline, &q.outline))
        }) || openings.iter().enumerate().any(|(i, o)| {
            i != p.index
                && (o["id"] == openings[p.index]["id"]
                    || Axis::read(o.get("placementThreshold").unwrap_or(o))
                        .is_none_or(|a| intersects(&p.outline, &a.rect(1.))))
        }) {
            continue;
        }
        openings[p.index]["placementThreshold"] = p.threshold.clone();
        for n in p.nodes {
            graph["nodes"][n]["degree"] = json!(2);
        }
        graph["edges"].as_array_mut().unwrap().push(p.edge.clone());
    }
}
