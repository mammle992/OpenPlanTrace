//! Page-space lineweights are usable only while the entire stroked primitive stays visible.
use super::{
    Dictionary, Graphics, Object, Pdf, Point, Primitive, Rect, Shape, Subpath, numbers, resource,
    visibility::VisibleFills,
};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Device {
    Gray,
    Rgb,
    Cmyk,
}

impl Device {
    pub(super) fn native(doc: &Pdf, resources: Option<&Dictionary>, name: &[u8]) -> Option<Self> {
        let (space, substitution): (Self, &[u8]) = match name {
            b"DeviceGray" => (Self::Gray, b"DefaultGray"),
            b"DeviceRGB" => (Self::Rgb, b"DefaultRGB"),
            b"DeviceCMYK" => (Self::Cmyk, b"DefaultCMYK"),
            _ => return None,
        };
        resource(doc, resources, b"ColorSpace", substitution)
            .is_none()
            .then_some(space)
    }
    pub(super) fn exact_black(self, components: &[Object]) -> bool {
        match self {
            Self::Gray => numbers(components) == Some([0.]),
            Self::Rgb => numbers(components) == Some([0., 0., 0.]),
            Self::Cmyk => numbers(components) == Some([0., 0., 0., 1.]),
        }
    }
    pub(super) fn name(self) -> &'static [u8] {
        match self {
            Self::Gray => b"DeviceGray",
            Self::Rgb => b"DeviceRGB",
            Self::Cmyk => b"DeviceCMYK",
        }
    }
}

pub(super) struct StrokeWidths {
    pub(super) local: super::local_pen::Tracker,
    pub(super) footprints: VisibleFills<(usize, Option<Device>, bool)>,
    pending: Vec<(usize, f64, usize)>,
    ticked: BTreeSet<usize>,
}

// A CAD dimension tick can be drawn as two triangular halves with an
// explicit hairline along their shared diagonal. The pen must match the
// underlying native black, and the other device must also be exact native
// black. This is not a general Gray/RGB, fill-only or CMYK equivalence.
fn dimension_tick(paths: &[Subpath], g: &Graphics) -> Option<[Point; 4]> {
    let [first, second] = paths else { return None };
    if !matches!(
        (g.stroke_device, g.fill_device),
        (Some(Device::Gray), Some(Device::Rgb)) | (Some(Device::Rgb), Some(Device::Gray))
    ) || !g.black_pen
        || !g.black_fill
        || !g.stroke
        || g.stroke_alpha != 1.
        || g.opaque_native_ink().is_none()
        || !g.undashed_pen
        || g.pen_width != 0.
        || g.finish_clip_unsafe
        || g.uncertain_clip.is_some()
        || paths
            .iter()
            .any(|s| !s.closed || s.curves != 0 || s.ps.len() != 3)
    {
        return None;
    }
    let mut common = first.ps.iter().copied().filter(|p| second.ps.contains(p));
    let (b, c) = (common.next()?, common.next()?);
    let a = *first.ps.iter().find(|p| !second.ps.contains(p))?;
    let d = *second.ps.iter().find(|p| !first.ps.contains(p))?;
    let points = [a, b, d, c];
    let (mut u, mut v) = (a - b, a - c);
    if v.norm() > u.norm() {
        std::mem::swap(&mut u, &mut v)
    }
    if !(0.0..=5.).contains(&b.distance(c))
        || !(4.0..=20.).contains(&(u.norm() / v.norm()))
        || u.unit().dot(v.unit()).abs() > 0.22
        || (a + d - b - c).norm() > 0.4 * v.norm()
        || !g.contains_footprint(&points)
    {
        return None;
    }
    Some(points)
}

fn crosses_rail(tick: [Point; 4], rail: &[Point; 4]) -> bool {
    let axis = rail[1] - rail[0];
    let origin = (rail[0] + rail[3]) * 0.5;
    let length = axis.norm();
    let u = axis.unit();
    let diagonal = tick[1] - tick[3];
    // Leave at least one tick length plus the stroke cap at both ends.
    // No parallel redraws or accumulated exclusions.
    let margin = diagonal.norm() + rail[0].distance(rail[3]) * 0.5 * 2_f64.sqrt();
    diagonal.norm() <= 0.06 * length
        && (0.35..=0.94).contains(&u.dot(diagonal.unit()).abs())
        && tick
            .iter()
            .all(|&p| (margin..=length - margin).contains(&(p - origin).dot(u)))
        && tick.iter().any(|&p| (p - origin).cross(u) < 0.)
        && tick.iter().any(|&p| (p - origin).cross(u) > 0.)
}

