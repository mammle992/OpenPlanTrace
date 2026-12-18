//! Late, review-only observation for a tagged boxed leaf. The pen of a
//! whole arc or panel can be uncertain after conservative PDF masking.
//! Require two independently visible tag strokes *inside* that leaf and
//! a measured wall termination at each jamb. Never restore a missing pen,
//! infer a wall or cut material here.
use super::pocket_sliding::{overlaps, physical_exclusions, strip};
use crate::{
    model::*,
    semantics::{RoutingItem, RoutingKind, Span},
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
};

const PREFIX: &str = "capped-layered:";
const WORK: usize = 8_000_000;

fn unique<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let one = it.next()?;
    it.next().is_none().then_some(one)
}

fn role(p: &Primitive) -> LayerKind {
    match p.layer_kind() {
        LayerKind::Door
            if p.layer_name()
                .split(|c: char| !c.is_alphanumeric())
                .all(|s| {
                    matches!(layer_kind(Some(s)), LayerKind::Door | LayerKind::Unknown)
                        && !["cabinet", "casework", "cupboard", "wardrobe", "shower"]
                            .iter()
                            .any(|t| s.eq_ignore_ascii_case(t))
                }) =>
        {
            LayerKind::Door
        }
        LayerKind::Wall
            if p.layer_category_override.is_some()
                || crate::layers::wall_name_roles(p.layer_name()).1 =>
        {
            LayerKind::Wall
        }
        _ => LayerKind::Unknown,
    }
}

struct Leaf {
    obs: SwingObservation,
    tags: [String; 2],
    pivot: Point,
    inset: Option<Point>,
    axis: Point,
    length: f64,
    full: bool,
}

// Two separate strokes on the leaf's layer, with matching scale, lining
// and pen. No text decoding or assumptions about a particular door number.
fn tags(
    panel: &Primitive,
    origin: Point,
    long: Point,
    short: Point,
    ink: &[&Primitive],
) -> Option<[String; 2]> {
    let t = short.norm();
    let mut found =
        ink.iter().filter_map(|p| {
            let Shape::Polyline {
                points,
                filled: false,
                ..
            } = &p.shape
            else {
                return None;
            };
            let pen = p.stroke_width? / t;
            if p.layer != panel.layer
                || !(7..=60).contains(&points.len())
                || !(0.03..=0.25).contains(&pen)
            {
                return None;
            }
            let (mut lo, mut hi, mut bot, mut top) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
            let (u, v) = (long.unit(), short.unit());
            for &pt in points {
                let d = pt - origin;
                let (x, y) = (d.dot(u) / t, d.dot(v) / t);
                if !(0.08..=2.35).contains(&x) || !(0.05..=0.95).contains(&y) {
                    return None;
                }
                lo = lo.min(x);
                hi = hi.max(x);
                bot = bot.min(y);
                top = top.max(y);
            }
            ((0.32..=0.60).contains(&(hi - lo)) && (0.56..=0.80).contains(&(top - bot)))
                .then_some((&p.id, (lo + hi) * 0.5, (bot + top) * 0.5, pen))
        });
    let (a, x, y, w) = found.next()?;
    let (b, x2, y2, w2) = found.next()?;
    (found.next().is_none()
        && (0.5..=0.82).contains(&(x - x2).abs())
        && (y - y2).abs() < 0.08
        && (w - w2).abs() < w * 0.1)
        .then(|| [a.clone(), b.clone()])
}

