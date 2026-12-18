//! Resolve a measured frame onto the ends of two *placed* bodies. Keep the
//! observation and the placement interval separate. Neither is a solid.
use super::{bearing_junctions, insulated_returns::Passage};
use crate::{
    model::{Opening, OpeningEvidence, OpeningKind, PageScan, Point, Wall},
    placement::{WallReason, WallStatus, stroked::CornerJoint},
    windows::rough_glazing::rectangles_overlap,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

mod jambs;

#[derive(Clone, Copy)]
struct End<'a> {
    w: &'a Wall,
    at: Point,
    away: Point,
    reason: WallReason,
    proof: &'a [String],
}

fn point(p: &Value) -> Option<Point> {
    Some(Point::new(p["x"].as_f64()?, p["y"].as_f64()?))
}

fn caps<'a>(page: &'a PageScan, barriers: &[Value]) -> Vec<End<'a>> {
    let index: HashMap<_, _> = barriers
        .iter()
        .filter_map(|b| Some((b["wallId"].as_str()?, b)))
        .collect();
    let mut ends = vec![];
    for (w, d) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if d.status != WallStatus::Ready
            || w.id != d.wall_id
            || w.curve.is_some()
            || !matches!(
                d.reason,
                WallReason::SourceBoundedFramedStock
                    | WallReason::SourceBoundedStudReturn
                    | WallReason::SourceBoundedCompositeStock
            )
        {
            continue;
        }
        let Some(b) = index.get(w.id.as_str()) else {
            continue;
        };
        let Some([span]) = b["spans"].as_array().map(Vec::as_slice) else {
            continue;
        };
        if !span["curve"].is_null()
            || b["thickness"].as_f64() != Some(w.thickness)
            || point(&span["start"]) != Some(w.start)
            || point(&span["end"]) != Some(w.end)
        {
            continue;
        }
        for (at, other) in [(w.start, w.end), (w.end, w.start)] {
            ends.push(End {
                w,
                at,
                away: (other - at).unit(),
                reason: d.reason,
                proof: &d.support_source_ids,
            });
        }
    }
    ends
}

fn terminal<'a>(
    ends: &[End<'a>],
    o: &Opening,
    host: &Wall,
    tip: Point,
    away: Point,
    sources: &HashMap<&str, &crate::model::Primitive>,
    confirmed_jambs: bool,
) -> Option<End<'a>> {
    let mut matches = ends.iter().copied().filter(|e| {
        let t = e.w.thickness;
        let d = e.at - tip;
        let gap = d.dot(away);
        if t <= 0.
            || e.away.dot(away) < 0.999999
            || gap < -0.001 * t
            || d.cross(away).abs() > 0.005 * t
        {
            return false;
        }
        if confirmed_jambs
            && o.evidence == OpeningEvidence::ExplicitWindowFrame
            && (gap > 0.0125 * t || host.source_ids.len() == 3)
        {
            return gap >= -1e-6 && gap <= 0.02 * t && jambs::window_end(*e, o, host, sources);
        }
        if gap > 0.0125 * t {
            return false;
        }
        if o.evidence == OpeningEvidence::WallGapSwing {
            // Both complete flanks were derived from the same measured
            // swing. A nearby window return cannot stand in for a jamb.
            let [swing] = o.swing_observations.as_slice() else {
                return false;
            };
            e.reason == WallReason::SourceBoundedFramedStock
                && crate::placement::frame_piers::is_stock(e.w)
                && d.norm() <= 1e-6
                && e.proof.contains(&swing.arc_source_id)
                && !swing.open_leaf_source_ids.is_empty()
                && swing
                    .open_leaf_source_ids
                    .iter()
                    .all(|id| e.proof.contains(id))
                && e.w
                    .source_ids
                    .iter()
                    .filter(|id| o.source_ids.contains(id))
                    .count()
                    >= 2
        } else if e.reason == WallReason::SourceBoundedCompositeStock {
            o.evidence == OpeningEvidence::CompositeWindowFrame
                && d.norm() <= 1e-6
                && e.w.source_ids.iter().any(|id| o.source_ids.contains(id))
        } else {
            // Both wall faces of the observed host must be present in
            // each physical flank. This excludes a neighbouring assembly.
            o.evidence == OpeningEvidence::ExplicitWindowFrame
                && host.source_ids.len() == 2
                && (gap >= -1e-6
                    || crate::openings::cased_studs::at_casing(o, sources, e.at, e.away))
                && host.source_ids.iter().all(|id| e.w.source_ids.contains(id))
        }
    });
    let end = matches.next()?;
    matches.next().is_none().then_some(end)
}

