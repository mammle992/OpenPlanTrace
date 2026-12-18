//! A recurring three-piece section may be drawn as two equal faces and a
//! narrower filled core. Only the common axial interval has the full width.
//! Visibility and actual wall selection are separate from this operation.
use crate::{finish_visibility::VisiblePanel, model::Point};

// Allow for independently rounded PDF coordinates only at the two internal
// seams. Axial endpoints are never snapped or extended across a break.
const SEAM: f64 = 0.0005;

#[derive(Clone, Copy)]
struct Strip {
    vertical: bool,
    lo: f64,
    hi: f64,
    start: f64,
    end: f64,
}

impl Strip {
    fn read(panel: &VisiblePanel) -> Option<Self> {
        let [a, b, c, d] = panel.corners;
        if panel.source_ids.is_empty()
            || panel.source_ids.len() > 32
            || panel.source_ids.iter().any(String::is_empty)
            || !panel.corners.iter().all(|v| v.finite())
            || a.x >= c.x
            || a.y >= c.y
            || b != Point::new(c.x, a.y)
            || d != Point::new(a.x, c.y)
        {
            return None;
        }
        Some(
            Self {
                vertical: false,
                lo: a.y,
                hi: c.y,
                start: a.x,
                end: c.x,
            }
            .orient(c.y - a.y > c.x - a.x),
        )
    }

    fn orient(self, vertical: bool) -> Self {
        if self.vertical == vertical {
            self
        } else {
            Self {
                vertical,
                lo: self.start,
                hi: self.end,
                start: self.lo,
                end: self.hi,
            }
        }
    }

    fn width(self) -> f64 {
        self.hi - self.lo
    }
    fn length(self) -> f64 {
        self.end - self.start
    }

    fn corners(self) -> [Point; 4] {
        let Self {
            lo, hi, start, end, ..
        } = self.orient(false);
        [
            Point::new(start, lo),
            Point::new(end, lo),
            Point::new(end, hi),
            Point::new(start, hi),
        ]
    }
}

struct Section {
    ids: [usize; 3],
    body: Strip,
}

fn section(strips: &[Strip], core: usize) -> Option<Section> {
    let m = strips[core];
    if m.length() < 6. * m.width() {
        return None;
    }
    let mut first = None;
    let mut last = None;
    for (j, &s) in strips.iter().enumerate() {
        if s.vertical != m.vertical
            || !(0.46..=0.64).contains(&(m.width() / s.width()))
            || s.end.min(m.end) - s.start.max(m.start) < 3. * s.width()
        {
            continue;
        }
        if (s.hi - m.lo).abs() <= SEAM * s.width() && first.replace(j).is_some() {
            return None;
        }
        if (s.lo - m.hi).abs() <= SEAM * s.width() && last.replace(j).is_some() {
            return None;
        }
    }
    let ids = [first?, core, last?];
    let [l, _, r] = ids.map(|i| strips[i]);
    if (l.width() - r.width()).abs() > 0.06 * l.width().min(r.width()) {
        return None;
    }
    let body = Strip {
        vertical: m.vertical,
        lo: l.lo,
        hi: r.hi,
        start: l.start.max(m.start).max(r.start),
        end: l.end.min(m.end).min(r.end),
    };
    let t = body.width();
    if body.length() < 1.5 * t
        || body.start - l.start.min(m.start).min(r.start) > 0.8 * t
        || l.end.max(m.end).max(r.end) - body.end > 0.8 * t
    {
        return None;
    }
    // A fourth layer, hidden duplicate or crossing would make this choice
    // ambiguous. Mere transverse contact at an outside face is allowed.
    for (i, &s) in strips.iter().enumerate() {
        if ids.contains(&i) {
            continue;
        }
        let q = s.orient(body.vertical);
        let axial = body.end.min(q.end) - body.start.max(q.start);
        let lateral = body.hi.min(q.hi) - body.lo.max(q.lo);
        let eps = SEAM * m.width();
        if axial > eps && lateral > eps
            || s.vertical == body.vertical && axial > 0.5 * t && lateral >= -eps
        {
            return None;
        }
    }
    Some(Section { ids, body })
}

fn independent(a: &Section, b: &Section, input: &[VisiblePanel]) -> bool {
    a.ids.iter().all(|&i| {
        b.ids.iter().all(|&j| {
            input[i]
                .source_ids
                .iter()
                .all(|id| !input[j].source_ids.contains(id))
        })
    })
}

