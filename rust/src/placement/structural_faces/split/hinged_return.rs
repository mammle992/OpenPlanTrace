//! On the other side of a measured doorway, a short return can have
//! fewer than two repeats. Require the exact same core as the ready side,
//! continuous source rails and the two independent terminal strokes.
use super::*;
use crate::{
    model::{Opening, OpeningEvidence, OpeningKind},
    placement::insulation,
};

pub(super) fn eligible(o: &Opening) -> bool {
    o.kind == OpeningKind::Door
        && o.evidence == OpeningEvidence::FiniteJambSwing
        && o.physical_jambs.as_ref().is_some_and(|j| j.revision == 3)
}

fn rails(
    o: &Opening,
    layer: &str,
    w: &Wall,
    ink: &HashMap<&str, &Primitive>,
    repeated_casing: bool,
) -> Option<Vec<String>> {
    let j = o.physical_jambs.as_ref()?;
    let axis = (w.end - w.start).unit();
    let length = w.start.distance(w.end);
    let half = w.thickness * 0.5;
    let eps = roundoff(w);
    let local = |p: Point| Point::new((p - w.start).dot(axis), axis.cross(p - w.start));
    let mut faces = [vec![], vec![]];
    let mut caps = vec![];
    for p in ink.values() {
        if p.layer.as_deref() != Some(layer) {
            continue;
        }
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let [a, b] = [local(start), local(end)];
        let id = &p.id;
        if (a.y - b.y).abs() <= eps
            && (a.y.abs() - half).abs() <= eps
            && a.x.min(b.x) >= -eps
            && a.x.max(b.x) <= length + eps
            && (a.x - b.x).abs() > eps
        {
            faces[usize::from(a.y > 0.)].push((a.x.min(b.x), a.x.max(b.x), id, p.stroke_width));
        } else if a.x.abs().max(b.x.abs()) <= eps
            && a.y.abs().max(b.y.abs()) <= half + eps
            && p.stroke_width.is_some()
            && (o.source_ids.contains(id) || j.cap_source_ids.contains(id))
        {
            caps.push((a.y.min(b.y), a.y.max(b.y), id, p.stroke_width));
        }
    }
    let complete = |row: &mut Vec<(f64, f64, &String, Option<f64>)>, lo: f64, hi: f64| {
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        (1..=2).contains(&row.len())
            && (row[0].0 - lo).abs() <= eps
            && (row.last().unwrap().1 - hi).abs() <= eps
            && row.windows(2).all(|s| (s[0].1 - s[1].0).abs() <= eps)
    };
    // Glazing/casing lines can retrace one structural cap half. Only the
    // independently measured pen may prove that cap. Ignore a lighter
    // casing only when its whole interval exactly matches the heavy stroke.
    if repeated_casing {
        let pen = caps
            .iter()
            .filter(|v| j.cap_source_ids.contains(v.2))
            .filter_map(|v| v.3)
            .max_by(f64::total_cmp)?;
        let structural: Vec<_> = caps
            .iter()
            .filter(|v| v.3 == Some(pen))
            .map(|v| (v.0, v.1))
            .collect();
        caps.retain(|v| v.3 >= Some(pen) || !structural.contains(&(v.0, v.1)));
    }
    if caps.len() != 2 || !complete(&mut caps, -half, half) {
        return None;
    }
    let pen = caps[0].3;
    // A visible face can be retraced over the original, now masked paint.
    // Select the pen only on an identical interval. Duplicated visible
    // strokes, partly overlapping rails and gaps still fail.
    for face in &mut faces {
        if face.len() > 4 {
            return None;
        }
        let visible: Vec<_> = face
            .iter()
            .filter(|l| l.3 == pen)
            .map(|l| (l.0, l.1))
            .collect();
        face.retain(|l| l.3.is_some() || !visible.contains(&(l.0, l.1)));
    }
    if !faces.iter_mut().all(|row| complete(row, 0., length))
        || caps[1].3 != pen
        || !faces.iter().any(|row| row.iter().all(|v| v.3 == pen))
        || !caps.iter().any(|v| j.cap_source_ids.contains(v.2))
        || !caps.iter().any(|v| o.source_ids.contains(v.2))
    {
        return None;
    }
    let mut ids = vec![];
    for (_, _, id, _) in faces.into_iter().flatten().chain(caps) {
        if ids.iter().any(|v: &String| draw_path(v) == draw_path(id)) {
            return None;
        }
        ids.push(id.clone());
    }
    Some(ids)
}

