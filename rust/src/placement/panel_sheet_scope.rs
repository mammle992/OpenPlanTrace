//! Authorize the dedicated plan-view projection on a signed panel-only sheet.
//! Detached construction sections are context for the sheet, not plan geometry.
use super::authored_panel::Panel;
use crate::model::{LayerKind, Point, Primitive, Shape};

const MAX_CAPTION_TEXTS: usize = 2048;

struct Text<'a> {
    at: Point,
    height: f64,
    value: &'a str,
    kind: LayerKind,
}

#[derive(Clone, Copy)]
struct Bounds {
    low: Point,
    high: Point,
}

impl Bounds {
    fn for_panels(panels: &[Panel]) -> Option<Self> {
        let mut low = Point::new(f64::INFINITY, f64::INFINITY);
        let mut high = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in panels {
            if !p.start.finite()
                || !p.end.finite()
                || !p.thickness.is_finite()
                || p.thickness <= 0.
                || p.source_ids.is_empty()
            {
                return None;
            }
            let axis = (p.end - p.start).unit();
            if axis.norm() < 0.99999 {
                return None;
            }
            let n = Point::new(-axis.y, axis.x) * (p.thickness * 0.5);
            for q in [p.start + n, p.start - n, p.end + n, p.end - n] {
                low = Point::new(low.x.min(q.x), low.y.min(q.y));
                high = Point::new(high.x.max(q.x), high.y.max(q.y));
            }
        }
        (low.finite() && high.finite()).then_some(Self { low, high })
    }

    fn distance(self, p: Point) -> f64 {
        let x = (self.low.x - p.x).max(p.x - self.high.x).max(0.);
        let y = (self.low.y - p.y).max(p.y - self.high.y).max(0.);
        x.hypot(y)
    }

    fn contains_at(self, p: Point) -> bool {
        self.distance(p) == 0.
    }

    fn positive_overlap(self, other: Self) -> bool {
        self.high.x.min(other.high.x) > self.low.x.max(other.low.x)
            && self.high.y.min(other.high.y) > self.low.y.max(other.low.y)
    }

    fn area(self) -> f64 {
        let size = self.high - self.low;
        size.x * size.y
    }
}

fn words(value: &str) -> String {
    value
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn panel_title(title: &str) -> bool {
    matches!(
        title,
        "brystningsplan"
            | "brystnings plantegning"
            | "betongelementplan"
            | "panelplan"
            | "precast panel layout"
            | "precast panel plan"
            | "parapet layout"
            | "parapet plan"
            | "parapet panel plan"
    )
}

fn building_title(title: &str) -> bool {
    matches!(
        title,
        "plantegning" | "etasjeplan" | "situasjonsplan" | "site plan" | "grunnplan" | "takplan"
    ) || title.starts_with("floor plan ")
        || title.ends_with(" floor plan")
        || title == "floor plan"
        || title.ends_with(" etasjeplan")
        || (title.starts_with("plan ") && title.ends_with(" etasje"))
}

fn written_scale(value: &str) -> Option<u32> {
    let compact = value.to_lowercase().split_whitespace().collect::<String>();
    let raw = compact
        .strip_prefix("m=")
        .or_else(|| compact.strip_prefix("scale"))
        .or_else(|| compact.strip_prefix("målestokk"))
        .unwrap_or(&compact);
    let [numerator, denominator] = raw
        .trim_start_matches(['=', ':'])
        .split_once(':')
        .map(|(a, b)| [a, b])?;
    if numerator != "1"
        || denominator.is_empty()
        || !denominator.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    denominator
        .parse()
        .ok()
        .filter(|denom| (1..=5000).contains(denom))
}

fn embedded_caption(value: &str) -> Option<(&str, u32)> {
    let value = value.trim();
    // A PDF may deliver the title and scale as a single text run. Search only
    // short suffixes that start on a word boundary.
    value
        .match_indices(char::is_whitespace)
        .rev()
        .take(6)
        .find_map(|(idx, _)| {
            let name = value[..idx].trim_end();
            let mut suffix = value[idx..].trim();
            if suffix.starts_with('(') && suffix.ends_with(')') {
                suffix = &suffix[1..suffix.len() - 1];
            }
            Some((name, written_scale(suffix)?))
        })
}

fn caption_scale(caption: &Text<'_>, scales: &[(&Text<'_>, u32)]) -> Option<u32> {
    let mut nearby = scales.iter().filter_map(|&(t, scale)| {
        let below = t.at.y - caption.at.y;
        ((0.1 * caption.height..=1.7 * caption.height).contains(&below)
            && (t.at.x - caption.at.x).abs() <= 3.0 * caption.height
            && (0.35 * caption.height..=1.05 * caption.height).contains(&t.height))
        .then_some(scale)
    });
    let first = nearby.next()?;
    nearby.all(|s| s == first).then_some(first)
}

