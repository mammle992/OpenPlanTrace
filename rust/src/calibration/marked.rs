//! Architectural dimensions with diagonal ticks. A nearby cabinet can supply
//! two perpendicular edges, but it cannot supply the complete native dimension
//! symbol. Bind labels geometrically before looking at any scale estimates.
use super::{DimensionEvidence, PageSemantics, consensus};
use crate::{
    model::{LayerKind, Point, Primitive, Shape},
    semantics::{AxisOrientation, Dimension, Span, Unit, measurement},
};
use std::collections::{BTreeMap, BTreeSet};

const BUDGET: usize = 8_000_000;
const LIMIT: usize = 2048;

#[derive(Clone, Copy)]
struct Line<'a> {
    id: &'a str,
    a: Point,
    b: Point,
    dir: Point,
    length: f64,
}
#[derive(Clone, Copy)]
struct End<'a> {
    witness: &'a str,
    tick: Line<'a>,
}
struct Marked<'a> {
    text_id: &'a str,
    value: &'a str,
    unit: Unit,
    mm: f64,
    baseline: Line<'a>,
    ends: [End<'a>; 2],
}

// Require the dimension line to cross a finite witness at the centre of
// a tick. Reject duplicate witnesses instead of taking the first in PDF order.
fn end<'a>(lines: &[Line<'a>], at: Point, axis: Point, h: f64) -> Option<End<'a>> {
    let mut witness = None;
    let mut tick = None;
    let eps = h * 0.01;
    for &l in lines {
        let cos = axis.dot(l.dir).abs();
        if cos < 0.005 && l.length >= (0.45 * h).max(3.) {
            let along = (at - l.a).dot(l.dir);
            if along > 0.1 * h
                && along < l.length - 0.1 * h
                && (at - l.a).cross(l.dir).abs() <= eps
                && witness.replace(l.id).is_some()
            {
                return None;
            }
        } else if (cos - std::f64::consts::FRAC_1_SQRT_2).abs() < 0.04
            && (0.25 * h..=2. * h).contains(&l.length)
            && ((l.a + l.b) * 0.5).distance(at) <= eps
            && tick.replace(l).is_some()
        {
            return None;
        }
    }
    Some(End {
        witness: witness?,
        tick: tick?,
    })
}

#[derive(Default)]
struct Layer<'a> {
    lines: Vec<Line<'a>>,
    labels: Vec<(&'a str, &'a str, Point, f64, Unit, f64)>,
}

