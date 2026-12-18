//! Divided glazing with a single finite sill and two wall stops. The sill
//! may be recessed on the other side of the host from the sash. Pane spacing
//! alone never establishes continuity or the ends of the unit.
use super::*;
use crate::model::BodyEvidence;
use std::collections::BTreeMap;
#[cfg(test)]
mod tests;

pub(in crate::windows) struct Frame {
    pub(in crate::windows) members: Vec<usize>,
    pub(in crate::windows) opening: Opening,
}

type Proof<'a> = BTreeSet<&'a str>;

struct Sash {
    index: usize,
    ends: [f64; 2],
}

fn reserve(work: &mut usize, amount: usize) -> Option<()> {
    *work = work.saturating_sub(amount);
    (*work > 0).then_some(())
}

// Keep the complete original extent of each sash rail. The observed glass
// sometimes stops short at a bead; its projected endpoint is not a jamb.
fn chain<'a>(
    ink: &[Line<'a>],
    y: f64,
    [lo, hi]: [f64; 2],
    panes: &[Sash],
    eps: f64,
) -> Option<Proof<'a>> {
    let mut parts: Vec<_> = ink
        .iter()
        .filter(|l| {
            (l.a.y - y).abs().max((l.b.y - y).abs()) <= eps
                && l.a.x >= lo - eps
                && l.b.x <= hi + eps
                && l.b.x - l.a.x > eps
        })
        .collect();
    if parts.len() > 128 {
        return None;
    }
    parts.sort_by(|a, b| a.a.x.total_cmp(&b.a.x).then(a.b.x.total_cmp(&b.b.x)));
    for pane in panes {
        let [a, b] = pane.ends;
        if !parts.iter().any(|l| {
            l.a.x <= a + eps
                && l.b.x >= b - eps
                && a - l.a.x <= (b - a) * 0.15
                && l.b.x - b <= (b - a) * 0.15
        }) {
            return None;
        }
    }
    let mut proof = Proof::new();
    let mut reach = lo;
    for l in parts {
        if l.a.x > reach + eps {
            return None;
        }
        if l.b.x > reach {
            proof.insert(l.id);
            reach = l.b.x;
        }
    }
    (reach >= hi - eps).then_some(proof)
}

fn jamb<'a>(ink: &[Line<'a>], x: f64, sides: [f64; 2], eps: f64) -> Option<Proof<'a>> {
    let transverse: Vec<_> = ink
        .iter()
        .filter(|l| (l.a.x - x).abs().max((l.b.x - x).abs()) <= eps)
        .map(|l| Line {
            a: Point::new(l.a.y.min(l.b.y), 0.),
            b: Point::new(l.a.y.max(l.b.y), 0.),
            id: l.id,
        })
        .collect();
    chain(&transverse, 0., sides, &[], eps)
}

