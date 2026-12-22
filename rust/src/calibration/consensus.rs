//! Whole-page scale requires two independent sets of finite observations.
//! A shared line, label, witness or near-coincident baseline makes observations
//! dependent. Take the transitive closure so that a chain of redraws cannot
//! corroborate itself. Conservatively treat a linked dimension string as one
//! vote, even if its individual lengths differ.
use super::{DimensionEvidence, PageSemantics, scales_agree};
use crate::model::{Page, Point, Primitive, Shape, Wall};
use std::collections::{BTreeMap, BTreeSet};

const MAX_OBSERVATIONS: usize = 2048; // < 2.1 million segment comparisons
const MAX_REFERENCES: usize = 32_768;

/// Bound both the millimetre and square metre projections. Source coordinates
/// are limited to ±1e12. Never accept a positive factor which silently rounds
/// a unit area to zero, or whose area at the page extent is infinite.
pub(crate) fn safe_factor(k: f64, width: f64, height: f64) -> bool {
    let extent = width.hypot(height).max(1.);
    k.is_finite() && k > 0. && (k * k / 1e6).is_normal() && (extent * extent * k * k).is_finite()
}

fn root(links: &mut [usize], mut a: usize) -> usize {
    while links[a] != a {
        links[a] = links[links[a]];
        a = links[a];
    }
    a
}
fn join(links: &mut [usize], a: usize, b: usize) {
    let a = root(links, a);
    let b = root(links, b);
    links[a.max(b)] = a.min(b);
}

#[derive(Clone, Copy)]
struct Reading {
    start: Point,
    end: Point,
    k: f64,
}
impl Reading {
    fn same(self, b: Self, tol: f64) -> bool {
        let close = |a: Point, z: Point| {
            let d = a - z;
            d.dot(d) <= tol * tol
        };
        close(self.start, b.start) && close(self.end, b.end)
            || close(self.start, b.end) && close(self.end, b.start)
    }
    fn consistent(self, b: Self) -> bool {
        self.same(b, 1e-8) && (self.k - b.k).abs() <= self.k.min(b.k) * 1e-9
    }
}

// A malformed or contradictory ratio is a veto. Do not silently parse
// "1:5 0", exponent notation, multiple ratios, or signed quantities.
pub(super) fn caption(value: &str) -> Result<Option<f64>, ()> {
    let upper = value.trim().to_uppercase();
    let mut text = upper.as_str();
    let mut named = false;
    for key in ["SCALE", "MÅLESTOKK", "SKALA"] {
        if let Some(s) = text.strip_prefix(key) {
            named = true;
            text = s.trim_start();
            text = text.strip_prefix(':').unwrap_or(text).trim_start();
            break;
        }
    }
    let Some(rest) = text
        .strip_prefix('1')
        .and_then(|s| s.trim_start().strip_prefix(':'))
    else {
        return if named && text.contains(':') {
            Err(())
        } else {
            Ok(None)
        };
    };
    let ratio = rest.trim();
    if ratio.is_empty()
        || !ratio.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || ratio.starts_with('.')
        || ratio.ends_with('.')
    {
        return Err(());
    }
    let k = ratio.parse::<f64>().map_err(|_| ())? * 25.4 / 72.;
    safe_factor(k, 1., 1.).then_some(Some(k)).ok_or(())
}

pub(super) fn choose(ink: &[Primitive], s: &PageSemantics) -> Option<(f64, Vec<String>)> {
    if !s.diagnostics.is_empty() {
        return None;
    }
    let mut readings: Vec<Reading> = vec![];
    let mut links = Vec::new();
    let mut first_use = BTreeMap::new();
    let mut budget = MAX_REFERENCES;
    let mut low = f64::INFINITY;
    let mut high = 0_f64;
    for d in &s.dimensions {
        if d.evidence != DimensionEvidence::TwoFiniteWitnesses {
            continue;
        }
        let i = readings.len();
        let line = d.line_source.as_deref()?;
        let a = d.start_witness.as_deref()?;
        let b = d.end_witness.as_deref()?;
        let span = d.line.as_ref()?;
        let k = d.observed_mm_per_unit?;
        if i == MAX_OBSERVATIONS
            || d.text_sources.is_empty()
            || a == b
            || a == line
            || b == line
            || !span.start.finite()
            || !span.end.finite()
            || span.start == span.end
            || !safe_factor(k, 1., 1.)
        {
            return None;
        }
        budget = budget.checked_sub(d.text_sources.len().checked_add(3)?)?;
        let next = Reading {
            start: span.start,
            end: span.end,
            k,
        };
        low = low.min(k);
        high = high.max(k);
        if !scales_agree(low, high) {
            return None;
        }
        links.push(i);
        for (id, witness) in [(line, false), (a, true), (b, true)]
            .into_iter()
            .chain(d.text_sources.iter().map(|id| (id.as_str(), false)))
        {
            if id.is_empty() {
                return None;
            }
            // Do not overwrite conflicting measurements on the same line or
            // count one label twice. A common witness alone permits different
            // lengths but never supplies a second independent vote.
            let (j, prior_witness) = *first_use.entry(id).or_insert((i, witness));
            if i != j {
                if !(witness && prior_witness) && !next.consistent(readings[j]) {
                    return None;
                }
                join(&mut links, i, j);
            }
        }
        for (j, &other) in readings.iter().enumerate() {
            if next.same(other, 1.5) {
                if next.same(other, 1e-8) && !next.consistent(other) {
                    return None;
                }
                join(&mut links, i, j);
            }
        }
        readings.push(next);
    }
    let mut ranges = BTreeMap::new();
    for (i, r) in readings.iter().enumerate() {
        let (lo, hi) = ranges.entry(root(&mut links, i)).or_insert((r.k, r.k));
        *lo = lo.min(r.k);
        *hi = hi.max(r.k);
    }
    if ranges.len() < 2 {
        return None;
    }
    // One vote per family. Repainting any measurement never changes a
    // family's range, and the median resists a single atypical family.
    let mut values: Vec<_> = ranges.into_values().map(|(a, b)| a.midpoint(b)).collect();
    values.sort_by(f64::total_cmp);
    let median = values[(values.len() - 1) / 2].midpoint(values[values.len() / 2]);
    let mut ids: BTreeSet<_> = first_use.into_keys().collect();
    let mut printed = None;
    for p in ink {
        let Shape::Text { value, .. } = &p.shape else {
            continue;
        };
        if let Some(k) = caption(value).ok()? {
            if !scales_agree(low, k) || !scales_agree(high, k) || printed.is_some_and(|v| v != k) {
                return None;
            }
            printed = Some(k);
            ids.insert(&p.id);
        }
    }
    Some((
        printed.unwrap_or(median),
        ids.into_iter().map(str::to_owned).collect(),
    ))
}

