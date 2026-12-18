//! A closed symbol with no independent material evidence must not become a wall.
use super::{WallDecision, WallReason, WallStatus};
use crate::model::{PageScan, Point, Primitive, Shape, Wall};
use std::collections::HashMap;
struct Local {
    a: Point,
    axis: Point,
    width: f64,
    length: f64,
}
impl Local {
    fn new(w: &Wall) -> Option<Self> {
        let len = w.start.distance(w.end);
        if !(len > 0. && w.thickness > 0. && len <= 12. * w.thickness) || w.curve.is_some() {
            return None;
        }
        Some(Self {
            a: w.start,
            axis: (w.end - w.start).unit(),
            width: w.thickness,
            length: len / w.thickness,
        })
    }
    // Both coordinates in wall thicknesses. The origin is the center of one cap.
    fn at(&self, p: Point) -> Point {
        let q = p - self.a;
        Point::new(
            q.dot(self.axis) / self.width,
            self.axis.cross(q) / self.width,
        )
    }
    fn panel(&self, s: &Shape) -> Option<(f64, f64)> {
        let Shape::Polyline {
            points,
            closed,
            filled: false,
        } = s
        else {
            return None;
        };
        if !(points.len() == 4 && *closed || points.len() == 5 && points[0] == points[4]) {
            return None;
        }
        let ps = [0, 1, 2, 3].map(|i| self.at(points[i]));
        let lo = ps.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let hi = ps.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
        if lo < -EPS || hi > self.length + EPS || !(1.0..=5.0).contains(&(hi - lo)) {
            return None;
        }
        let mut corners = 0u8;
        for (i, p) in ps.iter().enumerate() {
            let next = ps[(i + 1) % 4];
            if (p.y.abs() - 0.5).abs() > EPS
                || (p.x - lo).abs().min((p.x - hi).abs()) > EPS
                || (p.x - next.x).abs().min((p.y - next.y).abs()) > EPS
            {
                return None;
            }
            corners |= 1 << (2 * usize::from(p.y > 0.) + usize::from(p.x > lo + EPS));
        }
        (corners == 15).then_some((lo, hi))
    }
    fn has_label(&self, frame: &Primitive, lo: f64, hi: f64, marks: &[&Primitive]) -> bool {
        let mut glyphs = vec![];
        for m in marks {
            if m.layer != frame.layer {
                continue;
            }
            match &m.shape {
                Shape::Text { at, value, height }
                    if (0.35..=1.25).contains(&(*height / self.width))
                        && !value.trim().is_empty() =>
                {
                    let q = self.at(*at);
                    if q.x > lo && q.x < hi && q.y.abs() < 0.5 {
                        return true;
                    }
                }
                Shape::Polyline { points, .. } if (7..=60).contains(&points.len()) => {
                    let p = self.at(points[0]);
                    if p.x <= lo || p.x >= hi || p.y.abs() >= 0.49 {
                        continue;
                    }
                    let (mut l, mut r, mut t, mut b) = (p.x, p.x, p.y, p.y);
                    for &v in &points[1..] {
                        let q = self.at(v);
                        l = l.min(q.x);
                        r = r.max(q.x);
                        t = t.min(q.y);
                        b = b.max(q.y);
                    }
                    if l > lo
                        && r < hi
                        && t > -0.49
                        && b < 0.49
                        && (0.25..0.9).contains(&(b - t))
                        && (0.1..0.75).contains(&(r - l))
                    {
                        glyphs.push((l, r, t, b));
                    }
                }
                _ => {}
            }
        }
        glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
        glyphs.windows(3).any(|row| {
            row.windows(2).all(|p| {
                p[0].1 < p[1].0 && (p[0].2 - p[1].2).abs() < 0.10 && (p[0].3 - p[1].3).abs() < 0.10
            })
        })
    }
}
const EPS: f64 = 0.025;
/// Require complete coverage by one or more unfilled label boxes. A loose
/// text anchor on a real wall, or just one marked end, is insufficient.
pub(crate) fn enclosed_label(
    w: &Wall,
    source: &HashMap<&str, &Primitive>,
    marks: &[&Primitive],
) -> bool {
    let Some(loc) = Local::new(w) else {
        return false;
    };
    if w.source_ids.len() > 16 {
        return false;
    }
    let mut ranges = vec![];
    for id in &w.source_ids {
        let Some(&p) = source.get(id.as_str()) else {
            continue;
        };
        if let Some((lo, hi)) = loc.panel(&p.shape)
            && loc.has_label(p, lo, hi, marks)
        {
            ranges.push((lo, hi))
        }
    }
    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut end = 0.0_f64;
    for (a, b) in ranges {
        if a > end + EPS {
            return false;
        }
        end = end.max(b);
    }
    end > 0. && end >= loc.length - EPS
}

