//! A glazed sliding leaf can resemble a fixed window on an interior wall.
//! Recover the signed passage only from a full stop, split mouth and two
//! nested, closed-ended tracks continuing beyond the same measured leaf.
use super::*;
use crate::openings::{
    physical_jambs::structural,
    pocket_sliding::{overlaps, strip},
};
use std::collections::HashSet;

#[cfg(test)]
mod tests;

const SIGNED: OpeningEvidence = OpeningEvidence::SignedGlazedPocketDoor;
const ERROR: &str = "signed glazed pocket failed original frame replay";

fn eligible(o: &Opening) -> bool {
    o.kind == OpeningKind::Window
        && o.evidence == OpeningEvidence::FiniteWindowAssembly
        && o.operation == "Fixed"
        && o.host_wall_ids.len() == 1
        && o.host_wall_ids[0] == o.host_wall_id
        && o.requires_review
        && o.physical_jambs.is_none()
        && o.hinge.is_none()
        && o.swing_observations.is_empty()
        && (5..=64).contains(&o.source_ids.len())
}

#[derive(Clone, Copy)]
struct Bar<'a> {
    id: &'a str,
    pen: f64,
    at: f64,
    lo: f64,
    hi: f64,
}
impl Bar<'_> {
    fn mid(self) -> f64 {
        self.lo.midpoint(self.hi)
    }
    fn width(self) -> f64 {
        self.hi - self.lo
    }
}

fn dimensions(value: &str) -> bool {
    let text = value.rsplit(':').next().unwrap_or(value);
    let Some((w, h)) = text.split_once(['x', 'X', '×']) else {
        return false;
    };
    let (Ok(w), Ok(h)) = (w.trim().parse::<u32>(), h.trim().parse::<u32>()) else {
        return false;
    };
    [1, 10, 100]
        .iter()
        .any(|u| (10 * u..=30 * u).contains(&w) && (18 * u..=30 * u).contains(&h))
}

fn proof<'a>(
    o: &Opening,
    origin: Point,
    axis: Point,
    layer: &[&'a Primitive],
    work: &mut usize,
) -> Option<(Point, Point, f64, Vec<&'a str>)> {
    let len = o.start.distance(o.end);
    let eps = 1e-5 * len;
    let normal = Point::new(-axis.y, axis.x);
    let local = |p: Point| Point::new((p - origin).dot(axis), (p - origin).dot(normal));
    let mut along = vec![];
    let mut across = vec![];
    let mut labels = vec![];
    let mut dims = vec![];
    let mut leaf = vec![];
    let source: HashSet<_> = o.source_ids.iter().map(String::as_str).collect();
    for &p in layer {
        match &p.shape {
            Shape::Text { at, value, .. } => {
                let q = local(*at);
                if (0.1 * len..=0.9 * len).contains(&q.x) && q.y.abs() < 0.7 * len {
                    let tag = value.trim().to_ascii_uppercase();
                    if matches!(tag.split('-').next(), Some("ID" | "D" | "SD" | "DOOR")) {
                        labels.push(p.id.as_str());
                    } else if dimensions(value) {
                        dims.push(p.id.as_str());
                    } else if window_sign(p).is_some() {
                        return None;
                    }
                }
            }
            Shape::Line { start, end } if p.stroke_width.is_some_and(|w| w > 0.) => {
                let [a, b] = [local(*start), local(*end)];
                if a.x.min(b.x) < -0.4 * len
                    || a.x.max(b.x) > 2.5 * len
                    || a.y.abs().max(b.y.abs()) > 0.5 * len
                {
                    continue;
                }
                let id = p.id.as_str();
                if (a.y - b.y).abs() <= eps {
                    along.push(Bar {
                        id,
                        pen: p.stroke_width?,
                        at: a.y,
                        lo: a.x.min(b.x),
                        hi: a.x.max(b.x),
                    });
                    if (a.x - b.x).abs() > 0.5 * len && source.contains(id) {
                        leaf.push(*along.last()?);
                    }
                } else if (a.x - b.x).abs() <= eps {
                    across.push(Bar {
                        id,
                        pen: p.stroke_width?,
                        at: a.x,
                        lo: a.y.min(b.y),
                        hi: a.y.max(b.y),
                    });
                }
                if along.len() + across.len() > 320 {
                    return None;
                }
            }
            _ => {}
        }
    }
    let ([label], [size]) = (labels.as_slice(), dims.as_slice()) else {
        return None;
    };
    leaf.sort_by(|a, b| a.at.total_cmp(&b.at));
    let [low, middle, high] = leaf.as_slice() else {
        return None;
    };
    let center = low.at.midpoint(high.at);
    let depth = high.at - low.at;
    if !(0.015 * len..=0.11 * len).contains(&depth)
        || (middle.at - center).abs() > 0.1 * depth
        || leaf
            .iter()
            .any(|r| (r.lo - low.lo).abs() > eps || (r.hi - low.hi).abs() > eps)
    {
        return None;
    }
    let eq = |a: f64, b: f64| (a - b).abs() <= eps;
    let track = |bar: Bar<'a>| {
        let side = |y: f64| {
            along
                .iter()
                .find(|r| eq(r.at, y) && eq(r.hi, bar.at) && (0.8 * len..len).contains(&r.lo))
        };
        let (l, r) = (side(bar.lo)?, side(bar.hi)?);
        eq(l.lo, r.lo).then_some((l.lo, [l.id, r.id, bar.id]))
    };
    let mut tracks = vec![];
    for &bar in &across {
        if (1.55 * len..=2.3 * len).contains(&bar.at)
            && eq(bar.mid(), center)
            && (1.05 * depth..=3.6 * depth).contains(&bar.width())
        {
            charge(work, 2 * along.len())?;
            if let Some((base, ids)) = track(bar) {
                tracks.push((base, bar, ids));
            }
        }
    }
    tracks.sort_by(|a, b| a.1.at.total_cmp(&b.1.at));
    let [(x, a, inner), (y, b, outer)] = tracks.as_slice() else {
        return None;
    };
    if !eq(*x, *y) || a.at >= b.at || a.width() >= b.width() {
        return None;
    }
    let mut result = None;
    for stop in across.iter().filter(|s| {
        (-0.35 * len..-0.025 * len).contains(&s.at)
            && eq(s.mid(), center)
            && (0.12 * len..=0.36 * len).contains(&s.width())
            && s.width() > b.width()
    }) {
        charge(work, across.len().saturating_pow(2))?;
        for left in across.iter().filter(|s| {
            s.at > *x
                && s.at < len
                && eq(s.lo, stop.lo)
                && eq(s.hi, b.lo)
                && eq(s.pen, stop.pen)
                && s.pen > b.pen + eps
        }) {
            let Some(right) = across.iter().find(|s| {
                eq(s.at, left.at) && eq(s.lo, b.hi) && eq(s.hi, stop.hi) && eq(s.pen, stop.pen)
            }) else {
                continue;
            };
            if left.at - x > depth || len - left.at > 2. * depth {
                continue;
            }
            let start = origin + axis * stop.at + normal * center;
            let end = origin + axis * left.at + normal * center;
            let ids = inner
                .iter()
                .chain(outer)
                .copied()
                .chain([*label, *size, stop.id, left.id, right.id])
                .collect::<Vec<_>>();
            if let Some((p, q, w, _)) = result {
                if start.distance(p) > eps || end.distance(q) > eps || !eq(stop.width(), w) {
                    return None;
                }
            } else {
                result = Some((start, end, stop.width(), ids));
            }
        }
    }
    result
}

