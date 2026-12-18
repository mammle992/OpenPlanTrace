//! Native rectangular fills painted as two independent triangles.
//! The importer checks opacity and clipping before pairing, then checks
//! later paint against the *combined* rectangle at the second paint order.
use crate::model::{BodyEvidence, PageScan, Point, Shape, Wall};
use std::collections::{HashMap, HashSet};

/// Certain CAD exporters first stroke the entire contour and then repeat
/// every vertex as one solid path. Only inscribed, visible portions of this
/// duplicate contour can establish a body. A repeated pen width alone
/// would also admit borders, title rules and furniture.
pub(crate) fn outlined(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    let Some(inventory) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    if !(6..=512).contains(&inventory.visible_panels.len())
        || page.primitives.len() > 20_000
        || inventory
            .visible_panels
            .iter()
            .any(|p| p.source_ids.len() != 1)
    {
        return vec![];
    }
    let blocked: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut strokes = HashMap::new();
    let mut marked = HashMap::new();
    let mut budget = 80_000usize;
    for p in &page.primitives {
        let Shape::Polyline {
            points,
            closed: true,
            filled,
        } = &p.shape
        else {
            continue;
        };
        if p.layer.is_some()
            || p.layer_category_override.is_some()
            || blocked.contains(&p.id)
            || !p.id.starts_with("pdf:")
            || !p.id.ends_with(":subpath:1")
            || !(5..=98).contains(&points.len())
        {
            continue;
        }
        let Some(left) = budget.checked_sub(points.len()) else {
            return vec![];
        };
        budget = left;
        let mut path: Vec<_> = points.iter().copied().map(super::point_key).collect();
        if !*filled && path.first() == path.last() {
            path.pop();
            strokes
                .entry(path)
                .and_modify(|s| *s = None)
                .or_insert(Some(&p.id));
        } else if *filled && let Some(Some(id)) = strokes.get(&path) {
            marked.insert(&p.id, *id);
        }
    }
    let bodies: Vec<_> = inventory
        .visible_panels
        .iter()
        .filter_map(|p| {
            let source = &p.source_ids[0];
            let outline = *marked.get(source)?;
            let [a, _, b, _] = p.corners;
            let (w, h) = (b.x - a.x, b.y - a.y);
            let t = w.min(h);
            if t <= 1e-5 || !(3.0..=80.0).contains(&(w.max(h) / t)) {
                return None;
            }
            Some((source, outline, a, b, h > w, t))
        })
        .collect();
    if bodies.len() < 6 {
        return vec![];
    }
    // Require at least two large, independently outlined paths with
    // perpendicular returns at the same gauge. A thinner partition must
    // also be attested by a second, independent stroked and filled path.
    let mut returned = Vec::new();
    for &(id, outline, a, b, vert, t) in &bodies {
        if !vert
            && bodies.iter().any(|&(peer, _, c, d, v, g)| {
                v && peer == id
                    && (t - g).abs() <= t * 0.02
                    && (d.y - a.y).abs().min((c.y - b.y).abs()) <= 0.005 * t
                    && (d.x - a.x).abs().min((b.x - c.x).abs()) <= 0.005 * t
            })
        {
            returned.push((id, outline, t));
        }
    }
    returned.sort_by(|a, b| b.2.total_cmp(&a.2));
    let Some(&(id, back, gauge)) = returned.iter().find(|&&(id, _, g)| {
        returned
            .iter()
            .any(|&(peer, _, t)| id != peer && (t - g).abs() <= 0.02 * g)
    }) else {
        return vec![];
    };
    let Some(&(peer, other, _)) = returned
        .iter()
        .find(|&&(s, _, t)| s != id && (gauge - t).abs() <= 0.02 * gauge)
    else {
        return vec![];
    };
    if !bodies
        .iter()
        .any(|&(s, _, _, _, _, g)| s != peer && s != id && (gauge - g).abs() <= gauge * 0.02)
        || !bodies.iter().any(|&(s, _, _, _, _, g)| {
            (0.4..0.8).contains(&(g / gauge))
                && bodies
                    .iter()
                    .any(|&(j, _, _, _, _, t)| j != s && (t - g).abs() <= 0.02 * g)
        })
    {
        return vec![];
    }
    let mut out = vec![];
    for &(fill, stroke, a, b, vertical, t) in &bodies {
        let major = (t - gauge).abs() <= 0.02 * gauge;
        let length = (b.x - a.x).max(b.y - a.y);
        if length < 4. * t || !major && (!(0.4..0.8).contains(&(t / gauge)) || length < 8. * t) {
            continue;
        }
        let Some(&(match_fill, match_stroke, _, _, _, _)) = bodies
            .iter()
            .find(|&&(s, _, _, _, _, g)| s != fill && (t - g).abs() <= 0.02 * t)
        else {
            continue;
        };
        let center = (a + b) * 0.5;
        let (start, end) = if vertical {
            (Point::new(center.x, a.y), Point::new(center.x, b.y))
        } else {
            (Point::new(a.x, center.y), Point::new(b.x, center.y))
        };
        let support = [id, back, peer, other, stroke, match_fill, match_stroke]
            .into_iter()
            .filter(|&s| s != fill)
            .cloned()
            .collect();
        out.push((
            Wall {
                id: String::new(),
                page: page.page_number,
                start,
                end,
                thickness: t,
                body: BodyEvidence::FilledBody,
                curve: None,
                source_ids: vec![fill.clone()],
                requires_review: true,
            },
            support,
        ));
    }
    out
}

