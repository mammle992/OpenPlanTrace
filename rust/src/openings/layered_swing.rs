//! A boxed open leaf ends at the moving tip of a swing. Its thickness
//! points along the threshold. Measure the opening between two end caps
//! on the wall layer and keep the unprojected arc for source review.
use super::*;

#[derive(Clone, Copy)]
struct Stroke<'a> {
    p: &'a Primitive,
    a: Point,
    b: Point,
}

fn visible(p: &Primitive) -> bool {
    p.stroke_width.is_some_and(|w| w.is_finite() && w > 0.)
}

fn door_layer(p: &Primitive) -> bool {
    p.layer_kind() == LayerKind::Door
        && (p.layer_category_override.is_some()
            || p.layer_name()
                .split(|c: char| !c.is_alphanumeric())
                .all(|token| {
                    matches!(
                        layer_kind(Some(token)),
                        LayerKind::Door | LayerKind::Unknown
                    ) && !["cabinet", "casework", "cupboard", "wardrobe", "shower"]
                        .iter()
                        .any(|s| token.eq_ignore_ascii_case(s))
                }))
}

fn unique<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

struct Swing<'a> {
    panel: &'a Primitive,
    pivot: Point,
    shut: Point,
    axis: Point,
    radius: f64,
    obs: SwingObservation,
}

fn leaf<'a>(arc: &Primitive, panel: &'a Primitive) -> Option<Swing<'a>> {
    let Shape::Arc {
        center,
        radius: r,
        start_angle,
        sweep,
    } = arc.shape
    else {
        return None;
    };
    let Shape::Polyline {
        points,
        closed,
        filled: false,
    } = &panel.shape
    else {
        return None;
    };
    let corners = match points.as_slice() {
        [a, b, c, d] if *closed => [*a, *b, *c, *d],
        [a, b, c, d, e] if a == e => [*a, *b, *c, *d],
        _ => return None,
    };
    let end = |angle: f64| center + Point::new(angle.cos(), angle.sin()) * r;
    let tips = [end(start_angle), end(start_angle + sweep)];
    let tol = r * 0.005;
    let i = unique((0..4).filter(|&i| corners[i].distance(center) <= r * 0.017))?;
    let pivot = corners[i];
    let mut near = corners[(i + 1) % 4];
    let mut far = corners[(i + 3) % 4];
    let moving = corners[(i + 2) % 4];
    if near.distance(pivot) > far.distance(pivot) {
        std::mem::swap(&mut near, &mut far)
    }
    let t = near.distance(pivot);
    let axis = (near - pivot).unit();
    let len = far.distance(pivot);
    if !(0.022 * r..=0.07 * r).contains(&t)
        || (len - r).abs() > r * 0.018
        || (far - pivot).dot(axis).abs() > tol
        || (near + (far - pivot)).distance(moving) > tol
    {
        return None;
    }
    let shut = pivot + axis * len;
    let j = unique(
        (0..2).filter(|&j| tips[j].distance(moving) <= tol && tips[1 - j].distance(shut) <= tol),
    )?;
    // The analytic swing may have been fitted to a cubic. The maximum
    // tolerance here is only for leaf replay, never for joining walls.
    let leaf_tolerance = r / 16.;
    let fit = super::swing::LeafStrokes::from_primitives(std::iter::once(panel), r * 1.1)
        .fit(center, tips[j], leaf_tolerance)
        .ok()?;
    if fit.ids.is_empty() {
        return None;
    }
    Some(Swing {
        panel,
        pivot,
        shut,
        axis,
        radius: r,
        obs: SwingObservation {
            arc_source_id: arc.id.clone(),
            segment_source_ids: vec![],
            hinge: center,
            closed_tip: tips[1 - j],
            open_tip: tips[j],
            leaf_tolerance,
            open_leaf_source_ids: fit.ids,
            closed_leaf_source_ids: vec![],
        },
    })
}

pub(crate) fn measured_leaf(
    o: &Opening,
    sources: &std::collections::HashMap<&str, &Primitive>,
) -> bool {
    let [obs] = o.swing_observations.as_slice() else {
        return false;
    };
    let [id] = obs.open_leaf_source_ids.as_slice() else {
        return false;
    };
    let (Some(arc), Some(panel)) = (
        sources.get(obs.arc_source_id.as_str()),
        sources.get(id.as_str()),
    ) else {
        return false;
    };
    visible(arc)
        && visible(panel)
        && door_layer(arc)
        && door_layer(panel)
        && leaf(arc, panel).is_some_and(|s| s.obs == *obs)
}

struct Jamb<'a> {
    cap: Stroke<'a>,
    midpoint: Point,
    host: Wall,
    new: bool,
    proof: [&'a str; 3],
}

