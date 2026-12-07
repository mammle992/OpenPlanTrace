//! A partly open leaf can establish a signed door without a prior frame observation.
use super::*;
use crate::placement::painted_rectangle;

struct Threshold<'a> {
    ends: [Point; 2],
    clear: [Point; 4],
    ids: [&'a str; 2],
    width: f64,
}

fn ink(sources: &HashMap<&str, &Primitive>, line: Line<'_>) -> bool {
    sources
        .get(line.id)
        .and_then(|p| p.stroke_width)
        .is_some_and(|v| v.is_finite() && v > 0.)
}

fn axis_order(line: Line<'_>, axis: Point) -> [Point; 2] {
    if (line.b - line.a).dot(axis) > 0. {
        [line.a, line.b]
    } else {
        [line.b, line.a]
    }
}

fn threshold<'a>(
    rough: &Aperture<'_>,
    lines: &[Line<'a>],
    sources: &HashMap<&str, &Primitive>,
    eps: f64,
) -> Option<Threshold<'a>> {
    let axis = (rough.end - rough.start).unit();
    let normal = Point::new(-axis.y, axis.x);
    let half = rough.clear[0].distance(rough.clear[3]) * 0.5 + eps;
    // Two long frame edges beginning and ending at the two rough caps.
    // Their exact source endpoints replace the slightly fitted arc axis.
    let edge = |side| {
        let [a, b] = [rough.start, rough.end].map(|p| p + normal * (side * half));
        let mut found = lines.iter().copied().filter(|l| l.matches(a, b, eps));
        let first = found.next()?;
        found
            .all(|l| l.matches(first.a, first.b, 1e-7))
            .then_some(first)
    };
    let [a, b] = [edge(-1.)?, edge(1.)?];
    let [[a0, a1], [b0, b1]] = [a, b].map(|l| axis_order(l, axis));
    let width = a0.distance(b0);
    let gap = a1 - a0;
    if !ink(sources, a) && !ink(sources, b)
        || ((b1 - b0) - gap).norm() > 1e-7
        || gap.unit().dot(b0 - a0).abs() > 1e-7
        || width <= 2. * eps
    {
        return None;
    }
    let start = (a0 + b0) * 0.5;
    let end = (a1 + b1) * 0.5;
    let u = gap.unit();
    Some(Threshold {
        ends: [start, end],
        clear: strip(start + u * eps, end - u * eps, width - 2. * eps),
        ids: [a.id, b.id],
        width,
    })
}

fn closed_frame<'a>(
    leaf: &Leaf<'_>,
    threshold: &Threshold<'_>,
    lines: &[Line<'a>],
    sources: &HashMap<&str, &Primitive>,
    eps: f64,
    work: &mut usize,
) -> Result<Option<[&'a str; 4]>, ()> {
    let [start, end] = threshold.ends;
    let axis = (end - start).unit();
    let limits = |p: Point| {
        let d = p - start;
        d.dot(axis) > eps
            && (p - end).dot(axis) < -eps
            && axis.cross(d).abs() <= threshold.width * 0.5 + eps
    };
    let rails: Vec<_> = lines
        .iter()
        .copied()
        .filter(|l| {
            let d = l.b - l.a;
            (leaf.radius * 0.90..=leaf.radius * 1.01).contains(&d.norm())
                && d.cross(axis).abs() <= eps
                && [l.a, l.b].into_iter().all(limits)
        })
        .collect();
    *work = work
        .checked_sub(
            rails
                .len()
                .saturating_pow(2)
                .saturating_mul(lines.len())
                .saturating_mul(2),
        )
        .ok_or(())?;
    let mut frame = None;
    for (i, a) in rails.iter().copied().enumerate() {
        let [a0, a1] = axis_order(a, axis);
        for b in rails[i + 1..].iter().copied() {
            let [b0, b1] = axis_order(b, axis);
            let offset = b0 - a0;
            if offset.dot(axis).abs() > eps
                || (b1 - a1 - offset).norm() > eps
                || !(leaf.radius * 0.015..=leaf.radius * 0.08).contains(&offset.norm())
                || (a0 - leaf.hinge).dot(axis).abs() > leaf.radius * 0.08
                || (a1 - leaf.closed).dot(axis).abs() > leaf.radius * 0.08
                || [a0, b0].into_iter().all(|p| {
                    on_segment(p, leaf.hinge, leaf.closed).0.distance(p) > leaf.radius * 0.045
                })
            {
                continue;
            }
            let cap = |p, q| {
                lines
                    .iter()
                    .copied()
                    .find(|l| l.matches(p, q, eps) && ink(sources, *l))
            };
            let Some((first, last)) = cap(a0, b0).zip(cap(a1, b1)) else {
                continue;
            };
            let mut proof = [a.id, b.id, first.id, last.id];
            proof.sort_unstable();
            if proof.windows(2).any(|pair| pair[0] == pair[1])
                || frame.is_some_and(|prior| prior != proof)
            {
                return Ok(None);
            }
            frame = Some(proof);
        }
    }
    Ok(frame)
}

