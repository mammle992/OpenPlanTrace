//! The threshold ends at the split jamb. The channel between the two
//! parallel rails remains empty, including in the exported connection graph.
use super::super::assembly::LiningContact;
use super::*;

/// A T exists only where the transverse batt tile that bounded a return
/// has itself become a solid partition. Its entire end face must coincide
/// with the return. A nearby door swing or interrupted core cannot supply it.
pub(super) fn junctions<'a>(
    page: &'a PageScan,
    walls: &HashMap<&str, &'a Wall>,
) -> Vec<LiningContact<'a>> {
    use crate::placement::WallReason;
    let mut returns = crate::placement::slider::returns(page).peekable();
    if returns.peek().is_none() {
        return Vec::new();
    }
    let tiles: HashSet<_> = page.material_tiles.iter().map(|t| t.id.as_str()).collect();
    let mut offers = HashMap::new();
    for decision in page
        .placement_decisions
        .iter()
        .flatten()
        .filter(|d| d.reason == WallReason::SourceBoundedInsulatedPartition)
    {
        let Some(&w) = walls.get(decision.wall_id.as_str()) else {
            continue;
        };
        if w.curve.is_some() {
            continue;
        }
        for tile in decision
            .support_source_ids
            .iter()
            .filter(|s| tiles.contains(s.as_str()))
        {
            offers
                .entry(tile.as_str())
                .and_modify(|m| *m = None)
                .or_insert(Some(w));
        }
    }
    let mut result = vec![];
    for (body, _, d) in returns {
        if !walls.contains_key(body.id.as_str()) {
            continue;
        }
        let axis = (body.end - body.start).unit();
        let center = (body.start + body.end) * 0.5;
        let eps = roundoff(body);
        let mut candidates = d.support_source_ids.iter().filter_map(|id| {
            let w = (*offers.get(id.as_str())?)?;
            let run = w.end - w.start;
            if (w.thickness - body.start.distance(body.end)).abs() > eps
                || axis.dot(run).abs() > eps
            {
                return None;
            }
            let tip = [w.start, w.end].into_iter().find(|&q| {
                ((q - center).norm() - body.thickness * 0.5).abs() <= eps
                    && (q - center).dot(axis).abs() <= eps
                    && (q - center).dot((w.start + w.end) * 0.5 - q) > 0.
            })?;
            Some(LiningContact {
                ends: [tip, center],
                walls: [&w.id, &body.id],
                sources: vec![id.as_str()],
            })
        });
        let Some(c) = candidates.next() else { continue };
        if candidates.next().is_none() {
            result.push(c)
        }
    }
    result
}

pub(super) fn attach<'a>(g: &mut Graph<'a>, page: &'a PageScan) {
    for (w, stop, d) in crate::placement::slider::returns(page) {
        let [Some(&a), Some(&b)] = [w.end, stop.end].map(|p| g.at.get(&point_key(p))) else {
            continue;
        };
        if g.solids.contains(&(w.id.as_str(), a))
            && g.solids.contains(&(stop.id.as_str(), b))
            && let Some(row) = g.link(a, b, &[])
        {
            row["connectionId"] = json!(format!("slider-return:{}", w.id));
            row["connectionKind"] = json!("SourceBackedLiningContact");
            row["materialWallIds"] = json!([w.id, stop.id]);
            row["sourceIds"] = json!(d.support_source_ids);
        }
    }
    for p in crate::placement::slider::pairs(page) {
        let id = p.opening.id.as_str();
        let [left, right] = p.rails;
        let [stop, mouth] = p.threshold();
        let [Some(a), Some(l), Some(r)] =
            [(p.stop, stop), (left, left.start), (right, right.start)].map(|(w, q)| {
                let &i = g.at.get(&point_key(q))?;
                g.solids.contains(&(w.id.as_str(), i)).then_some(i)
            })
        else {
            continue;
        };
        if g.portals.contains(id) {
            continue;
        }
        let b = g.node(mouth);
        let Some(row) = g.link(a, b, &[id]) else {
            continue;
        };
        row["connectionId"] = json!(format!("slider:{id}"));
        row["connectionKind"] = json!(ConnectionKind::DoorThreshold);
        row["materialWallIds"] = json!([p.stop.id, left.id, right.id]);
        row["sourceIds"] = json!(p.opening.source_ids);
        for (i, (w, v)) in [(left, l), (right, r)].into_iter().enumerate() {
            if let Some(row) = g.link(b, v, &[]) {
                row["connectionId"] = json!(format!("slider-mouth:{id}:{i}"));
                row["connectionKind"] = json!("PocketJambContact");
                row["materialWallIds"] = json!([w.id]);
                row["sourceIds"] = json!(w.source_ids);
            }
        }
        let Some(back) = p.back else { continue };
        let center = (left.end + right.end) * 0.5;
        let eps = p.stop.thickness * 1e-4;
        let Some(back_point) = [back.start, back.end]
            .into_iter()
            .find(|q| q.distance(center) <= eps)
        else {
            continue;
        };
        let Some(&rear) = g.at.get(&point_key(back_point)) else {
            continue;
        };
        if !g.solids.contains(&(back.id.as_str(), rear)) {
            continue;
        }
        for (i, w) in [left, right].into_iter().enumerate() {
            let Some(&v) = g.at.get(&point_key(w.end)) else {
                continue;
            };
            if g.solids.contains(&(w.id.as_str(), v))
                && let Some(row) = g.link(rear, v, &[])
            {
                row["connectionId"] = json!(format!("slider-rear:{id}:{i}"));
                row["connectionKind"] = json!("PocketJambContact");
                row["materialWallIds"] = json!([w.id, back.id]);
                row["sourceIds"] = json!(back.source_ids);
            }
        }
    }
}