fn section_letter(value: &str) -> Option<char> {
    let mut chars = value.trim().chars();
    let c = chars.next()?.to_ascii_uppercase();
    (c.is_ascii_uppercase() && chars.next().is_none()).then_some(c)
}

fn dash(value: &str) -> bool {
    matches!(value, "-" | "‐" | "‑" | "–" | "—" | "−")
}

fn named_section(caption: &Text<'_>, texts: &[Text<'_>]) -> bool {
    let s = caption.value.trim();
    let compact = s.split_whitespace().collect::<String>();
    let mut it = compact.chars();
    if let (Some(a), Some(mark), Some(b), None) = (it.next(), it.next(), it.next(), it.next()) {
        return a.is_ascii_alphabetic()
            && a.eq_ignore_ascii_case(&b)
            && matches!(mark, '-' | '‐' | '‑' | '–' | '—' | '−');
    }
    let Some(letter) = section_letter(s) else {
        return false;
    };
    // A split PDF caption consists of aligned text tokens in the same order.
    let mut next = texts
        .iter()
        .filter(|t| {
            (t.at.y - caption.at.y).abs() <= 0.15 * caption.height
                && (t.height - caption.height).abs() <= 0.15 * caption.height
                && t.at.x > caption.at.x
                && t.at.x <= caption.at.x + 3.0 * caption.height
        })
        .collect::<Vec<_>>();
    next.sort_unstable_by(|a, b| a.at.x.total_cmp(&b.at.x));
    matches!(next.as_slice(), [mark,last,..] if dash(mark.value.trim()) && section_letter(last.value)==Some(letter))
}

fn room_area(value: &str) -> bool {
    let value = value.trim().to_lowercase();
    ["m²", "m2", "m^2", "㎡"]
        .into_iter()
        .find_map(|u| value.strip_suffix(u))
        .and_then(|n| n.trim().replace(',', ".").parse::<f64>().ok())
        .is_some_and(|a| a.is_finite() && a > 0.)
}

