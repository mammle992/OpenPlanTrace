//! A measured floor can end at a pair of placed wall faces whose axes
//! stop short of the corner. Require the entire intervening quadrant to
//! be tiled by visible wall paint. The floor alone never creates a link.
use super::super::assembly::{apertures, intersects_aperture};
use super::*;
use crate::{model::LayerKind, placement::painted_rectangle};

mod cavity;
mod cores;
mod corner_tee;
mod mitres;
mod seams;
mod through;
pub(super) use cores::cores;
pub(super) use through::through;

type Cell<'a> = (&'a str, [Point; 4]);

fn cover<'a>(
    patch: &[Cell<'a>],
    origin: Point,
    tip: Point,
    mate: Point,
    eps: f64,
) -> Option<Vec<&'a str>> {
    let w = origin.distance(tip);
    let h = origin.distance(mate);
    let x = (tip - origin).unit();
    let y = (mate - origin).unit();
    if w <= eps || h <= eps || x.dot(y).abs() > 1e-8 {
        return None;
    }
    let mut spans = Vec::new();
    let mut events = vec![0., w];
    for &(id, cell) in patch {
        let bounds = |u: Point| {
            cell.into_iter()
                .map(|p| (p - origin).dot(u))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                })
        };
        let (l, r) = bounds(x);
        if l >= w - eps || r <= eps {
            continue;
        }
        let (a, b) = bounds(y);
        if a >= h - eps || b <= eps {
            continue;
        }
        if !cell.iter().all(|p| {
            let u = (*p - origin).dot(x);
            let v = (*p - origin).dot(y);
            ((u - l).abs() <= eps || (u - r).abs() <= eps)
                && ((v - a).abs() <= eps || (v - b).abs() <= eps)
        }) {
            continue;
        }
        if spans.len() >= 32 {
            return None;
        }
        spans.push((l, r, a, b, id));
        events.extend([l.max(0.), r.min(w)]);
    }
    spans.sort_unstable_by(|a, b| a.2.total_cmp(&b.2).then(a.4.cmp(b.4)));
    events.sort_unstable_by(f64::total_cmp);
    let mut ids = BTreeSet::new();
    for win in events.windows(2) {
        if win[1] - win[0] <= eps {
            continue;
        }
        let mut top = 0.;
        for &(l, r, a, b, id) in &spans {
            if l > win[0] + eps || r < win[1] - eps || b <= top {
                continue;
            }
            if a > top + eps {
                return None;
            }
            top = b;
            ids.insert(id);
        }
        if top < h - eps {
            return None;
        }
    }
    (!ids.is_empty()).then(|| ids.into_iter().collect())
}

#[derive(Clone, Copy)]
struct Arm<'a> {
    wall: &'a Wall,
    at: usize,
    tip: Point,
    dir: Point,
}

fn incident<'a>(
    arms: &[Arm<'a>],
    p: Point,
    along: Point,
    across: Point,
    core: bool,
) -> Option<Arm<'a>> {
    let mut found = None;
    for &a in arms {
        let delta = p - a.tip;
        let eps = roundoff(a.wall);
        let depth = delta.dot(across);
        let reach = if core { a.wall.thickness * 0.15 } else { 0. };
        if a.dir.dot(along) > 1. - 1e-12
            && (-eps..=reach + eps).contains(&delta.dot(along))
            && depth >= a.wall.thickness * 0.5 - eps
            && depth <= a.wall.thickness * 0.65 + eps
            && found.replace(a).is_some()
        {
            return None;
        }
    }
    found
}

