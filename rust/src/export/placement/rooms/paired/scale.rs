//! Centreline area is different from a net floor area. A raw dimension
//! number has no unit. Use it only when anchored to two measured graph
//! nodes and independently corroborated by multiple metric area tags.
use super::{Graph, HashSet, LayerKind, PageScan, Point, Shape, Value, json};

struct Stroke<'a> {
    id: &'a str,
    layer: &'a str,
    a: Point,
    b: Point,
    pen: f64,
}

fn dimensions<'a>(
    page: &'a PageScan,
    graph: &Graph,
    work: &mut usize,
) -> Option<(f64, Vec<&'a str>)> {
    let mut lines = Vec::new();
    let mut labels = Vec::new();
    for p in &page.primitives {
        if p.id.contains(":clip:") || p.layer_kind() != LayerKind::Dimension {
            continue;
        }
        let layer = p.layer.as_deref()?;
        match &p.shape {
            Shape::Line { start, end } if p.stroke_width.is_some_and(|w| w > 0.) => {
                lines.push(Stroke {
                    id: &p.id,
                    layer,
                    a: *start,
                    b: *end,
                    pen: p.stroke_width?,
                });
            }
            Shape::Text { value, at, height } if *height > 0. && value.len() <= 10 => {
                if let Ok(n) = value.trim().parse::<u32>()
                    && n > 0
                {
                    labels.push((p.id.as_str(), layer, *at, *height, f64::from(n)));
                }
            }
            _ => {}
        }
    }
    let mut ids = Vec::new();
    let mut k = None::<f64>;
    for (id, layer, at, height, number) in labels {
        *work = work.checked_sub(lines.len())?;
        let mut found = None;
        for l in &lines {
            let axis = (l.b - l.a).unit();
            let length = l.a.distance(l.b);
            let d = at - (l.a + l.b) * 0.5;
            if l.layer != layer
                || length < 10. * height
                || l.pen > height * 0.1
                || d.dot(axis).abs() > 3. * height
                || d.cross(axis).abs() > 1.5 * height
            {
                continue;
            }
            let eps = 0.005 * l.pen;
            let mut source = vec![id, l.id];
            let mut anchors = Vec::new();
            for tip in [l.a, l.b] {
                *work = work.checked_sub(lines.len())?;
                for w in &lines {
                    if w.layer != layer || (w.pen - l.pen).abs() > eps {
                        continue;
                    }
                    let anchor = if w.a.distance(tip) <= eps {
                        w.b
                    } else if w.b.distance(tip) <= eps {
                        w.a
                    } else {
                        continue;
                    };
                    if (anchor - tip).dot(axis).abs() > eps || anchor.distance(tip) < height {
                        continue;
                    }
                    *work = work.checked_sub(graph.nodes.len())?;
                    if graph.nodes.iter().any(|p| p.distance(anchor) <= eps) {
                        anchors.push(anchor);
                        source.push(w.id);
                    }
                }
            }
            if let [a, b] = anchors.as_slice()
                && (*b - *a - (l.b - l.a)).norm() <= eps
                && found.replace((number / length, source)).is_some()
            {
                return None;
            }
        }
        let (ratio, sources) = found?;
        if k.is_some_and(|prev| (prev - ratio).abs() > ratio * 1e-5) {
            return None;
        }
        k.get_or_insert(ratio);
        ids.extend(sources);
    }
    Some((k?, ids))
}

pub(in crate::export::placement::rooms) fn measure(
    page: &PageScan,
    graph: &Graph,
    rooms: &mut [Value],
    work: &mut usize,
) {
    if rooms.is_empty() {
        return;
    }
    let explicit = page
        .units_to_millimeters
        .filter(|k| k.is_finite() && *k > 0.);
    let (mm, mut sources, basis) = if let Some(mm) = explicit {
        if page.calibration_source_ids.is_empty() {
            return;
        }
        (
            mm,
            page.calibration_source_ids.clone(),
            "ExplicitCalibration",
        )
    } else {
        if rooms.len() < 2 || !page.calibration_source_ids.is_empty() {
            return;
        }
        let Some((mm, ids)) = dimensions(page, graph, work) else {
            return;
        };
        (
            mm,
            ids.into_iter().map(str::to_owned).collect(),
            "DimensionAndPrintedAreas",
        )
    };
    let mut votes = HashSet::new();
    for room in rooms.iter() {
        let Some(area) = room["areaDrawingUnitsSquared"].as_f64() else {
            return;
        };
        let m2 = area * (mm / 1000.).powi(2);
        if !m2.is_finite() || m2 <= 0. {
            return;
        }
        if explicit.is_none() {
            let Some(printed) = room["printedAreaSquareMeters"].as_f64() else {
                return;
            };
            if (printed - m2).abs() > 0.05001 {
                return;
            }
            let Some([id]) = room["areaSourceIds"].as_array().map(Vec::as_slice) else {
                return;
            };
            let Some(id) = id.as_str() else {
                return;
            };
            if sources.iter().any(|s| s == id) {
                return;
            }
            votes.insert(printed.to_bits());
            sources.push(id.to_owned());
        }
    }
    if (explicit.is_none() && votes.len() < 2) || sources.len() > 128 {
        return;
    }
    sources.sort_unstable();
    sources.dedup();
    for room in rooms {
        let area = room["areaDrawingUnitsSquared"].as_f64().unwrap();
        room["axisAreaSquareMeters"] = json!(area * (mm / 1000.).powi(2));
        room["scaleBasis"] = json!(basis);
        room["scaleSourceIds"] = json!(sources);
        room["millimetersPerDrawingUnit"] = json!(mm);
    }
}
