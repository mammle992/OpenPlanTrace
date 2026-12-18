//! A sliding door's signed full stop is solid only on the side facing
//! away from the opening. Never use the split mouth or the track as stock.
use super::*;
use crate::{
    model::{Opening, OpeningEvidence, OpeningKind},
    placement::insulation,
};

pub(super) fn eligible(o: &Opening) -> bool {
    o.kind == OpeningKind::Door && o.evidence == OpeningEvidence::SignedGlazedPocketDoor
}

pub(super) fn recover(
    page: &PageScan,
    o: &Opening,
    ink: &HashMap<&str, &Primitive>,
) -> Option<(Wall, Vec<String>)> {
    let span = o.start.distance(o.end);
    let axis = (o.start - o.end).unit();
    let mut caps = o.source_ids.iter().filter_map(|id| {
        let p = ink.get(id.as_str())?;
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let width = start.distance(end);
        (interior_layer(p.layer.as_deref()?)
            && (0.1 * span..0.4 * span).contains(&width)
            && p.stroke_width? > 0.
            && (start - end).dot(axis).abs() < span * 1e-8
            && ((start + end) * 0.5).distance(o.start) < span * 1e-5)
            .then_some((*p, start, end))
    });
    let (cap, a, b) = caps.next()?;
    if caps.next().is_some() {
        return None;
    }
    let width = a.distance(b);
    let start = (a + b) * 0.5;
    let eps = width * 1e-8;
    let face = |at: Point| {
        let mut rows = ink.values().filter_map(|p| {
            if p.layer != cap.layer || p.stroke_width != cap.stroke_width {
                return None;
            }
            let Shape::Line { start, end } = p.shape else {
                return None;
            };
            let far = if start.distance(at) <= eps {
                end
            } else if end.distance(at) <= eps {
                start
            } else {
                return None;
            };
            let v = far - at;
            (v.cross(axis).abs() <= eps && v.dot(axis) > width).then_some((p.id.as_str(), far))
        });
        let one = rows.next()?;
        rows.next().is_none().then_some(one)
    };
    let (left, c) = face(a)?;
    let (right, d) = face(b)?;
    let end = (c + d) * 0.5;
    if (c - d).dot(axis).abs() > eps
        || (end - start).cross(axis).abs() > eps
        || draw_path(left) == draw_path(right)
    {
        return None;
    }
    let wall = Wall {
        id: format!("{PREFIX}stop:{}", o.id),
        page: page.page_number,
        start,
        end,
        thickness: width,
        body: BodyEvidence::ParallelFaces,
        curve: None,
        source_ids: vec![left.into(), right.into()],
        requires_review: true,
    };
    let mut tiles = page.material_tiles.iter().filter(|t| {
        t.layer == cap.layer
            && [a, b, c, d]
                .into_iter()
                .all(|v| t.outline.iter().any(|p| p.distance(v) <= eps))
            && crate::input::partition_batt_fragments::short_pier(
                start.distance(end),
                t.repeat.norm(),
                width,
            )
            && insulation::aligned_tile_row(&wall, t, 3e-5, 1.5, 0.001)
            && insulation::batting(&t.strokes)
    });
    let tile = tiles.next()?;
    if tiles.next().is_some() {
        return None;
    }
    // Confirm both finish faces end at the same two stations, equally
    // spaced from the batt, with the same pen as the two structural rails.
    let mut sources = vec![left.into(), right.into(), cap.id.clone(), tile.id.clone()];
    let mut offset = None;
    for at in [a, b] {
        let outward = (at - start).unit();
        let mut strips = ink.values().filter_map(|p| {
            if p.layer != cap.layer || p.stroke_width != cap.stroke_width {
                return None;
            }
            let Shape::Line { start: s, end: e } = p.shape else {
                return None;
            };
            let anchor = if s.distance(at) <= eps {
                e
            } else if e.distance(at) <= eps {
                s
            } else {
                return None;
            };
            let v = anchor - at;
            (v.cross(outward).abs() <= eps
                && (0.04 * width..=0.2 * width).contains(&v.dot(outward)))
            .then_some((p.id.as_str(), anchor))
        });
        let (lip, anchor) = strips.next()?;
        let delta = anchor.distance(at);
        if strips.next().is_some() || (delta - *offset.get_or_insert(delta)).abs() > eps {
            return None;
        }
        let (outer, far) = face(anchor)?;
        if (far - end).dot(axis).abs() > eps {
            return None;
        }
        sources.extend([lip.to_owned(), outer.to_owned()]);
    }
    sources.sort_unstable();
    Some((wall, sources))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solid_stop_requires_both_finishes_batt_and_exact_door_cap() {
        for case in 0..6 {
            let mut page = super::super::super::tests::sample(false, 0.);
            let p = Point::new;
            let t = &mut page.material_tiles[0];
            t.outline[1].x = 238.;
            t.outline[2].x = 238.;
            let mut door = crate::openings::physical_jambs::tests::fixture().2;
            door.evidence = OpeningEvidence::SignedGlazedPocketDoor;
            door.start = p(238., 140.);
            door.end = p(288., 140.);
            door.source_ids = vec!["cap".into()];
            let line = |id: &str, start, end| Primitive {
                id: id.into(),
                shape: Shape::Line { start, end },
                layer: t.layer.clone(),
                layer_category_override: None,
                stroke_width: Some(0.5),
            };
            let mut ink = vec![line("cap", p(238., 135.), p(238., 145.))];
            for y in [135., 145., 134., 146.] {
                ink.push(line(&format!("face{y}"), p(220., y), p(238., y)));
            }
            ink.push(line("lip1", p(238., 135.), p(238., 134.)));
            ink.push(line("lip2", p(238., 146.), p(238., 145.)));
            match case {
                0 => (),
                1 => {
                    ink.pop();
                }
                2 => ink[1].stroke_width = None,
                3 => t.outline[0].x += 1.,
                4 => door.end = p(188., 140.),
                _ => door.source_ids.clear(),
            }
            let map = ink.iter().map(|p| (p.id.as_str(), p)).collect();
            assert_eq!(
                recover(&page, &door, &map).is_some(),
                case == 0,
                "case {case}"
            );
        }
    }
}