// Front views often show a short opening twice, with a reveal on three
// sides and a projecting sill. Require all three features in the same local
// coordinate system. A thick line, a double wall or an isolated pier alone
// does not supply that evidence.
fn nested_frame(w: &Wall, lines: &[&Primitive]) -> bool {
    let Some(loc) = Local::new(w) else {
        return false;
    };
    if !(1.25..=4.).contains(&loc.length) {
        return false;
    }
    let mut faces = [0u8; 2];
    let mut caps = [0u8; 2];
    let mut outer: [Vec<(f64, f64, f64)>; 2] = Default::default();
    let mut bars = vec![];
    const E: f64 = 0.002;
    for line in lines {
        let Shape::Line { start, end } = line.shape else {
            continue;
        };
        let (p, q) = (loc.at(start), loc.at(end));
        if (p.y - q.y).abs() <= E {
            let (l, r) = (p.x.min(q.x), p.x.max(q.x));
            let i = usize::from(p.y > 0.);
            if (p.y.abs() - 0.5).abs() <= E && l.abs() <= E && (r - loc.length).abs() <= E {
                faces[i] = faces[i].saturating_add(1);
            } else if (0.51..=0.65).contains(&p.y.abs())
                && l >= -0.2
                && r <= loc.length + 0.2
                && l <= E
                && r >= loc.length - E
            {
                outer[i].push((l, r, p.y));
            }
        } else if (p.x - q.x).abs() <= E {
            let (b, t) = (p.y.min(q.y), p.y.max(q.y));
            if (b + 0.5).abs() <= E && (t - 0.5).abs() <= E {
                if p.x.abs() <= E {
                    caps[0] = caps[0].saturating_add(1);
                }
                if (p.x - loc.length).abs() <= E {
                    caps[1] = caps[1].saturating_add(1);
                }
            } else if (-0.85..-0.5).contains(&b)
                && (0.5..0.85).contains(&t)
                && (p.x.abs() < 0.2 || (p.x - loc.length).abs() < 0.2)
            {
                bars.push((p.x, b, t));
            }
        }
    }
    if faces.into_iter().chain(caps).any(|n| n < 2)
        || bars.len() > 32
        || outer.iter().any(|v| v.len() > 8)
    {
        return false;
    }
    let bar = |x: f64, a: f64, b: f64| {
        bars.iter()
            .any(|&(y, l, r)| (y - x).abs() <= E && (l - a).abs() <= E && (r - b).abs() <= E)
    };
    for &(l, r, b) in &outer[0] {
        for &(u, v, t) in &outer[1] {
            if (l - u).abs() > E || (r - v).abs() > E || !bar(l, b, t) || !bar(r, b, t) {
                continue;
            }
            let (end, sign) = if l.abs() <= E && r > loc.length + 0.01 {
                (0., -1.)
            } else if (r - loc.length).abs() <= E && l < -0.01 {
                (loc.length, 1.)
            } else {
                continue;
            };
            if bars.iter().any(|&(x, a, c)| {
                a < b - 0.02
                    && c > t + 0.02
                    && (0.01..0.15).contains(&((x - end) * sign))
                    && bar(end, a, c)
            }) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn withhold(page: &PageScan, decisions: &mut [WallDecision]) {
    if !decisions
        .iter()
        .any(|d| d.reason == WallReason::ContrastingCappedWallFaces)
    {
        return;
    }
    let source: HashMap<_, _> = page.primitives.iter().map(|v| (v.id.as_str(), v)).collect();
    let mut marks = Vec::new();
    let mut lines = Vec::new();
    for p in &page.primitives {
        match &p.shape {
            Shape::Text { .. } => marks.push(p),
            Shape::Polyline { points, .. } if (7..=60).contains(&points.len()) => marks.push(p),
            Shape::Line { .. } if p.layer.is_none() && p.stroke_width.is_some_and(|v| v > 0.) => {
                lines.push(p)
            }
            _ => {}
        }
    }
    let mut work = 16_000_000usize;
    for (w, d) in page.walls.iter().zip(decisions) {
        if d.status != WallStatus::Ready
            || d.reason != WallReason::ContrastingCappedWallFaces
            || Local::new(w).is_none()
        {
            continue;
        }
        let possible_frame = w.source_ids.len() >= 4
            && w.source_ids.iter().all(|key| {
                source
                    .get(key.as_str())
                    .is_some_and(|p| p.layer.is_none() && matches!(p.shape, Shape::Line { .. }))
            });
        let cost = if possible_frame {
            lines.len()
        } else {
            marks.len().saturating_mul(w.source_ids.len())
        };
        let Some(remain) = work.checked_sub(cost) else {
            continue;
        };
        work = remain;
        let reason = if possible_frame && nested_frame(w, &lines) {
            WallReason::NestedFrameOutline
        } else if !possible_frame && enclosed_label(w, &source, &marks) {
            WallReason::EnclosedAnnotation
        } else {
            continue;
        };
        // Keep the observation and every supporting primitive for review.
        d.status = WallStatus::Review;
        d.reason = reason;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyEvidence;
    fn wall() -> Wall {
        Wall {
            id: "w".into(),
            page: 1,
            start: Point::new(0., 0.),
            end: Point::new(30., 0.),
            thickness: 10.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["box".into()],
            requires_review: true,
        }
    }
    fn prim(id: &str, shape: Shape) -> Primitive {
        Primitive {
            id: id.into(),
            layer: None,
            stroke_width: Some(0.5),
            layer_category_override: None,
            shape,
        }
    }
    fn panel(lo: f64, hi: f64) -> Primitive {
        prim(
            "box",
            Shape::Polyline {
                points: [(lo, -5.), (hi, -5.), (hi, 5.), (lo, 5.), (lo, -5.)]
                    .map(|(x, y)| Point::new(x, y))
                    .to_vec(),
                closed: false,
                filled: false,
            },
        )
    }
    #[test]
    fn label_coverage_must_span_an_unfilled_box_on_the_same_layer() {
        let mut w = wall();
        let p = panel(0., 30.);
        let mut text = prim(
            "txt",
            Shape::Text {
                at: Point::new(3., 2.),
                height: 7.,
                value: "A".into(),
            },
        );
        let detect = |w: &Wall, p: &Primitive, t: &Primitive| {
            enclosed_label(w, &HashMap::from([("box", p)]), &[t])
        };
        assert!(detect(&w, &p, &text));
        std::mem::swap(&mut w.start, &mut w.end);
        assert!(detect(&w, &p, &text));
        assert!(!detect(&w, &panel(0., 21.), &text));
        let mut filled = p.clone();
        if let Shape::Polyline { filled, .. } = &mut filled.shape {
            *filled = true;
        }
        assert!(!detect(&w, &filled, &text));
        text.layer = Some("separate".into());
        assert!(!detect(&w, &p, &text));
    }
    #[test]
    fn outlined_glyphs_need_a_row_and_complete_coverage() {
        let p = panel(0., 30.);
        let src = HashMap::from([("box", &p)]);
        let letters = [3., 9., 15.].map(|x| {
            prim(
                "path",
                Shape::Polyline {
                    points: [
                        (0., -3.),
                        (3., -3.),
                        (3., 1.),
                        (2., 1.),
                        (2., 3.),
                        (0., 3.),
                        (0., -3.),
                    ]
                    .map(|(u, v)| Point::new(x + u, v))
                    .to_vec(),
                    closed: true,
                    filled: false,
                },
            )
        });
        let marks = letters.iter().collect::<Vec<_>>();
        assert!(enclosed_label(&wall(), &src, &marks));
        assert!(!enclosed_label(&wall(), &src, &marks[..2]));
    }
    #[test]
    fn two_complete_rectangles_need_an_outer_reveal_and_projecting_sill() {
        let mut strokes = vec![];
        let mut add = |x, y, a, b| {
            strokes.push(prim(
                "edge",
                Shape::Line {
                    start: Point::new(x, y),
                    end: Point::new(a, b),
                },
            ))
        };
        for _ in 0..2 {
            add(0., -5., 30., -5.);
            add(0., 5., 30., 5.);
            add(0., -5., 0., 5.);
            add(30., -5., 30., 5.);
        }
        add(-0.6, -5.6, 30., -5.6);
        add(-0.6, 5.6, 30., 5.6);
        add(-0.6, -5.6, -0.6, 5.6);
        add(30., -5.6, 30., 5.6);
        add(30., -6.2, 30., 6.2);
        add(30.55, -6.2, 30.55, 6.2);
        let lines = strokes.iter().collect::<Vec<_>>();
        assert!(nested_frame(&wall(), &lines));
        assert!(!nested_frame(&wall(), &lines[..13]));
        assert!(!nested_frame(&wall(), &lines[1..]));
    }
}
