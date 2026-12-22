//! A typed threshold may seat on two measured wall caps whose centerlines
//! or widths differ. Export the two finite jambs for review while preserving
//! the original host axes, their spans, and the exact logical graph.
use super::*;
use crate::model::{Opening, OpeningEvidence, OpeningKind, PageScan, Primitive, Shape};

#[derive(Clone, Copy)]
struct Interval(f64, f64);

impl Interval {
    fn width(self) -> f64 {
        self.1 - self.0
    }
    fn contains(self, x: f64, eps: f64) -> bool {
        x >= self.0 - eps && x <= self.1 + eps
    }
    fn covers(self, other: Self, eps: f64) -> bool {
        self.contains(other.0, eps) && self.contains(other.1, eps)
    }
}

struct Seat<'a> {
    body: &'a Body<'a>,
    node: &'a str,
    threshold_node: &'a str,
    tip: Point,
    face: Interval,
}

struct Proposal<'a> {
    id: &'a str,
    owners: [&'a str; 2],
    outline: [Point; 4],
    value: Value,
}

fn seat<'a>(
    data: &'a Evidence<'a>,
    edges: &'a [Value],
    body: &'a Body<'a>,
    node: &'a str,
    opening: Axis,
    far: bool,
    eps: f64,
) -> Option<Seat<'a>> {
    let u = opening.u();
    let body_axis = body.axis.ordered(u);
    let tip = if far { body_axis.0 } else { body_axis.1 };
    let aperture = if far { opening.1 } else { opening.0 };
    if u.cross(body_axis.u()).abs() > EPS
        || (tip - aperture).dot(u).abs() > eps
        || data.nodes.get(node)?.distance(aperture) > eps
    {
        return None;
    }
    let transverse = u.cross(tip - opening.0);
    let face = Interval(transverse - body.width / 2., transverse + body.width / 2.);
    if !face.contains(0., eps) || transverse.abs() > 0.15 * body.width {
        return None;
    }
    let material_at = |n| {
        data.nodes.get(n).is_some_and(|p| p.distance(tip) <= eps)
            && data.material.get(n).is_some_and(|s| s.contains(body.id))
    };
    let material_node = if material_at(node) {
        node
    } else {
        let mut contacts = edges.iter().filter_map(|e| {
            if e["connectionKind"] != "OpeningJambContact"
                || e["contributesWallMaterial"] != false
                || rows(&e["materialWallIds"]).len() != 1
                || e["materialWallIds"][0] != body.id
                || e["wallIds"] != json!([])
                || e["openingIds"] != json!([])
            {
                return None;
            }
            let a = e["startNodeId"].as_str()?;
            let b = e["endNodeId"].as_str()?;
            let other = if a == node {
                b
            } else if b == node {
                a
            } else {
                return None;
            };
            material_at(other).then_some(other)
        });
        let hit = contacts.next()?;
        if contacts.next().is_some() {
            return None;
        }
        hit
    };
    Some(Seat {
        body,
        node: material_node,
        threshold_node: node,
        tip,
        face,
    })
}

#[derive(Clone, Copy)]
struct Mark<'a> {
    source: &'a str,
    x: Interval,
    y: Interval,
}

fn marks<'a>(
    o: &'a Opening,
    primitives: &HashMap<&str, &'a Primitive>,
    axis: Axis,
) -> Option<Vec<Mark<'a>>> {
    let u = axis.u();
    let project = |p: Point| ((p - axis.0).dot(u), u.cross(p - axis.0));
    if !(3..=256).contains(&o.source_ids.len()) {
        return None;
    }
    let mut lines = Vec::new();
    for id in &o.source_ids {
        let primitive = primitives.get(id.as_str())?;
        if let Shape::Line { start, end } = primitive.shape {
            let (x, y) = project(start);
            let (s, t) = project(end);
            lines.push(Mark {
                source: id,
                x: Interval(x.min(s), x.max(s)),
                y: Interval(y.min(t), y.max(t)),
            });
        }
    }
    Some(lines)
}

fn caps<'a>(lines: &[Mark<'a>], at: f64, face: Interval, eps: f64) -> Vec<Mark<'a>> {
    let mut hits = Vec::new();
    for &m in lines {
        if m.x.width() <= eps
            && (m.x.0 - at).abs() <= eps
            && m.y.width() >= 0.8 * face.width()
            && face.covers(m.y, eps)
            && !hits
                .iter()
                .any(|q: &Mark| (q.y.0 - m.y.0).abs() <= eps && (q.y.1 - m.y.1).abs() <= eps)
        {
            hits.push(m);
        }
    }
    hits
}

