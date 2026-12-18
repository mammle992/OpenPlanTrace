//! A square turn can be a distinct PDF object between two runs of batt.
//! Prove both exterior sides and any short return rails, then certify the
//! visible hatch. This only connects axes, it never extends a barrier.
use super::*;
use crate::placement::stroked::CornerJoint;

fn ends(w: &Wall, i: usize) -> (Point, Point) {
    let t = [w.start, w.end];
    (t[i], (t[1 - i] - t[i]).unit())
}

fn turn(
    a: &Wall,
    b: &Wall,
    ends_at: [usize; 2],
    lines: &[Line<'_>],
    work: &mut usize,
) -> Option<CornerJoint> {
    let (p, u) = ends(a, ends_at[0]);
    let (q, v) = ends(b, ends_at[1]);
    let r = a.thickness * 0.5;
    let eps = r * 0.00005;
    if r <= 0. || (b.thickness - a.thickness).abs() > eps || u.dot(v).abs() > 1e-8 {
        return None;
    }
    let x = (p - q).dot(u);
    let y = (q - p).dot(v);
    if x.min(y) < r - eps || x.min(y) > r + eps || x.max(y) > 1.51 * r {
        return None;
    }
    let hub = p - u * x;
    let outer = hub - (u + v) * r;
    let square = [
        outer,
        outer + u * (2. * r),
        hub + (u + v) * r,
        outer + v * (2. * r),
    ];
    // A return may be a separate stub, or the uninterrupted longer
    // face of this very section. Never borrow a passing grid line.
    let mut rails = vec![(outer, square[1], None), (outer, square[3], None)];
    for (delta, side, d, owner) in [(u, v, x, a), (v, u, y, b)] {
        if d <= r + eps {
            continue;
        }

        for sign in [-1., 1.] {
            let at = hub + side * (sign * r);
            rails.push((at + delta * r, at + delta * d, Some(owner)));
        }
    }
    *work = work.saturating_sub(lines.len());
    if *work == 0 {
        return None;
    }
    let mut ids = vec![];
    let mut signs = [0usize; 2];
    let mut extents = [false; 4];
    for line in lines {
        let [s, t] = [line.a, line.b];
        let within = |k: Point| (k - hub).dot(u).abs().max((k - hub).dot(v).abs()) <= r + eps;
        if !line.id.contains(":clip:") {
            let before = rails.len();
            rails.retain(|&(l, h, owner)| {
                let connects = |from: Point, to: Point| {
                    if from.distance(l) > eps {
                        return false;
                    }
                    if to.distance(h) <= eps {
                        return true;
                    }
                    let dir = (h - l).unit();
                    owner.is_some_and(|w| w.source_ids.iter().any(|id| id == line.id))
                        && (to - h).dot(dir) >= 0.
                        && (to - h - dir * (to - h).dot(dir)).norm() <= eps
                };
                !(connects(s, t) || connects(t, s))
            });
            if rails.len() != before {
                ids.push(line.id);
                continue;
            }
        }
        if !within(s) || !within(t) {
            continue;
        }
        let dx = (s - t).dot(u);
        let dy = (s - t).dot(v);
        if dx.abs().min(dy.abs()) > 0.03 * r && s.distance(t) < 1.75 * r {
            signs[usize::from(dx * dy > 0.)] += 1;
            for k in [s, t] {
                for (i, axis) in [u, v].into_iter().enumerate() {
                    let d = (k - hub).dot(axis);
                    if d.abs() > 0.45 * r {
                        extents[2 * i + usize::from(d > 0.)] = true
                    }
                }
            }
            ids.push(line.id);
            if ids.len() > 128 {
                return None;
            }
        }
    }
    if !rails.is_empty()
        || signs.into_iter().any(|n| n < 3)
        || signs.iter().sum::<usize>() < 10
        || extents.contains(&false)
    {
        return None;
    }
    ids.sort_unstable();
    ids.dedup();
    Some(CornerJoint {
        wall_ids: [a.id.clone(), b.id.clone()],
        ends: ends_at,
        source_ids: ids.into_iter().map(String::from).collect(),
        polygon: square,
        adds_material: false,
        contact_points: Some([p, q]),
    })
}

pub(super) fn candidates(page: &PageScan, walls: &[&Wall]) -> Vec<CornerJoint> {
    if !(2..=256).contains(&walls.len()) || page.primitives.len() > 250_000 {
        return vec![];
    }
    let mut keys: HashMap<_, _> = walls
        .iter()
        .flat_map(|w| w.source_ids.iter())
        .map(|s| (s.as_str(), None))
        .collect();
    for p in &page.primitives {
        if let Some(x) = keys.get_mut(p.id.as_str()) {
            *x = p.layer.as_deref()
        }
    }
    let mut layers: HashMap<_, Vec<Line<'_>>> =
        keys.values().flatten().map(|&s| (s, vec![])).collect();
    for p in &page.primitives {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        if let Some(l) = p.layer.as_deref().and_then(|s| layers.get_mut(s))
            && p.id.starts_with("pdf:")
            && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall)
        {
            l.push(Line {
                a: start,
                b: end,
                id: &p.id,
            });
        }
    }
    let mut work = 8_000_000;
    let mut out = vec![];
    let mut uses = HashMap::new();
    let layer = |w: &Wall| keys.get(w.source_ids.first()?.as_str()).copied().flatten();
    for (i, &a) in walls.iter().enumerate() {
        let Some(name) = layer(a) else { continue };
        for &b in &walls[i + 1..] {
            if layer(b) != Some(name) {
                continue;
            }
            for pair in [[0, 0], [0, 1], [1, 0], [1, 1]] {
                if let Some(j) = turn(a, b, pair, &layers[name], &mut work) {
                    for k in j.incident_ends() {
                        *uses.entry((k.0.to_string(), k.1)).or_insert(0) += 1
                    }
                    out.push(j);
                }
                if work == 0 || out.len() > 256 {
                    return vec![];
                }
            }
        }
    }
    out.retain(|j| {
        j.incident_ends()
            .all(|(id, end)| uses[&(id.to_string(), end)] == 1)
    });
    out
}
pub(super) fn query(j: &CornerJoint) -> FinishRequirement {
    FinishRequirement {
        rectangle: j.polygon,
        source_ids: j.source_ids.clone(),
        contour_edges: vec![],
    }
}

