//! Read *linear* measurements independently of the floor areas being checked.
//! The general dimension matcher may attach text to nearby cabinetry. Require
//! both the witness and the architectural slash at each end of the same solid
//! baseline on the numeric text's own dimension layer.
use super::{LayerKind, MAX_WORK, PageScan, Point, Primitive, Shape};
use crate::input::raster::PdfRoute;

fn dimension_layer(p: &Primitive) -> bool {
    let Some(layer) = &p.layer else { return false };
    if layer.len() > 256 || p.id.len() > 256 || p.id.contains(":clip:") {
        return false;
    }
    match p.layer_kind() {
        LayerKind::Dimension => true,
        LayerKind::Unknown => layer
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| matches!(w, "målsetting" | "målsetning" | "dimensions" | "bemaßung")),
        _ => false,
    }
}

// Whole millimetres. Never silently concatenate two unrelated numbers.
fn millimetres(text: &str) -> Option<u32> {
    if text.len() > 24 {
        return None;
    }
    let mut parts = text.trim().split([' ', '\u{a0}', '\u{202f}']);
    let head = parts.next()?;
    if head.starts_with('0') || !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value = head.parse::<u32>().ok()?;
    for group in parts {
        if head.len() > 3 || group.len() != 3 || !group.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        value = value.checked_mul(1000)?.checked_add(group.parse().ok()?)?;
    }
    Some(value)
}

#[derive(Clone, Copy)]
struct Stroke<'a> {
    id: &'a str,
    layer: &'a str,
    a: Point,
    b: Point,
    pen: f64,
}

fn station<'a>(
    lines: &[Stroke<'a>],
    base: Stroke<'_>,
    at: Point,
    axis: Point,
    height: f64,
) -> Option<[&'a str; 2]> {
    let mut witness = None;
    let mut tick = None;
    let eps = base.pen * 0.1;
    for l in lines {
        if l.layer != base.layer || (l.pen - base.pen).abs() > eps {
            continue;
        }
        let (a, b) = (l.a - at, l.b - at);
        let (u, v) = (a.cross(axis), b.cross(axis));
        // Endpoints of a box are one-sided. Genuine witnesses straddle the
        // baseline, with a short diagonal stroke centred on the intersection.
        if u.min(v) > -0.1 * height || u.max(v) < 0.1 * height {
            continue;
        }
        let (x, y) = (a.dot(axis), b.dot(axis));
        if x.abs().max(y.abs()) <= eps {
            if witness.replace(l.id).is_some() {
                return None;
            }
        } else if (x + y).abs() <= eps
            && (u + v).abs() <= eps
            && (x.abs() - u.abs()).abs() <= eps
            && x.abs() <= height
            && tick.replace(l.id).is_some()
        {
            return None;
        }
    }
    Some([witness?, tick?])
}

pub(super) fn infer(page: &PageScan) -> Option<(f64, Vec<&str>, usize)> {
    if page.pdf_input.as_ref()?.route == PdfRoute::Raster {
        return None;
    }
    let mut lines = Vec::new();
    let mut labels = Vec::new();
    let prefix = format!("pdf:p{}:", page.page_number);
    for p in &page.primitives {
        let Some(source) = p.id.strip_prefix(&prefix) else {
            continue;
        };
        if !dimension_layer(p) {
            continue;
        }
        let layer = p.layer.as_deref()?;
        match &p.shape {
            Shape::Line { start, end }
                if source.starts_with("path:") && start.finite() && end.finite() =>
            {
                if let Some(pen) = p.stroke_width.filter(|w| w.is_finite() && *w > 0.) {
                    lines.push(Stroke {
                        id: &p.id,
                        layer,
                        a: *start,
                        b: *end,
                        pen,
                    });
                }
            }
            Shape::Text { at, value, height }
                if source.starts_with("text:")
                    && at.finite()
                    && height.is_finite()
                    && *height > 0. =>
            {
                if let Some(mm) = millimetres(value) {
                    labels.push((p.id.as_str(), layer, *at, *height, mm));
                }
            }
            _ => {}
        }
    }
    let mut budget = MAX_WORK.checked_sub(labels.len().checked_mul(lines.len())?)?;
    let mut evidence = [Vec::new(), Vec::new()];
    let mut ratio = None;
    for (id, layer, at, h, mm) in labels {
        let mut matched = false;
        for &line in &lines {
            if line.layer != layer || line.pen > 0.1 * h {
                continue;
            }
            let d = line.b - line.a;
            let vertical = d.x.abs() < d.y.abs();
            let axis = if vertical {
                Point::new(0., -1.)
            } else {
                Point::new(1., 0.)
            };
            let len = d.dot(axis).abs();
            let offset = (line.a + line.b) * 0.5 - at;
            // Text starts near the centre, above a horizontal dimension or
            // to the left of a bottom-to-top vertical dimension. Short and
            // displaced callouts cannot safely establish a drawing scale.
            if len < 4. * h
                || d.cross(axis).abs() > line.pen * 0.1
                || !(0.05..=0.5).contains(&(axis.cross(offset) / h))
                || !(0.3..=2.).contains(&(axis.dot(offset) / h))
            {
                continue;
            }
            budget = budget.checked_sub(2 * lines.len())?;
            let Some([a, b]) = station(&lines, line, line.a, axis, h) else {
                continue;
            };
            let Some([c, d]) = station(&lines, line, line.b, axis, h) else {
                continue;
            };
            // PDF points at a single nominal 1:N. Check every match against
            // integer-mm rounding before selecting a bounded set of receipts.
            let n = (f64::from(mm) * 72. / (25.4 * len)).round();
            if matched
                || !(1.0..=10000.).contains(&n)
                || ratio.is_some_and(|r| r != n)
                || (n * 25.4 / 72. * len - f64::from(mm)).abs() > 0.5001
            {
                return None;
            }
            ratio = Some(n);
            matched = true;
            evidence[vertical as usize].push((mm, [id, line.id, a, b, c, d]));
        }
    }
    let mut ids = Vec::new();
    for mut axis in evidence {
        // Repeated copies of the same length cannot create a consensus.
        axis.sort_by_key(|r| std::cmp::Reverse(r.0));
        axis.dedup_by_key(|r| r.0);
        if axis.len() < 2 {
            return None;
        }
        for (_, proof) in axis.into_iter().take(10) {
            ids.extend(proof);
        }
    }
    let count = ids.len() / 6;
    (count >= 6).then_some((ratio? * 25.4 / 72., ids, count))
}
