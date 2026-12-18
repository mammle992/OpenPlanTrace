//! Recover signed short-swing jambs after classification. The signed symbol
//! may use the clear lane, the full opening or the slightly rotated hinge
//! chord. Only the two transverse source caps set the placement threshold.
use super::*;
use serde_json::{Value, json};

const STOCK: &str = "short-frame:";

fn signed(o: &Opening) -> bool {
    o.evidence == OpeningEvidence::AuthoredShortSwingDoor
        && o.kind == OpeningKind::Door
        && matches!(o.swing_observations.len(), 1 | 2)
}

/// Pick the outermost transverse strokes that already contributed to
/// detection. A drawn inset stop cannot replace a missing side of a cap.
fn frame<'a>(
    o: &Opening,
    index: &Index<'a>,
    ink: &Layer<'a>,
    layer: &str,
) -> Option<([Point; 2], f64, Vec<String>)> {
    let length = o.start.distance(o.end);
    let ray = Axis {
        origin: o.start,
        unit: (o.end - o.start).unit(),
    };
    let mut ends = [vec![], vec![]];
    for id in &o.source_ids {
        let source = index.sources.get(id.as_str())?;
        if source.layer.as_deref() != Some(layer) || !structural(source) {
            continue;
        }
        let Shape::Line { start, end } = source.shape else {
            continue;
        };
        let [a, b] = [start, end].map(|p| ray.local(p));
        if (a.x - b.x).abs() > 0.003 * (a.y - b.y).abs()
            || (a.y - b.y).abs() < length * 1e-6
            || a.y.abs().max(b.y.abs()) > length * 0.16
        {
            continue;
        }
        let x = (a.x + b.x) * 0.5;
        if x.abs().min((x - length).abs()) > length * 0.08 {
            continue;
        }
        ends[usize::from(x > length * 0.5)].push((x, start, end));
    }
    let mut centers = [o.start, o.end];
    let mut widths = [0.; 2];
    for (i, strokes) in ends.iter().enumerate() {
        let sign = if i == 0 { -1. } else { 1. };
        let outer = strokes.iter().map(|s| sign * s.0).reduce(f64::max)?;
        let on_face = strokes
            .iter()
            .filter(|s| outer - sign * s.0 <= length * 0.001)
            .flat_map(|s| [s.1, s.2]);
        let by_y = |a: &Point, b: &Point| ray.local(*a).y.total_cmp(&ray.local(*b).y);
        let low = on_face.clone().min_by(by_y)?;
        let high = on_face.max_by(by_y)?;
        centers[i] = (low + high) * 0.5;
        widths[i] = low.distance(high);
    }
    let [a, b] = centers;
    let width = widths[0];
    let eps = width * 1e-5;
    let axis = Axis {
        origin: a,
        unit: (b - a).unit(),
    };
    if !(0.04..0.25).contains(&(width / length))
        || (width - widths[1]).abs() > eps
        || a.distance(b) < length - length * 0.001
        || a.distance(b) > length * 1.16
        || axis.unit.dot(ray.unit) < 0.99999
        || (ray.local(a).x + ray.local(b).x - length).abs() > width * 0.02
        || ray.local(a).y.abs().max(ray.local(b).y.abs()) > width * 0.05
    {
        return None;
    }
    let mut ids = BTreeSet::new();
    for station in [0., a.distance(b)] {
        let part = cap(ink, axis, station, width * 0.5, eps)?;
        if !part.iter().any(|&id| o.source_ids.iter().any(|s| s == id)) {
            return None;
        }
        ids.extend(part.into_iter().map(str::to_owned));
    }
    Some((centers, width, ids.into_iter().collect()))
}

