//! Finite apertures in plans drawn with individual filled wall rectangles.
//! The jambs come from the ends of visible fills. Separate outlined symbols
//! identify the gap, with no authority to cut or extend a physical placement.
use super::pocket_sliding::{overlaps, physical_exclusions, strip};
use crate::{
    model::*,
    semantics::{RoutingItem, RoutingKind, Span},
};
use std::{borrow::Cow, collections::HashMap};

mod profiles;
mod symbol;
#[cfg(test)]
mod tests;
const PREFIX: &str = "outlined-aperture:";
const WORK: usize = 3_000_000;
type Evidence<'a> = Vec<&'a str>;

#[derive(Clone, Copy)]
struct Rect<'a> {
    id: &'a str,
    points: [Point; 4],
    pen: Option<f64>,
}
impl<'a> Rect<'a> {
    fn read(p: &'a Primitive, filled: bool) -> Option<Self> {
        let Shape::Polyline {
            points,
            closed: true,
            filled: f,
        } = &p.shape
        else {
            return None;
        };
        if *f != filled {
            return None;
        }
        let [a, mut b, c, mut d] = match points.as_slice() {
            [a, b, c, d] => [*a, *b, *c, *d],
            [a, b, c, d, e] if a.distance(*e) < 1e-6 => [*a, *b, *c, *d],
            _ => return None,
        };
        if a.distance(b) < a.distance(d) {
            std::mem::swap(&mut b, &mut d);
        }
        let thickness = a.distance(d);
        (thickness > 1e-6
            && (b - a).unit().dot((d - a).unit()).abs() < 1e-5
            && (b + (d - a)).distance(c) < 1e-5 * thickness)
            .then_some(Self {
                id: &p.id,
                points: [a, b, c, d],
                pen: p.stroke_width,
            })
    }
    fn ends(self) -> [Point; 2] {
        let [a, b, c, d] = self.points;
        [(a + d) * 0.5, (b + c) * 0.5]
    }
    fn depth(self) -> f64 {
        self.points[0].distance(self.points[3])
    }
}

// Each end projects into an outward half-line. Require the opposite end of a
// different solid to face it and agree on the wall centre and both faces.
#[derive(Clone, Copy)]
struct Gap<'a> {
    from: Point,
    to: Point,
    axis: Point,
    length: f64,
    thickness: f64,
    ids: [&'a str; 2],
}
impl<'a> Gap<'a> {
    fn between(a: Rect<'a>, b: Rect<'a>) -> Option<Self> {
        let [p, q] = a.ends();
        let [r, s] = b.ends();
        let t = a.depth().min(b.depth());
        if (a.depth() - b.depth()).abs() > 0.025 * t
            || p.distance(q) < 2. * t
            || r.distance(s) < 2. * t
        {
            return None;
        }
        let (from, to, other, far) = [(p, r, q, s), (p, s, q, r), (q, r, p, s), (q, s, p, r)]
            .into_iter()
            .min_by(|x, y| x.0.distance(x.1).total_cmp(&y.0.distance(y.1)))?;
        let length = from.distance(to);
        let axis = (from - other).unit();
        if !(2.4..=14.).contains(&(length / t))
            || (to - from).dot(axis) <= 0.
            || axis.cross(to - from).abs() > 0.025 * t
            || (far - to).unit().dot(axis) < 0.99999999
        {
            return None;
        }
        Some(Self {
            from,
            to,
            axis,
            length,
            thickness: t,
            ids: [a.id, b.id],
        })
    }
    fn xy(self, p: Point) -> (f64, f64) {
        let d = (p - self.from) * (1. / self.thickness);
        (self.axis.dot(d), self.axis.cross(d))
    }
    fn width(self) -> f64 {
        self.length / self.thickness
    }

    // Test in the wall's own basis, so a rotated fill cannot evade the
    // check or close an adjacent bay through its page-space bounding box.
    fn occupied(self, points: &[Point]) -> bool {
        let mut lo = (f64::INFINITY, f64::INFINITY);
        let mut hi = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for &point in points {
            let (x, y) = self.xy(point);
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x), hi.1.max(y));
        }
        hi.0 > 1e-6 && lo.0 < self.width() - 1e-6 && lo.1 < 0.5 - 1e-6 && hi.1 > -0.5 + 1e-6
    }
}
struct Symbols<'a> {
    boxes: Vec<Rect<'a>>,
    lines: Vec<&'a Primitive>,
    outlines: Vec<&'a Primitive>,
}

