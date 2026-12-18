//! A second route for drawings without a visible, connected wall family.
//! Only the panel itself can supply material. Face strokes and return paths
//! provide context, never extension or a connection across a masked opening.
use super::*;

fn row(page: u32, r: &Run<'_>, proof: Vec<String>) -> Row {
    (
        Wall {
            id: String::new(),
            page,
            start: r.at(r.lo),
            end: r.at(r.hi),
            thickness: r.t,
            body: BodyEvidence::FilledBody,
            source_ids: r.p.source_ids.clone(),
            curve: None,
            requires_review: true,
        },
        proof,
    )
}

pub(in crate::placement::recovery) fn additional(page: &PageScan) -> Vec<Row> {
    let Some(inv) = page.finish_visibility.as_ref() else {
        return vec![];
    };
    if !(6..=512).contains(&inv.visible_panels.len())
        || page
            .primitives
            .len()
            .saturating_mul(inv.visible_panels.len())
            > WORK
    {
        return vec![];
    }
    let excluded: HashSet<_> = page
        .withheld_walls
        .iter()
        .flatten()
        .flat_map(|w| &w.wall.source_ids)
        .chain(page.objects.iter().flat_map(|o| &o.source_ids))
        .collect();
    let mut quads = vec![];
    let mut outlines = vec![];
    let mut lines = vec![];
    let mut eligible = HashSet::new();
    for p in &page.primitives {
        if p.layer.is_some()
            || p.layer_category_override.is_some()
            || excluded.contains(&p.id)
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        let id = p.id.as_str();
        match &p.shape {
            Shape::Polyline {
                points,
                filled: true,
                closed: true,
            } => {
                let mut ps = points.as_slice();
                if ps.len() > 1 && ps.first() == ps.last() {
                    ps = &ps[..ps.len() - 1]
                }
                if ps.len() == 4 {
                    quads.push((id, ps));
                    eligible.insert(id);
                }
                if ps.len() == 6 {
                    outlines.push((id, ps))
                }
            }
            Shape::Line { start, end } => lines.push((id, *start, *end)),
            _ => {}
        }
    }
    let panels = &inv.visible_panels;
    let runs: Vec<_> = panels.iter().filter_map(Run::new).collect();
    let mut result = vec![];
    let mitres = sandwich::returns(panels, &quads);
    for (panel, witness) in &mitres {
        if let Some(r) = Run::new(panel) {
            result.push(row(page.page_number, &r, witness.clone()));
        }
    }
    let mut profiles = vec![];
    for (i, r) in runs.iter().enumerate() {
        if r.p.source_ids.len() != 1
            || !eligible.contains(r.p.source_ids[0].as_str())
            || r.len() < 6. * r.t
            || runs
                .iter()
                .enumerate()
                .any(|(j, p)| i != j && r.alongside(p))
        {
            continue;
        }
        if !mitres.is_empty()
            && r.len() >= 12. * r.t
            && family(r, &runs)
            && !quads.iter().any(|(_, ps)| r.faces_core(ps))
            && let Some((m, _)) = mitres.iter().find(|(p, _)| {
                Run::new(p).is_some_and(|q| {
                    q.vertical != r.vertical && (2.25..=2.8).contains(&(q.t / r.t))
                })
            })
            && let Some(mut proof) = partition(r, &quads, &outlines)
        {
            proof.extend(m.source_ids.iter().cloned());
            result.push(row(page.page_number, r, proof));
        }
        if mitres.is_empty()
            && let Some(proof) = profile(r, &lines)
        {
            profiles.push((r, proof));
        }
    }
    for (r, proof) in &profiles {
        // This section must recur in two directions at independent stations.
        let mut count = [0usize; 2];
        let mut first = [0.; 2];
        let mut witnesses = proof.clone();
        for (other, _) in &profiles {
            if (r.t - other.t).abs() > 0.03 * r.t.min(other.t) {
                continue;
            }
            let axis = other.vertical as usize;
            if count[axis] == 0 || count[axis] == 1 && (other.center - first[axis]).abs() > 2. * r.t
            {
                first[axis] = other.center;
                count[axis] += 1;
                witnesses.extend(other.p.source_ids.iter().cloned());
            }
        }
        if count == [2, 2] {
            result.push(row(page.page_number, r, witnesses))
        }
    }
    result
}

fn local(r: &Run<'_>, p: Point) -> (f64, f64) {
    let (x, y) = if r.vertical { (p.y, p.x) } else { (p.x, p.y) };
    ((x - r.lo) / r.t, (y - r.center) / r.t)
}

