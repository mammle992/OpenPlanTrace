//! Join only the actual solid endpoints of independently proved corner
//! arms. Merge contacts sharing a measured hub before editing the graph,
//! so a T never becomes an elbow plus a coincident or dangling edge.
use super::{Graph, PageScan, json, point_key};
use crate::placement::framed_corners::{Contact, contacts};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn attach<'a>(g: &mut Graph<'a>, page: &'a PageScan, closure: bool, v70: bool) {
    connect(
        g,
        if v70 && closure {
            crate::placement::framed_corners::contacts_v70(page)
        } else if closure {
            crate::placement::framed_corners::contacts_v69(page)
        } else {
            contacts(page)
        },
    )
}

fn connect<'a>(g: &mut Graph<'a>, contacts: Vec<Contact<'a>>) {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for c in contacts {
        groups.entry(point_key(c.elbow)).or_default().push(c);
    }
    for (i, (key, group)) in groups.into_iter().enumerate() {
        if g.at.contains_key(&key) {
            continue;
        }
        let hub = group[0].elbow;
        let mut tips = BTreeMap::new();
        let mut sources = BTreeSet::new();
        let mut valid = true;
        for c in group {
            if c.sources.is_empty() {
                valid = false;
                break;
            }
            sources.extend(c.sources);
            for (tip, id) in c.ends.into_iter().zip(c.walls) {
                let Some(&v) = g.at.get(&point_key(tip)) else {
                    valid = false;
                    break;
                };
                if !g.solids.contains(&(id, v))
                    || g.vertices[v].degree != 1
                    || tips.insert(id, v).is_some_and(|other| other != v)
                {
                    valid = false;
                    break;
                }
            }
        }
        if !valid || !(2..=3).contains(&tips.len()) {
            continue;
        }
        let walls = tips.keys().copied().collect::<Vec<_>>();
        let vertices = tips.values().copied().collect::<Vec<_>>();
        if vertices.iter().enumerate().any(|(i, &a)| {
            vertices[..i]
                .iter()
                .any(|&b| a == b || g.linked.contains(&(a.min(b), a.max(b))))
        }) {
            continue;
        }
        let kind = if walls.len() == 3 {
            "SourceBackedPartitionT"
        } else {
            "SourceBackedLiningContact"
        };
        let page = g.page;
        let center = g.node(hub);
        for v in vertices {
            if let Some(row) = g.link(v, center, &[]) {
                row["connectionId"] = json!(format!("p{}:framed-corner:{}", page, i + 1));
                row["connectionKind"] = json!(kind);
                row["materialWallIds"] = json!(walls);
                row["sourceIds"] = json!(sources);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;
    fn at(x: f64, y: f64) -> Point {
        Point::new(x + 10., y + 10.)
    }
    fn fixture() -> (Graph<'static>, Vec<Contact<'static>>) {
        let mut g = Graph::default();
        for (id, x, y) in [("left", -1., 0.), ("right", 1., 0.), ("stem", 0., 1.)] {
            let tip = g.node(at(x, y));
            let outer = g.node(at(x * 7., y * 7.));
            g.run(outer, tip, id, &[]);
        }
        let contacts = vec![
            Contact {
                ends: [at(-1., 0.), at(0., 1.)],
                elbow: at(0., 0.),
                walls: ["left", "stem"],
                sources: vec!["c", "b"],
            },
            Contact {
                ends: [at(1., 0.), at(0., 1.)],
                elbow: at(0., 0.),
                walls: ["right", "stem"],
                sources: vec!["a", "b"],
            },
        ];
        (g, contacts)
    }

    #[test]
    fn tee_is_one_hub_without_extra_material_or_a_triangle() {
        let (mut g, contacts) = fixture();
        connect(&mut g, contacts);
        assert_eq!(g.vertices.len(), 7);
        assert_eq!(g.vertices[6].degree, 3);
        assert_eq!(g.edges.len(), 6);
        for edge in &g.edges[3..] {
            assert_eq!(edge["materialWallIds"], json!(["left", "right", "stem"]));
            assert_eq!(edge["sourceIds"], json!(["a", "b", "c"]));
            assert_eq!(edge["contributesWallMaterial"], false);
            assert_eq!(edge["openingIds"], json!([]));
            assert_eq!(edge["connectionKind"], "SourceBackedPartitionT");
        }
        let (mut other, mut contacts) = fixture();
        contacts.reverse();
        connect(&mut other, contacts);
        assert_eq!(g.edges, other.edges);
    }

    #[test]
    fn no_partial_hub_for_crossing_portal_missing_body_or_wrong_terminal() {
        for i in 0..4 {
            let (mut g, mut contacts) = fixture();
            match i {
                0 => {
                    let left = g.at[&point_key(contacts[0].ends[0])];
                    let right = g.at[&point_key(contacts[1].ends[0])];
                    g.link(left, right, &["window"]);
                }
                1 => {
                    let right = g.at[&point_key(contacts[1].ends[0])];
                    assert!(g.solids.remove(&("right", right)));
                }
                2 => {
                    contacts[1].ends[0].x += 0.0001;
                }
                _ => {
                    contacts[1].sources.clear();
                }
            }
            let before = g.edges.clone();
            connect(&mut g, contacts);
            assert_eq!(g.edges, before);
            assert_eq!(g.vertices.len(), 6);
        }
    }
}