fn measure(arc: &Primitive, panel: &Primitive) -> Option<(Leaf, Point, Point)> {
    let Shape::Arc {
        center,
        radius: r,
        start_angle,
        sweep,
    } = arc.shape
    else {
        return None;
    };
    let Shape::Polyline {
        points,
        closed,
        filled: false,
    } = &panel.shape
    else {
        return None;
    };
    let corners = match points.as_slice() {
        [a, b, c, d] if *closed => [*a, *b, *c, *d],
        [a, b, c, d, e] if a == e => [*a, *b, *c, *d],
        _ => return None,
    };
    let full = (83.0..=91.).contains(&sweep.abs().to_degrees());
    if arc.layer != panel.layer
        || !(8.0..=60.).contains(&r)
        || (!full && !(25.0..=75.).contains(&sweep.abs().to_degrees()))
    {
        return None;
    }
    let i = unique((0..4).filter(|&i| corners[i].distance(center) <= 0.017 * r))?;
    let pivot = corners[i];
    let moving = corners[(i + 2) % 4];
    let mut short = corners[(i + 1) % 4] - pivot;
    let mut long = corners[(i + 3) % 4] - pivot;
    if short.norm() > long.norm() {
        std::mem::swap(&mut short, &mut long)
    }
    let eps = 0.005 * r;
    let length = long.norm();
    if !(0.022 * r..=0.07 * r).contains(&short.norm())
        || (length - r).abs() > 0.018 * r
        // Quantisation on a rotated short stile is amplified if projected
        // over the entire leaf. Check the two physical stile errors locally.
        || short.dot(long.unit()).abs() > 0.022*short.norm()
        || (moving-pivot-long).dot(long.unit()).abs() > 0.022*short.norm()
        || (pivot + short + long).distance(moving) > eps
    {
        return None;
    }
    let tips =
        [start_angle, start_angle + sweep].map(|t| center + Point::new(t.cos(), t.sin()) * r);
    let j = unique((0..2).filter(|&j| tips[j].distance(moving) <= eps))?;
    let closed_tip = tips[1 - j];
    let axis = (closed_tip - pivot).unit();
    if (pivot.distance(closed_tip) - length).abs() > eps
        || (full && (pivot + short.unit() * length).distance(closed_tip) > eps)
        || (!full && (axis.dot(short.unit()) <= 0. || axis.dot(long.unit()) <= 0.))
    {
        return None;
    }
    let leaf_tolerance = r / 16.;
    let fit = super::swing::LeafStrokes::from_primitives(std::iter::once(panel), r * 1.1)
        .fit(center, tips[j], leaf_tolerance)
        .ok()?;
    if fit.ids.is_empty() {
        return None;
    }
    Some((
        Leaf {
            obs: SwingObservation {
                arc_source_id: arc.id.clone(),
                segment_source_ids: vec![],
                hinge: center,
                closed_tip,
                open_tip: tips[j],
                leaf_tolerance,
                open_leaf_source_ids: fit.ids,
                closed_leaf_source_ids: vec![],
            },
            tags: Default::default(),
            pivot,
            inset: (!full && panel.stroke_width.is_some_and(|w| w > 0.)).then_some(pivot + short),
            axis,
            length,
            full,
        },
        long,
        short,
    ))
}

#[derive(Clone, Copy)]
struct Stroke<'a> {
    p: &'a Primitive,
    a: Point,
    b: Point,
    visible: bool,
}

impl Stroke<'_> {
    fn thickness(self) -> f64 {
        self.a.distance(self.b)
    }
    fn fits(self, p: Point, axis: Point, len: f64) -> bool {
        let u = (self.b - self.a).unit();
        (0.085 * len..=0.28 * len).contains(&self.thickness())
            && u.dot(axis).abs() < 0.06
            && (p - self.a).cross(u).abs() <= 0.005 * len
            && (-0.008 * len..=self.thickness() + 0.008 * len).contains(&(p - self.a).dot(u))
    }

    // The cap can be at a turn. One finite outward return is sufficient
    // for observation. Host selection independently requires placed stock.
    fn witness<'a>(self, ink: &[Stroke<'a>], outward: Point, eps: f64) -> Option<&'a str> {
        ink.iter()
            .filter_map(|s| {
                if s.p.layer != self.p.layer {
                    return None;
                }
                if !s.visible && !self.visible {
                    return None;
                }
                let (a, b) = if (s.b - s.a).dot(outward) > 0. {
                    (s.a, s.b)
                } else {
                    (s.b, s.a)
                };
                let run = (b - a).dot(outward);
                // A tiny return at a tee can move a fraction of a pen
                // across the grain. Bound both angle and displacement.
                (a.distance(self.a).min(a.distance(self.b)) <= eps
                    && run > self.thickness() * 0.12
                    && (b - a).cross(outward).abs() < (0.03 * run).max(eps * 0.5).min(0.06 * run))
                .then_some((!s.visible, s.p.id.as_str()))
            })
            .min()
            .map(|(_, id)| id)
    }
}

