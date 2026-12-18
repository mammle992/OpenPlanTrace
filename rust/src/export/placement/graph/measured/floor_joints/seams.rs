//! Complete a floor-backed return only when each arm has actual solid
//! material at the tip and both quadrants are filled all the way to the hub.
use super::*;

// Some exports divide a rectangular corner diagonally between its two
// contributing walls. Accept only two certified triangles with exactly
// the same hypotenuse, opposite corners and the same structural layer.
pub(super) fn split_cells<'a>(
    page: &'a PageScan,
    cells: &mut Vec<Cell<'a>>,
) -> HashMap<&'a str, &'a str> {
    use crate::model::Shape;
    let visible: HashSet<_> = page
        .placement_polygon_paint_ids
        .iter()
        .flatten()
        .chain(
            page.placement_contact_paint
                .iter()
                .filter(|p| p.occluder_source_ids.is_empty())
                .map(|p| &p.source_id),
        )
        .collect();
    let mut pairs = HashMap::new();
    let mut partners = HashMap::new();
    for p in &page.primitives {
        let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
        else {
            continue;
        };
        let q = match points.as_slice() {
            [a, b, c] => [*a, *b, *c],
            [a, b, c, d] if a == d => [*a, *b, *c],
            _ => continue,
        };
        if !visible.contains(&p.id)
            || !p.layer.as_deref().is_some_and(crate::layers::is_named_wall)
            || (p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall)
        {
            continue;
        }
        for i in 0..3 {
            let (a, b, c) = (q[i], q[(i + 1) % 3], q[(i + 2) % 3]);
            if (b - a).unit().dot((c - a).unit()).abs() > 1e-10 || b == a || c == a {
                continue;
            }
            let k = point_key(b);
            let j = point_key(c);
            let key = (p.layer.as_deref(), k.min(j), k.max(j));
            if let Some((d, id)) = pairs.insert(key, (a, p.id.as_str())) {
                let eps = b.distance(c) * 1e-10;
                if (b + c).distance(a + d) <= eps && a != d {
                    // Keep both IDs as a single inseparable proof.
                    cells.push((id, [a, b, d, c]));
                    partners.insert(id, p.id.as_str());
                }
            }
            break;
        }
    }
    partners
}

pub(super) fn third<'a>(
    arms: &[Arm<'a>],
    links: &HashMap<Key, Vec<usize>>,
    cells: &[Cell<'a>],
    portals: &[[Point; 2]],
    center: Point,
    pair: [Arm<'a>; 2],
    eps: f64,
) -> Option<(Arm<'a>, Vec<&'a str>)> {
    let mut match_ = None;
    for (a, stem) in [(pair[0], pair[1]), (pair[1], pair[0])] {
        for &other in arms {
            if a.dir.dot(other.dir) > -1. + 1e-12 || links.contains_key(&point_key(other.tip)) {
                continue;
            }
            let delta = other.tip - center;
            let across = delta.dot(other.dir);
            let depth = stem.tip.distance(center);
            // Either the finish or the core may bound an individual end.
            if delta.cross(a.dir).abs() > eps
                || !(0.39..=0.66).contains(&(across / stem.wall.thickness))
                || !(0.39..=0.66).contains(&(depth / other.wall.thickness))
                || (a.wall.thickness - other.wall.thickness).abs() > 0.25 * other.wall.thickness
            {
                continue;
            }
            if match_.replace((other, stem)).is_some() {
                return None;
            }
        }
    }
    let (other, stem) = match_?;
    if intersects_aperture(
        portals,
        (other.tip + stem.tip) * 0.5,
        other.dir,
        stem.dir,
        other.tip.distance(center) * 0.5 + eps,
        stem.tip.distance(center) * 0.5 + eps,
    ) {
        return None;
    }
    Some((other, cover(cells, center, other.tip, stem.tip, eps)?))
}

pub(super) fn hub(g: &mut Graph, center: Point, arms: [Arm; 3], id: &str, mut sources: Vec<&str>) {
    sources.sort_unstable();
    sources.dedup();
    let hub = g.node(center);
    for (k, arm) in arms.iter().enumerate() {
        if let Some(row) = g.link(arm.at, hub, &[]) {
            row["connectionId"] = json!(id);
            row["connectionKind"] = json!("SourceBackedPartitionT");
            row["materialWallIds"] = json!([0, 1, 2].map(|j| &arms[(k + j) % 3].wall.id));
            row["sourceIds"] = json!(sources);
        }
    }
}
