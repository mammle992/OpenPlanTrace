//! A human-edited derivative is deliberately separate from a measured scan.
//! Replay a bounded log against the canonical placement, never against a
//! previous rendering. This lets undo restore exact source cuts and evidence.
use crate::{
    export::material_view,
    model::{OpeningKind, Point, Scan},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

mod clipping;
mod originals;
mod rooms;
use rooms::{Kind, Line};

pub const MAX_EDITS: usize = 256;
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Side {
    Start,
    End,
}

#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Edit {
    AddWall {
        start: Point,
        end: Point,
        thickness: f64,
    },
    EditWall {
        id: String,
        start: Point,
        end: Point,
        thickness: f64,
    },
    RemoveWall {
        id: String,
    },
    Connect {
        id: String,
        side: Side,
        target: String,
        target_side: Side,
    },
    AddOpening {
        start: Point,
        end: Point,
        kind: OpeningKind,
    },
    EditOpening {
        id: String,
        start: Point,
        end: Point,
        kind: OpeningKind,
    },
    RemoveOpening {
        id: String,
    },
    SetScale {
        units_to_millimeters: f64,
    },
}
fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn point(v: &Value) -> Result<Point> {
    Point::deserialize(v).map_err(|_| "Invalid page coordinate".into())
}
fn identify<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .ok_or_else(|| format!("Missing {key}"))
}
fn index(list: &[Value], key: &str, id: &str) -> Result<usize> {
    let mut found = list.iter().enumerate().filter(|(_, v)| v[key] == id);
    let i = found
        .next()
        .ok_or_else(|| format!("Unknown {key} on selected page"))?
        .0;
    if found.next().is_some() {
        return Err("Ambiguous feature".into());
    }
    Ok(i)
}
fn tip(wall: &Value, side: Side) -> Result<(usize, &'static str)> {
    let len = items(&wall["spans"]).len();
    if len == 0 {
        return Err("Wall has no endpoints".into());
    }
    Ok(match side {
        Side::Start => (0, "start"),
        Side::End => (len - 1, "end"),
    })
}
fn straight(w: &Value) -> Result<()> {
    if items(&w["spans"]).iter().any(|s| !s["curve"].is_null()) {
        return Err("Remove the curve explicitly before replacing it with straight stock".into());
    }
    Ok(())
}
fn validate_pair(a: Point, b: Point, width: f64, height: f64) -> Result<()> {
    if [a, b]
        .iter()
        .any(|p| !p.finite() || p.x < 0. || p.y < 0. || p.x > width || p.y > height)
        || a.distance(b) <= 1e-7
    {
        return Err("Choose two distinct points within the page".into());
    }
    Ok(())
}

struct Sheet {
    number: u32,
    width: f64,
    height: f64,
    walls: Vec<Value>,
    openings: Vec<Value>,
    changed: HashSet<String>,
    portals: HashSet<String>,
    scale: Option<f64>,
}

// The source polygon and the printed area are still evidence. After an
// override the measured area no longer uses the scanner's scale proof.
fn manual_basis(row: &mut Value, mm: f64) {
    row["millimetersPerDrawingUnit"] = json!(mm);
    row["scaleBasis"] = json!("ManualReview");
    row["scaleSourceIds"] = json!([]);
    if let Some(data) = row.as_object_mut() {
        data.remove("scaleDimensionCount");
    }
}