/// Require two independently redrawn faces, two similarly repeated finish
/// rails outside the same face, and a cap spanning the full wall at one end.
fn profile(r: &Run<'_>, lines: &[Line<'_>]) -> Option<Vec<String>> {
    let length = r.len() / r.t;
    let mut rails = vec![];
    let mut caps = vec![];
    for &(id, a, b) in lines {
        let (x, y) = local(r, a);
        let (u, v) = local(r, b);
        if (x - u).abs() <= 0.003
            && (x.abs() < 0.003 || (x - length).abs() < 0.003)
            && y.min(v) <= -0.497
            && y.max(v) >= 0.497
            && (v - y).abs() < 2.55
        {
            caps.push((y.min(v), y.max(v), id, x));
        }
        if (y - v).abs() <= 0.003
            && x.min(u) <= 0.003
            && x.max(u) >= length - 0.003
            && x.min(u) >= -3.25
            && x.max(u) <= length + 3.25
            && y.abs() <= 2.05
        {
            rails.push((y, id));
        }
        if rails.len() > 32 || caps.len() > 12 {
            return None;
        }
    }
    let mut answer: Option<(f64, Vec<String>)> = None;
    for &(lo, hi, cap, at) in &caps {
        let (sign, outer) = if (lo + 0.5).abs() < 0.003 {
            (1., hi)
        } else if (hi - 0.5).abs() < 0.003 {
            (-1., -lo)
        } else {
            continue;
        };
        if !(1.7..=2.).contains(&outer) {
            continue;
        }
        let Some(&(inner, _)) = rails
            .iter()
            .find(|(z, _)| (0.95..=1.2).contains(&(*z * sign)))
        else {
            continue;
        };
        let mut proof = vec![cap.to_string()];
        let mut ok = true;
        for station in [-0.5, 0.5, inner, outer * sign] {
            let mut ids = rails
                .iter()
                .filter_map(|&(y, id)| ((y - station).abs() < 0.003).then_some(id));
            let Some(i) = ids.next() else {
                ok = false;
                break;
            };
            let Some(j) = ids.next() else {
                // An interior T can split only the inside redraw. The other
                // seven rails still span the whole run, as does the visible
                // core. Require two complete caps and both split shoulders.
                let other = caps.iter().find(|&&(l, h, _, x)| {
                    (x - at).abs() > length - 0.006
                        && (l - lo).abs() < 0.003
                        && (h - hi).abs() < 0.003
                });
                if (station * sign + 0.5).abs() < 0.003
                    && let Some(&(_, _, opposite, _)) = other
                    && let Some([a, b]) = split_face(r, lines, station)
                {
                    proof.extend([
                        i.to_string(),
                        opposite.to_string(),
                        a.to_string(),
                        b.to_string(),
                    ]);
                    continue;
                }
                ok = false;
                break;
            };
            if i == j {
                ok = false;
                break;
            }
            proof.push(i.to_string());
            proof.push(j.to_string());
        }
        if ok {
            if answer.as_ref().is_some_and(|(s, _)| *s != sign) {
                return None;
            }
            answer = Some((sign, proof));
        }
    }
    answer.map(|(_, proof)| proof)
}

fn split_face<'a>(r: &Run<'_>, lines: &[Line<'a>], station: f64) -> Option<[&'a str; 2]> {
    let length = r.len() / r.t;
    let (mut first, mut last) = (None, None);
    for &(id, a, b) in lines {
        let (x, y) = local(r, a);
        let (u, v) = local(r, b);
        if (y - station).abs().max((v - station).abs()) > 0.003 || (x - u).abs() < 1. {
            continue;
        }
        let (lo, hi) = (x.min(u), x.max(u));
        if lo.abs() < 0.003 && hi <= length - 1. && first.replace((hi, id)).is_some() {
            return None;
        }
        if (hi - length).abs() < 0.003 && lo >= 1. && last.replace((lo, id)).is_some() {
            return None;
        }
    }
    let (a, i) = first?;
    let (b, j) = last?;
    ((0.75..=1.6).contains(&(b - a)) && i != j).then_some([i, j])
}

