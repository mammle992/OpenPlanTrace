//! A pair of signed windows can finish on one corner return instead of two
//! further batt piers. Measure the glazing limits separately from the logical
//! corner. A return is evidence for continuity only, never new wall material.
use super::*;

struct Leg<'a> {
    host: &'a str,
    gap: Gap,
    outer: f64,
    pen: f64,
    rim: [f64; 2],
    proof: Vec<&'a str>,
}

fn toward(host: Host<'_>, other: Host<'_>) -> Option<(Point, Point, f64)> {
    let axis = (host.ends[1] - host.ends[0]).unit();
    let cross = (other.ends[1] - other.ends[0]).unit();
    if axis.dot(cross).abs() > 1e-10 || (host.width - other.width).abs() > 1e-8 {
        return None;
    }
    let [a, b] = host.ends;
    let (start, dir) = if (other.ends[0] - b).dot(axis) > 0. {
        (b, axis)
    } else {
        (a, axis * -1.)
    };
    let reach = (other.ends[0] - start).dot(dir);
    (3. * host.width..=18.5 * host.width)
        .contains(&reach)
        .then_some((start, dir, reach))
}

// Require a closed three-line pane, both outer steps, a complete stepped
// jamb at the host and the matching cap and inner run at the corner. The
// inner riser there may be masked by the perpendicular frame.
fn leg<'a>(
    host: Host<'a>,
    other: Host<'a>,
    s: &Sources<'a>,
    work: &mut usize,
) -> Option<Option<Leg<'a>>> {
    let Some((start, axis, reach)) = toward(host, other) else {
        return Some(None);
    };
    let width = host.width;
    let eps = 1e-9 + 128. * f64::EPSILON * start.norm().max(1.);
    let side = axis.cross(start - other.ends[0]).signum();
    let face = 0.5 * width * side;
    charge(
        work,
        s.ink.len().saturating_mul(2).saturating_add(s.marks.len()),
    )?;
    let near = s
        .ink
        .iter()
        .filter(|line| {
            let [a, b] = line.ends.map(|p| p - start);
            a.dot(axis).abs() <= eps
                && b.dot(axis).abs() <= eps
                && ((axis.cross(a) - face).abs() <= eps && axis.cross(b).abs() <= 0.22 * width
                    || (axis.cross(b) - face).abs() <= eps && axis.cross(a).abs() <= 0.22 * width)
        })
        .map(|line| line.pen)
        .max_by(f64::total_cmp);
    let Some(pen) = near else { return Some(None) };
    let mut caps = vec![];
    for a in s.ink.iter().filter(|l| (l.pen - pen).abs() <= eps) {
        let [u, v] = a.ends.map(|q| q - start);
        let station = u.dot(axis);
        let [y, z] = [axis.cross(u), axis.cross(v)];
        let inset = reach - station;
        if (0.03 * width..=0.5 * width).contains(&inset)
            && (u - v).dot(axis).abs() < eps
            && ((y - face).abs() < eps && z.abs() <= width * 0.22
                || (z - face).abs() < eps && y.abs() <= width * 0.22)
            && !caps.iter().any(|c: &f64| (*c - station).abs() <= eps)
        {
            caps.push(station);
            if caps.len() > 1 {
                return Some(None);
            }
        }
    }
    let Some(&length) = caps.first() else {
        return Some(None);
    };
    let g = Gap {
        start,
        end: start + axis * length,
        axis,
        length,
        width,
        eps,
    };
    let mut marks = s.marks.iter().filter_map(|&(id, p)| {
        let q = g.local(p);
        ((0.2 * length..=0.8 * length).contains(&q.x)
            && (0.75 * width..=6. * width).contains(&(q.y * side)))
        .then_some((id, q.y))
    });
    let Some((mark, offset)) = marks.next() else {
        return Some(None);
    };
    if marks.next().is_some() {
        return Some(None);
    }
    charge(work, s.ink.len())?;
    let ink = local_ink(&g, &s.ink);
    let rails: Vec<_> = ink
        .longitudinal
        .iter()
        .copied()
        .filter(|l| {
            let [a, b] = l.extent;
            (0.60 * width..=1.35 * width).contains(&l.at.abs())
                && b - a >= 0.7 * length
                && (0.015 * width..=0.7 * width).contains(&a)
                && (a - (length - b)).abs() <= 0.001 * width
        })
        .collect();
    let n = ink.transverse.len().saturating_add(ink.longitudinal.len());
    charge(work, rails.len().saturating_pow(2).saturating_mul(n))?;
    let mut chosen = None;
    for &outer in rails
        .iter()
        .filter(|r| r.at * side > 0. && r.at.abs() < offset.abs())
    {
        for &inner in rails
            .iter()
            .filter(|r| r.at * side < 0. && g.equal(r.pen, outer.pen))
        {
            let Some((inside, near)) = at_jamb(&g, &ink, [outer, inner], 0, side) else {
                continue;
            };
            let Some(cap) = matching(&g, &ink.transverse, length, [face, inside], |w| {
                w > outer.pen + eps
            }) else {
                continue;
            };
            let pen = |w| g.equal(w, cap.pen);
            let step =
                |r: Line<'a>| matching(&g, &ink.longitudinal, r.at, [r.extent[1], length], pen);
            let (Some(a), Some(b), Some(c)) = (
                step(outer),
                step(inner),
                matching(&g, &ink.transverse, outer.extent[1], [outer.at, face], pen),
            ) else {
                continue;
            };
            let rim = [outer.at.min(inner.at), outer.at.max(inner.at)];
            let Some(glass) = pane(&g, &ink, rim, work)? else {
                continue;
            };
            // Include the inside step when actually stroked. The two frames
            // can mask one another here, so never synthesize a hidden step.
            let riser = matching(
                &g,
                &ink.transverse,
                inner.extent[1],
                [inside, inner.at],
                pen,
            );
            let proof: Vec<_> = [mark, outer.id, inner.id, cap.id, a.id, b.id, c.id]
                .into_iter()
                .chain(near)
                .chain(glass)
                .chain(riser.map(|r| r.id))
                .collect();
            if !unique_paths(proof.iter().copied()) || chosen.is_some() {
                return Some(None);
            }
            chosen = Some((cap.pen, rim, proof));
        }
    }
    Some(chosen.map(|(pen, rim, proof)| Leg {
        host: host.id,
        gap: g,
        outer: side,
        pen,
        rim,
        proof,
    }))
}

