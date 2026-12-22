//! An authored floor boundary is a measurement, independent of the wall graph.
//! Never turn it into material, a portal or a resolved room. No page calibration
//! is changed here. Independent scale evidence and multiple independent area
//! annotations must agree before we display any square metres.
use crate::model::{LayerKind, PageScan, Point, Primitive, Shape, inside, on_segment};
use crate::placement::enclosures::simple_ring;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
mod dimensions;

const EPS: f64 = 1e-4;
const MAX_SIDES: usize = 256;
const MAX_WORK: usize = 12_000_000;

fn ratio(value: &str) -> Option<f64> {
    let text = value.trim().to_uppercase();
    let bare = text
        .trim_start_matches("SCALE")
        .trim_start_matches("MÅLESTOKK")
        .trim_start_matches("SKALA")
        .trim()
        .trim_start_matches(':')
        .trim();
    let (a, b) = bare.split_once(':')?;
    if a.trim() != "1" || !b.trim().bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n = b.trim().parse::<u32>().ok()?;
    (n > 0).then_some(n as f64 * 25.4 / 72.)
}

fn scale(page: &PageScan, dimension_scale: bool) -> Option<(f64, Vec<&str>, usize)> {
    let mut scale = page.units_to_millimeters;
    let mut ids = page
        .calibration_source_ids
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if page.pdf_input.is_some() {
        for p in &page.primitives {
            if let Shape::Text { value, .. } = &p.shape
                && value.len() <= 64
                && let Some(mm) = ratio(value)
            {
                // A second detail scale makes it unsafe to apply a title-block
                // ratio to an arbitrary viewport, even if one label matches.
                if scale.is_some_and(|s| (s - mm).abs() > mm * 1e-5) {
                    return None;
                }
                scale.get_or_insert(mm);
                ids.push(&p.id);
            }
        }
    }
    if dimension_scale
        && page.units_to_millimeters.is_none()
        && let Some(inferred) = dimensions::infer(page)
    {
        match scale {
            None if ids.is_empty() => return Some(inferred),
            Some(mm) if (mm - inferred.0).abs() > mm * 1e-5 => return None,
            _ => {}
        }
    }
    Some((scale.filter(|s| s.is_finite() && *s > 0.)?, ids, 0))
}

fn net_layer(p: &Primitive) -> bool {
    if !matches!(p.layer_kind(), LayerKind::Unknown | LayerKind::Room) {
        return false;
    }
    let Some(layer) = &p.layer else { return false };
    if layer.len() > 256 {
        return false;
    }
    let key: String = layer
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphabetic())
        .collect();
    [
        "nettoareal",
        "netfloorarea",
        "netarea",
        "netusablearea",
        "nettogrundfläche",
        "nettogrundflache",
    ]
    .iter()
    .any(|token| key.ends_with(token))
}
#[derive(Default)]
struct Ring<'a> {
    points: Vec<Point>,
    ids: Vec<&'a str>,
    layer: Option<&'a str>,
}

impl Ring<'_> {
    fn area(&self) -> Option<f64> {
        let points = &self.points;
        if points.len() < 3 || points.len() > MAX_SIDES || !simple_ring(points, EPS) {
            return None;
        }
        let o = points[0];
        let mut sum = 0.;
        for (a, b) in edges(points) {
            if !a.finite() || a.distance(b) <= EPS {
                return None;
            }
            sum += (a - o).cross(b - o);
        }
        let area = sum.abs() * 0.5;
        (area > EPS && area.is_finite()).then_some(area)
    }
}
fn edges(points: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    points
        .iter()
        .copied()
        .zip(points.iter().copied().cycle().skip(1))
}