/// The compound path route is restricted to named architectural wall
/// pattern layers. Generic wall lines and free-standing hatches do not
/// establish the role of a gray compound fill.
pub(crate) fn accepts(layer: &str) -> bool {
    if layer.len() > 128 || !layer.is_ascii() {
        return false;
    }
    let (mut wall, mut pattern) = (false, false);
    for token in layer
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
    {
        match token {
            "" | "a" | "arch" | "architectural" | "int" | "ext" | "interior" | "exterior" => {}
            "wall" | "walls" | "partition" | "partitions" => wall = true,
            "patt" | "pattern" | "fill" | "hatch" | "poche" => pattern = true,
            _ => return false,
        }
    }
    wall && pattern
}

/// Normalize winding, start vertex and an optional explicit closing segment.
/// Return the right-angle corner and the common diagonal ordered by x.
fn triangle(points: &[Point]) -> Option<(Point, [Point; 2])> {
    let (a, b, c) = match points {
        &[a, b, c] => (a, b, c),
        &[a, b, c, close] if a == close => (a, b, c),
        _ => return None,
    };
    if [a, b, c]
        .iter()
        .any(|p| !p.finite() || p.x.abs().max(p.y.abs()) > 1e9)
    {
        return None;
    }
    for (corner, p, q) in [(a, b, c), (b, c, a), (c, a, b)] {
        if p.x != q.x
            && p.y != q.y
            && ((p.x == corner.x && q.y == corner.y) || (p.y == corner.y && q.x == corner.x))
        {
            return Some((corner, if p.x < q.x { [p, q] } else { [q, p] }));
        }
    }
    None
}

/// Shared bounds alone can also describe overlapping triangles. Require
/// opposite corners across one exactly coincident diagonal, without snapping.
pub(crate) fn rectangle(a: &[Point], b: &[Point]) -> Option<[Point; 4]> {
    let (first, diagonal) = triangle(a)?;
    let (second, other) = triangle(b)?;
    if first == second || diagonal != other {
        return None;
    }
    let [l, r] = diagonal;
    let (top, bottom) = (l.y.min(r.y), l.y.max(r.y));
    Some([
        Point::new(l.x, top),
        Point::new(r.x, top),
        Point::new(r.x, bottom),
        Point::new(l.x, bottom),
    ])
}

type Paint = (String, u64, Vec<Point>);

fn consecutive(a: &Paint, b: &Paint) -> Option<[Point; 4]> {
    if a.1.checked_add(2) != Some(b.1) || a.0 == b.0 {
        return None;
    }
    rectangle(&a.2, &b.2)
}