fn casing<'a>(
    panes: &[Sash],
    axis: Axis,
    depth: f64,
    ink: &[Line<'a>],
    host_ink: &HashSet<&str>,
    work: &mut usize,
) -> Option<(Aperture, Proof<'a>)> {
    let eps = depth * 0.002;
    let first = panes.first()?.ends[0];
    let last = panes.last()?.ends[1];
    if panes.windows(2).any(|p| {
        let gap = p[1].ends[0] - p[0].ends[1];
        gap <= eps
            || gap > depth
            || gap > 0.4 * (p[0].ends[1] - p[0].ends[0]).min(p[1].ends[1] - p[1].ends[0])
    }) {
        return None;
    }
    let mut found: Option<(Aperture, Proof<'a>)> = None;
    // At least one uninterrupted rail must reach from jamb to jamb.
    for rail in ink {
        let y = rail.a.y;
        if (rail.b.y - y).abs() > eps
            || y.abs() < 0.49 * depth
            || y.abs() > depth
            || rail.a.x >= first - eps
            || rail.b.x <= last + eps
            || first - rail.a.x > depth
            || rail.b.x - last > depth
        {
            continue;
        }
        reserve(work, ink.len() * 3)?;
        let ends = [rail.a.x, rail.b.x];
        let mut proof = Proof::from([rail.id]);
        // The same face of the observed wall must end at both jambs.
        // An infinite line passing behind several units is insufficient.
        let face = depth * 0.5 * y.signum();
        let flank = |side: usize| {
            ink.iter().find(|l| {
                host_ink.contains(l.id)
                    && (l.a.y - face).abs().max((l.b.y - face).abs()) <= eps
                    && l.b.x - l.a.x > depth * 0.5
                    && ((if side == 0 { l.b.x } else { l.a.x }) - ends[side]).abs() <= eps
            })
        };
        let (Some(left), Some(right)) = (flank(0), flank(1)) else {
            continue;
        };
        proof.extend([left.id, right.id]);
        // Rebuild both glazing rails from finite strokes (including the
        // mullion). A pair of independent frames would break at the pier.
        let mut levels: Vec<(f64, Proof<'a>)> = Vec::new();
        let [a, b] = panes[0].ends;
        for l in ink {
            let z = l.a.y;
            if (z - l.b.y).abs() > eps
                || (z - y).abs() < depth * 0.1
                || z.abs() > depth * 1.5
                || l.a.x < ends[0] - eps
                || l.b.x > ends[1] + eps
                || l.a.x > a + eps
                || l.b.x < b - eps
                || levels.iter().any(|&(v, _)| (v - z).abs() <= eps)
            {
                continue;
            }
            reserve(work, ink.len())?;
            if let Some(ids) = chain(ink, z, ends, panes, eps) {
                levels.push((z, ids));
                if levels.len() > 2 {
                    break;
                }
            }
        }
        if levels.len() != 2 {
            continue;
        }
        let lo = levels[0].0.min(levels[1].0);
        let hi = levels[0].0.max(levels[1].0);
        if hi - lo < depth * 0.1 || hi - lo > depth || (lo - y) * (hi - y) <= 0. {
            continue;
        }
        let sides = [lo.min(-depth * 0.5).min(y), hi.max(depth * 0.5).max(y)];
        // Independently prove the entire depth at each end. A mullion
        // spanning just the glass is allowed, a wall-depth divider is not.
        reserve(work, ink.len() * 3)?;
        let (Some(l), Some(r)) = (
            jamb(ink, ends[0], sides, eps),
            jamb(ink, ends[1], sides, eps),
        ) else {
            continue;
        };
        let mut divider = false;
        for line in ink.iter().filter(|l| {
            l.a.x > ends[0] + eps
                && l.b.x < ends[1] - eps
                && l.b.x - l.a.x <= eps
                && l.a.y.min(l.b.y) <= -depth * 0.5 + eps
                && l.a.y.max(l.b.y) > -depth * 0.5 + eps
        }) {
            reserve(work, ink.len())?;
            if line.a.y.max(line.b.y) >= depth * 0.5 - eps
                || jamb(ink, line.a.x, [-depth * 0.5, depth * 0.5], eps).is_some()
            {
                divider = true;
                break;
            }
        }
        if divider {
            continue;
        }
        proof.extend(l);
        proof.extend(r);
        for (_, ids) in levels {
            proof.extend(ids);
        }
        if let Some((old, old_proof)) = &mut found {
            if old
                .ends
                .into_iter()
                .zip(ends)
                .any(|(a, b)| (a - b).abs() > eps)
                || old
                    .sides
                    .into_iter()
                    .zip(sides)
                    .any(|(a, b)| (a - b).abs() > eps)
            {
                return None;
            }
            old_proof.extend(proof);
        } else {
            found = Some((
                Aperture {
                    axis,
                    ends,
                    sides,
                    eps,
                },
                proof,
            ));
        }
    }
    found
}

/// Some exporters independently round the backing rectangle and its outline.
/// Allow only a backing anchored *outside* the measured jamb to enter a small
/// fraction of its outer bead. No tolerance applies between panes.
fn paint_clear(
    aperture: Aperture,
    panes: &[Sash],
    depth: f64,
    paints: &[&Primitive],
    work: &mut usize,
) -> bool {
    let [left, right] = aperture.ends;
    let tolerance = |bead: f64| (depth / 16.).min(bead / 6.);
    for paint in paints {
        let Shape::Polyline { points, .. } = &paint.shape else {
            continue;
        };
        if reserve(work, points.len().max(1)).is_none() {
            return false;
        }
        if aperture.extent_enters(points.iter().copied(), 0.) {
            let Some(rect) = crate::placement::painted_rectangle(&paint.shape) else {
                return false;
            };
            let corners = rect.map(|p| aperture.axis.project(p));
            let lo = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
            let hi = corners
                .iter()
                .map(|p| p.x)
                .fold(f64::NEG_INFINITY, f64::max);
            if !corners
                .iter()
                .all(|p| (p.x - lo).abs().min((p.x - hi).abs()) <= aperture.eps)
                || !(lo <= left - depth * 0.5 && hi <= left + tolerance(panes[0].ends[0] - left)
                    || hi >= right + depth * 0.5
                        && lo >= right - tolerance(right - panes[panes.len() - 1].ends[1]))
            {
                return false;
            }
        }
    }
    true
}

pub(in crate::windows) fn proposals(
    page: &PageScan,
    owners: &[Option<String>],
    frames: &[Opening],
) -> Vec<Frame> {
    // Optional pass. If the work bound is exhausted keep the original panes.
    let mut work = MAX_WORK;
    let Some(decisions) = page.placement_decisions.as_ref() else {
        return vec![];
    };
    let mut groups = BTreeMap::<&str, Vec<usize>>::new();
    for (i, (o, owner)) in page.openings.iter().zip(owners).enumerate() {
        if let [host] = o.host_wall_ids.as_slice()
            && owner.is_none()
            && o.kind == OpeningKind::Window
            && o.evidence == OpeningEvidence::FiniteWindowAssembly
        {
            groups.entry(host).or_default().push(i);
        }
    }
    groups.retain(|_, v| v.len() > 1);
    if groups.is_empty() {
        return vec![];
    }
    let blocked_ids: HashSet<_> = page
        .edges
        .iter()
        .flat_map(|e| &e.opening_ids)
        .chain(
            decisions
                .iter()
                .filter(|d| d.status == WallStatus::Ready)
                .flat_map(|d| &d.opening_ids),
        )
        .chain(page.room_connections.iter().map(|r| &r.opening_id))
        .collect();
    let walls: HashMap<_, _> = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    let decisions: HashMap<_, _> = decisions.iter().map(|d| (d.wall_id.as_str(), d)).collect();
    let ready: Vec<_> = page
        .walls
        .iter()
        .filter_map(|w| {
            let d = decisions.get(w.id.as_str()).copied()?;
            (d.status == WallStatus::Ready).then(|| effective_wall(w, Some(d)))
        })
        .collect();
    let mut lines = vec![];
    let mut paints = vec![];
    let authorized: HashSet<_> = page
        .placement_paint_ids
        .iter()
        .flatten()
        .chain(page.placement_polygon_paint_ids.iter().flatten())
        .collect();
    for p in &page.primitives {
        if let Shape::Polyline {
            points,
            filled: true,
            ..
        } = &p.shape
            // Large anonymous, unverified silhouettes include outlined text
            // and watermarks. Always retain authored or certified wall paint.
            && (points.len() <= 32 || authorized.contains(&p.id) || structural(p))
        {
            paints.push(p);
        }
        if matches!(
            p.layer_kind(),
            LayerKind::Unknown | LayerKind::Wall | LayerKind::Window
        ) && !super::super::drafted_fixture(p)
            && let Some(line) = Line::from(p)
        {
            lines.push(line);
        }
    }
    let mut result = Vec::new();
    for (host, members) in groups {
        let Some(&wall) = walls.get(host) else {
            continue;
        };
        let depth = wall.thickness;
        if wall.body != BodyEvidence::ParallelFaces
            || wall.curve.is_some()
            || !depth.is_finite()
            || depth <= 0.
            || !decisions
                .get(host)
                .is_some_and(|d| d.status != WallStatus::Ready)
        {
            continue;
        }
        if charge(&mut work, lines.len()).is_err() {
            return vec![];
        }
        let axis = Axis {
            origin: wall.start,
            along: (wall.end - wall.start).unit(),
        };
        let ink: Vec<_> = lines
            .iter()
            .map(|l| l.local(axis))
            .filter(|l| l.a.y.min(l.b.y) <= depth * 2. && l.a.y.max(l.b.y) >= -depth * 2.)
            .collect();
        let host_ink = wall.source_ids.iter().map(String::as_str).collect();
        let mut panes = Vec::new();
        for index in members {
            let o = &page.openings[index];
            let [a, b] = [o.start, o.end].map(|p| axis.project(p));
            let ends = [a.x.min(b.x), a.x.max(b.x)];
            if !blocked_ids.contains(&o.id)
                && a.y.abs().max(b.y.abs()) < depth * 0.002
                && ends[1] - ends[0] > depth
            {
                panes.push(Sash { index, ends });
            }
        }
        panes.sort_by(|a, b| a.ends[0].total_cmp(&b.ends[0]));
        for start in 0..panes.len() {
            for n in [2, 3] {
                let Some(group) = panes.get(start..start + n) else {
                    break;
                };
                if charge(&mut work, ink.len()).is_err() {
                    return vec![];
                }
                let Some((bounds, mut proof)) =
                    casing(group, axis, depth, &ink, &host_ink, &mut work)
                else {
                    if work == 0 {
                        return vec![];
                    }
                    continue;
                };
                let members: Vec<_> = group.iter().map(|p| p.index).collect();
                // At least one original stroke per observation must be part
                // of this casing. Coincident projected extents do not suffice.
                if members.iter().any(|&m| {
                    !page.openings[m]
                        .source_ids
                        .iter()
                        .any(|id| proof.contains(id.as_str()))
                }) {
                    continue;
                }
                let Ok(conflict) = blocked(bounds, &members, page, &walls, &ready, &[], &mut work)
                else {
                    return vec![];
                };
                if charge(&mut work, frames.len()).is_err() {
                    return vec![];
                }
                if conflict
                    || !paint_clear(bounds, group, depth, &paints, &mut work)
                    || frames
                        .iter()
                        .any(|o| bounds.extent_enters([o.start, o.end].into_iter(), 0.))
                {
                    continue;
                }
                for &m in &members {
                    proof.extend(page.openings[m].source_ids.iter().map(String::as_str));
                }
                let center = bounds.sides[0].midpoint(bounds.sides[1]);
                let [start, end] = bounds.ends.map(|x| axis.restore(Point::new(x, center)));
                result.push(Frame {
                    members,
                    opening: Opening {
                        id: String::new(),
                        page: page.page_number,
                        kind: OpeningKind::Window,
                        operation: "Unknown".into(),
                        host_wall_id: host.into(),
                        host_wall_ids: vec![host.into()],
                        start,
                        end,
                        hinge: None,
                        swing_observations: vec![],
                        physical_jambs: None,
                        source_ids: proof.into_iter().map(str::to_owned).collect(),
                        evidence: OpeningEvidence::CompositeWindowFrame,
                        requires_review: true,
                    },
                });
            }
        }
    }
    if work == 0 {
        return vec![];
    }
    let mut seen = HashSet::new();
    let mut ambiguous = HashSet::new();
    for i in result.iter().flat_map(|g| g.members.iter().copied()) {
        if !seen.insert(i) {
            ambiguous.insert(i);
        }
    }
    result.retain(|g| g.members.iter().all(|i| !ambiguous.contains(i)));
    result
}
