//! Disambiguate the two radii of a quarter swing when the open leaf itself
//! was selected as a wall. The alternate radius needs a complete rebated
//! casing. Keep the observed lane and the physical frame as separate cuts.
use super::physical_jambs::{PhysicalJambCorrection, PhysicalJambEvidence};
use crate::model::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
struct Line<'a> {
    a: Point,
    b: Point,
    id: &'a str,
    stroked: bool,
}
impl Line<'_> {
    fn matches(&self, a: Point, b: Point, e: f64) -> bool {
        self.a.distance(a).max(self.b.distance(b)) <= e
            || self.a.distance(b).max(self.b.distance(a)) <= e
    }
}

struct Proof {
    leaf: String,
    open: Point,
    closed: Point,
    leaf_source: String,
    ids: Vec<String>,
    frame: PhysicalJambCorrection,
}

fn ordered(w: &Wall, axis: Point) -> [Point; 2] {
    if (w.end - w.start).dot(axis) > 0. {
        [w.start, w.end]
    } else {
        [w.end, w.start]
    }
}

fn unique<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

// Local x runs along the closed leaf, y along the drawn open leaf. A
// rebated jamb steps outward from each short end of the inner lane, then
// turns across the thickness of the leaf until it reaches the swing.
fn measure(
    o: &Opening,
    layer: &str,
    ink: &[Line<'_>],
    walls: &[&Wall],
    open: Point,
    closed: Point,
) -> Option<Proof> {
    let s = &o.swing_observations[0];
    let r = s.hinge.distance(open);
    let eps = r * 0.0015;
    let face = unique(
        ink.iter()
            .filter(|l| l.stroked && l.matches(s.hinge, open, eps)),
    )?;
    let (origin, tip) = if face.a.distance(s.hinge) < eps {
        (face.a, face.b)
    } else {
        (face.b, face.a)
    };
    let y = (tip - origin).unit();
    let mut x = Point::new(-y.y, y.x);
    if x.dot(closed - origin) < 0. {
        x = x * (-1.);
    }
    let at = |a: f64, b: f64| origin + x * a + y * b;
    let station = |p: Point| (p - origin).dot(x);
    let offset = |p: Point| (p - origin).dot(y);
    let length = station(closed);
    if offset(closed).abs() > eps {
        return None;
    }
    let stroke =
        |a, b| unique(ink.iter().filter(|l| l.stroked && l.matches(a, b, eps))).map(|l| l.id);
    let plain = |a, b| unique(ink.iter().filter(|l| l.matches(a, b, eps))).map(|l| l.id);
    let thin = |w: &&Wall| {
        w.body == BodyEvidence::ParallelFaces
            && w.curve.is_none()
            && w.source_ids.len() == 2
            && (0.02 * r..=0.1 * r).contains(&w.thickness)
    };
    let leaf = unique(
        walls
            .iter()
            .copied()
            .filter(thin)
            .filter(|w| w.source_ids.iter().any(|id| id == face.id)),
    )?;
    let t = leaf.thickness;
    let far = tip + x * t;
    let near = origin + x * t;
    let other = stroke(near, far)?;
    let [a, b] = ordered(leaf, y);
    if !leaf.source_ids.iter().any(|id| id == other)
        || a.distance((origin + near) * 0.5) > eps
        || b.distance((tip + far) * 0.5) > eps
    {
        return None;
    }
    let mut ids = vec![
        s.arc_source_id.as_str(),
        face.id,
        other,
        stroke(origin, near)?,
        stroke(tip, far)?,
    ];
    let outer = unique(ink.iter().filter(|l| {
        let (a, b) = (
            station(l.a).min(station(l.b)),
            station(l.a).max(station(l.b)),
        );
        offset(l.a).abs().max(offset(l.b).abs()) <= eps
            && (-0.16 * r..=-0.02 * r).contains(&a)
            && (0.02 * r..=0.16 * r).contains(&(b - length))
    }))?;
    let lo = station(outer.a).min(station(outer.b));
    let hi = station(outer.a).max(station(outer.b));
    let back = unique(ink.iter().filter(|l| {
        l.stroked
            && (-0.42 * r..=-0.12 * r).contains(&offset(l.a))
            && l.matches(at(lo, offset(l.a)), at(hi, offset(l.a)), eps)
    }))?;
    let depth = (offset(back.a) + offset(back.b)) * 0.5;
    let lane = unique(walls.iter().copied().filter(thin).filter(|w| {
        let [a, b] = ordered(w, x);
        (0.002 * r..=0.06 * r).contains(&station(a))
            && (0.002 * r..=0.06 * r).contains(&(length - station(b)))
            && (offset(a) - offset(b)).abs() <= eps
            && (offset(a) + w.thickness * 0.5 + t).abs() <= eps
            && offset(a) - w.thickness * 0.5 > depth + eps
    }))?;
    let [start, end] = ordered(lane, x);
    let (left, right) = (station(start), station(end));
    let inside = -t - lane.thickness;
    for side in [-t, inside] {
        let rail = plain(at(left, side), at(right, side))?;
        if !lane.source_ids.iter().any(|id| id == rail) {
            return None;
        }
        ids.push(rail);
    }
    let mut caps = vec![];
    for (jamb, shoulder, edge) in [(lo, 0., left), (hi, length, right)] {
        let cap = stroke(at(jamb, inside), at(jamb, 0.))?;
        caps.push(cap.to_owned());
        ids.extend([
            cap,
            stroke(at(edge, inside), at(edge, -t))?,
            stroke(at(edge, -t), at(shoulder, -t))?,
            stroke(at(shoulder, -t), at(shoulder, 0.))?,
        ]);
    }
    ids.extend([outer.id, back.id]);
    ids.sort_unstable();
    Some(Proof {
        leaf: leaf.id.clone(),
        open,
        closed,
        leaf_source: face.id.to_owned(),
        ids: ids.into_iter().map(str::to_owned).collect(),
        frame: PhysicalJambCorrection {
            opening_id: o.id.clone(),
            start: at(lo, depth * 0.5),
            end: at(hi, depth * 0.5),
            evidence: PhysicalJambEvidence {
                revision: 2,
                host_wall_id: lane.id.clone(),
                original_start: start,
                original_end: end,
                source_layer: layer.to_owned(),
                rail_source_ids: vec![outer.id.to_owned(), back.id.to_owned()],
                cap_source_ids: caps,
            },
        },
    })
}

fn proofs(
    primitives: &[Primitive],
    walls: &[&Wall],
    observations: &[Opening],
) -> Result<Vec<(usize, Proof)>, String> {
    // Both the inverted input and the corrected observation have exactly
    // one host and one radial stroke. Avoid indexing the page otherwise.
    let eligible = |o: &Opening| {
        let [s] = o.swing_observations.as_slice() else {
            return false;
        };
        o.evidence == OpeningEvidence::FiniteJambSwing
            && o.kind == OpeningKind::Door
            && o.host_wall_ids.len() == 1
            && matches!(
                (s.open_leaf_source_ids.len(), s.closed_leaf_source_ids.len()),
                (0, 1) | (1, 0)
            )
    };
    if !observations.iter().any(eligible) {
        return Ok(vec![]);
    }
    let mut arcs = HashMap::new();
    let mut layers = HashMap::<&str, Vec<Line<'_>>>::new();
    for p in primitives {
        let Some(layer) = p.layer.as_deref() else {
            continue;
        };
        // Explicit modelling layers protect their source walls from
        // door_leaf_walls. Never rotate a cut if that could expose the
        // former leaf as placeable material.
        if !crate::layers::is_named_wall(layer) || p.layer_kind() != LayerKind::Unknown {
            continue;
        }
        match p.shape {
            Shape::Arc {
                center,
                start_angle,
                radius,
                sweep,
            } if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() < 0.01 => {
                let at = |a: f64| center + Point::new(a.cos(), a.sin()) * radius;
                arcs.insert(
                    p.id.as_str(),
                    (layer, at(start_angle), at(start_angle + sweep)),
                );
            }
            Shape::Line { start, end } => layers.entry(layer).or_default().push(Line {
                a: start,
                b: end,
                id: &p.id,
                stroked: p.stroke_width.is_some(),
            }),
            _ => {}
        }
    }
    let mut work = 24_000_000usize;
    let mut found = vec![];
    let mut occupied = HashSet::new();
    let mut shared = HashSet::new();
    for (i, o) in observations.iter().enumerate() {
        for id in &o.host_wall_ids {
            if !occupied.insert(id.as_str()) {
                shared.insert(id.as_str());
            }
        }
        if !eligible(o) {
            continue;
        }
        let s = &o.swing_observations[0];
        let Some(&(layer, a, b)) = arcs.get(s.arc_source_id.as_str()) else {
            continue;
        };
        let Some(lines) = layers.get(layer) else {
            continue;
        };
        work = work
            .checked_sub(lines.len().saturating_add(walls.len()))
            .ok_or("rebated swing lookup budget exceeded")?;
        let radius = s.hinge.distance(a);
        let ink: Vec<_> = lines
            .iter()
            .copied()
            .filter(|l| l.a.distance(s.hinge).max(l.b.distance(s.hinge)) < radius * 1.4)
            .collect();
        let nearby: Vec<_> = walls
            .iter()
            .copied()
            .filter(|w| w.start.distance(s.hinge).max(w.end.distance(s.hinge)) < radius * 1.4)
            .collect();
        work = work
            .checked_sub((ink.len() + nearby.len()).saturating_mul(40))
            .ok_or("rebated swing proof budget exceeded")?;
        if let Some(proof) = unique(
            [[a, b], [b, a]]
                .into_iter()
                .filter_map(|[open, closed]| measure(o, layer, &ink, &nearby, open, closed)),
        ) {
            found.push((i, proof));
        }
    }
    let mut claims = HashSet::new();
    for (_, p) in &found {
        let id = p.frame.evidence.host_wall_id.as_str();
        if !claims.insert(id) {
            shared.insert(id);
        }
    }
    let conflicts: HashSet<_> = shared.into_iter().map(str::to_owned).collect();
    found.retain(|(i, p)| {
        let lane = p.frame.evidence.host_wall_id.as_str();
        !conflicts.contains(lane)
            && !conflicts.contains(&p.leaf)
            && (!occupied.contains(lane) || observations[*i].host_wall_id == lane)
    });
    Ok(found)
}

fn inverted(o: &Opening, p: &Proof) -> bool {
    let s = &o.swing_observations[0];
    o.host_wall_ids.len() == 1
        && o.host_wall_id == p.leaf
        && s.open_leaf_source_ids.is_empty()
        && matches!(s.closed_leaf_source_ids.as_slice(),[id] if id==&p.leaf_source)
        && s.closed_tip == p.open
        && s.open_tip == p.closed
}

pub(super) fn correct(
    page: &Page,
    walls: &[Wall],
    proposals: &mut [Opening],
) -> Result<(), String> {
    let walls: Vec<_> = walls.iter().collect();
    for (i, p) in proofs(&page.primitives, &walls, proposals)? {
        let o = &mut proposals[i];
        if !inverted(o, &p) {
            continue;
        }
        let s = &mut o.swing_observations[0];
        std::mem::swap(&mut s.closed_tip, &mut s.open_tip);
        std::mem::swap(&mut s.closed_leaf_source_ids, &mut s.open_leaf_source_ids);
        let e = p.frame.evidence;
        o.host_wall_id = e.host_wall_id.clone();
        o.host_wall_ids = vec![e.host_wall_id];
        o.start = e.original_start;
        o.end = e.original_end;
        o.source_ids = p.ids;
    }
    Ok(())
}

pub(crate) fn corrections(
    page: &PageScan,
    observations: &[Opening],
) -> Result<Vec<PhysicalJambCorrection>, String> {
    let walls: Vec<_> = page
        .walls
        .iter()
        .chain(
            page.withheld_walls
                .iter()
                .flatten()
                .filter(|w| w.reason == WallSelectionReason::DoorLeaf)
                .map(|w| &w.wall),
        )
        .collect();
    let mut out = vec![];
    for (i, p) in proofs(&page.primitives, &walls, observations)? {
        let o = &observations[i];
        let s = &o.swing_observations[0];
        let e = &p.frame.evidence;
        if inverted(o, &p) {
            return Err(format!("door hosted on its own drawn leaf: {}", o.id));
        }
        // A pre-existing correctly oriented swing can use a different set
        // of witnesses. It gets no v2 frame, so a forged frame still fails
        // comparison with the replayed opening.
        if o.host_wall_id != e.host_wall_id || o.host_wall_ids.len() != 1 || o.source_ids != p.ids {
            continue;
        }
        if !o.requires_review
            || o.start != e.original_start
            || o.end != e.original_end
            || s.open_tip != p.open
            || s.closed_tip != p.closed
            || s.open_leaf_source_ids != [p.leaf_source]
            || !s.closed_leaf_source_ids.is_empty()
        {
            return Err(format!(
                "rebated door disagrees with measured frame: {}",
                o.id
            ));
        }
        out.push(p.frame);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    fn scene(rotated: bool) -> (Vec<Primitive>, Vec<Wall>, Opening) {
        let at = |a, b| {
            if rotated {
                Point::new(40. - 2. * b, 23. + 2. * a)
            } else {
                Point::new(a, b)
            }
        };
        let scale = if rotated { 2. } else { 1. };
        let layer = Some("Interior partitions".to_owned());
        let mut ink = vec![];
        for (id, a, b, c, d) in [
            ("leaf", 0., 0., 0., 50.),
            ("return", 3., 50., 3., 0.),
            ("heel", 0., 0., 3., 0.),
            ("end", 3., 50., 0., 50.),
            ("outer", -4., 0., 54., 0.),
            ("back", 54., -10., -4., -10.),
            ("rail", 1., -3., 49., -3.),
            ("inside", 49., -6., 1., -6.),
            ("left", -4., 0., -4., -6.),
            ("right", 54., 0., 54., -6.),
            ("across", 0., 0., 0., -3.),
            ("step", 0., -3., 1., -3.),
            ("cap", 1., -3., 1., -6.),
            ("far", 50., 0., 50., -3.),
            ("lip", 50., -3., 49., -3.),
            ("stop", 49., -3., 49., -6.),
        ] {
            ink.push(Primitive {
                id: id.into(),
                layer: layer.clone(),
                layer_category_override: None,
                stroke_width: Some(0.1),
                shape: Shape::Line {
                    start: at(a, b),
                    end: at(c, d),
                },
            });
        }
        ink.push(Primitive {
            id: "swing".into(),
            layer,
            layer_category_override: None,
            stroke_width: None,
            shape: Shape::Arc {
                center: at(0., 0.),
                radius: 50. * scale,
                start_angle: if rotated { FRAC_PI_2 } else { 0. },
                sweep: FRAC_PI_2,
            },
        });
        let wall = |id: &str, start, end, ids: [&str; 2]| Wall {
            id: id.into(),
            page: 1,
            start,
            end,
            source_ids: ids.map(str::to_owned).to_vec(),
            thickness: 3. * scale,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            requires_review: true,
        };
        let walls = vec![
            wall("panel", at(1.5, 0.), at(1.5, 50.), ["leaf", "return"]),
            wall("lane", at(49., -4.5), at(1., -4.5), ["rail", "inside"]),
        ];
        let door = Opening {
            id: "door".into(),
            page: 1,
            kind: OpeningKind::Door,
            operation: "Hinged".into(),
            host_wall_id: "panel".into(),
            host_wall_ids: vec!["panel".into()],
            start: walls[0].start,
            end: walls[0].end,
            source_ids: vec!["swing".into(), "leaf".into()],
            hinge: Some(at(0., 0.)),
            swing_observations: vec![SwingObservation {
                arc_source_id: "swing".into(),
                segment_source_ids: vec![],
                hinge: at(0., 0.),
                closed_tip: at(0., 50.),
                open_tip: at(50., 0.),
                leaf_tolerance: 0.2,
                open_leaf_source_ids: vec![],
                closed_leaf_source_ids: vec!["leaf".into()],
            }],
            evidence: OpeningEvidence::FiniteJambSwing,
            requires_review: true,
            physical_jambs: None,
        };
        (ink, walls, door)
    }

    #[test]
    fn measures_reversed_lane_and_outer_frame_at_two_scales() {
        for rotated in [true, false] {
            let (ink, walls, o) = scene(rotated);
            let refs: Vec<_> = walls.iter().collect();
            let found = proofs(&ink, &refs, &[o]).unwrap();
            assert_eq!(found.len(), 1);
            let p = &found[0].1;
            assert_eq!(p.frame.evidence.host_wall_id, "lane");
            assert_eq!(p.frame.evidence.original_start, walls[1].end);
            assert_eq!(p.frame.evidence.original_end, walls[1].start);
            assert_eq!(
                p.frame.start.distance(p.frame.end),
                if rotated { 116. } else { 58. }
            );
            assert_eq!(p.ids.len(), ink.len());
        }
    }

    #[test]
    fn missing_ink_duplicate_jamb_or_competing_claim_keeps_original() {
        let (ink, walls, o) = scene(false);
        let refs: Vec<_> = walls.iter().collect();
        let empty = |primitives: &[Primitive]| {
            assert!(
                proofs(primitives, &refs, std::slice::from_ref(&o))
                    .unwrap()
                    .is_empty()
            )
        };
        for i in 0..ink.len() {
            let mut incomplete = ink.clone();
            incomplete.remove(i);
            empty(&incomplete);
        }
        let mut ambiguous = ink.clone();
        ambiguous.push(Primitive {
            id: "another".into(),
            ..ink[8].clone()
        });
        empty(&ambiguous);
        let mut competing = o.clone();
        competing.host_wall_ids = vec!["lane".into()];
        competing.host_wall_id = "lane".into();
        competing.evidence = OpeningEvidence::FiniteWindowAssembly;
        assert!(proofs(&ink, &refs, &[o, competing]).unwrap().is_empty());
    }
}