pub(super) fn attach<'a>(
    g: &mut Graph<'a>,
    page: &'a PageScan,
    walls: &HashMap<&str, &'a Wall>,
    links: &[(Point, Point, &'a ConnectionEdge)],
    floor_seams: bool,
    structural_contacts: bool,
) -> HashSet<&'a str> {
    let mut replaced = HashSet::new();
    let Some(paint) = &page.placement_paint_ids else {
        return replaced;
    };
    if !page
        .room_annotations
        .iter()
        .any(|t| t.floor_footprint.is_some())
    {
        return replaced;
    }
    let visible: HashSet<_> = paint.iter().collect();
    let mut cells: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            if visible.contains(&p.id)
                && p.layer.as_deref().is_some_and(crate::layers::is_named_wall)
                && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall)
            {
                Some((p.id.as_str(), painted_rectangle(&p.shape)?))
            } else {
                None
            }
        })
        .collect();
    let mut arms = Vec::new();
    for &wall in walls.values() {
        if wall.curve.is_some() || wall.thickness <= 0. {
            continue;
        }
        for (tip, other) in [(wall.start, wall.end), (wall.end, wall.start)] {
            let Some(&at) = g.at.get(&point_key(tip)) else {
                continue;
            };
            if g.vertices[at].degree == 1 && g.solids.contains(&(wall.id.as_str(), at)) {
                arms.push(Arm {
                    wall,
                    at,
                    tip,
                    dir: (other - tip).unit(),
                });
            }
        }
    }
    let mut incident_links = HashMap::<Key, Vec<usize>>::new();
    for (i, &(a, b, _)) in links.iter().enumerate() {
        for p in [a, b] {
            incident_links.entry(point_key(p)).or_default().push(i);
        }
    }
    let portals = apertures(page);
    let mut partners = HashMap::new();
    if floor_seams {
        partners = seams::split_cells(page, &mut cells);
        arms.sort_unstable_by_key(|arm| arm.at);
        mitres::attach(
            g,
            page,
            &arms,
            links,
            &incident_links,
            &portals,
            &mut replaced,
        );
    }
    let mut work = 4_000_000usize;
    let mut serial = 0;
    for f in page
        .room_annotations
        .iter()
        .filter_map(|t| t.floor_footprint.as_ref())
    {
        let n = f.polygon.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let Some(left) = work.checked_sub(arms.len() * 2) else {
                return replaced;
            };
            work = left;
            let p = f.polygon[i];
            let u = (f.polygon[(i + 1) % n] - p).unit();
            let v = (f.polygon[(i + n - 1) % n] - p).unit();
            if u.dot(v).abs() > 1e-8 {
                continue;
            }
            let (mut a, mut b, p) = match (
                incident(&arms, p, u, v, false),
                incident(&arms, p, v, u, false),
            ) {
                (Some(a), Some(b)) => (a, b, p),
                _ if floor_seams => {
                    let Some(left) = work.checked_sub(arms.len() * 2) else {
                        return replaced;
                    };
                    work = left;
                    let (Some(a), Some(b)) = (
                        incident(&arms, p, u, v, true),
                        incident(&arms, p, v, u, true),
                    ) else {
                        continue;
                    };
                    // A bare core may end beyond the room-side finish.
                    // Reconstruct the actual two terminal planes, then
                    // require proof up to both axes as at a flush corner.
                    let corner = p + u * ((a.tip - p).dot(u)) + v * ((b.tip - p).dot(v));
                    let eps = roundoff(a.wall).max(roundoff(b.wall));
                    if a.tip.distance(corner) < a.wall.thickness * 0.5 - eps
                        || b.tip.distance(corner) < b.wall.thickness * 0.5 - eps
                    {
                        continue;
                    }
                    (a, b, corner)
                }
                _ => continue,
            };
            if g.vertices[a.at].degree != 1 || g.vertices[b.at].degree != 1 {
                continue;
            }
            let eps = roundoff(a.wall).max(roundoff(b.wall));
            let center = a.tip + (b.tip - p);
            let Some(left) = work.checked_sub(cells.len() + portals.len()) else {
                return replaced;
            };
            work = left;
            if intersects_aperture(
                &portals,
                (p + center) * 0.5,
                u,
                v,
                p.distance(b.tip) * 0.5 + eps,
                p.distance(a.tip) * 0.5 + eps,
            ) {
                continue;
            }
            let Some(mut sources) = cover(&cells, p, a.tip, b.tip, eps) else {
                continue;
            };
            for i in 0..sources.len() {
                if let Some(&id) = partners.get(sources[i]) {
                    sources.push(id);
                }
            }
            sources.push(f.source_id.as_str());
            let nearby = |arm: Arm| {
                incident_links
                    .get(&point_key(arm.tip))
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
            };
            if !nearby(b).is_empty() {
                std::mem::swap(&mut a, &mut b);
            }
            if !nearby(b).is_empty() {
                continue;
            }
            serial += 1;
            let id = format!("p{}:floor-joint:{serial}", page.page_number);
            match nearby(a) {
                [] => {
                    // Two adjacent measured corners can share the same T.
                    // Resolve the whole junction before either corner takes
                    // a diagonal shortcut and strands the opposite arm.
                    if floor_seams {
                        let Some(left) =
                            work.checked_sub(arms.len() * 2 + cells.len() + portals.len())
                        else {
                            return replaced;
                        };
                        work = left;
                        if let Some((other, proof)) = seams::third(
                            &arms,
                            &incident_links,
                            &cells,
                            &portals,
                            center,
                            [a, b],
                            eps,
                        ) && g.vertices[other.at].degree == 1
                            && !g.at.contains_key(&point_key(center))
                        {
                            for id in proof {
                                sources.push(id);
                                if let Some(&other) = partners.get(id) {
                                    sources.push(other);
                                }
                            }
                            seams::hub(g, center, [a, b, other], &id, sources);
                            continue;
                        }
                    }
                    if let Some(row) = g.link(a.at, b.at, &[]) {
                        row["connectionId"] = json!(id);
                        row["connectionKind"] = json!("SourceBackedLiningContact");
                        row["materialWallIds"] = json!([a.wall.id, b.wall.id]);
                        row["sourceIds"] = json!(sources);
                    }
                }
                &[i] => {
                    // The middle of an already proven transverse seam is
                    // a three-way contact only when all its tips are solid.
                    let (start, end, e) = links[i];
                    if e.kind != ConnectionKind::MaterialContact
                        || !e.opening_ids.is_empty()
                        || e.wall_ids.len() != 2
                        || e.source_ids.is_empty()
                        || replaced.contains(e.id.as_str())
                        // Finishes may be asymmetric. The transverse return
                        // still has to land exactly on the existing seam.
                        || on_segment(center,start,end).0.distance(center)>eps
                        || center.distance(start).min(center.distance(end))<b.wall.thickness*0.5-eps
                        || g.at.contains_key(&point_key(center))
                    {
                        continue;
                    }
                    let other = if start == a.tip { end } else { start };
                    let Some(&at) = g.at.get(&point_key(other)) else {
                        continue;
                    };
                    let Some(other_id) = e.wall_ids.iter().find(|s| **s != a.wall.id) else {
                        continue;
                    };
                    let Some(&w) = walls.get(other_id.as_str()) else {
                        continue;
                    };
                    if !e.wall_ids.contains(&a.wall.id)
                        || !g.solids.contains(&(w.id.as_str(), at))
                        || g.vertices[at].degree != 1
                        || w.curve.is_some()
                        || (w.start - w.end).unit().cross(a.dir).abs() > 1e-8
                        || (w.thickness - a.wall.thickness).abs() > eps
                    {
                        continue;
                    }
                    let arms = [(a.at, &a.wall.id), (b.at, &b.wall.id), (at, &w.id)];
                    sources.extend(e.source_ids.iter().map(String::as_str));
                    sources.sort_unstable();
                    sources.dedup();
                    let hub = g.node(center);
                    for (k, &(node, _)) in arms.iter().enumerate() {
                        if let Some(row) = g.link(node, hub, &[]) {
                            row["connectionId"] = json!(id);
                            row["connectionKind"] = json!("SourceBackedPartitionT");
                            row["materialWallIds"] = json!([0, 1, 2].map(|j| arms[(k + j) % 3].1));
                            row["sourceIds"] = json!(sources);
                        }
                    }
                    replaced.insert(e.id.as_str());
                }
                _ => {}
            }
        }
    }
    if structural_contacts && floor_seams {
        corner_tee::attach(
            g,
            page,
            &arms,
            links,
            &incident_links,
            &cells,
            &partners,
            &portals,
            &mut replaced,
        );
    }
    replaced
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::fixture;
    use super::*;
    use crate::model::{Primitive, Shape};

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn exact_corner_quadrant_is_required_and_adds_no_material() {
        let mut page = fixture(&[
            ("h", p(20., 18.), p(80., 18.)),
            ("v", p(18., 20.), p(18., 60.)),
        ]);
        page.room_annotations.push(
            serde_json::from_value(json!({
                "label":"Room", "labelSourceId":"name","areaSquareMeters":4.,
                "areaSourceIds":["area"],"anchor":p(30.,30.),"roomId":null,
                "floorFootprint":{"sourceId":"floor","witnessSourceIds":["floor"],
                    "polygon":[p(20.,20.),p(80.,20.),p(80.,60.),p(20.,60.)]}
            }))
            .unwrap(),
        );
        for (id, a, b) in [("core", 18., 19.5), ("finish", 19.5, 20.)] {
            page.primitives.push(Primitive {
                id: id.into(),
                layer: Some("Walls".into()),
                layer_category_override: None,
                stroke_width: None,
                shape: Shape::Polyline {
                    points: vec![p(a, 18.), p(b, 18.), p(b, 20.), p(a, 20.)],
                    closed: true,
                    filled: true,
                },
            });
        }
        let ready = HashSet::from(["h", "v"]);
        let project = |page: &PageScan, current| {
            measured(
                page,
                &ready,
                &[],
                &HashMap::new(),
                true,
                current,
                current,
                false,
            )
        };
        let old = project(&page, true);
        page.placement_paint_ids = Some(vec!["core".into(), "finish".into()]);
        let joined = project(&page, true);
        assert_eq!(project(&page, false), old);
        assert_eq!(joined["edges"].as_array().unwrap().len(), 3);
        let joint = &joined["edges"][2];
        assert_eq!(joint["contributesWallMaterial"], false);
        assert_eq!(joint["sourceIds"], json!(["core", "finish", "floor"]));
        page.primitives[1].layer = Some("Furniture".into());
        assert_eq!(project(&page, true), old);
        page.primitives[1].layer = Some("Walls".into());
        if let Shape::Polyline { points, .. } = &mut page.primitives[1].shape {
            points[0].x += 0.00001;
            points[3].x += 0.00001;
        }
        assert_eq!(project(&page, true), old);
    }

    #[test]
    fn two_filled_quadrants_join_three_solid_tips_and_preserve_revision() {
        let mut page = fixture(&[
            ("h", p(20., 18.), p(80., 18.)),
            ("v", p(18., 20.), p(18., 60.)),
            ("other", p(18., 16.), p(18., 4.)),
        ]);
        page.room_annotations.push(
            serde_json::from_value(json!({
                "label":"Room","labelSourceId":"name","areaSquareMeters":4.,
                "areaSourceIds":["area"],"anchor":p(30.,30.),"roomId":null,
                "floorFootprint":{"sourceId":"floor","witnessSourceIds":["floor"],
                    "polygon":[p(20.,20.),p(80.,20.),p(80.,60.),p(20.,60.)]}
            }))
            .unwrap(),
        );
        for (id, a, b) in [("upper", 16., 18.), ("lower", 18., 20.)] {
            page.primitives.push(Primitive {
                id: id.into(),
                layer: Some("Walls".into()),
                layer_category_override: None,
                stroke_width: None,
                shape: Shape::Polyline {
                    points: vec![p(18., a), p(20., a), p(20., b), p(18., b)],
                    closed: true,
                    filled: true,
                },
            });
        }
        page.placement_paint_ids = Some(vec!["lower".into(), "upper".into()]);
        let ready = HashSet::from(["h", "v", "other"]);
        let project = |page: &PageScan, current| {
            measured(
                page,
                &ready,
                &[],
                &HashMap::new(),
                false,
                true,
                current,
                false,
            )
        };
        let old = project(&page, false);
        assert_eq!(old["edges"].as_array().unwrap().len(), 4);
        let joined = project(&page, true);
        let edges = joined["edges"].as_array().unwrap();
        assert_eq!(edges.len(), 6);
        for e in &edges[3..] {
            assert_eq!(e["connectionKind"], "SourceBackedPartitionT");
            assert_eq!(e["contributesWallMaterial"], false);
            assert_eq!(e["sourceIds"], json!(["floor", "lower", "upper"]));
            assert_eq!(e["endNodeId"], edges[3]["endNodeId"]);
        }
        page.placement_paint_ids.as_mut().unwrap().pop();
        assert_eq!(project(&page, true), old);
    }

    #[test]
    fn measured_butt_splits_the_host_only_with_contiguous_support() {
        let mut page = fixture(&[
            ("h", p(0., 18.), p(90., 18.)),
            ("v", p(18., 20.), p(18., 50.)),
        ]);
        page.room_annotations.push(
            serde_json::from_value(json!({
                "label":"Room","labelSourceId":"name","areaSquareMeters":4.,
                "areaSourceIds":["area"],"anchor":p(30.,30.),"roomId":null,
                "floorFootprint":{"sourceId":"floor","witnessSourceIds":["floor"],
                    "polygon":[p(20.,20.),p(80.,20.),p(80.,60.),p(20.,60.)]}
            }))
            .unwrap(),
        );
        page.primitives.push(Primitive {
            id: "src-h".into(),
            layer: Some("Walls".into()),
            layer_category_override: None,
            stroke_width: None,
            shape: Shape::Polyline {
                points: vec![p(0., 16.), p(90., 16.), p(90., 20.), p(0., 20.)],
                closed: true,
                filled: true,
            },
        });
        page.placement_paint_ids = Some(vec!["src-h".into()]);
        let ready = HashSet::from(["h", "v"]);
        let project = |page: &PageScan, current| {
            measured(
                page,
                &ready,
                &[],
                &HashMap::new(),
                false,
                true,
                current,
                false,
            )
        };
        let old = project(&page, false);
        let joined = project(&page, true);
        let edges = joined["edges"].as_array().unwrap();
        assert_eq!(edges.len(), 4);
        assert_eq!(edges[3]["connectionKind"], "SourceBackedLiningContact");
        assert_eq!(edges[3]["contributesWallMaterial"], false);
        assert_eq!(edges[3]["sourceIds"], json!(["src-h", "floor"]));
        if let Shape::Polyline { points, .. } = &mut page.primitives[0].shape {
            points[2].y -= 1e-6;
            points[3].y -= 1e-6;
        }
        assert_eq!(project(&page, true), old);
    }

    #[test]
    fn bare_corner_requires_both_unobscured_triangles() {
        let mut page = fixture(&[
            ("h", p(20., 18.), p(80., 18.)),
            ("v", p(18., 20.), p(18., 50.)),
        ]);
        page.room_annotations.push(
            serde_json::from_value(json!({
                "label":"Room","labelSourceId":"name","areaSquareMeters":4.,
                "areaSourceIds":["area"],"anchor":p(30.,30.),"roomId":null,
                "floorFootprint":{"sourceId":"floor","witnessSourceIds":["floor"],
                    "polygon":[p(20.4,20.4),p(80.,20.4),p(80.,60.),p(20.4,60.)]}
            }))
            .unwrap(),
        );
        page.placement_paint_ids = Some(vec![]);
        page.placement_polygon_paint_ids = Some(vec!["east".into()]);
        page.placement_contact_paint
            .push(crate::model::ContactPaint {
                source_id: "west".into(),
                occluder_source_ids: vec![],
            });
        for (id, q) in [("west", p(16., 20.)), ("east", p(20., 16.))] {
            page.primitives.push(Primitive {
                id: id.into(),
                layer: Some("Walls".into()),
                layer_category_override: None,
                stroke_width: None,
                shape: Shape::Polyline {
                    points: vec![q, p(16., 16.), p(20., 20.), q],
                    closed: true,
                    filled: true,
                },
            });
        }
        let ready = HashSet::from(["h", "v"]);
        let project = |page: &PageScan, current| {
            measured(
                page,
                &ready,
                &[],
                &HashMap::new(),
                false,
                true,
                current,
                false,
            )
        };
        let old = project(&page, false);
        let joined = project(&page, true);
        assert_eq!(joined["edges"].as_array().unwrap().len(), 3);
        assert_eq!(
            joined["edges"][2]["sourceIds"],
            json!(["west", "east", "floor"])
        );
        page.placement_contact_paint[0]
            .occluder_source_ids
            .push("mask".into());
        assert_eq!(project(&page, true), old);
    }

    #[test]
    fn painted_union_does_not_hide_a_hole_or_accept_an_oblique_fill() {
        let square = |a, b, c, d| [p(a, c), p(b, c), p(b, d), p(a, d)];
        let mut cells = vec![
            ("top", square(0., 5., 0., 2.)),
            ("bottom", square(0., 5., 3., 5.)),
            ("left", square(0., 2., 2., 3.)),
            ("right", square(3., 5., 2., 3.)),
        ];
        let proof = |cells: &[Cell]| cover(cells, p(0., 0.), p(5., 0.), p(0., 5.), 1e-12).is_some();
        assert!(!proof(&cells));
        cells.push(("slanted", [p(2., 2.), p(3., 2.), p(3.1, 3.), p(2.1, 3.)]));
        assert!(!proof(&cells));
        cells.push(("patch", square(2., 3., 2., 3.)));
        assert!(proof(&cells));
        cells.reverse();
        assert!(proof(&cells));
    }
}