fn rail<'a>(
    lines: &[Mark<'a>],
    at: f64,
    length: f64,
    inset: f64,
    eps: f64,
) -> Option<Vec<&'a str>> {
    let mut parts: Vec<_> = lines
        .iter()
        .filter(|m| {
            m.y.width() <= eps
                && (m.y.0 - at).abs() <= eps
                && m.x.width() > eps
                && m.x.0 >= -eps
                && m.x.1 <= length + eps
        })
        .collect();
    parts.sort_by(|a, b| a.x.0.total_cmp(&b.x.0));
    let mut end = 0.;
    let mut support = Vec::new();
    for m in parts {
        let limit = if support.is_empty() {
            inset + eps
        } else {
            end + eps
        };
        if m.x.0 > limit {
            return None;
        }
        if m.x.1 > end {
            end = m.x.1;
            support.push(m.source);
        }
    }
    (!support.is_empty() && end >= length - inset - eps).then_some(support)
}

fn proof<'a>(
    o: &'a Opening,
    primitives: &HashMap<&str, &'a Primitive>,
    axis: Axis,
    common: Interval,
    eps: f64,
) -> Option<Vec<&'a str>> {
    let lines = marks(o, primitives, axis)?;
    let length = axis.0.distance(axis.1);
    let left = caps(&lines, 0., common, eps);
    let right = caps(&lines, length, common, eps);
    // Multiple identical pen strokes have already been folded. A different
    // measured cap is an ambiguous opening, even if one pair would fit.
    let ([a], [b]) = (left.as_slice(), right.as_slice()) else {
        return None;
    };
    if (a.y.0 - b.y.0).abs() > eps || (a.y.1 - b.y.1).abs() > eps {
        return None;
    }
    let mut support = BTreeSet::from([a.source, b.source]);
    match (o.kind, o.evidence) {
        (OpeningKind::Window, OpeningEvidence::ExteriorFrameGap) => {
            support.extend(rail(&lines, a.y.0, length, 0., eps)?);
            support.extend(rail(&lines, a.y.1, length, 0., eps)?);
        }
        (OpeningKind::Door, OpeningEvidence::WallGapSwing) if o.operation == "Hinged" => {
            if !(1..=2).contains(&o.swing_observations.len()) {
                return None;
            }
            let u = axis.u();
            let inset = 0.8 * common.width();
            let mut closed = BTreeSet::new();
            for swing in &o.swing_observations {
                let p = primitives.get(swing.arc_source_id.as_str())?;
                let Shape::Arc { radius, .. } = p.shape else {
                    return None;
                };
                let h = swing.hinge - axis.0;
                if !o.source_ids.contains(&swing.arc_source_id)
                    || radius <= common.width()
                    || h.dot(u) < -eps
                    || h.dot(u) > length + eps
                    || h.dot(u).min(length - h.dot(u)) > inset + eps
                    || !common.contains(u.cross(h), eps + 0.02 * common.width())
                    || swing.open_leaf_source_ids.is_empty()
                    || swing.closed_leaf_source_ids.is_empty()
                    || !swing
                        .open_leaf_source_ids
                        .iter()
                        .chain(&swing.closed_leaf_source_ids)
                        .all(|id| o.source_ids.contains(id) && primitives.contains_key(id.as_str()))
                {
                    return None;
                }
                support.insert(swing.arc_source_id.as_str());
                support.extend(swing.open_leaf_source_ids.iter().map(String::as_str));
                closed.extend(swing.closed_leaf_source_ids.iter().map(String::as_str));
            }
            let leaf_lines: Vec<_> = lines
                .iter()
                .copied()
                .filter(|l| closed.contains(l.source))
                .collect();
            support.extend(
                rail(&leaf_lines, a.y.0, length, inset, eps)
                    .or_else(|| rail(&leaf_lines, a.y.1, length, inset, eps))?,
            );
        }
        _ => return None,
    }
    Some(support.into_iter().collect())
}

