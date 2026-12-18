//! Whole-page paired-face layouts already supply physical spans, the wall
//! widths, signed opening cuts and canonical intersections. Split only at
//! actual incidences. An unconnected tip is never a license to extend stock.
use super::*;
use crate::model::{BodyEvidence, inside};
use crate::placement::exterior_piers::{corners, overlaps};

const MAX_RUNS: usize = 512;
const MAX_CUTS: usize = 12_000;
const PORTAL: &str = "paired_wall_jamb_threshold_no_material";
const ANGLE_EPS: f64 = 2e-5;

#[derive(Clone, Copy)]
struct Run<'a> {
    a: Point,
    b: Point,
    width: f64,
    opening: Option<&'a Opening>,
}

impl Run<'_> {
    fn tip(self, p: Point) -> bool {
        p == self.a || p == self.b
    }
}

/// A gap must start at a finite end directed out of its host, not at a
/// nearby corner or in a continuous body. A glazed return has one real
/// jamb per arm. Both arms must meet at the same independently drawn turn.
fn valid_hosts(walls: &HashMap<&str, &Wall>, openings: &[Opening]) -> bool {
    let mut elbows = HashMap::new();
    let mut seen = HashSet::new();
    let mut opening_ids = HashSet::new();
    for o in openings {
        if o.evidence != OpeningEvidence::PairedWallGap
            || o.id.is_empty()
            || !opening_ids.insert(o.id.as_str())
            || o.source_ids.is_empty()
            || o.source_ids.len() > 512
            || !o.host_wall_ids.contains(&o.host_wall_id)
            || !o.start.finite()
            || !o.end.finite()
            || o.start == o.end
        {
            return false;
        }
        let elbow = o.kind == OpeningKind::Window && o.operation == "Corner";
        if o.host_wall_ids.len() != if elbow { 1 } else { 2 } {
            return false;
        }
        let mut attached = [false; 2];
        for id in &o.host_wall_ids {
            let Some(&w) = walls.get(id.as_str()) else {
                return false;
            };
            let Some((side, tip, other)) = [(0, o.start, o.end), (1, o.end, o.start)]
                .into_iter()
                .find(|&(_, tip, _)| w.start == tip || w.end == tip)
            else {
                return false;
            };
            let back = if tip == w.start { w.end } else { w.start };
            let dir = (other - tip).unit();
            let skew = (back - tip).unit().cross(dir).abs();
            if attached[side]
                || !seen.insert((id, point_key(tip)))
                || (back - tip).dot(dir) >= 0.
                || skew > ANGLE_EPS
                || skew * other.distance(tip) > w.thickness * 0.001
            {
                return false;
            }
            attached[side] = true;
        }
        if elbow {
            let at = if attached[0] { o.end } else { o.start };
            elbows.entry(point_key(at)).or_insert_with(Vec::new).push(o);
        }
    }
    elbows.values().all(|pair| {
        let [a, b] = pair.as_slice() else {
            return false;
        };
        if a.host_wall_id == b.host_wall_id
            || (a.end - a.start).unit().dot((b.end - b.start).unit()).abs() > ANGLE_EPS
        {
            return false;
        }
        let stock: HashSet<_> = [a, b]
            .into_iter()
            .flat_map(|o| &walls[o.host_wall_id.as_str()].source_ids)
            .collect();
        let sources: HashSet<_> = a
            .source_ids
            .iter()
            .filter(|s| !stock.contains(*s))
            .collect();
        b.source_ids
            .iter()
            .filter(|s| sources.contains(*s))
            .collect::<HashSet<_>>()
            .len()
            >= 2
    })
}

/// Two competing, nearly parallel strips can claim the same material
/// without their centerlines crossing. Test the entire common interval,
/// including both widths, and also protect the clearance of a framed gap.
fn overlapping_lanes(a: Run<'_>, b: Run<'_>, eps: f64) -> bool {
    let u = (a.b - a.a).unit();
    let v = b.b - b.a;
    if u.cross(v.unit()).abs() > 0.02 {
        return false;
    }
    let d = b.a - a.a;
    let x = d.dot(u);
    let y = x + v.dot(u);
    let start = x.min(y).max(0.);
    let end = x.max(y).min(a.a.distance(a.b));
    if end - start <= eps {
        return false;
    }
    let offset = |at: f64| u.cross(d + v * ((at - x) / (y - x)));
    let (l, r) = (offset(start), offset(end));
    let half = (a.width + b.width) * 0.5;
    l.min(r) < half - eps && l.max(r) > -half + eps
}