/// A split receipt cannot be reused for ordinary rectangular wall material.
/// Its supporting linework must still lie on this exact half of the mitre.
pub(crate) fn valid_half(
    r: &crate::finish_visibility::FinishReceipt,
    sources: &HashMap<&str, &crate::model::Primitive>,
) -> bool {
    let points = r.rectangle;
    let width = points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max)
        - points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let eps = width * 0.0001;
    let area = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(&p, &q)| (p - points[0]).cross(q - points[0]))
        .sum::<f64>();
    let inside = |p: Point| {
        points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .all(|(&a, &b)| (b - a).cross(p - a) * area.signum() >= -eps * width)
    };
    let Some(layer) = r
        .source_ids
        .first()
        .and_then(|id| sources.get(id.as_str())?.layer.as_deref())
    else {
        return false;
    };
    if !interior_layer(layer) && !exterior_layer(layer) {
        return false;
    }
    let mut rail = false;
    let mut signs = [0usize; 2];
    for id in &r.source_ids {
        let Some(p) = sources.get(id.as_str()) else {
            return false;
        };
        if p.layer.as_deref() != Some(layer)
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
        {
            return false;
        }
        let Shape::Line { start, end } = p.shape else {
            return false;
        };
        if !inside(start) || !inside(end) {
            return false;
        }
        let d = end - start;
        if d.x.abs().min(d.y.abs()) > width * 0.014 {
            signs[usize::from(d.x * d.y > 0.)] += 1;
        } else if !rail
            && !id.contains(":clip:")
            && (d.norm() - width).abs() < eps
            && points.contains(&start)
            && points.contains(&end)
        {
            rail = true;
        } else {
            return false;
        }
    }
    rail && signs.into_iter().all(|n| n >= 3)
}

/// CAD writers sometimes paint the two halves of a mitre separately.
/// Requiring one early stroke to survive beneath *both* halves loses such
/// corners. Bind each half to its own hatch and measured exterior rail.
/// Both triangles and any remaining neck have to survive later paint.
pub(super) fn split_queries(page: &PageScan, turns: &[CornerJoint]) -> Vec<Vec<FinishRequirement>> {
    if turns.is_empty() || page.primitives.len().saturating_mul(turns.len()) > 8_000_000 {
        return vec![];
    }
    let mut layers: HashMap<_, Vec<_>> = HashMap::new();
    let mut keys = HashMap::new();
    for p in &page.primitives {
        if let Shape::Line { start, end } = p.shape
            && let Some(name) = p.layer.as_deref()
            && p.id.starts_with("pdf:")
            && (p.layer_category_override.is_none() || p.layer_kind() == LayerKind::Wall)
        {
            keys.insert(p.id.as_str(), name);
            layers.entry(name).or_default().push(Line {
                a: start,
                b: end,
                id: &p.id,
            });
        }
    }
    turns
        .iter()
        .map(|j| {
            let name = j.source_ids.first().and_then(|id| keys.get(id.as_str()));
            name.and_then(|n| layers.get(n))
                .and_then(|lines| split(j, lines))
                .unwrap_or_default()
        })
        .collect()
}

