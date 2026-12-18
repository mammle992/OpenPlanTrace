//! Bounded visibility receipts for native dark section fills and broad pens.
//! A later cover invalidates a whole-fill receipt. A partial stroke or a
//! cap-trimmed fill can survive only outside the full projected cover.
use super::*;
use crate::placement::dark_stock::{envelope, structural_layer, visible_shape};

const LIMIT: usize = 4096;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibleStroke {
    pub source_id: String,
    pub start: Point,
    pub end: Point,
    pub width: f64,
}
impl VisibleStroke {
    pub(crate) fn footprint(&self) -> [Point; 4] {
        let d = (self.end - self.start).unit();
        let n = Point::new(-d.y, d.x) * (self.width * 0.5);
        [self.start + n, self.end + n, self.end - n, self.start - n]
    }
}

impl PaintHistory {
    pub(crate) fn record_dark(&mut self, id: &str, order: u64, rect: [Point; 4]) {
        if self.dark.len() <= LIMIT {
            self.dark.push((id.into(), order, rect));
        }
    }
    pub(crate) fn record_layerless_dark(&mut self, id: &str, order: u64, rect: [Point; 4]) {
        if self.layerless_dark.len() <= LIMIT {
            self.layerless_dark.push((id.into(), order, rect));
        }
    }
    pub(crate) fn record_broad(&mut self, stroke: VisibleStroke, order: u64) {
        if self.broad.len() <= LIMIT {
            self.broad.push((stroke, order));
        }
    }
    fn budget(&self, n: usize) -> Option<usize> {
        if n > LIMIT || self.exhausted {
            return None;
        }
        MAX_WORK.checked_sub(self.events.len().saturating_mul(n))
    }
    /// The new optional sources must never spend the original wall layer's
    /// budget. Drop a whole optional batch rather than accepting its prefix.
    pub(super) fn certify_dark(&self, out: &mut FinishVisibility) {
        for stock in [&self.dark, &self.layerless_dark] {
            if stock.is_empty()
                || stock.len() + out.dark_stock_ids.len() + out.dark_stock_remainders.len() > LIMIT
            {
                continue;
            }
            let Some(visible) = self.visible_dark(stock) else {
                continue;
            };
            if visible.len() < stock.len() {
                out.dark_stock_remainders
                    .extend(self.trimmed_dark(stock, &visible).unwrap_or_default());
            }
            out.dark_stock_ids.extend(visible);
        }
        out.dark_stock_ids.sort_unstable();
        out.dark_stock_remainders
            .sort_unstable_by(|a, b| a.source_id.cmp(&b.source_id));
    }
    fn visible_dark(&self, stock: &[(String, u64, [Point; 4])]) -> Option<Vec<String>> {
        let mut work = self.budget(stock.len())?;
        let mut ids = vec![];
        'body: for (id, order, rect) in stock {
            let bounds = bbox(rect)?;
            for event in &self.events {
                if event.order > *order
                    && overlaps(bounds, event.bounds)
                    && event_hits(rect, event, &mut work).ok()?
                {
                    continue 'body;
                }
            }
            ids.push(id.clone());
        }
        ids.sort_unstable();
        Some(ids)
    }
    // Only a cap mask touching the original end may shorten a body. Project
    // the ENTIRE clipped bounds of the later paint, even for oblique paths.
    // A cut in the middle must never be treated as a continuous rectangle.
    fn trimmed_dark(
        &self,
        stock: &[(String, u64, [Point; 4])],
        visible: &[String],
    ) -> Option<Vec<VisibleStroke>> {
        let mut work = self.budget(stock.len() - visible.len())?;
        let mut trimmed = vec![];
        'body: for (id, order, rect) in stock {
            if visible.binary_search(id).is_ok() || !valid_rectangle(rect) {
                continue;
            }
            let Some((a, b, width)) = stock_axis(*rect) else {
                continue;
            };
            let bounds = bbox(rect)?;
            let vertical = a.x == b.x;
            let origin = if vertical { a.y } else { a.x };
            let length = a.distance(b);
            let mut lo = 0_f64;
            let mut hi = length;
            for e in &self.events {
                if e.order <= *order
                    || !overlaps(bounds, e.bounds)
                    || !event_hits(rect, e, &mut work).ok()?
                {
                    continue;
                }
                let [x, y, u, v] = e.bounds;
                let (p, q) = if vertical {
                    (y - origin, v - origin)
                } else {
                    (x - origin, u - origin)
                };
                if p <= 0. && q <= width {
                    lo = lo.max(q);
                } else if q >= length && p >= length - width {
                    hi = hi.min(p);
                } else {
                    continue 'body;
                }
            }
            if hi - lo >= 3. * width && (lo > 0. || hi < length) {
                let d = if vertical {
                    Point::new(0., 1.)
                } else {
                    Point::new(1., 0.)
                };
                trimmed.push(VisibleStroke {
                    source_id: id.clone(),
                    start: a + d * lo,
                    end: a + d * hi,
                    width,
                });
            }
        }
        Some(trimmed)
    }
    pub(super) fn visible_broad(&self) -> Option<Vec<VisibleStroke>> {
        let mut work = self.budget(self.broad.len())?;
        let mut fragments = vec![];
        for (s, order) in &self.broad {
            let rect = s.footprint();
            let bounds = bbox(&rect)?;
            let length = s.start.distance(s.end);
            let d = (s.end - s.start).unit();
            let mut cuts = vec![];
            for e in &self.events {
                if e.order > *order
                    && overlaps(bounds, e.bounds)
                    && event_hits(&rect, e, &mut work).ok()?
                {
                    let [x, y, u, v] = e.bounds;
                    let a = (Point::new(x, y) - s.start).dot(d);
                    let b = (Point::new(u, v) - s.start).dot(d);
                    cuts.push((a.min(b).max(0.), a.max(b).min(length)));
                }
            }
            cuts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut lo = 0_f64;
            let mut runs = vec![];
            for (hi, exit) in cuts.into_iter().chain([(length, length)]) {
                if hi - lo >= 2. * s.width {
                    runs.push((lo, hi));
                }
                lo = lo.max(exit);
            }
            // Three separate clearings in one long structural pen can leave
            // narrow piers. Preserve their exact faces, never the removed ink.
            let min = if runs.len() >= 4 { 2. } else { 6. };
            for (a, b) in runs {
                if b - a < min * s.width {
                    continue;
                }
                if fragments.len() >= LIMIT {
                    return None;
                }
                fragments.push(VisibleStroke {
                    start: s.start + d * a,
                    end: s.start + d * b,
                    ..s.clone()
                });
            }
        }
        fragments.sort_by(|a, b| a.source_id.cmp(&b.source_id));
        Some(fragments)
    }

    /// Keep the complete projected cover of any possible erasure. An opaque
    /// native black mark crossing a black pen cannot lighten it. Track the
    /// entire intersection so a small query hidden inside that mark still
    /// fails, and never bridge broad overpaint or unknown graphics.
    pub(super) fn visible_local(&self) -> Option<Vec<crate::input::local_pen::Evidence>> {
        use crate::input::local_pen::{Evidence, overlap};
        let mut work = self.budget(self.local.len())?;
        if self.local_covers.len() > LIMIT {
            return None;
        }
        work = work.checked_sub(self.local_covers.len().saturating_mul(self.local.len()))?;
        let mut out: Vec<Evidence> = vec![];
        let mut first = 0;
        for s in &self.local {
            let Some(order) = self.orders.get(&s.source_id) else {
                continue;
            };
            let rect = s.footprint();
            if !valid_rectangle(&rect) {
                continue;
            }
            let bounds = bbox(&rect)?;
            let length = s.start.distance(s.end);
            let d = (s.end - s.start).unit();
            let mut cuts = vec![];
            let mut marks = vec![];
            let project = |[x, y, u, v]: [f64; 4]| {
                // A near-axial PDF rail may slope either way. Project all four
                // corners, including the negative-slope extrema.
                let mut a = length;
                let mut b = 0_f64;
                for p in [
                    Point::new(x, y),
                    Point::new(u, y),
                    Point::new(x, v),
                    Point::new(u, v),
                ] {
                    let station = (p - s.start).dot(d);
                    a = a.min(station);
                    b = b.max(station);
                }
                [a.max(0.), b.min(length)]
            };
            for &(later, cover) in &self.local_covers {
                if later > *order && overlaps(bounds, cover) {
                    cuts.push(project(cover));
                }
            }
            for (i, e) in self.events.iter().enumerate() {
                if e.order <= *order
                    || !overlaps(bounds, e.bounds)
                    || !event_hits(&rect, e, &mut work).ok()?
                {
                    continue;
                }
                if let Some(clip) = self.local_text_clips.get(&i) {
                    if self.local_overlay == Some(i) {
                        continue;
                    }
                    // The nested form can be oblique. Its full bounding box
                    // can cover the entire sheet while its true clip cannot.
                    work = work.checked_sub(clip.len() * (clip.len() + 4))?;
                    let q = clip_polygon(rect.to_vec(), clip);
                    if !q.is_empty() {
                        let mut a = length;
                        let mut b = 0_f64;
                        for p in q {
                            let station = (p - s.start).dot(d);
                            a = a.min(station);
                            b = b.max(station);
                        }
                        if b > a {
                            cuts.push([a.max(0.), b.min(length)])
                        }
                    }
                    continue;
                }
                let inside_pen = |p: &Point| {
                    let r = *p - s.start;
                    (0.0..=length).contains(&r.dot(d)) && r.cross(d).abs() <= s.width * 0.5
                };
                if e.neutral_black
                    && e.paths.len() <= 16
                    && e.paths
                        .iter()
                        .all(|p| p.len() == 3 || (p.len() <= 12 && p.iter().all(inside_pen)))
                {
                    for path in &e.paths {
                        let q = clip_polygon(path.clone(), &rect);
                        if q.len() < 3 {
                            continue;
                        }
                        let mut a = length;
                        let mut b = 0_f64;
                        for p in q {
                            let station = (p - s.start).dot(d);
                            a = a.min(station);
                            b = b.max(station);
                        }
                        if b > a {
                            marks.push([a.max(0.), b.min(length)])
                        }
                    }
                } else {
                    cuts.push(project(e.bounds));
                }
            }
            marks.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
            let mut merged: Vec<[f64; 2]> = vec![];
            for [a, b] in marks {
                if let Some(last) = merged.last_mut()
                    && a <= last[1]
                {
                    last[1] = last[1].max(b);
                } else {
                    merged.push([a, b]);
                }
            }
            if merged.len() > 32 {
                continue;
            }
            merged.retain(|&[a, b]| {
                if b - a >= 16. * s.width {
                    cuts.push([a, b]);
                    false
                } else {
                    true
                }
            });
            if out.last().is_none_or(|e| e.pen.source_id != s.source_id) {
                first = out.len()
            }
            cuts.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
            let mut lo = 0_f64;
            for [hi, exit] in cuts.into_iter().chain([[length, length]]) {
                if hi - lo > 4. * s.width {
                    let pen = VisibleStroke {
                        start: s.start + d * lo,
                        end: s.start + d * hi,
                        ..s.clone()
                    };
                    let actual = pen.start.distance(pen.end);
                    if out.len() >= LIMIT || out.len() - first >= 64 {
                        return None;
                    }
                    if actual > 4. * s.width && !out[first..].iter().any(|e| overlap(&e.pen, &pen))
                    {
                        let marks = merged
                            .iter()
                            .filter_map(|&[a, b]| {
                                let (a, b) = ((a - lo).max(0.), (b - lo).min(actual));
                                (b > a).then_some([a, b])
                            })
                            .collect();
                        out.push(Evidence { pen, marks });
                    }
                }
                lo = lo.max(exit);
            }
        }
        out.sort_by(|a, b| a.pen.source_id.cmp(&b.pen.source_id));
        Some(out)
    }
}

