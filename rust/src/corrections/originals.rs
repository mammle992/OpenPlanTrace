//! Transfer source labels and measured floor outlines only when the same
//! bounded face survives the edit. Room numbering and walk origins can change.
use super::{Result, identify, items, point};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

type Ring = Vec<(u64, u64)>;

fn ring(row: &Value) -> Option<Ring> {
    let mut vertices = Vec::new();
    for p in items(&row["polygon"]) {
        let p = point(p).ok()?;
        if !p.finite() {
            return None;
        }
        vertices.push((p.x.to_bits(), p.y.to_bits()));
    }
    if vertices.len() < 3 {
        return None;
    }
    // Both face walks use positive winding. Canonicalize only the starting
    // vertex; a displaced or newly subdivided edge invalidates this proof.
    let i = vertices.iter().enumerate().min_by_key(|(_, p)| **p)?.0;
    vertices.rotate_left(i);
    Some(vertices)
}

fn stable(a: &Value, b: &Value, changed: &HashSet<String>) -> bool {
    // The placement and the correction exporters both emit sorted ID sets.
    a.is_array()
        && a == b
        && items(a)
            .iter()
            .all(|v| v.as_str().is_some_and(|id| !changed.contains(id)))
}

/// A free return (stair guard, short partition, etc.) is safe to leave
/// inside a known face only if both the enclosing walk and that return
/// were already present. Never excuse a newly broken interior divider.
#[derive(Default)]
pub(super) struct Prior<'a> {
    faces: BTreeMap<Ring, Option<&'a Value>>,
    voids: Vec<&'a Value>,
    material: HashSet<(&'a str, [(u64, u64); 2])>,
    thresholds: HashSet<(&'a str, [(u64, u64); 2])>,
}

fn ends(a: crate::model::Point, b: crate::model::Point) -> [(u64, u64); 2] {
    let mut pair = [
        (a.x.to_bits(), a.y.to_bits()),
        (b.x.to_bits(), b.y.to_bits()),
    ];
    pair.sort_unstable();
    pair
}

impl<'a> Prior<'a> {
    pub(super) fn read(
        src: &'a Value,
        changed: &HashSet<String>,
        portals: &HashSet<String>,
    ) -> Self {
        let mut prior = Self::default();
        let source = &src["placementRoomReconstruction"];
        for old in items(&source["rooms"]) {
            if !stable(&old["wallIds"], &old["wallIds"], changed) {
                continue;
            }
            if let Some(key) = ring(old) {
                prior
                    .faces
                    .entry(key)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(old));
            }
        }
        prior.voids.extend(
            items(&source["uncertainBoundaries"])
                .iter()
                .filter(|r| r["reason"] == "PossibleVoid"),
        );
        let graph = &src["wallGraph"];
        let nodes: BTreeMap<_, _> = items(&graph["nodes"])
            .iter()
            .filter_map(|n| Some((n["id"].as_str()?, point(&n["position"]).ok()?)))
            .collect();
        for edge in items(&graph["edges"]) {
            let Some(&a) = edge["startNodeId"].as_str().and_then(|id| nodes.get(id)) else {
                continue;
            };
            let Some(&b) = edge["endNodeId"].as_str().and_then(|id| nodes.get(id)) else {
                continue;
            };
            if edge["contributesWallMaterial"] == true {
                for id in items(&edge["wallIds"]).iter().filter_map(Value::as_str) {
                    if !changed.contains(id) {
                        prior.material.insert((id, ends(a, b)));
                    }
                }
            } else if edge["contributesWallMaterial"] == false {
                for id in items(&edge["openingIds"]).iter().filter_map(Value::as_str) {
                    if !portals.contains(id) {
                        prior.thresholds.insert((id, ends(a, b)));
                    }
                }
            }
        }
        prior
    }

    pub(super) fn existing(&self, row: &Value) -> bool {
        ring(row)
            .and_then(|key| self.faces.get(&key))
            .and_then(|v| *v)
            .is_some_and(|old| old["wallIds"] == row["wallIds"])
    }

    pub(super) fn unchanged(
        &self,
        id: &str,
        a: crate::model::Point,
        b: crate::model::Point,
    ) -> bool {
        self.material.contains(&(id, ends(a, b)))
    }

    pub(super) fn possible_void(&self, row: &Value) -> bool {
        self.voids
            .iter()
            .any(|v| v["wallIds"] == row["wallIds"] && v["openingIds"] == row["openingIds"])
    }

    pub(super) fn same_threshold(
        &self,
        id: &str,
        a: crate::model::Point,
        b: crate::model::Point,
    ) -> bool {
        self.thresholds.contains(&(id, ends(a, b)))
    }
}