fn faces<'a>(
    cap: Stroke<'a>,
    lines: &[Stroke<'a>],
    outward: Point,
    eps: f64,
) -> Option<([&'a str; 3], f64)> {
    let thickness = cap.a.distance(cap.b);
    let face = |q: Point| {
        let mut hits = lines.iter().filter_map(|s| {
            if s.p.layer != cap.p.layer {
                return None;
            }
            let (a, b) = if q.distance(s.a) < q.distance(s.b) {
                (s.a, s.b)
            } else {
                (s.b, s.a)
            };
            (q.distance(a) <= eps * 0.5
                && (b - a).dot(outward) >= thickness * 0.25
                && (b - q).cross(outward).abs() <= eps
                && (b - a).unit().cross(outward).abs() < 0.01)
                .then_some((s.p.id.as_str(), (b - q).dot(outward)))
        });
        let first = hits.next()?;
        // Exact coincident wall pens witness the same finite continuation.
        hits.all(|(_, len)| (len - first.1).abs() < eps)
            .then_some(first)
    };
    let (f1, a) = face(cap.a)?;
    let (f2, b) = face(cap.b)?;
    Some(([f1, f2, cap.p.id.as_str()], a.min(b)))
}

struct Ink<'a> {
    lines: Vec<Stroke<'a>>,
    studs: Vec<Stroke<'a>>,
}

fn jamb<'a>(
    ink: &Ink<'a>,
    walls: &[Wall],
    point: Point,
    outward: Point,
    radius: f64,
    opts: &Options,
    id: String,
) -> Option<Jamb<'a>> {
    let eps = radius * 0.005;
    let cap = unique(ink.lines.iter().copied().filter(|s| {
        let t = s.a.distance(s.b);
        (0.085 * radius..=0.28 * radius).contains(&t)
            && (opts.min_wall_pair_separation..=opts.max_wall_pair_separation).contains(&t)
            && (s.a - point)
                .dot(outward)
                .abs()
                .max((s.b - point).dot(outward).abs())
                <= eps
            && point.distance(s.a).min(point.distance(s.b)) <= 0.23 * t
            && on_segment(point, s.a, s.b).0.distance(point) <= eps
    }))?;
    let thickness = cap.a.distance(cap.b);
    let midpoint = (cap.a + cap.b) * 0.5;
    // A finish may be interrupted by another annotation. An independently
    // capped stud pair inside the very same end plane can still witness
    // the core. Only the measured core can be added as a wall in that case.
    let (stock, (proof, length)) = if let Some(section) = faces(cap, &ink.lines, outward, eps) {
        (cap, section)
    } else {
        let core = unique(ink.studs.iter().copied().filter(|s| {
            let t = s.a.distance(s.b);
            (0.55 * thickness..=0.88 * thickness).contains(&t)
                && t >= opts.min_wall_pair_separation
                && [s.a, s.b].iter().all(|&p| {
                    (p - midpoint).dot(outward).abs() < eps * 0.5
                        && (p - midpoint).cross(outward).abs() < thickness * 0.45
                })
        }))?;
        (core, faces(core, &ink.studs, outward, eps)?)
    };
    let mut host = None;
    for w in walls {
        if w.curve.is_some() || w.thickness <= 0. {
            continue;
        }
        let axis = (w.end - w.start).unit();
        if axis.cross(outward).abs() > 0.01 {
            // An oblique fragment starting on this cap can collide with
            // a newly added jamb before its axis diverges. A transverse
            // return terminating against the face is a different joint.
            if axis.dot(outward).abs() > 0.7
                && [w.start, w.end].iter().any(|&end| {
                    (end - midpoint).dot(outward).abs() <= eps
                        && (end - midpoint).cross(outward).abs() < 0.5 * thickness
                        && ((w.start - end) + (w.end - end)).dot(outward) > eps
                })
            {
                return None;
            }
            continue;
        }
        let (l, r) = (
            (w.start - midpoint).dot(outward),
            (w.end - midpoint).dot(outward),
        );
        let near = if l < r { w.start } else { w.end };
        let offset = (near - midpoint).cross(outward).abs();
        if l.min(r) >= length - eps
            || l.max(r) <= eps
            || offset >= 0.5 * (thickness + w.thickness) - eps
        {
            continue;
        }
        // Reuse a measured outer face or its concentric stud core. A
        // conflicting axis or an overshoot must never create another body.
        if l.min(r).abs() > eps
            || w.thickness > thickness + eps
            || w.thickness < thickness * 0.5
            || offset + 0.5 * w.thickness > 0.5 * thickness + eps
            || w.body != BodyEvidence::ParallelFaces
        {
            return None;
        }
        if host.is_none_or(|other: &Wall| other.thickness < w.thickness) {
            host = Some(w)
        }
    }
    let new = host.is_none();
    let start = (stock.a + stock.b) * 0.5;
    let host = host.cloned().unwrap_or_else(|| Wall {
        id,
        page: 0,
        start,
        end: start + outward * length,
        thickness: stock.a.distance(stock.b),
        body: BodyEvidence::ParallelFaces,
        curve: None,
        source_ids: BTreeSet::from(proof)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        requires_review: true,
    });
    Some(Jamb {
        cap,
        midpoint,
        host,
        new,
        proof,
    })
}

