//! Two measured openings can leave a shared T-shaped pier. A complete face
//! crosses it, while the two breaks on the opposite side must meet the exact
//! corners of one already placed transverse partition.
use super::*;
use crate::placement::masked_junction_stock::Ready;

struct Group {
    bodies: [Wall; 3],
    doors: [String; 2],
    branch: String,
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

struct Ink<'a> {
    lines: Vec<Stroke<'a>>,
    eps: f64,
}

impl<'a> Ink<'a> {
    fn line(&self, a: Point, b: Point) -> Option<Stroke<'a>> {
        unique(self.lines.iter().copied().filter(|l| {
            l.from(a, self.eps)
                .is_some_and(|far| far.distance(b) <= self.eps)
        }))
    }

    // Require both finish strokes, both inner faces, and a full segmented
    // cap at the *outer* end. An opening marker alone supplies none of these.
    fn outer(
        &self,
        at: Point,
        far: Point,
        normal: Point,
        half: f64,
        pen: f64,
    ) -> Option<(f64, Vec<String>)> {
        let mut ids = vec![];
        let mut inset = None::<f64>;
        for n in [normal, normal * (-1.)] {
            let a = at + n * half;
            let b = far + n * half;
            let face = self.line(a, b)?;
            if (face.pen - pen).abs() > self.eps {
                return None;
            }
            let (lip, inner) = unique(self.lines.iter().filter_map(|s| {
                let tip = s.from(b, self.eps)?;
                let v = tip - far;
                let width = v.dot(n);
                (v.cross(n).abs() <= self.eps
                    && width > half * 0.5
                    && width < half - self.eps
                    && (s.pen - pen).abs() <= self.eps)
                    .then_some((s.id, width))
            }))?;
            if inset.is_some_and(|v| (v - inner).abs() > self.eps) {
                return None;
            }
            inset = Some(inner);
            let core = self.line(at + n * inner, far + n * inner)?;
            if (core.pen - pen).abs() > self.eps {
                return None;
            }
            ids.extend([face.id.to_owned(), lip.to_owned(), core.id.to_owned()]);
        }
        let inner = inset?;
        let cap = self.line(far + normal * inner, far - normal * inner)?;
        if (cap.pen - pen).abs() > self.eps {
            return None;
        }
        ids.push(cap.id.to_owned());
        Some((inner, ids))
    }
}

fn group(
    page: &PageScan,
    ready: &Ready<'_>,
    claimed: &HashSet<&String>,
    a: &Opening,
    b: &Opening,
    work: &mut usize,
) -> Option<Group> {
    let proof = a.physical_jambs.as_ref()?;
    let other = b.physical_jambs.as_ref()?;
    if proof.source_layer != other.source_layer || a.host_wall_id == b.host_wall_id {
        return None;
    }
    let axis = (a.end - a.start).unit();
    let v = b.end - a.end;
    let eps = a.start.distance(a.end) * 1e-6;
    if eps <= 0.
        || v.dot(axis) <= eps
        || v.cross(axis).abs() > eps
        || (b.start - b.end).cross(axis).abs() > eps
        || (b.start - b.end).dot(axis) <= eps
    {
        return None;
    }
    let mut charge = |n| {
        let remaining = work.checked_sub(n);
        *work = remaining.unwrap_or_default();
        remaining
    };
    charge(page.walls.len() * 2 + ready.len())?;
    let host = |o: &Opening| page.walls.iter().find(|w| w.id == o.host_wall_id);
    let (left, right) = (host(a)?, host(b)?);
    let half = left.thickness * 0.5;
    if (left.thickness - right.thickness).abs() > eps
        || half <= eps
        || v.norm() <= 2. * half
        || v.norm() > a.start.distance(a.end).min(b.start.distance(b.end))
    {
        return None;
    }
    let far =
        |o: &Opening, w: &Wall| {
            let u = (o.start - o.end).unit();
            unique([w.start, w.end].into_iter().filter(|&p| {
                (p - o.start).cross(u).abs() <= eps && (p - o.start).dot(u) > half * 0.5
            }))
        };
    let (p, q) = (far(a, left)?, far(b, right)?);
    let (branch, mid) = unique(ready.iter().filter_map(|(w, d)| {
        if d.reason != WallReason::SourceBoundedVisibleInsulationAssembly
            || w.curve.is_some()
            || (w.thickness - left.thickness).abs() > eps
            || (w.end - w.start).unit().dot(axis).abs() > 1e-6
        {
            return None;
        }
        let mid = unique([w.start, w.end].into_iter().filter(|&p| {
            let t = p - a.end;
            (axis.cross(t).abs() - half).abs() <= eps
                && t.dot(axis) > half + eps
                && t.dot(axis) < v.norm() - half - eps
        }))?;
        Some((w.as_ref(), mid))
    }))?;
    let n = Point::new(-axis.y, axis.x) * axis.cross(mid - a.end).signum();
    charge(page.primitives.len())?;
    let lines = page
        .primitives
        .iter()
        .filter_map(|src| {
            if src.layer.as_deref() != Some(proof.source_layer.as_str())
                || !structural(src)
                || claimed.contains(&src.id)
            {
                return None;
            }
            let Shape::Line { start, end } = src.shape else {
                return None;
            };
            Some(Stroke {
                id: &src.id,
                a: start,
                b: end,
                pen: src.stroke_width.unwrap_or_default(),
            })
        })
        .collect::<Vec<_>>();
    charge(32 * lines.len())?;
    let ink = Ink { lines, eps };
    let full = ink.line(a.end - n * half, b.end - n * half)?;
    if full.pen <= eps {
        return None;
    }
    let (j, mut left_ids) = ink.outer(a.start, p, n, half, full.pen)?;
    let (k, mut right_ids) = ink.outer(b.start, q, n, half, full.pen)?;
    if (j - k).abs() > eps {
        return None;
    }
    let mut middle = vec![full.id.to_owned()];
    // Confirm the join independently on the core and finish faces. The
    // interrupted portions must stop on the two corresponding T faces.
    let center = mid - n * half;
    for (at, u) in [(a.end, axis * (-1.)), (b.end, axis)] {
        let finish = ink.line(at + n * half, mid + u * half)?;
        let core = ink.line(at + n * j, center + n * j + u * j)?;
        let far_core = ink.line(at - n * j, center - n * j + u * j)?;
        // The finish backing can produce an additional, unstroked outline
        // coincident with the transverse seat. Require a unique heavy stroke.
        let seat = unique(ink.lines.iter().filter(|l| {
            (l.pen - full.pen).abs() <= eps
                && l.from(mid + u * j, eps)
                    .is_some_and(|p| p.distance(center + n * j + u * j) <= eps)
        }))?;
        if (far_core.pen - full.pen).abs() > eps {
            return None;
        }
        middle.extend([finish.id, core.id, far_core.id, seat.id].map(str::to_owned));
    }
    let cross = ink.line(center - axis * j - n * j, center + axis * j - n * j)?;
    if (cross.pen - full.pen).abs() > eps {
        return None;
    }
    middle.push(cross.id.to_owned());
    left_ids.extend(proof.cap_source_ids.iter().cloned());
    right_ids.extend(other.cap_source_ids.iter().cloned());
    middle.extend(
        proof
            .cap_source_ids
            .iter()
            .chain(&other.cap_source_ids)
            .cloned(),
    );
    let wall = |id, start, end, source_ids| Wall {
        id: format!("{PREFIX}pier:{}:{id}", a.id),
        page: page.page_number,
        start,
        end,
        thickness: left.thickness,
        body: BodyEvidence::ParallelFaces,
        curve: None,
        source_ids,
        requires_review: true,
    };
    Some(Group {
        doors: [a.id.clone(), b.id.clone()],
        branch: branch.id.clone(),
        bodies: [
            wall(0, p, a.start, left_ids),
            wall(1, a.end, b.end, middle),
            wall(2, b.start, q, right_ids),
        ],
    })
}

