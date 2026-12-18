//! Optional review ink only. Read the validated placement graph, never
//! infer a connection from nearby panels or modify the material SVG.
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use super::ReviewLayer;

pub(super) fn layer(graph: &Value, width: f64, height: f64) -> Option<ReviewLayer> {
    let mut pairs = BTreeMap::<[&str; 2], Vec<[&str; 2]>>::new();
    for e in graph["edges"].as_array()? {
        if e["connectionKind"] != "PanelJoint" || e["contributesWallMaterial"] != false {
            continue;
        }
        let [a, b] = e["materialWallIds"].as_array()?.as_slice() else {
            return None;
        };
        let mut owners = [a.as_str()?, b.as_str()?];
        owners.sort_unstable();
        pairs
            .entry(owners)
            .or_default()
            .push([e["startNodeId"].as_str()?, e["endNodeId"].as_str()?]);
    }
    let count = pairs.len();
    if count == 0 {
        return None;
    }
    let nodes: HashMap<_, _> = graph["nodes"]
        .as_array()?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let point = |id: &str| {
        let p = &nodes.get(id)?["position"];
        Some((p["x"].as_f64()?, p["y"].as_f64()?))
    };
    let mut circles = String::new();
    let radius = width.max(height) * 0.005;
    let mut corners = 0;
    for arms in pairs.values() {
        let (x, y) = match arms.as_slice() {
            // A return ends at a split in the through-panel. A straight
            // seam spans two separate, equally significant material tips.
            [[a, b]] => {
                if let Some(id) = [*a, *b]
                    .into_iter()
                    .find(|id| nodes.get(id).is_some_and(|n| n["degree"] == 3))
                {
                    corners += 1;
                    point(id)?
                } else {
                    let ((x, y), (u, v)) = (point(a)?, point(b)?);
                    ((x + u) * 0.5, (y + v) * 0.5)
                }
            }
            [first, second] => {
                corners += 1;
                point(first.iter().find(|id| second.contains(id))?)?
            }
            _ => return None,
        };
        let _ = write!(
            circles,
            r#"<circle cx="{x}" cy="{y}" r="{radius}" vector-effect="non-scaling-stroke"/>"#
        );
    }
    let straight = count - corners;
    let noun = if count == 1 { "joint" } else { "joints" };
    Some(ReviewLayer {
        summary: format!(
            r#"<input type="checkbox" id="show-joints" autocomplete="off"><label for="show-joints">Show {count} panel {noun}</label><p class="legend">{straight} straight · {corners} at corners. Purple rings mark assembly connections. Gaps remain open in the material export.</p>"#
        ),
        overlay: format!(
            r##"<svg class="panel-joints" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" fill="none" stroke="#a31676" stroke-width="2" role="img" aria-label="Panel joint positions">{circles}</svg>"##
        ),
        panels: true,
    })
}

#[cfg(test)]
mod tests {
    use super::super::review_layer;
    use serde_json::json;

    #[test]
    fn panel_review_counts_owners_and_marks_the_actual_graph_points() {
        let node = |id: &str, x: f64, degree: u8| json!({"id":id,"position":{"x":x,"y":10},"degree":degree});
        let link = |a: &str, b: &str, owners: [&str; 2]| {
            json!({"connectionKind":"PanelJoint", "contributesWallMaterial":false,
               "startNodeId":a,"endNodeId":b,"materialWallIds":owners})
        };
        let mut page = json!({"wallGraph":{
            "nodes":[node("a",5.,2),node("b",7.,2),node("c",15.,2),node("d",17.,3),
                     node("e",21.,2),node("f",23.,2),node("g",25.,2)],
            "edges":[link("a","b",["P","Q"]),link("d","c",["A","B"]),
                     link("e","f",["Y","Z"]),link("f","g",["Z","Y"]),
                     {"connectionKind":"DoorThreshold"}]
        }});
        let layer = review_layer(&page, 90., 45.);
        assert!(layer.panels);
        assert!(layer.summary.contains("Show 3 panel joints"));
        assert!(layer.summary.contains("1 straight · 2 at corners"));
        assert!(!layer.summary.contains("checked"));
        assert!(layer.overlay.contains("viewBox=\"0 0 90 45\""));
        assert_eq!(layer.overlay.matches("<circle ").count(), 3);
        for x in [6, 17, 23] {
            assert!(layer.overlay.contains(&format!("cx=\"{x}\" cy=\"10\"")));
        }
        assert!(!layer.overlay.contains("<path"));

        page["wallGraph"]["edges"]
            .as_array_mut()
            .unwrap()
            .truncate(1);
        assert!(
            review_layer(&page, 90., 45.)
                .summary
                .contains("Show 1 panel joint</label>")
        );
        page["wallGraph"]["edges"][0]["connectionKind"] = json!("MaterialContact");
        let plain = review_layer(&page, 90., 45.);
        assert!(!plain.panels && plain.summary.is_empty() && plain.overlay.is_empty());
    }
}