fn repeated(a: &Section, hits: &[Section], input: &[VisiblePanel]) -> bool {
    let matching = |b: &Section| {
        (a.body.width() - b.body.width()).abs() <= 0.04 * a.body.width().min(b.body.width())
    };
    let long = |s: &Section| s.body.length() >= 3. * s.body.width();
    // Use one transverse witness. Requiring a third section independent of
    // both prevents a multipart source from corroborating itself.
    let Some(b) = hits
        .iter()
        .find(|b| a.body.vertical != b.body.vertical && matching(b) && independent(a, b, input))
    else {
        return false;
    };
    hits.iter().any(|c| {
        matching(c)
            && (long(a) || long(b) || long(c))
            && independent(a, c, input)
            && independent(b, c, input)
    })
}

pub(super) fn combine(input: &[VisiblePanel]) -> Vec<VisiblePanel> {
    if !(9..=2048).contains(&input.len()) {
        return input.to_vec();
    }
    let Some(strips) = input.iter().map(Strip::read).collect::<Option<Vec<_>>>() else {
        return input.to_vec();
    };
    let mut hits: Vec<_> = (0..strips.len())
        .filter_map(|i| section(&strips, i))
        .filter(|s| {
            let [l, m, r] = s.ids;
            [(l, m), (l, r), (m, r)].iter().all(|&(i, j)| {
                input[i]
                    .source_ids
                    .iter()
                    .all(|id| !input[j].source_ids.contains(id))
            })
        })
        .collect();
    if !(3..=512).contains(&hits.len()) {
        return input.to_vec();
    }
    let mut count = vec![0usize; input.len()];
    for h in &hits {
        for j in h.ids {
            count[j] += 1
        }
    }
    hits.retain(|h| h.ids.iter().all(|&j| count[j] == 1));
    // Bound the pairwise provenance checks even on extremely fragmented ink.
    if hits
        .iter()
        .flat_map(|h| h.ids)
        .map(|i| input[i].source_ids.len())
        .sum::<usize>()
        > 2048
    {
        return input.to_vec();
    }
    let mut used = vec![false; input.len()];
    let mut additions = vec![];
    for h in &hits {
        if !repeated(h, &hits, input) {
            continue;
        }
        let mut source_ids = vec![];
        for j in h.ids {
            used[j] = true;
            source_ids.extend(input[j].source_ids.iter().cloned());
        }
        source_ids.sort_unstable();
        source_ids.dedup();
        additions.push(VisiblePanel {
            source_ids,
            corners: h.body.corners(),
        });
        // Keep the unpaired shoulders at each end separate. They may be
        // part of a mitre or jamb and do not justify a full wall section.
        for j in h.ids {
            let q = strips[j];
            for part in [
                Strip {
                    end: h.body.start,
                    ..q
                },
                Strip {
                    start: h.body.end,
                    ..q
                },
            ] {
                if part.length() > SEAM * q.width() {
                    additions.push(VisiblePanel {
                        source_ids: input[j].source_ids.clone(),
                        corners: part.corners(),
                    });
                }
            }
        }
    }
    let mut result = input
        .iter()
        .zip(used)
        .filter(|(_, used)| !*used)
        .map(|(p, _)| p.clone())
        .collect::<Vec<_>>();
    result.extend(additions);
    result
}

/// A second source of transverse evidence is a physical mitre cut shared
/// by all three plies with three distinct, perpendicular, filled paths.
/// The unverified transverse paths are witnesses only. Return no material
/// outside the intersection of the *visible* plies.
pub(super) fn returns(
    input: &[VisiblePanel],
    quads: &[(&str, &[Point])],
) -> Vec<(VisiblePanel, Vec<String>)> {
    if !(9..=512).contains(&input.len()) || quads.len().saturating_mul(input.len()) > 300_000 {
        return vec![];
    }
    let Some(strips) = input.iter().map(Strip::read).collect::<Option<Vec<_>>>() else {
        return vec![];
    };
    let mut hits = vec![];
    for core in 0..input.len() {
        let Some(h) = section(&strips, core) else {
            continue;
        };
        if h.body.length() < 3. * h.body.width()
            || h.ids.iter().any(|&i| input[i].source_ids.len() != 1)
        {
            continue;
        }
        let mut ids = h.ids.map(|i| input[i].source_ids[0].clone()).to_vec();
        let mut witnesses = vec![];
        for start in [true, false] {
            let mut proof = vec![];
            for &i in &h.ids {
                let id = input[i].source_ids[0].as_str();
                if let Some(j) = mitre(strips[i], id, start, quads) {
                    proof.push(j.to_string());
                }
            }
            proof.sort_unstable();
            proof.dedup();
            if proof.len() == 3 && proof.iter().all(|j| !ids.contains(j)) {
                witnesses.extend(proof)
            }
        }
        ids.sort_unstable();
        ids.dedup();
        if ids.len() == 3 && !witnesses.is_empty() {
            hits.push((
                VisiblePanel {
                    source_ids: ids,
                    corners: h.body.corners(),
                },
                witnesses,
                h,
            ));
        }
    }
    let mut result = vec![];
    for (a, proof, h) in &hits {
        let mut used = a.source_ids.clone();
        let mut axes = vec![h.body.lo];
        let mut support = proof.clone();
        for (b, _, k) in &hits {
            let t = h.body.width();
            if h.body.vertical != k.body.vertical
                || (t - k.body.width()).abs() > 0.04 * t
                || axes.iter().any(|u| (*u - k.body.lo).abs() < 2. * t)
                || b.source_ids.iter().any(|j| used.contains(j))
            {
                continue;
            }
            axes.push(k.body.lo);
            used.extend(b.source_ids.iter().cloned());
            support.extend(b.source_ids.iter().cloned());
            if axes.len() == 3 {
                result.push((a.clone(), support));
                break;
            }
        }
    }
    result
}