fn inferred(page: &PageScan) -> Option<Vec<Opening>> {
    page.pdf_input.as_ref()?;
    let visible = &page.finish_visibility.as_ref()?.visible_core_ids;
    if visible.len() < 2 || page.primitives.len() > 100_000 {
        return None;
    }
    let mut stock = Vec::new();
    let mut symbols = Symbols {
        boxes: vec![],
        lines: vec![],
        outlines: vec![],
    };
    for p in &page.primitives {
        if !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
            || p.layer.is_some()
            || p.layer_category_override.is_some()
        {
            continue;
        }
        match &p.shape {
            Shape::Polyline { filled: true, .. } if visible.binary_search(&p.id).is_ok() => {
                if let Some(r) = Rect::read(p, true) {
                    stock.push(r);
                }
            }
            Shape::Polyline {
                filled: false,
                points,
                ..
            } if (4..=65).contains(&points.len()) => {
                if let Some(r) = Rect::read(p, false) {
                    symbols.boxes.push(r);
                } else if points.len() >= 8 {
                    symbols.outlines.push(p);
                }
            }
            Shape::Line { .. } if p.stroke_width.is_some() => symbols.lines.push(p),
            _ => {}
        }
    }
    if stock.len() < 2
        || symbols.boxes.len() < 2
        || symbols.outlines.is_empty()
        || stock.len().saturating_mul(stock.len()) > WORK
    {
        return None;
    }
    stock.sort_unstable_by_key(|p| p.id);
    let mut hits = vec![];
    let mut budget = WORK;
    let cost = symbols.boxes.len() * 4 + symbols.lines.len() * 6 + symbols.outlines.len() * 5;
    for (i, &a) in stock.iter().enumerate() {
        for &b in &stock[i + 1..] {
            let Some(gap) = Gap::between(a, b) else {
                continue;
            };
            budget = budget.checked_sub(cost)?;
            let sign = match (symbols.door(gap), symbols.window(gap)) {
                (Some(d), None) => (OpeningEvidence::BoxedLeafSwing, d),
                (None, Some(w)) => (OpeningEvidence::SteppedWindowFrame, w),
                _ => continue,
            };
            hits.push((gap, sign));
            if hits.len() > 256 {
                return None;
            }
        }
    }
    if hits.is_empty() {
        return None;
    }
    let mut blocked = physical_exclusions(page);
    blocked.extend(
        page.opening_evidence()
            .map(|o| strip(o.start, o.end, 0.001)),
    );
    let mut fills = Vec::new();
    for p in &page.primitives {
        if let Shape::Image { min, max } = p.shape {
            blocked.push([min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)]);
        }
        if let Shape::Polyline {
            points,
            filled: true,
            ..
        } = &p.shape
        {
            budget = budget.checked_sub(hits.len().saturating_mul(points.len() + 1))?;
            fills.push((p.id.as_str(), points.as_slice()));
        }
    }
    budget.checked_sub(hits.len().saturating_mul(blocked.len() + hits.len()))?;
    let mut result = vec![];
    for (i, (gap, (evidence, ids))) in hits.iter().enumerate() {
        let frame = strip(gap.from, gap.to, gap.thickness);
        if blocked.iter().any(|q| overlaps(frame, *q))
            || fills
                .iter()
                .any(|(id, ps)| !gap.ids.contains(id) && gap.occupied(ps))
            || hits.iter().enumerate().any(|(j, (h, (_, other)))| {
                i != j
                    && (overlaps(frame, strip(h.from, h.to, h.thickness))
                        || ids.iter().any(|id| other.contains(id)))
            })
        {
            continue;
        }
        let (kind, operation) = if *evidence == OpeningEvidence::BoxedLeafSwing {
            (OpeningKind::Door, "SwingUnresolved")
        } else {
            (OpeningKind::Window, "Unknown")
        };
        let mut source_ids: Vec<_> = gap
            .ids
            .iter()
            .chain(ids)
            .map(|id| (*id).to_owned())
            .collect();
        source_ids.sort_unstable();
        if source_ids.windows(2).any(|pair| pair[0] == pair[1]) {
            continue;
        }
        result.push(Opening {
            id: format!("{PREFIX}{}:{}", page.page_number, result.len() + 1),
            page: page.page_number,
            kind,
            operation: operation.into(),
            start: gap.from,
            end: gap.to,
            evidence: *evidence,
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            source_ids,
            physical_jambs: None,
            hinge: None,
            swing_observations: vec![],
            requires_review: true,
        });
    }
    Some(result)
}