// A foreign wall may occupy part of the opening while remaining short of
// its centerline. The only exception is a partition tip on a signed bay
// chord. The pairwise intersection test checks that actual tee below.
fn clear_of_stock(w: &Wall, gap: Run<'_>, hit: Option<Point>, eps: f64) -> bool {
    let Some(o) = gap.opening else { return true };
    if o.host_wall_ids.contains(&w.id)
        || hit.is_some_and(|p| !gap.tip(p) && (p == w.start || p == w.end))
    {
        return true;
    }
    !overlaps(
        corners(w.start, w.end, w.thickness),
        corners(gap.a, gap.b, gap.width),
        eps,
    )
}

/// Crossings subdivide both walls. A tee uses the actual tip so there is
/// only one vertex even when projecting onto a long run rounds one bit.
/// A partition may terminate at the chord of a projecting bay, but it
/// must never pass through it or end in a door or a flat pane.
fn intersection(a: Run<'_>, b: Run<'_>, eps: f64) -> Option<Option<Point>> {
    // Signed tips already coincide. Avoid calculating their intersection by
    // dividing by the near-zero cross product of two quantized collinear
    // directions. The lane test has separately ruled out overlap.
    if b.tip(a.a) || b.tip(a.b) {
        return Some(None);
    }
    let u = a.b - a.a;
    let v = b.b - b.a;
    let d = b.a - a.a;
    let den = u.cross(v);
    if den.abs() <= eps * (u.norm() + v.norm()) {
        return Some(None);
    }
    let s = d.cross(v) / den;
    let t = d.cross(u) / den;
    let at = a.a + u * s;
    if on_segment(at, a.a, a.b).0.distance(at) > eps
        || on_segment(at, b.a, b.b).0.distance(at) > eps
    {
        return Some(None);
    }
    let p = [a.a, a.b, b.a, b.b]
        .into_iter()
        .find(|q| at.distance(*q) <= eps)
        .unwrap_or(at);
    if !p.finite()
        || (!a.tip(p) && !(0.0..1.0).contains(&s))
        || (!b.tip(p) && !(0.0..1.0).contains(&t))
    {
        return None;
    }
    for (run, other) in [(a, b), (b, a)] {
        let Some(o) = run.opening else { continue };
        if !run.tip(p)
            && !(o.kind == OpeningKind::Window
                && o.operation == "Bay"
                && other.opening.is_none()
                && other.tip(p)
                && den.abs() >= u.norm() * v.norm() * (1. - 1e-9))
        {
            return None;
        }
    }
    Some(Some(p))
}

fn cuts(walls: &[Wall], openings: &[Opening]) -> Option<Vec<Vec<Point>>> {
    if walls.is_empty() || walls.len().saturating_add(openings.len()) > MAX_RUNS {
        return None;
    }
    let mut by_id = HashMap::new();
    let mut scale = 1_f64;
    let mut runs = Vec::with_capacity(walls.len() + openings.len());
    for w in walls {
        if w.id.is_empty()
            || by_id.insert(w.id.as_str(), w).is_some()
            || w.curve.is_some()
            || w.body != BodyEvidence::ParallelFaces
            || w.source_ids.len() < 2
            || w.source_ids.len() > 512
            || !w.thickness.is_finite()
            || w.thickness <= 0.
            || !w.start.finite()
            || !w.end.finite()
            || w.start == w.end
        {
            return None;
        }
        scale = scale.max(w.start.norm()).max(w.end.norm());
        runs.push(Run {
            a: w.start,
            b: w.end,
            width: w.thickness,
            opening: None,
        });
    }
    if !valid_hosts(&by_id, openings) {
        return None;
    }
    runs.extend(openings.iter().map(|o| Run {
        a: o.start,
        b: o.end,
        width: by_id[o.host_wall_id.as_str()].thickness,
        opening: Some(o),
    }));
    let eps = scale * 128. * f64::EPSILON;
    let mut result = runs.iter().map(|r| vec![r.a, r.b]).collect::<Vec<_>>();
    let mut count = runs.len() * 2;
    for (i, &run) in runs.iter().enumerate() {
        for (j, &other) in runs.iter().enumerate().skip(i + 1) {
            if overlapping_lanes(run, other, eps) {
                return None;
            }
            let hit = intersection(run, other, eps)?;
            if other.opening.is_some()
                && let Some(w) = walls.get(i)
                && !clear_of_stock(w, other, hit, eps)
            {
                return None;
            }
            if let Some(p) = hit {
                for (k, line) in [(i, run), (j, other)] {
                    if !line.tip(p) {
                        count += 1;
                        if count > MAX_CUTS {
                            return None;
                        }
                        result[k].push(p);
                    }
                }
            }
        }
    }
    for (points, r) in result.iter_mut().zip(runs) {
        let station = |p: Point| (p - r.a).dot(r.b - r.a);
        points.sort_by(|a, b| station(*a).total_cmp(&station(*b)));
        // Coincident cuts on an opening would allow two opposed stems
        // to pass through a bay. Only solid intersections may coalesce.
        if r.opening.is_none() {
            points.dedup();
        }
        if points.first() != Some(&r.a)
            || points.last() != Some(&r.b)
            || points.windows(2).any(|w| w[0].distance(w[1]) <= eps)
        {
            return None;
        }
    }
    Some(result)
}