pub(crate) fn pairs(inputs: &[Paint]) -> Vec<(String, String, u64, [Point; 4])> {
    let mut out = Vec::new();
    for (i, w) in inputs.windows(2).enumerate() {
        let (a, b) = (&w[0], &w[1]);
        let Some(rect) = consecutive(a, b) else {
            continue;
        };
        // Reject ambiguous redraws and multiple subpaths at either paint
        // order. One triangle must never support two different pairs.
        if (i > 0 && (inputs[i - 1].1 == a.1 || consecutive(&inputs[i - 1], a).is_some()))
            || inputs
                .get(i + 2)
                .is_some_and(|next| next.1 == b.1 || consecutive(b, next).is_some())
        {
            continue;
        }
        out.push((a.0.clone(), b.0.clone(), b.1, rect));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_width_and_independently_repeated_returns_are_both_required() {
        use crate::{finish_visibility::PaintHistory, model::Primitive};
        let (mut page, _) = super::super::painted_junctions::tests::fixture(0., 1., false);
        page.primitives.clear();
        let mut history = PaintHistory::default();
        for i in 0..5 {
            let t = if i < 3 { 5. } else { 3. };
            let y = i as f64 * 100.;
            let mut pts: Vec<_> = [
                (0., 0.),
                (65., 0.),
                (65., 55.),
                (65. - t, 55.),
                (65. - t, t),
                (0., t),
            ]
            .map(|(u, v)| Point::new(u, v + y))
            .to_vec();
            for filled in [false, true] {
                let n = page.primitives.len() + 1;
                let id = format!("pdf:p1:path:{n}:subpath:1");
                if filled {
                    pts.pop();
                    history.record_panel(&id, 2 * n as u64, &pts);
                } else {
                    pts.push(pts[0]);
                }
                page.primitives.push(Primitive {
                    id,
                    layer: None,
                    layer_category_override: None,
                    stroke_width: None,
                    shape: Shape::Polyline {
                        points: pts.clone(),
                        closed: true,
                        filled,
                    },
                });
            }
        }
        page.finish_visibility = Some(history.certify_with_optional(1, vec![], vec![]));
        assert_eq!(outlined(&page).len(), 10);
        page.primitives[0].layer = Some("furniture".into());
        assert!(outlined(&page).is_empty());
        page.primitives[0].layer = None;
        if let Shape::Polyline { points, .. } = &mut page.primitives[6].shape {
            points[2].y += 0.0001;
        }
        assert!(outlined(&page).is_empty());
    }

    fn corners() -> [Point; 4] {
        [
            Point::new(2.25, 1.5),
            Point::new(9., 1.5),
            Point::new(9., 68.),
            Point::new(2.25, 68.),
        ]
    }

    #[test]
    fn compound_stock_requires_a_dedicated_wall_pattern_layer() {
        for valid in ["A-Wall-Patt", "Architectural Walls Poche", "partition_fill"] {
            assert!(accepts(valid));
        }
        for unrelated in [
            "wall",
            "fill",
            "A-Glaz",
            "A-Wall-glass-hatch",
            "wall-hatch-ELEV",
            "A-Wall-Door-PATT",
            "A-Wall-PATT-furniture",
            "A-Wall-Demo-HATCH",
        ] {
            assert!(!accepts(unrelated));
        }
    }

    #[test]
    fn both_diagonals_normalize_to_the_same_rectangle() {
        let [a, b, c, d] = corners();
        assert_eq!(rectangle(&[a, d, c], &[b, c, a, b]), Some(corners()));
        assert_eq!(rectangle(&[d, a, b], &[b, d, c]), Some(corners()));
        assert_eq!(rectangle(&[c, b, a], &[d, a, c]), Some(corners()));
    }

    #[test]
    fn rejects_overlap_seam_mismatch_degenerate_or_extra_geometry() {
        let [a, b, c, d] = corners();
        let first = [a, b, c];
        for wrong in [
            vec![a, c, b],
            vec![a, b, d],
            vec![a, d, Point::new(c.x + 1e-9, c.y)],
            vec![a, d, d],
            vec![a, d, c, b],
            vec![a, d, Point::new(f64::NAN, c.y)],
        ] {
            assert!(rectangle(&first, &wrong).is_none());
        }
        let far = [a, b, c, d].map(|p| Point::new(p.x + 1e12, p.y));
        assert!(rectangle(&far[..3], &[far[0], far[2], far[3]]).is_none());
    }

    #[test]
    fn pairs_only_distinct_unambiguous_immediately_successive_paints() {
        let [a, b, c, d] = corners();
        let left = ("left".to_string(), 20, vec![a, d, c]);
        let right = ("right".to_string(), 22, vec![b, a, c]);
        assert_eq!(
            pairs(&[left.clone(), right.clone()]),
            vec![(left.0.clone(), right.0.clone(), 22, corners())]
        );
        for invalid in [
            (right.0.clone(), 20, right.2.clone()),
            (right.0.clone(), 24, right.2.clone()),
            (left.0.clone(), 22, right.2.clone()),
        ] {
            assert!(pairs(&[left.clone(), invalid]).is_empty());
        }
        let repeat = ("repeat".to_string(), 24, left.2.clone());
        assert!(pairs(&[left, right, repeat]).is_empty());
    }
}
