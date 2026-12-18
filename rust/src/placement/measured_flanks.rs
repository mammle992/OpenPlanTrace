//! Recover the short return and the longer partition adjoining a measured
//! rebated swing. Only structural ink *outside* the casing can supply stock.
//! A frame rail, swing radius or a gap between observations cannot.
mod paired;
use super::{
    WallDecision, WallReason, WallStatus, effective_wall,
    exterior_piers::{beside_ready_wall, corners, overlaps},
    insulation,
    masked_junction_stock::occupied,
    roundoff,
};
use crate::{
    model::{
        BodyEvidence, Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape,
        Wall,
    },
    openings::physical_jambs::structural,
    semantics::wall_route,
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

const PREFIX: &str = "measured-flank:";
const REASON: WallReason = WallReason::SourceBoundedMeasuredFlank;
const MAX_WORK: usize = 12_000_000;

pub(crate) fn is_stock(w: &Wall) -> bool {
    w.id.starts_with(PREFIX)
}

fn measured(o: &Opening) -> bool {
    o.kind == OpeningKind::Door
        && o.evidence == OpeningEvidence::FiniteJambSwing
        && o.swing_observations.len() == 1
        && o.physical_jambs.as_ref().is_some_and(|p| {
            p.revision == 2
                && p.host_wall_id == o.host_wall_id
                && p.rail_source_ids.len() == 2
                && p.cap_source_ids.len() == 2
        })
}

struct Flank {
    wall: Wall,
    owner: Option<usize>,
    evidence: Vec<String>,
}

impl Flank {
    fn outline(&self) -> [Point; 4] {
        corners(self.wall.start, self.wall.end, self.wall.thickness)
    }
}

#[derive(Clone, Copy)]
struct Stroke<'a> {
    id: &'a str,
    a: Point,
    b: Point,
    pen: f64,
}

impl<'a> Stroke<'a> {
    fn read(p: &'a Primitive) -> Option<Self> {
        let Shape::Line { start: a, end: b } = p.shape else {
            return None;
        };
        let pen = p.stroke_width?;
        (pen > 0. && pen.is_finite() && a.finite() && b.finite()).then_some(Self {
            id: &p.id,
            a,
            b,
            pen,
        })
    }

    fn from(self, at: Point, eps: f64) -> Option<Point> {
        if self.a.distance(at) <= eps {
            Some(self.b)
        } else if self.b.distance(at) <= eps {
            Some(self.a)
        } else {
            None
        }
    }
}