pub(super) fn retain(
    src: &Value,
    reconstruction: &mut Value,
    changed: &HashSet<String>,
    portals: &HashSet<String>,
    manual_scale: Option<f64>,
) -> Result<()> {
    let source = &src["placementRoomReconstruction"];
    let mut candidates = BTreeMap::new();
    for old in items(&source["rooms"]) {
        if let Some(key) = ring(old) {
            candidates
                .entry(key)
                .and_modify(|v| *v = None)
                .or_insert(Some(old));
        }
    }
    let mut floors = BTreeMap::new();
    for floor in items(&source["sourceNetAreas"]) {
        if let Some(id) = floor["id"].as_str() {
            floors
                .entry(id)
                .and_modify(|v| *v = None)
                .or_insert(Some(floor));
        }
    }
    let mut retained = Vec::new();
    let rooms = reconstruction["rooms"]
        .as_array_mut()
        .ok_or("Missing corrected rooms")?;
    for room in rooms {
        let Some(key) = ring(room) else { continue };
        let Some(Some(old)) = candidates.remove(&key) else {
            continue;
        };
        if !stable(&room["wallIds"], &old["wallIds"], changed)
            || !stable(&room["openingIds"], &old["openingIds"], portals)
        {
            continue;
        }
        for field in [
            "label",
            "labelSourceId",
            "labelBasis",
            "areaSourceIds",
            "printedAreaSquareMeters",
        ] {
            if let Some(v) = old.get(field) {
                room[field] = v.clone();
            }
        }
        room["sourceRoomId"] = json!(identify(old, "id")?);
        let Some(net) = old["netAreaId"].as_str() else {
            continue;
        };
        let Some(Some(original)) = floors.remove(net) else {
            continue;
        };
        if original["roomId"] != old["id"] {
            continue;
        }
        let mut floor = original.clone();
        floor["roomId"] = room["id"].clone();
        if let Some(mm) = manual_scale {
            let area = floor["areaDrawingUnitsSquared"]
                .as_f64()
                .ok_or("Missing source floor area")?
                * (mm / 1000.).powi(2);
            if !area.is_finite() || area <= 0. {
                return Err("Invalid scaled source floor area".into());
            }
            floor["netAreaSquareMeters"] = json!(area);
            super::manual_basis(&mut floor, mm);
            super::manual_basis(room, mm);
        }
        room["netAreaId"] = json!(net);
        if let Some(area) = floor.get("netAreaSquareMeters") {
            room["netAreaSquareMeters"] = area.clone();
        }
        retained.push(floor);
    }
    if !retained.is_empty() {
        reconstruction["sourceNetAreas"] = Value::Array(retained);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;

    #[test]
    fn preserve_only_unmodified_unique_faces_and_rekey_their_floor_evidence() {
        let pts = [Point::new(0., 0.), Point::new(2., 0.), Point::new(1., 1.)];
        let old = json!({"id":"old","wallIds":["a","b"],"openingIds":["door"],"polygon":pts,
            "label":"Hall","printedAreaSquareMeters":1.4,"netAreaId":"floor"});
        let mut source = json!({"placementRoomReconstruction":{"rooms":[old],
            "sourceNetAreas":[{"id":"floor","roomId":"old","areaDrawingUnitsSquared":0.8,
                "netAreaSquareMeters":1.4,"millimetersPerDrawingUnit":1300.,"scaleSourceIds":["text"],
                "scaleBasis":"NativeArchitecturalDimensions","scaleDimensionCount":4}]}});
        let fresh = json!({"rooms":[{"id":"new","wallIds":["a","b"],"openingIds":["door"],
            "polygon":[pts[1],pts[2],pts[0]]}]});
        let empty = HashSet::new();
        let mut copy = fresh.clone();
        retain(&source, &mut copy, &empty, &empty, Some(2000.)).unwrap();
        assert_eq!(copy["rooms"][0]["label"], "Hall");
        assert_eq!(copy["rooms"][0]["printedAreaSquareMeters"], 1.4);
        assert_eq!(copy["rooms"][0]["netAreaSquareMeters"], 3.2);
        assert_eq!(copy["sourceNetAreas"][0]["roomId"], "new");
        assert_eq!(copy["sourceNetAreas"][0]["scaleSourceIds"], json!([]));
        assert_eq!(copy["sourceNetAreas"][0]["scaleBasis"], "ManualReview");
        assert!(
            copy["sourceNetAreas"][0]
                .get("scaleDimensionCount")
                .is_none()
        );
        for (walls, portals) in [
            (HashSet::from(["a".into()]), HashSet::new()),
            (HashSet::new(), HashSet::from(["door".into()])),
        ] {
            let mut copy = fresh.clone();
            retain(&source, &mut copy, &walls, &portals, None).unwrap();
            assert_eq!(copy, fresh);
        }
        let mut moved = fresh.clone();
        moved["rooms"][0]["polygon"][0]["x"] = json!(2.0000001);
        retain(&source, &mut moved, &empty, &empty, None).unwrap();
        assert!(moved["rooms"][0].get("label").is_none());
        source["placementRoomReconstruction"]["rooms"] = json!([old, old]);
        let mut copy = fresh.clone();
        retain(&source, &mut copy, &empty, &empty, None).unwrap();
        assert_eq!(copy, fresh);
    }
}
