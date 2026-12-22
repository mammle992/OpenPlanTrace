//! Additional v76 proofs. A margin image is harmless only when wholly outside
//! the envelope of all authored ink. An inset is independent only across an
//! empty strip through the complete page, not a gap between candidate axes.
use super::{FacePair, PdfInput, Point, Primitive, Shape};

#[derive(Clone, Copy)]
struct Footprint {
    lo: [f64; 2],
    hi: [f64; 2],
}
impl Footprint {
    fn empty() -> Self {
        Self {
            lo: [f64::INFINITY; 2],
            hi: [f64::NEG_INFINITY; 2],
        }
    }
    fn include(&mut self, p: Point, pad: f64) -> Option<()> {
        if !p.finite() || !pad.is_finite() || pad < 0. {
            return None;
        }
        for (i, v) in [p.x, p.y].into_iter().enumerate() {
            self.lo[i] = self.lo[i].min(v - pad);
            self.hi[i] = self.hi[i].max(v + pad);
        }
        Some(())
    }

    // Keep masks and untrusted strokes in the interference test. No need
    // to resolve their paint order when separation is strict either way.
    fn add(&mut self, p: &Primitive) -> Option<()> {
        let pad = p.stroke_width.unwrap_or_default();
        if p.id.contains(":clip:") || p.id.starts_with("raster:") {
            return None;
        }
        match &p.shape {
            Shape::Line { start, end } => {
                self.include(*start, pad)?;
                self.include(*end, pad)
            }
            Shape::Polyline { points, .. } if !points.is_empty() => {
                for &q in points {
                    self.include(q, pad)?;
                }
                Some(())
            }
            Shape::Arc { center, radius, .. } => self.include(*center, radius + pad),
            Shape::Image { min, max } => {
                self.include(*min, pad)?;
                self.include(*max, pad)
            }
            Shape::Text { at, value, height } if *height > 0. => {
                // No assumption about text orientation. Enclose the whole
                // label in both directions rather than using its anchor.
                self.include(*at, 2. * height * (1. + value.len() as f64))
            }
            _ => None,
        }
    }
}

pub(super) fn disjoint_image(
    pdf: &PdfInput,
    ink: &[Primitive],
    width: f64,
    height: f64,
) -> Result<(), &'static str> {
    // Same small-image budget as the importer. Even a small thumbnail
    // cannot qualify if there is a separate pixel-derived observation.
    let [id] = pdf.source_image_ids.as_slice() else {
        return Err("multiple_or_unknown_images");
    };
    if pdf.analysis_revision != 2
        || !(0.0..0.025).contains(&pdf.image_coverage)
        || pdf.image_coverage == 0.
        || !(width > 0. && height > 0.)
    {
        return Err("mixed_image_coverage");
    }
    if !pdf.raster_course_receipts.is_empty()
        || !pdf.raster_face_continuations.is_empty()
        || !pdf.raster_hinged_doors.is_empty()
        || !pdf.raster_framed_doors.is_empty()
        || !pdf.raster_window_frames.is_empty()
        || !pdf.raster_parallel_strips.is_empty()
        || !pdf.raster_solid_strips.is_empty()
        || !pdf.raster_faint_strips.is_empty()
        || !pdf.raster_outline_strips.is_empty()
        || !pdf.raster_glazing.is_empty()
        || !pdf.pixel_swings.is_empty()
        || !pdf.raster_cased_windows.is_empty()
        || !pdf.raster_jamb_stocks.is_empty()
        || !pdf.raster_narrow_courses.is_empty()
        || !pdf.raster_section_courses.is_empty()
        || !pdf.raster_jamb_returns.is_empty()
        || !pdf.raster_aligned_courses.is_empty()
        || !pdf.raster_corner_courses.is_empty()
        || !pdf.raster_transverse_courses.is_empty()
        || !pdf.raster_interrupted_courses.is_empty()
    {
        return Err("mixed_pixel_evidence");
    }
    let mut native = Footprint::empty();
    let mut image = None;
    for p in ink {
        if let Shape::Image { min, max } = p.shape {
            if &p.id != id
                || p.id.contains(":clip:")
                || image.replace((min, max)).is_some()
                || !(min.x >= 0.
                    && min.y >= 0.
                    && min.x < max.x
                    && min.y < max.y
                    && max.x <= width
                    && max.y <= height)
                || (max.x - min.x) * (max.y - min.y) >= 0.025 * width * height
            {
                return Err("unknown_image_footprint");
            }
        } else {
            native.add(p).ok_or("unknown_native_footprint")?;
        }
    }
    let (lo, hi) = image.ok_or("unknown_image_footprint")?;
    if hi.x < native.lo[0] || hi.y < native.lo[1] || lo.x > native.hi[0] || lo.y > native.hi[1] {
        return Ok(());
    }
    Err("image_intersects_drawing")
}