fn stock_axis([a, b, c, d]: [Point; 4]) -> Option<(Point, Point, f64)> {
    let w = c.x - a.x;
    let h = c.y - a.y;
    if w.min(h) <= 0. || w.max(h) < 3. * w.min(h) {
        return None;
    }
    Some(if h > w {
        ((a + b) * 0.5, (c + d) * 0.5, w)
    } else {
        ((a + d) * 0.5, (b + c) * 0.5, h)
    })
}
pub(super) fn validate_stock(
    v: &FinishVisibility,
    page: u32,
    sources: &HashMap<&str, &crate::model::Primitive>,
) -> Result<(), String> {
    if v.dark_stock_ids.is_empty()
        && v.dark_stock_remainders.is_empty()
        && v.broad_strokes.is_empty()
    {
        return Ok(());
    }
    if v.status != VisibilityStatus::Available
        || v.dark_stock_ids
            .len()
            .saturating_add(v.dark_stock_remainders.len())
            > LIMIT
        || v.dark_stock_remainders
            .windows(2)
            .any(|p| p[0].source_id >= p[1].source_id)
        || v.broad_strokes.len() > LIMIT
        || v.dark_stock_ids.windows(2).any(|p| p[0] >= p[1])
        || v.broad_strokes
            .windows(2)
            .any(|p| p[0].source_id > p[1].source_id)
    {
        return Err("invalid native stock receipt inventory".into());
    }
    let source = |id: &str| {
        sources
            .get(id)
            .copied()
            .filter(|_| pdf_source_order(id, page).is_some() && !id.contains(":clip:"))
            .ok_or("unknown native stock primitive")
    };
    for id in &v.dark_stock_ids {
        let p = source(id)?;
        if !p.layer.as_deref().is_none_or(structural_layer)
            || !matches!(&p.shape,Shape::Polyline{points,closed:true,filled:true} if visible_shape(points).is_some())
        {
            return Err("invalid native dark fill".into());
        }
    }
    for s in &v.dark_stock_remainders {
        let p = source(&s.source_id)?;
        let Shape::Polyline {
            points,
            closed: true,
            filled: true,
        } = &p.shape
        else {
            return Err("missing dark stock remainder body".into());
        };
        let rect = envelope(points).ok_or("invalid dark stock remainder outline")?;
        let (a, b, width) = stock_axis(rect).ok_or("invalid dark stock remainder dimensions")?;
        let eps = epsilon(&rect);
        let d = (b - a).unit();
        let lo = (s.start - a).dot(d);
        let hi = (b - s.end).dot(d);
        if !p.layer.as_deref().is_none_or(structural_layer)
            || v.dark_stock_ids.binary_search(&s.source_id).is_ok()
            || s.width != width
            || !s.start.finite()
            || !s.end.finite()
            || lo < -eps
            || hi < -eps
            || lo.max(hi) > width + eps
            || lo.max(hi) <= 0.
            || a.distance(b) - lo - hi + eps < 3. * width
            || s.start.distance(a + d * lo) > eps
            || s.end.distance(b - d * hi) > eps
        {
            return Err("invalid visible dark stock remainder".into());
        }
    }
    let mut prev = None;
    let mut counts = HashMap::new();
    for s in &v.broad_strokes {
        *counts.entry(s.source_id.as_str()).or_insert(0usize) += 1;
    }
    for s in &v.broad_strokes {
        let p = source(&s.source_id)?;
        let Shape::Line { start, end } = p.shape else {
            return Err("missing broad pen source".into());
        };
        let axis = (end - start).unit();
        let a = (s.start - start).dot(axis);
        let b = (s.end - start).dot(axis);
        let eps = epsilon(&[start, end]);
        let minimum = if counts[s.source_id.as_str()] >= 4 {
            2.
        } else {
            6.
        };
        if p.layer.is_some()
            || (start.x != end.x && start.y != end.y)
            || !s.width.is_finite()
            || s.width < 2.
            || !s.start.finite()
            || !s.end.finite()
            || a < -eps
            || b > end.distance(start) + eps
            || b - a + eps < minimum * s.width
            || s.start.distance(start + axis * a) > eps
            || s.end.distance(start + axis * b) > eps
            || prev.is_some_and(|(id, hi, width)| {
                id == s.source_id.as_str() && (a <= hi || s.width != width)
            })
        {
            return Err("invalid visible broad pen fragment".into());
        }
        prev = Some((s.source_id.as_str(), b, s.width));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_fill_caps_are_bounded_and_bound_to_the_source() {
        let p = Point::new;
        let id = "pdf:p1:path:2:subpath:1";
        let rect = [p(0., 0.), p(40., 0.), p(40., 2.), p(0., 2.)];
        let mut history = PaintHistory::default();
        history.record_layerless_dark(id, 4, rect);
        history.record_bounds(3, p(10., 0.), p(12., 1.));
        history.record_bounds(7, p(-2., 0.), p(0.25, 1.));
        history.record_bounds(8, p(39., 1.), p(42., 2.));
        let result = history.clone().certify_with_optional(1, vec![], vec![]);
        assert!(result.dark_stock_ids.is_empty());
        let span = &result.dark_stock_remainders[0];
        assert_eq!([span.start, span.end], [p(0.25, 1.), p(39., 1.)]);
        let primitive = crate::model::Primitive {
            id: id.to_owned(),
            layer: None,
            layer_category_override: None,
            stroke_width: None,
            shape: Shape::Polyline {
                points: rect.to_vec(),
                filled: true,
                closed: true,
            },
        };
        let sources = HashMap::from([(id, &primitive)]);
        assert!(validate_stock(&result, 1, &sources).is_ok());
        for mutate in [0, 1, 2, 3] {
            let mut invalid = result.clone();
            match mutate {
                0 => invalid.dark_stock_remainders[0].end.y += 1.,
                1 => invalid.dark_stock_remainders[0].start.x = -0.1,
                2 => invalid.dark_stock_remainders[0].width = 1.,
                _ => invalid.dark_stock_ids.push(id.to_string()),
            }
            assert!(validate_stock(&invalid, 1, &sources).is_err());
        }
        history.record_bounds(9, p(24., 0.), p(24.001, 2.));
        assert!(
            history
                .certify_with_optional(1, vec![], vec![])
                .dark_stock_remainders
                .is_empty()
        );
    }
    #[test]
    fn optional_layerless_stock_cannot_exhaust_the_structural_batch() {
        let p = Point::new;
        let rect = [p(0., 0.), p(40., 0.), p(40., 2.), p(0., 2.)];
        let mut history = PaintHistory::default();
        for i in 0..LIMIT {
            history.record_layerless_dark(&format!("optional:{i}"), 2, rect);
        }
        history.record_dark("structural", 4, rect);
        let result = history.certify_with_optional(1, vec![], vec![]);
        assert_eq!(result.dark_stock_ids, ["structural"]);
    }

    #[test]
    fn narrow_pier_requires_three_separate_clearings() {
        let mut h = PaintHistory::default();
        h.record_broad(
            VisibleStroke {
                source_id: "pen".into(),
                start: Point::new(0., 0.),
                end: Point::new(140., 0.),
                width: 4.,
            },
            2,
        );
        for x in [30., 50.] {
            h.record_bounds(4, Point::new(x, -5.), Point::new(x + 10., 5.));
        }
        assert_eq!(h.visible_broad().unwrap().len(), 2);
        h.record_bounds(6, Point::new(90., -5.), Point::new(100., 5.));
        let runs = h.visible_broad().unwrap();
        assert_eq!(runs.len(), 4);
        assert_eq!((runs[1].start.x, runs[1].end.x), (40., 50.));
    }
    #[test]
    fn later_paint_splits_pen_and_invalidates_coincident_fill() {
        for reverse in [true, false] {
            let mut h = PaintHistory::default();
            let (a, b) = if reverse { (100., 0.) } else { (0., 100.) };
            let line = VisibleStroke {
                source_id: "pen".into(),
                start: Point::new(a, 10.),
                end: Point::new(b, 10.),
                width: 4.,
            };
            h.record_dark("fill", 2, line.footprint());
            h.record_broad(line, 2);
            h.record_bounds(1, Point::new(1., 5.), Point::new(90., 15.));
            h.record_bounds(3, Point::new(40., 5.), Point::new(60., 15.));
            h.record_bounds(4, Point::new(55., 5.), Point::new(65., 15.));
            assert!(h.visible_dark(&h.dark).unwrap().is_empty());
            let parts = h.visible_broad().unwrap();
            assert_eq!(parts.len(), 2);
            assert_eq!(parts[0].end.x, if reverse { 65. } else { 40. });
            assert_eq!(parts[1].start.x, if reverse { 40. } else { 65. });
        }
    }
}