impl StrokeWidths {
    pub(super) fn new(page: Rect) -> Self {
        Self {
            local: Default::default(),
            footprints: VisibleFills::new(page),
            pending: vec![],
            ticked: BTreeSet::new(),
        }
    }

    pub(super) fn paint(&mut self, paths: &[Subpath], g: &Graphics, even_odd: bool, stroke: bool) {
        let black = g
            .fill_device
            .filter(|_| g.black_fill && g.fill_alpha == 1. && g.pen_state_safe && !g.masked);
        let tick = if stroke && black.is_some() {
            dimension_tick(paths, g)
        } else {
            None
        };
        self.footprints.paint_clipped_where(
            paths,
            g,
            even_odd,
            |&(idx, source, straight), corners, _| {
                if black.is_some() && black == source {
                    return false;
                }
                !(straight
                    && source == g.stroke_device
                    && tick.is_some_and(|t| crosses_rail(t, corners))
                    && self.ticked.insert(idx))
            },
        );
    }

    pub(super) fn observe(&mut self, idx: usize, shape: &Shape, sub: &Subpath, g: &Graphics) {
        if self.footprints.exhausted()
            || !g.pen_state_safe
            || !g.undashed_pen
            || !g.stroke
            || g.stroke_alpha != 1.
            || g.pen_width <= 0.
            || !g.pen_width.is_finite()
        {
            return;
        }
        let straight = matches!(shape, Shape::Line { .. })
            && sub.curves == 0
            && g.default_rendering_intent
            && g.material_state_safe
            && !g.finish_clip_unsafe
            && !g.masked
            && g.uncertain_clip.is_none();
        let id = (idx, g.stroke_device.filter(|_| g.black_pen), straight);
        let uniform = g.ctm.similarity().map(|scale| scale * g.pen_width);
        let [a, b, c, d, _, _] = g.ctm.0;
        let scale = |v: Point| (a * v.x + b * v.y).hypot(c * v.x + d * v.y);
        // An arc or flattened Bezier has a unique width only under a similarity.
        // Bounding the true control points avoids certifying a masked curve between samples.
        if sub.curves != 0 {
            if let (Some(width), Some(r)) = (uniform, sub.bounds()) {
                let reach = width / 2. * g.miter_limit.max(2_f64.sqrt());
                let corners = [
                    Point::new(r.l - reach, r.t - reach),
                    Point::new(r.r + reach, r.t - reach),
                    Point::new(r.r + reach, r.b + reach),
                    Point::new(r.l - reach, r.b + reach),
                ];
                if width.is_finite() && g.contains_footprint(&corners) {
                    self.footprints.add(id, corners);
                    self.pending.push((idx, width, 1));
                }
            }
            return;
        }
        let (points, closed) = match shape {
            Shape::Line { start, end } => (&[*start, *end][..], false),
            Shape::Polyline {
                points,
                closed,
                filled: false,
            } => (points.as_slice(), *closed),
            _ => return,
        };
        let mut width: Option<f64> = None;
        let mut count = 0usize;
        for (&p, &q) in points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .take(if closed {
                points.len()
            } else {
                points.len().saturating_sub(1)
            })
        {
            if p == q {
                continue;
            }
            let u = (q - p).unit();
            let n = Point::new(-u.y, u.x);
            let w = uniform.unwrap_or_else(|| g.pen_width * scale(n));
            if !w.is_finite() || w <= 0. || width.is_some_and(|v| (v - w).abs() > 1e-9 * w) {
                return;
            }
            width = Some(w);
            // Under a shear the transformed butt end is oblique. Project its
            // pen radius along the centerline as a conservative bound.
            let half = w * 0.5;
            let tip = if uniform.is_some() && !g.projecting_cap {
                0.
            } else {
                g.pen_width * scale(u) * 0.5 * 2_f64.sqrt()
            };
            let corners = [
                p - u * tip + n * half,
                q + u * tip + n * half,
                q + u * tip - n * half,
                p - u * tip - n * half,
            ];
            if !g.contains_footprint(&corners) {
                return;
            }
            self.footprints.add(id, corners);
            count += 1;
        }
        if let Some(width) = width {
            self.pending.push((idx, width, count));
        }
    }

    pub(super) fn finish(
        self,
        primitives: &mut [Primitive],
    ) -> Vec<crate::finish_visibility::VisibleStroke> {
        let ids = self.footprints.ids();
        let mut cursor = 0;
        for (idx, width, count) in self.pending {
            while cursor < ids.len() && ids[cursor].0 < idx {
                cursor += 1
            }
            let first = cursor;
            while cursor < ids.len() && ids[cursor].0 == idx {
                cursor += 1
            }
            if cursor - first == count {
                primitives[idx].stroke_width = Some(width);
            }
        }
        self.local.finish(primitives)
    }
}