type Caps = [(Point, Point, String); 2];
struct Candidate {
    o: Opening,
    ends: Caps,
    clear: [Point; 4],
}

fn paired(a: &Leaf, b: &Leaf) -> bool {
    a.full
        && b.full
        && (a.length - b.length).abs() < 0.01 * a.length
        && a.axis.dot(b.axis) < -0.999
        && a.obs.closed_tip.distance(b.obs.closed_tip) < 0.005 * a.length
        && (a.obs.open_tip - a.pivot)
            .unit()
            .dot((b.obs.open_tip - b.pivot).unit())
            > 0.99
}

// On a partly open, rebated door the pivot can be *outside* the clear
// opening. The other corner of the short stile must land on a cap endpoint,
// and the closed arc tip must reach the opposing pen on that very face.
// Do not project the pivot or widen the opening to a nominal leaf width.
fn rebated<'a>(a: &Leaf, ink: &[Stroke<'a>]) -> Option<(Stroke<'a>, Stroke<'a>, f64)> {
    let inner = a.inset?;
    let r = a.length;
    let left = unique(ink.iter().copied().filter(|s| {
        s.fits(inner, a.axis, r)
            && s.a.distance(inner).min(s.b.distance(inner)) <= 0.002 * r
            && s.p.stroke_width.is_some_and(|w| w > 0.)
    }))?;
    let edge = if left.a.distance(inner) < left.b.distance(inner) {
        left.a
    } else {
        left.b
    };
    let tip = a.obs.closed_tip;
    let axis = (tip - inner).unit();
    let right = unique(ink.iter().copied().filter(|s| {
        let Some(pen) = s.p.stroke_width else {
            return false;
        };
        let near = if s.a.distance(tip) < s.b.distance(tip) {
            s.a
        } else {
            s.b
        };
        s.fits(near, axis, r)
            && near.distance(tip) <= (0.5 * pen).min(0.013 * r)
            && (edge - near).unit().dot((left.b - left.a).unit()).abs() < 0.003
            && (near - tip).dot(axis).abs() < 0.002 * r
    }))?;
    Some((left, right, inner.distance(tip)))
}