fn strip(a: Point, b: Point, t: f64) -> [Point; 4] {
    let dir = (b - a).unit();
    let offset = Point::new(-dir.y, dir.x) * (0.5 * t);
    [a + offset, b + offset, b - offset, a - offset]
}

fn lane(a: End, b: End) -> Option<[Point; 4]> {
    let width = a.w.thickness.max(b.w.thickness);
    let axis = (b.at - a.at).unit();
    if a.w.id == b.w.id
        || (a.w.thickness - b.w.thickness).abs() > 0.01 * width
        || a.at.distance(b.at) < 1.5 * width
        || a.away.dot(axis) > -0.999999
        || b.away.dot(axis) < 0.999999
    {
        return None;
    }
    Some(strip(a.at, b.at, width))
}

// A bypass door has no swing to anchor a host. Both placed flanks must
// end exactly on their own wall cap and cite the corresponding stud cap.
// The common full-width obstruction and competing-host checks still apply.
fn bypass_lane<'a>(o: &Opening, ends: &[End<'a>]) -> Option<(End<'a>, End<'a>, [Point; 4])> {
    if o.evidence != OpeningEvidence::CappedBypassDoor
        || o.operation != "Sliding"
        || o.source_ids.len() != 6
        || !o.swing_observations.is_empty()
        || !o.host_wall_ids.is_empty()
        || o.hinge.is_some()
    {
        return None;
    }
    let axis = (o.end - o.start).unit();
    let matching = |i: usize, at: Point, away: Point| {
        let mut found = ends
            .iter()
            .copied()
            .filter(|e| e.at.distance(at) <= 1e-6 && e.away.dot(away) > 0.999999);
        let e = found.next()?;
        (found.next().is_none()
            && matches!(
                e.reason,
                WallReason::SourceBoundedStudReturn | WallReason::SourceBoundedFramedStock
            )
            && e.proof.contains(&o.source_ids[i])
            && e.proof.contains(&o.source_ids[i + 2]))
        .then_some(e)
    };
    let a = matching(0, o.start, axis * -1.)?;
    let b = matching(1, o.end, axis)?;
    Some((a, b, lane(a, b)?))
}