/// Double leaves sometimes meet a tiny return at each jamb. In this case
/// place the certified rectangular core only. Both face continuations and
/// both painted skins must independently meet the cap.
fn return_core(
    o: &Opening,
    ink: &Layer<'_>,
    axis: Axis,
    width: f64,
    proof: &[String],
) -> Option<Flank> {
    if o.swing_observations.len() != 2 {
        return None;
    }
    let eps = width * 1e-5;
    let mut ids = BTreeSet::new();
    let half = width * 0.5;
    let mut core = None;
    let mut skins = [None, None];
    for &(id, q) in &ink.paint {
        let local = q.map(|p| axis.local(p));
        let lo = local.iter().map(|p| p.x).reduce(f64::min)?;
        let hi = local.iter().map(|p| p.x).reduce(f64::max)?;
        let a = local.iter().map(|p| p.y).reduce(f64::min)?;
        let b = local.iter().map(|p| p.y).reduce(f64::max)?;
        if lo.abs() > eps
            || hi < width * 0.1
            || a < -half - eps
            || b > half + eps
            || local.iter().any(|p| {
                (p.x.abs().min((p.x - hi).abs()) > eps)
                    || (p.y - a).abs().min((p.y - b).abs()) > eps
            })
        {
            continue;
        }
        if b - a >= width * 0.7 && (a + b).abs() <= eps {
            if core.replace((hi, b - a, id)).is_some() {
                return None;
            }
        } else if (b - half).abs() <= eps || (a + half).abs() <= eps {
            let i = usize::from(b > 0.);
            if skins[i]
                .replace((id, if i == 0 { -b } else { a }))
                .is_some()
            {
                return None;
            }
        }
    }
    let (length, t, id) = core?;
    if length > width {
        return None;
    }
    ids.insert(id.to_owned());
    for (i, s) in skins.into_iter().enumerate() {
        let (id, inner) = s?;
        if (inner - t * 0.5).abs() > eps {
            return None;
        }
        ids.insert(id.to_owned());
        let y = if i == 0 { -half } else { half };
        let face = ink.lines.iter().find(|s| {
            let [p, q] = axis.ordered(s.a, s.b).map(|p| axis.local(p));
            !s.outline_only
                && p.x.abs() <= eps
                && q.x >= length - eps
                && (p.y - y).abs().max((q.y - y).abs()) <= eps
        })?;
        ids.insert(face.id.to_owned());
    }
    ids.extend(proof.iter().cloned());
    Some(Flank {
        start: axis.origin,
        end: axis.origin + axis.unit * length,
        width: t,
        ids,
        opening: o.id.clone(),
        core_shift: 0.,
    })
}