// Each return starts exactly in its own measured cap plane. A finish course
// can be split where two layers meet; require an uninterrupted chain to the
// very same vector vertex on the other leg. A projected intersection alone
// or a pair of parallel finish lines does not establish a corner.
fn returns<'a>(
    l: &Leg<'a>,
    ink: &[Ink<'a>],
    work: &mut usize,
) -> Option<Vec<(Point, Vec<&'a str>)>> {
    let g = &l.gap;
    let w = g.width;
    charge(work, ink.len())?;
    let mut runs = vec![];
    for line in ink.iter().filter(|s| g.equal(s.pen, l.pen)) {
        let [a, b] = line.ends.map(|p| g.local(p));
        let (a, b) = if a.x < b.x { (a, b) } else { (b, a) };
        if g.equal(a.y, b.y)
            && (0.5 * w - g.eps..=1.35 * w).contains(&(l.outer * a.y))
            && a.x >= g.length - g.eps
            && b.x <= g.length + 2. * w
            && b.x > a.x + g.eps
        {
            runs.push((a, b, line.id));
        }
    }
    charge(work, runs.len().saturating_pow(2))?;
    runs.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    let mut tips = vec![];
    for &(base, end, id) in &runs {
        if !g.equal(base.x, g.length) {
            continue;
        }
        let mut terminal = end;
        let mut proof = vec![id];
        for &(a, b, next) in &runs {
            if g.equal(a.y, base.y) && g.equal(a.x, terminal.x) {
                proof.push(next);
                terminal = b;
            }
        }
        if terminal.x - base.x >= 0.5 * w {
            tips.push((
                g.start + g.axis * terminal.x + Point::new(-g.axis.y, g.axis.x) * terminal.y,
                proof,
            ));
        }
    }
    Some(tips)
}

fn shared_return<'a>(
    a: &Leg<'a>,
    b: &Leg<'a>,
    ink: &[Ink<'a>],
    work: &mut usize,
) -> Option<Option<Vec<&'a str>>> {
    let ca = returns(a, ink, work)?;
    let cb = returns(b, ink, work)?;
    charge(work, ca.len().saturating_mul(cb.len()))?;
    for (p, x) in ca {
        for (q, y) in &cb {
            if p.distance(*q) <= a.gap.eps {
                return Some(Some(x.into_iter().chain(y.iter().copied()).collect()));
            }
        }
    }
    Some(None)
}

