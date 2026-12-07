//! Recover finite exterior insulation courses backed by their own outlines.
use super::{super::batt_body_with_phase, *};

struct Course<'a> {
    index: usize,
    core: Tile<'a>,
    lining_depth: f64,
    lining_offset: f64,
    lining_sources: Vec<&'a str>,
    faces: [&'a str; 2],
    pen_faces: usize,
    caps: [Option<Vec<&'a str>>; 2],
    short: bool,
}

const ROUNDING_FRACTION: f64 = 3e-5;

fn inner_lining(frame: &Frame, lining: &Wall, eps: f64) -> Option<f64> {
    let [(a, u), (b, v)] = [frame.local(lining.start), frame.local(lining.end)];
    let depth = lining.thickness;
    let (lo, hi) = (a.min(b), a.max(b));
    ((0.35 * frame.half..1.5 * frame.half).contains(&depth)
        && close(u, v, eps)
        && close(u.abs() - depth * 0.5, frame.half, eps)
        && lo >= -eps
        && hi <= frame.length + eps
        && (lo <= eps || hi >= frame.length - eps)
        // Difference between independently rounded native course depths.
        && lo + (frame.length - hi) <= depth + 2. * ROUNDING_FRACTION * frame.half)
        .then_some(u)
}

fn lining_rail<'a>(
    tile: &Tile<'a>,
    frame: &Frame,
    lines: &[Rail<'a>],
    eps: f64,
    reference_linings: &[(f64, &str)],
) -> Option<(f64, f64, Vec<&'a str>)> {
    let mut candidates: Vec<(f64, Vec<(f64, f64, &str)>)> = vec![];
    for line in lines
        .iter()
        .filter(|l| l.stroked && draw_path(l.id) != draw_path(tile.id))
    {
        let [(a, u), (b, v)] = line.ends.map(|p| frame.local(p));
        if !close(u, v, eps)
            || !(0.35 * frame.half..1.5 * frame.half).contains(&(u.abs() - frame.half))
            || !reference_linings.iter().any(|&(depth, _)| {
                close(
                    u.abs() - frame.half,
                    depth,
                    2. * ROUNDING_FRACTION * frame.half,
                )
            })
        {
            continue;
        }
        let (lo, hi) = (a.min(b), a.max(b));
        if lo < -eps || hi > frame.length + eps || hi - lo <= eps {
            continue;
        }
        let i = candidates
            .iter()
            .position(|(offset, _)| close(*offset, u, eps));
        let group = match i {
            Some(i) => &mut candidates[i].1,
            None => {
                if candidates.len() >= 32 {
                    return None;
                }
                candidates.push((u, vec![]));
                &mut candidates.last_mut()?.1
            }
        };
        group.push((lo, hi, line.id));
    }
    let mut valid = candidates.into_iter().filter_map(|(outer, mut fragments)| {
        let depth = outer.abs() - frame.half;
        fragments.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)));
        let (first, mut end, source) = *fragments.first()?;
        let mut sources = vec![source];
        for (lo, hi, id) in fragments.into_iter().skip(1) {
            if lo > end + eps {
                break;
            }
            if hi > end + eps {
                end = hi;
                sources.push(id);
            }
        }
        // For butt corners, the rail can start one lining thickness in.
        if (first <= eps || end >= frame.length - eps)
            && first + (frame.length - end) <= depth + 2. * ROUNDING_FRACTION * frame.half
        {
            Some((depth, outer.signum() * (frame.half + depth * 0.5), sources))
        } else {
            None
        }
    });
    let lining = valid.next()?;
    valid.next().is_none().then_some(lining)
}

