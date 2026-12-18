//! Recover the solid return at a measured opening. Validate the complete
//! stock from one authored end to the other, stopping before any mitre.
//! The aperture is a constraint, never a substitute for visible material.
use super::*;
use crate::export::placement::composite_portals::full_window;
use std::collections::HashMap;
#[cfg(test)]
mod tests;

const CLOSURE: &str = "composite-stock:closure:";

struct Profile<'a> {
    face: Rail<'a>,
    width: f64,
    courses: Vec<f64>,
}

impl<'a> Profile<'a> {
    fn learn(w: &Wall, source: &HashMap<&str, &'a Primitive>) -> Option<Self> {
        // A previously placed, undivided example supplies both pen and
        // layer widths. Use the common boundaries of adjacent faces so
        // slight slopes don't accumulate one rounding error per course.
        if !(5..=6).contains(&w.source_ids.len()) {
            return None;
        }
        let eps = w.thickness * 0.002;
        let parts = w
            .source_ids
            .iter()
            .map(|id| source.get(id.as_str()).copied())
            .collect::<Option<Vec<_>>>()?;
        let face = parts
            .iter()
            .filter_map(|p| Rail::new(p))
            .find(|r| r.pen > 0.)?;
        let mut bands: Vec<_> = parts.iter().filter_map(|p| band(p, face, eps)).collect();
        if bands.len() + 2 != parts.len()
            || !matches!(
                (bands.len(), w.thickness / face.pen),
                (3, 3.0..=5.0) | (4, 8.0..=18.0)
            )
        {
            return None;
        }
        bands.sort_unstable_by(|a, b| a.lo.total_cmp(&b.lo));
        let mut boundaries = vec![bands[0].lo];
        for pair in bands.windows(2) {
            if (pair[0].hi - pair[1].lo).abs() > eps {
                return None;
            }
            boundaries.push((pair[0].hi + pair[1].lo) * 0.5);
        }
        boundaries.push(bands.last()?.hi);
        let width = boundaries.last()? - boundaries[0];
        if (width - w.thickness).abs() > eps {
            return None;
        }
        Some(Self {
            face,
            width: w.thickness,
            courses: boundaries
                .windows(2)
                .map(|p| (p[1] - p[0]) * w.thickness / width)
                .collect(),
        })
    }
    fn fits(&self, r: Rail<'_>) -> bool {
        r.layer == self.face.layer && (r.pen == 0. || self.face.same_pen(r))
    }
    fn tiles(&self, run: &Run<'a>, fills: &[&'a Primitive], eps: f64) -> Option<Vec<&'a str>> {
        let mut strips = vec![];
        for &p in fills {
            let Some(b) = band(p, run.face, eps) else {
                continue;
            };
            if b.lo >= run.lo - eps
                && b.hi <= run.hi + eps
                && b.start < run.end - eps
                && b.end > run.start + eps
            {
                if strips.len() >= 32 {
                    return None;
                }
                strips.push(b);
            }
        }
        // One template can be mirrored. No mixing courses from the two
        // orientations and no empty or doubly painted intervals.
        for reversed in [false, true] {
            let mut y = run.lo;
            let mut ids = vec![];
            for i in 0..self.courses.len() {
                let j = if reversed {
                    self.courses.len() - 1 - i
                } else {
                    i
                };
                let next = y + self.courses[j];
                let mut row: Vec<_> = strips
                    .iter()
                    .filter(|b| (b.lo - y).abs() <= eps && (b.hi - next).abs() <= eps)
                    .collect();
                row.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
                let mut x = run.start;
                for b in row {
                    if (b.start.max(run.start) - x).abs() > eps {
                        return None;
                    }
                    ids.push(b.id);
                    x = b.end;
                }
                if x < run.end - eps {
                    break;
                }
                y = next;
            }
            if (y - run.hi).abs() <= eps && ids.len() == strips.len() {
                return Some(ids);
            }
        }
        None
    }
}