fn derive(page: &PageScan) -> Option<Vec<Flank>> {
    if !page.openings.iter().any(signed) {
        return Some(vec![]);
    }
    let index = Index::new(page);
    let occupied = existing_bodies(page, &index);
    let mut work = MAX_WORK;
    let mut found = vec![];
    let mut protected = vec![];
    for o in page.openings.iter().filter(|o| signed(o)) {
        let Some(layer) = index
            .sources
            .get(o.swing_observations[0].arc_source_id.as_str())
            .and_then(|p| p.layer.as_deref())
        else {
            continue;
        };
        let Some(ink) = index.layers.get(layer) else {
            continue;
        };
        work = work.checked_sub(
            ink.lines.len() * 8
                + ink.paint.len() * 4
                + ink.clipped.len() * 10
                + occupied.len() * 3
                + page.openings.len() * 3
                + o.source_ids.len() * 128,
        )?;
        let Some(([a, b], w, proof)) = frame(o, &index, ink, layer) else {
            continue;
        };
        let void = corners(a, b, w);
        protected.push(void);
        let unit = (b - a).unit();
        let sides = [(a, unit * -1.), (b, unit)].map(|(origin, unit)| {
            let axis = Axis { origin, unit };
            measured_flank(o, ink, axis, w, proof.iter().cloned())
                .or_else(|| return_core(o, ink, axis, w, &proof))
        });
        let [Some(mut l), Some(mut r)] = sides else {
            continue;
        };
        // An occluded finish on one side can expose a bare core, whose
        // center differs slightly from the casing midpoint. Align only
        // when both certified cores agree and shrink the wider strip.
        if ((r.start - l.start).cross(unit)).abs() > 1e-7
            && (l.core_shift + r.core_shift).abs() <= 1e-8
            && l.core_shift.abs() <= w * 5e-5
        {
            let shift = Point::new(-unit.y, unit.x) * r.core_shift;
            for (side, origin) in [(&mut l, a), (&mut r, b)] {
                if side.start == origin && side.width == w {
                    side.start = side.start + shift;
                    side.end = side.end + shift;
                    side.width -= 2. * shift.norm();
                }
            }
        }
        if ((r.start - l.start).cross(unit)).abs() > 1e-7 {
            continue;
        }
        let bodies = [l.body(), r.body(), void];
        if occupied
            .iter()
            .any(|&p| bodies.iter().any(|&q| overlaps(q, p, 1e-7)))
        {
            continue;
        }
        if page.opening_evidence().any(|p| {
            if p.id == o.id {
                return false;
            }
            let width = p
                .host_wall_ids
                .iter()
                .filter_map(|id| index.walls.get(id.as_str()))
                .map(|w| w.thickness)
                .fold(1e-5, f64::max);
            bodies
                .iter()
                .any(|&q| overlaps(q, corners(p.start, p.end, width), 1e-7))
        }) {
            continue;
        }
        found.push([l, r]);
    }
    work.checked_sub(
        found
            .len()
            .checked_mul(found.len() + protected.len())?
            .checked_mul(4)?,
    )?;
    let mut reject = HashSet::new();
    for (i, pair) in found.iter().enumerate() {
        for f in pair {
            if protected.iter().any(|&p| overlaps(f.body(), p, 1e-7)) {
                reject.insert(i);
            }
            for (j, other) in found[..i].iter().enumerate() {
                if other.iter().any(|b| overlaps(f.body(), b.body(), 1e-7)) {
                    reject.insert(i);
                    reject.insert(j);
                }
            }
        }
    }
    Some(
        found
            .into_iter()
            .enumerate()
            .filter_map(|(i, p)| (!reject.contains(&i)).then_some(p))
            .flatten()
            .collect(),
    )
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let bodies = derive(page).unwrap_or_default();
    if bodies.is_empty() {
        return Ok(());
    }
    publish(page, bodies, STOCK)
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    rewind_frames(
        page,
        enabled,
        STOCK,
        |p| derive(p).is_some_and(|v| !v.is_empty()),
        append,
        "short-swing flanks differ from source evidence",
    )
}

pub(crate) fn pairs(page: &PageScan) -> Vec<(&str, [&Wall; 2])> {
    let mut pairs = vec![];
    let Some(ds) = page.placement_decisions.as_ref() else {
        return pairs;
    };
    if ds.len() != page.walls.len() {
        return pairs;
    }
    let Some(first) = page.walls.iter().position(|w| w.id.starts_with(STOCK)) else {
        return pairs;
    };
    for (walls, decisions) in page.walls[first..]
        .chunks_exact(2)
        .zip(ds[first..].chunks_exact(2))
    {
        let [id] = decisions[0].opening_ids.as_slice() else {
            continue;
        };
        if decisions[1].opening_ids == decisions[0].opening_ids
            && decisions
                .iter()
                .all(|d| d.reason == REASON && d.status == WallStatus::Ready)
        {
            pairs.push((id.as_str(), [&walls[0], &walls[1]]));
        }
    }
    pairs
}

pub(crate) fn attach(page: &PageScan, barriers: &[Value], openings: &mut [Value]) {
    let by_opening: HashMap<_, _> = pairs(page).into_iter().collect();
    if by_opening.is_empty() {
        return;
    }
    let visible: HashSet<_> = barriers
        .iter()
        .filter(|b| b["spans"].as_array().is_some_and(|v| !v.is_empty()))
        .filter_map(|b| b["wallId"].as_str())
        .collect();
    for (o, row) in page.openings.iter().zip(openings) {
        let Some([a, b]) = by_opening.get(o.id.as_str()) else {
            continue;
        };
        if signed(o) && visible.contains(a.id.as_str()) && visible.contains(b.id.as_str()) {
            row["placementHostWallIds"] = json!([a.id, b.id]);
            row["placementThreshold"] = json!({"start":a.start,"end":b.start});
        }
    }
}