pub(super) fn tagged(o: &Opening) -> bool {
    o.id.starts_with(PREFIX)
        || matches!(
            o.evidence,
            OpeningEvidence::BoxedLeafSwing
                | OpeningEvidence::SteppedWindowFrame
                | OpeningEvidence::SampledJambSwing
                | OpeningEvidence::StaggeredGlazedSlider
                | OpeningEvidence::RecessedGlazingFrame
        )
}
pub(super) fn valid(o: &Opening, sources: &HashMap<&str, &Primitive>) -> bool {
    let n = match (o.kind, o.evidence, o.operation.as_str()) {
        (OpeningKind::Door, OpeningEvidence::BoxedLeafSwing, "Hinged" | "DoubleSwing")
            if o.id.starts_with(profiles::PREFIX) && (5..=8).contains(&o.source_ids.len()) =>
        {
            o.source_ids.len()
        }
        (OpeningKind::Door, OpeningEvidence::BoxedLeafSwing, "SwingUnresolved") => 6,
        (OpeningKind::Window, OpeningEvidence::SteppedWindowFrame, "Unknown") => 10,
        (OpeningKind::Door, OpeningEvidence::SampledJambSwing, "SwingUnresolved") => 3,
        (OpeningKind::Door, OpeningEvidence::StaggeredGlazedSlider, "Sliding") => 13,
        (OpeningKind::Window, OpeningEvidence::RecessedGlazingFrame, "Unknown")
            if (6..=8).contains(&o.source_ids.len()) =>
        {
            o.source_ids.len()
        }
        _ => return false,
    };
    o.id.starts_with(PREFIX)
        && o.source_ids.len() == n
        && o.source_ids.windows(2).all(|w| w[0] < w[1])
        && o.source_ids
            .iter()
            .all(|id| sources.contains_key(id.as_str()))
        && match o.host_wall_ids.as_slice() {
            [] => o.host_wall_id.is_empty(),
            [a, b] => {
                !a.is_empty()
                    && !b.is_empty()
                    && a != b
                    && a == &o.host_wall_id
                    && matches!(
                        o.evidence,
                        OpeningEvidence::SampledJambSwing
                            | OpeningEvidence::StaggeredGlazedSlider
                            | OpeningEvidence::RecessedGlazingFrame
                    )
            }
            _ => false,
        }
        && o.requires_review
        && o.physical_jambs.is_none()
        && o.hinge.is_none()
        && o.swing_observations.is_empty()
}
fn route(o: &Opening) -> RoutingItem {
    RoutingItem {
        kind: if o.kind == OpeningKind::Door {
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
fn observations(page: &PageScan, revision: u8) -> Vec<Opening> {
    let existing = inferred(page).unwrap_or_default();
    if revision < 77 || !existing.is_empty() || !page.openings.is_empty() {
        return existing;
    }
    let nested = crate::placement::nested_interiors::observations(page, PREFIX, revision >= 78);
    if revision >= 84 && nested.is_empty() {
        profiles::observations(page).unwrap_or_default()
    } else {
        nested
    }
}
pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let openings = observations(page, crate::model::CURRENT_REVISION);
    page.semantics.routing.extend(openings.iter().map(route));
    page.openings.extend(openings);
    Ok(())
}
#[cfg(test)]
fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    rewind_version(page, enabled, crate::model::CURRENT_REVISION)
}
pub(crate) fn rewind_version(
    page: &mut Cow<'_, PageScan>,
    enabled: bool,
    revision: u8,
) -> Result<(), String> {
    let err = "outlined aperture disagrees with visible stock and measured symbol";
    if page.window_panes.iter().any(|p| tagged(&p.observation)) {
        return Err(err.into());
    }
    let i = page
        .openings
        .iter()
        .position(tagged)
        .unwrap_or(page.openings.len());
    let n = page.openings.len() - i;
    let j = page.semantics.routing.len().checked_sub(n).ok_or(err)?;
    if page.semantics.routing[..j]
        .iter()
        .any(|r| r.entity_id.starts_with(PREFIX))
    {
        return Err(err.into());
    }
    if n == 0 {
        return if enabled && !observations(page, revision).is_empty() {
            Err(err.into())
        } else {
            Ok(())
        };
    }
    if !enabled {
        return Err(err.into());
    }
    let base = page.to_mut();
    let saved = base.openings.split_off(i);
    let routes = base.semantics.routing.split_off(j);
    let expected = observations(base, revision);
    if saved != expected
        || routes
            .iter()
            .map(|r| serde_json::json!(r))
            .ne(expected.iter().map(|o| serde_json::json!(route(o))))
    {
        return Err(err.into());
    }
    Ok(())
}