impl Sheet {
    fn apply(&mut self, n: usize, op: Edit) -> Result<()> {
        match op {
            Edit::SetScale {
                units_to_millimeters: k,
            } => {
                if !k.is_finite() || !(1e-9..=1e9).contains(&k) {
                    return Err("Scale is outside the supported range".into());
                }
                self.scale = Some(k);
            }
            Edit::RemoveWall { id } => {
                self.walls.remove(index(&self.walls, "wallId", &id)?);
                self.changed.insert(id);
            }
            Edit::RemoveOpening { id } => {
                self.openings.remove(index(&self.openings, "id", &id)?);
                self.portals.insert(id);
            }
            Edit::Connect {
                id,
                side,
                target,
                target_side,
            } => {
                if id == target {
                    return Err("Choose a different target wall".into());
                }
                let other = &self.walls[index(&self.walls, "wallId", &target)?];
                let (k, key) = tip(other, target_side)?;
                let dest = point(&other["spans"][k][key])?;
                let i = index(&self.walls, "wallId", &id)?;
                let wall = &mut self.walls[i];
                straight(wall)?;
                let (j, key) = tip(wall, side)?;
                let s = &mut wall["spans"][j];
                s[key] = json!(dest);
                validate_pair(
                    point(&s["start"])?,
                    point(&s["end"])?,
                    self.width,
                    self.height,
                )?;
                wall["manual"] = json!(true);
                self.changed.insert(id);
            }
            Edit::AddWall {
                start,
                end,
                thickness,
            }
            | Edit::EditWall {
                start,
                end,
                thickness,
                ..
            } => {
                validate_pair(start, end, self.width, self.height)?;
                if !thickness.is_finite()
                    || thickness <= 1e-7
                    || thickness > self.width.max(self.height)
                {
                    return Err("Choose a positive thickness in drawing units".into());
                }
                let (id, i) = if let Edit::EditWall { id, .. } = op {
                    let i = index(&self.walls, "wallId", &id)?;
                    straight(&self.walls[i])?;
                    (id, Some(i))
                } else {
                    (format!("manual:p{}:wall:{n}", self.number), None)
                };
                let w = json!({"wallId":id,"manual":true,"requiresReview":false,
                    "thickness":thickness,"thicknessKnown":true,"sourceIds":[],
                    "spans":[{"start":start,"end":end,"curve":null}]});
                if let Some(i) = i {
                    self.walls[i] = w;
                } else {
                    self.walls.push(w);
                }
                self.changed.insert(id);
            }
            Edit::AddOpening { start, end, kind }
            | Edit::EditOpening {
                start, end, kind, ..
            } => {
                validate_pair(start, end, self.width, self.height)?;
                let (id, i) = if let Edit::EditOpening { id, .. } = op {
                    let i = index(&self.openings, "id", &id)?;
                    (id, Some(i))
                } else {
                    (format!("manual:p{}:opening:{n}", self.number), None)
                };
                let o = json!({"id":id,"page":self.number,"manual":true,"kind":kind,"start":start,"end":end,
                    "placementThreshold":{"start":start,"end":end},"sourceIds":[],"requiresReview":true,"placementHostWallIds":[]});
                if let Some(i) = i {
                    self.openings[i] = o;
                } else {
                    self.openings.push(o);
                }
                self.portals.insert(id);
            }
        }
        Ok(())
    }