fn cap_chain<'a>(
    lines: &[Rail<'a>],
    frame: &Frame,
    station: f64,
    (lo, hi): (f64, f64),
    eps: f64,
    eligible: impl Fn(&str) -> bool,
) -> Option<Vec<&'a str>> {
    let mut segments: Vec<_> = lines
        .iter()
        .filter_map(|line| {
            let [(a, u), (b, v)] = line.ends.map(|p| frame.local(p));
            let (start, end) = (u.min(v), u.max(v));
            (line.stroked
                && close(a, station, eps)
                && close(b, station, eps)
                && start >= lo - eps
                && end <= hi + eps
                && end - start > eps
                && eligible(line.id))
            .then_some((start, end, line.id))
        })
        .collect();
    segments.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(b.1.total_cmp(&a.1))
            .then(a.2.cmp(b.2))
    });
    let mut sources = Vec::new();
    let mut covered = lo;
    for (start, end, id) in segments {
        if start > covered + eps {
            break;
        }
        if end > covered + eps {
            sources.push(id);
            covered = end;
        }
    }
    (close(covered, hi, eps)
        && sources
            .iter()
            .skip(1)
            .any(|id| draw_path(id) != draw_path(sources[0])))
    .then_some(sources)
}

fn course<'a>(
    index: usize,
    tile: &Tile<'a>,
    tiles: &'a [(usize, Tile<'a>)],
    lines: &[Rail<'a>],
    pen_paths: &std::collections::HashSet<&str>,
    short: bool,
) -> Option<Course<'a>> {
    let frame = Frame::new(&tile.body);
    let eps = roundoff(&tile.body);
    let mut linings = tiles
        .iter()
        .filter(|(_, lining)| lining.layer == tile.layer && lining.id != tile.id)
        .filter_map(|(_, lining)| Some((lining, inner_lining(&frame, &lining.body, eps)?)));
    let lining = linings.next();
    if linings.next().is_some() {
        return None;
    }
    let (lining_depth, lining_offset, lining_sources) = if let Some((lining, offset)) = lining {
        (lining.body.thickness, offset, vec![lining.id])
    } else {
        let mut references = Vec::new();
        for (_, other) in tiles.iter().filter(|(_, other)| {
            other.layer == tile.layer
                && other.id != tile.id
                && close(
                    other.body.thickness,
                    tile.body.thickness,
                    ROUNDING_FRACTION * tile.body.thickness,
                )
        }) {
            let other_frame = Frame::new(&other.body);
            let other_eps = roundoff(&other.body);
            if let Some(thin) = tiles
                .iter()
                .filter(|(_, thin)| thin.layer == tile.layer)
                .find_map(|(_, thin)| {
                    inner_lining(&other_frame, &thin.body, other_eps).map(|_| thin)
                })
            {
                references.push((thin.body.thickness, thin.id));
            }
        }
        let (depth, offset, mut sources) = lining_rail(tile, &frame, lines, eps, &references)?;
        let (_, reference) = references
            .into_iter()
            .find(|&(width, _)| close(width, depth, ROUNDING_FRACTION * tile.body.thickness))?;
        sources.push(reference);
        (depth, offset, sources)
    };
    let independent = |id: &str| {
        draw_path(id) != draw_path(tile.id)
            && lining_sources
                .iter()
                .all(|other| draw_path(id) != draw_path(other))
    };
    let rail = |depth| {
        complete_rail(lines, &frame, depth, eps, |id| {
            independent(id) && pen_paths.contains(id)
        })
        .or_else(|| complete_rail(lines, &frame, depth, eps, independent))
    };
    let faces = [rail(-frame.half)?, rail(frame.half)?];
    if draw_path(faces[0]) == draw_path(faces[1]) {
        return None;
    }
    let pen_faces = faces.iter().filter(|id| pen_paths.contains(**id)).count();
    let outer = lining_offset + lining_offset.signum() * lining_depth * 0.5;
    let bounds = (outer.min(-frame.half), outer.max(frame.half));
    let caps = [0., frame.length]
        .map(|station| cap_chain(lines, &frame, station, bounds, eps, independent));
    Some(Course {
        index,
        core: Tile {
            id: tile.id,
            layer: tile.layer,
            body: tile.body.clone(),
        },
        lining_depth,
        lining_offset,
        lining_sources,
        faces,
        pen_faces,
        caps,
        short,
    })
}