// Preserve exporter path order. Never search for a nearby endpoint or join
// across a different layer. Closed strokes often appear beside an identical
// fill, so take only the stroke to avoid counting one floor twice.
fn outlines(primitives: &[Primitive]) -> Option<Vec<Ring<'_>>> {
    let mut out = vec![];
    let mut r = Ring::default();
    let mut count = 0usize;
    for p in primitives {
        if !matches!(
            p.shape,
            Shape::Line { .. }
                | Shape::Polyline {
                    closed: true,
                    filled: false,
                    ..
                }
        ) || !net_layer(p)
        {
            r = Ring::default();
            continue;
        }
        match &p.shape {
            Shape::Line { start, end } => {
                if r.layer != p.layer.as_deref()
                    || r.points
                        .last()
                        .is_none_or(|last| last.distance(*start) > EPS)
                {
                    r = Ring {
                        layer: p.layer.as_deref(),
                        ..Default::default()
                    };
                    r.points.push(*start);
                }
                r.ids.push(&p.id);
                if r.points.len() >= 3 && r.points[0].distance(*end) <= EPS {
                    count += r.points.len();
                    out.push(std::mem::take(&mut r));
                } else if r.points.len() < MAX_SIDES {
                    r.points.push(*end)
                } else {
                    r = Ring::default()
                }
            }
            Shape::Polyline { points, .. } if (3..=MAX_SIDES).contains(&points.len()) => {
                r = Ring::default();
                let mut v = points.clone();
                if v[0].distance(*v.last()?) <= EPS {
                    v.pop();
                }
                count += v.len();
                out.push(Ring {
                    points: v,
                    ids: vec![&p.id],
                    layer: p.layer.as_deref(),
                });
            }
            _ => r = Ring::default(),
        }
        if count > 50_000 {
            return None;
        }
    }
    Some(out)
}

fn point(p: &Value) -> Option<Point> {
    Some(Point::new(p["x"].as_f64()?, p["y"].as_f64()?))
}
struct Span {
    start: Point,
    end: Point,
    thickness: f64,
}

fn supporting_spans(barriers: &[Value]) -> Vec<Span> {
    barriers
        .iter()
        .filter(|b| b["requiresReview"] == false)
        .flat_map(|b| {
            b["spans"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |s| {
                    if !s["curve"].is_null() {
                        return None;
                    }
                    Some(Span {
                        start: point(&s["start"])?,
                        end: point(&s["end"])?,
                        thickness: b["thickness"].as_f64()?,
                    })
                })
        })
        .collect()
}
fn supported(spans: &[Span], points: &[Point]) -> bool {
    let mut first = None::<Point>;
    for (a, b) in edges(points) {
        let len = a.distance(b);
        let dir = (b - a).unit();
        if first.is_some_and(|v| v.cross(dir).abs() < 0.2) {
            continue;
        }
        // Many doorways split a corridor face into short sections. Count
        // only the union of actual stock intervals, never the openings.
        let mut runs: Vec<_> = spans
            .iter()
            .filter_map(|w| {
                let u = w.start - a;
                let v = w.end - a;
                let along = u.dot(dir);
                let other = v.dot(dir);
                let lo = along.min(other).max(0.);
                let hi = along.max(other).min(len);
                ((u - v).cross(dir).abs() <= EPS
                    && u.cross(dir).abs() <= 1.25 * w.thickness
                    && hi > lo)
                    .then_some((lo, hi))
            })
            .collect();
        runs.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let (mut total, mut tip) = (0., 0_f64);
        for (lo, hi) in runs {
            total += (hi - lo.max(tip)).max(0.);
            tip = tip.max(hi);
        }
        if total >= 0.1 * len {
            if first.is_some() {
                return true;
            }
            first = Some(dir);
        }
    }
    false
}

fn contained(points: &[Point], axis: &[Point]) -> bool {
    // A concave wall face may cut across an otherwise inscribed net polygon.
    // Check edge crossings as well as vertex positions.
    points.iter().all(|&p| {
        inside(p, axis) || edges(axis).any(|(a, b)| on_segment(p, a, b).0.distance(p) <= EPS)
    }) && edges(points).all(|(a, b)| {
        edges(axis).all(|(c, d)| {
            let (u, v) = (b - a, d - c);
            let cross = u.cross(v);
            if cross.abs() <= EPS {
                return true;
            }
            let (t, q) = ((c - a).cross(v) / cross, (c - a).cross(u) / cross);
            !(t > 1e-8 && t < 1. - 1e-8 && q > 1e-8 && q < 1. - 1e-8)
        })
    })
}