// The light frame cap runs from the casing to the rebate. Two heavier end
// strokes meet at that very rebate and terminate on the two wall faces. Use
// those points, not a guessed percentage of the depth, to measure the core.
fn flank(
    page: &PageScan,
    o: &Opening,
    side: usize,
    ink: &[Stroke<'_>],
    frame: Stroke<'_>,
    eps: f64,
) -> Option<Flank> {
    let at = [o.start, o.end][side];
    let axis = (at - [o.end, o.start][side]).unit();
    let (split, outside) = if at.distance(frame.a) < at.distance(frame.b) {
        (frame.a, frame.b)
    } else {
        (frame.b, frame.a)
    };
    let depth = at.distance(outside);
    if depth <= eps || (outside - at).dot(axis).abs() > eps || (split - at).dot(axis).abs() > eps {
        return None;
    }
    let mut ends: [Option<(Point, Stroke<'_>)>; 2] = [None, None];
    for &line in ink {
        let Some(p) = line.from(split, eps) else {
            continue;
        };
        let d = axis.cross(p - at);
        if line.pen <= frame.pen + eps
            || (p - at).dot(axis).abs() > eps
            || d.abs() >= depth - eps
            || d.abs() <= at.distance(split) + eps
        {
            continue;
        }
        let slot = &mut ends[usize::from(d > 0.)];
        // A lighter casing outline may retrace the structural cap. The
        // extent must agree, and only the wall pen may continue onto a face.
        if let Some((q, old)) = *slot {
            if q.distance(p) > eps {
                return None;
            }
            if old.pen > line.pen || (old.pen == line.pen && old.id <= line.id) {
                continue;
            }
        }
        *slot = Some((p, line));
    }
    let [(a, left), (b, right)] = [ends[0]?, ends[1]?];
    let width = a.distance(b);
    if ((a + b) * 0.5).distance(at) > eps
        || (left.pen - right.pen).abs() > eps
        || width < depth
        || width <= 2. * left.pen
    {
        return None;
    }
    let same_pen = |line: &Stroke<'_>| (line.pen - left.pen).abs() <= eps;
    let face = |corner: Point| {
        let mut lines = ink.iter().filter(|l| same_pen(l)).filter_map(|l| {
            let far = l.from(corner, eps)?;
            let v = far - corner;
            (v.cross(axis).abs() <= eps && v.dot(axis) >= width * 0.5).then_some((l.id, far))
        });
        let first = lines.next()?;
        lines.next().is_none().then_some(first)
    };
    let (first, c) = face(a)?;
    let (second, d) = face(b)?;
    let end = (c + d) * 0.5;
    if (c - d).dot(axis).abs() > eps || (end - at).cross(axis).abs() > eps {
        return None;
    }
    let cap = ink
        .iter()
        .filter(|l| same_pen(l))
        .filter(|l| l.from(c, eps).is_some_and(|p| p.distance(d) <= eps))
        .map(|l| l.id)
        .min()?;
    let mut evidence = vec![left.id, right.id, first, second, cap]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut owners = page.walls.iter().enumerate().filter(|(_, w)| {
        w.curve.is_none()
            && (w.thickness - width).abs() <= eps
            && ((w.start.distance(at) <= eps && w.end.distance(end) <= eps)
                || (w.end.distance(at) <= eps && w.start.distance(end) <= eps))
    });
    let (owner, wall) = if let Some((i, w)) = owners.next() {
        let decision = &page.placement_decisions.as_ref()?[i];
        if owners.next().is_some()
            || decision.placement_extent.is_some()
            || w.body != BodyEvidence::ParallelFaces
            || w.source_ids.len() != 2
            || !w.source_ids.iter().any(|s| s == first)
            || !w.source_ids.iter().any(|s| s == second)
            || decision.opening_ids.iter().any(|id| id != &o.id)
        {
            return None;
        }
        if decision.status != WallStatus::Ready {
            if decision.status != WallStatus::Review {
                return None;
            }
            match decision.reason {
                WallReason::IsolatedWall | WallReason::ConnectedWallNeedsReview => (),
                WallReason::OverlappingWallAxes => {
                    // Resolve a competing axis only with an independently
                    // painted batt covering exactly this body.
                    let rect = corners(at, end, width);
                    let tile = page.material_tiles.iter().find(|t| {
                        t.layer.as_deref()
                            == o.physical_jambs.as_ref().map(|p| p.source_layer.as_str())
                            && rect
                                .iter()
                                .all(|a| t.outline.iter().any(|b| a.distance(*b) <= eps))
                            && insulation::aligned_row(w, t)
                            && insulation::batting(&t.strokes)
                    })?;
                    evidence.push(tile.id.clone());
                }
                _ => return None,
            }
        }
        (Some(i), w.clone())
    } else {
        // The source detector can discard a return shorter than its width.
        // Never use this exception to replace a missing long observation.
        if at.distance(end) >= width {
            return None;
        }
        (
            None,
            Wall {
                id: format!("{PREFIX}{}:{side}", o.id),
                page: o.page,
                start: at,
                end,
                thickness: width,
                curve: None,
                body: BodyEvidence::ParallelFaces,
                source_ids: vec![first.to_owned(), second.to_owned()],
                requires_review: true,
            },
        )
    };
    evidence.sort_unstable();
    Some(Flank {
        wall,
        owner,
        evidence,
    })
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    append_single(page)?;
    paired::append(page)
}

fn append_single(page: &mut PageScan) -> Result<(), String> {
    let count = page.openings.iter().filter(|o| measured(o)).count();
    if count == 0 {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing measured flank decisions")?;
    if decisions.len() != page.walls.len()
        || page
            .walls
            .iter()
            .zip(decisions)
            .any(|(w, d)| w.id != d.wall_id || is_stock(w) || d.reason == REASON)
    {
        return Err("invalid or repeated measured flank pass".into());
    }
    if count.saturating_mul(
        page.primitives.len() + 2 * page.walls.len() + 2 * page.material_tiles.len() + 4 * count,
    ) > MAX_WORK
    {
        return Ok(());
    }
    let ready = page
        .walls
        .iter()
        .zip(decisions)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let obstacles = occupied(page, &ready);
    if count.saturating_mul(obstacles.len()) > MAX_WORK / 2 {
        return Ok(());
    }
    let claimed = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|a| &a.wall.source_ids)
        .chain(page.objects.iter().flat_map(|a| &a.source_ids))
        .collect::<HashSet<_>>();
    let mut proposals = Vec::new();
    for o in page.openings.iter().filter(|o| measured(o)) {
        let proof = o.physical_jambs.as_ref().unwrap();
        let length = o.start.distance(o.end);
        if !length.is_finite() || length <= 0. {
            continue;
        }
        let eps = length * 1e-7;
        let mut frame = [None, None];
        let mut ink = Vec::new();
        for p in &page.primitives {
            if p.layer.as_deref() != Some(proof.source_layer.as_str())
                || !structural(p)
                || claimed.contains(&p.id)
            {
                continue;
            }
            let Some(l) = Stroke::read(p) else {
                continue;
            };
            if let Some(i) = proof.cap_source_ids.iter().position(|id| id == l.id) {
                frame[i] = Some(l);
            } else {
                ink.push(l);
            }
        }
        let [Some(first), Some(last)] = frame else {
            continue;
        };
        let (Some(a), Some(b)) = (
            flank(page, o, 0, &ink, first, eps),
            flank(page, o, 1, &ink, last, eps),
        ) else {
            continue;
        };
        if (a.owner.is_none() && b.owner.is_none())
            || (a.wall.thickness - b.wall.thickness).abs() > eps
        {
            continue;
        }
        let blocked = |f: &Flank| {
            let body = f.outline();
            obstacles.iter().any(|other| {
                other.host != Some(f.wall.id.as_str())
                    && (overlaps(body, other.outline, eps)
                        || (other.host.is_some() && beside_ready_wall(&f.wall, other.outline)))
            })
        };
        let cut = corners(o.start, o.end, a.wall.thickness);
        if blocked(&a)
            || blocked(&b)
            || obstacles
                .iter()
                .any(|other| other.host.is_some() && overlaps(cut, other.outline, eps))
        {
            continue;
        }
        proposals.push((o.id.clone(), [a, b]));
    }
    // A competing proposal invalidates both pairs, independent of source order.
    let conflicts = proposals
        .iter()
        .enumerate()
        .map(|(i, (_, pair))| {
            proposals.iter().enumerate().any(|(j, (_, other))| {
                i != j
                    && pair.iter().any(|f| {
                        other.iter().any(|g| {
                            overlaps(
                                f.outline(),
                                g.outline(),
                                roundoff(&f.wall).max(roundoff(&g.wall)),
                            )
                        })
                    })
            })
        })
        .collect::<Vec<_>>();
    let decisions = page.placement_decisions.as_mut().unwrap();
    for ((door, pair), conflict) in proposals.into_iter().zip(conflicts) {
        if conflict {
            continue;
        }
        for (f, partner) in [(&pair[0], &pair[1]), (&pair[1], &pair[0])] {
            let d = if let Some(i) = f.owner {
                if decisions[i].status == WallStatus::Ready {
                    continue;
                }
                &mut decisions[i]
            } else {
                page.semantics.routing.push(wall_route(&f.wall));
                page.walls.push(f.wall.clone());
                decisions.push(WallDecision {
                    wall_id: f.wall.id.clone(),
                    status: WallStatus::Ready,
                    reason: REASON,
                    component_id: format!("p{}:{}", f.wall.page, f.wall.id),
                    component_wall_count: 1,
                    junction_node_ids: vec![],
                    support_wall_ids: vec![],
                    support_source_ids: vec![],
                    opening_ids: vec![],
                    room_ids: vec![],
                    placement_extent: None,
                });
                decisions.last_mut().unwrap()
            };
            d.status = WallStatus::Ready;
            d.reason = REASON;
            d.support_wall_ids = vec![partner.wall.id.clone()];
            d.opening_ids = vec![door.clone()];
            d.support_source_ids = f.evidence.clone();
        }
    }
    Ok(())
}

// Reuse a ready opposite wall without changing its prior decision. The
// connection pass independently verifies that both ends face the aperture.
pub(crate) fn hosts(page: &PageScan) -> HashMap<&str, Vec<&Wall>> {
    let mut pairs = HashMap::new();
    let Some(decisions) = &page.placement_decisions else {
        return pairs;
    };
    if !decisions.iter().any(|d| d.reason == REASON) {
        return pairs;
    }
    let ready = decisions
        .iter()
        .zip(&page.walls)
        .filter(|(d, w)| d.status == WallStatus::Ready && d.wall_id == w.id)
        .map(|(d, w)| (d.wall_id.as_str(), w))
        .collect::<HashMap<_, _>>();
    for d in decisions.iter().filter(|d| d.reason == REASON) {
        if let ([door], [partner]) = (d.opening_ids.as_slice(), d.support_wall_ids.as_slice())
            && let (Some(&a), Some(&b)) =
                (ready.get(d.wall_id.as_str()), ready.get(partner.as_str()))
        {
            pairs.entry(door.as_str()).or_insert_with(|| vec![a, b]);
        }
    }
    pairs
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>) -> Result<bool, String> {
    let Some(first) = page.walls.iter().position(is_stock) else {
        return Ok(false);
    };
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing measured flank decisions")?;
    if decisions.len() != page.walls.len()
        || !page.walls[first..]
            .iter()
            .zip(&decisions[first..])
            .all(|(w, d)| {
                is_stock(w)
                    && d.wall_id == w.id
                    && d.reason == REASON
                    && d.status == WallStatus::Ready
            })
    {
        return Err("measured flank walls must form a signed suffix".into());
    }
    let base = page.to_mut();
    base.walls.truncate(first);
    base.placement_decisions.as_mut().unwrap().truncate(first);
    base.semantics
        .routing
        .retain(|r| !r.entity_id.starts_with(PREFIX));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::placement::{
        connections::{ConnectionKind, build_scan_v55},
        opening_flanks::tests::fixture as framed_page,
        overlap,
    };

    fn sample(angle: f64, scale: f64) -> PageScan {
        let (mut p, mut ds) = framed_page();
        let along = Point::new(angle.cos(), angle.sin()) * scale;
        let normal = Point::new(-along.y, along.x);
        let at = |x, y| Point::new(65., 90.) + along * x + normal * y;
        let layer = Some("A-WALL-INTERIOR".to_owned());
        p.primitives.clear();
        p.placement_paint_ids = Some(vec![]);
        p.placement_polygon_paint_ids = Some(vec![]);
        for (a, b, c, d, id, pen) in [
            (0., -5., 50., -5., "lower rail", 0.1),
            (0., 5., 50., 5., "upper rail", 0.1),
            (0., -5., 0., 0.4, "hinge cap", 0.1),
            (50., 0.4, 50., -5., "latch cap", 0.1),
            (0., -4., 0., 0.4, "short near A", 0.5),
            (0., 4., 0., 0.4, "short near B", 0.5),
            (0., 4., 0., 0.4, "overdraw", 0.2),
            (0., 4., -6., 4., "short upper", 0.5),
            (-6., -4., 0., -4., "short lower", 0.5),
            (-6., -4., -6., 4., "short far", 0.5),
            (50., -4., 50., 0.4, "long near A", 0.5),
            (50., 0.4, 50., 4., "long near B", 0.5),
            (50., 4., 90., 4., "long upper", 0.5),
            (90., -4., 50., -4., "long lower", 0.5),
            (90., -4., 90., 4., "long far", 0.5),
        ] {
            p.primitives.push(Primitive {
                id: id.into(),
                layer: layer.clone(),
                layer_category_override: None,
                stroke_width: Some(pen * scale),
                shape: Shape::Line {
                    start: at(a, b),
                    end: at(c, d),
                },
            });
        }
        let o = &mut p.openings[0];
        let j = o.physical_jambs.as_mut().unwrap();
        j.revision = 2;
        j.source_layer = layer.unwrap();
        j.rail_source_ids = vec!["lower rail".into(), "upper rail".into()];
        j.cap_source_ids = vec!["hinge cap".into(), "latch cap".into()];
        o.start = at(0., 0.);
        o.end = at(50., 0.);
        let swing = &mut o.swing_observations[0];
        swing.hinge = at(3., -5.);
        swing.closed_tip = at(47., -5.);
        swing.open_tip = at(3., -49.);
        swing.leaf_tolerance = scale * 0.2;
        o.hinge = Some(swing.hinge);
        p.walls[0].start = at(3., 0.);
        p.walls[0].end = at(47., 0.);
        p.walls[0].thickness = scale * 2.;
        p.walls.push(Wall {
            id: "observed body".into(),
            page: 1,
            start: at(90., 0.),
            end: at(50., 0.),
            thickness: 8. * scale,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["long upper".into(), "long lower".into()],
            requires_review: true,
        });
        ds.push(WallDecision {
            wall_id: "observed body".into(),
            reason: WallReason::IsolatedWall,
            opening_ids: vec![],
            ..ds[0].clone()
        });
        p.placement_decisions = Some(ds);
        p
    }

    #[test]
    fn capped_pair_reuses_the_observation_and_keeps_the_swing_clear() {
        for (angle, scale) in [(0., 1.), (1.36, 0.1), (2.31, 3.)] {
            let mut p = sample(angle, scale);
            let recorded = p.openings.clone();
            let original = p.placement_decisions.clone();
            append(&mut p).unwrap();
            assert_eq!(p.openings, recorded);
            assert_eq!(p.walls.len(), 3);
            let ds = p.placement_decisions.as_ref().unwrap();
            assert_eq!(ds[0].status, WallStatus::Review);
            assert_eq!(ds[1].reason, REASON);
            assert_eq!(ds[2].reason, REASON);
            assert!(!ds[2].support_source_ids.iter().any(|s| s == "overdraw"));
            let pair = hosts(&p);
            let walls = &pair[p.openings[0].id.as_str()];
            assert_eq!(walls.len(), 2);
            assert!(
                walls
                    .iter()
                    .all(|w| !overlap::aperture_crosses(w, &p.openings[0]))
            );
            let graph = build_scan_v55(&p).unwrap();
            let mut cuts = graph
                .edges
                .iter()
                .filter(|e| e.kind == ConnectionKind::DoorThreshold);
            let edge = cuts.next().unwrap();
            assert!(cuts.next().is_none());
            assert!(!edge.adds_wall_material && !edge.contributes_wall_material);
            let mut replay = Cow::Borrowed(&p);
            assert!(rewind(&mut replay).unwrap());
            replay.to_mut().placement_decisions = original;
            append(replay.to_mut()).unwrap();
            assert_eq!(replay.walls, p.walls);
            assert_eq!(replay.placement_decisions, p.placement_decisions);
        }
    }

    #[test]
    fn existing_ready_body_is_immutable_but_supports_the_other_jamb() {
        let mut p = sample(0., 1.);
        let d = &mut p.placement_decisions.as_mut().unwrap()[1];
        d.status = WallStatus::Ready;
        d.reason = WallReason::TiledInsulationBetweenFaces;
        let before = d.clone();
        append(&mut p).unwrap();
        assert_eq!(p.placement_decisions.as_ref().unwrap()[1], before);
        assert_eq!(hosts(&p)[p.openings[0].id.as_str()].len(), 2);
    }

    fn transverse_pair() -> PageScan {
        let mut page = sample(0., 1.);
        page.primitives.clear();
        let p = Point::new;
        let (mut walls, mut ds, mut doors) = (vec![], vec![], vec![]);
        let mut line = |a, b| {
            let id = format!("line{}", page.primitives.len());
            page.primitives.push(Primitive {
                id,
                layer: Some("A-WALL-INTERIOR".into()),
                stroke_width: Some(0.5),
                layer_category_override: None,
                shape: Shape::Line { start: a, end: b },
            });
        };
        for side in [-1., 1.] {
            let x = |d| 100. + d * side;
            let id = format!("host{side}");
            let mut door = page.openings[0].clone();
            door.id = format!("door{side}");
            door.host_wall_id = id.clone();
            door.host_wall_ids = vec![id.clone(), format!("inner{side}")];
            door.start = p(x(60.), 80.);
            door.end = p(x(10.), 80.);
            let swing = &mut door.swing_observations[0];
            swing.hinge = p(x(57.), 85.);
            swing.closed_tip = p(x(13.), 85.);
            swing.open_tip = p(x(57.), 129.);
            let proof = door.physical_jambs.as_mut().unwrap();
            proof.revision = 3;
            proof.host_wall_id = id.clone();
            walls.push(Wall {
                id: id.clone(),
                start: p(x(66.), 80.),
                end: p(x(5.), 80.),
                thickness: 10.,
                ..page.walls[0].clone()
            });
            ds.push(WallDecision {
                wall_id: id,
                opening_ids: vec![door.id.clone()],
                ..page.placement_decisions.as_ref().unwrap()[0].clone()
            });
            doors.push(door);
            for y in [75., 76., 84., 85.] {
                line(p(x(60.), y), p(x(66.), y));
            }
            for (a, b) in [(75., 76.), (76., 84.), (84., 85.)] {
                line(p(x(66.), a), p(x(66.), b));
            }
            line(p(x(10.), 75.), p(x(5.), 75.));
            line(p(x(10.), 76.), p(x(4.), 76.));
            line(p(x(10.), 84.), p(x(4.), 84.));
            line(p(x(4.), 75.), p(x(4.), 76.));
        }
        line(p(90., 85.), p(110., 85.));
        line(p(96., 84.), p(104., 84.));
        walls.push(Wall {
            id: "branch".into(),
            start: p(100., 5.),
            end: p(100., 75.),
            thickness: 10.,
            ..page.walls[1].clone()
        });
        ds.push(WallDecision {
            wall_id: "branch".into(),
            status: WallStatus::Ready,
            reason: WallReason::SourceBoundedVisibleInsulationAssembly,
            ..page.placement_decisions.as_ref().unwrap()[1].clone()
        });
        page.openings = doors;
        page.walls = walls;
        page.placement_decisions = Some(ds);
        page
    }

    #[test]
    fn two_doors_share_one_pier_only_at_an_exact_supported_t() {
        let p = transverse_pair();
        for reverse in [false, true] {
            let mut placed = p.clone();
            if reverse {
                placed.openings.reverse();
            }
            append(&mut placed).unwrap();
            assert_eq!(placed.walls.len(), 6);
            assert_eq!(super::super::grouped_hosts::hosts(&placed).len(), 2);
            assert!(hosts(&placed).is_empty());
            let graph = build_scan_v55(&placed).unwrap();
            assert_eq!(
                graph
                    .edges
                    .iter()
                    .filter(
                        |e| e.kind == ConnectionKind::DoorThreshold && !e.contributes_wall_material
                    )
                    .count(),
                2
            );
        }
        for i in 0..p.primitives.len() {
            let mut incomplete = p.clone();
            incomplete.primitives.remove(i);
            append(&mut incomplete).unwrap();
            assert_eq!(incomplete.walls, p.walls, "accepted missing stroke {i}");
        }
        let mut gap = p.clone();
        gap.walls[2].end.y -= 0.1;
        append(&mut gap).unwrap();
        assert_eq!(gap.walls.len(), 3);
    }

    #[test]
    fn missing_ink_wrong_layer_or_blocked_return_suppresses_both_proposals() {
        for name in [
            "hinge cap",
            "short near A",
            "short near B",
            "short far",
            "short lower",
            "long lower",
            "long far",
            "long near A",
            "furniture",
            "window",
            "unresolved overlap",
            "ambiguous face",
            "old evidence",
            "duplicate door",
            "conflicting solid",
        ] {
            let mut p = sample(0., 1.);
            match name {
                "furniture" => p.primitives[7].layer = Some("FURNITURE".into()),
                "window" => {
                    let mut window = p.openings[0].clone();
                    window.kind = OpeningKind::Window;
                    window.id = name.into();
                    window.start = Point::new(62., 80.);
                    window.end = Point::new(62., 100.);
                    window.physical_jambs = None;
                    window.swing_observations.clear();
                    p.openings.push(window);
                }
                "unresolved overlap" => {
                    p.placement_decisions.as_mut().unwrap()[1].reason =
                        WallReason::OverlappingWallAxes
                }
                "ambiguous face" => p.primitives.push(Primitive {
                    id: name.into(),
                    ..p.primitives[7].clone()
                }),
                "old evidence" => p.openings[0].physical_jambs.as_mut().unwrap().revision = 1,
                "duplicate door" => p.openings.push(Opening {
                    id: name.into(),
                    ..p.openings[0].clone()
                }),
                "conflicting solid" => {
                    p.walls.push(Wall {
                        id: name.into(),
                        start: Point::new(62., 80.),
                        end: Point::new(62., 100.),
                        ..p.walls[1].clone()
                    });
                    let ds = p.placement_decisions.as_mut().unwrap();
                    ds.push(WallDecision {
                        wall_id: name.into(),
                        status: WallStatus::Ready,
                        ..ds[1].clone()
                    });
                }
                _ => p.primitives.retain(|q| q.id != name),
            }
            let before = p.placement_decisions.clone();
            append(&mut p).unwrap();
            assert_eq!(before, p.placement_decisions, "{name}");
            assert!(hosts(&p).is_empty());
        }
    }
}
