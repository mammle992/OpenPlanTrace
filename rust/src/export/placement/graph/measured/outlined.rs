//! Shared corner proof for two placements with fully observed nested outlines.
use super::{Graph, PageScan, json, point_key};
use crate::placement::outline_stock;

pub(super) fn elbows<'a>(g: &mut Graph<'a>, page: &'a PageScan) {
    for (i, (center, arms, sources)) in outline_stock::elbows(page).into_iter().enumerate() {
        let [a, b] = arms.as_slice() else { continue };
        if g.at.contains_key(&point_key(center)) || sources.is_empty() {
            continue;
        }
        let [Some(first), Some(last)] = [a, b].map(|&(tip, id)| {
            let v = *g.at.get(&point_key(tip))?;
            (g.solids.contains(&(id, v)) && g.vertices[v].degree == 1).then_some(v)
        }) else {
            continue;
        };
        let mid = g.node(center);
        for (from, to) in [(first, mid), (mid, last)] {
            if let Some(row) = g.link(from, to, &[]) {
                row["connectionId"] =
                    json!(format!("p{}:outline-corner:{}", page.page_number, i + 1));
                row["connectionKind"] = json!("SourceBackedLiningContact");
                row["materialWallIds"] = json!([a.1, b.1]);
                row["sourceIds"] = json!(sources);
            }
        }
    }
}