/// Only a directly abutting, collinear course of the same assembly can
/// corroborate a paint-bounded span with no independent visible pen width.
fn backed_seam(a: &Course<'_>, b: &Course<'_>) -> bool {
    let wall = &a.core.body;
    let next = &b.core.body;
    let eps = roundoff(wall).max(roundoff(next));
    b.pen_faces == 2
        && !b.short
        && a.core.layer == b.core.layer
        && close(wall.thickness, next.thickness, eps)
        && (wall.start.distance(next.end) <= eps || wall.end.distance(next.start) <= eps)
        && (wall.end - wall.start)
            .unit()
            .cross((next.end - next.start).unit())
            .abs()
            <= 1e-10
        && close(a.lining_offset, b.lining_offset, eps)
}

fn corner_mate(a: &Course<'_>, b: &Course<'_>) -> bool {
    let (wall, next) = (&a.core.body, &b.core.body);
    let eps = roundoff(wall).max(roundoff(next));
    let profile_tolerance = ROUNDING_FRACTION * wall.thickness.min(next.thickness);
    b.pen_faces > 0
        && !b.short
        && a.core.layer == b.core.layer
        && close(wall.thickness, next.thickness, profile_tolerance)
        && close(a.lining_depth, b.lining_depth, profile_tolerance)
        && ((next.start + next.end) * 0.5 - wall.start).cross((wall.end - wall.start).unit())
            * a.lining_offset
            < 0.
        && ((wall.start + wall.end) * 0.5 - next.start).cross((next.end - next.start).unit())
            * b.lining_offset
            < 0.
        && (wall.end - wall.start)
            .unit()
            .dot((next.end - next.start).unit())
            .abs()
            <= 1e-10
        && corners(wall.start, wall.end, wall.thickness)
            .iter()
            .any(|p| {
                corners(next.start, next.end, next.thickness)
                    .iter()
                    .any(|q| p.distance(*q) <= eps)
            })
}