struct Paint<'a> {
    id: &'a str,
    layer: &'a str,
    corners: [Point; 4],
}

fn terminals<'a>(
    threshold: &Threshold<'_>,
    paint: &[Paint<'a>],
    layer: &str,
    eps: f64,
    work: &mut usize,
) -> Result<Option<[&'a str; 2]>, ()> {
    let [start, end] = threshold.ends;
    let axis = (end - start).unit();
    let length = start.distance(end);
    let width = threshold.width;
    let mut candidates = [vec![], vec![]];
    for p in paint.iter().filter(|p| p.layer == layer) {
        if overlaps(p.corners, threshold.clear) {
            return Ok(None);
        }
        let range = |project: fn(Point, Point) -> f64| {
            p.corners
                .into_iter()
                .map(|v| project(axis, v - start))
                .fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], v| {
                    [lo.min(v), hi.max(v)]
                })
        };
        let [lo, hi] = range(Point::dot);
        let [left, right] = range(Point::cross);
        if (left + right).abs() > eps
            || !(width * 0.60..=width + eps).contains(&(right - left))
            || hi - lo < width * 0.35
        {
            continue;
        }
        let terminal = if hi.abs() <= eps {
            &mut candidates[0]
        } else if (lo - length).abs() <= eps {
            &mut candidates[1]
        } else {
            continue;
        };
        // Bounding boxes alone cannot certify a tilted piece of paint.
        if !p.corners.iter().all(|&v| {
            let q = v - start;
            [lo, hi].into_iter().any(|t| (t - axis.dot(q)).abs() <= eps)
                && [left, right]
                    .into_iter()
                    .any(|t| (t - axis.cross(q)).abs() <= eps)
        }) {
            continue;
        }
        terminal.push((p.id, left, right));
    }
    *work = work
        .checked_sub(candidates[0].len().saturating_mul(candidates[1].len()))
        .ok_or(())?;
    let left = candidates[0].iter().flat_map(|a| {
        candidates[1]
            .iter()
            .filter(move |b| (a.1 - b.1).abs().max((a.2 - b.2).abs()) <= eps)
            .map(move |b| [a.0, b.0])
    });
    let mut matches = left.take(2);
    let Some(result) = matches.next() else {
        return Ok(None);
    };
    Ok(matches.next().is_none().then_some(result))
}

