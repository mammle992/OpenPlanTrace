//! Local width evidence for framed construction. Never promote the pen of a
//! whole path just because one of its legs or one station is still visible.
use super::{Graphics, Point, Primitive, Shape, Subpath, strokes::Device};
use crate::finish_visibility::VisibleStroke;
use crate::model::PageScan;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const LIMIT: usize = 4096;

pub(super) fn cover(
    history: &mut crate::finish_visibility::PaintHistory,
    paths: &[Subpath],
    g: &Graphics,
    order: u64,
) {
    let Some(clip) = g.clip.or(g.uncertain_clip) else {
        return;
    };
    // Near-white pens are not literal PDF white, so the general knockout
    // history can miss them. Carry their conservative bounds independently
    // for neutral junction tiles. Only native contrasting ink is exempt.
    let possible_mask = !matches!(g.stroke_ink,
        Some(super::visibility::NativeInk::Gray([v])) if (0.0..0.8).contains(&f64::from_bits(v)))
        && !matches!(g.stroke_ink, Some(super::visibility::NativeInk::Rgb(rgb))
            if rgb.iter().all(|&v|(0.0..0.8).contains(&f64::from_bits(v))));
    if g.pen_width <= 0. || !g.pen_width.is_finite() {
        if possible_mask {
            history.junction_mask(order, [clip.l, clip.t, clip.r, clip.b]);
        }
        history.local_cover(order, [clip.l, clip.t, clip.r, clip.b]);
        return;
    }
    let [a, b, c, d, _, _] = g.ctm.0;
    for path in paths {
        let Some(r) = path.bounds() else { continue };
        let reach = if let [start, end] = path.ps.as_slice()
            && start != end
            && path.curves == 0
        {
            // The enclosing square contains butt and round caps too. Its
            // transformed footprint avoids inventing a diagonal extension
            // into a parallel pen whose face only touches this stroke.
            let delta = *end - *start;
            let u = Point::new(d * delta.x - c * delta.y, a * delta.y - b * delta.x).unit();
            let radius = |x: f64, y: f64| {
                ((x * u.x + y * u.y).abs() + (-x * u.y + y * u.x).abs()).max(x.hypot(y))
            };
            (radius(a, c), radius(b, d))
        } else {
            let factor = g.miter_limit.max(2_f64.sqrt());
            (a.hypot(c) * factor, b.hypot(d) * factor)
        };
        let dx = reach.0 * g.pen_width * 0.5;
        let dy = reach.1 * g.pen_width * 0.5;
        if let Some(bounds) = clip.intersect(super::Rect {
            l: r.l - dx,
            r: r.r + dx,
            t: r.t - dy,
            b: r.b + dy,
        }) {
            if possible_mask {
                history.junction_mask(order, [bounds.l, bounds.t, bounds.r, bounds.b]);
            }
            history.local_cover(order, [bounds.l, bounds.t, bounds.r, bounds.b]);
        }
    }
}