// Both faces of a long partition are traced in full by bevel-ended ink.
// One end sits on another wall, the other lands on a square jamb block.
fn partition(
    r: &Run<'_>,
    quads: &[(&str, &[Point])],
    outlines: &[(&str, &[Point])],
) -> Option<Vec<String>> {
    let l = r.len() / r.t;
    let mut proof = vec![];
    for side in [-0.5, 0.5] {
        let &(id, _) = outlines.iter().find(|(_, ps)| {
            let mut sides = [false; 2];
            for (a, b) in ps.iter().zip(ps.iter().cycle().skip(1)) {
                let (x, y) = local(r, *a);
                let (u, v) = local(r, *b);
                let shift = y - side;
                if shift.abs() > 0.08 || x < -0.08 || x > l + 0.08 {
                    return false;
                }
                if (y - v).abs() < 0.002
                    && x.min(u).abs() < 0.002
                    && (x.max(u) - l).abs() < 0.002
                    && (0.025..0.075).contains(&shift.abs())
                {
                    sides[(shift > 0.) as usize] = true
                }
            }
            sides == [true, true]
        })?;
        proof.push(id.to_string());
    }
    let mut cap = None;
    let mut support = None;
    for &(id, ps) in quads {
        let mut x = f64::INFINITY;
        let mut u = f64::NEG_INFINITY;
        let mut y = f64::INFINITY;
        let mut v = f64::NEG_INFINITY;
        for &p in ps {
            let (a, b) = local(r, p);
            x = x.min(a);
            u = u.max(a);
            y = y.min(b);
            v = v.max(b)
        }
        let first = u.abs() < 0.002;
        if (!first && (x - l).abs() > 0.002)
            || !(0.9..=1.1).contains(&(u - x))
            || !ps.iter().all(|&p| {
                let (a, b) = local(r, p);
                (a == x || a == u) && (b == y || b == v)
            })
        {
            continue;
        }
        if (y + 0.5).abs() < 0.002 && (v - 0.5).abs() < 0.002 {
            cap = Some((first, id));
        }
        if y < -2. && v > 2. {
            support = Some((first, id));
        }
    }
    let (a, i) = cap?;
    let (b, j) = support?;
    if a == b {
        return None;
    }
    proof.extend([i.to_string(), j.to_string()]);
    Some(proof)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_needs_two_full_bevels_and_opposite_supports() {
        let q = Point::new;
        let p = VisiblePanel {
            source_ids: vec!["core".into()],
            corners: [q(0., 0.), q(60., 0.), q(60., 4.), q(0., 4.)],
        };
        let r = Run::new(&p).unwrap();
        let ink = |y: f64| {
            [
                q(0., y - 0.2),
                q(60., y - 0.2),
                q(60.2, y),
                q(60., y + 0.2),
                q(0., y + 0.2),
                q(-0.2, y),
            ]
        };
        let (a, b) = (ink(0.), ink(4.));
        let traces = [("a", a.as_slice()), ("b", b.as_slice())];
        let land = [q(-4., -10.), q(0., -10.), q(0., 14.), q(-4., 14.)];
        let jamb = [q(60., 0.), q(64., 0.), q(64., 4.), q(60., 4.)];
        let at_start = [q(-4., 0.), q(0., 0.), q(0., 4.), q(-4., 4.)];
        let mut ends = [("t", land.as_slice()), ("j", jamb.as_slice())];
        assert!(partition(&r, &ends, &traces).is_some());
        assert!(partition(&r, &ends, &traces[..1]).is_none());
        assert!(partition(&r, &ends[1..], &traces).is_none());
        ends[1].1 = &at_start;
        assert!(partition(&r, &ends, &traces).is_none());
    }

    #[test]
    fn repeated_rails_require_complete_faces_and_a_spanning_cap() {
        for (vertical, sign) in [(false, 1.), (true, -1.)] {
            let p = VisiblePanel {
                source_ids: vec!["core".into()],
                corners: [Point::new(0., 0.); 4],
            };
            let r = Run {
                p: &p,
                vertical,
                center: 30.,
                t: 4.,
                lo: 10.,
                hi: 70.,
            };
            let q = |x: f64, y: f64| {
                let a = 10. + 4. * x;
                let b = 30. + 4. * y * sign;
                if vertical {
                    Point::new(b, a)
                } else {
                    Point::new(a, b)
                }
            };
            let mut lines = vec![("cap", q(0., -0.5), q(0., 1.85))];
            for (a, b, y) in [
                ("a", "a2", -0.5),
                ("b", "b2", 0.5),
                ("c", "c2", 1.05),
                ("d", "d2", 1.85),
            ] {
                lines.extend([(a, q(0., y), q(15., y)), (b, q(15., y), q(0., y))]);
            }
            assert!(profile(&r, &lines).is_some());
            assert!(profile(&r, &lines[1..]).is_none());
            assert!(profile(&r, &lines[..8]).is_none());
            lines[0].2 = q(0., 1.72);
            assert!(profile(&r, &lines).is_none());
            lines[0].2 = q(0., 1.85);
            lines[4].1 = q(14., 0.5);
            assert!(profile(&r, &lines).is_none());
            lines[4].1 = q(15., 0.5);
            lines[2].1 = q(8., -0.5);
            lines.push(("after", q(9., -0.5), q(15., -0.5)));
            assert!(profile(&r, &lines).is_none());
            lines.push(("other", q(15., -0.5), q(15., 1.85)));
            assert!(profile(&r, &lines).is_some());
            lines[9].1 = q(11., -0.5);
            assert!(profile(&r, &lines).is_none());
        }
    }
}