fn recover(page: &PageScan) -> Option<Vec<(usize, usize, Opening)>> {
    let mut work = MAX_WORK;
    let mut changes = vec![];
    let mut cuts = vec![];
    if !page.openings.iter().any(eligible) {
        return Some(changes);
    }
    charge(
        &mut work,
        page.primitives.len() + page.openings.len().saturating_mul(64),
    )?;
    let requested: HashSet<_> = page
        .openings
        .iter()
        .filter(|o| eligible(o))
        .flat_map(|o| o.source_ids.iter().map(String::as_str))
        .collect();
    let native = |p: &Primitive| p.id.starts_with("pdf:") && !p.id.contains(":clip:");
    let mut by_id = HashMap::new();
    for p in &page.primitives {
        if native(p) && requested.contains(p.id.as_str()) {
            by_id.insert(p.id.as_str(), p);
        }
    }
    let mut layers = HashMap::<&str, Vec<&Primitive>>::new();
    let mut blocked = None;
    for (i, o) in page
        .openings
        .iter()
        .enumerate()
        .filter(|(_, o)| eligible(o))
    {
        let Some(&source) = by_id.get(o.source_ids[0].as_str()) else {
            continue;
        };
        if !structural(source)
            || crate::layers::is_named_exterior_wall(source.layer_name())
            || !o.source_ids.iter().all(|id| {
                by_id.get(id.as_str()).is_some_and(|p| {
                    p.layer == source.layer && matches!(p.shape, Shape::Line { .. })
                })
            })
        {
            continue;
        }
        charge(
            &mut work,
            page.walls.len()
                + page.semantics.routing.len()
                + page.window_panes.len()
                + page
                    .exterior_connections
                    .as_ref()
                    .map_or(0, |g| g.edges.len()),
        )?;
        if page
            .placement_decisions
            .iter()
            .flatten()
            .any(|d| d.wall_id == o.host_wall_id && d.status == WallStatus::Ready)
            || page
                .exterior_connections
                .iter()
                .flat_map(|g| &g.edges)
                .any(|e| e.opening_ids.contains(&o.id))
            || page.window_panes.iter().any(|w| w.frame_opening_id == o.id)
        {
            continue;
        }
        let Some(route) = page.semantics.routing.iter().position(|r| exact(r, o)) else {
            continue;
        };
        if !layers.contains_key(source.layer_name()) {
            charge(&mut work, page.primitives.len())?;
            layers.insert(
                source.layer_name(),
                page.primitives
                    .iter()
                    .filter(|p| p.layer == source.layer && native(p))
                    .collect(),
            );
        }
        let layer = &layers[source.layer_name()];
        charge(&mut work, layer.len().saturating_mul(2))?;
        let axis = (o.end - o.start).unit();
        let mut candidates = [(o.start, axis), (o.end, axis * -1.)]
            .into_iter()
            .filter_map(|(start, dir)| proof(o, start, dir, layer, &mut work));
        let Some((start, end, width, ids)) = candidates.next() else {
            continue;
        };
        if candidates.next().is_some() {
            continue;
        }
        if blocked.is_none() {
            charge(
                &mut work,
                page.primitives.len()
                    + page.objects.len()
                    + page.material_tiles.len()
                    + page.walls.len(),
            )?;
        }
        let excluded = blocked.get_or_insert_with(|| block_geometry(page));
        let cut = strip(start, end, width);
        charge(
            &mut work,
            excluded.len() + page.openings.len() + page.window_panes.len() + cuts.len(),
        )?;
        if excluded.iter().any(|&q| overlaps(cut, q))
            || page.opening_evidence().any(|other| {
                other.id != o.id && overlaps(cut, strip(other.start, other.end, 0.001))
            })
        {
            continue;
        }
        // Two measurements can both clear the archived observations yet
        // compete for the same jamb. Never choose between them by input order.
        if cuts.iter().any(|&q| overlaps(cut, q)) {
            return None;
        }
        cuts.push(cut);
        let mut replacement = o.clone();
        replacement.kind = OpeningKind::Door;
        replacement.evidence = SIGNED;
        replacement.operation = "Sliding".into();
        replacement.start = start;
        replacement.end = end;
        replacement.source_ids = o
            .source_ids
            .iter()
            .map(String::as_str)
            .chain(ids)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(str::to_owned)
            .collect();
        changes.push((i, route, replacement));
    }
    Some(changes)
}