pub(super) fn attach<'a>(
    page: &'a PageScan,
    signed: bool,
    confirmed_jambs: bool,
    barriers: &[Value],
    corners: &[CornerJoint],
    rows: &mut [Value],
) -> Vec<Passage<'a>> {
    let hinge = |o: &Opening| {
        signed
            && o.kind == OpeningKind::Door
            && (o.evidence == OpeningEvidence::WallGapSwing
                || confirmed_jambs && o.evidence == OpeningEvidence::CappedLayeredSwing)
    };
    let sliding = |o: &Opening| {
        confirmed_jambs
            && o.kind == OpeningKind::Door
            && o.evidence == OpeningEvidence::CappedBypassDoor
    };
    if !page.openings.iter().any(|o| {
        hinge(o)
            || sliding(o)
            || matches!(
                o.evidence,
                OpeningEvidence::CompositeWindowFrame | OpeningEvidence::ExplicitWindowFrame
            )
    }) {
        return vec![];
    }
    let ends = caps(page, barriers);
    if ends.len() < 2 {
        return vec![];
    }
    let Some((solids, _)) = bearing_junctions::footprints(barriers, corners) else {
        return vec![];
    };
    let sources: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let walls: HashMap<_, _> = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    let index: HashMap<_, _> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, v)| Some((v["id"].as_str()?, i)))
        .collect();
    // Another opening may have moved onto its final axis since observation.
    // Check these thresholds as well as the native frame and pane geometry.
    let Some(thresholds) = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let p = row.get("placementThreshold").unwrap_or(row);
            Some((i, strip(point(&p["start"])?, point(&p["end"])?, 2e-6)))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return vec![];
    };
    let mut work = 2_000_000usize;
    let mut verified = vec![];
    for o in &page.openings {
        if o.kind != OpeningKind::Window && !hinge(o) && !sliding(o) {
            continue;
        }
        let Some(&i) = index.get(o.id.as_str()) else {
            continue;
        };
        let row = &rows[i];
        if row.get("placementThreshold").is_some()
            || !row["placementHostWallIds"]
                .as_array()
                .is_some_and(Vec::is_empty)
            || point(&row["start"]) != Some(o.start)
            || point(&row["end"]) != Some(o.end)
        {
            continue;
        }
        let host = walls.get(o.host_wall_id.as_str()).copied();
        if hinge(o) || sliding(o) {
            if o.source_ids.len() > 16
                || (o.evidence == OpeningEvidence::WallGapSwing
                    && (host.is_none()
                        || o.host_wall_ids.len() != 2
                        || !crate::openings::layered_swing::measured_leaf(o, &sources)))
                || !crate::openings::validate_swing_sources(o, &sources)
            {
                continue;
            }
        } else if host.is_none_or(|w| {
            o.evidence != OpeningEvidence::CompositeWindowFrame
                && !crate::openings::cased_studs::measured(o, &sources, w)
        }) {
            continue;
        }
        let Some(left) = work.checked_sub(
            2 * ends.len()
                + solids.len()
                + thresholds.len()
                + page.openings.len()
                + page.window_panes.len() * 2,
        ) else {
            return vec![];
        };
        work = left;
        let original = |confirmed| {
            let w = host?;
            let axis = (o.end - o.start).unit();
            let a = terminal(&ends, o, w, o.start, axis * (-1.), &sources, confirmed)?;
            let b = terminal(&ends, o, w, o.end, axis, &sources, confirmed)?;
            let gap = if confirmed {
                jambs::window_lane(a, b, o, w, &sources)?
            } else {
                lane(a, b)?
            };
            Some((a, b, gap))
        };
        let Some((a, b, gap)) = original(false).or_else(|| {
            if sliding(o) {
                bypass_lane(o, &ends)
            } else if confirmed_jambs && hinge(o) {
                jambs::measured(o, &ends, &sources)
            } else if confirmed_jambs && o.evidence == OpeningEvidence::ExplicitWindowFrame {
                original(true)
            } else {
                None
            }
        }) else {
            continue;
        };
        let own: HashSet<_> = page
            .window_panes
            .iter()
            .filter(|p| p.frame_opening_id == o.id)
            .map(|p| p.observation.id.as_str())
            .collect();
        if solids.iter().any(|m| rectangles_overlap(gap, m.outline))
            || thresholds
                .iter()
                .any(|&(j, body)| i != j && rectangles_overlap(gap, body))
            || page.opening_evidence().any(|other| {
                other.id != o.id
                    && !own.contains(other.id.as_str())
                    && rectangles_overlap(gap, strip(other.start, other.end, 2e-6))
            })
        {
            continue;
        }
        verified.push((
            i,
            Passage {
                id: &o.id,
                hosts: [&a.w.id, &b.w.id],
                ends: [a.at, b.at],
            },
        ));
    }
    // Conflict on either terminal with another opening means neither
    // association is unambiguous. Never privilege iteration order.
    let mut counts = HashMap::new();
    for (_, p) in &verified {
        for end in p.ends {
            *counts.entry(crate::placement::point_key(end)).or_insert(0) += 1;
        }
    }
    verified
        .into_iter()
        .filter_map(|(i, p)| {
            if p.ends
                .iter()
                .any(|&v| counts[&crate::placement::point_key(v)] != 1)
            {
                return None;
            }
            rows[i]["placementHostWallIds"] = json!(p.hosts);
            rows[i]["placementThreshold"] = json!({"start":p.ends[0],"end":p.ends[1]});
            Some(p)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> (PageScan, Vec<Value>, Vec<Value>) {
        let (mut page, mut decisions) =
            crate::placement::adaptive_faces::face_fixture(0., 1., false);
        let (_, mut wall, mut o) = crate::openings::physical_jambs::tests::fixture();
        o.kind = OpeningKind::Window;
        o.evidence = OpeningEvidence::CompositeWindowFrame;
        o.id = "window".into();
        o.start = Point::new(100., 45.);
        o.end = Point::new(100., 70.);
        o.source_ids = wall.source_ids.clone();
        wall.end = o.start;
        let mut other = wall.clone();
        other.id = "second".into();
        other.start = o.end;
        other.end = Point::new(100., 105.);
        page.walls = vec![wall, other];
        let mut d = decisions.pop().unwrap();
        d.status = WallStatus::Ready;
        d.reason = WallReason::SourceBoundedCompositeStock;
        page.placement_decisions = Some(
            page.walls
                .iter()
                .map(|w| {
                    let mut r = d.clone();
                    r.wall_id = w.id.clone();
                    r
                })
                .collect(),
        );
        let barriers=page.walls.iter().map(|w|json!({"wallId":w.id,"thickness":w.thickness,"spans":[{"start":w.start,"end":w.end}]})).collect::<Vec<_>>();
        let rows = vec![json!({"id":o.id,"start":o.start,"end":o.end,"placementHostWallIds":[]})];
        page.openings = vec![o];
        (page, barriers, rows)
    }

    #[test]
    fn sliding_lane_needs_both_caps_at_each_unique_physical_terminal() {
        let (mut page, bars, _) = fixture();
        let o = &mut page.openings[0];
        o.kind = OpeningKind::Door;
        o.operation = "Sliding".into();
        o.evidence = OpeningEvidence::CappedBypassDoor;
        o.host_wall_id.clear();
        o.host_wall_ids.clear();
        o.hinge = None;
        o.swing_observations.clear();
        o.source_ids = (0..6).map(|n| format!("pen-{n}")).collect();
        for (i, d) in page
            .placement_decisions
            .as_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            d.reason = if i == 0 {
                WallReason::SourceBoundedStudReturn
            } else {
                WallReason::SourceBoundedFramedStock
            };
            d.support_source_ids = vec![o.source_ids[i].clone(), o.source_ids[i + 2].clone()];
        }
        let mut o = o.clone();
        let mut ends = caps(&page, &bars);
        assert!(bypass_lane(&o, &ends).is_some());
        o.source_ids.swap(2, 3);
        assert!(bypass_lane(&o, &ends).is_none());
        o.source_ids.swap(2, 3);
        o.end.y -= 0.01;
        assert!(bypass_lane(&o, &ends).is_none());
        o.end.y += 0.01;
        let copy = ends.iter().find(|e| e.at == o.start).copied().unwrap();
        ends.push(copy);
        assert!(bypass_lane(&o, &ends).is_none());
    }
    #[test]
    fn only_two_final_ends_can_host_a_clear_window() {
        let (page, mut barriers, mut rows) = fixture();
        barriers.reverse();
        let proof = attach(&page, true, true, &barriers, &[], &mut rows);
        assert_eq!(proof.len(), 1);
        assert_eq!(proof[0].hosts, ["observed wall", "second"]);
        assert_eq!(rows[0]["placementThreshold"]["start"], rows[0]["start"]);
        assert_eq!(rows[0]["placementThreshold"]["end"], rows[0]["end"]);
        assert!(attach(&page, true, true, &barriers, &[], &mut rows).is_empty());
    }
    #[test]
    fn corrected_adjacent_threshold_can_veto_a_clear_observation() {
        let (mut page, barriers, mut rows) = fixture();
        let mut other = page.openings[0].clone();
        other.id = "nearby".into();
        other.start = Point::new(106., 53.);
        other.end = Point::new(106., 60.);
        rows.push(json!({"id":other.id,"start":other.start,"end":other.end,
           "placementThreshold":{"start":{"x":104.,"y":53.},"end":{"x":104.,"y":60.}}}));
        page.openings.push(other);
        assert!(attach(&page, true, true, &barriers, &[], &mut rows).is_empty());
        rows[1]
            .as_object_mut()
            .unwrap()
            .remove("placementThreshold");
        assert_eq!(
            attach(&page, true, true, &barriers, &[], &mut rows).len(),
            1
        );
    }
    #[test]
    fn reject_trimming_intrusions_and_unrelated_facings() {
        for bad in 0..7 {
            let (mut page, mut barriers, mut rows) = fixture();
            match bad {
            0=>{barriers.pop();},
            1=>barriers[0]["spans"][0]["end"]["y"]=json!(44.99),
            2=>page.walls[1].source_ids=vec!["unrelated".into()],
            3=>barriers.push(json!({"wallId":"post","thickness":1.,"spans":[{"start":{"x":96.,"y":55.},"end":{"x":96.,"y":60.}}]})),
            4=>{let mut door=page.openings[0].clone();door.id="door".into();door.kind=OpeningKind::Door;
                door.start=Point::new(90.,53.);door.end=Point::new(110.,53.);page.openings.push(door);},
            5=>{page.placement_decisions.as_mut().unwrap()[0].status=WallStatus::Review;},
            _=>{let mut d=page.placement_decisions.as_ref().unwrap()[0].clone();d.wall_id="duplicate".into();
                page.placement_decisions.as_mut().unwrap().push(d);
                let mut w=page.walls[0].clone();w.id="duplicate".into();page.walls.push(w);
                let mut b=barriers[0].clone();b["wallId"]=json!("duplicate");barriers.push(b);}
        }
            let old = rows.clone();
            assert!(
                attach(&page, true, true, &barriers, &[], &mut rows).is_empty(),
                "{bad}"
            );
            assert_eq!(rows, old);
        }
    }
}