fn aperture(a: &Leaf, b: Option<&Leaf>, ink: &[Stroke<'_>], page: u32) -> Option<Candidate> {
    let r = a.length;
    let mut ids = BTreeSet::new();
    let mut observations = vec![];
    for leaf in std::iter::once(a).chain(b) {
        ids.insert(leaf.obs.arc_source_id.clone());
        ids.extend(leaf.obs.open_leaf_source_ids.iter().cloned());
        ids.extend(leaf.tags.iter().cloned());
        observations.push(leaf.obs.clone());
    }
    let find = |p| unique(ink.iter().copied().filter(|s| s.fits(p, a.axis, r)));
    let (left, right, expected) =
        if a.inset.is_some() && !ink.iter().any(|s| s.fits(a.pivot, a.axis, r)) {
            rebated(a, ink)?
        } else {
            (
                find(a.pivot)?,
                find(b.map_or(a.obs.closed_tip, |v| v.pivot))?,
                r + b.map_or(0., |v| v.length),
            )
        };
    let [start, end] = [left, right].map(|s| (s.a + s.b) * 0.5);
    let u = (end - start).unit();
    let width = left.thickness().min(right.thickness());
    if left.p.layer != right.p.layer
        || (left.thickness() - right.thickness()).abs() > width * 0.15
        || (start.distance(end) - expected).abs() > 0.009 * r
        || u.dot(a.axis) < 0.998
        || (left.b - left.a).unit().dot(u).abs() > 0.035
        || (right.b - right.a).unit().dot(u).abs() > 0.035
    {
        return None;
    }
    for (cap, dir) in [(left, u * -1.), (right, u)] {
        ids.insert(cap.p.id.clone());
        ids.insert(cap.witness(ink, dir, r * 0.005)?.into());
    }
    // Even an unplaced structural stroke crossing this opening is a reason
    // to defer it. A tiny inset accommodates quantised or tilted caps.
    let clear = strip(start + u * (0.005 * r), end - u * (0.005 * r), 0.92 * width);
    if ink.iter().any(|s| overlaps(clear, strip(s.a, s.b, 0.001))) {
        return None;
    }
    Some(Candidate {
        ends: [left, right].map(|s| (s.a, s.b, s.p.id.clone())),
        clear,
        o: Opening {
            id: String::new(),
            page,
            kind: OpeningKind::Door,
            operation: "Hinged".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start,
            end,
            hinge: Some(a.obs.hinge),
            swing_observations: observations,
            source_ids: ids.into_iter().collect(),
            evidence: OpeningEvidence::CappedLayeredSwing,
            requires_review: true,
            physical_jambs: None,
        },
    })
}

fn candidates<'a>(
    primitives: impl Iterator<Item = &'a Primitive>,
    page: u32,
    replay: Option<&PageScan>,
) -> Option<Vec<Candidate>> {
    let (mut arcs, mut panels, mut glyphs, mut ink) = (vec![], vec![], vec![], vec![]);
    let mut layers = HashMap::new();
    for p in primitives {
        let Some(name) = p.layer.as_deref() else {
            continue;
        };
        // Thousands of primitives usually share only a handful of layer
        // strings. Overrides are per primitive and must bypass this cache.
        let kind = if p.layer_category_override.is_none() && layers.len() < 256 {
            *layers.entry(name).or_insert_with(|| role(p))
        } else {
            role(p)
        };
        if kind == LayerKind::Unknown || !p.id.starts_with("pdf:") || p.id.contains(":clip:") {
            continue;
        }
        if kind == LayerKind::Door {
            match &p.shape {
                Shape::Arc { .. } => arcs.push(p),
                Shape::Polyline {
                    points,
                    filled: false,
                    ..
                } if (4..=5).contains(&points.len()) => panels.push(p),
                Shape::Polyline {
                    points,
                    filled: false,
                    ..
                } if (7..=60).contains(&points.len()) => glyphs.push(p),
                _ => {}
            }
        } else if !matches!(p.shape, Shape::Polyline { filled: true, .. }) {
            for (a, b) in segment_iter(&p.shape) {
                if a.distance(b) > 1e-6 {
                    if ink.len() >= 131_072 {
                        return None;
                    }
                    // A source-only replay checks geometry among the exact
                    // archived IDs. Full append and rewind additionally prove
                    // visible ink on at least one leg of *each* termination.
                    let visible = replay.is_none_or(|scan| {
                        p.stroke_width
                            .or_else(|| {
                                if p.layer_category_override.is_some() {
                                    return None;
                                }
                                crate::input::local_pen::width(scan, &p.id, a, b)
                            })
                            .is_some_and(|w| w.is_finite() && w > 0.)
                    });
                    ink.push(Stroke { p, a, b, visible })
                }
            }
        }
        if arcs
            .len()
            .saturating_mul(arcs.len() + panels.len() + glyphs.len() + ink.len())
            > WORK
        {
            return None;
        }
    }
    if arcs.is_empty() || panels.is_empty() || glyphs.len() < 2 || ink.is_empty() {
        return None;
    }
    arcs.sort_by_key(|a| &a.id);
    let leaves: Vec<_> = arcs
        .iter()
        .filter_map(|arc| {
            let (panel, (mut leaf, long, short)) =
                unique(panels.iter().filter_map(|p| Some((p, measure(arc, p)?))))?;
            leaf.tags = tags(panel, leaf.pivot, long, short, &glyphs)?;
            Some(leaf)
        })
        .collect();
    let mut result = vec![];
    for (i, a) in leaves.iter().enumerate() {
        let mut mates = leaves.iter().enumerate().filter(|(_, b)| paired(a, b));
        let mate = match mates.next() {
            None => None,
            Some((j, b))
                if j > i
                    && mates.next().is_none()
                    && leaves.iter().filter(|q| paired(b, q)).count() == 1 =>
            {
                Some(b)
            }
            _ => continue,
        };
        if let Some(hit) = aperture(a, mate, &ink, page) {
            result.push(hit)
        }
    }
    Some(result)
}

