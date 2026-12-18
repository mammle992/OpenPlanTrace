//! A zone wash can support a family of pen axes if each side is traced
//! and two opposing strokes continue past it. The original line is only
//! a layout reference. Its visible fragments are the sole stock authority.
use super::*;

pub(super) fn proof<'a>(rect: [Point; 4], lines: &[Line<'a>], width: f64) -> Option<[&'a str; 4]> {
    let eps = width * 0.002;
    let mut stems = [false; 4];
    let mut ids = [""; 4];
    for i in 0..4 {
        let a = rect[i];
        let b = rect[(i + 1) % 4];
        let u = (b - a).unit();
        let len = a.distance(b);
        if len < 20. * width {
            return None;
        }
        let mut candidates = lines.iter().filter_map(|s| {
            if u.cross(s.a - a).abs().max(u.cross(s.b - a).abs()) > eps {
                return None;
            }
            let (x, y) = ((s.a - a).dot(u), (s.b - a).dot(u));
            (x.min(y) <= eps && x.max(y) >= len - eps).then_some((s.id, x.min(y), x.max(y)))
        });
        let (id, lo, hi) = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        stems[i] = lo < -10. * width || hi > len + 10. * width;
        ids[i] = id;
    }
    // Exclude simple painted rectangles and closed furniture outlines.
    ((stems[0] && stems[2]) || (stems[1] && stems[3])).then_some(ids)
}

pub(super) fn runs<'a>(page: &'a PageScan, lines: &[Line<'a>]) -> Vec<Body<'a>> {
    let Some(visibility) = &page.finish_visibility else {
        return vec![];
    };
    let samples = &visibility.broad_strokes;
    if samples.len() < 4 || samples.len() > 512 {
        return vec![];
    }
    let mut widths = std::collections::HashMap::new();
    for s in samples {
        if !s.width.is_finite() || s.width <= 0. || s.start.distance(s.end) < s.width * 2. - 1e-8 {
            return vec![];
        }
        if widths
            .insert(s.source_id.as_str(), s.width)
            .is_some_and(|w| w != s.width)
        {
            return vec![];
        }
    }
    let axes: Vec<_> = lines
        .iter()
        .copied()
        .filter(|l| widths.contains_key(l.id))
        .collect();
    if axes.len() < 4 || axes.len().saturating_mul(page.primitives.len()) > LIMIT {
        return vec![];
    }
    let mut selected = std::collections::HashMap::new();
    for shape in &page.primitives {
        if shape.layer.is_some()
            || shape.layer_category_override.is_some()
            || !shape.id.starts_with("pdf:")
        {
            continue;
        }
        let Some(rect) = painted_rectangle(&shape.shape) else {
            continue;
        };
        // Width is learned from independently visible opposing strokes.
        let Some(width) = axes
            .iter()
            .filter_map(|l| {
                let u = (l.b - l.a).unit();
                let t = widths[l.id];
                (u.cross(rect[0] - l.a).abs() < 0.002 * t
                    && u.cross(rect[1] - l.a).abs() < 0.002 * t)
                    .then_some(t)
            })
            .next()
        else {
            continue;
        };
        let Some(ids) = proof(rect, &axes, width) else {
            continue;
        };
        if ids
            .iter()
            .any(|id| (widths[id] - width).abs() > width * 0.001)
        {
            continue;
        }
        for id in ids {
            let set = selected.entry(id).or_insert_with(BTreeSet::new);
            set.insert(shape.id.as_str());
            set.extend(ids);
        }
    }
    samples
        .iter()
        .filter_map(|s| {
            let id = s.source_id.as_str();
            let support = selected.get(id)?.clone();
            if s.start.distance(s.end) < 6. * s.width
                && samples
                    .iter()
                    .filter(|r| r.source_id == s.source_id)
                    .count()
                    < 4
            {
                return None;
            }
            Some(Body {
                a: s.start,
                b: s.end,
                t: s.width,
                sources: vec![id],
                support,
                kind: BodyEvidence::ExplicitCenterline,
            })
        })
        .collect()
}