fn propose<'a>(
    data: &'a Evidence<'a>,
    edges: &'a [Value],
    o: &'a Value,
    native: &'a Opening,
    primitives: &HashMap<&str, &'a Primitive>,
    hosts: &BTreeMap<&str, &str>,
    work: &mut usize,
) -> Option<Proposal<'a>> {
    let id = o["id"].as_str()?;
    let kind = match (native.kind, native.evidence) {
        (OpeningKind::Window, OpeningEvidence::ExteriorFrameGap) => "WindowThreshold",
        (OpeningKind::Door, OpeningEvidence::WallGapSwing) => "DoorThreshold",
        _ => return None,
    };
    if o["recessedFrameAssembly"]["includesSidePanel"] == true || data.incomplete {
        return None;
    }
    let wall_ids = ids(&o["placementHostWallIds"])?;
    let [first, last] = wall_ids.as_slice() else {
        return None;
    };
    if first == last {
        return None;
    }
    let a = &data.stock[*data.bodies.get(first)?];
    let b = &data.stock[*data.bodies.get(last)?];
    let [edge] = data.thresholds.get(id)?.as_slice() else {
        return None;
    };
    let owners = ids(&edge["materialWallIds"])?;
    if edge["connectionKind"] != kind
        || edge["contributesWallMaterial"] != false
        || edge["wallIds"] != json!([])
        || rows(&edge["openingIds"]).len() != 1
        || owners.len() != 2
        || !wall_ids.iter().all(|id| owners.contains(id))
    {
        return None;
    }
    let axis = Axis::read(o.get("placementThreshold").unwrap_or(o))?;
    let width = a.width.min(b.width);
    let eps = EPS + ROUND * width;
    if axis.0.distance(axis.1) < 2. * width || a.width.max(b.width) > 1.25 * width {
        return None;
    }
    let (a, b) = if (a.axis.ordered(axis.u()).1 - axis.0).dot(axis.u()).abs() <= eps {
        (a, b)
    } else {
        (b, a)
    };
    let n1 = edge["startNodeId"].as_str()?;
    let n2 = edge["endNodeId"].as_str()?;
    let (n1, n2) = if data.nodes.get(n1)?.distance(axis.0) <= eps {
        (n1, n2)
    } else {
        (n2, n1)
    };
    let left = seat(data, edges, a, n1, axis, false, eps)?;
    let right = seat(data, edges, b, n2, axis, true, eps)?;
    let common = Interval(left.face.0.max(right.face.0), left.face.1.min(right.face.1));
    // At least one continuous measured face, and nearly all of the thinner
    // wall width, must be shared. Two merely nearby parallel walls cannot qualify.
    if common.width() < 0.9 * width
        || (left.face.0 - right.face.0)
            .abs()
            .min((left.face.1 - right.face.1).abs())
            > eps
    {
        return None;
    }
    let witnesses = proof(native, primitives, axis, common, eps)?;
    let u = axis.u();
    let v = Point::new(-u.y, u.x);
    let lo = left.face.0.min(right.face.0);
    let hi = left.face.1.max(right.face.1);
    let outline = [
        axis.0 + v * lo,
        axis.1 + v * lo,
        axis.1 + v * hi,
        axis.0 + v * hi,
    ];
    *work = work.checked_sub(
        data.stock
            .len()
            .saturating_add(data.footprint_cost)
            .saturating_add(edges.len()),
    )?;
    if data
        .stock
        .iter()
        .any(|w| w.id != a.id && w.id != b.id && intersects(&outline, &w.axis.rect(w.width)))
        || data.footprints.iter().any(|p| intersects(&outline, p))
    {
        return None;
    }
    let jamb = |s: &Seat, at: Point| {
        Some(
            json!({"wallId":s.body.id,"hostId":hosts.get(s.body.id)?,"materialNodeId":s.node,
        "thresholdNodeId":s.threshold_node,"tip":s.tip,"capStart":at+v*s.face.0,"capEnd":at+v*s.face.1,
        "thickness":s.body.width,"sourceIds":s.body.sources}),
        )
    };
    let value = json!({"id":format!("paired-jamb:{id}"),"openingId":id,"kind":o["kind"],"operation":o["operation"],
        "thresholdConnectionId":edge["connectionId"],"start":axis.0,"end":axis.1,"width":axis.0.distance(axis.1),
        "jambs":[jamb(&left,axis.0)?,jamb(&right,axis.1)?],"supportSourceIds":witnesses,
        "commonDepth":common.width(),"requiresReview":true,"contributesWallMaterial":false});
    Some(Proposal {
        id,
        owners: [a.id, b.id],
        outline,
        value,
    })
}