pub(super) fn recover<'a>(
    page: &PageScan,
    lines: &[Line<'a>],
    leaves: &[Leaf<'a>],
    signs: &Signs<'a>,
    changes: &Changes,
    clear: impl Fn(&Aperture<'_>, Option<&str>) -> bool,
) -> Vec<Opening> {
    let Some(ids) = page.placement_paint_ids.as_ref() else {
        return vec![];
    };
    if ids.is_empty() || leaves.is_empty() {
        return vec![];
    }
    let Some(mut work) = MAX_GEOMETRY_WORK.checked_sub(
        leaves
            .len()
            .saturating_mul(lines.len().saturating_add(ids.len())),
    ) else {
        return vec![];
    };
    let sources: HashMap<_, _> = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let paint: Vec<_> = ids
        .iter()
        .filter_map(|id| {
            let p = sources.get(id.as_str())?;
            Some(Paint {
                id,
                layer: p.layer_name(),
                corners: painted_rectangle(&p.shape)?,
            })
        })
        .collect();
    let mut used: BTreeSet<_> = page
        .opening_evidence()
        .chain(changes.singles.iter().map(|(_, _, o)| o))
        .chain(&changes.appended)
        .flat_map(|o| {
            o.swing_observations
                .iter()
                .map(|s| s.arc_source_id.as_str())
        })
        .collect();
    let Ok(pockets) = super::super::pocket_sliding::protected_cuts(page) else {
        return vec![];
    };
    let mut proposals = vec![];
    for leaf in leaves {
        if !leaf.arc.id.starts_with("pdf:") || !used.insert(leaf.arc.id.as_str()) {
            continue;
        }
        let Some(sign) = signs.at(leaf.arc, leaf.hinge, leaf.closed) else {
            continue;
        };
        let layer = leaf.arc.layer_name();
        let local: Vec<_> = lines
            .iter()
            .copied()
            .filter(|l| {
                l.layer == layer
                    && l.id.starts_with("pdf:")
                    && [l.a, l.b].into_iter().all(|p| {
                        p.distance(leaf.hinge).min(p.distance(leaf.closed)) <= leaf.radius * 0.65
                    })
            })
            .take(97)
            .collect();
        if local.len() > 96 {
            continue;
        }
        let Some(remaining) = work.checked_sub(local.len().saturating_pow(2)) else {
            return vec![];
        };
        work = remaining;
        let Some(mut rough) = aperture(&local, layer, leaf.hinge, leaf.closed) else {
            continue;
        };
        let eps = leaf.radius * 0.003;
        let Some(t) = threshold(&rough, &local, &sources, eps) else {
            continue;
        };
        rough.clear = t.clear;
        if !clear(&rough, None)
            || pockets.iter().any(|&p| overlaps(t.clear, p))
            || changes
                .appended
                .iter()
                .any(|o| overlaps(t.clear, strip(o.start, o.end, 0.001)))
        {
            continue;
        }
        let Ok(frame) = closed_frame(leaf, &t, &local, &sources, eps, &mut work) else {
            return vec![];
        };
        let Some(frame) = frame else {
            continue;
        };
        let Ok(paint_ids) = terminals(&t, &paint, layer, eps, &mut work) else {
            return vec![];
        };
        let Some(paint_ids) = paint_ids else {
            continue;
        };
        let mut ids = BTreeSet::from(sign);
        ids.extend(rough.ids);
        ids.extend(leaf.sources);
        ids.extend(t.ids);
        ids.extend(frame);
        ids.extend(paint_ids);
        ids.insert(&leaf.arc.id);
        proposals.push((leaf, t, ids));
    }
    if proposals.len().saturating_pow(2) > work {
        return vec![];
    }
    let mut result = Vec::new();
    for (i, (leaf, threshold, ids)) in proposals.iter().enumerate() {
        if proposals
            .iter()
            .enumerate()
            .any(|(j, (_, other, _))| i != j && overlaps(threshold.clear, other.clear))
        {
            continue;
        }
        let [start, end] = threshold.ends;
        result.push(Opening {
            id: format!("{SINGLE_PREFIX}{}:{}", page.page_number, result.len() + 1),
            page: page.page_number,
            kind: OpeningKind::Door,
            operation: "Hinged".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start,
            end,
            hinge: Some(leaf.hinge),
            swing_observations: vec![leaf.observation()],
            source_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            evidence: OpeningEvidence::AuthoredShortSwingDoor,
            requires_review: true,
            physical_jambs: None,
        });
    }
    result
}