// Work in the drawing axes. A split lining requires both arms of the
// transverse wall to end exactly in the break on the same side.
fn branch<'a>(
    a: Rail<'a>,
    b: Rail<'a>,
    c: Rail<'a>,
    rails: &[Rail<'a>],
    placed_arms: &HashSet<&str>,
    eps: f64,
) -> Option<[&'a str; 2]> {
    let (lo, hi) = if b.end < c.start {
        (b.end, c.start)
    } else {
        (c.end, b.start)
    };
    if hi - lo <= eps || hi - lo > (a.at - b.at).abs() * 1.05 {
        return None;
    }
    let mut layers = HashMap::<&str, [Option<&str>; 2]>::new();
    for r in rails {
        let Some(layer) = r.layer else { continue };
        if r.vertical == a.vertical
            || r.end - r.start < 0.4 * (hi - lo)
            || ((if b.at > a.at { r.start } else { r.end }) - b.at).abs() > eps
        {
            continue;
        }
        if (r.at - lo).abs() <= eps {
            layers.entry(layer).or_default()[0] = Some(r.id);
        }
        if (r.at - hi).abs() <= eps {
            layers.entry(layer).or_default()[1] = Some(r.id);
        }
    }
    // Cabinetry can trace both faces of a partition exactly. The two
    // crossing faces in an existing placement have priority. A short
    // unplaced jamb still needs unambiguous rails from a structural layer.
    let pairs: Vec<_> = layers
        .into_values()
        .filter_map(|[a, b]| Some([a?, b?]))
        .collect();
    let mut supported = pairs
        .iter()
        .filter(|[a, b]| placed_arms.contains(a) && placed_arms.contains(b));
    if let Some(pair) = supported.next() {
        return supported.next().is_none().then_some(*pair);
    }
    match pairs.as_slice() {
        [pair] => Some(*pair),
        _ => None,
    }
}

fn mitre<'a>(
    a: Rail<'a>,
    b: Rail<'a>,
    forward: bool,
    family: &[Rail<'a>],
    eps: f64,
) -> Option<[&'a str; 2]> {
    let far = |r: Rail<'_>| if forward { r.end } else { r.start };
    let t = (a.at - b.at).abs();
    if ((far(a) - far(b)).abs() - t).abs() > eps {
        return None;
    }
    let positive = ((far(a) > far(b)) == forward) == (a.at < b.at);
    let turn = |f: Rail<'_>| {
        family.iter().find(|r| {
            r.vertical != f.vertical
                && (r.at - far(f)).abs() <= eps
                && r.end - r.start >= t
                && ((if positive { r.start } else { r.end }) - f.at).abs() <= eps
        })
    };
    Some([turn(a)?.id, turn(b)?.id])
}

#[derive(Clone, Copy)]
struct Tip {
    point: Point,
    vertical: bool,
    forward: bool,
    door: bool,
}

struct Survey<'a, 'b> {
    profile: &'b Profile<'a>,
    family: Vec<Rail<'a>>,
    rails: &'b [Rail<'a>],
    arms: &'b [Rail<'a>],
    fills: &'b [&'a Primitive],
    tips: &'b [Tip],
    placed_arms: &'b HashSet<&'b str>,
}