pub(super) fn append(page: &mut PageScan) -> Result<(), String> {
    let doors = page
        .openings
        .iter()
        .filter(|o| {
            o.kind == OpeningKind::Door
                && o.evidence == OpeningEvidence::FiniteJambSwing
                && o.physical_jambs.as_ref().is_some_and(|p| p.revision == 3)
        })
        .collect::<Vec<_>>();
    if doors.len() < 2 || doors.len().saturating_mul(doors.len()) > MAX_WORK {
        return Ok(());
    }
    let ds = page
        .placement_decisions
        .as_ref()
        .ok_or("missing paired door decisions")?;
    if ds.len() != page.walls.len() {
        return Err("misaligned paired door decisions".into());
    }
    if !ds.iter().any(|d| {
        d.status == WallStatus::Ready
            && d.reason == WallReason::SourceBoundedVisibleInsulationAssembly
    }) {
        return Ok(());
    }
    let ready = page
        .walls
        .iter()
        .zip(ds)
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect::<Vec<_>>();
    let obstacles = occupied(page, &ready);
    let claimed = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect::<HashSet<_>>();
    let mut proposals = vec![];
    let mut work = MAX_WORK;
    let area = |w: &Wall| corners(w.start, w.end, w.thickness);
    for (i, a) in doors.iter().enumerate() {
        for b in &doors[..i] {
            let Some(g) = group(page, &ready, &claimed, a, b, &mut work) else {
                if work == 0 {
                    return Ok(());
                }
                continue;
            };
            let Some(rest) = work.checked_sub(5 * obstacles.len() + 9 * proposals.len()) else {
                return Ok(());
            };
            work = rest;
            if g.bodies.iter().any(|w| {
                obstacles.iter().any(|o| {
                    overlaps(area(w), o.outline, w.thickness * 1e-5)
                        || (o.host.is_some() && beside_ready_wall(w, o.outline))
                })
            }) {
                continue;
            }
            if [a, b].iter().any(|o| {
                obstacles.iter().any(|r| {
                    r.host.is_some()
                        && overlaps(
                            corners(o.start, o.end, g.bodies[0].thickness),
                            r.outline,
                            1e-6,
                        )
                })
            }) {
                continue;
            }
            if proposals.iter().any(|other: &Group| {
                other
                    .bodies
                    .iter()
                    .any(|w| g.bodies.iter().any(|q| overlaps(area(w), area(q), 1e-6)))
            }) {
                return Ok(());
            }
            proposals.push(g);
        }
    }
    let ds = page.placement_decisions.as_mut().unwrap();
    for g in proposals {
        for (i, w) in g.bodies.into_iter().enumerate() {
            let opening_ids = if i == 1 {
                g.doors.to_vec()
            } else {
                vec![g.doors[i / 2].clone()]
            };
            ds.push(WallDecision {
                wall_id: w.id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("p{}:{}", w.page, w.id),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: if i == 1 {
                    vec![g.branch.clone()]
                } else {
                    vec![]
                },
                support_source_ids: w.source_ids.clone(),
                opening_ids,
                room_ids: vec![],
                placement_extent: None,
            });
            page.semantics.routing.push(wall_route(&w));
            page.walls.push(w);
        }
    }
    Ok(())
}