pub(super) fn append(page: &mut PageScan) -> Result<(), String> {
    // Only the importer can supply the visible material tiles. The outer
    // finite-batt pass has already applied the page's native and work guards.
    let mut ink: HashMap<&str, Vec<Rail<'_>>> = HashMap::new();
    let mut pen_paths = std::collections::HashSet::new();
    for primitive in &page.primitives {
        let Some(layer) = structural_layer(primitive) else {
            continue;
        };
        let Shape::Line { start, end } = primitive.shape else {
            continue;
        };
        if primitive.id.contains(":clip:") {
            continue;
        }
        let stroked = primitive
            .stroke_width
            .is_some_and(|w| w > 0. && w.is_finite());
        ink.entry(layer).or_default().push(Rail {
            id: &primitive.id,
            ends: [start, end],
            stroked,
        });
        if stroked {
            pen_paths.insert(primitive.id.as_str());
        }
    }
    let tiles: Vec<_> = page
        .material_tiles
        .iter()
        .enumerate()
        .filter_map(|(index, tile)| {
            let layer = tile
                .layer
                .as_deref()
                .filter(|layer| ink.contains_key(layer))?;
            let body = batt_body_with_phase(tile, page.page_number, index, 1.5, 0.0015)?;
            Some((
                index,
                Tile {
                    id: &tile.id,
                    layer,
                    body,
                },
            ))
        })
        .collect();
    if tiles.len() > 100 {
        return Ok(());
    }
    let decisions = page
        .placement_decisions
        .as_ref()
        .ok_or("missing exterior batt decisions")?;
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(decisions)
        .filter(|(_, decision)| decision.status == WallStatus::Ready)
        .map(|(wall, decision)| (effective_wall(wall, Some(decision)), decision))
        .collect();
    let occupied = occupied(page, &ready);
    let courses: Vec<_> = tiles
        .iter()
        .filter_map(|(index, tile)| {
            let source = &page.material_tiles[*index];
            let width = tile.body.thickness;
            if !(0.75 * width..=1.3 * width).contains(&source.repeat.norm()) {
                return None;
            }
            let frame = Frame::new(&tile.body);
            let short = frame.length < 2. * width;
            // Compared with a thin finish hatch, the structural batt has a
            // distinct adjoining thinner full-row lining.
            course(*index, tile, &tiles, &ink[tile.layer], &pen_paths, short)
        })
        .collect();
    let proposals: Vec<_> = courses
        .iter()
        .filter_map(|c| {
            let wall = &c.core.body;
            let outline = corners(wall.start, wall.end, wall.thickness);
            let eps = roundoff(wall);
            if occupied
                .iter()
                .any(|guard| overlaps(outline, guard.outline, eps))
            {
                return None;
            }
            let caps = c.caps.iter().flatten().count();
            let mut support = c.faces.to_vec();
            support.extend(c.caps.iter().flatten().flatten().copied());
            let mate = if c.short {
                if c.pen_faces != 2 || caps != 2 {
                    return None;
                }
                None
            } else if c.pen_faces == 0 {
                if caps == 0 {
                    return None;
                }
                Some(courses.iter().find(|b| backed_seam(c, b))?)
            } else if caps == 0 {
                Some(
                    courses
                        .iter()
                        .find(|b| corner_mate(c, b) || backed_seam(c, b))?,
                )
            } else {
                None
            };
            support.push(c.core.id);
            support.extend(&c.lining_sources);
            if let Some(b) = mate {
                support.push(b.core.id);
                support.extend(&b.lining_sources);
                support.extend(b.faces);
            }
            let mut wall = wall.clone();
            wall.id = format!("{PREFIX}{}:{}", page.page_number, c.index + 1);
            wall.source_ids = c.faces.map(str::to_owned).to_vec();
            wall.source_ids.sort();
            support.sort_unstable();
            support.dedup();
            let decision = WallDecision {
                wall_id: wall.id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("p{}:{}", page.page_number, wall.id),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![],
                support_source_ids: support.into_iter().map(str::to_owned).collect(),
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            };
            Some((outline, wall, decision))
        })
        .collect();
    let mut conflicting = vec![false; proposals.len()];
    for (i, (a, wall, _)) in proposals.iter().enumerate() {
        for (j, (b, other, _)) in proposals.iter().enumerate().skip(i + 1) {
            if overlaps(*a, *b, roundoff(wall).max(roundoff(other))) {
                conflicting[i] = true;
                conflicting[j] = true;
            }
        }
    }
    let decisions = page
        .placement_decisions
        .as_mut()
        .ok_or("missing exterior batt decisions")?;
    for ((_, wall, decision), conflict) in proposals.into_iter().zip(conflicting) {
        if !conflict {
            page.semantics.routing.push(wall_route(&wall));
            page.walls.push(wall);
            decisions.push(decision);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;

    #[test]
    fn compound_jamb_requires_unbroken_independent_source_strokes() {
        let frame = Frame {
            origin: Point::new(0., 0.),
            axis: Point::new(1., 0.),
            length: 20.,
            half: 4.,
            tolerance: 0.1,
        };
        let stroke = |id, a, b| Rail {
            id,
            ends: [Point::new(0., a), Point::new(0., b)],
            stroked: true,
        };
        let mut lines = [
            stroke("a:subpath:1", -4., -2.),
            stroke("b:subpath:1", -2., 1.),
            stroke("c:subpath:1", 1., 6.),
        ];
        let passes =
            |rails: &[Rail<'_>]| cap_chain(rails, &frame, 0., (-4., 6.), 1e-10, |_| true).is_some();
        assert!(passes(&lines));
        lines[1].ends[0].y += 0.01;
        assert!(!passes(&lines));
        lines[1].ends[0].y -= 0.01;
        lines[1].stroked = false;
        assert!(!passes(&lines));
    }
}