pub(crate) fn caps(o: &Opening, sources: &HashMap<&str, &Primitive>) -> Option<Caps> {
    if o.evidence != OpeningEvidence::CappedLayeredSwing || o.source_ids.len() > 12 {
        return None;
    }
    let mut hit = unique(
        candidates(
            o.source_ids
                .iter()
                .map(|id| sources.get(id.as_str()).copied())
                .collect::<Option<Vec<_>>>()?
                .into_iter(),
            o.page,
            None,
        )?
        .into_iter(),
    )?;
    hit.o.id = o.id.clone();
    (hit.o == *o).then_some(hit.ends)
}

pub(crate) fn validate_swing(o: &Opening, sources: &HashMap<&str, &Primitive>) -> bool {
    caps(o, sources).is_some()
}

fn detect(page: &PageScan) -> Option<Vec<Opening>> {
    page.pdf_input.as_ref()?;
    let found = candidates(page.primitives.iter(), page.page_number, Some(page))?;
    if found.is_empty() {
        return None;
    }
    let mut blockers = physical_exclusions(page);
    blockers.extend(page.primitives.iter().filter_map(|p| match p.shape {
        Shape::Image { min, max } => {
            Some([min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)])
        }
        _ => None,
    }));
    blockers.extend(
        page.opening_evidence()
            .map(|o| strip(o.start, o.end, 0.001)),
    );
    if found.len().saturating_mul(found.len() + blockers.len()) > WORK {
        return None;
    }
    let used: HashSet<_> = page
        .opening_evidence()
        .flat_map(|o| &o.source_ids)
        .collect();
    let mut output = vec![];
    for (i, c) in found.iter().enumerate() {
        if c.o
            .swing_observations
            .iter()
            .any(|s| used.contains(&s.arc_source_id))
            || blockers.iter().any(|&b| overlaps(c.clear, b))
            || found
                .iter()
                .enumerate()
                .any(|(j, q)| i != j && overlaps(c.clear, q.clear))
        {
            continue;
        }
        let mut o = c.o.clone();
        o.id = format!("{PREFIX}{}:{}", page.page_number, output.len() + 1);
        output.push(o)
    }
    Some(output)
}