fn overlaps(a: Point, b: Point, p: Point, q: Point, width: f64) -> bool {
    let axis = (b - a).unit();
    let (x, y) = ((p - a).dot(axis), (q - a).dot(axis));
    let (u, v) = ((p - a).cross(axis), (q - a).cross(axis));
    let margin = width * 0.06;
    x.max(y) > margin
        && x.min(y) < a.distance(b) - margin
        && u.min(v) <= width * 0.55
        && u.max(v) >= -width * 0.55
}

fn on_new_host(jamb: &Jamb<'_>, p: Point, q: Point) -> bool {
    jamb.new && overlaps(jamb.host.start, jamb.host.end, p, q, jamb.host.thickness)
}

struct Candidate<'a> {
    swing: Swing<'a>,
    left: Jamb<'a>,
    right: Jamb<'a>,
}

impl Candidate<'_> {
    fn intersects(&self, p: Point, q: Point) -> bool {
        overlaps(
            self.left.midpoint,
            self.right.midpoint,
            p,
            q,
            self.left.cap.a.distance(self.left.cap.b),
        )
    }

    // Two close-by doorways can share a short pier. Neither may claim
    // two copies of that material. Leave a shared unmeasured pier under
    // review until it can be owned once by both openings.
    fn conflicts(&self, other: &Self) -> bool {
        self.swing.panel.id == other.swing.panel.id
            || self.intersects(other.left.midpoint, other.right.midpoint)
            || [&self.left, &self.right].iter().any(|a| {
                a.new
                    && (other.intersects(a.host.start, a.host.end)
                        || [&other.left, &other.right].iter().any(|b| {
                            b.new
                                && (a.host.end - a.host.start)
                                    .unit()
                                    .dot((b.host.end - b.host.start).unit())
                                    .abs()
                                    > 0.99
                                && overlaps(
                                    a.host.start,
                                    a.host.end,
                                    b.host.start,
                                    b.host.end,
                                    a.host.thickness,
                                )
                        }))
            })
    }
}