fn split(j: &CornerJoint, lines: &[Line<'_>]) -> Option<Vec<FinishRequirement>> {
    let [corner, s, t, w] = j.polygon;
    let p = j.contact_points?;
    let width = corner.distance(s);
    let eps = width * 0.000025;
    let ids: HashSet<_> = j.source_ids.iter().map(String::as_str).collect();
    let mut rails = [None; 2];
    let mut hatches = [vec![], vec![]];
    let mut signs = [[0usize; 2]; 2];
    let u = (s - corner).unit();
    let v = (w - corner).unit();
    for line in lines.iter().filter(|l| ids.contains(l.id)) {
        let [a, b] = [line.a, line.b];
        if !line.id.contains(":clip:") {
            for (i, target) in [s, w].into_iter().enumerate() {
                if a.distance(corner) < eps && b.distance(target) < eps {
                    rails[i] = Some((a, b, line.id))
                } else if b.distance(corner) < eps && a.distance(target) < eps {
                    rails[i] = Some((b, a, line.id))
                }
            }
        }
        let d = b - a;
        if d.dot(u).abs().min(d.dot(v).abs()) < 0.015 * width {
            continue;
        }
        let side = |a: Point| (a - corner).dot(u - v);
        let (x, y) = (side(a), side(b));
        if x.min(y) < -eps && x.max(y) > eps {
            return None;
        }
        let i = usize::from(x + y < 0.);
        signs[i][usize::from(d.dot(u) * d.dot(v) > 0.)] += 1;
        hatches[i].push(line.id);
    }
    if signs
        .iter()
        .any(|s| s[0] < 3 || s[1] < 3 || s[0] + s[1] < 8)
    {
        return None;
    }
    let [(o, a, rail_a), (other, b, rail_b)] = [rails[0]?, rails[1]?];
    if o != other || (a - o).dot(b - o) != 0. {
        return None;
    }
    // Use the native endpoints, never the averaged gauge. Rounded plotting
    // widths otherwise cause an apparent overlap with the opposite half.
    let inside = if a.x == o.x {
        Point::new(b.x, a.y)
    } else {
        Point::new(a.x, b.y)
    };
    if inside.distance(t) > eps {
        return None;
    }
    let mut out = vec![];
    for (i, (tip, id)) in [(a, rail_a), (b, rail_b)].into_iter().enumerate() {
        hatches[i].push(id);
        out.push(FinishRequirement {
            rectangle: [o, tip, inside, o],
            source_ids: hatches[i].iter().map(|id| id.to_string()).collect(),
            contour_edges: vec![],
        })
    }
    for (point, tip, axis) in [(p[0], a, u), (p[1], b, v)] {
        let length = (point - tip).dot(axis);
        if length < -eps {
            return None;
        }
        if length <= eps {
            continue;
        }
        let mut neck = vec![];
        for from in [tip, inside] {
            // A first rail may be retraced over a backing wash. Use the
            // last complete matching stroke and reject an unowned long rail.
            let id = lines.iter().rev().find(|line| {
                if line.id.contains(":clip:") {
                    return false;
                }
                let through = |x: Point, y: Point| {
                    x.distance(from) <= eps
                        && (y - from).cross(axis).abs() <= eps
                        && (y - from).dot(axis) >= length - eps
                        && ((y - from).dot(axis) <= length + eps || ids.contains(line.id))
                };
                through(line.a, line.b) || through(line.b, line.a)
            })?;
            neck.push(id.id.to_string());
        }
        out.push(FinishRequirement {
            rectangle: [tip, tip + axis * length, inside + axis * length, inside],
            source_ids: neck,
            contour_edges: vec![],
        });
    }
    Some(out)
}

pub(crate) fn joints(page: &PageScan) -> Vec<CornerJoint> {
    if !page.walls.iter().any(is_stock) {
        return vec![];
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, d)| d.status == WallStatus::Ready && w.id == d.wall_id)
        .map(|(w, d)| (Cow::Borrowed(w), d))
        .collect();
    let walls: Vec<_> = ready
        .iter()
        .filter_map(|(w, _)| is_stock(w).then_some(w.as_ref()))
        .collect();
    let mut out = candidates(page, &walls);
    if out.is_empty() {
        return out;
    }
    let split = split_queries(page, &out);
    let mut proof = split.iter();
    let obstacles = occupied(page, &ready);
    if obstacles
        .len()
        .saturating_add(page.frame_axis.len())
        .saturating_mul(out.len())
        > 2_000_000
    {
        return vec![];
    }
    out.retain_mut(|j| {
        let center = (j.polygon[0] + j.polygon[2]) * 0.5;
        let eps = j.polygon[0].distance(j.polygon[1]) * 0.00005;
        let blocked = |rect| {
            overlaps(j.polygon, rect, eps)
                || j.contact_points
                    .unwrap()
                    .iter()
                    .any(|&p| super::super::masked_junction_stock::crosses([center, p], rect, eps))
        };
        let halves = proof.next();
        if obstacles
            .iter()
            .any(|o| !j.wall_ids.iter().any(|id| Some(id.as_str()) == o.host) && blocked(o.outline))
            || page
                .frame_axis
                .iter()
                .any(|c| blocked(corners(c.opening.start, c.opening.end, c.depth)))
        {
            return false;
        }
        if receipt_for(page, &query(j)).is_some() {
            return true;
        }
        let Some(proof) = halves.filter(|p| p.len() >= 2) else {
            return false;
        };
        // Even an unhosted aperture with a very thin guard excludes the
        // turn. Use the full rectangle plus any separately proven necks.
        if !proof.iter().all(|q| receipt_for(page, q).is_some())
            || std::iter::once(j.polygon)
                .chain(proof.iter().skip(2).map(|q| q.rectangle))
                .any(|area| {
                    obstacles.iter().any(|o| {
                        !j.wall_ids.iter().any(|id| Some(id.as_str()) == o.host)
                            && overlaps(area, o.outline, 1e-8)
                    }) || page.frame_axis.iter().any(|c| {
                        overlaps(area, corners(c.opening.start, c.opening.end, c.depth), 1e-8)
                    })
                })
        {
            return false;
        }
        // Preserve the visible retrace used to certify the neck as well
        // as the original structural rail in the exported provenance.
        j.source_ids.extend(
            proof
                .iter()
                .skip(2)
                .flat_map(|q| q.source_ids.iter().cloned()),
        );
        j.source_ids.sort_unstable();
        j.source_ids.dedup();
        true
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{finish_visibility::PaintHistory, model::Primitive};

    fn mitre_page(mask: Option<(Point, Point)>) -> PageScan {
        let (mut page, decisions) =
            crate::placement::painted_junctions::tests::fixture(0., 1., false);
        page.walls.clear();
        let p = Point::new;
        let mut ds = vec![];
        for (n, start, end) in [(0, p(2.5, 1.), p(15., 1.)), (1, p(1., 2.), p(1., 15.))] {
            let id = format!("native-section:{n}");
            let mut decision = decisions[0].clone();
            decision.status = WallStatus::Ready;
            decision.wall_id = id.clone();
            ds.push(decision);
            page.walls.push(Wall {
                id,
                page: 1,
                start,
                end,
                thickness: 2.,
                curve: None,
                body: BodyEvidence::ParallelFaces,
                requires_review: true,
                source_ids: vec![format!("pdf:p1:path:{}:subpath:1", n + 29)],
            });
        }
        page.placement_decisions = Some(ds);
        let mut h = PaintHistory::default();
        page.primitives.clear();
        let mut add = |n: usize, a, b, h: &mut PaintHistory| {
            let id = format!("pdf:p1:path:{n}:subpath:1");
            h.record_ink(id.clone(), n as u64 * 2);
            page.primitives.push(Primitive {
                id,
                layer: Some("A-WALL-EXTERIOR".into()),
                layer_category_override: None,
                stroke_width: None,
                shape: Shape::Line { start: a, end: b },
            });
        };
        for n in 0..2 {
            if n == 1 {
                h.record_paths(
                    30,
                    vec![vec![p(0., 0.), p(0., 2.), p(2., 2.)]],
                    false,
                    vec![p(-1., -1.), p(4., -1.), p(4., 4.), p(-1., 4.)],
                );
            }
            let at = |x, y| if n == 0 { p(x, y) } else { p(y, x) };
            for i in 0..8 {
                let x = 0.9 + 0.11 * i as f64;
                let y = if i % 2 == 0 { 0.27 } else { 0.65 };
                add(3 + 15 * n + i, at(x, y), at(x + 0.11, 0.92 - y), &mut h);
            }
        }
        add(29, p(0., 0.), p(2., 0.), &mut h);
        add(30, p(0., 0.), p(0., 2.), &mut h);
        add(31, p(2., 0.), p(2.5, 0.), &mut h);
        add(32, p(2., 2.), p(2.5, 2.), &mut h);
        add(33, p(2., 0.), p(2.5, 0.), &mut h);
        if let Some((a, b)) = mask {
            h.record_bounds(80, a, b)
        }
        let turns = candidates(&page, &page.walls.iter().collect::<Vec<_>>());
        assert_eq!(turns.len(), 1);
        let req = split_queries(&page, &turns).pop().unwrap();
        assert_eq!(req.len(), 3);
        let v = h.certify_with_optional(1, vec![query(&turns[0])], req);
        page.finish_visibility = Some(v);
        crate::finish_visibility::validate(&page).unwrap();
        page
    }
    #[test]
    fn separate_mitre_layers_require_visible_halves_and_complete_neck() {
        let mut page = mitre_page(None);
        let verified = joints(&page);
        assert_eq!(verified.len(), 1);
        assert!(
            verified[0]
                .source_ids
                .iter()
                .any(|s| s == "pdf:p1:path:33:subpath:1")
        );
        let receipts = &mut page.finish_visibility.as_mut().unwrap().receipts;
        assert_eq!(receipts.len(), 3);
        assert_eq!(receipts.iter().filter(|r| r.is_batt_triangle()).count(), 2);
        receipts.remove(0);
        assert!(joints(&page).is_empty());
        let p = Point::new;
        for a in [p(0.2, 1.1), p(1.1, 0.2), p(1., 1.), p(2.1, 1.4)] {
            assert!(joints(&mitre_page(Some((a, a + p(0.001, 0.001))))).is_empty());
        }
        assert_eq!(joints(&mitre_page(Some((p(2.5, 0.), p(2.6, 1.))))).len(), 1);
        let mut page = mitre_page(None);
        let mut opening = crate::openings::physical_jambs::tests::fixture().2;
        opening.start = p(0.2, 1.);
        opening.end = p(1.8, 1.);
        page.openings.push(opening);
        assert!(joints(&page).is_empty());
    }
    #[test]
    fn only_a_fully_outlined_hatched_turn_can_join_two_tips() {
        let wall = |s, e| Wall {
            id: String::new(),
            page: 1,
            start: s,
            end: e,
            thickness: 2.,
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: true,
            source_ids: vec![],
        };
        let a = wall(Point::new(1., 0.), Point::new(10., 0.));
        let mut b = wall(Point::new(0., -8.), Point::new(0., -1.));
        let line = |x, y, s, t| Line {
            a: Point::new(x, y),
            b: Point::new(s, t),
            id: "ink",
        };
        let mut ink = vec![line(-1., 1., -1., -1.), line(-1., 1., 1., 1.)];
        let ok = |b: &Wall, l: &[Line<'_>]| turn(&a, b, [0, 1], l, &mut 1024).is_some();
        assert!(!ok(&b, &ink));
        for i in 0..10 {
            let x = -0.9 + 0.18 * i as f64;
            let y = if i % 2 == 0 { 0.72 } else { -0.72 };
            ink.push(line(x, y, x + 0.18, -y))
        }
        assert!(ok(&b, &ink));
        assert!(!ok(&b, &ink[1..]));
        b.end.y -= 0.2;
        assert!(!ok(&b, &ink));
        ink.extend([line(-1., -1., -1., -1.2), line(1., -1., 1., -1.2)]);
        assert!(ok(&b, &ink));
        // An uninterrupted face may also cover a stub. An unrelated
        // longer line at that station is insufficient.
        ink.last_mut().unwrap().b.y = -7.;
        assert!(!ok(&b, &ink));
        b.source_ids.push("ink".into());
        assert!(ok(&b, &ink));
        b.end.y -= 1.;
        assert!(!ok(&b, &ink));
    }
}