impl<'a> Survey<'a, '_> {
    fn measure(&self, a: Rail<'a>, b: Rail<'a>, tip: Tip, page: u32) -> Option<Addition> {
        let profile = self.profile;
        let t = profile.width;
        let eps = t * 0.002;
        let shell = profile.courses.len() == 4;
        let forward = tip.forward;
        let far = |r: Rail<'_>| if forward { r.end } else { r.start };
        let near = |r: Rail<'_>| if forward { r.start } else { r.end };
        let mut ids = vec![a.id, b.id];
        let mut proof = vec![];
        let mut other = b;
        let span = |r: Rail<'_>| r.end - r.start;
        let mut lo = a.at.min(b.at);
        let mut hi = a.at.max(b.at);
        if span(a) - span(b) > t + eps {
            let mut tail = self.family.iter().copied().filter(|c| {
                c.vertical == b.vertical
                    && (c.at - b.at).abs() <= eps
                    && (far(*c) - far(a)).abs() <= t + eps
                    && (near(*c) - far(b)) * if forward { 1. } else { -1. } > eps
            });
            other = tail.next()?;
            if tail.next().is_some() {
                return None;
            }
            proof.extend(branch(a, b, other, self.arms, self.placed_arms, eps)?);
            ids.push(other.id);
            if a.at < b.at {
                hi = hi.min(other.at)
            } else {
                lo = lo.max(other.at)
            }
        } else if a.at > b.at {
            return None;
        }
        let run = Run {
            face: Rail {
                pen: profile.face.pen,
                ..a
            },
            start: if forward {
                a.start.max(b.start)
            } else {
                a.start.max(other.start)
            },
            end: if forward {
                a.end.min(other.end)
            } else {
                a.end.min(b.end)
            },
            lo,
            hi,
        };
        let length = run.end - run.start;
        let at = |x| orient(Point::new(x, (lo + hi) * 0.5), a.vertical);
        let (x, y) = if forward {
            (run.start, run.end)
        } else {
            (run.end, run.start)
        };
        if at(x).distance(tip.point) > eps {
            return None;
        }
        proof.extend(run.cap(self.rails, x, eps)?);
        if !shell && (0.4..=0.75).contains(&(length / t)) {
            if !tip.door || (far(a) - far(b)).abs() > eps {
                return None;
            }
            proof.extend(junction(self.arms, self.fills, &run, !forward, eps)?);
        } else {
            if length < 2.5 * t || (!shell && (!tip.door || length < 6. * t)) {
                return None;
            }
            if (far(a) - far(other)).abs() <= eps {
                if !shell
                    || !self.tips.iter().any(|q| {
                        q.vertical == tip.vertical
                            && q.forward != forward
                            && at(y).distance(q.point) <= eps
                    })
                {
                    return None;
                }
                proof.extend(run.cap(self.rails, y, eps)?);
            } else {
                proof.extend(mitre(a, other, forward, &self.family, eps)?);
            }
        }
        ids.extend(profile.tiles(&run, self.fills, eps)?);
        ids.sort_unstable();
        proof.sort_unstable();
        proof.dedup();
        let w = Wall {
            id: String::new(),
            page,
            start: at(run.start),
            end: at(run.end),
            thickness: hi - lo,
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: true,
            source_ids: ids.into_iter().map(str::to_owned).collect(),
        };
        Some((w, proof.into_iter().map(str::to_owned).collect()))
    }
}