/// Collect all proofs before committing any. In particular, a second arc
/// with an overlapping threshold cannot win by appearing earlier in the PDF.
pub(crate) fn append(
    page: &Page,
    walls: &mut Vec<Wall>,
    openings: &mut Vec<Opening>,
    opts: &Options,
) {
    let arcs: Vec<_> = page
        .primitives
        .iter()
        .filter(|p| {
            matches!(p.shape,Shape::Arc{radius,sweep,..}
            if (opts.min_opening_gap..=opts.max_opening_gap).contains(&radius)
            && (83.0..=91.).contains(&sweep.abs().to_degrees()))
                && visible(p)
                && p.layer.is_some()
                && door_layer(p)
        })
        .collect();
    if arcs.is_empty() {
        return;
    }
    let mut panels = Vec::new();
    let mut ink = Ink {
        lines: vec![],
        studs: vec![],
    };
    let mut obstacles = Vec::new();
    for p in &page.primitives {
        if p.layer.is_none() {
            continue;
        }
        match p.layer_kind() {
            LayerKind::Door
                if visible(p) && matches!(p.shape, Shape::Polyline { filled: false, .. }) =>
            {
                panels.push(p)
            }
            LayerKind::Wall | LayerKind::Window => {
                let structural = visible(p)
                    && p.layer_kind() == LayerKind::Wall
                    && !matches!(p.shape, Shape::Polyline { filled: true, .. })
                    && (p.layer_category_override.is_some()
                        || crate::layers::wall_name_roles(p.layer_name()).1);
                for (a, b) in segment_iter(&p.shape) {
                    obstacles.push((a, b));
                    if structural {
                        ink.lines.push(Stroke { p, a, b })
                    }
                }
            }
            LayerKind::Unknown
                if p.layer_category_override.is_none()
                    && visible(p)
                    && !matches!(p.shape, Shape::Polyline { filled: true, .. })
                    && p.layer_name()
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|s| {
                            s.eq_ignore_ascii_case("stud") || s.eq_ignore_ascii_case("studs")
                        }) =>
            {
                for (a, b) in segment_iter(&p.shape) {
                    obstacles.push((a, b));
                    ink.studs.push(Stroke { p, a, b });
                }
            }
            _ => {}
        }
    }
    let cost = panels.len()
        + 6 * (ink.lines.len() + ink.studs.len())
        + obstacles.len()
        + 3 * walls.len()
        + openings.len()
        + arcs.len();
    if arcs.len().saturating_mul(cost) > 8_000_000 {
        return;
    }
    let mut found = Vec::new();
    // Most drawings have no collision. Build the shared label index
    // lazily and classify each disputed wall at most once, using the
    // same enclosed-tag proof as physical placement.
    let mut labels = None;
    let mut classified = std::collections::HashMap::new();
    for arc in arcs {
        let Some(swing) = unique(
            panels
                .iter()
                .filter(|p| p.layer == arc.layer)
                .filter_map(|p| leaf(arc, p)),
        ) else {
            continue;
        };
        let side = |point, dir, side| {
            jamb(
                &ink,
                walls,
                point,
                dir,
                swing.radius,
                opts,
                format!("swing-jamb:{}:{side}", arc.id),
            )
        };
        let Some(left) = side(swing.pivot, swing.axis * (-1.), 0) else {
            continue;
        };
        let Some(right) = side(swing.shut, swing.axis, 1) else {
            continue;
        };
        let width = left.cap.a.distance(left.cap.b);
        if left.cap.p.layer != right.cap.p.layer
            || left.cap.p.id == right.cap.p.id
            || (right.cap.a.distance(right.cap.b) - width).abs() > width * 0.15
            || (right.midpoint - left.midpoint).cross(swing.axis).abs() > width * 0.10
            || left.host.id == right.host.id
        {
            continue;
        }
        let candidate = Candidate { swing, left, right };
        if openings.iter().any(|o| {
            o.source_ids.contains(&arc.id)
                || candidate.intersects(o.start,o.end)
                || on_new_host(&candidate.left,o.start,o.end)
                || on_new_host(&candidate.right,o.start,o.end)
        })
            || obstacles.iter().any(|&(p, q)| candidate.intersects(p, q))
            || walls.iter().any(|w| {
                if w.curve.is_some() || !candidate.intersects(w.start,w.end) {
                    return false;
                }
                !*classified.entry(w.id.as_str()).or_insert_with(|| {
                    let (sources,marks) = labels.get_or_insert_with(|| {
                        let sources = page.primitives.iter().map(|p|(p.id.as_str(),p)).collect();
                        let marks:Vec<_> = page.primitives.iter().filter(|p|{
                            matches!(p.shape,Shape::Text{..}) ||
                            matches!(&p.shape,Shape::Polyline{points,..} if (7..=60).contains(&points.len()))
                        }).collect();
                        (sources,marks)
                    });
                    marks.len().saturating_mul(walls.len())<=8_000_000 &&
                        crate::placement::annotation::enclosed_label(w,sources,marks)
                })
            })
        {
            continue;
        }
        found.push(candidate);
    }
    let conflicts: Vec<_> = found
        .iter()
        .enumerate()
        .map(|(i, c)| {
            found
                .iter()
                .enumerate()
                .any(|(j, o)| i != j && (c.conflicts(o) || o.conflicts(c)))
        })
        .collect();
    for (candidate, conflict) in found.into_iter().zip(conflicts) {
        if conflict {
            continue;
        }
        let Candidate { swing, left, right } = candidate;
        let mut sources =
            BTreeSet::from([swing.obs.arc_source_id.as_str(), swing.panel.id.as_str()]);
        for jamb in [&left, &right] {
            sources.insert(jamb.cap.p.id.as_str());
            sources.extend(jamb.proof);
            sources.extend(jamb.host.source_ids.iter().map(String::as_str));
        }
        openings.push(Opening {
            id: format!("layered-swing:{}", swing.obs.arc_source_id),
            page: page.number,
            kind: OpeningKind::Door,
            operation: "Hinged".into(),
            host_wall_id: left.host.id.clone(),
            host_wall_ids: vec![left.host.id.clone(), right.host.id.clone()],
            start: left.midpoint,
            end: right.midpoint,
            hinge: Some(swing.obs.hinge),
            source_ids: sources.into_iter().map(str::to_owned).collect(),
            swing_observations: vec![swing.obs],
            evidence: OpeningEvidence::WallGapSwing,
            requires_review: true,
            physical_jambs: None,
        });
        for mut jamb in [left, right] {
            if jamb.new {
                jamb.host.page = page.number;
                walls.push(jamb.host)
            }
        }
    }
}

#[cfg(test)]
mod tests;
