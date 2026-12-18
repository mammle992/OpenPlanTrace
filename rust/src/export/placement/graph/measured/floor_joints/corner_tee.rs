//! Split an existing material return at a layered partition. The return
//! may have an intermediate bend between the two physical wall ends.
//! A physical T can bypass that bend only with a fully supported bearing
//! patch connecting the third terminal directly to the common hub.
use super::*;
use crate::placement::WallReason;

fn intersection(stem: Arm, a: Point, b: Point) -> Option<Point> {
    let along = stem.dir;
    let cross = (b - a).cross(along);
    let w = stem.wall.thickness;
    if cross.abs() < w * 0.5
        || a.distance(b) > 2. * w
        || (b - a).dot(along).abs() <= roundoff(stem.wall)
    {
        return None;
    }
    let k = (stem.tip - a).cross(along) / cross;
    let hub = a + (b - a) * k;
    let depth = (stem.tip - hub).dot(along);
    ((0.2..=0.8).contains(&k) && depth > 0. && depth <= w).then_some(hub)
}

pub(super) fn attach<'a>(
    g: &mut Graph<'a>,
    page: &'a PageScan,
    arms: &[Arm<'a>],
    links: &[(Point, Point, &'a ConnectionEdge)],
    incident: &HashMap<Key, Vec<usize>>,
    cells: &[Cell<'a>],
    partners: &HashMap<&str, &str>,
    portals: &[[Point; 2]],
    replaced: &mut HashSet<&'a str>,
) {
    let decisions: HashMap<_, _> = page
        .placement_decisions
        .iter()
        .flatten()
        .map(|d| (d.wall_id.as_str(), d))
        .collect();
    let at: HashMap<_, _> = arms.iter().map(|&a| (point_key(a.tip), a)).collect();
    let mut budget = 1_000_000usize;
    for &stem in arms {
        if g.vertices[stem.at].degree != 1 || incident.contains_key(&point_key(stem.tip)) {
            continue;
        }
        let Some(d) = decisions
            .get(stem.wall.id.as_str())
            .filter(|d| d.reason == WallReason::PaintedWallLayersBetweenFaces)
        else {
            continue;
        };
        let Some(left) = budget.checked_sub(links.len()) else {
            return;
        };
        budget = left;
        let mut hits = links.iter().enumerate().filter_map(|(i, &(a, b, e))| {
            if e.kind != ConnectionKind::MaterialContact
                || !e.opening_ids.is_empty()
                || e.wall_ids.len() != 2
                || replaced.contains(e.id.as_str())
            {
                return None;
            }
            Some((i, a, b, e, intersection(stem, a, b)?))
        });
        let Some((index, a, b, e, hub)) = hits.next() else {
            continue;
        };
        if hits.next().is_some() || g.at.contains_key(&point_key(hub)) {
            continue;
        }
        let (turn, tip) = match (at.get(&point_key(a)), at.get(&point_key(b))) {
            (Some(&left), None) => (b, left),
            (None, Some(&right)) => (a, right),
            _ => continue,
        };
        let Some(&[i, j]) = incident.get(&point_key(turn)).map(Vec::as_slice) else {
            continue;
        };
        let (x, y, leg) = links[if i == index { j } else { i }];
        let Some(&other) = at.get(&point_key(if x == turn { y } else { x })) else {
            continue;
        };
        if leg.kind != e.kind
            || leg.wall_ids != e.wall_ids
            || replaced.contains(leg.id.as_str())
            || !leg.opening_ids.is_empty()
            || g.at.contains_key(&point_key(turn))
            || tip.at == other.at
            || [tip, other].iter().any(|arm| {
                g.vertices[arm.at].degree != 1
                    || !e.wall_ids.contains(&arm.wall.id)
                    || incident.get(&point_key(arm.tip)).map(Vec::len) != Some(1)
                    || !decisions
                        .get(arm.wall.id.as_str())
                        .is_some_and(|d| d.reason == WallReason::SourceBoundedStaggeredPaintedCore)
            })
            || stem.dir.dot(tip.dir).abs() > 1e-9
            || stem.dir.dot(other.dir) > -1. + 1e-10
            || (turn - other.tip).cross(tip.dir).abs() > roundoff(other.wall)
            || turn.distance(other.tip) > other.wall.thickness
        {
            continue;
        }
        let Some(left) = budget.checked_sub(3 * cells.len() + 2 * (portals.len() + arms.len()))
        else {
            return;
        };
        budget = left;
        let eps = roundoff(stem.wall);
        let n = Point::new(-stem.dir.y, stem.dir.x);
        let side = n * (stem.wall.thickness * 0.5);
        let offset = hub - other.tip;
        let reach = offset.dot(other.dir);
        let rise = offset.dot(tip.dir);
        if reach <= eps || reach > stem.wall.thickness || rise <= eps || rise > stem.wall.thickness
        {
            continue;
        }
        let crosses = |p: &[[Point; 2]]| {
            intersects_aperture(
                p,
                (stem.tip + hub) * 0.5,
                stem.dir,
                n,
                stem.tip.distance(hub) * 0.5 + eps,
                stem.wall.thickness * 0.5 + eps,
            ) || intersects_aperture(
                p,
                (hub + other.tip) * 0.5,
                other.dir,
                tip.dir,
                reach * 0.5 + eps,
                rise * 0.5 + eps,
            )
        };
        if crosses(portals)
            || arms.iter().any(|a| {
                a.wall.id != stem.wall.id
                    && !e.wall_ids.contains(&a.wall.id)
                    && crosses(&[[a.wall.start, a.wall.end]])
            })
        {
            continue;
        }
        let Some(mut proof) = cover(cells, stem.tip - side, stem.tip + side, hub - side, eps)
        else {
            continue;
        };
        let Some(foot) = cover(
            cells,
            other.tip,
            other.tip + other.dir * reach,
            other.tip + tip.dir * rise,
            eps,
        ) else {
            continue;
        };
        proof.extend(foot);
        let Some(entry) = cores::entrance(
            cells,
            stem.wall,
            stem.tip,
            stem.dir,
            eps,
            &d.support_source_ids,
        ) else {
            continue;
        };
        proof.extend(entry);
        for i in 0..proof.len() {
            if let Some(&other) = partners.get(proof[i]) {
                proof.push(other);
            }
        }
        if !e.source_ids.iter().any(|id| proof.contains(&id.as_str())) {
            continue;
        }
        proof.extend(e.source_ids.iter().map(String::as_str));
        proof.extend(leg.source_ids.iter().map(String::as_str));
        seams::hub(
            g,
            hub,
            [stem, tip, other],
            &format!("partition-crossing:{}", e.id),
            proof,
        );
        replaced.insert(e.id.as_str());
        replaced.insert(leg.id.as_str());
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::tests::fixture;
    use super::*;

    #[test]
    fn replace_both_legs_only_across_a_complete_bearing_patch() {
        let p = Point::new;
        let cut = p(10., 10.);
        let tall = p(14., 8.);
        let thin = p(12., 13.);
        let bend = p(12., 12.);
        let mut page = fixture(&[
            ("stem", cut, p(1., 10.)),
            ("high", tall, p(14., 1.)),
            ("low", thin, p(22., 13.)),
        ]);
        for d in page.placement_decisions.iter_mut().flatten() {
            d.reason = if d.wall_id == "stem" {
                WallReason::PaintedWallLayersBetweenFaces
            } else {
                WallReason::SourceBoundedStaggeredPaintedCore
            };
        }
        let edge = |id: &str| ConnectionEdge {
            id: id.into(),
            start_node_id: String::new(),
            end_node_id: String::new(),
            kind: ConnectionKind::MaterialContact,
            wall_ids: vec!["high".into(), "low".into()],
            opening_ids: vec![],
            source_ids: vec!["panel".into()],
            evidence: String::new(),
            contributes_wall_material: true,
            adds_wall_material: false,
            requires_review: true,
        };
        let leg = edge("leg");
        let diagonal = edge("diagonal");
        let links = [(thin, bend, &leg), (bend, tall, &diagonal)];
        let incident = HashMap::from([
            (point_key(thin), vec![0]),
            (point_key(bend), vec![0, 1]),
            (point_key(tall), vec![1]),
        ]);
        let project = |gap: f64, heel: f64, portals: &[[Point; 2]]| {
            let mut g = Graph::default();
            let arms: Vec<_> = page
                .walls
                .iter()
                .map(|w| {
                    let at = g.node(w.start);
                    let far = g.node(w.end);
                    g.run(at, far, &w.id, &[]);
                    Arm {
                        tip: w.start,
                        at,
                        dir: (w.end - w.start).unit(),
                        wall: w,
                    }
                })
                .collect();
            let cells = [
                (
                    "heel",
                    [
                        p(12. + heel, 12.),
                        p(18., 12.),
                        p(18., 14.),
                        p(12. + heel, 14.),
                    ],
                ),
                ("src-stem", [p(1., 8.), p(10., 8.), p(10., 12.), p(1., 12.)]),
                (
                    "panel",
                    [p(10. + gap, 8.), p(16., 8.), p(16., 12.), p(10. + gap, 12.)],
                ),
            ];
            let mut replaced = HashSet::new();
            attach(
                &mut g,
                &page,
                &arms,
                &links,
                &incident,
                &cells,
                &HashMap::new(),
                portals,
                &mut replaced,
            );
            (g.finish(), replaced)
        };
        let (graph, ids) = project(0., 0., &[]);
        assert_eq!(ids, HashSet::from(["diagonal", "leg"]));
        let rows = graph["edges"].as_array().unwrap();
        assert_eq!(rows.len(), 6);
        for leg in &rows[3..] {
            assert_eq!(leg["connectionKind"], "SourceBackedPartitionT");
            assert_eq!(leg["contributesWallMaterial"], false);
            assert_eq!(leg["endNodeId"], rows[3]["endNodeId"]);
        }
        assert!(
            graph["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["position"] == json!(p(13., 10.)) && v["degree"] == 3)
        );
        assert!(project(1e-7, 0., &[]).1.is_empty());
        assert!(project(0., 1e-7, &[]).1.is_empty());
        assert!(project(0., 0., &[[p(11., 7.), p(11., 9.)]]).1.is_empty());
    }
}