// Only a fresh, independent set of fully marked native measurements earns
// the tighter warning. The scale-aware matcher may have filtered exactly
// those lines, so do not use the manual projection as its own reference.
fn marked_override_conflict(page: &Page, k: f64) -> bool {
    let mut marked = PageSemantics::default();
    super::bind_native_dimensions(page.number, &page.primitives, &mut marked.dimensions);
    let Some((reference, _)) = super::dimensions(&page.primitives, &marked) else {
        return false;
    };
    (k - reference).abs() > reference * (0.005 + f64::EPSILON)
}

pub(crate) fn check_override(
    page: &Page,
    s: &PageSemantics,
    units: Option<f64>,
    explicit: bool,
    warnings: &mut Vec<String>,
    walls: &[Wall],
) -> Result<(), String> {
    let Some(k) = units else { return Ok(()) };
    if !safe_factor(k, page.width, page.height)
        || s.dimensions.iter().any(|d| {
            d.calibrated_length_mm
                .is_some_and(|n| !n.is_finite() || n <= 0.)
                || d.calibration_relative_error.is_some_and(|n| !n.is_finite())
        })
        || s.grid_bays
            .iter()
            .any(|b| b.distance_mm.is_some_and(|n| !n.is_finite() || n <= 0.))
    {
        return Err("Calibration cannot be represented safely for lengths and areas.".into());
    }
    if !explicit {
        return Ok(());
    }
    if page.units_to_mm.is_some_and(|v| !scales_agree(k, v)) {
        warnings.push("Explicit override conflicts with declared input model units.".into());
    }
    if page.units_to_mm.is_none() && page.primitives.iter().any(|p|{
        matches!(&p.shape,Shape::Text{value,..} if caption(value).is_err() || matches!(caption(value), Ok(Some(r)) if !scales_agree(r,k)))
    }) {
        warnings.push("Explicit override has conflicting or malformed printed scale evidence.".into());
    }
    let conflict = |d: &crate::semantics::Dimension| {
        matches!(
            d.evidence,
            DimensionEvidence::TwoFiniteWitnesses | DimensionEvidence::NativeDxfEntity
        ) && d.observed_mm_per_unit.is_some_and(|v| !scales_agree(v, k))
    };
    if s.dimensions.iter().any(conflict) {
        warnings.push("Explicit override conflicts with measured dimensions.".into());
    } else if page
        .primitives
        .iter()
        .any(|p| matches!(p.shape, Shape::Text { .. }))
    {
        // The scale-aware matcher can reject a segment precisely because the
        // override is wrong. Also compare against the unscaled observation.
        match crate::semantics::unscaled_dimensions(
            page.number,
            page.units_to_mm,
            &page.primitives,
            walls,
        ) {
            Ok(mut dims) => {
                // Use the same endpoint evidence as automatic calibration for
                // the warning only. Keep the explicit scale and its projection.
                if page.units_to_mm.is_none() {
                    super::bind_native_dimensions(page.number, &page.primitives, &mut dims);
                }
                if dims.iter().any(conflict)
                    || (page.units_to_mm.is_none()
                        && s.diagnostics.is_empty()
                        && marked_override_conflict(page, k))
                {
                    warnings.push("Explicit override conflicts with measured dimensions.".into())
                }
            }
            Err(()) => warnings.push(
                "Explicit override could not be cross-checked against unambiguous dimensions."
                    .into(),
            ),
        }
    }
    Ok(())
}