pub(crate) fn paired_runs_consistent(walls: &[Wall], openings: &[Opening]) -> bool {
    let Some(sections) = cuts(walls, openings) else {
        return false;
    };
    // Test the actual incidence graph before the legacy tolerance-based
    // topology pass. A true free tip is fine; a second island is not.
    let mut neighbors = vec![Vec::new(); sections.len()];
    let mut owner = HashMap::new();
    for (i, points) in sections.iter().enumerate() {
        for &p in points {
            if let Some(j) = owner.insert(point_key(p), i) {
                neighbors[i].push(j);
                neighbors[j].push(i);
            }
        }
    }
    let mut seen = vec![false; sections.len()];
    let mut stack = vec![0];
    while let Some(i) = stack.pop() {
        if !seen[i] {
            seen[i] = true;
            stack.extend(neighbors[i].iter().copied());
        }
    }
    seen.into_iter().all(|hit| hit)
}

pub(crate) fn build_paired_runs(page: &PageScan) -> Result<ConnectionPass, String> {
    let error = "inconsistent certified paired-wall geometry";
    let decisions = page.placement_decisions.as_ref().ok_or(error)?;
    if decisions.len() != page.walls.len()
        || !page.window_panes.is_empty()
        || !decisions.iter().zip(&page.walls).all(|(d, w)| {
            d.reason == WallReason::PairedWallNetwork
                && d.status == WallStatus::Ready
                && d.wall_id == w.id
                && d.placement_extent.is_none()
        })
    {
        return Err(error.into());
    }
    let sections = cuts(&page.walls, &page.openings).ok_or(error)?;
    let mut graph = Builder::new(page.page_number);
    let mut work = MAX_WORK;
    for (i, line) in sections.iter().enumerate() {
        let (kind, owners, openings, sources, evidence) = if let Some(w) = page.walls.get(i) {
            (
                ConnectionKind::Wall,
                vec![w.id.clone()],
                vec![],
                &w.source_ids,
                "paired_wall_visible_faces",
            )
        } else {
            let o = &page.openings[i - page.walls.len()];
            (
                if o.kind == OpeningKind::Door {
                    ConnectionKind::DoorThreshold
                } else {
                    ConnectionKind::WindowThreshold
                },
                ids(o.host_wall_ids.clone()),
                vec![o.id.clone()],
                &o.source_ids,
                PORTAL,
            )
        };
        for pair in line.windows(2) {
            charge(&mut work, sources.len() + 1)?;
            graph.edge(Link {
                a: pair[0],
                b: pair[1],
                kind,
                wall_ids: owners.clone(),
                opening_ids: openings.clone(),
                source_ids: sources.clone(),
                evidence,
                anchors: [None, None],
            })?;
        }
    }
    let mut report = ConnectionPass {
        revision: 1,
        page_number: page.page_number,
        nodes: graph.nodes,
        edges: graph.edges,
        components: vec![],
        boundary_candidates: vec![],
        uncertain_gaps: vec![],
        omitted_walls: vec![],
        diagnostics: vec![],
        requires_review: true,
    };
    finish(
        page,
        &mut report,
        epsilon(page),
        &mut work,
        &HashSet::new(),
        ExteriorLinks::None,
    )?;
    // Only the unique outer walk of a complete planar network can identify
    // the exterior. A closed interior room in a fragment is insufficient.
    if let [ring] = report.boundary_candidates.as_mut_slice()
        && report.components.len() == 1
        && report.uncertain_gaps.is_empty()
        && ring.wall_ids.len() >= 3
        && !ring.opening_ids.is_empty()
        && report.nodes.iter().all(|n| (2..=4).contains(&n.degree))
        && report.nodes.len().saturating_mul(ring.node_ids.len()) <= work / 2
    {
        let border: HashSet<_> = ring.node_ids.iter().collect();
        if report
            .nodes
            .iter()
            .all(|n| border.contains(&n.id) || inside(n.position, &ring.polygon))
        {
            ring.exterior_status = "source_authored_exterior_wall_axis_cycle".into();
        }
    }
    Ok(report)
}