fn aligned_name<'a>(
    texts: impl Iterator<Item = &'a Primitive>,
    ring: &Ring<'_>,
    anchor: Point,
    h: f64,
) -> Option<&'a Primitive> {
    let mut names = texts.filter(|p| {
        let Shape::Text { at, height, value } = &p.shape else {
            return false;
        };
        let offset = anchor - *at;
        p.layer.as_deref() == ring.layer
            && (height - h).abs() <= 0.01 * h
            && (0.75 * h..=1.8 * h).contains(&offset.y.abs())
            && value.len() <= 128
            && offset.x.abs() <= (value.chars().count() as f64 * 0.5 * h)
            && (crate::room_labels::plausible(value)
                || (value.contains('(')
                    && value.ends_with(')')
                    && value
                        .split_once('(')
                        .is_some_and(|(name, _)| crate::room_labels::plausible(name.trim()))
                    && value
                        .chars()
                        .all(|c| c.is_alphabetic() || " ()/+-._".contains(c))))
            && !value.chars().any(char::is_numeric)
            && inside(*at, &ring.points)
    });
    let only = names.next()?;
    names.next().is_none().then_some(only)
}

// A label's origin may sit just left of its authored floor polygon in the
// same larger room (for example beside a stair void). Never estimate glyph
// widths. Both rows must start together beside the same vertical floor edge.
fn offset_pair(
    r: &Ring<'_>,
    tag: &crate::room_labels::RoomAnnotation,
    texts: &HashMap<&str, &Primitive>,
) -> Option<Point> {
    let [id] = tag.area_source_ids.as_slice() else {
        return None;
    };
    let number = texts.get(id.as_str())?;
    let name = texts.get(tag.label_source_id.as_deref()?)?;
    if name.layer.as_deref() != r.layer || number.layer.as_deref() != r.layer {
        return None;
    }
    let Shape::Text { height: h, at, .. } = number.shape else {
        return None;
    };
    let Shape::Text {
        height, at: above, ..
    } = name.shape
    else {
        return None;
    };
    if h <= 0.
        || at != tag.anchor
        || (at.x - above.x).abs() > EPS
        || !(1.0..=2.5).contains(&(height / h))
        || !(0.75..=2.5).contains(&((at.y - above.y) / h))
    {
        return None;
    }
    edges(&r.points)
        .any(|(a, b)| {
            (a.x - b.x).abs() <= EPS
                && a.x > at.x + EPS
                && a.x - at.x <= 1.5 * h
                && a.y.min(b.y) < above.y
                && a.y.max(b.y) > at.y
        })
        .then_some(above)
}

#[cfg(test)]
fn measure(
    page: &PageScan,
    result: &Value,
    barriers: &[Value],
    dimension_scale: bool,
) -> Option<Vec<Value>> {
    measure_versioned(page, result, barriers, dimension_scale, false)
}