/// A single, simple non-knockout text group with known Normal compositing.
/// Against the previously certified opaque black pen, alpha <= 0.30 and
/// neutral gray <= 0.5 leave every output component <= 0.15. At least 70%
/// of the original black/white contrast remains for equal glyph coverage.
pub(super) struct Overlay {
    first: usize,
    valid: bool,
    text: usize,
}
impl Overlay {
    pub(super) fn begin(
        group: &super::Dictionary,
        g: &Graphics,
        h: &crate::finish_visibility::PaintHistory,
    ) -> Option<Self> {
        let maximum = f64::from(0.3_f32);
        (g.material_state_safe
            && g.pen_state_safe
            && g.default_rendering_intent
            && !g.masked
            && !g.finish_clip_unsafe
            && g.uncertain_clip.is_none()
            && g.fill_alpha > 0.
            && g.fill_alpha <= maximum
            && g.stroke_alpha == g.fill_alpha
            && group.get(b"S").ok()?.as_name().ok()? == b"Transparency"
            && group.iter().all(|(key, value)| match key.as_slice() {
                b"S" => true,
                b"Type" => value.as_name().ok() == Some(b"Group"),
                b"K" | b"I" => value.as_bool().ok() == Some(false),
                _ => false,
            }))
        .then_some(Self {
            first: h.event_count(),
            valid: true,
            text: 0,
        })
    }
    pub(super) fn operator(&mut self, code: &str) {
        self.valid &= matches!(
            code,
            "q" | "Q"
                | "cm"
                | "re"
                | "W"
                | "W*"
                | "n"
                | "Do"
                | "w"
                | "RG"
                | "rg"
                | "BT"
                | "ET"
                | "Tm"
                | "Tf"
                | "Tj"
        );
    }
    pub(super) fn veto(&mut self) {
        self.valid = false;
    }
    pub(super) fn text(&mut self, g: &Graphics, known: bool) {
        self.text += 1;
        self.valid &= known
            && g.tr == 0
            && !g.masked
            && g.fill
            && g.default_rendering_intent
            && g.fill_device == Some(Device::Rgb)
            && g.solid_fill_safe
            && matches!(g.fill_ink,Some(super::visibility::NativeInk::Rgb([r,g,b])) if r==g && g==b && (0.0..=0.5).contains(&f64::from_bits(r)));
    }
    pub(super) fn finish(self, h: &mut crate::finish_visibility::PaintHistory) {
        if self.valid && self.text == 1 {
            h.single_text_overlay(self.first);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    #[serde(flatten)]
    pub(crate) pen: VisibleStroke,
    /// Station intervals of later black crossings, relative to the visible run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) marks: Vec<[f64; 2]>,
}

fn wall_role(layer: Option<&str>) -> bool {
    layer
        .and_then(crate::placement::framed_stock::role)
        .is_some()
}
fn near_axis(a: Point, b: Point) -> bool {
    let d = b - a;
    d.x.abs().min(d.y.abs()) <= 0.02 * d.x.abs().max(d.y.abs())
}
pub(super) fn eligible(layer: Option<&str>, id: &str, sub: &Subpath, g: &Graphics) -> bool {
    sub.curves == 0
        && !id.contains(":clip:")
        && g.pen_state_safe
        && g.material_state_safe
        && !g.finish_clip_unsafe
        && !g.masked
        && g.undashed_pen
        && g.stroke
        && g.stroke_alpha == 1.
        && g.black_pen
        && matches!(g.stroke_device, Some(Device::Gray | Device::Rgb))
        && g.default_rendering_intent
        && g.uncertain_clip.is_none()
        && g.pen_width > 0.
        && wall_role(layer)
}

fn segments(s: &Shape, mut f: impl FnMut(Point, Point)) {
    match s {
        Shape::Line { start, end } => f(*start, *end),
        Shape::Polyline {
            points,
            closed: false,
            filled: false,
        } if points.len() <= 64 => {
            for pair in points.windows(2) {
                f(pair[0], pair[1]);
            }
        }
        _ => {}
    }
}
#[derive(Default)]
pub(super) struct Tracker(Vec<(usize, VisibleStroke)>);
impl Tracker {
    pub(super) fn observe(&mut self, idx: usize, shape: &Shape, g: &Graphics) {
        let Some(scale) = g.ctm.similarity() else {
            return;
        };
        let width = scale * g.pen_width;
        if !width.is_finite() || width <= 0. {
            return;
        }
        segments(shape, |start, end| {
            if self.0.len() <= LIMIT && near_axis(start, end) && start.distance(end) >= 4. * width {
                let s = VisibleStroke {
                    source_id: String::new(),
                    start,
                    end,
                    width,
                };
                if g.contains_footprint(&s.footprint()) {
                    self.0.push((idx, s));
                }
            }
        })
    }
    pub(super) fn finish(self, items: &[Primitive]) -> Vec<VisibleStroke> {
        if self.0.len() > LIMIT {
            return vec![];
        }
        self.0
            .into_iter()
            .filter_map(|(idx, mut s)| {
                let p = items.get(idx)?;
                if p.stroke_width.is_some() {
                    return None;
                }
                s.source_id.clone_from(&p.id);
                Some(s)
            })
            .collect()
    }
}

fn covers(a: Point, b: Point, p: Point, q: Point) -> bool {
    let eps = 128. * f64::EPSILON * a.norm().max(b.norm()).max(1.);
    p.distance(q) > eps
        && [p, q]
            .iter()
            .all(|&z| crate::model::on_segment(z, a, b).0.distance(z) <= eps)
}
impl Evidence {
    fn supports(&self, start: Point, end: Point) -> bool {
        let p = &self.pen;
        if !covers(p.start, p.end, start, end) {
            return false;
        }
        let a = start.distance(p.start);
        let b = end.distance(p.start);
        let span = (a - b).abs();
        let mut covered = 0.;
        let mut broad = false;
        let mut margin = f64::INFINITY;
        for &[lo, hi] in &self.marks {
            let hit = (hi.min(a.max(b)) - lo.max(a.min(b))).max(0.);
            if hit > 0. {
                broad |= hi - lo > 12. * p.width;
                margin = margin.min(lo - a.min(b)).min(a.max(b) - hi);
            }
            covered += hit;
        }
        // An oblique leader head can project farther along the stud
        // than a dimension slash. Demand clean terminals and at least
        // ninety percent unaffected native pen for the entire query.
        span >= 4. * p.width
            && if broad {
                margin >= 4. * p.width && covered <= 0.1 * span
            } else {
                covered <= 0.2 * span
            }
    }
}
pub(crate) fn width(page: &PageScan, id: &str, start: Point, end: Point) -> Option<f64> {
    let evidence = &page.finish_visibility.as_ref()?.local_pens;
    let first = evidence.partition_point(|e| e.pen.source_id.as_str() < id);
    evidence[first..]
        .iter()
        .take_while(|e| e.pen.source_id == id)
        .find(|e| e.supports(start, end))
        .map(|e| e.pen.width)
}

pub(crate) fn validate(rows: &[Evidence], sources: &HashMap<&str, &Primitive>) -> bool {
    if rows.len() > LIMIT
        || rows
            .windows(2)
            .any(|p| p[0].pen.source_id > p[1].pen.source_id)
    {
        return false;
    }
    for group in rows.chunk_by(|a, b| a.pen.source_id == b.pen.source_id) {
        let id = group[0].pen.source_id.as_str();
        let Some(p) = sources.get(id) else {
            return false;
        };
        if !wall_role(p.layer.as_deref())
            || p.stroke_width.is_some()
            || id.contains(":clip:")
            || group.len() > 64
        {
            return false;
        }
        for (i, e) in group.iter().enumerate() {
            let s = &e.pen;
            let length = s.start.distance(s.end);
            if !s.width.is_finite()
                || s.width <= 0.
                || s.width != group[0].pen.width
                || !length.is_finite()
                || length < 4. * s.width
                || !near_axis(s.start, s.end)
                || e.marks.len() > 32
                || e.marks
                    .iter()
                    .any(|&[a, b]| !(0. <= a && a < b && b <= length && b - a <= 16. * s.width))
                || e.marks.windows(2).any(|p| p[0][1] >= p[1][0])
                || group[..i].iter().any(|r| overlap(&r.pen, s))
            {
                return false;
            }
            let mut found = false;
            segments(&p.shape, |a, b| found |= covers(a, b, s.start, s.end));
            if !found {
                return false;
            }
        }
    }
    true
}
pub(crate) fn overlap(a: &VisibleStroke, b: &VisibleStroke) -> bool {
    let d = (a.end - a.start).unit();
    let u = (b.start - a.start).dot(d);
    let v = (b.end - a.start).dot(d);
    (b.start - a.start).cross(d).abs() <= 1e-8
        && (b.end - a.start).cross(d).abs() <= 1e-8
        && u.max(v).min(a.start.distance(a.end)) - u.min(v).max(0.) > 1e-8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finish_visibility::PaintHistory;
    use crate::input::pdf::{Mat, Rect};
    const ID: &str = "pdf:p1:path:1:subpath:1";

    fn graphics() -> Graphics {
        Graphics::new(
            Mat::ID,
            Rect {
                l: 0.,
                t: 0.,
                r: 200.,
                b: 200.,
            },
        )
    }
    fn point(x: f64) -> Point {
        Point::new(x, 20.)
    }
    fn source() -> Primitive {
        Primitive {
            id: ID.to_owned(),
            layer: Some("Plan|A-Stud".into()),
            layer_category_override: None,
            stroke_width: None,
            shape: Shape::Polyline {
                points: vec![point(10.), point(120.), Point::new(120., 70.)],
                closed: false,
                filled: false,
            },
        }
    }
    fn history() -> PaintHistory {
        let mut capture = Tracker::default();
        let p = source();
        let g = graphics();
        assert!(eligible(p.layer.as_deref(), ID, &Subpath::default(), &g));
        capture.observe(0, &p.shape, &g);
        let mut h = PaintHistory::default();
        h.record_ink(ID.into(), 2);
        h.local = capture.finish(&[p]);
        h
    }
    fn rows(h: PaintHistory) -> Vec<Evidence> {
        h.certify_with_optional(1, vec![], vec![]).local_pens
    }
    #[test]
    fn split_covered_leg_only_never_interpolates_across_an_eraser() {
        let mut h = history();
        h.record_bounds(1, Point::new(0., 0.), Point::new(150., 150.));
        h.record_bounds(3, Point::new(31., 10.), Point::new(44., 30.));
        let r = rows(h);
        assert_eq!(r.len(), 3);
        assert!(r.iter().any(|e| e.supports(point(31.), point(10.))));
        assert!(r.iter().any(|e| e.supports(point(44.), point(120.))));
        assert!(
            r.iter()
                .any(|e| e.supports(point(120.), Point::new(120., 70.)))
        );
        assert!(!r.iter().any(|e| e.supports(point(10.), point(120.))));
        assert!(!r.iter().any(|e| e.supports(point(42.), point(119.))));
        assert!(
            !r.iter()
                .any(|e| e.supports(point(50.), Point::new(120., 70.)))
        );
    }
    #[test]
    fn crossing_ink_cannot_prove_a_hidden_or_short_return() {
        let mut h = history();
        let mark = vec![
            Point::new(41., 10.),
            Point::new(40., 30.),
            Point::new(47., 30.),
        ];
        let clip = vec![
            Point::new(0., 0.),
            Point::new(100., 0.),
            Point::new(100., 100.),
            Point::new(0., 100.),
        ];
        h.record_fill(4, vec![mark], false, clip, true);
        let r = rows(h);
        let run = r
            .iter()
            .find(|e| e.supports(point(19.), point(112.)))
            .unwrap();
        assert_eq!(run.marks.len(), 1);
        assert!(!run.supports(point(39.), point(46.)));
        assert!(!run.supports(point(9.), point(119.)));
        assert!(!run.supports(point(20.), Point::new(51., 20.1)));
        let text = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Vec<Evidence>>(&text).unwrap(), r);
    }
    #[test]
    fn later_gray_line_or_hairline_withholds_local_width_but_earlier_gray_does_not() {
        let mut g = graphics();
        g.black_pen = false;
        g.stroke_ink = Some(super::super::visibility::NativeInk::Gray([
            0.65_f64.to_bits()
        ]));
        let path = Subpath {
            ps: vec![Point::new(60., 18.), Point::new(60., 30.)],
            lines: 1,
            ..Default::default()
        };
        let paint = |h: &mut PaintHistory, g: &Graphics, order| {
            super::super::finish::paint(
                h,
                std::slice::from_ref(&path),
                g,
                false,
                true,
                false,
                order,
            );
        };
        let mut h = history();
        paint(&mut h, &g, 1);
        assert!(
            rows(h.clone())
                .iter()
                .any(|e| e.supports(point(15.), point(80.)))
        );
        paint(&mut h, &g, 3);
        let r = rows(h.clone());
        assert!(r.iter().any(|e| e.supports(point(15.), point(56.))));
        assert!(!r.iter().any(|e| e.supports(point(15.), point(80.))));
        assert_eq!(h.event_count(), 0);
        let mut touch = history();
        let adjacent = Subpath {
            ps: vec![Point::new(38., 21.), Point::new(64., 21.)],
            lines: 1,
            ..Default::default()
        };
        cover(&mut touch, &[adjacent], &g, 3);
        assert!(
            rows(touch)
                .iter()
                .any(|e| e.supports(point(15.), point(80.)))
        );
        g.pen_width = 0.;
        paint(&mut h, &g, 4);
        assert!(rows(h).is_empty());
    }
    #[test]
    fn wider_black_crossing_requires_clean_terminals_and_ninety_percent_clear() {
        let mut run = rows(history()).remove(0);
        run.pen.width = 0.25;
        run.marks = vec![[46., 49.75]];
        assert!(run.supports(point(10.), point(120.)));
        assert!(!run.supports(point(35.), point(65.)));
        assert!(!run.supports(point(10.), point(60.)));
        assert!(!run.supports(point(58.), point(120.)));
    }
    #[test]
    fn form_text_is_confined_to_rotated_clip_even_if_its_bounds_span_the_sheet() {
        let mut h = history();
        h.record_text_bounds(
            4,
            Point::new(0., 0.),
            Point::new(160., 160.),
            vec![
                Point::new(0., 0.),
                Point::new(12., 0.),
                Point::new(160., 148.),
                Point::new(160., 160.),
            ],
        );
        let r = rows(h);
        assert!(r.iter().any(|e| e.supports(point(33.), point(120.))));
        assert!(!r.iter().any(|e| e.supports(point(14.), point(40.))));
        assert!(
            r.iter()
                .any(|e| e.supports(point(120.), Point::new(120., 70.)))
        );
    }
    #[test]
    fn only_one_simple_low_alpha_text_group_can_preserve_the_opaque_base() {
        let mut parent = graphics();
        parent.fill_alpha = 0.3;
        parent.stroke_alpha = 0.3;
        let mut group = super::super::Dictionary::new();
        group.set("S", super::super::Object::Name(b"Transparency".to_vec()));
        let clip = vec![
            Point::new(0., 0.),
            Point::new(200., 0.),
            Point::new(200., 200.),
            Point::new(0., 200.),
        ];
        let draw = |h: &mut PaintHistory, code: &str, known: bool, level: f64| {
            let mut overlay = Overlay::begin(&group, &parent, h).unwrap();
            let mut child = parent.clone();
            child.fill_device = Some(Device::Rgb);
            child.fill_ink = Some(super::super::visibility::NativeInk::Rgb(
                [level.to_bits(); 3],
            ));
            overlay.operator(code);
            overlay.text(&child, known);
            h.record_text_bounds(4, clip[0], clip[2], clip.clone());
            overlay.finish(h);
        };
        let mut h = history();
        draw(&mut h, "Tj", true, 0.4);
        assert_eq!(rows(h.clone()).len(), 2);
        draw(&mut h, "Tj", true, 0.4);
        assert!(rows(h).is_empty());
        for (code, known, level) in [
            ("gs", true, 0.4),
            ("f", true, 0.4),
            ("Tj", false, 0.4),
            ("Tj", true, 1.),
        ] {
            let mut h = history();
            draw(&mut h, code, known, level);
            assert!(rows(h).is_empty());
        }
        parent.fill_alpha = 0.5;
        parent.stroke_alpha = 0.5;
        assert!(Overlay::begin(&group, &parent, &history()).is_none());
        parent.fill_alpha = 0.3;
        parent.stroke_alpha = 0.3;
        group.set("K", super::super::Object::Boolean(true));
        assert!(Overlay::begin(&group, &parent, &history()).is_none());
    }
    #[test]
    fn dot_inside_existing_ink_is_a_mark_but_the_same_knockout_splits_the_run() {
        let dot = vec![
            Point::new(38., 19.8),
            Point::new(38.4, 19.8),
            Point::new(38.4, 20.2),
            Point::new(38., 20.2),
        ];
        let mut h = history();
        h.record_fill(3, vec![dot.clone()], false, dot.clone(), true);
        let r = rows(h.clone());
        let run = r
            .iter()
            .find(|e| e.supports(point(24.), point(101.)))
            .unwrap();
        assert_eq!(run.marks.len(), 1);
        h.record_paths(4, vec![dot.clone()], false, dot);
        assert!(!rows(h).iter().any(|e| e.supports(point(24.), point(101.))));
    }
    #[test]
    fn tilted_stud_obeys_all_four_corners_of_a_mask_and_a_separate_budget() {
        let mut h = history();
        h.local.truncate(1);
        h.local[0].end.y = 19.;
        h.record_bounds(3, Point::new(45., 12.), Point::new(50., 28.));
        let r = rows(h.clone());
        assert_eq!(r.len(), 2);
        assert!(r[0].pen.end.x < 45. && r[1].pen.start.x > 50.);
        h.local.resize(LIMIT + 1, h.local[0].clone());
        let result = h.certify_with_optional(1, vec![], vec![]);
        assert!(result.local_pens.is_empty());
        assert_eq!(
            result.status,
            crate::finish_visibility::VisibilityStatus::Available
        );
    }
    #[test]
    fn role_and_graphics_checks_keep_annotation_and_unknown_ink_out() {
        let mut g = graphics();
        let s = Subpath::default();
        for layer in ["A-Furniture-Wall", "A-Window", "A-Dimensions", "A-Tags"] {
            assert!(!eligible(Some(layer), ID, &s, &g));
        }
        let yes = |g: &Graphics| eligible(Some("A-Wall"), ID, &s, g);
        assert!(yes(&g));
        g.undashed_pen = false;
        assert!(!yes(&g));
        g = graphics();
        g.finish_clip_unsafe = true;
        assert!(!yes(&g));
        g = graphics();
        g.masked = true;
        assert!(!yes(&g));
        g = graphics();
        g.default_rendering_intent = false;
        assert!(!yes(&g));
        g = graphics();
        g.stroke_alpha = 0.9;
        assert!(!yes(&g));
        g = graphics();
        g.stroke_device = None;
        assert!(!yes(&g));
    }
    #[test]
    fn replay_rejects_offsets_duplicates_bad_masks_and_unrelated_roles() {
        let p = source();
        let sources = HashMap::from([(ID, &p)]);
        let mut r = rows(history());
        assert!(validate(&r, &sources));
        r.push(r[0].clone());
        assert!(!validate(&r, &sources));
        r.pop();
        r[0].marks = vec![[0., 17.]];
        assert!(!validate(&r, &sources));
        r[0].marks.clear();
        r[0].pen.start.x -= 0.01;
        assert!(!validate(&r, &sources));
        let mut p = source();
        p.layer = Some("A-Windows".into());
        assert!(!validate(&rows(history()), &HashMap::from([(ID, &p)])));
        p = source();
        p.stroke_width = Some(1.);
        assert!(!validate(&rows(history()), &HashMap::from([(ID, &p)])));
    }
}
