//! Classify existing simple outer walks made entirely of measured exterior
//! cores. This pass cannot create a span, close a gap or move a threshold.
use super::*;
use crate::layers::named_exterior_wall;
use crate::model::{Primitive, Shape};
use crate::placement::exterior_cores::{is_finite_batt, is_white_stock};

fn opposed_faces(wall: &Wall, ink: &HashMap<&str, &Primitive>, eps: f64) -> bool {
    let [a, b] = wall.source_ids.as_slice() else {
        return false;
    };
    let span = wall.end - wall.start;
    let len = span.norm();
    if len <= eps || wall.thickness <= eps || wall.curve.is_some() {
        return false;
    }
    let axis = span.unit();
    let rail = |id: &str| {
        let p = *ink.get(id)?;
        let layer = named_exterior_wall(p)?;
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let [x, y] = [start, end].map(|p| p - wall.start);
        let [u, v] = [x, y].map(|p| axis.dot(p));
        let [s, t] = [x, y].map(|p| axis.cross(p));
        // A split portion can use a longer rail. Extrapolation beyond a
        // measured endpoint or accepting two strokes on one side is unsafe.
        (u.min(v) <= eps
            && u.max(v) >= len - eps
            && (s - t).abs() <= eps
            && (s.abs() - wall.thickness * 0.5).abs() <= eps)
            .then_some((layer, s))
    };
    matches!((rail(a), rail(b)), (Some((l, s)), Some((r, t))) if l == r && s * t < 0.)
}

fn supported(e: &ConnectionEdge, openings: &HashMap<&str, OpeningKind>) -> bool {
    if e.wall_ids.is_empty() || e.source_ids.is_empty() || e.adds_wall_material {
        return false;
    }
    match e.kind {
        ConnectionKind::Wall | ConnectionKind::MeasuredCorner => {
            e.contributes_wall_material && e.opening_ids.is_empty()
        }
        ConnectionKind::MaskedStockContact => {
            !e.contributes_wall_material && e.evidence == batt_thresholds::MASKED_SEAM
        }
        ConnectionKind::DoorThreshold
        | ConnectionKind::WindowThreshold
        | ConnectionKind::WindowCornerContact => {
            let [id] = e.opening_ids.as_slice() else {
                return false;
            };
            let kind = if e.kind == ConnectionKind::DoorThreshold {
                OpeningKind::Door
            } else {
                OpeningKind::Window
            };
            !e.contributes_wall_material && openings.get(id.as_str()) == Some(&kind)
        }
        _ => false,
    }
}

pub(super) fn classify(page: &PageScan, report: &mut ConnectionPass) {
    let unresolved = |b: &BoundaryCandidate| b.exterior_status == "exterior_role_unresolved";
    if !report.boundary_candidates.iter().any(unresolved)
        || !page
            .walls
            .iter()
            .any(|w| is_finite_batt(w) || is_white_stock(w))
    {
        return;
    }
    let Some(ds) = page
        .placement_decisions
        .as_ref()
        .filter(|d| d.len() == page.walls.len())
    else {
        return;
    };
    let ink = page
        .primitives
        .iter()
        .filter(|p| matches!(p.shape, Shape::Line { .. }))
        .map(|p| (p.id.as_str(), p))
        .collect::<HashMap<_, _>>();
    let eps = epsilon(page);
    let stock: HashSet<_> = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(w, d)| {
            (is_finite_batt(w) || is_white_stock(w))
                && w.id == d.wall_id
                && d.status == WallStatus::Ready
                && d.reason == WallReason::SourceBoundedExteriorCore
                && d.placement_extent.is_none()
                && opposed_faces(w, &ink, eps)
        })
        .map(|(w, _)| w.id.as_str())
        .collect();
    let openings = page
        .openings
        .iter()
        .map(|o| (o.id.as_str(), o.kind))
        .collect();
    // A competing continuation along the exterior layer invalidates the
    // classification. Branching interior partitions are expected.
    let mut degree: HashMap<&str, usize> = HashMap::new();
    let mut eligible = HashSet::new();
    for e in &report.edges {
        if e.wall_ids.is_empty() || !e.wall_ids.iter().all(|id| stock.contains(id.as_str())) {
            continue;
        }
        for id in [&e.start_node_id, &e.end_node_id] {
            *degree.entry(id.as_str()).or_default() += 1;
        }
        if supported(e, &openings) {
            eligible.insert(e.id.as_str());
        }
    }
    for b in report
        .boundary_candidates
        .iter_mut()
        .filter(|b| unresolved(b))
    {
        if b.wall_ids.len() >= 3
            && !b.opening_ids.is_empty()
            && b.edge_ids.iter().all(|id| eligible.contains(id.as_str()))
            && b.node_ids
                .iter()
                .all(|id| degree.get(id.as_str()) == Some(&2))
        {
            b.exterior_status = "source_authored_exterior_wall_axis_cycle".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyEvidence;

    #[test]
    fn two_structural_faces_must_cover_the_whole_rotated_span() {
        let axis = Point::new(0.6, 0.8);
        let across = Point::new(-0.8, 0.6);
        let origin = Point::new(10., 22.);
        let wall = Wall {
            id: "test".into(),
            page: 1,
            start: origin,
            end: origin + axis * 50.,
            thickness: 6.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["a".into(), "b".into()],
            requires_review: true,
        };
        let rail = |id: &str, layer: &str, length: f64, offset: f64| Primitive {
            id: id.into(),
            layer: Some(layer.into()),
            stroke_width: Some(0.2),
            layer_category_override: None,
            shape: Shape::Line {
                start: origin + axis * length + across * offset,
                end: origin - axis * 2. + across * offset,
            },
        };
        let a = rail("a", "Exterior wall", 58., 3.);
        for (layer, len, offset, expected) in [
            ("Exterior wall", 50., -3., true),
            ("Exterior wall", 49.99, -3., false),
            ("Exterior wall", 50., 3., false),
            ("Wall", 50., -3., false),
            ("Exterior wall furniture", 50., -3., false),
        ] {
            let b = rail("b", layer, len, offset);
            assert_eq!(
                opposed_faces(&wall, &HashMap::from([("a", &a), ("b", &b)]), 1e-10),
                expected
            );
        }
    }
}