    fn finish(mut self, src: &Value, check_seats: bool) -> Result<Value> {
        let mut out = json!({"pageNumber":self.number,"width":self.width,"height":self.height,
            "readyForUnattendedPlacement":false,"requiresReview":true,
            "unitsToMillimeters":src["unitsToMillimeters"],"scaleSource":src["scaleSource"]});
        if let Some(scale) = self.scale {
            out["unitsToMillimeters"] = json!(scale);
            out["scaleSource"] = json!("ManualReview");
        }
        let mut corners = items(&src["cornerJunctions"]).to_vec();
        if self.changed.is_empty() && self.portals.is_empty() {
            out["wallGraph"] = src["wallGraph"].clone();
            out["placementRoomReconstruction"] = src["placementRoomReconstruction"].clone();
            if !out["placementRoomReconstruction"].is_object() {
                out["placementRoomReconstruction"] =
                    json!({"rooms":[],"requiresReview":true,"status":"NoResolvedRooms"});
            }
            if let Some(k) = self.scale {
                let r = &mut out["placementRoomReconstruction"];
                let mut net = std::collections::BTreeMap::new();
                let m2 = |row: &Value| -> Result<Value> {
                    let area = row["areaDrawingUnitsSquared"]
                        .as_f64()
                        .ok_or("Missing room area")?
                        * (k / 1000.).powi(2);
                    if !area.is_finite() {
                        return Err("Invalid room area".into());
                    }
                    Ok(json!(area))
                };
                if let Some(areas) = r.get_mut("sourceNetAreas").and_then(Value::as_array_mut) {
                    for a in areas {
                        let area = m2(a)?;
                        net.insert(identify(a, "id")?.to_string(), area.clone());
                        a["netAreaSquareMeters"] = area;
                        manual_basis(a, k);
                    }
                }
                if let Some(rooms) = r.get_mut("rooms").and_then(Value::as_array_mut) {
                    for room in rooms {
                        room["areaSquareMeters"] = m2(room)?;
                        if room.get("axisAreaSquareMeters").is_some() {
                            room["axisAreaSquareMeters"] = m2(room)?;
                        }
                        manual_basis(room, k);
                        if let Some(area) = room["netAreaId"].as_str().and_then(|id| net.get(id)) {
                            room["netAreaSquareMeters"] = area.clone();
                        } else if let Some(obj) = room.as_object_mut() {
                            obj.remove("netAreaSquareMeters");
                        }
                    }
                }
            }
        } else {
            let supports = self.clip(check_seats)?;
            let obsolete = |v: &Value| v.as_str().is_some_and(|id| self.changed.contains(id));
            corners.retain(|c| {
                items(&c["wallIds"]).iter().all(|w| {
                    !obsolete(w)
                        || (c["materialAdded"] != false
                            && w.as_str().is_some_and(|id| {
                                supports.intact.contains(id) || supports.seated(id, c)
                            }))
                })
            });
            for w in &mut self.walls {
                let changed = obsolete(&w["wallId"]);
                for k in ["materialLayers", "junctionMaterial"] {
                    if let Some(parts) = w.get_mut(k).and_then(Value::as_array_mut) {
                        parts.retain(|p| {
                            !changed
                                && !obsolete(&p["observedWallId"])
                                && !obsolete(&p["touchingWallId"])
                        });
                    }
                }
                if changed {
                    w["sourceIds"] = json!([]);
                    w["manual"] = json!(true);
                }
            }
            for o in &mut self.openings {
                if items(&o["placementHostWallIds"]).iter().any(obsolete)
                    || items(&o["hostWallIds"]).iter().any(obsolete)
                    || obsolete(&o["hostWallId"])
                {
                    for k in ["hostWallId", "hostWallIds", "placementHostWallIds"] {
                        o.as_object_mut().unwrap().remove(k);
                    }
                    o["requiresReview"] = json!(true);
                }
            }
            self.check_solids(&corners)?;
            let lines = self.lines_with_corners(src, &corners, &supports)?;
            let prior = originals::Prior::read(src, &self.changed, &self.portals);
            let (graph, mut rooms) = rooms::reconstruct_with_source(
                self.number,
                &lines,
                out["unitsToMillimeters"].as_f64(),
                &prior,
            )?;
            originals::retain(src, &mut rooms, &self.changed, &self.portals, self.scale)?;
            out["wallGraph"] = graph;
            out["placementRoomReconstruction"] = rooms;
            out["warnings"] = json!([
                "Check edited joins, original cuts and boundary areas. Curves, unknown widths and panel gaps do not prove room closure."
            ]);
        }
        out["barriers"] = Value::Array(self.walls);
        out["openings"] = Value::Array(self.openings);
        out["cornerJunctions"] = Value::Array(corners);
        Ok(out)
    }