fn measure_versioned(
    page: &PageScan,
    result: &Value,
    barriers: &[Value],
    dimension_scale: bool,
    marked: bool,
) -> Option<Vec<Value>> {
    if page.room_annotations.len() < 3 {
        return None;
    }
    let rings = outlines(&page.primitives)?;
    if rings.is_empty() {
        return None;
    }
    let (scale, scale_ids, dimensions) = scale(page, dimension_scale)?;
    // Re-read the text evidence instead of trusting a saved annotation.
    let tags = crate::room_labels::observe(&page.primitives).ok()?.records;
    let texts: HashMap<_, _> = page
        .primitives
        .iter()
        .filter(|p| matches!(p.shape, Shape::Text { .. }))
        .map(|p| (p.id.as_str(), p))
        .collect();
    let spans = supporting_spans(barriers);
    let mut budget = MAX_WORK;
    let mut entries = Vec::new();
    let mut ambiguous = HashSet::new();
    let mut seen = HashSet::new();
    for r in &rings {
        let n = r.points.len();
        budget = budget.checked_sub(n.checked_mul(n + tags.len())?)?;
        let Some(area) = r.area() else { continue };
        let m2 = area * (scale / 1000.).powi(2);
        let mut anchors = tags
            .iter()
            .enumerate()
            .filter(|(_, t)| inside(t.anchor, &r.points));
        let mut offset = None;
        let (index, tag) = if let Some(pair) = anchors.next() {
            pair
        } else if dimension_scale {
            budget = budget.checked_sub(n.checked_mul(tags.len())?)?;
            let mut aligned = tags
                .iter()
                .enumerate()
                .filter_map(|(i, t)| Some((i, t, offset_pair(r, t, &texts)?)));
            let Some((i, t, above)) = aligned.next() else {
                continue;
            };
            if aligned.next().is_some() {
                continue;
            }
            offset = Some(above);
            (i, t)
        } else {
            continue;
        };
        if anchors.next().is_some()
            || !m2.is_finite()
            || (tag.area_square_meters - m2).abs() > 0.050001
            || tag.area_source_ids.is_empty()
            || !tag.area_source_ids.iter().all(|k| {
                texts
                    .get(k.as_str())
                    .is_some_and(|p| p.layer.as_deref() == r.layer)
            })
            || edges(&r.points)
                .any(|(a, b)| on_segment(tag.anchor, a, b).0.distance(tag.anchor) <= EPS)
            || !page.room_annotations.get(index).is_some_and(|t| {
                t.area_source_ids == tag.area_source_ids
                    && t.area_square_meters == tag.area_square_meters
                    && t.anchor == tag.anchor
            })
        {
            continue;
        }
        if !seen.insert(index) {
            ambiguous.insert(index);
            continue;
        }
        budget = budget.checked_sub(n.checked_mul(spans.len())?)?;
        if !supported(&spans, &r.points) {
            continue;
        }
        let rooms = result["rooms"].as_array()?;
        budget = budget.checked_sub(rooms.len())?;
        let ids = json!(tag.area_source_ids);
        let mut assigned = rooms.iter().filter(|row| row["areaSourceIds"] == ids);
        let mut room_id = None;
        if let Some(row) = assigned.next()
            && assigned.next().is_none()
        {
            let axis = row["polygon"].as_array()?;
            budget = budget.checked_sub(n.checked_mul(axis.len())?)?;
            let axis = axis.iter().map(point).collect::<Option<Vec<_>>>()?;
            if contained(&r.points, &axis) {
                if let Some(above) = offset {
                    // The same room must contain just this annotation and
                    // no other net outline. Withhold ambiguous assignments.
                    let vertices: usize = rings.iter().map(|other| other.points.len()).sum();
                    budget =
                        budget.checked_sub((vertices + tags.len() + 2).checked_mul(axis.len())?)?;
                    if row["labelSourceId"].as_str() != tag.label_source_id.as_deref()
                        || !inside(above, &axis)
                        || !inside(tag.anchor, &axis)
                        || tags
                            .iter()
                            .enumerate()
                            .any(|(i, t)| i != index && inside(t.anchor, &axis))
                        || rings.iter().any(|other| {
                            !std::ptr::eq(r, other)
                                && other.points.iter().any(|&p| inside(p, &axis))
                        })
                    {
                        continue;
                    }
                }
                room_id = row["id"].as_str();
            }
        }
        if offset.is_some() && room_id.is_none() {
            continue;
        }
        let mut label = tag
            .label_source_id
            .as_deref()
            .and_then(|id| texts.get(id))
            .copied()
            .filter(|p| {
                p.layer.as_deref() == r.layer
                    && matches!(p.shape,Shape::Text{at,..} if inside(at,&r.points) || offset==Some(at))
            });
        // The nearest text in a small room can be a rotated shelving or
        // equipment annotation. Use an unambiguous row from the area layer
        // itself. Allow longer titles centred above a narrower area string.
        if label.is_none()
            && let [id] = tag.area_source_ids.as_slice()
            && let Some(p) = texts.get(id.as_str())
            && let Shape::Text { height, .. } = p.shape
            && height > 0.
        {
            budget = budget.checked_sub(n.checked_mul(texts.len())?)?;
            label = aligned_name(texts.values().copied(), r, tag.anchor, height);
        }
        let name = label.and_then(|p| match &p.shape {
            Shape::Text { value, .. } => Some(value),
            _ => None,
        });
        let mut record = json!({
            "id":format!("p{}:net-area:{}",page.page_number,index+1),
            "roomId":room_id,"label":name,"labelSourceId":label.map(|p|p.id.as_str()),"polygon":r.points,"boundarySourceIds":r.ids,
            "areaSourceIds":ids,"printedAreaSquareMeters":tag.area_square_meters,
            "areaDrawingUnitsSquared":area,"netAreaSquareMeters":m2,
            "requiresReview":true
        });
        if offset.is_some() {
            record["annotationBasis"] = json!("AlignedOffsetPairInSingleRoom");
        }
        entries.push((index, record));
    }
    entries.retain(|(i, _)| !ambiguous.contains(i));
    entries.sort_unstable_by_key(|(i, _)| *i);
    if entries.len() < 3
        || !entries
            .iter()
            .any(|(_, e)| e["printedAreaSquareMeters"] != entries[0].1["printedAreaSquareMeters"])
    {
        return None;
    }
    let mut records: Vec<_> = entries.into_iter().map(|(_, e)| e).collect();
    // Native ticks add up to two source IDs per measured dimension. A
    // longer, verified page proof must not discard all measured floors.
    // Keep both the repetition budget and a byte cap for extended proofs.
    if scale_ids.len() > 128
        && (!marked
            || scale_ids.len() > 512
            || scale_ids
                .iter()
                .map(|id| id.len())
                .sum::<usize>()
                .checked_mul(records.len())?
                > 4_000_000)
        || records.len().checked_mul(scale_ids.len())? > 100_000
    {
        return None;
    }
    for entry in &mut records {
        entry["scaleSourceIds"] = json!(scale_ids);
        entry["millimetersPerDrawingUnit"] = json!(scale);
        if dimensions > 0 {
            entry["scaleBasis"] = json!("NativeArchitecturalDimensions");
            entry["scaleDimensionCount"] = json!(dimensions);
        }
    }
    Some(records)
}