pub(super) fn proposals(
    page: &PageScan,
    by_layer: &BTreeMap<&str, Sources<'_>>,
    blocked: &[[Point; 4]],
    straight: &[Opening],
    mut work: usize,
) -> Option<Vec<Opening>> {
    let mut pairs = vec![];
    for s in by_layer.values() {
        charge(&mut work, s.hosts.len().saturating_pow(2))?;
        for (i, &a) in s.hosts.iter().enumerate() {
            for &b in &s.hosts[i + 1..] {
                if toward(a, b).is_none() || toward(b, a).is_none() {
                    continue;
                }
                let Some(x) = leg(a, b, s, &mut work)? else {
                    continue;
                };
                let Some(y) = leg(b, a, s, &mut work)? else {
                    continue;
                };
                let Some(shared) = shared_return(&x, &y, &s.ink, &mut work)? else {
                    continue;
                };
                let legs = [x, y];
                let outlines = legs.each_ref().map(|l| l.gap.outline(l.rim));
                charge(
                    &mut work,
                    2 * (blocked.len()
                        + page.openings.len()
                        + page.window_panes.len()
                        + straight.len()),
                )?;
                if legs.iter().zip(outlines).any(|(l, outline)| {
                    blocked.iter().any(|&b| rectangles_overlap(outline, b))
                        || page
                            .opening_evidence()
                            .chain(straight)
                            .any(|o| competing_opening(&l.gap, l.rim, o))
                }) {
                    continue;
                }
                let openings = legs.map(|l| Opening {
                    id: String::new(),
                    page: page.page_number,
                    kind: OpeningKind::Window,
                    operation: "Unknown".into(),
                    host_wall_id: l.host.into(),
                    host_wall_ids: vec![l.host.into()],
                    start: l.gap.start,
                    end: l.gap.end,
                    hinge: None,
                    swing_observations: vec![],
                    source_ids: l
                        .proof
                        .into_iter()
                        .chain(shared.iter().copied())
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                    evidence: EVIDENCE,
                    requires_review: true,
                    physical_jambs: None,
                });
                pairs.push((outlines, openings));
            }
        }
    }
    charge(&mut work, pairs.len().saturating_pow(2).saturating_mul(4))?;
    let mut result = vec![];
    for (i, (outlines, pair)) in pairs.iter().enumerate() {
        if !pairs.iter().enumerate().any(|(j, (other, _))| {
            i != j
                && outlines
                    .iter()
                    .any(|&a| other.iter().any(|&b| rectangles_overlap(a, b)))
        }) {
            result.extend(pair.iter().cloned());
        }
    }
    for (i, o) in result.iter_mut().enumerate() {
        o.id = format!(
            "p{}:batt-window:{}",
            page.page_number,
            straight.len() + i + 1
        );
    }
    Some(result)
}

/// Each pair is an atomic suffix in the source-replayed batt frame records.
/// The corner station belongs only to the graph, never to the glass extent.
pub(crate) fn corner(a: &Opening, b: &Opening, width: f64, eps: f64) -> Option<Point> {
    let u = (a.end - a.start).unit();
    let v = (b.end - b.start).unit();
    let d = b.end - a.end;
    let range = 0.03 * width..=0.5 * width;
    if a.host_wall_id == b.host_wall_id
        || !range.contains(&d.dot(u))
        || !range.contains(&(-d.dot(v)))
        || u.dot(v).abs() > 1e-10
        || a.source_ids
            .iter()
            .filter(|id| b.source_ids.contains(id))
            .take(2)
            .count()
            != 2
    {
        return None;
    }
    let p = a.end + u * d.dot(u);
    (p.distance(b.end - v * d.dot(v)) <= eps).then_some(p)
}