fn observe(ink: &[Primitive]) -> Result<Vec<Marked<'_>>, ()> {
    if ink.len() > 200_000 {
        return Err(());
    }
    let mut layers = BTreeMap::<Option<&str>, Layer<'_>>::new();
    for p in ink {
        if !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
            || !matches!(p.layer_kind(), LayerKind::Unknown | LayerKind::Dimension)
        {
            continue;
        }
        match &p.shape {
            Shape::Line { start, end } => {
                let length = start.distance(*end);
                if length > 1e-6 && length.is_finite() {
                    layers
                        .entry(p.layer.as_deref())
                        .or_default()
                        .lines
                        .push(Line {
                            id: &p.id,
                            a: *start,
                            b: *end,
                            dir: (*end - *start).unit(),
                            length,
                        });
                }
            }
            Shape::Text { at, value, height }
                if value.len() <= 96 && at.finite() && (1.0..=120.).contains(height) =>
            {
                // No assumption about the units of a bare number. Use marked
                // metric groups or a unit the normal measurement parser knows.
                if let Some((unit, mm)) = measurement(value, false, None) {
                    layers
                        .entry(p.layer.as_deref())
                        .or_default()
                        .labels
                        .push((&p.id, value, *at, *height, unit, mm));
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut budget = BUDGET;
    for layer in layers.values() {
        let lines = &layer.lines;
        if lines.len() < 5 {
            continue;
        }
        for &(text_id, value, at, h, unit, mm) in &layer.labels {
            budget = budget.checked_sub(lines.len()).ok_or(())?;
            let mut found = None;
            for &l in lines {
                if l.length < h * 3.5 {
                    continue;
                }
                let delta = at - (l.a + l.b) * 0.5;
                if delta.dot(l.dir).abs() > (2. * h).min(l.length * 0.33)
                    || delta.cross(l.dir).abs() > 0.8 * h
                {
                    continue;
                }
                budget = budget.checked_sub(2 * lines.len()).ok_or(())?;
                let Some(left) = end(lines, l.a, l.dir, h) else {
                    continue;
                };
                let Some(right) = end(lines, l.b, l.dir, h) else {
                    continue;
                };
                if left.witness == right.witness
                    || left.tick.id == right.tick.id
                    || left.tick.dir.cross(right.tick.dir).abs() > 0.01
                    || (left.tick.length - right.tick.length).abs() > 0.03 * left.tick.length
                {
                    continue;
                }
                if found.is_some() {
                    return Err(());
                }
                found = Some(Marked {
                    text_id,
                    value,
                    unit,
                    mm,
                    baseline: l,
                    ends: [left, right],
                });
            }
            if let Some(m) = found {
                if out.len() == LIMIT {
                    return Err(());
                }
                out.push(m)
            }
        }
    }
    out.sort_by_key(|m| m.text_id);
    Ok(out)
}

/// Only replace a weak binding for the exact same label. Leave unrelated
/// observations in place so conflicting evidence still vetoes calibration.
pub(crate) fn bind_native_dimensions(
    number: u32,
    ink: &[Primitive],
    dimensions: &mut Vec<Dimension>,
) {
    let Ok(marks) = observe(ink) else { return };
    if marks.len() < 2 || dimensions.len() > LIMIT {
        return;
    }
    let used: BTreeSet<_> = marks.iter().map(|m| m.text_id).collect();
    if dimensions.iter().any(|d| {
        d.text_sources.len() > 1 && d.text_sources.iter().any(|id| used.contains(id.as_str()))
    }) {
        return;
    }
    dimensions.retain(|d| !d.text_sources.iter().any(|id| used.contains(id.as_str())));
    for (i, m) in marks.into_iter().enumerate() {
        let l = m.baseline;
        let orientation = if l.dir.y.abs() <= 2f64.to_radians().sin() {
            AxisOrientation::Horizontal
        } else if l.dir.x.abs() <= 2f64.to_radians().sin() {
            AxisOrientation::Vertical
        } else {
            AxisOrientation::Aligned
        };
        dimensions.push(Dimension {
            id: format!("page:{number}:marked-dimension:{}", i + 1),
            text: m.value.trim().to_owned(),
            unit: m.unit,
            measured_mm: m.mm,
            orientation: Some(orientation),
            line: Some(Span {
                start: l.a,
                end: l.b,
            }),
            line_source: Some(l.id.to_owned()),
            text_sources: vec![m.text_id.to_owned()],
            start_witness: Some(m.ends[0].witness.to_owned()),
            end_witness: Some(m.ends[1].witness.to_owned()),
            drawing_length: Some(l.length),
            observed_mm_per_unit: Some(m.mm / l.length),
            calibrated_length_mm: None,
            calibration_relative_error: None,
            evidence: DimensionEvidence::TwoFiniteWitnesses,
            requires_review: true,
        });
    }
}

/// The ordinary whole-page consensus already requires two independent
/// families and checks every caption. Include the native tick IDs in the
/// replayable proof. Round the paper denominator only at drafting precision.
pub(super) fn corroborate(
    ink: &[Primitive],
    s: &PageSemantics,
    k: f64,
    mut ids: Vec<String>,
) -> Option<(f64, Vec<String>)> {
    let marks = observe(ink).ok()?;
    if marks.len() < 2 {
        return Some((k, ids));
    }
    let finite: Vec<_> = s
        .dimensions
        .iter()
        .filter(|d| d.evidence == DimensionEvidence::TwoFiniteWitnesses)
        .collect();
    // Paired drafting ticks constrain both endpoints much more tightly than
    // the generic matcher. Do not blend nearby viewports, even when both
    // would fall within the older tolerance for unmarked measurements.
    let (mut low, mut high) = (k, k);
    for d in &finite {
        let observed = d.observed_mm_per_unit?;
        low = low.min(observed);
        high = high.max(observed);
    }
    if high - low > 0.005 * low {
        return None;
    }
    for m in &marks {
        if !finite.iter().any(|d| {
            d.line_source.as_deref() == Some(m.baseline.id)
                && d.text_sources.iter().any(|id| id == m.text_id)
                && d.measured_mm == m.mm
                && d.start_witness.as_deref() == Some(m.ends[0].witness)
                && d.end_witness.as_deref() == Some(m.ends[1].witness)
        }) {
            return None;
        }
        ids.extend(m.ends.iter().map(|v| v.tick.id.to_owned()));
    }
    ids.sort();
    ids.dedup();
    let caption = ink.iter().any(|p| match &p.shape {
        Shape::Text { value, .. } => matches!(consensus::caption(value), Ok(Some(_))),
        _ => false,
    });
    let denominator = (k * 72. / 25.4).round();
    let exact = denominator * 25.4 / 72.;
    let normalize = !caption
        && (1.0..=1000.).contains(&denominator)
        && finite.iter().all(|d| {
            d.observed_mm_per_unit
                .is_some_and(|v| (v - exact).abs() <= exact * 0.00025)
        });
    Some((if normalize { exact } else { k }, ids))
}