fn mitre<'a>(s: Strip, id: &str, start: bool, quads: &[(&'a str, &[Point])]) -> Option<&'a str> {
    let xy = |p: Point| if s.vertical { (p.y, p.x) } else { (p.x, p.y) };
    let t = s.width();
    let eps = 0.001 * t;
    let path = quads.iter().find(|(name, _)| *name == id)?.1;
    let (&a, &b) = path
        .iter()
        .zip(path.iter().cycle().skip(1))
        .find(|&(&a, &b)| {
            let (x, y) = xy(a);
            let (u, v) = xy(b);
            (if start {
                (x.max(u) - s.start).abs()
            } else {
                (x.min(u) - s.end).abs()
            }) < eps
                && ((v - y).abs() - t).abs() < eps
                && (0.88..1.14).contains(&((u - x).abs() / t))
        })?;
    let mut witness = None;
    for &(name, p) in quads {
        if name == id || p.len() != 4 {
            continue;
        }
        for j in 0..4 {
            let (c, d) = (p[j], p[(j + 1) % 4]);
            if !((a.distance(c) < eps && b.distance(d) < eps)
                || (a.distance(d) < eps && b.distance(c) < eps))
            {
                continue;
            }
            let (x, y) = xy(c);
            let (u, v) = xy(d);
            let (r, q) = xy(p[(j + 3) % 4]);
            let (m, n) = xy(p[(j + 2) % 4]);
            if (x - r).abs().max((u - m).abs()) > eps
                || (q - y) * (n - v) <= 0.
                || (q - y).abs().min((n - v).abs()) < 3. * t
            {
                continue;
            }
            // Both distant return vertices must lie on the opposite side
            // of the cut from the body, so a redraw cannot count as a turn.
            let center = if s.vertical {
                Point::new((s.lo + s.hi) * 0.5, (s.start + s.end) * 0.5)
            } else {
                Point::new((s.start + s.end) * 0.5, (s.lo + s.hi) * 0.5)
            };
            let side = |z: Point| (d - c).cross(z - c);
            if side(center) * side(p[(j + 2) % 4]) >= 0.
                || side(center) * side(p[(j + 3) % 4]) >= 0.
            {
                continue;
            }
            if witness.replace(name).is_some() {
                return None;
            }
        }
    }
    witness
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(id: &str, vertical: bool, lo: f64, hi: f64, start: f64, end: f64) -> VisiblePanel {
        VisiblePanel {
            source_ids: vec![id.into()],
            corners: Strip {
                vertical,
                lo,
                hi,
                start,
                end,
            }
            .corners(),
        }
    }

    fn stock() -> Vec<VisiblePanel> {
        let mut out = Vec::new();
        for (n, v, a, b) in [
            ("a", false, 20., 60.),
            ("b", false, 70., 110.),
            ("c", true, 20., 60.),
        ] {
            out.push(rect(&format!("{n}1"), v, 4., 8., a, b));
            out.push(rect(&format!("{n}2"), v, 8., 10., a, b));
            out.push(rect(&format!("{n}3"), v, 10., 14., a, b));
        }
        out
    }

    fn uncombined(rows: &[VisiblePanel]) {
        let out = combine(rows);
        assert_eq!(out.len(), rows.len());
        for (a, b) in out.iter().zip(rows) {
            assert_eq!(a.corners, b.corners);
            assert_eq!(a.source_ids, b.source_ids);
        }
    }
    #[test]
    fn each_ply_must_turn_and_only_the_common_body_is_placed() {
        let mut inputs = vec![];
        let mut quads = vec![];
        for (j, y) in [0., 40., 80.].into_iter().enumerate() {
            for (i, (a, b)) in [(0., 4.), (4., 6.), (6., 10.)].into_iter().enumerate() {
                let id = format!("ply{j}.{i}");
                let q = |x, h| Point::new(x, y + h);
                inputs.push(rect(&id, false, y + a, y + b, b, 60.));
                quads.push((id, [q(a, a), q(60., a), q(60., b), q(b, b)]));
                quads.push((
                    format!("turn{j}.{i}"),
                    [q(a, a), q(b, b), q(b, 25.), q(a, 25.)],
                ));
            }
        }
        let mut ps: Vec<_> = quads
            .iter()
            .map(|(id, p)| (id.as_str(), p.as_slice()))
            .collect();
        let actual = returns(&inputs, &ps);
        assert_eq!(actual.len(), 3);
        assert_eq!(
            actual[0].0.corners,
            rect("x", false, 0., 10., 10., 60.).corners
        );
        assert_eq!(actual[0].0.source_ids.len(), 3);
        assert!(actual[0].1.iter().any(|id| id == "turn0.0"));
        ps.pop();
        assert!(returns(&inputs, &ps).is_empty());
        let towards_body = [
            Point::new(6., 86.),
            Point::new(10., 90.),
            Point::new(10., 50.),
            Point::new(6., 50.),
        ];
        ps.push(("wrong", &towards_body));
        assert!(returns(&inputs, &ps).is_empty());
    }

    #[test]
    fn orthogonal_runs_keep_both_sides_of_opening_and_unrelated_ink() {
        for scale in [0.125, 1., 32.] {
            let mut rows = stock();
            rows[1] = rect("a2", false, 8.001, 10., 20., 60.);
            rows.push(rect("desk", true, 80., 86., 50., 85.));
            for p in &mut rows {
                for v in &mut p.corners {
                    v.x *= scale;
                    v.y *= scale;
                }
            }
            rows.reverse();
            let out = combine(&rows);
            assert_eq!(out.len(), 4);
            assert_eq!(out[0].corners, rows[0].corners);
            assert_eq!(out[1].corners[2], Point::new(14. * scale, 60. * scale));
            assert_eq!(out[2].corners[0], Point::new(70. * scale, 4. * scale));
            assert_eq!(out[3].corners[2], Point::new(60. * scale, 14. * scale));
            assert_eq!(out[3].source_ids, ["a1", "a2", "a3"]);
        }
    }

    #[test]
    fn common_interval_retains_mitred_shoulders_without_extending_width() {
        let mut rows = stock();
        rows[0] = rect("a1", false, 4., 8., 15., 60.);
        rows[2] = rect("a3", false, 10., 14., 20., 65.);
        let out = combine(&rows);
        assert_eq!(out.len(), 5);
        assert_eq!(out[0].corners, rect("a", false, 4., 14., 20., 60.).corners);
        assert_eq!(out[1].corners, rect("a1", false, 4., 8., 15., 20.).corners);
        assert_eq!(
            out[2].corners,
            rect("a3", false, 10., 14., 60., 65.).corners
        );
        assert_eq!(out[1].source_ids, ["a1"]);
    }

    #[test]
    fn missing_core_lateral_gap_and_ambiguous_layers_stay_separate() {
        let mut rows = stock();
        rows[1] = rect("a2", false, 8.01, 10., 20., 60.);
        uncombined(&rows);
        rows[1] = rect("a2", false, 8., 10., 40., 60.);
        uncombined(&rows);
        rows[1] = rect("a2", false, 8., 10., 20., 60.);
        for p in [
            rect("shadow", false, 4., 8., 20., 60.),
            rect("extra", false, 14., 18., 20., 60.),
            rect("cross", true, 35., 37., 1., 30.),
        ] {
            rows.push(p);
            uncombined(&rows);
            rows.pop();
        }
        rows.remove(1);
        uncombined(&rows);
    }

    #[test]
    fn parallel_bands_or_repeated_source_do_not_establish_stock() {
        let mut rows = stock();
        rows[0].source_ids = rows[3].source_ids.clone();
        uncombined(&rows);
        rows = stock();
        rows[1].source_ids = rows[2].source_ids.clone();
        uncombined(&rows);
        rows = stock();
        for p in &mut rows[6..] {
            let s = Strip::read(p).unwrap();
            p.corners = Strip {
                vertical: false,
                start: 120.,
                end: 160.,
                ..s
            }
            .corners();
        }
        uncombined(&rows);
    }
}