fn select(page: &PageScan) -> Option<Vec<Addition>> {
    let visibility = page.finish_visibility.as_ref()?;
    if visibility.status != crate::finish_visibility::VisibilityStatus::Available
        || visibility.composite_paint_ids.is_empty()
        || page.pdf_input.is_none()
        || !page.walls.iter().any(is_stock)
    {
        return None;
    }
    let mut work = MAX_WORK;
    let mut tips = vec![];
    for o in &page.openings {
        let [a, b] = match o.evidence {
            OpeningEvidence::CompositeJambSwing
                if o.kind == OpeningKind::Door && !o.swing_observations.is_empty() =>
            {
                [o.start, o.end]
            }
            OpeningEvidence::CompositeWindowFrame if o.kind == OpeningKind::Window => {
                [o.start, o.end]
            }
            OpeningEvidence::FiniteWindowAssembly => {
                work = work.checked_sub(page.primitives.len() * 4)?;
                let Some(pos) = full_window(o, &page.primitives) else {
                    continue;
                };
                pos
            }
            _ => continue,
        };
        let vertical = (a.x - b.x).abs() < (a.y - b.y).abs();
        let [u, v] = [a, b].map(|q| orient(q, vertical));
        if (u.x - v.x).abs() <= 0. || (u.y - v.y).abs() > 0.001 * (u.x - v.x).abs() {
            continue;
        }
        for (point, forward) in [(a, u.x > v.x), (b, v.x > u.x)] {
            tips.push(Tip {
                point,
                forward,
                vertical,
                door: o.kind == OpeningKind::Door,
            });
        }
    }
    if tips.is_empty() {
        return None;
    }
    let mut source = HashMap::new();
    let mut rails = vec![];
    let mut fills = vec![];
    for p in &page.primitives {
        if !matches!(p.layer_kind(), LayerKind::Wall | LayerKind::Unknown)
            || p.layer_category_override.is_some() && p.layer_kind() != LayerKind::Wall
        {
            continue;
        }
        source.insert(p.id.as_str(), p);
        if let Some(r) = Rail::new(p) {
            rails.push(r)
        } else if visibility.composite_paint_ids.binary_search(&p.id).is_ok() {
            fills.push(p)
        }
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let blocked = occupied(page, &ready);
    let placed_arms: HashSet<_> = ready
        .iter()
        .filter(|(w, d)| is_stock(w) && d.reason == WallReason::SourceBoundedCompositeStock)
        .flat_map(|(w, _)| w.source_ids.iter().map(String::as_str))
        .collect();
    let mut profiles: Vec<Profile<'_>> = vec![];
    for (w, _) in &ready {
        if !is_stock(w) || w.id.starts_with(CLOSURE) {
            continue;
        }
        work = work.checked_sub(32 * 6 + profiles.len())?;
        if let Some(f) = Profile::learn(w, &source)
            && !profiles
                .iter()
                .any(|p| p.fits(f.face) && (p.width - f.width).abs() <= 0.002 * p.width)
        {
            profiles.push(f);
        }
    }
    let mut pending: Vec<Addition> = vec![];
    // Unknown layer names are frequent. To witness a split face, both
    // arms must at least belong to a layer with a measured wall template.
    let structural_layers: HashSet<_> = profiles.iter().filter_map(|p| p.face.layer).collect();
    let arms: Vec<_> = rails
        .iter()
        .copied()
        .filter(|r| r.layer.is_some_and(|k| structural_layers.contains(k)))
        .collect();
    for profile in &profiles {
        work = work.checked_sub(rails.len())?;
        let eps = profile.width * 0.002;
        let family = rails.iter().copied().filter(|r| profile.fits(*r)).collect();
        let survey = Survey {
            profile,
            family,
            rails: &rails,
            arms: &arms,
            fills: &fills,
            tips: &tips,
            placed_arms: &placed_arms,
        };
        for &tip in &tips {
            let q = orient(tip.point, tip.vertical);
            work = work.checked_sub(survey.family.len())?;
            let adjacent: Vec<_> = survey
                .family
                .iter()
                .copied()
                .filter(|r| {
                    r.vertical == tip.vertical
                        && ((if tip.forward { r.start } else { r.end }) - q.x).abs() <= eps
                        && ((r.at - q.y).abs() - profile.width * 0.5).abs() <= eps
                })
                .collect();
            if adjacent.len() != 2 {
                continue;
            }
            for (a, b) in [(adjacent[0], adjacent[1]), (adjacent[1], adjacent[0])] {
                if ((a.at - b.at).abs() - profile.width).abs() > eps {
                    continue;
                }
                work = work.checked_sub(
                    8 * rails.len() + 64 * fills.len() + blocked.len() + tips.len() + pending.len(),
                )?;
                let Some((w, proof)) = survey.measure(a, b, tip, page.page_number) else {
                    continue;
                };
                let outline = corners(w.start, w.end, w.thickness);
                if blocked
                    .iter()
                    .any(|o| overlaps(outline, o.outline, 1e-7) || beside_ready_wall(&w, o.outline))
                    || pending.iter().any(|(u, _)| u.source_ids == w.source_ids)
                {
                    continue;
                }
                pending.push((w, proof));
            }
        }
    }
    work.checked_sub(pending.len().saturating_mul(pending.len()))?;
    let areas: Vec<_> = pending
        .iter()
        .map(|(w, _)| corners(w.start, w.end, w.thickness))
        .collect();
    let mut accepted = vec![];
    for (i, (mut w, proof)) in pending.into_iter().enumerate() {
        if areas.iter().enumerate().any(|(j, &other)| {
            i != j && (overlaps(areas[i], other, 1e-7) || beside_ready_wall(&w, other))
        }) {
            continue;
        }
        w.id = format!("{CLOSURE}{}:{}", w.page, accepted.len() + 1);
        accepted.push((w, proof));
    }
    Some(accepted)
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    publish(page, select(page).unwrap_or_default())
}
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    crate::placement::grouped_hosts::rewind_frames(
        page,
        enabled,
        CLOSURE,
        |p| select(p).is_some_and(|rows| !rows.is_empty()),
        append,
        "composite returns disagree with the measured openings",
    )
}