fn purpose(bounds: Bounds, texts: &[Text<'_>]) -> bool {
    let size = bounds.high - bounds.low;
    let candidates = texts
        .iter()
        .filter(|t| panel_title(&words(t.value)))
        .collect::<Vec<_>>();
    let [caption] = candidates.as_slice() else {
        return false;
    };
    // Caption must anchor the dominant two-dimensional assembly as a whole.
    if size.x.min(size.y) < 12. * caption.height
        || caption.at.x < bounds.low.x
        || caption.at.x > bounds.high.x
        || !(0.5 * caption.height..=0.25 * size.y).contains(&(caption.at.y - bounds.high.y))
    {
        return false;
    }
    let scales = texts
        .iter()
        .filter_map(|t| Some((t, written_scale(t.value)?)))
        .collect::<Vec<_>>();
    let Some(plan_scale) = caption_scale(caption, &scales).filter(|&scale| scale > 1) else {
        return false;
    };
    if texts.iter().any(|t| {
        (building_title(&words(t.value)) && caption_scale(t, &scales).is_some())
            || embedded_caption(t.value).is_some_and(|(title, _)| building_title(&words(title)))
            || (bounds.contains_at(t.at)
                && matches!(
                    t.kind,
                    LayerKind::Room | LayerKind::Door | LayerKind::Window
                ))
    }) {
        return false;
    }
    let mut areas = texts.iter().filter(|t| room_area(t.value));
    if let Some(first) = areas.next()
        && areas.any(|t| t.at.distance(first.at) > 4. * t.height.max(first.height))
    {
        return false;
    }
    let mut detached_section = false;
    for detail in texts {
        let Some(other_scale) = caption_scale(detail, &scales) else {
            continue;
        };
        if !named_section(detail, texts) {
            continue;
        }
        // A local section must be orthographically detached and independently
        // captioned at a larger scale than the panel layout.
        let distance = bounds.distance(detail.at);
        if distance <= 2.0 * detail.height {
            return false;
        }
        if other_scale < plan_scale && distance <= size.x.max(size.y) {
            detached_section = true;
        }
    }
    detached_section
}

fn has_ambiguous_raster(bounds: Bounds, primitives: &[Primitive]) -> bool {
    let mut foreign_area = 0.;
    for p in primitives {
        let Shape::Image { min, max } = p.shape else {
            continue;
        };
        let image = Bounds {
            low: min,
            high: max,
        };
        if !min.finite()
            || !max.finite()
            || min.x >= max.x
            || min.y >= max.y
            || bounds.positive_overlap(image)
        {
            return true;
        }
        // A small detached title-logo image is common. A substantial raster
        // insert elsewhere could be a second plan whose title is not decoded.
        foreign_area += image.area();
    }
    foreign_area > 0.04 * bounds.area()
}

fn overlaps_authored_plan_geometry(bounds: Bounds, p: &Primitive) -> bool {
    if (p.layer.is_none() && p.layer_category_override.is_none())
        || !matches!(
            p.layer_kind(),
            LayerKind::Room | LayerKind::Door | LayerKind::Window
        )
    {
        return false;
    }
    let line_bounds = |points: &[Point]| {
        let mut lo = Point::new(f64::INFINITY, f64::INFINITY);
        let mut hi = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
        for q in points {
            if !q.finite() {
                return true;
            }
            lo = Point::new(lo.x.min(q.x), lo.y.min(q.y));
            hi = Point::new(hi.x.max(q.x), hi.y.max(q.y));
        }
        !points.is_empty()
            && lo.x <= bounds.high.x
            && hi.x >= bounds.low.x
            && lo.y <= bounds.high.y
            && hi.y >= bounds.low.y
    };
    match &p.shape {
        Shape::Line { start, end } => line_bounds(&[*start, *end]),
        Shape::Polyline { points, .. } => line_bounds(points),
        Shape::Arc { center, radius, .. } => {
            let reach = Point::new(*radius, *radius);
            line_bounds(&[*center - reach, *center + reach])
        }
        Shape::Insert { at, .. } => bounds.contains_at(*at),
        _ => false,
    }
}

// The panel title must be outside exactly one edge of the assembly. Use
// that edge as the bottom of the sheet for *all* caption and scale checks.
// A title beyond a corner or inside the layout gives no reliable direction.
fn oriented_purpose(mut bounds: Bounds, texts: &mut [Text<'_>]) -> bool {
    let Some(title) = texts.iter().find(|t| panel_title(&words(t.value))) else {
        return false;
    };
    let p = title.at;
    let horizontal = (bounds.low.x..=bounds.high.x).contains(&p.x);
    let vertical = (bounds.low.y..=bounds.high.y).contains(&p.y);
    if horizontal == vertical {
        return false;
    }
    let turns = if horizontal {
        if p.y > bounds.high.y { 0 } else { 2 }
    } else if p.x < bounds.low.x {
        1
    } else {
        3
    };
    for _ in 0..turns {
        bounds = Bounds {
            low: Point::new(bounds.low.y, -bounds.high.x),
            high: Point::new(bounds.high.y, -bounds.low.x),
        };
        for t in &mut *texts {
            t.at = Point::new(t.at.y, -t.at.x);
        }
    }
    purpose(bounds, texts)
}

pub(crate) fn authorize(primitives: &[Primitive], panels: &[Panel], rotated: bool) -> bool {
    if panels.len() < 4 {
        return false;
    }
    let Some(bounds) = Bounds::for_panels(panels) else {
        return false;
    };
    if has_ambiguous_raster(bounds, primitives) {
        return false;
    }
    let mut texts = Vec::new();
    for p in primitives {
        if overlaps_authored_plan_geometry(bounds, p) {
            return false;
        }
        if let Shape::Text { at, value, height } = &p.shape
            && at.finite()
            && height.is_finite()
            && *height > 0.
            && !value.trim().is_empty()
            && value.len() <= 256
        {
            if texts.len() == MAX_CAPTION_TEXTS {
                return false;
            }
            texts.push(Text {
                at: *at,
                height: *height,
                value,
                kind: p.layer_kind(),
            });
        }
    }
    if rotated {
        oriented_purpose(bounds, &mut texts)
    } else {
        purpose(bounds, &texts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(value: &str, x: f64, y: f64, height: f64) -> Text<'_> {
        Text {
            at: Point::new(x, y),
            height,
            value,
            kind: LayerKind::Unknown,
        }
    }

    fn view() -> Bounds {
        Bounds {
            low: Point::new(300., 175.),
            high: Point::new(1680., 1125.),
        }
    }

    fn signed_layout<'a>() -> Vec<Text<'a>> {
        vec![
            label("Parapet panel plan", 850., 1280., 19.),
            label("M =", 850., 1293., 13.),
            label("1 : 75", 872., 1293., 13.),
            label("A", 1912., 607., 19.),
            label("–", 1926., 607., 19.),
            label("A", 1935., 607., 19.),
            label("1:10", 1922., 619., 9.),
            label("B–B", 2090., 1093., 19.),
            label("Scale 1 : 10", 2097., 1105., 9.),
        ]
    }

    #[test]
    fn signed_plan_and_independently_scaled_detached_sections_authorize() {
        let mut text = signed_layout();
        assert!(purpose(view(), &text));
        text.reverse();
        assert!(purpose(view(), &text));
        for t in &mut text {
            t.at = t.at * 2. + Point::new(-40., 90.);
            t.height *= 2.;
        }
        let v = view();
        let trans = |p: Point| p * 2. + Point::new(-40., 90.);
        assert!(purpose(
            Bounds {
                low: trans(v.low),
                high: trans(v.high)
            },
            &text
        ));
    }

    #[test]
    fn quarter_turns_share_one_frame_for_the_title_split_section_and_scale() {
        let mut bounds = view();
        for turns in 0..4 {
            let rotate = |text: &mut [Text<'_>]| {
                for t in text {
                    for _ in 0..turns {
                        t.at = Point::new(-t.at.y, t.at.x);
                    }
                }
            };
            let mut text = signed_layout();
            text.truncate(7); // Only the split section can supply the larger scale.
            rotate(&mut text);
            assert_eq!(purpose(bounds, &text), turns == 0);
            assert!(oriented_purpose(bounds, &mut text));
            // Reject a valid layout scale paired with a reversed section scale.
            text[6].at.y = text[3].at.y - 10.;
            rotate(&mut text);
            assert!(!oriented_purpose(bounds, &mut text));
            let mut text = signed_layout();
            text.push(label("Floor plan", 1850., 1160., 18.));
            text.push(label("1:50", 1850., 1174., 9.));
            rotate(&mut text);
            assert!(!oriented_purpose(bounds, &mut text));
            bounds = Bounds {
                low: Point::new(-bounds.high.y, bounds.low.x),
                high: Point::new(-bounds.low.y, bounds.high.x),
            };
        }
    }

    #[test]
    fn plain_ordinary_plan_or_ambiguous_second_view_keeps_normal_scanning() {
        let mut text = signed_layout();
        text[0].value = "Floor plan";
        assert!(!purpose(view(), &text));
        text[0].value = "Parapet plan";
        text.push(label("Plan 2. etasje", 2020., 1112., 18.));
        text.push(label("1:50", 2020., 1125., 9.));
        assert!(!purpose(view(), &text));
        text.truncate(9);
        text.push(label("Second Floor Plan (1 : 50)", 2020., 1112., 18.));
        assert!(!purpose(view(), &text));
        text.truncate(9);
        text.push(label("14,5 m²", 700., 500., 10.));
        text.push(label("23.0 m²", 900., 700., 10.));
        assert!(!purpose(view(), &text));
    }

    #[test]
    fn a_nearby_scale_or_section_letter_inside_the_plan_is_insufficient() {
        let mut text = signed_layout();
        text[7].at.x = 1380.;
        text[8].at.x = 1390.;
        assert!(!purpose(view(), &text));
        let mut text = signed_layout();
        text[6].value = "1:75";
        text[8].value = "1:75";
        assert!(!purpose(view(), &text));
        let mut text = signed_layout();
        text[0].at.x = 1900.;
        assert!(!purpose(view(), &text));
    }

    #[test]
    fn a_raster_insert_can_be_a_second_plan_and_a_small_title_logo_can_stay() {
        let raster = |a, b| Primitive {
            id: "image".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Image { min: a, max: b },
        };
        let a = Point::new(1810., 1510.);
        assert!(!has_ambiguous_raster(
            view(),
            &[raster(a, a + Point::new(185., 50.))]
        ));
        assert!(has_ambiguous_raster(
            view(),
            &[raster(a, a + Point::new(350., 350.))]
        ));
        let crossing = Point::new(1650., 810.);
        assert!(has_ambiguous_raster(
            view(),
            &[raster(crossing, crossing + Point::new(80., 20.))]
        ));
    }

    #[test]
    fn explicitly_named_door_geometry_inside_the_panel_envelope_keeps_the_regular_scan() {
        let mut p = Primitive {
            id: "source-line".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: Some(crate::layers::LayerCategory::Door),
            shape: Shape::Line {
                start: Point::new(1600., 650.),
                end: Point::new(1800., 650.),
            },
        };
        assert!(overlaps_authored_plan_geometry(view(), &p));
        p.shape = Shape::Line {
            start: Point::new(1900., 650.),
            end: Point::new(2000., 650.),
        };
        assert!(!overlaps_authored_plan_geometry(view(), &p));
        p.shape = Shape::Line {
            start: Point::new(100., 800.),
            end: Point::new(1800., 800.),
        };
        p.layer_category_override = None;
        assert!(!overlaps_authored_plan_geometry(view(), &p));
    }
}