    #[cfg(test)]
    fn lines(&self, src: &Value) -> Result<Vec<Line>> {
        self.lines_with_corners(src, &[], &clipping::Supports::default())
    }
    fn lines_with_corners(
        &self,
        src: &Value,
        corners: &[Value],
        supports: &clipping::Supports,
    ) -> Result<Vec<Line>> {
        let turns: BTreeMap<_, _> = corners
            .iter()
            .filter_map(|c| Some((c["id"].as_str()?, items(&c["wallIds"]))))
            .collect();
        let mut terminals = BTreeMap::new();
        let mut result = vec![];
        let mut stable = HashSet::new();
        for w in &self.walls {
            let id = identify(w, "wallId")?;
            let t = w["thickness"].as_f64().unwrap_or_default();
            if t <= 0. || straight(w).is_err() {
                continue;
            }
            if !self.changed.contains(id) {
                stable.insert(id);
            } else if supports.intact.contains(id) {
                let spans = items(&w["spans"]);
                if let (Some(first), Some(last)) = (spans.first(), spans.last()) {
                    terminals.insert(id, ([point(&first["start"])?, point(&last["end"])?], t));
                }
            }
            for span in items(&w["spans"]) {
                result.push(Line {
                    id: id.into(),
                    start: point(&span["start"])?,
                    end: point(&span["end"])?,
                    thickness: t,
                    kind: Kind::Wall,
                });
            }
        }
        let graph = &src["wallGraph"];
        let nodes: BTreeMap<_, _> = items(&graph["nodes"])
            .iter()
            .filter_map(|n| Some((n["id"].as_str()?, point(&n["position"]).ok()?)))
            .collect();
        // Keep the scanner's measured graph thresholds. An unhosted
        // symbol on an unchanged page is not a new boundary after editing.
        let mut openings = BTreeMap::new();
        for o in &self.openings {
            let l = threshold(o)?;
            if self.portals.contains(&l.id) {
                result.push(l);
            } else {
                openings.insert(l.id.clone(), l);
            }
        }
        let mut joints = vec![];
        let mut jambs = HashSet::new();
        for e in items(&graph["edges"]) {
            if e["contributesWallMaterial"] != false || !e["curve"].is_null() {
                continue;
            }
            let Some(&a) = e["startNodeId"].as_str().and_then(|s| nodes.get(s)) else {
                continue;
            };
            let Some(&b) = e["endNodeId"].as_str().and_then(|s| nodes.get(s)) else {
                continue;
            };
            if a == b {
                continue;
            }
            let refs = items(&e["materialWallIds"]);
            // Measured material elbows are emitted as two junctionId legs.
            // An interior cut may retain an old leg only on an unchanged
            // terminal, and only while the other owner also survives.
            if let Some(turn) = e["junctionId"].as_str() {
                if let Some(owners) = turns.get(turn)
                    && let [wall] = refs
                    && owners.contains(wall)
                    && let Some(id) = wall.as_str()
                    && items(&e["openingIds"]).is_empty()
                    && (stable.contains(id)
                        || supports.has_tip(id, a, b)
                        || terminals
                            .get(id)
                            .is_some_and(|(ends, _)| ends.contains(&a) || ends.contains(&b)))
                {
                    result.push(Line {
                        id: turn.into(),
                        start: a,
                        end: b,
                        thickness: 0.,
                        kind: Kind::Joint,
                    });
                }
                continue;
            }
            // Some source bends carry a pair of owner IDs instead of a
            // junctionId. Both legs must remain within the preserved end
            // zone of each cut owner. Longer paths lose their support.
            let supported = |w: &Value| {
                w.as_str().is_some_and(|id| {
                    stable.contains(id)
                        || (e["connectionKind"] == "MeasuredCorner"
                            && items(&e["openingIds"]).is_empty()
                            && terminals.get(id).is_some_and(|(ends, t)| {
                                ends.iter().any(|p| p.distance(a).max(p.distance(b)) < *t)
                            }))
                })
            };
            if refs.is_empty() || !refs.iter().all(supported) {
                // An edited jamb invalidates the scanner's support. Only let
                // the corrected graph recover it by direct endpoint contact.
                if let [oid] = items(&e["openingIds"])
                    && let Some(l) = oid.as_str().and_then(|s| openings.remove(s))
                {
                    result.push(l);
                }
                continue;
            }
            let Some(kind) = e["connectionKind"].as_str() else {
                continue;
            };
            if let [oid] = items(&e["openingIds"]) {
                let Some(id) = oid.as_str() else { continue };
                let Some(l) = openings.get(id) else { continue };
                let role = match (kind, l.kind) {
                    ("DoorThreshold", Kind::Door) => Kind::SourceDoor,
                    ("WindowThreshold", Kind::Window) => Kind::SourceWindow,
                    _ => continue,
                };
                result.push(Line {
                    id: id.into(),
                    start: a,
                    end: b,
                    thickness: 0.,
                    kind: role,
                });
                jambs.extend([identify(e, "startNodeId")?, identify(e, "endNodeId")?]);
            } else if items(&e["openingIds"]).is_empty()
                && matches!(
                    kind,
                    "MeasuredCorner"
                        | "MaterialContact"
                        | "OpeningJambContact"
                        | "SourceBackedPartitionT"
                        | "SourceBackedLiningContact"
                        | "SourceBackedPaintContact"
                        | "BearingStockContact"
                        | "PocketJambContact"
                        | "LayerTurn"
                )
            {
                joints.push((e, a, b, kind));
            }
        }
        for (e, a, b, kind) in joints {
            if kind == "OpeningJambContact"
                && !jambs.contains(identify(e, "startNodeId")?)
                && !jambs.contains(identify(e, "endNodeId")?)
            {
                continue;
            }
            let role = if kind == "PocketJambContact" {
                Kind::PocketJoint
            } else {
                Kind::Joint
            };
            result.push(Line {
                id: identify(e, "connectionId")?.into(),
                start: a,
                end: b,
                thickness: 0.,
                kind: role,
            });
        }
        Ok(result)
    }
}
fn threshold(o: &Value) -> Result<Line> {
    let t = o
        .get("placementThreshold")
        .filter(|v| v.is_object())
        .unwrap_or(o);
    Ok(Line {
        id: identify(o, "id")?.into(),
        start: point(&t["start"])?,
        end: point(&t["end"])?,
        thickness: 0.,
        kind: match o["kind"].as_str() {
            Some("Door") => Kind::Door,
            Some("Window") => Kind::Window,
            _ => return Err("Unknown opening type".into()),
        },
    })
}

