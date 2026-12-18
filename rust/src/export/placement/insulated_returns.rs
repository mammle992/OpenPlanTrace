//! Carry a signed physical cut onto the exact axis shared by its solid
//! flanks. Nothing in this module adds, trims or shifts wall material.
use super::*;
use crate::{
    model::{OpeningEvidence, OpeningKind, Point},
    placement::{roundoff, stroked::CornerJoint, structural_faces::split::is_stock},
    windows::rough_glazing::rectangles_overlap,
};

pub(crate) struct Passage<'a> {
    pub(crate) id: &'a str,
    pub(crate) hosts: [&'a str; 2],
    pub(crate) ends: [Point; 2],
}

fn terminals(o: &Opening, left: &Wall, right: &Wall) -> Option<[Point; 2]> {
    let axis = (o.end - o.start).unit();
    let eps = roundoff(left).max(roundoff(right));
    let width = left.thickness;
    if left.curve.is_some()
        || right.curve.is_some()
        || width <= eps
        || (width - right.thickness).abs() > eps
    {
        return None;
    }
    let station = |p: Point| (p - o.start).dot(axis);
    let span = o.start.distance(o.end);
    let arm = |w: &Wall| {
        let mut q = [w.start, w.end];
        q.sort_by(|a, b| station(*a).total_cmp(&station(*b)));
        q
    };
    let [l, a] = arm(left);
    let [b, r] = arm(right);
    if station(a).abs() > eps
        || (station(b) - span).abs() > eps
        || station(l) >= -eps
        || station(r) <= span + eps
        || axis.cross(a - o.start).abs() > 0.2 * width
        || [l, b, r].iter().any(|p| axis.cross(*p - a).abs() > eps)
    {
        return None;
    }
    Some([a, b])
}

pub(super) fn attach<'a>(
    page: &'a PageScan,
    barriers: &[Value],
    corners: &[CornerJoint],
    rows: &mut [Value],
    structural_contacts: bool,
) -> Vec<Passage<'a>> {
    use crate::openings::signed_short_swing::returns::is_return;
    let mut painted = page
        .openings
        .iter()
        .enumerate()
        .filter(|(_, o)| {
            structural_contacts
                && is_return(&o.id)
                && o.kind == OpeningKind::Door
                && o.evidence == OpeningEvidence::WallGapSwing
                && o.host_wall_ids.len() == 2
        })
        .peekable();
    let mut pairs = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, d)| {
            is_stock(w)
                && d.status == WallStatus::Ready
                && d.reason == WallReason::SourceBoundedInsulatedPartition
                && d.opening_ids.len() == 1
                && d.support_wall_ids.len() == 1
        })
        .peekable();
    if pairs.peek().is_none() && painted.peek().is_none() {
        return vec![];
    }
    let Some((materials, ranges)) = bearing_junctions::footprints(barriers, corners) else {
        return vec![];
    };
    let hosts: HashMap<_, _> = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    let index: HashMap<_, _> = page
        .openings
        .iter()
        .enumerate()
        .map(|(i, o)| (o.id.as_str(), i))
        .collect();
    let mut found = vec![];
    let mut work = 2_000_000usize;
    let insulated = pairs.filter_map(|(w, d)| {
        let Some(&i) = index.get(d.opening_ids[0].as_str()) else {
            return None;
        };
        let o = &page.openings[i];
        let row = &rows[i];
        if o.kind != OpeningKind::Door
            || o.evidence != OpeningEvidence::FiniteJambSwing
            || !o.physical_jambs.as_ref().is_some_and(|j| j.revision == 3)
            || row.get("placementThreshold").is_some()
            || !row["placementHostWallIds"]
                .as_array()
                .is_some_and(Vec::is_empty)
        {
            return None;
        }
        let other = *hosts.get(d.support_wall_ids[0].as_str())?;
        let pair = if w.start.distance(o.start) < w.start.distance(o.end) {
            [w, other]
        } else {
            [other, w]
        };
        Some((o, pair))
    });
    // A signed swing observed between two newly available bodies has
    // unambiguous nominal hosts. Publish them only after the final solids
    // pass the same exact terminal and clear-lane checks as an insulated cut.
    let mut candidates: Vec<_> = insulated.collect();
    for (i, o) in painted {
        if rows[i].get("placementThreshold").is_some() {
            continue;
        }
        rows[i]["placementHostWallIds"] = json!([]);
        if let [Some(&left), Some(&right)] = [0, 1].map(|j| hosts.get(o.host_wall_ids[j].as_str()))
        {
            candidates.push((o, [left, right]));
        }
    }
    for (o, [left, right]) in candidates {
        let Some([a, b]) = terminals(o, left, right) else {
            continue;
        };
        let visible = [(left, a), (right, b)].into_iter().all(|(w, p)| {
            let Some((_, range)) = ranges.get(w.id.as_str()) else {
                return false;
            };
            materials[range.clone()].iter().any(|m| {
                let [a, b, c, d] = m.outline;
                [(a + d) * 0.5, (b + c) * 0.5]
                    .iter()
                    .any(|q| q.distance(p) <= roundoff(w))
            })
        });
        if !visible {
            continue;
        }
        let Some(rem) = work.checked_sub(materials.len() + page.openings.len()) else {
            return vec![];
        };
        work = rem;
        let axis = (b - a).unit();
        let n = Point::new(-axis.y, axis.x) * (left.thickness * 0.5);
        let lane = [a + n, b + n, b - n, a - n];
        if materials
            .iter()
            .any(|m| rectangles_overlap(lane, m.outline))
            || page.opening_evidence().any(|x| {
                let u = (x.end - x.start).unit();
                let v = Point::new(-u.y, u.x) * 1e-6;
                x.id != o.id
                    && rectangles_overlap(lane, [x.start + v, x.end + v, x.end - v, x.start - v])
            })
        {
            continue;
        }
        found.push(Passage {
            id: o.id.as_str(),
            hosts: [left.id.as_str(), right.id.as_str()],
            ends: [a, b],
        });
    }
    for item in &found {
        let row = &mut rows[index[item.id]];
        row["placementHostWallIds"] = json!(item.hosts);
        row["placementThreshold"] = json!({"start":item.ends[0],"end":item.ends[1]});
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_jambs_must_coincide_with_the_physical_cut() {
        let (_, mut left, mut o) = crate::openings::physical_jambs::tests::fixture();
        o.start = Point::new(95., 60.);
        o.end = Point::new(140., 60.);
        left.start = Point::new(95., 60.5);
        left.end = Point::new(80., 60.5);
        let mut right = left.clone();
        right.start = Point::new(140., 60.5);
        right.end = Point::new(190., 60.5);
        assert_eq!(
            terminals(&o, &left, &right),
            Some([left.start, right.start])
        );
        right.start.x -= 0.01;
        assert!(terminals(&o, &left, &right).is_none());
        right.start.x += 0.01;
        left.end.y += 0.01;
        assert!(terminals(&o, &left, &right).is_none());
    }
}
