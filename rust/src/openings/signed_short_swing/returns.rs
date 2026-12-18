//! A quarter swing can fall between two short cores absent when the
//! original host search ran. Reuse the signed panel and casing proof
//! after the returns have been placed. Never cut or extend either body.
use super::*;
use crate::placement::{WallStatus, interior_returns::is_stock};
use std::collections::HashSet;

const PREFIX: &str = "return-swing:";
const INVALID: &str = "return swing differs from signed frame and ready jambs";

pub(crate) fn is_return(id: &str) -> bool {
    id.starts_with(PREFIX)
}

fn paired(door: &Opening, ready: &[&Wall]) -> Option<[String; 2]> {
    let axis = (door.end - door.start).unit();
    let host = |at: Point, outward: Point| {
        let mut flanks = ready.iter().copied().filter(|w| {
            let [near, far] = if (w.end - w.start).dot(outward) > 0. {
                [w.start, w.end]
            } else {
                [w.end, w.start]
            };
            // Outer faces are separately drafted from the core. Only
            // allow floating point noise along the cut, and at most a
            // pen rounding difference between their measured axes.
            let q = near - at;
            w.curve.is_none()
                && w.body == BodyEvidence::FilledBody
                && (far - near).unit().cross(axis).abs() < 1e-8
                && q.dot(axis).abs() < w.thickness * 1e-8
                && q.cross(axis).abs() < w.thickness * 0.001
                && w.source_ids.len() == 1
                && door.source_ids.contains(&w.source_ids[0])
        });
        let one = flanks.next()?;
        flanks.next().is_none().then_some(one)
    };
    let a = host(door.start, axis * -1.)?;
    let b = host(door.end, axis)?;
    ((is_stock(a) || is_stock(b))
        && a.id != b.id
        && (a.thickness - b.thickness).abs() < a.thickness * 0.001)
        .then(|| [a.id.clone(), b.id.clone()])
}

fn recover(page: &PageScan) -> Vec<Opening> {
    if !page.walls.iter().any(is_stock) {
        return vec![];
    }
    let Some(images) = image_footprints(page) else {
        return vec![];
    };
    let used: HashSet<_> = page
        .opening_evidence()
        .flat_map(|o| &o.swing_observations)
        .map(|s| s.arc_source_id.as_str())
        .collect();
    let arcs: Vec<_> = page
        .primitives
        .iter()
        .filter(|p| {
            matches!(p.shape,Shape::Arc{center,radius,sweep,..} if
            (sweep.abs()-std::f64::consts::FRAC_PI_2).abs()<0.01
            && radius>1e-6 && !used.contains(p.id.as_str()) && structural(p)
            && image_clear(center,radius,&images))
        })
        .collect();
    if arcs.is_empty() || arcs.len().saturating_mul(page.primitives.len()) > MAX_GEOMETRY_WORK {
        return vec![];
    }
    let lines: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            let Shape::Line { start: a, end: b } = p.shape else {
                return None;
            };
            structural(p).then(|| Line {
                id: &p.id,
                layer: p.layer_name(),
                a,
                b,
            })
        })
        .collect();
    let leaves: Vec<_> = arcs
        .into_iter()
        .filter_map(|arc| leaf(arc, &lines))
        .collect();
    if leaves.is_empty() {
        return vec![];
    }
    let signs = Signs::new(page.primitives.iter());
    let changes = Changes {
        singles: vec![],
        appended: vec![],
    };
    let solids = std::cell::OnceCell::new();
    let clear = |a: &Aperture<'_>, _: Option<&str>| {
        !solids
            .get_or_init(|| physical_exclusions(page))
            .iter()
            .any(|&q| overlaps(a.clear, q))
            && !page
                .opening_evidence()
                .any(|o| overlaps(a.clear, strip(o.start, o.end, 0.001)))
            && !page
                .short_pocket_cuts
                .iter()
                .any(|p| overlaps(a.clear, p.chase) || overlaps(a.clear, p.rough))
    };
    let proposals = standalone::recover(page, &lines, &leaves, &signs, &changes, clear);
    if proposals.is_empty() || proposals.len().saturating_mul(page.walls.len()) > MAX_GEOMETRY_WORK
    {
        return vec![];
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(w, d)| {
            d.wall_id == w.id && d.status == WallStatus::Ready && d.placement_extent.is_none()
        })
        .map(|(w, _)| w)
        .collect();
    let sources = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut result = vec![];
    for mut o in proposals {
        let Some(hosts) = paired(&o, &ready) else {
            continue;
        };
        o.id = format!("{PREFIX}{}:{}", page.page_number, result.len() + 1);
        o.evidence = OpeningEvidence::WallGapSwing;
        o.host_wall_id = hosts[0].clone();
        o.host_wall_ids = hosts.to_vec();
        if crate::openings::validate_swing_sources(&o, &sources) {
            result.push(o);
        }
    }
    result
}

pub(crate) fn append(page: &mut PageScan) {
    let found = recover(page);
    page.semantics.routing.extend(found.iter().map(route));
    page.openings.extend(found);
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let suffix = |id: &str| id.starts_with(PREFIX);
    let n = page.openings.iter().filter(|o| suffix(&o.id)).count();
    if (!enabled && n > 0)
        || page.window_panes.iter().any(|p| suffix(&p.observation.id))
        || page
            .semantics
            .routing
            .iter()
            .filter(|r| suffix(&r.entity_id))
            .count()
            != n
    {
        return Err(INVALID.into());
    }
    if n == 0 {
        return if enabled && !recover(page).is_empty() {
            Err(INVALID.into())
        } else {
            Ok(())
        };
    }
    let prior = page.to_mut();
    let openings = prior.openings.split_off(prior.openings.len() - n);
    let routes = prior
        .semantics
        .routing
        .split_off(prior.semantics.routing.len() - n);
    if !openings.iter().all(|o| suffix(&o.id))
        || openings != recover(prior)
        || !routes
            .iter()
            .zip(&openings)
            .all(|(r, o)| matching_route(r, o))
    {
        return Err(INVALID.into());
    }
    Ok(())
}