/// A detached comb of repeated linework may have several mutually
/// incompatible face assignments. Only isolate it when an empty strip
/// exceeds twice the largest admissible wall thickness (48 pen widths).
/// The ambiguous side must contain only orthogonal linework. No door
/// symbol can be present there, including a rotor built from short chords.
pub(super) fn plain_detail_separator(ink: &[Primitive], pen: f64) -> Option<(usize, f64, usize)> {
    if ink.len() > 1024 {
        return None;
    }
    let mut bounds = Vec::with_capacity(ink.len());
    for p in ink {
        let mut b = Footprint::empty();
        b.add(p)?;
        bounds.push(b);
    }
    let mut split = None;
    for axis in 0..2 {
        bounds.sort_by(|a, b| a.lo[axis].total_cmp(&b.lo[axis]));
        let mut end = bounds.first()?.hi[axis];
        for b in &bounds[1..] {
            if b.lo[axis] - end > 96. * pen
                && split.replace((axis, (b.lo[axis] + end) * 0.5)).is_some()
            {
                return None;
            }
            end = end.max(b.hi[axis]);
        }
    }
    let (axis, stop) = split?;
    let mut side = None;
    for p in ink {
        if matches!(p.shape, Shape::Line { .. }) {
            continue;
        }
        if !matches!(
            p.shape,
            Shape::Arc { .. }
                | Shape::Polyline {
                    closed: false,
                    filled: false,
                    ..
                }
        ) {
            return None;
        }
        let mut b = Footprint::empty();
        b.add(p)?;
        let k = usize::from(b.lo[axis] > stop);
        if side.replace(k).is_some_and(|v| v != k) {
            return None;
        }
    }
    let plan = side?;
    for p in ink {
        if let Shape::Line { start, end } = p.shape
            && usize::from([start.x, start.y][axis] > stop) != plan
            && (start.x != end.x && start.y != end.y || p.stroke_width.is_none())
        {
            return None;
        }
    }
    Some((axis, stop, plan))
}

// Bounded retry only for spatially separate drawings. Each cluster must
// independently satisfy every original rule against the *full* source ink.
// No truncating lines at an inferred boundary or pairing across a separator.
pub(super) fn separate(ink: &[Primitive], pairs: &[FacePair]) -> Option<Vec<Vec<FacePair>>> {
    if pairs.len() < 8 || pairs.len().saturating_mul(ink.len()) > 1_500_000 {
        return None;
    }
    let mut bounds = Vec::with_capacity(ink.len());
    for p in ink {
        let mut b = Footprint::empty();
        b.add(p)?;
        bounds.push(b);
    }
    let clearance = 2. * pairs.iter().map(|p| p.t).fold(0., f64::max);
    for d in 0..2 {
        bounds.sort_by(|a, b| a.lo[d].total_cmp(&b.lo[d]));
        let mut stops = vec![];
        let mut end = bounds.first()?.hi[d];
        for b in &bounds[1..] {
            if b.lo[d] - end > clearance {
                stops.push((b.lo[d] + end) * 0.5);
            }
            end = end.max(b.hi[d]);
        }
        if stops.is_empty() {
            continue;
        }
        let bucket = |p: Point| stops.partition_point(|s| *s < [p.x, p.y][d]);
        let mut groups = std::collections::BTreeMap::<usize, Vec<FacePair>>::new();
        for p in pairs {
            let k = bucket(p.a);
            if bucket(p.b) != k {
                return None;
            }
            groups.entry(k).or_default().push(*p);
        }
        if groups.len() > 4 {
            return None;
        }
        if groups.len() >= 2 && groups.values().all(|v| v.len() >= 4) {
            return Some(groups.into_values().collect());
        }
    }
    None
}