fn routing(o: &Opening) -> RoutingItem {
    RoutingItem {
        kind: if o.evidence == SIGNED {
            RoutingKind::DoorPassageCandidate
        } else {
            RoutingKind::WindowCandidate
        },
        entity_id: o.id.clone(),
        source_ids: o.source_ids.clone(),
        span: Some(Span {
            start: o.start,
            end: o.end,
        }),
        curve: None,
        room_ids: vec![],
        usable_for_routing: false,
        requires_review: true,
    }
}
fn exact(r: &RoutingItem, o: &Opening) -> bool {
    r.kind
        == if o.evidence == SIGNED {
            RoutingKind::DoorPassageCandidate
        } else {
            RoutingKind::WindowCandidate
        }
        && r.entity_id == o.id
        && r.source_ids == o.source_ids
        && r.span
            .as_ref()
            .is_some_and(|s| s.start == o.start && s.end == o.end)
        && r.curve.is_none()
        && r.room_ids.is_empty()
        && !r.usable_for_routing
        && r.requires_review
}
/// Check the structural stop before the physical graph is built. Only the
/// late pass may replace an opening, after checking the completed graph.
pub(crate) fn measured_doors(page: &PageScan) -> Vec<Opening> {
    recover(page)
        .unwrap_or_default()
        .into_iter()
        .map(|(_, _, o)| o)
        .collect()
}

pub(crate) fn apply(page: &mut PageScan) -> Result<(), String> {
    for (i, r, door) in recover(page).unwrap_or_default() {
        page.semantics.routing[r] = routing(&door);
        page.pocket_glazing_observations
            .push(std::mem::replace(&mut page.openings[i], door));
    }
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let n = page
        .openings
        .iter()
        .filter(|o| o.evidence == SIGNED)
        .count();
    if n != page.pocket_glazing_observations.len()
        || !enabled && n > 0
        || page
            .window_panes
            .iter()
            .any(|w| w.observation.evidence == SIGNED)
    {
        return Err(ERROR.into());
    }
    if !enabled {
        return Ok(());
    }
    if n == 0 {
        return if recover(page).unwrap_or_default().is_empty() {
            Ok(())
        } else {
            Err(ERROR.into())
        };
    }
    let checks = page
        .openings
        .len()
        .saturating_add(page.semantics.routing.len());
    if checks.saturating_mul(n) > MAX_WORK {
        return Err(ERROR.into());
    }
    let mut prior = page.as_ref().clone();
    let mut seen = HashSet::new();
    for original in std::mem::take(&mut prior.pocket_glazing_observations) {
        if !eligible(&original) || !seen.insert(original.id.clone()) {
            return Err(ERROR.into());
        }
        let door = prior
            .openings
            .iter_mut()
            .find(|o| o.id == original.id && o.evidence == SIGNED)
            .ok_or(ERROR)?;
        let r = prior
            .semantics
            .routing
            .iter_mut()
            .find(|r| exact(r, door))
            .ok_or(ERROR)?;
        *r = routing(&original);
        *door = original;
    }
    let changes = recover(&prior).unwrap_or_default();
    if changes.len() != n
        || changes
            .iter()
            .zip(&page.pocket_glazing_observations)
            .any(|((i, _, new), old)| prior.openings[*i] != *old || page.openings[*i] != *new)
    {
        return Err(ERROR.into());
    }
    *page = Cow::Owned(prior);
    Ok(())
}