#[cfg(test)]
fn attach(page: &PageScan, result: &mut Value, barriers: &[Value], dimension_scale: bool) {
    attach_versioned(page, result, barriers, dimension_scale, false);
}

pub(super) fn attach_versioned(
    page: &PageScan,
    result: &mut Value,
    barriers: &[Value],
    dimension_scale: bool,
    marked: bool,
) {
    if let Some(records) = measure_versioned(page, result, barriers, dimension_scale, marked) {
        let linked: HashMap<_, _> = records
            .iter()
            .filter_map(|r| Some((r["roomId"].as_str()?, r)))
            .collect();
        if let Some(rooms) = result["rooms"].as_array_mut() {
            for row in rooms {
                if let Some(f) = row["id"].as_str().and_then(|k| linked.get(k)) {
                    if !f["labelSourceId"].is_null() && row["labelSourceId"] != f["labelSourceId"] {
                        row["label"] = f["label"].clone();
                        row["labelSourceId"] = f["labelSourceId"].clone();
                        row["labelBasis"] = json!("AlignedTextOnSourceAreaLayer");
                    }
                    row["netAreaId"] = f["id"].clone();
                    row["netAreaSquareMeters"] = f["netAreaSquareMeters"].clone();
                }
            }
        }
        result["sourceNetAreas"] = Value::Array(records);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (PageScan, Value, Vec<Value>) {
        let mut page: PageScan = serde_json::from_value(json!({
            "pageNumber":1,"width":160.,"height":60.,"unitsToMillimeters":100.,
            "scaleSource":"ExplicitOverride","calibrationSourceIds":[],"primitives":[],"walls":[],
            "openings":[],"nodes":[],"edges":[],"rooms":[],"objects":[],"objectGroups":[],
            "roomConnections":[],"drawingFeatures":[],"roomAnnotations":[],
            "semantics":{"regions":[],"dimensions":[],"nativeDimensions":[],"gridAxes":[],
                "gridBays":[],"titleFields":[],"annotationBlocks":[],"roomClusters":[],
                "routing":[],"diagnostics":[]},"warnings":[]
        }))
        .unwrap();
        let mut parts = vec![];
        let p = Point::new;
        for i in 0..3 {
            let x = 50. * i as f64 + 5.;
            let y = 20. + 5. * i as f64;
            let poly = [p(x, 2.), p(x + 20., 2.), p(x + 20., y + 2.), p(x, y + 2.)];
            for (k, (start, end)) in edges(&poly).enumerate() {
                page.primitives.push(Primitive {
                    id: format!("r{i}-{k}"),
                    layer: Some("NET FLOOR AREA".into()),
                    shape: Shape::Line { start, end },
                    stroke_width: None,
                    layer_category_override: None,
                });
                parts.push(json!({"requiresReview":false,"thickness":1.,"spans":[{"start":start,"end":end}]}));
            }
            page.primitives.push(Primitive {
                id: format!("t{i}"),
                layer: Some("NET FLOOR AREA".into()),
                shape: Shape::Text {
                    at: p(x + 10., 10.),
                    value: format!("{} m²", 4 + i),
                    height: 2.,
                },
                stroke_width: None,
                layer_category_override: None,
            });
        }
        page.room_annotations = crate::room_labels::observe(&page.primitives)
            .unwrap()
            .records;
        let rooms = json!({"rooms":[{"id":"A","areaSourceIds":["t0"],"polygon":[p(4.,1.),p(26.,1.),p(26.,23.),p(4.,23.)],"areaDrawingUnitsSquared":484.}]});
        (page, rooms, parts)
    }
    fn dimensioned() -> (PageScan, Value, Vec<Value>) {
        let (mut page, rooms, parts) = fixture();
        page.units_to_millimeters = None;
        // An unusual integer plot ratio also verifies that the inference
        // doesn't simply snap everything to a table of popular scales.
        let unit = 283. * 25.4 / 72.;
        for i in 0..6 {
            let mm = 2400 + i * 400;
            let row = (i % 3) as f64 * 6.;
            let (axis, start) = if i < 3 {
                (Point::new(1., 0.), Point::new(7., 42. + row))
            } else {
                (Point::new(0., -1.), Point::new(144. + row, 55.))
            };
            let normal = Point::new(-axis.y, axis.x);
            let end = start + axis * (mm as f64 / unit);
            let mut add = |shape: Shape| {
                let text = matches!(shape, Shape::Text { .. });
                let n = page.primitives.len();
                page.primitives.push(Primitive {
                    id: if text {
                        format!("pdf:p1:text:{n}")
                    } else {
                        format!("pdf:p1:path:{n}:subpath:1")
                    },
                    layer: Some("Dimension".into()),
                    shape,
                    stroke_width: (!text).then_some(0.08),
                    layer_category_override: None,
                });
            };
            add(Shape::Text {
                at: (start + end) * 0.5 - axis * 2. - normal * 0.4,
                value: format!("{}\u{a0}{:03}", mm / 1000, mm % 1000),
                height: 2.,
            });
            add(Shape::Line { start, end });
            for at in [start, end] {
                for arm in [normal, (axis + normal) * 0.5] {
                    add(Shape::Line {
                        start: at - arm,
                        end: at + arm,
                    });
                }
            }
        }
        page.pdf_input = Some(serde_json::from_value(json!({
            "route":"vector","vectorPrimitiveCount":page.primitives.len(),"sourceImageIds":[],
            "imageCoverage":0.,"renderWidth":0,"renderHeight":0,"threshold":0,"rasterSourceIds":[],"bands":[]
        })).unwrap());
        (page, rooms, parts)
    }
    #[test]
    fn architectural_dimensions_recover_net_area_only_on_native_vector_evidence() {
        let (mut page, rooms, parts) = dimensioned();
        assert!(measure(&page, &rooms, &parts, false).is_none());
        use crate::input::raster::PdfRoute;
        for route in [PdfRoute::Vector, PdfRoute::Mixed] {
            page.pdf_input.as_mut().unwrap().route = route;
            let entries = measure(&page, &rooms, &parts, true).unwrap();
            assert_eq!(entries.len(), 3);
            let e = &entries[0];
            assert_eq!(e["scaleDimensionCount"], 6);
            assert_eq!(e["scaleSourceIds"].as_array().unwrap().len(), 36);
            assert_eq!(e["millimetersPerDrawingUnit"], 283. * 25.4 / 72.);
            assert!(page.units_to_millimeters.is_none());
        }
        page.pdf_input.as_mut().unwrap().route = PdfRoute::Raster;
        assert!(measure(&page, &rooms, &parts, true).is_none());
    }
    #[test]
    fn refuse_missing_ticks_clipping_cabinet_edges_and_competing_scales() {
        let (page, _, _) = dimensioned();
        let k = page.primitives.len() - 6;
        for mode in 0..8 {
            let mut copy = page.clone();
            let p = &mut copy.primitives;
            match mode {
                0 => {
                    p.pop();
                }
                1 => p[k + 1].id.push_str(":clip:1"),
                2 => p[k + 1].layer = Some("FURNITURE".into()),
                3 => p[k + 1].stroke_width = None,
                4 => {
                    if let Shape::Line { start, end } = &mut p[k + 2].shape {
                        *start = (*start + *end) * 0.5;
                    }
                }
                5 => {
                    if let Shape::Text { value, .. } = &mut p[k].shape {
                        *value = "8 800".into();
                    }
                }
                6 => {
                    if let Shape::Text { value, .. } = &mut p[k].shape {
                        *value = "4 40 0".into();
                    }
                }
                _ => p.truncate(k - 12),
            }
            assert!(scale(&copy, true).is_none(), "mode {mode}");
        }
        let mut title = page;
        title.primitives.push(Primitive {
            id: "title".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Text {
                at: Point::new(2., 2.),
                height: 2.,
                value: "Scale 1:100".into(),
            },
        });
        assert!(scale(&title, false).is_some());
        assert!(scale(&title, true).is_none());
        title.units_to_millimeters = Some(100. * 25.4 / 72.);
        assert!(scale(&title, true).is_some());
    }
    #[test]
    fn offset_area_requires_a_single_proven_outline_and_aligned_room_tag() {
        let (mut page, mut rooms, parts) = fixture();
        if let Shape::Text { at, .. } = &mut page.primitives[4].shape {
            at.x = 4.5;
        }
        page.primitives.push(Primitive {
            id: "name".into(),
            layer: Some("NET FLOOR AREA".into()),
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Text {
                at: Point::new(4.5, 7.),
                height: 3.,
                value: "Landing".into(),
            },
        });
        page.room_annotations = crate::room_labels::observe(&page.primitives)
            .unwrap()
            .records;
        rooms["rooms"][0]["labelSourceId"] = json!("name");
        let entries = measure(&page, &rooms, &parts, true).unwrap();
        assert_eq!(
            entries[0]["annotationBasis"],
            "AlignedOffsetPairInSingleRoom"
        );
        assert_eq!(entries[0]["roomId"], "A");
        assert_eq!(entries[0]["label"], "Landing");
        assert!(measure(&page, &rooms, &parts, false).is_none());
        for mode in 0..6 {
            let mut copy = page.clone();
            let mut result = rooms.clone();
            match mode {
                0 => {
                    result["rooms"][0]["labelSourceId"] = json!("other");
                }
                1 => {
                    result["rooms"][0]["polygon"][0]["x"] = json!(4.95);
                    result["rooms"][0]["polygon"][3]["x"] = json!(4.95);
                }
                2 => copy.primitives.last_mut().unwrap().layer = Some("TEXT".into()),
                3 => {
                    if let Shape::Text { at, .. } = &mut copy.primitives.last_mut().unwrap().shape {
                        at.x += 0.1;
                    }
                }
                4 => copy.primitives.push(Primitive {
                    id: "competing-outline".into(),
                    layer: Some("NET FLOOR AREA".into()),
                    stroke_width: None,
                    layer_category_override: None,
                    shape: Shape::Polyline {
                        closed: true,
                        filled: false,
                        points: vec![Point::new(7., 7.), Point::new(11., 8.), Point::new(7., 8.)],
                    },
                }),
                _ => copy.primitives.push(Primitive {
                    id: "extra".into(),
                    layer: Some("NET FLOOR AREA".into()),
                    stroke_width: None,
                    layer_category_override: None,
                    shape: Shape::Text {
                        at: Point::new(18., 12.),
                        height: 2.,
                        value: "3 m²".into(),
                    },
                }),
            }
            copy.room_annotations = crate::room_labels::observe(&copy.primitives)
                .unwrap()
                .records;
            assert!(
                measure(&copy, &result, &parts, true).is_none(),
                "mode {mode}"
            );
        }
    }
    #[test]
    fn extended_tick_proof_preserves_floor_areas_with_a_total_budget() {
        let (mut page, rooms, parts) = fixture();
        page.calibration_source_ids = (0..164).map(|n| format!("tick-{n}")).collect();
        assert!(measure_versioned(&page, &rooms, &parts, true, false).is_none());
        let records = measure_versioned(&page, &rooms, &parts, true, true).unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0]["scaleSourceIds"].as_array().unwrap().len(), 164);
        page.calibration_source_ids = (0..513).map(|n| format!("tick-{n}")).collect();
        assert!(measure_versioned(&page, &rooms, &parts, true, true).is_none());
    }
    #[test]
    fn floor_area_never_replaces_a_wall_axis_or_creates_a_room() {
        let (page, mut rooms, parts) = fixture();
        let axis = rooms["rooms"][0]["polygon"].clone();
        attach(&page, &mut rooms, &parts, false);
        assert_eq!(rooms["sourceNetAreas"].as_array().unwrap().len(), 3);
        assert_eq!(rooms["rooms"].as_array().unwrap().len(), 1);
        assert_eq!(rooms["rooms"][0]["polygon"], axis);
        assert_eq!(rooms["rooms"][0]["areaDrawingUnitsSquared"], 484.);
        assert!((rooms["rooms"][0]["netAreaSquareMeters"].as_f64().unwrap() - 4.).abs() < 1e-8);
        assert!(rooms["sourceNetAreas"][1]["roomId"].is_null());
    }
    #[test]
    fn unsupported_scale_text_gap_or_annotation_cannot_support_net_areas() {
        let (page, rooms, parts) = fixture();
        for mode in 0..7 {
            let mut p = page.clone();
            match mode {
                0 => p.units_to_millimeters = None,
                1 => p.units_to_millimeters = Some(120.),
                2 => p.room_annotations[0].area_square_meters = 2.,
                3 => {
                    p.primitives[4].shape = Shape::Text {
                        at: Point::new(15., 10.),
                        value: "4.2 m²".into(),
                        height: 2.,
                    }
                }
                4 => p.primitives[0].layer = Some("FURNITURE".into()),
                5 => {
                    let mut extra = p.primitives[..4].to_vec();
                    for a in &mut extra {
                        a.id.push('b');
                    }
                    p.primitives.extend(extra);
                }
                _ => {
                    p.primitives.remove(2);
                }
            }
            assert!(measure(&p, &rooms, &parts, true).is_none(), "mode {mode}");
        }
        assert!(measure(&page, &rooms, &parts[3..], false).is_none());
        assert!(measure(&page, &rooms, &[], false).is_none());
    }
    #[test]
    fn avoid_equipment_and_ambiguous_room_names() {
        let (page, _, _) = fixture();
        let ring = outlines(&page.primitives).unwrap().remove(0);
        let anchor = Point::new(15., 10.);
        let make = |layer: &str, label: &str, y: f64| Primitive {
            id: label.to_string(),
            layer: Some(layer.into()),
            shape: Shape::Text {
                at: Point::new(15., y),
                value: label.into(),
                height: 2.,
            },
            stroke_width: None,
            layer_category_override: None,
        };
        let shelf = make("Draft", "Shelf", 8.);
        let room = make("NET FLOOR AREA", "Store", 7.);
        let other = make("NET FLOOR AREA", "Second", 7.25);
        assert_eq!(
            aligned_name([&shelf, &room].into_iter(), &ring, anchor, 2.)
                .unwrap()
                .id,
            "Store"
        );
        assert!(aligned_name([&shelf, &room, &other].into_iter(), &ring, anchor, 2.).is_none());
    }
    #[test]
    fn room_concavity_and_self_crossing_are_rejected() {
        let p = Point::new;
        let axis = [
            p(0., 0.),
            p(10., 0.),
            p(10., 10.),
            p(6., 10.),
            p(6., 6.),
            p(4., 6.),
            p(4., 10.),
            p(0., 10.),
        ];
        assert!(!contained(
            &[p(1., 1.), p(9., 1.), p(9., 9.), p(1., 9.)],
            &axis
        ));
        assert!(
            Ring {
                points: vec![p(0., 0.), p(10., 9.), p(10., 0.), p(0., 7.)],
                ..Default::default()
            }
            .area()
            .is_none()
        );
        assert!(ratio("Målestokk 1 : 25").is_some());
        for bad in ["Drawing 1:25", "1:0", "1:25/100", "1:25 extra"] {
            assert!(ratio(bad).is_none());
        }
    }
}