/// Accept a placement derived from a validated scan. Do not load saved output
/// as a placement. Reapply its operations and compare the entire derivative.
pub fn apply(placement: &Value, edits: &[Value]) -> Result<Value> {
    apply_for_scan(placement, edits, crate::model::CURRENT_NATIVE_SCAN)
}

/// Use the validated source scan's revision when replaying a saved review.
/// Placement v3 alone cannot distinguish the original corner retention rules.
pub fn apply_for_scan(placement: &Value, edits: &[Value], schema: &str) -> Result<Value> {
    let revision =
        crate::model::native_scan_revision(schema).ok_or("Unsupported native scan revision")?;
    if edits.len() > MAX_EDITS {
        return Err("Too many edits".into());
    }
    if placement["schemaVersion"] != "openplantrace.rust.placement.v3"
        || items(&placement["pages"]).is_empty()
    {
        return Err("A current placement is required for editing".into());
    }
    let mut groups = BTreeMap::<u32, Vec<_>>::new();
    for (i, raw) in edits.iter().enumerate() {
        let mut command = raw.clone();
        let n = command
            .as_object_mut()
            .and_then(|o| o.remove("page"))
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or("Missing edit page")?;
        for key in ["start", "end"] {
            if command
                .get(key)
                .is_some_and(|p| p.as_object().is_none_or(|obj| obj.len() != 2))
            {
                return Err("Use just x and y for points".into());
            }
        }
        let op = serde_json::from_value::<Edit>(command)
            .map_err(|e| format!("Invalid correction {}: {e}", i + 1))?;
        groups.entry(n).or_default().push((i + 1, op));
    }
    let mut pages = vec![];
    let mut seen = HashSet::new();
    for p in items(&placement["pages"]) {
        let number = u32::deserialize(&p["pageNumber"]).map_err(|_| "Invalid page number")?;
        if !seen.insert(number) {
            return Err("Duplicate page number".into());
        }
        let mut sheet = Sheet {
            number,
            width: p["width"].as_f64().ok_or("Missing width")?,
            height: p["height"].as_f64().ok_or("Missing height")?,
            walls: p["barriers"].as_array().ok_or("Missing barriers")?.clone(),
            openings: p["openings"].as_array().ok_or("Missing openings")?.clone(),
            changed: HashSet::new(),
            portals: HashSet::new(),
            scale: None,
        };
        for (n, op) in groups.remove(&number).unwrap_or_default() {
            sheet.apply(n, op)?;
        }
        pages.push(sheet.finish(p, revision >= 85)?);
    }
    if !groups.is_empty() {
        return Err("No such page".into());
    }
    struct Sink(Sha256);
    impl std::io::Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.update(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut hash = Sink(Sha256::new());
    serde_json::to_writer(&mut hash, placement).map_err(|e| e.to_string())?;
    Ok(
        json!({"schemaVersion":"openplantrace.reviewed.v1","sourcePlacementSha256":hash.0.finalize().iter().map(|b|format!("{b:02x}")).collect::<String>(),
        "requiresReview":true,"readyForUnattendedPlacement":false,"edits":edits,"pages":pages}),
    )
}

/// Project the freshly replayed derivative for the viewer, without changing
/// scan evidence, native placement or unattended-placement status.
pub fn material_view(scan: &Scan, reviewed: &Value) -> Result<material_view::MaterialView> {
    if reviewed["schemaVersion"] != "openplantrace.reviewed.v1"
        || reviewed["readyForUnattendedPlacement"] != false
    {
        return Err("Expected a manual review copy".into());
    }
    material_view::project_corrected(scan, reviewed)
}