pub(super) fn recover(
    page: &PageScan,
    o: &Opening,
    ink: &HashMap<&str, &Primitive>,
    repeated_casing: bool,
) -> Option<Assembly> {
    let j = o.physical_jambs.as_ref()?;
    if !interior_layer(&j.source_layer) {
        return None;
    }
    let mut sides = page
        .walls
        .iter()
        .zip(page.placement_decisions.as_ref()?)
        .filter_map(|(w, d)| {
            if d.status != WallStatus::Ready
                || d.reason != REASON
                || !d.support_wall_ids.contains(&j.host_wall_id)
            {
                return None;
            }
            let e = d.placement_extent.as_ref()?;
            let core = effective_wall(w, Some(d)).into_owned();
            let axis = (o.end - o.start).unit();
            let eps = roundoff(w);
            if (e.end - e.start).cross(axis).abs() > eps {
                return None;
            }
            let signed = |p: Point| (p - o.start).dot(axis);
            let a = signed(e.start);
            let b = signed(e.end);
            let span = o.start.distance(o.end);
            let (at, direction) = if (a.min(b) - span).abs() <= eps {
                (o.start, axis * (-1.))
            } else if a.max(b).abs() <= eps {
                (o.end, axis)
            } else {
                return None;
            };
            let offset = Point::new(-axis.y, axis.x) * axis.cross(e.start - o.start);
            (offset.norm() <= 0.2 * core.thickness).then_some((core, d, at + offset, direction))
        });
    let (opposite, d, start, axis) = sides.next()?;
    if sides.next().is_some() {
        return None;
    }
    let source = page.material_tiles.iter().find(|t| {
        d.support_source_ids.contains(&t.id) && t.layer.as_deref() == Some(&j.source_layer)
    })?;
    let width = opposite.thickness;
    let eps = roundoff(&opposite);
    let mut matches = page.material_tiles.iter().filter_map(|t| {
        if t.layer != source.layer
            || t.across != source.across
            || t.repeat != source.repeat
            || t.strokes != source.strokes
        {
            return None;
        }
        let depth = t
            .outline
            .iter()
            .map(|p| (*p - start).dot(axis))
            .fold(0., f64::max);
        if !(1.0..2.).contains(&(depth / t.repeat.norm())) || !(1.0..2.).contains(&(depth / width))
        {
            return None;
        }
        let end = start + axis * depth;
        let exact = corners(start, end, width)
            .into_iter()
            .all(|p| t.outline.iter().any(|q| p.distance(*q) <= eps));
        exact.then_some((t, end))
    });
    let (tile, end) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let mut wall = Wall {
        id: format!("{PREFIX}return:{}", o.id),
        start,
        end,
        source_ids: vec![],
        ..opposite.clone()
    };
    if !insulation::aligned_tile_row(&wall, tile, 3e-5, 1., 0.001) {
        return None;
    }
    let mut sources = rails(o, &j.source_layer, &wall, ink, repeated_casing)?;
    wall.source_ids = sources[..sources.len() - 2].to_vec();
    sources.extend([tile.id.clone(), source.id.clone()]);
    sources.sort_unstable();
    Some(Assembly {
        walls: vec![wall],
        parents: vec![opposite.id],
        sources,
        openings: vec![o.id.clone()],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openings::physical_jambs::{PhysicalJambEvidence, tests::fixture};
    #[test]
    fn partial_return_needs_an_exact_cover_and_both_measured_cap_halves() {
        let p = Point::new;
        let (_, mut wall, mut door) = fixture();
        wall.start = p(50., 75.);
        wall.end = p(62., 75.);
        door.source_ids = vec!["upper".into(), "casing".into()];
        let layer = "A-WALL-INTERIOR";
        door.physical_jambs = Some(PhysicalJambEvidence {
            revision: 3,
            host_wall_id: wall.id.clone(),
            original_start: door.start,
            original_end: door.end,
            source_layer: layer.into(),
            rail_source_ids: vec![],
            cap_source_ids: vec!["lower".into()],
        });
        let line = |id: &str, start, end| Primitive {
            id: id.into(),
            shape: Shape::Line { start, end },
            layer: Some(layer.into()),
            layer_category_override: None,
            stroke_width: Some(0.5),
        };
        for case in 0..10 {
            let mut ink = vec![
                line("upper", p(50., 70.), p(50., 73.)),
                line("lower", p(50., 73.), p(50., 80.)),
                line("face", p(50., 70.), p(62., 70.)),
                line("long", p(50., 80.), p(60., 80.)),
                line("tip", p(60., 80.), p(62., 80.)),
            ];
            match case {
                0 => (),
                1 => {
                    ink.pop();
                }
                2 => ink[1].stroke_width = None,
                3 => ink[4] = line("tip", p(60.001, 80.), p(62., 80.)),
                4 => ink[3].layer = Some("FURNITURE".into()),
                5 => ink.push(line("duplicate", p(50., 70.), p(62., 70.))),
                6 => {
                    let mut original = line("underpainting", p(50., 70.), p(62., 70.));
                    original.stroke_width = None;
                    ink.push(original);
                }
                _ => {
                    let mut casing = line(
                        "casing",
                        p(50., 70.),
                        p(50., if case == 9 { 72. } else { 73. }),
                    );
                    casing.stroke_width = Some(if case == 8 { 0.5 } else { 0.1 });
                    ink.push(casing);
                }
            }
            let map = ink.iter().map(|p| (p.id.as_str(), p)).collect();
            assert_eq!(
                rails(&door, layer, &wall, &map, true).is_some(),
                matches!(case, 0 | 6 | 7),
                "case {case}"
            );
            assert_eq!(
                rails(&door, layer, &wall, &map, false).is_some(),
                matches!(case, 0 | 6)
            );
        }
    }
}