fn route(o: &Opening) -> RoutingItem {
    RoutingItem {
        kind: RoutingKind::DoorPassageCandidate,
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

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let doors = detect(page).unwrap_or_default();
    page.semantics.routing.extend(doors.iter().map(route));
    page.openings.extend(doors);
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let failure = "capped layered swing doors disagree with source geometry";
    let first = page
        .openings
        .iter()
        .position(|o| o.evidence == OpeningEvidence::CappedLayeredSwing || o.id.starts_with(PREFIX))
        .unwrap_or(page.openings.len());
    let count = page.openings.len() - first;
    let routes = page
        .semantics
        .routing
        .len()
        .checked_sub(count)
        .ok_or(failure)?;
    if page.semantics.routing[..routes]
        .iter()
        .any(|r| r.entity_id.starts_with(PREFIX))
    {
        return Err(failure.into());
    }
    if count == 0 {
        return if enabled && detect(page).is_some_and(|o| !o.is_empty()) {
            Err(failure.into())
        } else {
            Ok(())
        };
    }
    if !enabled {
        return Err(failure.into());
    }
    let base = page.to_mut();
    let supplied = base.openings.split_off(first);
    let saved = base.semantics.routing.split_off(routes);
    let expected = detect(base).unwrap_or_default();
    if supplied != expected
        || serde_json::to_value(&saved).map_err(|_| failure)?
            != serde_json::to_value(expected.iter().map(route).collect::<Vec<_>>())
                .map_err(|_| failure)?
    {
        return Err(failure.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(pair: bool, partial: bool, angle: f64) -> PageScan {
        let mut p = crate::pipeline::scan_document(
            Document {
                pages: vec![super::super::tests::page(vec![])],
                warnings: vec![],
            },
            &Options::default(),
            None,
            false,
        )
        .unwrap()
        .pages
        .remove(0);
        let u = Point::new(angle.cos(), angle.sin());
        let v = Point::new(-u.y, u.x);
        let at = |x, y| Point::new(100., 100.) + u * x + v * y;
        let mut add = |shape, pen, layer: &str| {
            p.primitives.push(Primitive {
                id: format!("pdf:p1:path:{}:subpath:1", p.primitives.len() + 1),
                layer: Some(layer.into()),
                layer_category_override: None,
                stroke_width: pen,
                shape,
            })
        };
        let width = if pair { 80. } else { 40. };
        for (x, sign) in [(0., 1.), (width, -1.)] {
            add(
                Shape::Line {
                    start: at(x, 0.),
                    end: at(x, -7.),
                },
                Some(1.),
                "A-Wall",
            );
            add(
                Shape::Line {
                    start: at(x, 0.),
                    end: at(x - sign * 12., 0.),
                },
                Some(1.),
                "A-Wall",
            );
        }
        for (x, sign) in [(0., 1.), (width, -1.)] {
            let alpha = if partial {
                0.8
            } else {
                std::f64::consts::FRAC_PI_2
            };
            let pivot = at(x, 0.);
            let long = u * (sign * alpha.cos()) + v * alpha.sin();
            let short = u * (sign * alpha.sin()) - v * alpha.cos();
            let tip = long * 40. + short * 2.;
            add(
                Shape::Arc {
                    center: pivot,
                    radius: tip.norm(),
                    start_angle: angle + if sign < 0. { std::f64::consts::PI } else { 0. },
                    sweep: sign * (alpha - 2.0_f64.atan2(40.)),
                },
                None,
                "A-Door",
            );
            add(
                Shape::Polyline {
                    points: vec![pivot, pivot + short * 2., pivot + tip, pivot + long * 40.],
                    closed: true,
                    filled: false,
                },
                None,
                "A-Door",
            );
            for offset in [0.5, 1.8] {
                let points = [
                    (0., 0.),
                    (0., 0.6),
                    (0.2, 1.4),
                    (0.5, 1.4),
                    (0.9, 1.2),
                    (0.9, 0.3),
                    (0.6, 0.),
                ]
                .map(|(s, t)| pivot + long * (offset + s) + short * (0.3 + t))
                .to_vec();
                add(
                    Shape::Polyline {
                        points,
                        closed: false,
                        filled: false,
                    },
                    Some(0.2),
                    "A-Door",
                )
            }
            if !pair {
                break;
            }
        }
        p.pdf_input = Some(
            serde_json::from_value(serde_json::json!({
                "analysisRevision":2,"route":"vector","vectorPrimitiveCount":p.primitives.len(),
                "sourceImageIds":[],"imageCoverage":0.,"renderWidth":0,"renderHeight":0,
                "threshold":0,"rasterSourceIds":[],"bands":[]
            }))
            .unwrap(),
        );
        p
    }

    #[test]
    fn replay_rotated_partial_and_double_between_source_caps_only() {
        for (pair, partial) in [(false, false), (true, false), (false, true)] {
            for angle in [0., 0.64, -2.42] {
                let mut p = sheet(pair, partial, angle);
                assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
                append(&mut p).unwrap();
                append(&mut p).unwrap();
                assert_eq!(p.openings.len(), 1, "{pair} {partial} {angle}");
                let o = &p.openings[0];
                let sources = p.primitives.iter().map(|q| (q.id.as_str(), q)).collect();
                assert!(validate_swing(o, &sources));
                assert!(o.requires_review && o.host_wall_ids.is_empty() && p.walls.is_empty());
                assert_eq!(o.swing_observations.len(), if pair { 2 } else { 1 });
                assert!((o.start.distance(o.end) - if pair { 80. } else { 40. }).abs() < 1e-6);
                assert!(!p.semantics.routing.last().unwrap().usable_for_routing);
                assert!(rewind(&mut Cow::Borrowed(&p), true).is_ok());
                assert!(rewind(&mut Cow::Borrowed(&p), false).is_err());
                p.openings[0].end.x += 0.01;
                assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
            }
        }
    }

    #[test]
    fn missing_cap_leaf_tag_or_second_hand_and_ambiguous_caps_fail_closed() {
        let p = sheet(true, false, 0.);
        for i in 0..p.primitives.len() {
            let mut q = p.clone();
            q.primitives.remove(i);
            assert!(detect(&q).is_none_or(|v| v.is_empty()), "missing {i}");
        }
        let mut q = p.clone();
        let mut duplicate = p.primitives[0].clone();
        duplicate.id.push('2');
        q.primitives.push(duplicate);
        assert!(detect(&q).is_none_or(|v| v.is_empty()));
    }

    #[test]
    fn rebated_partial_requires_two_real_stops_and_a_latch_on_the_opposing_pen() {
        let mut p = sheet(false, true, 0.);
        p.primitives[5].stroke_width = Some(0.2);
        let inner = Point::new(2. * 0.8_f64.sin(), -2. * 0.8_f64.cos());
        let angle = ((inner.y + 0.31) / 40.0_f64.hypot(2.)).asin();
        if let Shape::Arc {
            start_angle, sweep, ..
        } = &mut p.primitives[4].shape
        {
            *start_angle = angle;
            *sweep -= angle;
        }
        for (i, q) in p.primitives[..4].iter_mut().enumerate() {
            if let Shape::Line { start, end } = &mut q.shape {
                let shift = if i < 2 {
                    inner
                } else {
                    Point::new(0., inner.y)
                };
                *start = *start + shift;
                *end = *end + shift;
            }
        }
        append(&mut p).unwrap();
        assert_eq!(p.openings.len(), 1);
        assert!((p.openings[0].start.distance(p.openings[0].end) - 40. + inner.x).abs() < 1e-6);
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_ok());
        p.primitives[2].stroke_width = Some(0.4);
        assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
    }

    #[test]
    fn local_witness_must_cover_the_exact_jamb_and_still_be_visible() {
        use crate::finish_visibility::{FinishVisibility, VisibilityStatus, VisibleStroke};
        let mut p = sheet(false, false, 0.);
        p.primitives[0].stroke_width = None;
        p.primitives[1].stroke_width = None;
        let Shape::Line { start, end } = p.primitives[0].shape else {
            unreachable!()
        };
        let mut visibility = FinishVisibility::unavailable();
        visibility.status = VisibilityStatus::Available;
        visibility
            .local_pens
            .push(crate::input::local_pen::Evidence {
                pen: VisibleStroke {
                    source_id: p.primitives[0].id.clone(),
                    start,
                    end,
                    width: 1.,
                },
                marks: vec![],
            });
        p.finish_visibility = Some(visibility);
        append(&mut p).unwrap();
        assert_eq!(p.openings.len(), 1);
        for i in 0..4 {
            let mut q = p.clone();
            let e = &mut q.finish_visibility.as_mut().unwrap().local_pens[0];
            match i {
                0 => e.pen.start.x += 0.1,
                1 => e.pen.source_id.push('2'),
                2 => e.marks.push([0., 4.]),
                _ => {
                    if let Shape::Line { start, end } = &mut q.primitives[0].shape {
                        start.y += 2.;
                        end.y += 2.;
                    }
                }
            }
            assert!(
                rewind(&mut Cow::Borrowed(&q), true).is_err(),
                "altered cap {i}"
            );
        }
    }

    #[test]
    fn reject_cabinet_mask_unknown_inscription_and_material_crossing() {
        let p = sheet(false, false, 0.);
        for i in 0..5 {
            let mut q = p.clone();
            match i {
                0 => q.primitives[4..]
                    .iter_mut()
                    .for_each(|s| s.layer = Some("Door-Cabinet".into())),
                1 => q.primitives[6].stroke_width = None,
                2 => q.primitives[0..2]
                    .iter_mut()
                    .for_each(|s| s.stroke_width = None),
                _ => {
                    let mut obstacle = p.primitives[0].clone();
                    obstacle.id.push('2');
                    obstacle.shape = if i == 3 {
                        Shape::Image {
                            min: Point::new(110., 94.),
                            max: Point::new(120., 96.),
                        }
                    } else {
                        Shape::Line {
                            start: Point::new(90., 96.),
                            end: Point::new(160., 96.),
                        }
                    };
                    q.primitives.push(obstacle);
                }
            }
            assert!(detect(&q).is_none_or(|v| v.is_empty()), "blocker {i}");
        }
    }
}
