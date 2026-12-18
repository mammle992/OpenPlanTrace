//! Measure both opposing ink faces directly. The original pairing may
//! choose an adjacent cabinet or insulation rail, especially after rotation.
use super::*;
use crate::model::OpeningEvidence;

#[derive(Clone, Copy)]
enum Mode {
    Masonry,
    Heavy,
    Outlines,
}

#[derive(Clone)]
struct Pair {
    wall: Wall,
    frame: Frame,
    complete: bool,
}

// Finite stock only. If both frame rails return into a cross-cap very
// slightly inside the face ends, the cap takes precedence. Leave a boxed
// shaft or other inner frame clear by clipping to its outermost face.
fn bounded(
    mut p: Pair,
    lines: &[Stroke<'_>],
    layer: &str,
    proof: &mut Vec<String>,
) -> Option<Pair> {
    let f = &p.frame;
    let mut caps = [None; 2];
    let mut cuts: Vec<(f64, f64, &str)> = vec![];
    for s in lines {
        if s.p.stroke_width.is_none() {
            continue;
        }
        let a = f.at(s.a);
        let b = f.at(s.b);
        let (lo, hi) = (a.x.min(b.x), a.x.max(b.x));
        if hi < -EPS || lo > f.len + EPS {
            continue;
        }
        if (a.x - b.x).abs() < EPS
            && s.p.layer.as_deref() == Some(layer)
            && (a.y.min(b.y) + 0.5).abs() < EPS
            && (a.y.max(b.y) - 0.5).abs() < EPS
        {
            for (i, dist) in [a.x, f.len - a.x].into_iter().enumerate() {
                if dist > EPS && dist <= 0.035 {
                    caps[i] = Some((a.x, s.p.id.as_str()));
                }
            }
        }
        if (a.y - b.y).abs() < EPS
            && a.y.abs() < 0.5 - EPS
            && hi - lo > 0.65
            && s.p.layer.as_deref() != Some(layer)
        {
            cuts.push((lo, hi, s.p.id.as_str()));
            if cuts.len() > 16 {
                return None;
            }
        }
    }
    let (mut start, mut end) = (0., f.len);
    for (i, cap) in caps.into_iter().enumerate() {
        let Some((x, id)) = cap else { continue };
        let mut adjacent = cuts.iter().filter(|(lo, hi, _)| {
            (if i == 0 {
                (*hi - x).abs()
            } else {
                (*lo - x).abs()
            }) < EPS
        });
        let (Some(a), Some(b)) = (adjacent.next(), adjacent.next()) else {
            return None;
        };
        if a.2 == b.2 {
            return None;
        }
        if i == 0 {
            start = x
        } else {
            end = x
        }
        proof.extend([id.to_owned(), a.2.to_owned(), b.2.to_owned()]);
    }
    // Use the overlap with the measured span, not the length of an
    // adjacent room's annotation. A short tick outside the face pair
    // extending partly inside the corner is not an inset. Two parallel
    // sides of one box may straddle that same end and need a real trim.
    for &(lo, hi, id) in &cuts {
        if hi <= start + EPS || lo >= end - EPS {
            continue;
        }
        let intrusion = hi.min(end) - lo.max(start);
        if intrusion < 0.65
            && (lo < start || hi > end)
            && cuts.iter().filter(|(_, _, other)| *other == id).count() == 1
        {
            continue;
        }
        if !(0.7..1.8).contains(&(hi - lo)) {
            return None;
        }
        let source = lines
            .iter()
            .filter(|s| s.p.id == id)
            .map(|s| (f.at(s.a), f.at(s.b)));
        let mut sides = [false; 4];
        for (a, b) in source {
            if (a.y - b.y).abs() < EPS
                && (a.x.min(b.x) - lo).abs() < EPS
                && (a.x.max(b.x) - hi).abs() < EPS
                && (0.3..0.5).contains(&a.y.abs())
            {
                sides[usize::from(a.y > 0.)] = true;
            }
            if (a.x - b.x).abs() < EPS && a.y.min(b.y) < -0.3 && a.y.max(b.y) > 0.3 {
                if (a.x - lo).abs() < EPS {
                    sides[2] = true
                }
                if (a.x - hi).abs() < EPS {
                    sides[3] = true
                }
            }
        }
        if !sides.into_iter().all(|x| x) {
            return None;
        }
        if lo - start >= end - hi {
            end = lo
        } else {
            start = hi
        }
        proof.push(id.to_owned());
    }
    if end - start < 3. || end - start < 0.65 * f.len {
        return None;
    }
    p.wall.start = f.start + f.axis * (start * f.t);
    p.wall.end = f.start + f.axis * (end * f.t);
    p.frame.start = p.wall.start;
    p.frame.len = end - start;
    Some(p)
}

fn pair(a: Stroke<'_>, b: Stroke<'_>, page: u32, mode: Mode) -> Option<Pair> {
    if a.p.id == b.p.id || a.p.layer != b.p.layer || a.p.stroke_width != b.p.stroke_width {
        return None;
    }
    let axis = (a.b - a.a).unit();
    let delta = b.b - b.a;
    let l = axis.dot(delta);
    let normal = Point::new(-axis.y, axis.x);
    let offset = normal.dot(b.a - a.a);
    let t = offset.abs();
    let pen = a.p.stroke_width?;
    if t < 2.5 * pen || normal.dot(delta).abs() > EPS * t {
        return None;
    }
    let p = axis.dot(b.a - a.a);
    let q = p + l;
    let start = p.min(q).max(0.);
    let end = p.max(q).min(a.a.distance(a.b));
    if end - start < 3. * t {
        return None;
    }
    match mode {
        Mode::Heavy if l >= 0. || t > 11. * pen => return None,
        Mode::Outlines if l <= 0. || !(6.0..=32.).contains(&(t / pen)) => return None,
        Mode::Masonry if l >= 0. || draw_path(&a.p.id) != draw_path(&b.p.id) || t < 5. * pen => {
            return None;
        }
        _ => (),
    }
    let middle = a.a + normal * (offset * 0.5);
    let w = Wall {
        id: String::new(),
        page,
        start: middle + axis * start,
        end: middle + axis * end,
        thickness: t,
        body: BodyEvidence::ParallelFaces,
        curve: None,
        requires_review: true,
        source_ids: vec![a.p.id.clone(), b.p.id.clone()],
    };
    Some(Pair {
        complete: p.min(q).abs() < EPS * t && (p.max(q) - a.a.distance(a.b)).abs() < EPS * t,
        frame: Frame {
            start: w.start,
            axis,
            t,
            len: (end - start) / t,
        },
        wall: w,
    })
}

// A dimension extension line can coincide exactly with a frame end.
// Measure both full thickness caps independently of the selected line IDs.
fn caps(page: &PageScan, layer: &str) -> Option<[String; 2]> {
    let mut budget = MAX_WORK;
    for w in page
        .openings
        .iter()
        .filter(|o| o.evidence == OpeningEvidence::FiniteWindowAssembly)
    {
        let Some(host) = page
            .walls
            .iter()
            .find(|p| p.id == w.host_wall_id && p.curve.is_none() && p.thickness > 0.)
        else {
            continue;
        };
        let axis = (w.end - w.start).unit();
        let shift = Point::new(-axis.y, axis.x) * (host.thickness * 0.5);
        let eps = EPS * host.thickness;
        let mut ends = [None, None];
        for p in &page.primitives {
            budget = budget.checked_sub(1)?;
            if p.layer.as_deref() != Some(layer)
                || p.stroke_width.is_none()
                || !p.id.starts_with("pdf:")
                || p.id.contains(":clip:")
            {
                continue;
            }
            for (a, b) in segment_iter(&p.shape) {
                budget = budget.checked_sub(1)?;
                for (i, x) in [w.start, w.end].into_iter().enumerate() {
                    if (a.distance(x + shift) < eps && b.distance(x - shift) < eps)
                        || (a.distance(x - shift) < eps && b.distance(x + shift) < eps)
                    {
                        ends[i].get_or_insert(p.id.as_str());
                    }
                }
            }
        }
        if let [Some(a), Some(b)] = ends
            && a != b
        {
            return Some([a.to_owned(), b.to_owned()]);
        }
    }
    None
}

// An unclassified drafting layer can be inferred from stock caps that
// participate in independently confirmed swing doors and window frames.
fn common_layer(page: &PageScan) -> Option<(&str, Vec<String>)> {
    if page.openings.len() > 100 || page.openings.len() < 3 {
        return None;
    }
    let mut ids = BTreeMap::new();
    for p in &page.primitives {
        if p.stroke_width.is_some()
            && p.layer_category_override.is_none()
            && p.layer_kind() == LayerKind::Unknown
        {
            ids.insert(p.id.as_str(), p.layer.as_deref()?);
        }
    }
    let mut layers = BTreeMap::<&str, (BTreeSet<&str>, BTreeSet<&str>)>::new();
    for o in &page.openings {
        if o.source_ids.len() > 128 {
            return None;
        }
        for i in &o.source_ids {
            let Some(&layer) = ids.get(i.as_str()) else {
                continue;
            };
            let (doors, sources) = layers.entry(layer).or_default();
            match o.evidence {
                OpeningEvidence::FiniteJambSwing if o.swing_observations.len() == 1 => {
                    let arc = o.swing_observations[0].arc_source_id.as_str();
                    if ids.get(arc).is_none_or(|&s| s == layer) {
                        continue;
                    }
                    doors.insert(arc);
                    sources.insert(arc);
                }
                _ => continue,
            }
            sources.insert(i);
        }
    }
    if layers.len() > 12 {
        return None;
    }
    let mut qualifying = layers
        .into_iter()
        .filter(|(_, (d, s))| d.len() >= 2 && s.len() <= 48)
        .filter_map(|(layer, (_, s))| Some((layer, s, caps(page, layer)?)));
    let (layer, ids, returns) = qualifying.next()?;
    if qualifying.next().is_some() {
        return None;
    }
    Some((
        layer,
        ids.into_iter().map(str::to_owned).chain(returns).collect(),
    ))
}

fn family(pairs: &[Pair], mode: Mode) -> Option<Vec<&Pair>> {
    // Require three repeated sections. The widest is a perimeter gauge,
    // observed orthogonally to at least one internal section.
    let mut groups: Vec<Vec<&Pair>> = vec![];
    let mut sorted: Vec<_> = pairs.iter().collect();
    sorted.sort_by(|p, q| p.frame.t.total_cmp(&q.frame.t));
    for p in sorted {
        if let Some(prev) = groups.last_mut()
            && (p.frame.t / prev[0].frame.t - 1.).abs() < 0.03
        {
            prev.push(p)
        } else {
            groups.push(vec![p])
        }
    }
    let valid: Vec<_> = groups.iter().filter(|g| g.len() >= 3).collect();
    let (small, big) = (*valid.first()?, *valid.last()?);
    let scale = small[0].frame.t;
    let ratio = big[0].frame.t / scale;
    let middle = groups.iter().find(|g| {
        let r = g[0].frame.t / scale;
        match mode {
            Mode::Heavy => (1.90..2.10).contains(&r) && (2.90..3.10).contains(&ratio),
            Mode::Outlines => {
                g.len() >= 3 && (1.45..1.95).contains(&r) && (3.2..4.3).contains(&ratio)
            }
            _ => false,
        }
    })?;
    let mut proof = vec![];
    for g in [small, middle, big] {
        proof.extend(g.iter().take(3).copied());
    }
    if !proof
        .iter()
        .any(|b| b.frame.axis.dot(proof[0].frame.axis).abs() < EPS)
    {
        return None;
    }
    Some(proof)
}

fn layerless(page: &PageScan) -> Option<f64> {
    let mut widths = vec![];
    for p in &page.primitives {
        if p.layer.is_some() || p.layer_category_override.is_some() {
            return None;
        }
        if matches!(p.shape, Shape::Line { .. })
            && let Some(t) = p.stroke_width
        {
            widths.push(t);
        }
    }
    widths.sort_by(f64::total_cmp);
    let t = *widths.last()?;
    let n = widths.iter().rev().take_while(|&&v| v == t).count();
    if n < 20 || n * 8 > widths.len() || widths[widths.len() / 2] > 0.5 * t {
        return None;
    }
    Some(t)
}

fn supported(
    pair: &Pair,
    lines: &[Stroke<'_>],
    mode: Mode,
    proof: &mut Vec<String>,
    broad: bool,
) -> bool {
    let f = &pair.frame;
    let mut contacts = [false; 2];
    let mut frame_end = false;
    let mut lining = 0;
    for s in lines {
        let a = f.at(s.a);
        let b = f.at(s.b);
        if a.x.max(b.x) < -EPS
            || a.x.min(b.x) > f.len + EPS
            || a.y.min(b.y) > 0.5 + EPS
            || a.y.max(b.y) < -0.5 - EPS
        {
            continue;
        }
        if aperture(s.p) {
            if f.intrudes(s.a, s.b) {
                return false;
            }
            if (a.x - b.x).abs() < EPS
                && (a.y - b.y).abs() > 0.1
                && a.y.min(b.y) <= 0.
                && a.y.max(b.y) >= 0.
                && !frame_end
            {
                frame_end = true;
                proof.push(s.p.id.clone());
            }
        }
        if (a.x - b.x).abs() < EPS && (a.y - b.y).abs() > 0.5 {
            for (i, at) in [0., f.len].into_iter().enumerate() {
                if !contacts[i]
                    && (a.x - at).abs() < EPS
                    && s.p.stroke_width.is_some()
                    && (!matches!(mode, Mode::Masonry) || masonry(s.p))
                {
                    contacts[i] = true;
                    proof.push(s.p.id.clone());
                }
            }
        }
        if (a.y - b.y).abs() > EPS || a.y.abs() >= 0.5 - EPS {
            continue;
        }
        let run = a.x.max(b.x).min(f.len) - a.x.min(b.x).max(0.);
        if run < 0.65 {
            continue;
        }
        // A single continuous light insulation line at a third of a
        // three-leaf section differs from repeated central glazing rails.
        if matches!(mode, Mode::Heavy)
            && (a.y.abs() - 1. / 6.).abs() < 0.025
            && run > f.len - 0.01
            && s.p.stroke_width.is_some_and(|v| v < f.t * 0.04)
        {
            lining += 1;
            proof.push(s.p.id.clone());
        } else {
            return false;
        }
    }
    match mode {
        Mode::Masonry => pair.complete && frame_end && contacts.iter().any(|&v| v),
        Mode::Heavy => lining == usize::from(broad),
        Mode::Outlines => contacts.iter().any(|&v| v),
    }
}

pub(in crate::placement) fn paired_strokes(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    if page.pdf_input.is_none()
        || page.primitives.len() > 30000
        || page
            .primitives
            .iter()
            .any(|p| p.layer_category_override.is_some())
    {
        return vec![];
    }
    let heavy = layerless(page);
    let named = page.primitives.iter().any(masonry);
    let common = if named || heavy.is_some() {
        None
    } else {
        common_layer(page)
    };
    let mode = if named {
        Mode::Masonry
    } else if heavy.is_some() {
        Mode::Heavy
    } else if common.is_some() {
        Mode::Outlines
    } else {
        return vec![];
    };
    let mut lines = vec![];
    let mut rails = vec![];
    let mut guards = aperture_guard(page);
    for p in &page.primitives {
        if !p.id.starts_with("pdf:") {
            continue;
        }
        if let Shape::Image { min, max } = p.shape {
            guards.push([min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)]);
        }
        let rail = p.stroke_width.is_some_and(|t| t > 0.)
            && matches!(p.shape, Shape::Line { .. })
            && !p.id.contains(":clip:")
            && match mode {
                Mode::Heavy => p.stroke_width == heavy,
                Mode::Masonry => masonry(p),
                Mode::Outlines => p.layer.as_deref() == common.as_ref().map(|x| x.0),
            };
        for (a, b) in segment_iter(&p.shape) {
            if a == b {
                continue;
            }
            let l = Stroke { p, a, b };
            if !named || masonry(p) || aperture(p) || p.stroke_width.is_some() {
                lines.push(l);
            }
            if rail {
                rails.push(l);
            }
            if lines.len() > 40000 || rails.len() > 1024 {
                return vec![];
            }
        }
    }
    let mut pairs = vec![];
    for (i, &a) in rails.iter().enumerate() {
        for &b in &rails[..i] {
            if let Some(p) = pair(a, b, page.page_number, mode) {
                pairs.push(p);
                if pairs.len() > 256 || pairs.len() * (lines.len() + guards.len()) > MAX_WORK {
                    return vec![];
                }
            }
        }
    }
    let learned = common.as_ref().map(|x| x.0);
    let mut evidence = common.map_or_else(Vec::new, |x| x.1);
    let family = if named {
        vec![]
    } else if let Some(family) = family(&pairs, mode) {
        family
    } else {
        return vec![];
    };
    for p in &family {
        evidence.extend(p.wall.source_ids.clone())
    }
    let mut out = vec![];
    for p in &pairs {
        let mut proof = evidence.clone();
        if named {
            let mut parallel = false;
            let mut perpendicular = false;
            for other in &pairs {
                if (other.frame.t / p.frame.t - 1.).abs() > EPS
                    || p.wall
                        .source_ids
                        .iter()
                        .any(|v| other.wall.source_ids.contains(v))
                {
                    continue;
                }
                let cos = p.frame.axis.dot(other.frame.axis).abs();
                if cos < EPS && !perpendicular {
                    perpendicular = true
                } else if cos > 1. - EPS && !parallel {
                    parallel = true
                } else {
                    continue;
                }
                proof.extend(other.wall.source_ids.clone());
            }
            if !parallel || !perpendicular {
                continue;
            }
        } else if !family
            .iter()
            .any(|q| (q.frame.t / p.frame.t - 1.).abs() < 0.03)
        {
            continue;
        }
        // The three-layer outer gauge must also exhibit a separate,
        // lighter lining face. This excludes thick empty symbol borders.
        let broad = matches!(mode, Mode::Heavy) && p.frame.t > 2.5 * family[0].frame.t;
        let trimmed;
        let p = if let Some(layer) = learned {
            let Some(q) = bounded(p.clone(), &lines, layer, &mut proof) else {
                continue;
            };
            trimmed = q;
            &trimmed
        } else {
            p
        };
        let w = &p.wall;
        let quad = corners(w.start, w.end, w.thickness);
        if guards.iter().any(|q| overlaps(quad, *q, 1e-7))
            || !supported(p, &lines, mode, &mut proof, broad)
        {
            continue;
        }
        proof.extend(w.source_ids.clone());
        out.push((w.clone(), proof));
    }
    out
}

#[cfg(test)]
mod checks {
    use super::*;

    fn line(i: usize, start: Point, end: Point, layer: &str) -> Primitive {
        Primitive {
            id: format!("pdf:p1:path:1:subpath:{i}"),
            shape: Shape::Line { start, end },
            layer: Some(layer.into()),
            stroke_width: Some(1.),
            layer_category_override: None,
        }
    }
    #[test]
    fn true_frame_return_survives_rotation_and_absent_wall_seed() {
        for angle in [0., std::f64::consts::PI, 1.33] {
            let (mut page, _) = super::super::tests::example();
            page.walls.clear();
            let x = Point::new(angle.cos(), angle.sin());
            let y = Point::new(-x.y, x.x);
            let p = |a, b| Point::new(500., 500.) + x * a + y * b;
            for (a, b) in [
                (p(0., 0.), p(60., 0.)),
                (p(60., 8.), p(0., 8.)),
                (p(60., 0.), p(60., -15.)),
                (p(90., 0.), p(145., 0.)),
                (p(145., 8.), p(90., 8.)),
                (p(190., 0.), p(190., 55.)),
                (p(198., 55.), p(198., 0.)),
            ] {
                page.primitives
                    .push(line(page.primitives.len(), a, b, "A-Wall-Brick"));
            }
            assert!(paired_strokes(&page).is_empty());
            page.primitives
                .push(line(10, p(0., 2.), p(0., 6.), "Window"));
            let got = paired_strokes(&page);
            assert_eq!(got.len(), 1);
            assert!((got[0].0.thickness - 8.).abs() < 1e-6);
            assert_eq!(got[0].0.source_ids.len(), 2);
            page.primitives
                .push(line(11, p(1., 4.), p(40., 4.), "Window"));
            assert!(paired_strokes(&page).is_empty());
            page.primitives.pop();
            page.primitives[1].stroke_width = None;
            assert!(paired_strokes(&page).is_empty());
        }
    }

    #[test]
    fn distinct_heavy_faces_limit_stock_to_shared_interval_and_reject_panes() {
        let p = Point::new;
        let a = line(1, p(0., 0.), p(90., 0.), "");
        let b = line(2, p(85., 9.), p(4., 9.), "");
        let c = line(3, p(30., 4.), p(50., 4.), "");
        let stroke = |p: &Primitive| match p.shape {
            Shape::Line { start, end } => (start, end),
            _ => unreachable!(),
        };
        let s = [&a, &b, &c].map(|p| {
            let (a, b) = stroke(p);
            Stroke { p, a, b }
        });
        let w = pair(s[0], s[1], 1, Mode::Heavy).unwrap();
        assert_eq!(w.wall.start, p(4., 4.5));
        assert_eq!(w.wall.end, p(85., 4.5));
        assert!(!supported(&w, &s, Mode::Heavy, &mut vec![], true));
        assert!(!supported(&w, &s[..2], Mode::Heavy, &mut vec![], true));
        assert!(family(&[w], Mode::Heavy).is_none());
        assert!(pair(s[0], s[1], 1, Mode::Outlines).is_none());
    }

    #[test]
    fn stock_cap_must_meet_two_frame_rails_before_trimming() {
        let p = Point::new;
        let lines = [
            line(1, p(0., 0.), p(60., 0.), "solid"),
            line(2, p(0., 9.), p(60., 9.), "solid"),
            line(3, p(0.2, 0.), p(0.2, 9.), "solid"),
            line(4, p(-20., 4.), p(0.2, 4.), "frame"),
            line(5, p(-20., 5.), p(0.2, 5.), "frame"),
            line(6, p(58., 4.5), p(67., 4.5), "grid"),
        ];
        let s = lines.each_ref().map(|p| {
            let Shape::Line { start: a, end: b } = p.shape else {
                unreachable!()
            };
            Stroke { p, a, b }
        });
        let strip = pair(s[0], s[1], 1, Mode::Outlines).unwrap();
        assert!(bounded(strip.clone(), &s[..4], "solid", &mut vec![]).is_none());
        let mut proof = vec![];
        let clipped = bounded(strip, &s, "solid", &mut proof).unwrap();
        assert!((clipped.wall.start.x - 0.2).abs() < 1e-8);
        assert_eq!(proof.len(), 3);
        assert_eq!(clipped.wall.end, p(60., 4.5));
    }

    #[test]
    fn overlong_dimension_ticks_cannot_replace_either_window_return() {
        let (mut page, _) = super::super::tests::example();
        let p = Point::new;
        page.walls[0].thickness = 10.;
        page.openings.push(serde_json::from_value(serde_json::json!({
            "id":"opening","page":1,"kind":"Window","operation":"Fixed",
            "hostWallId":page.walls[0].id,"hostWallIds":[page.walls[0].id],
            "start":{"x":40.,"y":30.},"end":{"x":40.,"y":65.},
            "hinge":null,"sourceIds":["grid"],"evidence":"FiniteWindowAssembly","requiresReview":true
        })).unwrap());
        for y in [30., 65.] {
            page.primitives
                .push(line(page.primitives.len(), p(32., y), p(48., y), "grid"));
            page.primitives
                .push(line(page.primitives.len(), p(35., y), p(45., y), "shell"));
        }
        assert!(caps(&page, "grid").is_none());
        assert!(caps(&page, "shell").is_some());
        page.primitives.pop();
        assert!(caps(&page, "shell").is_none());
    }

    #[test]
    fn do_not_truncate_isolated_inner_ink_into_a_wall() {
        let p = Point::new;
        let items = [
            line(1, p(0., 0.), p(80., 0.), "solid"),
            line(2, p(0., 10.), p(80., 10.), "solid"),
            line(3, p(62., 1.), p(73., 1.), "insert"),
            line(3, p(62., 9.), p(73., 9.), "insert"),
            line(3, p(62., 9.), p(62., 1.), "insert"),
            line(3, p(73., 9.), p(73., 1.), "insert"),
        ];
        let s = items.each_ref().map(|p| {
            let Shape::Line { start: a, end: b } = p.shape else {
                unreachable!()
            };
            Stroke { p, a, b }
        });
        let strip = pair(s[0], s[1], 1, Mode::Outlines).unwrap();
        assert!(bounded(strip.clone(), &s[..5], "solid", &mut vec![]).is_none());
        let clipped = bounded(strip, &s, "solid", &mut vec![]).unwrap();
        assert!((clipped.wall.end.x - 62.).abs() < 1e-8);
        let mut short = s;
        short[0].b.x = 65.;
        short[1].b.x = 65.;
        let strip = pair(short[0], short[1], 1, Mode::Outlines).unwrap();
        let clipped = bounded(strip, &short, "solid", &mut vec![]).unwrap();
        assert!((clipped.wall.end.x - 62.).abs() < 1e-8);
    }
}