pub(super) fn append<'a>(
    page: &'a Value,
    source: &'a PageScan,
    data: &'a Evidence<'a>,
    exact: &[Cut],
    result: &mut Value,
    work: &mut usize,
) {
    result["pairedJambAttachments"] = json!([]);
    let edges = rows(&page["wallGraph"]["edges"]);
    let unresolved = rows(&result["unresolved"]);
    if unresolved.len() > 256 || edges.len() > 4096 || source.primitives.len() > 100_000 {
        return;
    }
    let primitives = source
        .primitives
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect::<HashMap<_, _>>();
    let native = source
        .openings
        .iter()
        .map(|o| (o.id.as_str(), o))
        .collect::<HashMap<_, _>>();
    let prior = unresolved
        .iter()
        .filter(|o| {
            matches!(
                o["reason"].as_str(),
                Some("different_thickness" | "offset_or_angled")
            )
        })
        .filter_map(|o| o["openingId"].as_str())
        .collect::<BTreeSet<_>>();
    let max_cost = data
        .stock
        .len()
        .saturating_add(data.footprint_cost)
        .saturating_add(edges.len())
        .saturating_add(65_536);
    if prior.len().saturating_mul(max_cost) > *work {
        return;
    }
    let hosts = rows(&result["hosts"])
        .iter()
        .flat_map(|h| {
            ids(&h["wallIds"])
                .unwrap_or_default()
                .into_iter()
                .filter_map(|id| Some((id, h["id"].as_str()?)))
        })
        .collect::<BTreeMap<_, _>>();
    let proposals: Vec<_> = rows(&page["openings"])
        .iter()
        .filter_map(|o| {
            let id = o["id"].as_str()?;
            if !prior.contains(id) {
                return None;
            }
            propose(data, edges, o, native.get(id)?, &primitives, &hosts, work)
        })
        .collect();
    if proposals
        .len()
        .saturating_mul(proposals.len() + exact.len())
        > *work
    {
        return;
    }
    let accepted: BTreeMap<_, _> = proposals
        .iter()
        .filter(|p| {
            !exact.iter().any(|c| intersects(&p.outline, &c.outline))
                && !proposals.iter().any(|q| {
                    q.id != p.id && (intersects(&p.outline, &q.outline) || (p.owners == q.owners))
                })
        })
        .map(|p| (p.id, p.value.clone()))
        .collect();
    for held in result["unresolved"].as_array_mut().unwrap() {
        if let Some(p) = held["openingId"].as_str().and_then(|id| accepted.get(id)) {
            held["reason"] = json!("paired_jambs_no_single_axis");
            held["pairedAttachmentId"] = p["id"].clone();
        }
    }
    result["pairedJambAttachments"] = json!(accepted.into_values().collect::<Vec<_>>());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    fn line(id: &str, a: Point, b: Point) -> Primitive {
        Primitive {
            id: id.into(),
            layer: None,
            stroke_width: Some(0.1),
            layer_category_override: None,
            shape: Shape::Line { start: a, end: b },
        }
    }

    fn fixture() -> (Value, PageScan) {
        let page = json!({"pageNumber":1,"wallSets":{"readyWallIds":["a","b"]},"barriers":[
            {"wallId":"a","sourceIds":["wall-a"],"thicknessKnown":true,"requiresReview":false,"thickness":2.,"spans":[{"start":p(0.,0.),"end":p(10.,0.)}]},
            {"wallId":"b","sourceIds":["wall-b"],"thicknessKnown":true,"requiresReview":false,"thickness":2.4,"spans":[{"start":p(20.,0.2),"end":p(31.,0.2)}]}
        ],"wallGraph":{"nodes":[
            {"id":"a0","position":p(0.,0.)},{"id":"a1","position":p(10.,0.)},
            {"id":"b0","position":p(20.,0.2)},{"id":"b1","position":p(31.,0.2)},
            {"id":"threshold-b","position":p(20.,0.)}
        ],"edges":[
            {"startNodeId":"a0","endNodeId":"a1","wallIds":["a"],"openingIds":[],"contributesWallMaterial":true},
            {"startNodeId":"b0","endNodeId":"b1","wallIds":["b"],"openingIds":[],"contributesWallMaterial":true},
            {"connectionId":"frame","connectionKind":"WindowThreshold","startNodeId":"a1","endNodeId":"threshold-b","wallIds":[],"openingIds":["opening"],"materialWallIds":["a","b"],"contributesWallMaterial":false},
            {"connectionId":"contact","connectionKind":"OpeningJambContact","startNodeId":"threshold-b","endNodeId":"b0","wallIds":[],"openingIds":[],"materialWallIds":["b"],"contributesWallMaterial":false}
        ]},"openings":[{"id":"opening","kind":"Window","operation":"Unknown","evidence":"ExteriorFrameGap","placementHostWallIds":["a","b"],"start":p(10.,0.),"end":p(20.,0.),"sourceIds":["left-cap","right-cap","lo-a","lo-b","hi-a","hi-b"]}]});
        let mut native:PageScan=serde_json::from_value(json!({
            "pageNumber":1,"width":40.,"height":20.,"unitsToMillimeters":null,"scaleSource":null,
            "calibrationSourceIds":[],"primitives":[],"walls":[],"openings":[],"nodes":[],"edges":[],"rooms":[],
            "objects":[],"objectGroups":[],"roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
            "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],"gridAxes":[],"gridBays":[],"titleFields":[],"annotationBlocks":[],"roomClusters":[],"routing":[],"diagnostics":[]},"warnings":[]
        })).unwrap();
        native.primitives = vec![
            line("left-cap", p(10., -0.9), p(10., 0.9)),
            line("right-cap", p(20., -0.9), p(20., 0.9)),
            line("lo-a", p(10., -0.9), p(15., -0.9)),
            line("lo-b", p(15., -0.9), p(20., -0.9)),
            line("hi-a", p(10., 0.9), p(15., 0.9)),
            line("hi-b", p(15., 0.9), p(20., 0.9)),
        ];
        native.openings.push(Opening {
            id: "opening".into(),
            page: 1,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: "a".into(),
            host_wall_ids: vec!["a".into(), "b".into()],
            start: p(10., 0.),
            end: p(20., 0.),
            hinge: None,
            swing_observations: vec![],
            source_ids: native.primitives.iter().map(|q| q.id.clone()).collect(),
            evidence: OpeningEvidence::ExteriorFrameGap,
            requires_review: true,
            physical_jambs: None,
        });
        (page, native)
    }

    #[test]
    fn shared_face_and_two_rail_chains_attach_actual_jambs_to_existing_hosts() {
        let (page, native) = fixture();
        let before = reconstruct(&page);
        let after = reconstruct_with_source(&page, &native, 84);
        assert_eq!(after["hosts"], before["hosts"]);
        assert_eq!(after["attachments"], before["attachments"]);
        assert_eq!(before["unresolved"][0]["reason"], "different_thickness");
        assert_eq!(
            after["unresolved"][0]["reason"],
            "paired_jambs_no_single_axis"
        );
        let [attachment] = rows(&after["pairedJambAttachments"]) else {
            panic!("{after}")
        };
        assert_eq!(attachment["jambs"][0]["tip"], json!(p(10., 0.)));
        assert_eq!(attachment["jambs"][1]["tip"], json!(p(20., 0.2)));
        assert_eq!(attachment["jambs"][1]["materialNodeId"], "b0");
        assert_eq!(attachment["jambs"][1]["thresholdNodeId"], "threshold-b");
        assert_eq!(attachment["contributesWallMaterial"], false);
    }

    #[test]
    fn missing_jamb_contact_wrong_common_face_or_new_stock_in_gap_are_withheld() {
        for (ptr, value) in [
            ("/wallGraph/edges/3/materialWallIds", json!(["a"])),
            ("/barriers/1/thickness", json!(2.2)),
            ("/barriers/1/spans/0/start", json!(p(20.1, 0.2))),
        ] {
            let (mut page, native) = fixture();
            *page.pointer_mut(ptr).unwrap() = value;
            assert!(
                rows(&reconstruct_with_source(&page, &native, 84)["pairedJambAttachments"])
                    .is_empty(),
                "{ptr}"
            );
        }
        let (mut page, native) = fixture();
        page["cornerJunctions"] = json!([{"materialAdded":true,"polygon":[p(13.,-0.2),p(14.,-0.2),p(14.,0.2),p(13.,0.2)]}]);
        assert!(
            rows(&reconstruct_with_source(&page, &native, 84)["pairedJambAttachments"]).is_empty()
        );
    }

    #[test]
    fn incomplete_original_cap_or_frame_rail_is_not_interpolated() {
        let (page, mut native) = fixture();
        native.primitives[1] = line("right-cap", p(20.1, -0.9), p(20.1, 0.9));
        assert!(
            rows(&reconstruct_with_source(&page, &native, 84)["pairedJambAttachments"]).is_empty()
        );
        let (page, mut native) = fixture();
        native.primitives[3] = line("lo-b", p(15.1, -0.9), p(20., -0.9));
        assert!(
            rows(&reconstruct_with_source(&page, &native, 84)["pairedJambAttachments"]).is_empty()
        );
    }
}