/// The rough aperture still runs to the outside cap. Where the source
/// shows an interior step, the inside trim turns toward the corner there.
/// Keep the trim contact separate from the window threshold in the graph.
pub(crate) fn threshold_end(
    o: &Opening,
    corner: Point,
    other_start: Point,
    width: f64,
    sources: &HashMap<&str, &Primitive>,
) -> Point {
    let axis = (corner - o.start).unit();
    let sign = axis.cross(other_start - corner).signum();
    let mut step = o.source_ids.iter().filter_map(|id| {
        let p = *sources.get(id.as_str())?;
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let [a, b] = [start, end].map(|p| p - o.end);
        let [u, v] = [a, b].map(|q| axis.cross(q) * sign);
        let inset = -a.dot(axis);
        ((a - b).dot(axis).abs() < 1e-9
            && (0.015 * width..=0.7 * width).contains(&inset)
            && u.max(v) >= 0.60 * width
            && u.min(v).abs() <= 0.22 * width)
            .then_some(o.end - axis * inset)
    });
    match (step.next(), step.next()) {
        (Some(at), None) => at,
        _ => o.end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_jamb_is_independent_of_logical_corner_and_rough_aperture() {
        let p = Point::new;
        let make = |id: &str, start, end| Opening {
            id: id.into(),
            page: 1,
            kind: OpeningKind::Window,
            operation: "Unknown".into(),
            host_wall_id: id.into(),
            host_wall_ids: vec![id.into()],
            start,
            end,
            hinge: None,
            swing_observations: vec![],
            source_ids: vec!["turn-x".into(), "turn-y".into()],
            evidence: EVIDENCE,
            requires_review: true,
            physical_jambs: None,
        };
        let mut a = make("first", p(-50., 0.), p(-2., 0.));
        let mut b = make("next", p(0., 50.), p(0., 2.));
        let step = Primitive {
            id: "inside".into(),
            layer: Some("exterior".into()),
            layer_category_override: None,
            stroke_width: Some(0.24),
            shape: Shape::Line {
                start: p(-3., 1.),
                end: p(-3., 8.),
            },
        };
        let ink = HashMap::from([("inside", &step)]);
        a.source_ids.push(step.id.clone());
        let joint = corner(&a, &b, 8., 1e-9).unwrap();
        assert_eq!(joint, p(0., 0.));
        assert_eq!(threshold_end(&a, joint, b.start, 8., &ink), p(-3., 0.));
        assert_eq!(a.end, p(-2., 0.));
        assert_eq!(threshold_end(&b, joint, a.start, 8., &ink), b.end);
        b.source_ids.pop();
        assert!(corner(&a, &b, 8., 1e-9).is_none());
        b.source_ids.push("turn-y".into());
        b.end.y = 6.;
        assert!(corner(&a, &b, 8., 1e-9).is_none());
    }

    #[test]
    fn a_corner_needs_two_signed_glazed_frames_and_a_continuous_turn() {
        let p = Point::new;
        let a = Host {
            id: "one",
            layer: "exterior",
            ends: [p(-60., 0.), p(-50., 0.)],
            width: 8.,
        };
        let b = Host {
            id: "two",
            layer: "exterior",
            ends: [p(0., 50.), p(0., 60.)],
            width: 8.,
        };
        let mut s = Sources {
            marks: vec![("window-a", p(-25., -18.)), ("window-b", p(18., 25.))],
            ..Default::default()
        };
        // First axis east, second axis north. The last inside step is
        // hidden by a perpendicular frame in this CAD convention.
        for first in [true, false] {
            let point = |x: f64, y: f64| if first { p(x - 50., y) } else { p(-y, 50. - x) };
            let mut stroke = |id, x1, y1, x2, y2, pen| {
                s.ink.push(Ink {
                    id,
                    ends: [point(x1, y1), point(x2, y2)],
                    pen,
                })
            };
            stroke("frame-in", 1., 8., 47., 8., 0.13);
            stroke("frame-out", 3., -8., 45., -8., 0.13);
            stroke("near-cap", 0., -4., 0., 1., 0.24);
            stroke("near-face", 0., -8., 3., -8., 0.24);
            stroke("near-step", 3., -8., 3., -4., 0.24);
            stroke("near-run", 0., 8., 1., 8., 0.24);
            stroke("near-rise", 1., 8., 1., 1., 0.24);
            stroke("far-cap", 48., -4., 48., 1., 0.24);
            stroke("far-face", 48., -8., 45., -8., 0.24);
            stroke("far-step", 45., -8., 45., -4., 0.24);
            stroke("far-run", 48., 8., 47., 8., 0.24);
            stroke("glass-out", 5., -4., 43., -4., 0.13);
            stroke("glass-center", 5., -1.5, 43., -1.5, 0.13);
            stroke("glass-in", 5., 1., 43., 1., 0.13);
            stroke("glass-a", 5., -4., 5., 1., 0.13);
            stroke("glass-b", 43., -4., 43., 1., 0.13);
            stroke(
                if first { "out-a" } else { "out-b" },
                48.,
                -6.,
                54.,
                -6.,
                0.24,
            );
            stroke(
                if first { "corner-a" } else { "corner-b" },
                54.,
                -6.,
                56.,
                -6.,
                0.24,
            );
        }
        let measure = |s: &Sources<'_>| {
            let mut budget = MAX_WORK;
            let x = leg(a, b, s, &mut budget)??;
            let y = leg(b, a, s, &mut budget)??;
            let matching = shared_return(&x, &y, &s.ink, &mut budget)??;
            Some((x.gap.end, y.gap.end, matching.len()))
        };
        assert_eq!(measure(&s), Some((p(-2., 0.), p(0., 2.), 4)));
        s.ink.last_mut().unwrap().ends[0].y -= 0.01;
        assert!(measure(&s).is_none());
        s.ink.last_mut().unwrap().ends[0].y += 0.01;
        let mark = s.marks.pop().unwrap();
        assert!(measure(&s).is_none());
        s.marks.push(mark);
        let cap = s.ink.remove(7);
        assert_eq!(cap.id, "far-cap");
        assert!(measure(&s).is_none());
        s.ink.push(cap);
        s.ink.retain(|i| i.id != "glass-center");
        assert!(measure(&s).is_none());
    }
}
