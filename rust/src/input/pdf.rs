use super::{MAX_ITEMS, Mat, Warnings, finite};
mod clip;
mod composite;
mod contact_paint;
mod finish;
pub(crate) mod local_pen;
mod material;
mod operators;
mod paired_stock;
mod panel_text;
pub mod partition_batt_fragments;
pub mod pocket_stock;
mod rectangular_remainders;
mod sampled_spot;
mod strokes;
pub mod terminal_stock;
mod visibility;
pub mod white_nested;
use crate::model::{Document, Page, Point, Primitive, Shape};
use crate::placement::insulation::MaterialTile;
pub(crate) use contact_paint::validate as validate_contact_paint;
use lopdf::{
    Dictionary, Document as Pdf, Encoding, LoadOptions, Object, ObjectId, content::Content,
};
pub(crate) use rectangular_remainders::validate as validate_paint_remainders;
pub(crate) use sampled_spot::valid_sampled_triangle;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    f64::consts::{PI, TAU},
    rc::Rc,
};
pub use terminal_stock::capped_stock;
pub use terminal_stock::local_stock;
pub use terminal_stock::masked_facade_end;
pub use terminal_stock::masked_facade_end::masked_facade_corner;
pub use terminal_stock::masked_junction_stock;
pub use terminal_stock::recessed_stock;
pub use terminal_stock::stepped_stock;
pub use white_nested::exterior_white_stock;

const STREAM_LIMIT: usize = 48 << 20;
const DOC_BUDGET: usize = 384 << 20;
const POINT_WORK_LIMIT: usize = 8_000_000;
fn num(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(n) => Some(*n as f64),
        _ => None,
    }
    .filter(|n| n.is_finite() && n.abs() < 1e15)
}
fn numbers<const N: usize>(v: &[Object]) -> Option<[f64; N]> {
    if v.len() != N {
        return None;
    }
    let mut out = [0.; N];
    for (i, o) in v.iter().enumerate() {
        out[i] = num(o)?
    }
    Some(out)
}
fn obj<'a>(d: &'a Pdf, o: &'a Object) -> Option<&'a Object> {
    d.dereference(o).ok().map(|(_, v)| v)
}
fn dict<'a>(d: &'a Pdf, o: &'a Object) -> Option<&'a Dictionary> {
    obj(d, o)?.as_dict().ok()
}
fn inherited<'a>(d: &'a Pdf, mut id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut seen = HashSet::new();
    for _ in 0..64 {
        if !seen.insert(id) {
            return None;
        }
        let page = d.get_dictionary(id).ok()?;
        if let Ok(o) = page.get(key) {
            return obj(d, o);
        }
        id = page.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}
fn resource<'a>(
    d: &'a Pdf,
    r: Option<&'a Dictionary>,
    kind: &[u8],
    name: &[u8],
) -> Option<&'a Object> {
    dict(d, r?.get(kind).ok()?)?.get(name).ok()
}
#[derive(Clone, Copy, Debug)]
struct Rect {
    l: f64,
    t: f64,
    r: f64,
    b: f64,
}
impl Rect {
    fn corners(self) -> [Point; 4] {
        [
            Point::new(self.l, self.t),
            Point::new(self.r, self.t),
            Point::new(self.r, self.b),
            Point::new(self.l, self.b),
        ]
    }
    fn union(self, other: Self) -> Self {
        Self {
            l: self.l.min(other.l),
            t: self.t.min(other.t),
            r: self.r.max(other.r),
            b: self.b.max(other.b),
        }
    }
    fn points(points: &[Point]) -> Option<Self> {
        if points.is_empty() || !points.iter().copied().all(finite) {
            return None;
        }
        let p = points[0];
        let mut v = Self {
            l: p.x,
            t: p.y,
            r: p.x,
            b: p.y,
        };
        for p in &points[1..] {
            v.l = v.l.min(p.x);
            v.r = v.r.max(p.x);
            v.t = v.t.min(p.y);
            v.b = v.b.max(p.y)
        }
        Some(v)
    }
    fn intersect(self, v: Self) -> Option<Self> {
        let r = Self {
            l: self.l.max(v.l),
            r: self.r.min(v.r),
            t: self.t.max(v.t),
            b: self.b.min(v.b),
        };
        (r.l < r.r && r.t < r.b).then_some(r)
    }
    fn inside(self, p: Point) -> bool {
        p.x >= self.l - 1e-6 && p.x <= self.r + 1e-6 && p.y >= self.t - 1e-6 && p.y <= self.b + 1e-6
    }
    fn clip(self, a: Point, b: Point) -> Option<(Point, Point)> {
        let d = b - a;
        let (mut lo, mut hi) = (0_f64, 1_f64);
        for (p, q) in [
            (-d.x, a.x - self.l),
            (d.x, self.r - a.x),
            (-d.y, a.y - self.t),
            (d.y, self.b - a.y),
        ] {
            if p.abs() < 1e-14 {
                if q < 0. {
                    return None;
                }
            } else if p < 0. {
                lo = lo.max(q / p)
            } else {
                hi = hi.min(q / p)
            }
        }
        (lo < hi).then(|| (a + d * lo, a + d * hi))
    }
}
fn rect_path(t: Mat, [x, y, w, h]: [f64; 4]) -> Vec<Point> {
    [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
        .into_iter()
        .map(|(x, y)| t.point(Point::new(x, y)))
        .collect()
}
fn rectangular(ps: &[Point]) -> Option<Rect> {
    let ps = if ps.len() == 5 && ps[0].distance(ps[4]) < 1e-5 {
        &ps[..4]
    } else {
        ps
    };
    if ps.len() != 4 {
        return None;
    }
    let r = Rect::points(ps)?;
    let eps = 1e-5;
    if r.r - r.l <= eps || r.b - r.t <= eps {
        return None;
    }
    let mut mask = 0u8;
    for i in 0..4 {
        let p = ps[i];
        let q = ps[(i + 1) % 4];
        if (p.x - q.x).abs() > eps && (p.y - q.y).abs() > eps {
            return None;
        }
        let x = if (p.x - r.l).abs() <= eps {
            0
        } else if (p.x - r.r).abs() <= eps {
            1
        } else {
            return None;
        };
        let y = if (p.y - r.t).abs() <= eps {
            0
        } else if (p.y - r.b).abs() <= eps {
            2
        } else {
            return None;
        };
        mask |= 1 << (x + y);
    }
    (mask == 15).then_some(r)
}
#[derive(Clone, Default)]
struct Subpath {
    ps: Vec<Point>,
    closed: bool,
    lines: usize,
    curves: usize,
    curve_bounds: Option<Rect>,
}
impl Subpath {
    fn start(first: Point, spare: &mut Vec<Point>) -> Self {
        let mut ps = std::mem::take(spare);
        ps.push(first);
        Self {
            ps,
            ..Self::default()
        }
    }
    fn bounds(&self) -> Option<Rect> {
        let r = Rect::points(&self.ps)?;
        Some(self.curve_bounds.map_or(r, |b| b.union(r)))
    }
}
fn circular(ps: &[Point]) -> Option<Shape> {
    if ps.len() < 7 {
        return None;
    }
    let a = ps[0];
    let b = ps[ps.len() / 3];
    let c = ps[2 * ps.len() / 3];
    let u = b - a;
    let v = c - a;
    let det = 2. * u.cross(v);
    if det.abs() < 1e-8 * u.norm() * v.norm() {
        return None;
    }
    let center = a + Point::new(
        (u.dot(u) * v.y - v.dot(v) * u.y) / det,
        (v.dot(v) * u.x - u.dot(u) * v.x) / det,
    );
    let radius = a.distance(center);
    if !(1e-5..1e10).contains(&radius) {
        return None;
    }
    // Cubic quarter-circle approximation has a small radial error; validate every sampled point.
    if ps
        .iter()
        .any(|p| (p.distance(center) - radius).abs() > 0.0015 * radius + 1e-6)
    {
        return None;
    }
    let start = (a.y - center.y).atan2(a.x - center.x);
    let (mut prev, mut sweep, mut sign) = (start, 0., 0_f64);
    for p in &ps[1..] {
        let angle = (p.y - center.y).atan2(p.x - center.x);
        let step = (angle - prev + PI).rem_euclid(TAU) - PI;
        if step.abs() > 1e-9 {
            if sign != 0. && step.signum() != sign {
                return None;
            }
            sign = step.signum();
            sweep += step
        }
        prev = angle;
    }
    if sweep.abs() < PI / 9. || sweep.abs() > TAU + 1e-3 {
        return None;
    }
    Some(Shape::Arc {
        center,
        radius,
        start_angle: start,
        sweep,
    })
}
#[derive(Clone)]
struct Graphics {
    ctm: Mat,
    clip: Option<Rect>,
    // Inward half-planes for oblique convex clip polygons; axis-aligned clips use only the AABB.
    clip_planes: Vec<(Point, Point)>,
    // These finite, simple rings are additional intersections, never alternate clips.
    concave_clips: Vec<Rc<clip::Ring>>,
    masked: bool,
    // Glyph clipping is not resolved by the vector importer. Keep this uncertainty
    // separate from frozen observations and suppress new finish source authority.
    finish_clip_unsafe: bool,
    fill: bool,
    stroke: bool,
    fill_alpha: f64,
    stroke_alpha: f64,
    white_pen: bool,
    stroke_device: Option<strokes::Device>,
    stroke_ink: Option<visibility::NativeInk>,
    fill_device: Option<strokes::Device>,
    fill_ink: Option<visibility::NativeInk>,
    spot_fill: sampled_spot::Color,
    spot_pen: sampled_spot::Color,
    // Unlayered bodies can use dark tint evidence. Never give an ICC alternate
    // authority to attest exact black pens, patterns, or material identity.
    // Named aliases are narrower than ICC alternate spaces. Only the new
    // exposure ledger may use an alias that resolves to a native device.
    core_pen: Option<strokes::Device>,
    core_outline: bool,
    core_device: Option<strokes::Device>,
    core_ink: Option<visibility::NativeInk>,
    stock_rgb: bool,
    stock_dark: bool,
    panel_rgb_pen: bool,
    panel_outline: bool,
    panel_gray_pen: bool,
    panel_overprint: bool,
    stock_state_safe: bool,
    panel_state_safe: bool,
    default_rendering_intent: bool,
    panel_intent: bool,
    black_pen: bool,
    black_fill: bool,
    // A dark component value in the decoder's process or alternate space.
    // Never promote this weaker observation to a native black ink receipt.
    profile_dark: bool,
    profile_pen_dark: bool,
    profile_state_safe: bool,
    profile_group_alpha: f64,
    pen_width: f64,
    pen_state_safe: bool,
    // A smoothness hint only affects shading. Accept it for checking the
    // survival of source rails without granting global lineweight evidence.
    finish_pen_safe: bool,
    undashed_pen: bool,
    projecting_cap: bool,
    miter_limit: f64,
    dashed: bool,
    font: Rc<[u8]>,
    size: f64,
    lead: f64,
    tr: i64,
    spacing: f64,
    word_spacing: f64,
    hscale: f64,
    rise: f64,
    fill_space: Cow<'static, [u8]>,
    stroke_space: Cow<'static, [u8]>,
    material_cell: Option<Rc<material::Cell>>,
    material_state_safe: bool,
    solid_fill_safe: bool,
    uncertain_clip: Option<Rect>,
}
impl Graphics {
    fn new(ctm: Mat, clip: Rect) -> Self {
        Self {
            ctm,
            clip: Some(clip),
            clip_planes: Vec::new(),
            concave_clips: Vec::new(),
            masked: false,
            finish_clip_unsafe: false,
            fill: true,
            stroke: true,
            fill_alpha: 1.,
            stroke_alpha: 1.,
            white_pen: false,
            stroke_device: Some(strokes::Device::Gray),
            stroke_ink: Some(visibility::NativeInk::Gray([0])),
            fill_device: Some(strokes::Device::Gray),
            fill_ink: Some(visibility::NativeInk::Gray([0])),
            spot_fill: Default::default(),
            spot_pen: Default::default(),
            core_pen: None,
            core_outline: false,
            core_device: None,
            core_ink: None,
            stock_rgb: false,
            stock_dark: true,
            panel_rgb_pen: false,
            panel_outline: true,
            panel_gray_pen: false,
            panel_overprint: false,
            stock_state_safe: true,
            panel_state_safe: true,
            default_rendering_intent: true,
            panel_intent: true,
            black_pen: true,
            black_fill: true,
            profile_dark: true,
            profile_pen_dark: true,
            profile_state_safe: true,
            profile_group_alpha: 1.,
            pen_width: 1.,
            pen_state_safe: true,
            finish_pen_safe: true,
            undashed_pen: true,
            projecting_cap: false,
            miter_limit: 10.,
            dashed: false,
            font: Rc::from(&b""[..]),
            size: 0.,
            lead: 0.,
            tr: 0,
            spacing: 0.,
            word_spacing: 0.,
            hscale: 1.,
            rise: 0.,
            fill_space: Cow::Borrowed(b"DeviceGray"),
            stroke_space: Cow::Borrowed(b"DeviceGray"),
            material_cell: None,
            material_state_safe: true,
            solid_fill_safe: true,
            uncertain_clip: None,
        }
    }
    /// A one-bit stencil marks with the *current* nonstroking colour.
    /// Its other samples are transparent, even with inverted decode. This
    /// only proves absence of erasure on an independently observed rail.
    fn dark_stencil(&self, image: &Dictionary) -> bool {
        use visibility::NativeInk;
        self.panel_state_safe
            && self.default_rendering_intent
            && !self.panel_overprint
            && !self.masked
            && !self.finish_clip_unsafe
            && self.uncertain_clip.is_none()
            && self.fill_alpha == 1.
            && self.fill
            && self.solid_fill_safe
            && self.fill_device.is_some()
            && matches!(
                self.fill_ink,
                Some(NativeInk::Gray([0]) | NativeInk::Rgb([0, 0, 0]))
            )
            && image.get(b"ImageMask").ok().and_then(|v| v.as_bool().ok()) == Some(true)
            && image
                .get(b"BitsPerComponent")
                .ok()
                .and_then(|v| v.as_i64().ok())
                == Some(1)
            && !image.has(b"ColorSpace")
            && !image.has(b"Mask")
            && !image.has(b"SMask")
            && !image.has(b"SMaskInData")
    }
    fn opaque_native_ink(&self) -> Option<visibility::NativeInk> {
        if self.fill_device.is_some()
            && self.default_rendering_intent
            && self.fill
            && self.fill_alpha == 1.0
            && self.solid_fill_safe
            && self.material_state_safe
            && self.pen_state_safe
            && !self.masked
        {
            self.fill_ink
        } else {
            None
        }
    }

    fn inside(&self, p: Point) -> bool {
        self.clip.is_some_and(|r| r.inside(p))
            && self
                .clip_planes
                .iter()
                .all(|(a, n)| (p - *a).dot(*n) >= -1e-7)
            && self.concave_clips.iter().all(|clip| clip.contains(p))
    }
    fn concave_edge_count(&self) -> usize {
        self.concave_clips.iter().map(|ring| ring.len()).sum()
    }
    fn contains_footprint(&self, points: &[Point]) -> bool {
        self.contains_path(points, true)
    }
    // A rotated scanner form can trim a few pixels off every side of
    // the source image. Intersect the transformed image quadrilateral
    // with all convex clip planes before publishing its routing bounds.
    // The compositor remains responsible for exact per-pixel coverage.
    fn clipped_image(&self, points: &[Point]) -> Option<Rect> {
        if !self.concave_clips.is_empty() {
            return None;
        }
        let rect = self.clip?;
        let mut path = points.to_vec();
        let mut next = Vec::new();
        let corners = rect.corners();
        let crop = [
            (corners[0], Point::new(1., 0.)),
            (corners[0], Point::new(0., 1.)),
            (corners[2], Point::new(-1., 0.)),
            (corners[2], Point::new(0., -1.)),
        ];
        for &(p, n) in crop.iter().chain(&self.clip_planes) {
            let mut a = *path.last()?;
            for &b in &path {
                let s = (a - p).dot(n);
                let t = (b - p).dot(n);
                if (s < 0.) != (t < 0.) {
                    next.push(a + (b - a) * (s / (s - t)));
                }
                if t >= 0. {
                    next.push(b);
                }
                a = b;
            }
            std::mem::swap(&mut path, &mut next);
            next.clear();
        }
        let origin = *path.first()?;
        let twice_area = path
            .windows(2)
            .map(|w| (w[0] - origin).cross(w[1] - origin))
            .sum::<f64>();
        if twice_area.abs() < 1e-7 {
            return None;
        }
        Rect::points(&path)?.intersect(rect)
    }
    fn contains_path(&self, points: &[Point], closed: bool) -> bool {
        points.iter().all(|p| self.inside(*p))
            && self.concave_clips.iter().all(|clip| {
                points
                    .windows(2)
                    .all(|pair| clip.covers_segment(pair[0], pair[1]))
                    && (!closed
                        || points.len() < 2
                        || clip.covers_segment(points[0], points[points.len() - 1]))
            })
    }
    fn contains_subpath(&self, sub: &Subpath, closed: bool) -> bool {
        if !self.concave_clips.is_empty() && sub.curves != 0 {
            // The complete control hull is bounded even between sampled points.
            return sub
                .bounds()
                .is_some_and(|r| self.contains_footprint(&r.corners()));
        }
        self.contains_path(&sub.ps, closed)
    }
    fn segment_convex(&self, a: Point, b: Point) -> Option<(Point, Point)> {
        let (a, b) = self.clip?.clip(a, b)?;
        let (mut lo, mut hi) = (0_f64, 1_f64);
        let d = b - a;
        for &(p, n) in &self.clip_planes {
            let u = (a - p).dot(n);
            let v = d.dot(n);
            if v.abs() <= 1e-12 {
                if u < -1e-7 {
                    return None;
                }
            } else if v > 0. {
                lo = lo.max(-u / v)
            } else {
                hi = hi.min(-u / v)
            }
        }
        (lo < hi).then(|| (a + d * lo, a + d * hi))
    }
    fn segments(&self, a: Point, b: Point) -> Vec<(Point, Point)> {
        let Some(first) = self.segment_convex(a, b) else {
            return vec![];
        };
        let mut spans = vec![first];
        for clip in &self.concave_clips {
            spans = spans
                .into_iter()
                .flat_map(|(a, b)| {
                    let d = b - a;
                    clip.intervals(a, b)
                        .into_iter()
                        .map(move |(lo, hi)| (a + d * lo, a + d * hi))
                })
                .collect();
        }
        spans
    }
    fn clip_to_polygon(&mut self, points: &[Point]) -> bool {
        if let Some(r) = rectangular(points) {
            self.clip = self.clip.and_then(|c| c.intersect(r));
            return true;
        }
        if points.len() < 3 || points.len() > 128 {
            self.clip = None;
            return false;
        }
        let Some(r) = Rect::points(points) else {
            self.clip = None;
            return false;
        };
        let origin = points[0];
        let area: f64 = (0..points.len())
            .map(|i| (points[i] - origin).cross(points[(i + 1) % points.len()] - origin))
            .sum();
        if area.abs() < 1e-8 {
            self.clip = None;
            return false;
        }
        let used_edges = self.clip_planes.len() + self.concave_edge_count();
        if used_edges + points.len() > 256 {
            return false;
        }
        let mut planes = vec![];
        for i in 0..points.len() {
            let p = points[i];
            let d = points[(i + 1) % points.len()] - p;
            if d.norm() <= 1e-10 {
                continue;
            }
            let n = Point::new(-d.y, d.x).unit() * area.signum();
            if points.iter().any(|q| (*q - p).dot(n) < -1e-7) {
                let Some(ring) = clip::Ring::simple(points, r) else {
                    return false;
                };
                self.concave_clips.push(Rc::new(ring));
                self.clip = self.clip.and_then(|c| c.intersect(r));
                return true;
            }
            planes.push((p, n));
        }
        self.clip_planes.extend(planes);
        self.clip = self.clip.and_then(|c| c.intersect(r));
        true
    }
}
struct Draw<'a> {
    finish_history: crate::finish_visibility::PaintHistory,
    pen_overlay: Option<local_pen::Overlay>,
    doc: &'a Pdf,
    page: u32,
    items: Vec<Primitive>,
    material_tiles: Vec<MaterialTile>,
    normalized_tile_visibility: material::NormalizedTileVisibility,
    partition_batt_visibility: partition_batt_fragments::Tracker,
    partition_ends: partition_batt_fragments::Tracker,
    placement_paint: visibility::RectangularFills,
    partition_paint: visibility::RectangularFills,
    placement_polygon_paint: visibility::VisibleFills,
    spot: sampled_spot::Inventory,
    composite: composite::Tracker,
    neutral_strips: composite::Tracker,
    placement_remainders: rectangular_remainders::Tracker,
    placement_annotation_remainders: Option<rectangular_remainders::Tracker>,
    white_nested: white_nested::Tracker,
    contact_paint: contact_paint::Tracker,
    terminal_stock: terminal_stock::Tracker,
    pocket_stock: pocket_stock::Tracker,
    stroke_widths: strokes::StrokeWidths,
    stock_profiles: HashMap<usize, bool>,
    panel_profiles: HashMap<usize, bool>,
    material_cells: HashMap<Vec<u8>, Option<Rc<material::Cell>>>,
    cell_budget: usize,
    material_strokes: usize,
    warnings: &'a mut Warnings,
    operations: usize,
    // The work limit is document-wide, while primitive provenance is
    // page-local. Include every nested form invocation in the ordinal.
    page_start_operations: usize,
    decoded: usize,
    point_work: usize,
    path_count: u64,
    stack: Vec<ObjectId>,
    off: &'a HashSet<ObjectId>,
    fonts: HashMap<usize, (Encoding<'a>, Option<CidWidths>)>,
    previous_text: Option<GlyphRun>,
    limit: usize,
}

/// A convex source path gets only its conservative rectangular occlusion
/// footprint. The original polygon is retained and measured by placement.
fn convex_paint_bounds(sub: &Subpath) -> Option<[Point; 4]> {
    if sub.curves != 0 {
        return None;
    }
    let mut points = sub.ps.as_slice();
    if points.first() == points.last() {
        points = &points[..points.len().checked_sub(1)?];
    }
    if !(3..=64).contains(&points.len()) || points.iter().any(|p| !p.finite()) {
        return None;
    }
    let base = points[0];
    let area: f64 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| (*a - base).cross(*b - base))
        .sum();
    let bounds = Rect::points(points)?;
    let scale = (bounds.r - bounds.l).max(bounds.b - bounds.t).max(1.);
    let eps = scale * scale * 64. * f64::EPSILON;
    if area.abs() <= eps {
        return None;
    }
    let sign = area.signum();
    for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
        if a.distance(b) <= scale * 64. * f64::EPSILON {
            return None;
        }
        if points.iter().any(|&p| sign * (b - a).cross(p - a) < -eps) {
            return None;
        }
    }
    Some([
        Point::new(bounds.l, bounds.t),
        Point::new(bounds.r, bounds.t),
        Point::new(bounds.r, bounds.b),
        Point::new(bounds.l, bounds.b),
    ])
}
struct GlyphRun {
    index: usize,
    font: usize,
    axis: Point,
    next: Point,
    last: Point,
    count: usize,
}
struct CidWidths {
    default: f64,
    ranges: Vec<(u32, u32, f64)>,
}
impl CidWidths {
    fn new(d: &Pdf, font: &Dictionary) -> Option<Self> {
        if font.get(b"Encoding").ok()?.as_name().ok()? != b"Identity-H" {
            return None;
        }
        let descendant = dict(
            d,
            obj(d, font.get(b"DescendantFonts").ok()?)?
                .as_array()
                .ok()?
                .first()?,
        )?;
        let default = descendant.get(b"DW").ok().and_then(num).unwrap_or(1000.);
        let mut ranges = vec![];
        if let Some(w) = descendant
            .get(b"W")
            .ok()
            .and_then(|o| obj(d, o))
            .and_then(|o| o.as_array().ok())
        {
            let mut i = 0;
            while i < w.len() {
                let first = u32::try_from(w.get(i)?.as_i64().ok()?).ok()?;
                i += 1;
                let o = w.get(i)?;
                i += 1;
                if let Ok(widths) = o.as_array() {
                    for (j, v) in widths.iter().enumerate() {
                        let cid = first.checked_add(j as u32)?;
                        if ranges.len() >= 65536 {
                            return None;
                        }
                        ranges.push((cid, cid, num(v)?))
                    }
                } else {
                    let last = u32::try_from(o.as_i64().ok()?).ok()?;
                    if last < first || ranges.len() >= 65536 {
                        return None;
                    }
                    ranges.push((first, last, num(w.get(i)?)?));
                    i += 1
                }
            }
        }
        ranges.sort_by_key(|r| r.0);
        Some(Self { default, ranges })
    }
    fn width(&self, cid: u32) -> f64 {
        let i = self.ranges.partition_point(|r| r.0 <= cid);
        if i > 0 && self.ranges[i - 1].1 >= cid {
            self.ranges[i - 1].2
        } else {
            self.default
        }
    }
}
impl<'a> Draw<'a> {
    fn emit_stroke(
        &mut self,
        id: String,
        layer: Option<&str>,
        shape: Shape,
        sub: &Subpath,
        g: &Graphics,
    ) -> Result<(), String> {
        finish::observe(
            &mut self.finish_history,
            &id,
            &shape,
            sub,
            g,
            self.path_count * 2,
        );
        if layer.is_none()
            && sub.curves == 0
            && !id.contains(":clip:")
            && g.pen_state_safe
            && g.material_state_safe
            && !g.finish_clip_unsafe
            && !g.masked
            && g.undashed_pen
            && g.stroke
            && g.stroke_alpha == 1.
            && g.black_pen
            && g.stroke_device.is_some()
            && !g.projecting_cap
            && let Shape::Line { start, end } = shape
            && let Some(scale) = g.ctm.similarity()
        {
            let width = scale * g.pen_width;
            if width >= 2.
                && start.distance(end) >= 6. * width
                && (start.x == end.x || start.y == end.y)
            {
                let fragment = crate::finish_visibility::VisibleStroke {
                    source_id: id.clone(),
                    start,
                    end,
                    width,
                };
                if g.contains_footprint(&fragment.footprint()) {
                    self.finish_history
                        .record_broad(fragment, self.path_count * 2);
                }
            }
        }
        self.stroke_widths.observe(self.items.len(), &shape, sub, g);
        if local_pen::eligible(layer, &id, sub, g) {
            self.stroke_widths
                .local
                .observe(self.items.len(), &shape, g);
        }
        self.emit(id, layer, shape)
    }
    fn cover(&mut self, bounds: Option<Rect>) {
        if let Some(r) = bounds {
            // Unknown paint can cover a rail or swing without obscuring the
            // adjoining wall. Include its clipped extent in symbol checks.
            let first = self.finish_history.event_count();
            self.finish_history.record_bounds(
                self.path_count * 2 + 1,
                Point::new(r.l, r.t),
                Point::new(r.r, r.b),
            );
            self.finish_history.note_profile_cover(first);
        }
        self.placement_paint.unknown(bounds);
        self.partition_paint.unknown(bounds);
        self.placement_polygon_paint.unknown(bounds);
        self.spot.cover(bounds);
        self.composite.unknown(bounds);
        self.neutral_strips.unknown(bounds);
        if let Some(visible) = self.normalized_tile_visibility.active() {
            visible.unknown(bounds);
        }
        self.partition_batt_visibility.unknown(bounds);
        self.partition_ends.unknown(bounds);
        self.placement_remainders.unknown(bounds);
        if let Some(tracker) = self.placement_annotation_remainders.as_mut() {
            tracker.unknown(bounds);
        }
        self.white_nested.unknown(self.path_count as u64, bounds);
        self.contact_paint.unknown(bounds);
        self.stroke_widths.footprints.unknown(bounds);
        self.terminal_stock.unknown(self.path_count, bounds);
        self.pocket_stock.unknown(bounds);
    }
    fn emit(&mut self, id: String, layer: Option<&str>, shape: Shape) -> Result<(), String> {
        if self.items.len() >= self.limit {
            return Err("PDF primitive limit exceeded".into());
        }
        self.items.push(Primitive {
            layer_category_override: None,
            stroke_width: None,
            id,
            layer: layer.map(str::to_owned),
            shape,
        });
        Ok(())
    }
    fn paint(
        &mut self,
        subs: &[Subpath],
        g: &Graphics,
        fill: bool,
        stroke: bool,
        layer: Option<&str>,
        even_odd: bool,
    ) -> Result<(), String> {
        let clip_edges = g.concave_edge_count();
        if clip_edges > 0 {
            // Boundary intersections create at most one interval per edge.
            // Account for nested masks and the interior tests of those intervals.
            let points = subs.iter().map(|sub| sub.ps.len()).sum::<usize>();
            self.point_work = self
                .point_work
                .saturating_add(points.saturating_mul(clip_edges.saturating_pow(2)));
            if self.point_work > POINT_WORK_LIMIT {
                return Err("PDF expanded geometry budget exceeded".into());
            }
        }
        self.path_count += 1;
        self.composite.paint(subs, g, fill, stroke, even_odd, layer);
        self.neutral_strips
            .paint(subs, g, fill, stroke, even_odd, layer);
        self.terminal_stock.paint(
            self.path_count,
            subs,
            g,
            fill,
            stroke,
            self.stack.is_empty() && layer.is_none(),
        );
        self.pocket_stock.paint(
            self.path_count as u64,
            subs,
            g,
            fill,
            stroke,
            layer,
            even_odd,
        );
        self.contact_paint
            .paint(self.path_count, subs, g, fill, stroke, layer);
        self.white_nested.observe(
            self.path_count as u64,
            subs,
            g,
            fill,
            stroke,
            layer,
            even_odd,
        );
        let paint_id = format!("pdf:p{}:path:{}:subpath:1", self.page, self.path_count);
        self.partition_batt_visibility
            .paint(&paint_id, layer, subs, g, fill, stroke, even_odd);
        self.partition_ends
            .paint(&paint_id, layer, subs, g, fill, stroke, even_odd);
        self.placement_remainders
            .paint(&paint_id, layer, subs, g, fill, stroke);
        if let Some(tracker) = self.placement_annotation_remainders.as_mut() {
            tracker.paint(&paint_id, layer, subs, g, fill, stroke);
        }
        let events_before = self.finish_history.event_count();
        let accepted_profile_pen = stroke
            && !fill
            && g.stroke
            && g.profile_pen_dark
            && !g.white_pen
            && !g.masked
            && !g.panel_overprint
            && g.profile_state_safe
            && g.stroke_alpha == 1.
            && g.profile_group_alpha >= 0.5
            && !g.finish_clip_unsafe
            && g.uncertain_clip.is_none();
        if accepted_profile_pen {
            self.finish_history.note_profile_pen(self.path_count * 2);
        }
        finish::paint(
            &mut self.finish_history,
            subs,
            g,
            fill,
            stroke,
            even_odd,
            self.path_count * 2,
        );
        // Distinguish an actual frame cover from a conservative full-Form
        // bound for a hairline. Use the hairline's finite path bounds here.
        if fill || (stroke && !accepted_profile_pen && g.pen_width > 0.) {
            self.finish_history.note_profile_cover(events_before);
        }
        if stroke
            && !accepted_profile_pen
            && (g.pen_width == 0. || self.finish_history.event_count() == events_before)
            && (g.stroke_alpha > 0. || !g.pen_state_safe || g.masked)
        {
            // Some dark, translucent strokes produce no general eraser
            // event. Bound those marks here too. Keep the Form clip so a
            // repeated sheet outside the viewport cannot hide a real jamb.
            let [a, b, c, d, _, _] = g.ctm.0;
            let margin = g.pen_width.max(0.) * 0.5 * g.miter_limit.max(2_f64.sqrt());
            for path in subs {
                if let Some(r) = path.bounds() {
                    let mut bds = [
                        r.l - margin * a.hypot(c),
                        r.t - margin * b.hypot(d),
                        r.r + margin * a.hypot(c),
                        r.b + margin * b.hypot(d),
                    ];
                    if let Some(c) = g.clip.or(g.uncertain_clip) {
                        bds = [
                            bds[0].max(c.l),
                            bds[1].max(c.t),
                            bds[2].min(c.r),
                            bds[3].min(c.b),
                        ];
                        if bds[0] > bds[2] || bds[1] > bds[3] {
                            continue;
                        }
                    }
                    self.finish_history
                        .note_profile_hairline(self.path_count * 2, bds);
                }
            }
        }
        // Tag only exact, opaque, uncluttered footprints in the
        // existing visibility history. Its bounds-only events never qualify.
        if self.finish_history.event_count() == events_before + 1
            && !g.masked
            && !g.finish_clip_unsafe
            && g.uncertain_clip.is_none()
            && g.default_rendering_intent
            && g.finish_pen_safe
            && g.panel_state_safe
            && !g.panel_overprint
            && g.concave_clips.is_empty()
        {
            use visibility::NativeInk;
            // A neutral overprint inside a joint preserves solid ink. Tag the
            // event only. It can never supply the underlying wall evidence.
            if fill
                && !stroke
                && layer.is_none()
                && g.profile_dark
                && g.profile_state_safe
                && g.profile_group_alpha == 1.
                && material::paint_rectangle(subs).is_some()
                && g.opaque_native_ink().is_some_and(|ink| match ink {
                    NativeInk::Gray([v]) => f64::from_bits(v) <= 0.35,
                    NativeInk::Rgb([r, g, b]) => r == g && g == b && f64::from_bits(r) <= 0.35,
                    _ => false,
                })
            {
                self.finish_history.note_profile_inset(self.path_count * 2);
            }
            let white = |ink| match ink {
                Some(NativeInk::Gray([v])) => f64::from_bits(v) == 1.,
                Some(NativeInk::Rgb(v)) => v.map(f64::from_bits) == [1.; 3],
                Some(NativeInk::Cmyk(v)) => v.map(f64::from_bits) == [0.; 4],
                _ => false,
            };
            if (fill
                && !stroke
                && g.fill_alpha == 1.
                && g.solid_fill_safe
                && white(g.fill_ink)
                && material::paint_rectangle(subs).is_some())
                || (stroke
                    && !fill
                    && g.stroke_alpha == 1.
                    && g.pen_width > 0.
                    && !g.projecting_cap
                    && g.undashed_pen
                    && g.white_pen
                    && white(g.stroke_ink)
                    && matches!(subs,[s] if s.ps.len()==2 && !s.closed && s.curves == 0))
            {
                self.finish_history.partition_mask(events_before);
            }
        }
        // Keep the original footprint for panel and hatch tests. A visible
        // dark overlay can rule out a specific fill while leaving a repeated
        // set of structural rails intact. Never exempt fills or white paint.
        if !fill
            && stroke
            && !g.pen_state_safe
            && g.finish_pen_safe
            && !g.masked
            && !g.finish_clip_unsafe
            && g.stroke
            && !g.white_pen
            && g.stroke_alpha == 1.
            && g.uncertain_clip.is_none()
        {
            self.finish_history.layer_ink(events_before);
        }
        // Device aliases use the same dark-ink test for filled paths and
        // pens. Retain all uncertain paint as a potential eraser.
        if fill
            && !stroke
            && g.fill
            && g.fill_alpha == 1.
            && !g.masked
            && g.panel_state_safe
            && !g.panel_overprint
            && g.panel_intent
            && !g.finish_clip_unsafe
            && g.core_ink.is_some_and(visibility::NativeInk::dark_tint)
        {
            self.finish_history.protect_core_pen(events_before);
        }
        // Smoothness changes how a curve is approximated, not its ink.
        // An opaque dark pen therefore cannot erase earlier dark material.
        if !fill
            && stroke
            && g.stroke
            && !g.white_pen
            && !g.masked
            && g.panel_state_safe
            && !g.panel_overprint
            && !g.pen_state_safe
            && g.stroke_alpha == 1.
            && !g.finish_clip_unsafe
            && g.panel_intent
        {
            if g.panel_outline {
                self.finish_history.panel_pen(events_before);
            } else if g.core_outline {
                self.finish_history.protect_core_pen(events_before);
            } else if g.panel_gray_pen
                && g.pen_width > 0.
                && g.undashed_pen
                && g.uncertain_clip.is_none()
                && let [s] = subs
                && s.curves == 0
                && !s.closed
                && let [a, b] = s.ps.as_slice()
            {
                self.finish_history.panel_tick(events_before, *a, *b);
            }
        }
        // Closed voids may be omitted by the solid shape importer. Authenticate
        // only a second, identical dark outline before considering these cells.
        if layer.is_none()
            && g.panel_state_safe
            && !g.panel_overprint
            && !g.masked
            && !g.finish_clip_unsafe
            && g.panel_intent
            && g.uncertain_clip.is_none()
            && (4..=64).contains(&subs.len())
            && subs.iter().map(|s| s.ps.len()).sum::<usize>() <= 512
            && subs
                .iter()
                .all(|s| s.curves == 0 && s.ps.len() >= 3 && g.contains_subpath(s, true))
        {
            if fill
                && !stroke
                && g.solid_fill_safe
                && g.fill_alpha == 1.
                && g.fill_ink
                    .is_some_and(visibility::NativeInk::compound_contrast)
            {
                self.finish_history.compound_fill(self.path_count * 2);
            } else if stroke && !fill && g.stroke_alpha == 1. && g.panel_outline && g.undashed_pen {
                self.finish_history
                    .compound_outline(self.path_count * 2, subs.iter().map(|s| s.ps.as_slice()));
            }
        }
        // Separate v14 evidence: preserve the frozen rectangular tracker while
        // conservatively retiring nonrectangular receipts under later paint.
        self.spot.paint(subs, g, fill, stroke, even_odd);
        if fill && g.fill_alpha != 0. {
            self.placement_polygon_paint
                .paint_clipped(subs, g, even_odd, |_| true);
        }
        if stroke
            && g.stroke_alpha != 0.
            && (g.white_pen || g.masked || !g.material_state_safe || !g.pen_state_safe)
        {
            self.placement_polygon_paint.white_stroke(subs, g);
            if let Some(visible) = self.normalized_tile_visibility.active() {
                visible.white_stroke(subs, g);
            }
        }
        if fill
            && g.fill_alpha != 0.
            && let Some(visible) = self.normalized_tile_visibility.active()
        {
            visible.paint_clipped(subs, g, even_odd, |_| true);
        }
        if fill && (g.fill_alpha == 1. || !g.material_state_safe && g.fill_alpha != 0.) {
            // A combined operation may cover the crossing with different stroke ink.
            let ink = if stroke { None } else { g.opaque_native_ink() };
            self.placement_paint.paint(subs, g, even_odd, ink);
            // A combined fill/stroke at a wall junction can still preserve the
            // underlying solid. Only a dark outline on a layered equal-ink
            // transverse rectangle qualifies. Keep ordinary paint strict.
            let joined = stroke
                && layer.is_some_and(crate::layers::is_named_wall)
                && g.stroke_alpha == 1.
                && g.stroke_ink
                    .is_some_and(visibility::NativeInk::panel_outline);
            self.partition_paint.paint(
                subs,
                g,
                even_odd,
                if joined { g.opaque_native_ink() } else { ink },
            );
            self.stroke_widths.paint(subs, g, even_odd, stroke);
        }
        let erasing_stroke = stroke && g.white_pen && g.stroke_alpha == 1. && g.material_state_safe;
        if erasing_stroke {
            self.placement_paint.white_stroke(subs, g);
            self.partition_paint.white_stroke(subs, g);
        }
        if stroke && g.white_pen && g.stroke_alpha != 0. {
            self.stroke_widths.footprints.white_stroke(subs, g);
        }
        if g.clip.is_none() || g.masked {
            return Ok(());
        }
        let rectangular_fill = if fill
            && g.fill
            && g.fill_alpha == 1.
            && g.material_state_safe
            && g.solid_fill_safe
            && !erasing_stroke
        {
            material::paint_rectangle(subs)
        } else {
            None
        };
        if fill
            && g.fill_alpha > 0.
            && (!self.material_tiles.is_empty() || g.material_cell.is_some())
        {
            let legacy_outline = material::paint_rectangle(subs);
            // Preserve the visibility rules for existing four-corner tiles.
            // Subdivided additions also need the wider paint ledger to survive.
            if g.fill_alpha == 1.
                && let Some(outline) = legacy_outline
                && let Some(clip) = g.clip.and_then(|r| r.intersect(Rect::points(&outline)?))
            {
                self.point_work += self.material_tiles.len();
                self.material_tiles.retain(|t| {
                    !Rect::points(&t.outline).is_some_and(|bounds| bounds.intersect(clip).is_some())
                        || !material::overlaps(&outline, &t.outline)
                        || !g
                            .concave_clips
                            .iter()
                            .all(|c| c.overlaps_footprint(&t.outline))
                });
            }
            if g.fill_alpha == 1.
                && g.stroke_alpha == 1.
                && g.material_state_safe
                && self.stack.is_empty()
                && let Some(cell) = &g.material_cell
                && let Some(outline) =
                    legacy_outline.or_else(|| material::tile_footprint_rectangle(subs))
                && g.contains_footprint(&outline)
            {
                let subdivided = legacy_outline.is_none();
                if !subdivided
                    || self.normalized_tile_visibility.can_add(
                        &outline,
                        cell.strokes.len(),
                        &self.material_tiles,
                    )
                {
                    let tile = MaterialTile {
                        id: format!(
                            "pdf:p{}:path:{}:subpath:1:material",
                            self.page, self.path_count
                        ),
                        layer: layer.map(str::to_owned),
                        outline,
                        origin: cell.origin,
                        repeat: cell.repeat,
                        across: cell.across,
                        strokes: cell.strokes.clone(),
                    };
                    self.partition_batt_visibility.add(&tile);
                    self.partition_ends.add(&tile);
                    if subdivided {
                        self.normalized_tile_visibility.add(tile);
                    } else {
                        self.material_strokes += cell.strokes.len();
                        if self.material_strokes > MAX_ITEMS {
                            return Err("PDF material stroke limit exceeded".into());
                        }
                        self.material_tiles.push(tile);
                    }
                }
            }
        }
        // The alternate colour of a spot ink is only a contrast hint. It
        // never makes a native device fill, wall stock, or a text primitive.
        if fill
            && !stroke
            && let [sub] = subs
            && let Some(id) = self.spot.observe(&paint_id, g, sub)
        {
            return self.emit(
                id,
                layer,
                Shape::Polyline {
                    points: sub.ps.clone(),
                    closed: true,
                    filled: true,
                },
            );
        }
        let fill = fill && g.fill && g.fill_alpha > 0.;
        let stroke = stroke && g.stroke && g.stroke_alpha > 0. && !g.dashed;
        if !fill && !stroke {
            return Ok(());
        }
        // Only a compound fill needs pairwise subpath bounds. Single lines
        // are by far the most frequent case and need no scratch allocation.
        let boxes: Vec<_> = if fill && (2..=128).contains(&subs.len()) {
            subs.iter().map(|s| Rect::points(&s.ps)).collect()
        } else {
            Vec::new()
        };
        if subs.len() == 2 {
            paired_stock::observe(
                &mut self.finish_history,
                &paint_id,
                self.path_count * 2,
                subs,
                g,
                layer,
                fill,
                stroke,
            );
        }
        let mut first_id = Some(paint_id);
        for (i, sub) in subs.iter().enumerate() {
            let ps = &sub.ps;
            if ps.len() < 2
                || if boxes.is_empty() {
                    !ps.iter().copied().all(finite)
                } else {
                    boxes[i].is_none()
                }
            {
                continue;
            }
            let id = if i == 0 {
                first_id.take().unwrap()
            } else {
                format!(
                    "pdf:p{}:path:{}:subpath:{}",
                    self.page,
                    self.path_count,
                    i + 1
                )
            };
            let inside = g.contains_subpath(sub, fill || sub.closed);
            // A compound fill can describe a hole. Do not report such subpaths as independent solid observations.
            let solid = fill
                && ps.len() >= 3
                && if subs.len() > 128 {
                    false
                } else {
                    !boxes.iter().enumerate().any(|(j, b)| {
                        j != i && b.is_some_and(|b| b.intersect(boxes[i].unwrap()).is_some())
                    })
                };
            if fill && !solid && ps.len() >= 3 {
                self.warnings
                    .add("Ambiguous compound PDF fill not emitted as solid")
            }
            if solid
                && inside
                && !stroke
                && subs.len() == 1
                && layer.is_none()
                && g.profile_dark
                && g.profile_state_safe
                && g.profile_group_alpha >= 0.5
                && g.solid_fill_safe
                && g.fill_alpha == 1.
                && !g.masked
                && !g.finish_clip_unsafe
                && g.uncertain_clip.is_none()
                && !g.panel_overprint
                && sub.curves == 0
                && ps.len() == 4
            {
                self.finish_history.note_profile_arrow(events_before);
            }
            if solid
                && subs.len() == 1
                && !stroke
                && layer.is_none()
                && g.profile_dark
                && g.profile_state_safe
                && g.profile_group_alpha >= 0.5
                && g.solid_fill_safe
                && g.fill_alpha == 1.
                && !g.masked
                && !g.finish_clip_unsafe
                && g.uncertain_clip.is_none()
                && !g.panel_overprint
                && sub.curves == 0
                && (8..=64).contains(&ps.len())
            {
                if inside {
                    self.finish_history.note_profile(self.path_count * 2);
                } else if let Some(points) = clip::trim_profile(ps, g) {
                    self.finish_history.note_profile(self.path_count * 2);
                    self.emit(
                        id,
                        layer,
                        Shape::Polyline {
                            points,
                            closed: true,
                            filled: true,
                        },
                    )?;
                    continue;
                }
            }
            if solid && inside {
                if !stroke
                    && sub.curves == 0
                    && !g.finish_clip_unsafe
                    && g.fill_alpha == 1.
                    && g.panel_state_safe
                    && !g.panel_overprint
                    && (g.solid_fill_safe || g.core_ink.is_some())
                    && g.panel_intent
                    && (g.stock_dark
                        || g.fill_ink
                            .or(g.core_ink)
                            .is_some_and(visibility::NativeInk::panel_outline)
                        || (layer.is_some_and(crate::placement::masonry_layer)
                            && g.fill_ink.is_some_and(visibility::NativeInk::saturated)))
                {
                    self.finish_history
                        .record_core(&id, self.path_count * 2, ps);
                }
                if layer.is_none()
                    && !stroke
                    && sub.curves == 0
                    && !g.finish_clip_unsafe
                    && g.fill_alpha == 1.
                    && g.panel_state_safe
                    && !g.panel_overprint
                    && g.solid_fill_safe
                    && g.panel_intent
                    && (g.stock_dark || g.fill_ink.is_some_and(visibility::NativeInk::process_dark))
                {
                    if subs.len() == 1 {
                        self.finish_history.panel_ink(self.path_count * 2);
                    }
                    self.finish_history
                        .record_panel(&id, self.path_count * 2, ps);
                }
                if !stroke && layer.is_some() && subs.len() == 1 {
                    self.composite.observe(&id, sub, g, layer);
                } else if !stroke && layer.is_none() && subs.len() == 1 {
                    self.neutral_strips.neutral_strip(&id, sub, g);
                }
                if !stroke
                    && sub.curves == 0
                    && !g.finish_clip_unsafe
                    && g.fill
                    && !g.masked
                    && g.fill_alpha == 1.
                    && g.solid_fill_safe
                    && g.default_rendering_intent
                    && (if let Some(name) = layer {
                        g.opaque_native_ink()
                            .is_some_and(visibility::NativeInk::dark)
                            && crate::placement::dark_stock::structural_layer(name)
                    } else {
                        g.stock_state_safe && g.stock_dark
                    })
                    && let Some(body) = crate::placement::dark_stock::visible_shape(ps)
                {
                    if layer.is_some() {
                        self.finish_history
                            .record_dark(&id, self.path_count * 2, body);
                    } else {
                        self.finish_history
                            .record_layerless_dark(&id, self.path_count * 2, body);
                    }
                }
                if (ps.len() == 4 || ps.first() == ps.last())
                    && let Some(corners) = rectangular_fill
                {
                    self.placement_remainders
                        .observe(id.clone(), layer, corners, g, stroke);
                    if !stroke && layer.is_some_and(rectangular_remainders::bearing_interior) {
                        self.placement_annotation_remainders
                            .get_or_insert_with(|| self.placement_remainders.annotations())
                            .observe(id.clone(), layer, corners, g, stroke);
                    }
                    self.placement_paint
                        .add((id.clone(), g.opaque_native_ink()), corners);
                    if layer.is_some() {
                        self.partition_paint
                            .add((id.clone(), g.opaque_native_ink()), corners);
                        if self.finish_history.event_count() == events_before + 1
                            && !g.finish_clip_unsafe
                            && g.uncertain_clip.is_none()
                            && g.panel_state_safe
                            && !g.panel_overprint
                            && g.opaque_native_ink()
                                .is_some_and(visibility::NativeInk::dark_tint)
                            && (!stroke
                                || g.stroke_ink
                                    .is_some_and(visibility::NativeInk::panel_outline))
                            && layer.is_some_and(crate::layers::is_named_wall)
                        {
                            self.finish_history
                                .partition_body(events_before, &id, corners);
                        }
                    }
                }
                if g.fill_alpha == 1.
                    && g.material_state_safe
                    && g.solid_fill_safe
                    && !erasing_stroke
                    && !g.masked
                    && material::paint_rectangle(std::slice::from_ref(sub)).is_none()
                    && let Some(bounds) = convex_paint_bounds(sub)
                {
                    let exact = layer
                        .filter(|name| crate::layers::is_named_exterior_wall(name))
                        .and_then(|_| visibility::exterior_footprint(sub));
                    self.placement_polygon_paint
                        .add_footprint(id.clone(), bounds, exact);
                }
                self.emit(
                    id,
                    layer,
                    Shape::Polyline {
                        points: ps.clone(),
                        closed: true,
                        filled: true,
                    },
                )?;
                continue;
            }
            if fill && !inside {
                self.warnings.add("Partially clipped PDF fill omitted")
            }
            if !stroke {
                continue;
            }
            if inside {
                if sub.curves > 0 && sub.lines == 0 {
                    if let Some(shape) = circular(ps) {
                        self.emit_stroke(id, layer, shape, sub, g)?;
                        continue;
                    }
                }
                if ps.len() == 2 {
                    if ps[0].distance(ps[1]) > 1e-8 {
                        self.emit_stroke(
                            id,
                            layer,
                            Shape::Line {
                                start: ps[0],
                                end: ps[1],
                            },
                            sub,
                            g,
                        )?
                    }
                } else {
                    self.emit_stroke(
                        id,
                        layer,
                        Shape::Polyline {
                            points: ps.clone(),
                            closed: sub.closed,
                            filled: false,
                        },
                        sub,
                        g,
                    )?
                }
            } else {
                for (j, (p, q)) in ps
                    .windows(2)
                    .map(|p| (p[0], p[1]))
                    .chain(sub.closed.then(|| (*ps.last().unwrap(), ps[0])))
                    .enumerate()
                {
                    for (k, (start, end)) in g.segments(p, q).into_iter().enumerate() {
                        if start.distance(end) > 1e-8 {
                            let cut_id = if k == 0 {
                                format!("{id}:clip:{}", j + 1)
                            } else {
                                format!("{id}:clip:{}:part:{}", j + 1, k + 1)
                            };
                            self.emit_stroke(cut_id, layer, Shape::Line { start, end }, sub, g)?
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn remainder_text(&mut self, g: &Graphics, resolved: bool) {
        self.placement_remainders.text(g, resolved);
        self.partition_batt_visibility.text(g, resolved);
        self.partition_ends.text(g, resolved);
        if let Some(tracker) = self.placement_annotation_remainders.as_mut() {
            tracker.text(g, resolved);
        }
    }
    fn text(
        &mut self,
        res: Option<&'a Dictionary>,
        g: &Graphics,
        tm: &mut Mat,
        values: &[Object],
        visible: bool,
        layer: Option<&str>,
        positioned: &mut bool,
    ) -> Result<(), String> {
        let known_origin = std::mem::take(positioned);
        let first_event = self.finish_history.event_count();
        let has_text = visible
            && values
                .iter()
                .any(|v| v.as_str().is_ok_and(|s| !s.is_empty()));
        if has_text {
            finish::text(&mut self.finish_history, g, self.path_count * 2 + 1);
        }
        let Some(font) = resource(self.doc, res, b"Font", &g.font).and_then(|o| dict(self.doc, o))
        else {
            if has_text {
                self.spot.cover(g.clip.or(g.uncertain_clip));
                finish::unknown_text(&mut self.finish_history, g, self.path_count * 2 + 1);
                self.remainder_text(g, false);
                self.contact_paint.text(g, false);
                self.white_nested.text(self.path_count as u64, g, false);
                self.terminal_stock.text(self.path_count, g, false);
                self.pocket_stock.text(g, false);
            }
            self.warnings
                .add("PDF text without resolvable font omitted");
            return Ok(());
        };
        let known_font = matches!(
            font.get(b"Subtype").ok().and_then(|o| o.as_name().ok()),
            Some(b"Type1" | b"MMType1" | b"TrueType" | b"Type0")
        );
        if has_text && let Some(overlay) = &mut self.pen_overlay {
            overlay.text(g, known_font);
        }
        if has_text {
            self.spot.text(g, known_font);
            self.remainder_text(g, known_font);
            self.contact_paint.text(g, known_font);
            self.white_nested
                .text(self.path_count as u64, g, known_font);
            self.terminal_stock.text(self.path_count, g, known_font);
            self.pocket_stock.text(g, known_font);
        }
        if has_text && !known_font {
            finish::unknown_text(&mut self.finish_history, g, self.path_count * 2 + 1);
        }
        let key = font as *const _ as usize;
        if self.fonts.len() >= 256 && !self.fonts.contains_key(&key) {
            return Err("PDF font resource limit exceeded".into());
        }
        if let std::collections::hash_map::Entry::Vacant(e) = self.fonts.entry(key) {
            if let Ok(enc) = font.get_font_encoding_with_limit(self.doc, 2 << 20) {
                e.insert((enc, CidWidths::new(self.doc, font)));
            } else {
                if has_text {
                    finish::unknown_text(&mut self.finish_history, g, self.path_count * 2 + 1);
                    self.remainder_text(g, false);
                    self.contact_paint.text(g, false);
                    self.white_nested.text(self.path_count as u64, g, false);
                    self.terminal_stock.text(self.path_count, g, false);
                    self.pocket_stock.text(g, false);
                }
                self.warnings.add("PDF font encoding unavailable");
                return Ok(());
            }
        }
        if known_font
            && has_text
            && g.tr == 0
            && g.fill
            && g.fill_alpha == 1.
            && g.panel_state_safe
            && !g.panel_overprint
            && g.panel_intent
            && !g.masked
            && g.solid_fill_safe
            && (g.stock_dark || g.fill_ink.is_some_and(visibility::NativeInk::process_dark))
        {
            // A known dark glyph cannot clear an opaque dark section.
            self.finish_history.panel_pen(first_event);
        } else if known_font
            && has_text
            && g.tr == 0
            && g.fill
            && g.fill_alpha == 1.
            && !g.masked
            && g.panel_state_safe
            && !g.panel_overprint
            && g.panel_intent
            && !g.finish_clip_unsafe
            && g.core_ink.is_some_and(visibility::NativeInk::dark_tint)
        {
            self.finish_history.protect_core_pen(first_event);
        } else if known_origin
            && known_font
            && has_text
            && self.finish_history.event_count() == first_event + 1
        {
            if let Some(bounds) = panel_text::bounds(self.doc, font, g, *tm, values) {
                self.finish_history.panel_text(first_event, bounds);
            } else if let Some(bounds) =
                panel_text::single_cid_bounds(self.doc, font, g, *tm, values)
            {
                self.finish_history.core_glyph(first_event, bounds);
            }
        }
        let mut text = String::new();
        let mut advance = 0.;
        let first = font.get(b"FirstChar").ok().and_then(num).unwrap_or(0.) as i64;
        let widths = font
            .get(b"Widths")
            .ok()
            .and_then(|o| obj(self.doc, o))
            .and_then(|o| o.as_array().ok());
        for v in values {
            if let Some(n) = num(v) {
                advance -= n / 1000. * g.size;
                continue;
            }
            let Ok(raw) = v.as_str() else { continue };
            if let Ok(s) = Pdf::decode_text(&self.fonts[&key].0, raw) {
                // Widths are font glyph metrics for simple fonts. Without them only the next text advance is approximate.
                if let Some(ws) = widths {
                    advance += raw
                        .iter()
                        .map(|b| {
                            ws.get((*b as i64 - first) as usize)
                                .and_then(num)
                                .unwrap_or(500.)
                                / 1000.
                                * g.size
                                + g.spacing
                                + if *b == b' ' { g.word_spacing } else { 0. }
                        })
                        .sum::<f64>();
                } else if let Some(cid) = &self.fonts[&key].1 {
                    advance += raw
                        .chunks_exact(2)
                        .map(|b| {
                            cid.width(u16::from_be_bytes([b[0], b[1]]) as u32) / 1000. * g.size
                                + g.spacing
                        })
                        .sum::<f64>();
                } else {
                    advance += s.chars().count() as f64 * (g.size * 0.5 + g.spacing)
                        + s.chars().filter(|c| *c == ' ').count() as f64 * g.word_spacing
                }
                text.push_str(&s);
            }
        }
        let m = g.ctm.then(*tm);
        let at = m.point(Point::new(0., g.rise));
        let height = m.0[2].hypot(m.0[3]) * g.size.abs();
        let paint = match g.tr.rem_euclid(4) {
            0 => g.fill && g.fill_alpha > 0.,
            1 => g.stroke && g.stroke_alpha > 0.,
            2 => (g.fill && g.fill_alpha > 0.) || (g.stroke && g.stroke_alpha > 0.),
            _ => false,
        };
        if visible
            && paint
            && height > 0.
            && height.is_finite()
            && finite(at)
            && !text.is_empty()
            && !g.masked
            && g.inside(at)
        {
            let axis = Point::new(m.0[0], m.0[1]).unit() * (g.size * g.hscale).signum();
            let next = m.point(Point::new(advance * g.hscale, g.rise));
            let mut joined = false;
            if let Some(run) = self.previous_text.as_mut() {
                if run.index + 1 == self.items.len()
                    && run.count < 512
                    && run.axis.dot(axis) > 0.9998
                {
                    let last = &mut self.items[run.index];
                    let delta = at - run.next;
                    let gap = delta.dot(axis);
                    if let Shape::Text {
                        height: h, value, ..
                    } = &mut last.shape
                    {
                        let up = Point::new(m.0[2], m.0[3]).unit();
                        let raised = delta.dot(up);
                        let superscript = if text.len() == 1
                            && text.as_bytes()[0].is_ascii_digit()
                            && (0.35..=0.82).contains(&(height / *h))
                            && (0.18..=0.90).contains(&(raised / *h))
                            && (-0.15..=0.45).contains(&(gap / *h))
                            && last.layer.as_deref() == layer
                        {
                            Some(
                                ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹']
                                    [(text.as_bytes()[0] - b'0') as usize],
                            )
                        } else {
                            None
                        };
                        if let Some(c) = superscript {
                            value.push(c);
                            last.id.push_str(&format!(
                                ",{}",
                                self.operations - self.page_start_operations
                            ));
                            run.next = next - up * raised;
                            run.last = at - up * raised;
                            run.count += 1;
                            joined = true;
                        } else if run.font == key
                            && last.layer.as_deref() == layer
                            && (height - *h).abs() <= height * 0.06
                            && delta.cross(axis).abs() <= height * 0.13
                            && gap >= -0.32 * height
                            && gap <= 0.7 * height
                            && (at - run.last).dot(axis) > 0.01 * height
                            && value.len() + text.len() < 4096
                        {
                            if gap > 0.19 * height
                                && !value.ends_with(char::is_whitespace)
                                && !text.starts_with(char::is_whitespace)
                            {
                                value.push(' ')
                            }
                            value.push_str(&text);
                            last.id.push_str(&format!(
                                ",{}",
                                self.operations - self.page_start_operations
                            ));
                            run.next = next;
                            run.last = at;
                            run.count += 1;
                            joined = true;
                        }
                    }
                }
            }
            if !joined && !text.trim().is_empty() {
                self.emit(
                    format!(
                        "pdf:p{}:text:{}",
                        self.page,
                        self.operations - self.page_start_operations
                    ),
                    layer,
                    Shape::Text {
                        at,
                        value: text,
                        height,
                    },
                )?;
                self.previous_text = Some(GlyphRun {
                    index: self.items.len() - 1,
                    font: key,
                    axis,
                    next,
                    last: at,
                    count: 1,
                });
            }
        }
        *tm = tm.then(Mat::translate(advance * g.hscale, 0.));
        Ok(())
    }
    fn image(&mut self, g: &Graphics, layer: Option<&str>) -> Result<(), String> {
        let footprint = rect_path(g.ctm, [0., 0., 1., 1.]);
        let bounds = Rect::points(&footprint);
        let covered = bounds.and_then(|r| g.clip.or(g.uncertain_clip)?.intersect(r));
        if g.fill_alpha == 0. && (!g.pen_state_safe || g.masked) {
            self.spot.cover(covered);
            self.composite.unknown(covered);
            self.neutral_strips.unknown(covered);
            self.terminal_stock.unknown(self.path_count, covered);
            self.pocket_stock.unknown(covered);
            self.partition_batt_visibility.unknown(covered);
            self.partition_ends.unknown(covered);
            if let Some(bounds) = covered {
                let first = self.finish_history.event_count();
                self.finish_history.record_bounds(
                    self.path_count * 2 + 1,
                    Point::new(bounds.l, bounds.t),
                    Point::new(bounds.r, bounds.b),
                );
                self.finish_history.note_profile_cover(first);
            }
        }
        if g.fill_alpha > 0. {
            self.cover(covered);
            if let Some(bounds) = covered
                && !self.material_tiles.is_empty()
            {
                // The image can conceal patterned material already painted
                // beneath it, even though it does not emit a vector fill.
                self.point_work = self.point_work.saturating_add(self.material_tiles.len());
                if self.point_work > POINT_WORK_LIMIT {
                    return Err("PDF expanded geometry budget exceeded".into());
                }
                let cover = bounds.corners();
                self.material_tiles
                    .retain(|tile| !material::overlaps(&cover, &tile.outline));
            }
        }
        if g.masked || g.fill_alpha <= 0. {
            return Ok(());
        }
        let visible = if (!g.clip_planes.is_empty() || !g.concave_clips.is_empty())
            && !g.contains_footprint(&footprint)
        {
            if !g.concave_clips.is_empty() {
                self.warnings
                    .add("Partially clipped oblique PDF image footprint omitted");
                return Ok(());
            }
            self.point_work = self
                .point_work
                .saturating_add((g.clip_planes.len() + 8).pow(2));
            if self.point_work > POINT_WORK_LIMIT {
                return Err("PDF expanded geometry budget exceeded".into());
            }
            g.clipped_image(&footprint)
        } else {
            bounds.and_then(|r| g.clip.and_then(|c| c.intersect(r)))
        };
        if let Some(r) = visible {
            self.emit(
                format!(
                    "pdf:p{}:image:{}",
                    self.page,
                    self.operations - self.page_start_operations
                ),
                layer,
                Shape::Image {
                    min: Point::new(r.l, r.t),
                    max: Point::new(r.r, r.b),
                },
            )?;
            self.warnings
                .add("PDF image footprint retained; raster contents not vectorized");
        }
        Ok(())
    }

    fn run(
        &mut self,
        data: &[u8],
        res: Option<&'a Dictionary>,
        mut g: Graphics,
        base_layer: Option<&str>,
    ) -> Result<(), String> {
        self.decoded = self.decoded.saturating_add(data.len());
        // Resource replacement of a device space makes cross-paint equality unknown.
        for space in [&mut g.stroke_device, &mut g.fill_device] {
            *space = space.and_then(|s| strokes::Device::native(self.doc, res, s.name()));
        }
        if strokes::Device::native(self.doc, res, b"DeviceRGB").is_none() {
            g.spot_fill = Default::default();
            g.spot_pen = Default::default();
        }
        if self.decoded > DOC_BUDGET {
            return Err("PDF expanded content budget exceeded".into());
        }
        let mut graphics = Vec::new();
        // A tiling pattern's matrix maps to the default, not the current user space.
        let default_space = g.ctm;
        let mut paths: Vec<Subpath> = vec![];
        let mut spare = Vec::new();
        let mut clipping = false;
        let mut text_active = false;
        let mut positioned = false;
        let (mut tm, mut line) = (Mat::ID, Mat::ID);
        let mut marks: Vec<(bool, Option<String>)> = vec![];
        let mut decoder = operators::Decoder::new(data);
        while let Some((code, a)) = decoder
            .next()
            .map_err(|e| format!("Invalid PDF content: {e}"))?
        {
            self.operations += 1;
            if let Some(overlay) = &mut self.pen_overlay {
                overlay.operator(code);
            }
            if self.operations > 6_000_000 || self.point_work > POINT_WORK_LIMIT {
                return Err("PDF expanded geometry budget exceeded".into());
            }
            // h/re leave the current point at the beginning of the closed subpath.
            if matches!(code, "l" | "c" | "v" | "y") && paths.last().is_some_and(|p| p.closed) {
                if let Some(p) = paths.last().and_then(|p| p.ps.first().copied()) {
                    paths.push(Subpath::start(p, &mut spare));
                    self.point_work += 1;
                }
            }
            let visible = marks.iter().all(|v| v.0);
            let layer = marks
                .iter()
                .rev()
                .find_map(|v| v.1.as_deref())
                .or(base_layer);
            match code {
                "q" => {
                    if graphics.len() >= 128 {
                        return Err("PDF graphics stack limit exceeded".into());
                    }
                    graphics.push(g.clone())
                }
                "Q" => {
                    if let Some(v) = graphics.pop() {
                        g = v
                    } else {
                        self.warnings.add("Unbalanced PDF graphics restore")
                    }
                }
                "cm" => {
                    if let Some(m) = numbers(a) {
                        g.ctm = g.ctm.then(Mat(m))
                    }
                }
                "m" => {
                    if let Some([x, y]) = numbers(a) {
                        paths.push(Subpath::start(g.ctm.point(Point::new(x, y)), &mut spare));
                        self.point_work += 1
                    }
                }
                "l" => {
                    if let (Some(s), Some([x, y])) = (paths.last_mut(), numbers(a)) {
                        s.ps.push(g.ctm.point(Point::new(x, y)));
                        s.lines += 1;
                        self.point_work += 1
                    }
                }
                "re" => {
                    if let Some(r) = numbers(a) {
                        paths.push(Subpath {
                            ps: rect_path(g.ctm, r),
                            lines: 4,
                            closed: true,
                            curves: 0,
                            curve_bounds: None,
                        });
                        self.point_work += 4
                    }
                }
                "h" => {
                    if let Some(s) = paths.last_mut() {
                        s.closed = true
                    }
                }
                "c" | "v" | "y" => {
                    if let Some(s) = paths.last_mut() {
                        if let Some(&p0) = s.ps.last() {
                            let p = |x, y| g.ctm.point(Point::new(x, y));
                            let tr = match code {
                                "c" => numbers(a)
                                    .map(|[x, y, x2, y2, x3, y3]| (p(x, y), p(x2, y2), p(x3, y3))),
                                "v" => {
                                    numbers(a).map(|[x2, y2, x3, y3]| (p0, p(x2, y2), p(x3, y3)))
                                }
                                _ => numbers(a)
                                    .map(|[x1, y1, x3, y3]| (p(x1, y1), p(x3, y3), p(x3, y3))),
                            };
                            if let Some((p1, p2, p3)) = tr {
                                if let Some(bounds) = Rect::points(&[p0, p1, p2, p3]) {
                                    s.curve_bounds =
                                        Some(s.curve_bounds.map_or(bounds, |b| b.union(bounds)));
                                }
                                for i in 1..=16 {
                                    let t = i as f64 / 16.;
                                    let u = 1. - t;
                                    s.ps.push(
                                        p0 * (u * u * u)
                                            + p1 * (3. * u * u * t)
                                            + p2 * (3. * u * t * t)
                                            + p3 * (t * t * t),
                                    )
                                }
                                s.curves += 1;
                                self.point_work += 16;
                            }
                        }
                    }
                }
                "W" | "W*" => clipping = true,
                "w" => {
                    g.pen_width = numbers(a).map_or(0., |[width]| width.max(0.));
                }
                "J" => {
                    if let Some([cap]) = numbers(a) {
                        g.projecting_cap = cap != 0.;
                    }
                }
                "M" => {
                    if let Some([limit]) = numbers(a) {
                        g.miter_limit = limit.max(1.);
                    }
                }
                "S" | "s" | "B" | "B*" | "b" | "b*" | "f" | "F" | "f*" | "n" => {
                    if matches!(code, "s" | "b" | "b*") {
                        if let Some(s) = paths.last_mut() {
                            s.closed = true
                        }
                    }
                    if visible && code != "n" {
                        self.paint(
                            &paths,
                            &g,
                            !matches!(code, "S" | "s"),
                            matches!(code, "S" | "s" | "B" | "B*" | "b" | "b*"),
                            layer,
                            matches!(code, "B*" | "b*" | "f*"),
                        )?
                    }
                    if clipping {
                        let before = g.clip.or(g.uncertain_clip);
                        if paths.len() == 1 && paths[0].curves == 0 && paths[0].ps.len() <= 128 {
                            self.point_work = self
                                .point_work
                                .saturating_add(paths[0].ps.len().saturating_pow(2));
                        }
                        if paths.len() != 1
                            || paths[0].curves != 0
                            || !g.clip_to_polygon(&paths[0].ps)
                        {
                            self.warnings
                                .add("Complex PDF clip: uncertain geometry omitted until restore");
                            g.clip = None;
                            g.uncertain_clip = before.and_then(|r| {
                                paths
                                    .iter()
                                    .filter_map(Subpath::bounds)
                                    .reduce(Rect::union)?
                                    .intersect(r)
                            });
                        }
                        clipping = false;
                    }
                    // Preserve only one small, emptied point allocation.
                    // Curves and large compound outlines never pin memory.
                    if let Some(last) = paths.last_mut()
                        && last.ps.capacity() <= 32
                    {
                        spare = std::mem::take(&mut last.ps);
                        spare.clear();
                    }
                    paths.clear();
                }
                "d" => {
                    g.undashed_pen = a.len() == 2
                        && a[0].as_array().is_ok_and(|arr| arr.is_empty())
                        && num(&a[1]).is_some();
                    g.dashed = a
                        .first()
                        .and_then(|o| o.as_array().ok())
                        .is_some_and(|arr| !arr.is_empty())
                }
                "g" | "G" | "rg" | "RG" | "k" | "K" | "sc" | "SC" | "scn" | "SCN" => {
                    let stroke = code.as_bytes()[0].is_ascii_uppercase();
                    if !stroke {
                        g.material_cell = None;
                    }
                    let direct: Option<&'static [u8]> = match code {
                        "g" | "G" => Some(b"DeviceGray"),
                        "rg" | "RG" => Some(b"DeviceRGB"),
                        "k" | "K" => Some(b"DeviceCMYK"),
                        _ => None,
                    };
                    let spot = if stroke {
                        &mut g.spot_pen
                    } else {
                        &mut g.spot_fill
                    };
                    if direct.is_some() {
                        *spot = Default::default();
                    } else {
                        spot.select(a);
                    }
                    let space: &[u8] = match direct {
                        Some(name) => name,
                        None if stroke => &g.stroke_space,
                        None => &g.fill_space,
                    };
                    let ink = match space {
                        b"DeviceGray" | b"G" => numbers(a).is_some_and(|[v]| v < 0.99999),
                        b"DeviceRGB" | b"RGB" => {
                            numbers(a).is_some_and(|[r, g, b]| r.min(g).min(b) < 0.99999)
                        }
                        b"DeviceCMYK" | b"CMYK" => {
                            numbers(a).is_some_and(|[c, m, y, k]| c.max(m).max(y).max(k) > 1e-5)
                        }
                        b"Pattern" if code == "scn" && self.stack.is_empty() && a.len() == 1 => {
                            if let Ok(name) = a[0].as_name() {
                                if !self.material_cells.contains_key(name)
                                    && self.material_cells.len() < 4096
                                {
                                    let remaining = self.cell_budget;
                                    let cell = resource(self.doc, res, b"Pattern", name)
                                        .and_then(|raw| {
                                            material::Cell::read(
                                                self.doc,
                                                raw,
                                                default_space,
                                                &mut self.cell_budget,
                                            )
                                        })
                                        .map(Rc::new);
                                    self.decoded += remaining - self.cell_budget;
                                    if self.decoded > DOC_BUDGET {
                                        return Err("PDF expanded content budget exceeded".into());
                                    }
                                    self.material_cells.insert(name.into(), cell);
                                }
                                g.material_cell = self.material_cells.get(name).cloned().flatten();
                            }
                            if g.material_cell.is_none() {
                                self.warnings
                                    .add("Unsupported PDF tiling pattern: uncertain paint omitted");
                            }
                            false // Material patterns remain separate from solid drawing geometry.
                        }
                        b"Separation" if spot.resolved() => {
                            self.warnings.add(
                                "PDF sampled spot colour used only for visible triangle contrast",
                            );
                            false
                        }
                        _ => {
                            self.warnings
                                .add("Unsupported PDF color space: uncertain paint omitted");
                            false
                        }
                    };
                    let selected = if matches!(code, "g" | "G" | "rg" | "RG" | "k" | "K") {
                        strokes::Device::native(self.doc, res, space)
                    } else if stroke {
                        g.stroke_device
                    } else {
                        g.fill_device
                    };
                    let black = selected.is_some_and(|s| s.exact_black(a));
                    let profile_dark = match space {
                        b"DeviceGray" | b"G" => {
                            numbers(a).is_some_and(|[v]| (0.0..=0.35).contains(&v))
                        }
                        b"DeviceRGB" | b"RGB" => numbers(a).is_some_and(|rgb: [f64; 3]| {
                            rgb.iter().all(|v| (0.0..=0.35).contains(v))
                        }),
                        _ => black,
                    };
                    if stroke {
                        if direct.is_some() {
                            g.core_pen = None;
                        }
                        g.core_outline = g
                            .core_pen
                            .and_then(|d| visibility::NativeInk::from_operands(d, a))
                            .is_some_and(visibility::NativeInk::panel_outline);
                        g.stroke_device = selected;
                        g.stroke_ink =
                            selected.and_then(|d| visibility::NativeInk::from_operands(d, a));
                        if direct.is_some() {
                            g.panel_rgb_pen = false;
                        }
                        let panel_pen = g.stroke_ink.or_else(|| {
                            if g.panel_rgb_pen {
                                visibility::NativeInk::from_operands(strokes::Device::Rgb, a)
                            } else {
                                None
                            }
                        });
                        g.panel_outline =
                            panel_pen.is_some_and(visibility::NativeInk::panel_outline);
                        g.panel_gray_pen = panel_pen.is_some_and(paired_stock::gray);
                        g.black_pen = black;
                        g.profile_pen_dark = profile_dark;
                        g.white_pen = match space {
                            b"DeviceGray" | b"G" => numbers(a) == Some([1.]),
                            b"DeviceRGB" | b"RGB" => numbers(a) == Some([1., 1., 1.]),
                            b"DeviceCMYK" | b"CMYK" => numbers(a) == Some([0., 0., 0., 0.]),
                            _ => false,
                        };
                        if let Some(space) = direct {
                            g.stroke_space = Cow::Borrowed(space);
                        }
                        g.stroke = ink
                    } else {
                        if direct.is_some() {
                            g.core_device = None;
                        }
                        g.core_ink = g
                            .core_device
                            .and_then(|d| visibility::NativeInk::from_operands(d, a));
                        g.fill_device = selected;
                        g.fill_ink =
                            selected.and_then(|d| visibility::NativeInk::from_operands(d, a));
                        if direct.is_some() {
                            g.stock_rgb = false;
                        }
                        g.stock_dark = g
                            .fill_ink
                            .or_else(|| {
                                g.stock_rgb
                                    .then(|| {
                                        visibility::NativeInk::from_operands(
                                            strokes::Device::Rgb,
                                            a,
                                        )
                                    })
                                    .flatten()
                            })
                            .is_some_and(visibility::NativeInk::dark_tint);
                        g.black_fill = black;
                        g.profile_dark = profile_dark;
                        // Only valid, bounded components in a device colour space authorize a solid receipt.
                        g.solid_fill_safe = matches!(
                            space,
                            b"DeviceGray" | b"G" | b"DeviceRGB" | b"RGB" | b"DeviceCMYK" | b"CMYK"
                        ) && a
                            .iter()
                            .all(|v| num(v).is_some_and(|c| (0.0..=1.).contains(&c)));
                        if let Some(space) = direct {
                            g.fill_space = Cow::Borrowed(space);
                        }
                        g.fill = ink
                    }
                }
                "cs" | "CS" => {
                    // PDF device spaces initialize to black. Calibrated, ICC,
                    // spot and pattern colors cannot establish the same ink.
                    let device = if let [name] = a {
                        name.as_name()
                            .ok()
                            .and_then(|n| strokes::Device::native(self.doc, res, n))
                    } else {
                        None
                    };
                    if code == "CS" {
                        g.spot_pen = Default::default();
                        g.core_pen = None;
                        g.core_outline = false;
                        g.stroke_device = device;
                        g.stroke_ink = None;
                        g.panel_rgb_pen = false;
                        g.panel_outline = device.is_some();
                        g.panel_gray_pen = false;
                        g.black_pen = device.is_some();
                        g.profile_pen_dark = device.is_some();
                    } else {
                        g.spot_fill = Default::default();
                        g.core_device = None;
                        g.core_ink = None;
                        g.fill_device = device;
                        g.fill_ink = None;
                        g.stock_dark = false;
                        g.stock_rgb = false;
                        g.black_fill = device.is_some();
                        g.profile_dark = device.is_some();
                    }
                    if code == "CS" {
                        g.white_pen = false;
                    }
                    if code == "cs" {
                        g.material_cell = None;
                        g.solid_fill_safe = false;
                    }
                    if let Some(n) = a.first().and_then(|o| o.as_name().ok()) {
                        let alias = resource(self.doc, res, b"ColorSpace", n)
                            .and_then(|o| obj(self.doc, o));
                        let array = alias.and_then(|o| o.as_array().ok());
                        let family = array
                            .and_then(|arr| arr.first())
                            .and_then(|o| o.as_name().ok());
                        let space = match family {
                            Some(b"Separation") if a.len() == 1 && device.is_none() => {
                                let color =
                                    self.spot.space(self.doc, res, alias, &mut self.decoded);
                                if code == "cs" {
                                    g.spot_fill = color;
                                } else {
                                    g.spot_pen = color;
                                }
                                b"Separation".as_slice()
                            }
                            Some(b"CalGray") => b"DeviceGray".as_slice(),
                            Some(b"CalRGB") => b"DeviceRGB".as_slice(),
                            // Alternate is the PDF-defined fallback when ICC transform is not applied.
                            Some(b"ICCBased") => {
                                let profile = array
                                    .and_then(|arr| arr.get(1))
                                    .and_then(|o| obj(self.doc, o))
                                    .and_then(|o| o.as_stream().ok());
                                self.warnings.add("PDF ICC color interpreted through its alternate device color space");
                                {
                                    // Keep the legacy fill profile budget independent of outlines.
                                    let cache = if code == "cs" {
                                        &mut self.stock_profiles
                                    } else {
                                        &mut self.panel_profiles
                                    };
                                    let rgb = profile.is_some_and(|profile| {
                                        // Resolved streams live in the document throughout drawing.
                                        let key = profile as *const _ as usize;
                                        if let Some(value) = cache.get(&key) {
                                            return *value;
                                        }
                                        if cache.len() >= 256 {
                                            return false;
                                        }
                                        let valid = visibility::stock_srgb(profile);
                                        cache.insert(key, valid);
                                        valid
                                    });
                                    if code == "cs" {
                                        g.stock_rgb = rgb;
                                    } else {
                                        g.panel_rgb_pen = rgb;
                                    }
                                }
                                profile
                                    .and_then(|p| p.dict.get(b"Alternate").ok())
                                    .and_then(|o| o.as_name().ok())
                                    .or_else(|| {
                                        match profile
                                            .and_then(|p| p.dict.get(b"N").ok())
                                            .and_then(num)
                                            .map(|n| n as i32)
                                        {
                                            Some(1) => Some(b"DeviceGray".as_slice()),
                                            Some(3) => Some(b"DeviceRGB".as_slice()),
                                            Some(4) => Some(b"DeviceCMYK".as_slice()),
                                            _ => None,
                                        }
                                    })
                                    .unwrap_or(n)
                            }
                            _ => alias.and_then(|o| o.as_name().ok()).unwrap_or(n),
                        };
                        let known = matches!(
                            space,
                            b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"G" | b"RGB" | b"CMYK"
                        );
                        if code == "CS" {
                            if device.is_none()
                                && alias.and_then(|o| o.as_name().ok()) == Some(space)
                            {
                                g.core_pen = strokes::Device::native(self.doc, res, space);
                            }
                            g.stroke_space = Cow::Owned(space.to_vec());
                            g.stroke = known
                        } else {
                            if device.is_none()
                                && alias.and_then(|o| o.as_name().ok()) == Some(space)
                            {
                                g.core_device = strokes::Device::native(self.doc, res, space);
                            }
                            g.fill_space = Cow::Owned(space.to_vec());
                            g.solid_fill_safe = known;
                            g.fill = known
                        }
                    }
                }
                // Color management can remap otherwise identical component values.
                "ri" => {
                    g.default_rendering_intent = false;
                    g.panel_intent =
                        matches!(a, [v] if v.as_name().ok() == Some(b"RelativeColorimetric"));
                }
                "gs" => {
                    let ext = a
                        .first()
                        .and_then(|n| n.as_name().ok())
                        .and_then(|n| resource(self.doc, res, b"ExtGState", n))
                        .and_then(|o| dict(self.doc, o));
                    // Stroke adjustment cannot alter a fill. Alpha-is-shape
                    // and overprinting must both be off for this evidence.
                    let recognized = |allow_shape: bool| {
                        a.len() == 1
                            && ext.is_some_and(|state| {
                                state.iter().all(|(key, v)| match key.as_slice() {
                                    b"Type" => v.as_name().ok() == Some(b"ExtGState"),
                                    b"ca" | b"CA" => {
                                        num(v).is_some_and(|a| (0.0..=1.).contains(&a))
                                    }
                                    b"BM" => v.as_name().ok() == Some(b"Normal"),
                                    b"SMask" => v.as_name().ok() == Some(b"None"),
                                    b"SA" => v.as_bool().is_ok(),
                                    // Smoothness tolerance does not change straight fill geometry.
                                    b"SM" => num(v).is_some_and(|n| (0.0..=1.).contains(&n)),
                                    b"OPM" => matches!(v.as_i64().ok(), Some(0 | 1)),
                                    b"OP" | b"op" => v.as_bool().is_ok(),
                                    b"AIS" => v.as_bool().is_ok_and(|shape| !shape || allow_shape),
                                    _ => false,
                                })
                            })
                    };
                    // For ordinary non-knockout profiles alpha-as-shape
                    // does not erase a solid fill. Keep other ledgers strict.
                    g.profile_state_safe &= recognized(true);
                    let known_state = recognized(false);
                    // Only an explicit reset of both overprint controls can
                    // re-enable the optional panel inventory. Other unknown
                    // graphics state retains its veto until graphics restore.
                    g.panel_state_safe &= known_state;
                    if let Some(state) = ext {
                        let op = |name: &[u8]| state.get(name).ok().and_then(|v| v.as_bool().ok());
                        match (op(b"OP"), op(b"op")) {
                            (Some(false), Some(false)) => g.panel_overprint = false,
                            (Some(true), _) | (_, Some(true)) => g.panel_overprint = true,
                            _ => {}
                        }
                    }
                    g.stock_state_safe &=
                        known_state && !g.panel_overprint && ext.is_some_and(|d| !d.has(b"SM"));
                    g.material_state_safe &= a.len() == 1
                        && ext.is_some_and(|state| {
                            state.iter().all(|(key, value)| match key.as_slice() {
                                b"Type" => value.as_name().ok() == Some(b"ExtGState"),
                                b"ca" | b"CA" => {
                                    num(value).is_some_and(|v| (0.0..=1.).contains(&v))
                                }
                                b"SMask" => value.as_name().ok() == Some(b"None"),
                                b"BM" => value.as_name().ok() == Some(b"Normal"),
                                _ => false,
                            })
                        });
                    if let Some(ext) = ext {
                        let valid_pen = a.len() == 1
                            && ext.iter().all(|(key, value)| match key.as_slice() {
                                b"Type" => value.as_name().ok() == Some(b"ExtGState"),
                                b"ca" | b"CA" => {
                                    num(value).is_some_and(|v| (0.0..=1.).contains(&v))
                                }
                                b"SMask" => value.as_name().ok() == Some(b"None"),
                                b"BM" => value.as_name().ok() == Some(b"Normal"),
                                // Overprint mode has no effect while overprinting itself is disabled.
                                // Stroke adjustment only changes device snapping, not
                                // the presence or color of ink in page coordinates.
                                b"SA" => value.as_bool().is_ok(),
                                // Shading smoothness does not mask or dash a solid pen.
                                b"SM" => num(value).is_some_and(|v| (0.0..=1.).contains(&v)),
                                b"AIS" => value.as_bool().ok() == Some(false),
                                b"OPM" => matches!(value.as_i64().ok(), Some(0 | 1)),
                                b"OP" | b"op" => value.as_bool().ok() == Some(false),
                                b"LW" | b"LC" | b"LJ" | b"ML" => {
                                    num(value).is_some_and(|v| v >= 0.)
                                }
                                b"D" => value.as_array().is_ok_and(|v| {
                                    v.len() == 2 && v[0].as_array().is_ok() && num(&v[1]).is_some()
                                }),
                                _ => false,
                            });
                        g.finish_pen_safe &= valid_pen;
                        g.pen_state_safe &= valid_pen && !ext.has(b"SM");
                        if let Ok(value) = ext.get(b"LW") {
                            g.pen_width = num(value).unwrap_or(0.);
                        }
                        if let Some(cap) = ext.get(b"LC").ok().and_then(num) {
                            g.projecting_cap = cap != 0.;
                        }
                        if let Some(limit) = ext.get(b"ML").ok().and_then(num) {
                            g.miter_limit = limit.max(1.);
                        }
                        if let Ok(value) = ext.get(b"D") {
                            g.undashed_pen = value.as_array().is_ok_and(|v| {
                                v.first()
                                    .is_some_and(|a| a.as_array().is_ok_and(|a| a.is_empty()))
                            });
                        }
                        if let Some(v) = ext.get(b"CA").ok().and_then(num) {
                            g.stroke_alpha = v
                        }
                        if let Some(v) = ext.get(b"ca").ok().and_then(num) {
                            g.fill_alpha = v
                        }
                        if let Ok(mask) = ext.get(b"SMask") {
                            g.masked = mask.as_name().ok() != Some(b"None");
                            if g.masked {
                                self.warnings.add("Soft-masked PDF content omitted")
                            }
                        }
                    } else {
                        g.pen_state_safe = false;
                        g.finish_pen_safe = false;
                    }
                }
                "BT" => {
                    positioned = true;
                    tm = Mat::ID;
                    line = Mat::ID;
                    text_active = true
                }
                "ET" => text_active = false,
                "Tf" => {
                    if a.len() == 2 {
                        if let (Ok(font), Some(size)) = (a[0].as_name(), num(&a[1])) {
                            g.font = font.into();
                            g.size = size
                        }
                    }
                }
                "TL" | "Tr" | "Tw" | "Tc" | "Ts" | "Tz" => {
                    if let Some([v]) = numbers(a) {
                        match code {
                            "TL" => g.lead = v,
                            "Tr" => g.tr = v as i64,
                            "Tw" => g.word_spacing = v,
                            "Tc" => g.spacing = v,
                            "Ts" => g.rise = v,
                            _ => g.hscale = v / 100.,
                        }
                    }
                }
                "Tm" => {
                    positioned = numbers::<6>(a).is_some();
                    if let Some(m) = numbers(a) {
                        line = Mat(m);
                        tm = line
                    }
                }
                "Td" | "TD" => {
                    positioned = numbers::<2>(a).is_some();
                    if let Some([x, y]) = numbers(a) {
                        if code == "TD" {
                            g.lead = -y
                        }
                        line = line.then(Mat::translate(x, y));
                        tm = line
                    }
                }
                "T*" => {
                    positioned = true;
                    line = line.then(Mat::translate(0., -g.lead));
                    tm = line
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    if text_active {
                        if matches!(code, "'" | "\"") {
                            line = line.then(Mat::translate(0., -g.lead));
                            tm = line
                        }
                        if code == "\"" && a.len() == 3 {
                            g.word_spacing = num(&a[0]).unwrap_or(g.word_spacing);
                            g.spacing = num(&a[1]).unwrap_or(g.spacing)
                        }
                        if let Some(o) = a.last() {
                            if let Ok(arr) = o.as_array() {
                                self.text(res, &g, &mut tm, arr, visible, layer, &mut positioned)?
                            } else {
                                self.text(
                                    res,
                                    &g,
                                    &mut tm,
                                    std::slice::from_ref(o),
                                    visible,
                                    layer,
                                    &mut positioned,
                                )?
                            }
                            if (4..=7).contains(&g.tr)
                                && (o.as_str().is_ok_and(|s| !s.is_empty())
                                    || o.as_array().is_ok_and(|a| {
                                        a.iter().any(|v| v.as_str().is_ok_and(|s| !s.is_empty()))
                                    }))
                            {
                                g.finish_clip_unsafe = true;
                            }
                        }
                    }
                }
                "BMC" | "BDC" => {
                    if marks.len() >= 128 {
                        return Err("PDF marked-content nesting limit exceeded".into());
                    }
                    let prop = if a.len() == 2 && a[0].as_name().ok() == Some(b"OC") {
                        a[1].as_name()
                            .ok()
                            .and_then(|n| resource(self.doc, res, b"Properties", n))
                    } else {
                        None
                    };
                    let on = prop
                        .is_none_or(|o| !o.as_reference().is_ok_and(|id| self.off.contains(&id)));
                    let name = prop
                        .and_then(|o| dict(self.doc, o))
                        .and_then(|d| d.get(b"Name").ok())
                        .and_then(|o| lopdf::decode_text_string(o).ok());
                    marks.push((on, name));
                }
                "EMC" => {
                    marks.pop();
                }
                "BI" if visible => self.image(&g, layer)?,
                "Do" if visible => {
                    if let Some(x) = a
                        .first()
                        .and_then(|o| o.as_name().ok())
                        .and_then(|n| resource(self.doc, res, b"XObject", n))
                    {
                        let id = x.as_reference().ok();
                        let Some(s) = obj(self.doc, x).and_then(|o| o.as_stream().ok()) else {
                            continue;
                        };
                        if s.dict
                            .get(b"OC")
                            .ok()
                            .and_then(|o| o.as_reference().ok())
                            .is_some_and(|id| self.off.contains(&id))
                        {
                            continue;
                        }
                        match s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) {
                            Some(b"Image") => {
                                let first = self.finish_history.event_count();
                                self.image(&g, layer)?;
                                if g.dark_stencil(&s.dict) {
                                    // Retain the normal cover for all other passes, including
                                    // patterned insulation, filled walls and panel evidence.
                                    self.finish_history.layer_ink(first);
                                }
                            }
                            Some(b"Form") => {
                                if self.stack.len() >= 24
                                    || id.is_some_and(|id| self.stack.contains(&id))
                                {
                                    return Err("Cyclic/deep PDF form nesting".into());
                                }
                                let mut child = g.clone();
                                if s.dict.has(b"Group") {
                                    child.profile_group_alpha *= g.fill_alpha;
                                    child.profile_state_safe &= !g.masked
                                        && !g.panel_overprint
                                        && s.dict
                                            .get(b"Group")
                                            .ok()
                                            .and_then(|v| dict(self.doc, v))
                                            .is_some_and(|info| {
                                                info.get(b"S").and_then(Object::as_name).ok()
                                                    == Some(b"Transparency")
                                                    && info.iter().all(|(key, v)| {
                                                        match key.as_slice() {
                                                            b"S" | b"CS" => true,
                                                            b"Type" => {
                                                                v.as_name().ok() == Some(b"Group")
                                                            }
                                                            b"I" => v.as_bool().is_ok(),
                                                            b"K" => v.as_bool().ok() == Some(false),
                                                            _ => false,
                                                        }
                                                    })
                                            });
                                    child.material_state_safe = false;
                                    child.stock_state_safe = false;
                                    child.panel_state_safe = false;
                                    child.pen_state_safe = false;
                                    child.finish_pen_safe = false;
                                }
                                if let Ok(o) = s.dict.get(b"Matrix") {
                                    let m = obj(self.doc, o)
                                        .and_then(|o| o.as_array().ok())
                                        .and_then(|v| numbers(v))
                                        .ok_or("Invalid PDF form matrix")?;
                                    child.ctm = g.ctm.then(Mat(m));
                                }
                                let b = s
                                    .dict
                                    .get(b"BBox")
                                    .ok()
                                    .and_then(|o| obj(self.doc, o))
                                    .and_then(|o| o.as_array().ok())
                                    .and_then(|v| numbers::<4>(v))
                                    .ok_or("PDF form needs a valid bounding box")?;
                                let ps =
                                    rect_path(child.ctm, [b[0], b[1], b[2] - b[0], b[3] - b[1]]);
                                if !child.clip_to_polygon(&ps) {
                                    let cover = Rect::points(&ps)
                                        .and_then(|r| r.intersect(g.clip.or(g.uncertain_clip)?));
                                    self.terminal_stock.unknown(self.path_count, cover);
                                    self.pocket_stock.unknown(cover);
                                    self.warnings.add(
                                        "Oblique form bounding clip unsupported; form omitted",
                                    );
                                    continue;
                                }
                                if child.clip.is_none() {
                                    continue;
                                }
                                let bytes = s
                                    .decompressed_content_with_limit(
                                        STREAM_LIMIT.min(DOC_BUDGET.saturating_sub(self.decoded)),
                                    )
                                    .map_err(|e| format!("PDF form decoding failed: {e}"))?;
                                let child_res = s
                                    .dict
                                    .get(b"Resources")
                                    .ok()
                                    .and_then(|o| dict(self.doc, o))
                                    .or(res);
                                let mut entered = false;
                                if let Some(group) = s.dict.get(b"Group").ok() {
                                    if let Some(existing) = &mut self.pen_overlay {
                                        existing.veto();
                                    } else if let Some(group) = dict(self.doc, group) {
                                        self.pen_overlay = local_pen::Overlay::begin(
                                            group,
                                            &g,
                                            &self.finish_history,
                                        );
                                        entered = self.pen_overlay.is_some();
                                    }
                                }
                                self.stack.push(id.unwrap_or((0, 0)));
                                self.run(&bytes, child_res, child, layer)?;
                                self.stack.pop();
                                if entered && let Some(overlay) = self.pen_overlay.take() {
                                    overlay.finish(&mut self.finish_history);
                                }
                            }
                            _ => {
                                self.cover(g.clip.or(g.uncertain_clip));
                                self.warnings.add("Unsupported PDF XObject omitted")
                            }
                        }
                    }
                }
                "sh" => {
                    if visible && g.fill_alpha > 0. {
                        self.cover(g.clip.or(g.uncertain_clip));
                    }
                    self.warnings.add("PDF shading omitted")
                }
                _ => {}
            }
        }
        Ok(())
    }
}

pub(super) fn read_selected(bytes: &[u8], selected: Option<u32>) -> Result<Document, String> {
    let _profile = crate::stage_profile::scope("pdf_vector_import");
    read_document(&parse(bytes)?, selected)
}

pub(super) fn parse(bytes: &[u8]) -> Result<Pdf, String> {
    let _stage = crate::stage_profile::scope("pdf_document_decode");
    Pdf::load_mem_with_options(
        bytes,
        LoadOptions {
            max_decompressed_size: Some(STREAM_LIMIT),
            ..Default::default()
        },
    )
    .map_err(|e| format!("Invalid PDF: {e}"))
}

pub(super) fn read_document(doc: &Pdf, selected: Option<u32>) -> Result<Document, String> {
    let stage = crate::stage_profile::scope("pdf_document_setup");
    if doc.is_encrypted() {
        return Err("Encrypted PDF requires a decrypted input".into());
    }
    let pages = doc.get_pages();
    if pages.is_empty() || pages.len() > 2048 {
        return Err("PDF page count outside supported range".into());
    }
    if let Some(number) = selected
        && !pages.contains_key(&number)
    {
        return Err(format!("page {number} was not found"));
    }
    let mut result = vec![];
    let mut warnings = Warnings::default();
    let mut off = HashSet::new();
    if let Some(cfg) = doc
        .catalog()
        .ok()
        .and_then(|d| d.get(b"OCProperties").ok())
        .and_then(|o| dict(doc, o))
        .and_then(|d| d.get(b"D").ok())
        .and_then(|o| dict(doc, o))
    {
        if let Some(arr) = cfg
            .get(b"OFF")
            .ok()
            .and_then(|o| obj(doc, o))
            .and_then(|o| o.as_array().ok())
        {
            for o in arr {
                if let Ok(id) = o.as_reference() {
                    off.insert(id);
                }
            }
        }
        if cfg.get(b"BaseState").ok().and_then(|o| o.as_name().ok()) == Some(b"OFF") {
            warnings.add("PDF optional-content default OFF configuration unsupported");
            return Err("Unsupported PDF optional-content default OFF configuration".into());
        }
    }
    let (mut decoded, mut point_work, mut operations, mut nitems) = (0, 0, 0, 0);
    drop(stage);
    for (number, id) in pages {
        if selected.is_some_and(|n| n != number) {
            continue;
        }
        let _profile = crate::stage_profile::page("pdf_vector_page", number);
        let mut stage = crate::stage_profile::scope("pdf_page_content_decode");
        let box_of = |k| {
            inherited(doc, id, k)
                .and_then(|o| o.as_array().ok())
                .and_then(|v| numbers::<4>(v))
                .map(|[x, y, r, t]| Rect {
                    l: x.min(r),
                    t: y.min(t),
                    r: x.max(r),
                    b: y.max(t),
                })
        };
        let media = box_of(b"MediaBox").ok_or("Missing PDF MediaBox")?;
        let b = if let Some(c) = box_of(b"CropBox") {
            media.intersect(c).ok_or("Empty page CropBox")?
        } else {
            media
        };
        let unit = doc
            .get_dictionary(id)
            .ok()
            .and_then(|d| d.get(b"UserUnit").ok())
            .and_then(num)
            .unwrap_or(1.);
        if !(0.000001..=75000.).contains(&unit) {
            return Err("Invalid PDF UserUnit".into());
        }
        let (w, h) = ((b.r - b.l) * unit, (b.b - b.t) * unit);
        if !(w > 0. && h > 0. && w.is_finite() && h.is_finite()) {
            return Err("Invalid PDF page bounds".into());
        }
        let r = inherited(doc, id, b"Rotate")
            .and_then(num)
            .unwrap_or(0.)
            .rem_euclid(360.);
        if r.fract() != 0. {
            return Err("Unsupported PDF page rotation".into());
        }
        let (ctm, width, height) = match r as i64 {
            0 => (Mat([unit, 0., 0., -unit, -b.l * unit, b.b * unit]), w, h),
            90 => (Mat([0., unit, unit, 0., -b.t * unit, -b.l * unit]), h, w),
            180 => (Mat([-unit, 0., 0., unit, b.r * unit, -b.t * unit]), w, h),
            270 => (Mat([0., -unit, -unit, 0., b.b * unit, b.r * unit]), h, w),
            _ => return Err("Unsupported PDF page rotation".into()),
        };
        let res = inherited(doc, id, b"Resources").and_then(|o| o.as_dict().ok());
        let bytes = doc
            .get_page_content_with_limit(id, STREAM_LIMIT.min(DOC_BUDGET - decoded))
            .map_err(|e| format!("PDF page content decoding failed: {e}"))?;
        let page_bounds = Rect {
            l: 0.,
            t: 0.,
            r: width,
            b: height,
        };
        let mut draw = Draw {
            finish_history: crate::finish_visibility::PaintHistory::default(),
            pen_overlay: None,
            doc,
            page: number,
            items: vec![],
            material_tiles: vec![],
            normalized_tile_visibility: material::NormalizedTileVisibility::new(page_bounds),
            partition_batt_visibility: partition_batt_fragments::Tracker::default(),
            partition_ends: partition_batt_fragments::Tracker::interior_ends(),
            placement_paint: visibility::VisibleFills::new(page_bounds),
            partition_paint: visibility::VisibleFills::new(page_bounds),
            placement_polygon_paint: visibility::VisibleFills::new(page_bounds),
            spot: sampled_spot::Inventory::new(page_bounds),
            composite: composite::Tracker::new(page_bounds),
            neutral_strips: composite::Tracker::strips(page_bounds),
            placement_remainders: rectangular_remainders::Tracker::new(page_bounds),
            placement_annotation_remainders: None,
            white_nested: white_nested::Tracker::new(number, page_bounds),
            contact_paint: contact_paint::Tracker::new(page_bounds),
            terminal_stock: terminal_stock::Tracker::new(),
            pocket_stock: pocket_stock::Tracker::new(page_bounds),
            stroke_widths: strokes::StrokeWidths::new(page_bounds),
            stock_profiles: HashMap::new(),
            panel_profiles: HashMap::new(),
            material_cells: HashMap::new(),
            cell_budget: STREAM_LIMIT.min(DOC_BUDGET - decoded),
            material_strokes: 0,
            warnings: &mut warnings,
            operations,
            page_start_operations: operations,
            decoded,
            point_work,
            path_count: 0,
            stack: vec![],
            off: &off,
            fonts: HashMap::new(),
            previous_text: None,
            limit: MAX_ITEMS - nitems,
        };
        stage.next("pdf_draw_operators");
        draw.run(&bytes, res, Graphics::new(ctm, page_bounds), None)?;
        stage.next("pdf_finish_source_inventory");
        operations = draw.operations;
        decoded = draw.decoded;
        point_work = draw.point_work;
        nitems += draw.items.len();
        if draw.placement_paint.exhausted() {
            draw.warnings.add("PDF rectangular paint visibility budget exhausted; layered wall placement withheld on page");
        }
        if draw.stroke_widths.footprints.exhausted() {
            draw.warnings
                .add("PDF stroke visibility budget exhausted; source lineweights withheld on page");
        }
        if draw.placement_polygon_paint.exhausted() {
            draw.warnings.add("PDF polygon paint visibility budget exhausted; source-bounded material placement withheld on page");
        }
        draw.finish_history.local = draw.stroke_widths.finish(&mut draw.items);
        draw.finish_history.last_order(draw.path_count * 2 + 1);
        let mut placement_paint_remainders = draw.placement_remainders.finish(&draw.items, number);
        if let Some(tracker) = draw.placement_annotation_remainders {
            rectangular_remainders::append_annotations(
                &mut placement_paint_remainders,
                tracker.finish(&draw.items, number),
            );
        }
        draw.normalized_tile_visibility
            .finish(&mut draw.material_tiles);
        draw.partition_ends
            .append_visible_ends(&mut draw.material_tiles);
        let partition_batt_fragments =
            draw.partition_batt_visibility
                .finish(number, &draw.material_tiles, &draw.items);
        let exterior_white_stock = draw
            .white_nested
            .finish_exterior(&draw.items, &draw.material_tiles);
        let white_nested_walls = draw.white_nested.finish(&draw.items);
        draw.finish_history.composite_paint_ids = draw.composite.finish();
        draw.finish_history.neutral_strip_ids = draw.neutral_strips.finish_strips();
        let mut polygon_paint = draw.placement_polygon_paint.ids();
        let placement_contact_paint =
            draw.contact_paint
                .finish(&draw.items, number, &polygon_paint);
        let local_stock = draw
            .terminal_stock
            .local_stock(&draw.items, &polygon_paint, number);
        let stepped_stock = draw.terminal_stock.stepped_stock(&draw.items, number);
        let capped_stock = draw.terminal_stock.capped_stock(&draw.items, number);
        let recessed_stock = draw.terminal_stock.recessed_stock(&draw.items, number);
        let masked_junction_stock = draw.terminal_stock.masked_junction_stock(
            &draw.items,
            &capped_stock,
            &recessed_stock,
            number,
        );
        let masked_facade_ends = draw.terminal_stock.masked_facade_ends(&draw.items, number);
        let masked_facade_corners = draw.terminal_stock.masked_facade_corners(
            &masked_facade_ends,
            &draw.items,
            &polygon_paint,
            number,
        );
        let placement_paint_ids: Vec<_> = draw
            .placement_paint
            .ids()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let junctions: Vec<_> = draw
            .partition_paint
            .ids()
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| placement_paint_ids.binary_search(id).is_err())
            .collect();
        draw.finish_history.unmasked_partition_ids =
            crate::finish_visibility::supported_junctions(number, &draw.items, &junctions);
        let short_pocket_cuts = draw.pocket_stock.finish_short(&draw.items, number);
        let (pocket_stock, pocket_door_cuts) =
            draw.pocket_stock
                .finish(&draw.items, &placement_paint_ids, number);
        let terminal_stock = draw.terminal_stock.finish(&draw.items, number);
        draw.spot
            .finish(&mut draw.items, &mut polygon_paint, draw.warnings);
        result.push(Page {
            finish_history: Some(draw.finish_history),
            pdf_input: None,
            number,
            width,
            height,
            units_to_mm: None,
            primitives: draw.items,
            material_tiles: draw.material_tiles,
            placement_paint_ids: Some(placement_paint_ids),
            placement_polygon_paint_ids: Some(polygon_paint),
            placement_paint_remainders,
            white_nested_walls,
            exterior_white_stock,
            partition_batt_fragments,
            placement_contact_paint,
            terminal_stock,
            local_stock,
            stepped_stock,
            capped_stock,
            recessed_stock,
            masked_junction_stock,
            masked_facade_ends,
            masked_facade_corners,
            pocket_stock,
            pocket_door_cuts,
            short_pocket_cuts,
        });
    }
    Ok(Document {
        pages: result,
        warnings: warnings.finish(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Stream, dictionary};

    fn read(bytes: &[u8]) -> Result<Document, String> {
        read_selected(bytes, None)
    }

    fn bytes(content: &str, rotate: i64, resources: Dictionary, mut d: Pdf) -> Vec<u8> {
        let tree = d.new_object_id();
        let stream = d.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
        let page = d.add_object(
            dictionary! {"Type"=>"Page","Parent"=>tree,"Contents"=>stream,"Rotate"=>rotate},
        );
        d.objects.insert(
            tree,
            Object::Dictionary(
                dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1,
                "MediaBox"=>vec![10.into(),20.into(),110.into(),220.into()],"Resources"=>resources},
            ),
        );
        let catalog = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
        d.trailer.set("Root", catalog);
        let mut b = vec![];
        d.save_to(&mut b).unwrap();
        b
    }
    #[test]
    fn sampled_spot_triangles_keep_visible_native_ink_only() {
        let mut d = Pdf::with_version("1.7");
        let function = d.add_object(Stream::new(
            dictionary! {
                "FunctionType" => 0,
                "Domain" => vec![0.into(), 1.into()],
                "Range" => vec![0.into(), 1.into(), 0.into(), 1.into(), 0.into(), 1.into()],
                "Size" => vec![2.into()],
                "BitsPerSample" => 8,
            },
            vec![255, 255, 255, 23, 27, 20],
        ));
        let res = dictionary! {
            "ColorSpace" => dictionary! {
                "Ink" => vec!["Separation".into(), "Plate".into(), "DeviceRGB".into(), function.into()],
                "Hidden" => vec!["Separation".into(), "None".into(), "DeviceRGB".into(), function.into()]
            },
            "ExtGState" => dictionary! {
                "State" => dictionary! {"OP"=>false, "op"=>false, "SM"=>0.02, "SA"=>true},
                "Light" => dictionary! {"ca"=>0.5},
                "Over" => dictionary! {"op"=>true},
            }
        };
        let pair = "30 50 m 70 50 l 70 53 l f* 30 50 m 30 53 l 70 53 l f*";
        for (before, after, count) in [
            ("/Ink cs 1 scn", "", 2),
            (
                "/State gs /Ink cs 1 scn",
                "/Ink CS 1 SCN 0.2 w 30 50 m 70 50 l S",
                2,
            ),
            ("/Ink cs 1 scn q 1 g Q", "1 g 80 50 3 3 re f", 2),
            ("/Ink cs 0 scn", "", 0),
            ("/Ink cs 0.5 scn", "", 0),
            ("/Hidden cs 1 scn", "", 0),
            ("/Ink cs 1 scn 0 g", "", 0),
            ("/Ink cs 1 scn /Light gs", "", 0),
            ("/Ink cs 1 scn /Over gs", "", 0),
            ("/Ink cs 1 scn 30 49 24 5 re W n", "", 0),
            ("/Ink cs 1 scn", "1 g 42 48 3 7 re f", 0),
            // A differently tinted dark pen end at the right jamb. Decimal
            // transforms leave a sub-ulp contact. Real intrusions, white
            // ink and uncertain opacity still withhold the covered half.
            (
                "/Ink cs 1 scn",
                "q 1 0 0 1 69 0 cm .8 scn .999999 50.8 m .999999 51.3 l 7 51 l f Q",
                2,
            ),
            (
                "/Ink cs 1 scn",
                "q 1 0 0 1 69 0 cm .8 scn .999 50.8 m .999 51.3 l 7 51 l f Q",
                1,
            ),
            (
                "/Ink cs 1 scn",
                "q 1 0 0 1 69 0 cm 0 scn .999999 50.8 m .999999 51.3 l 7 51 l f Q",
                1,
            ),
            (
                "/Ink cs 1 scn",
                "q 1 0 0 1 69 0 cm /Light gs .8 scn .999999 50.8 m .999999 51.3 l 7 51 l f Q",
                1,
            ),
            ("/Ink cs 1 scn", "1 G 2 w 48 49 m 48 54 l S", 0),
            ("/Ink cs 1 scn", "/Ink CS 0 SCN 2 w 48 49 m 48 54 l S", 0),
        ] {
            let body = format!("{before} {pair} {after}");
            let scan = read(&bytes(&body, 90, res.clone(), d.clone())).unwrap();
            let page = &scan.pages[0];
            let ids = page.placement_polygon_paint_ids.as_ref().unwrap();
            let marked = page
                .primitives
                .iter()
                .filter(|p| p.id.contains(":opt:sampled-rgb:"))
                .collect::<Vec<_>>();
            assert_eq!(marked.len(), count, "{body}");
            for p in marked {
                assert!(valid_sampled_triangle(p));
                assert!(ids.binary_search(&p.id).is_ok());
                assert!(p.layer.is_none());
                assert!(matches!(
                    p.shape,
                    Shape::Polyline {
                        filled: true,
                        closed: true,
                        ..
                    }
                ));
            }
        }
    }

    #[test]
    fn device_alias_may_prove_ink_but_never_a_whiteout() {
        let res = dictionary! {"ColorSpace"=>dictionary!{"Dark"=>"DeviceRGB"}};
        for (ops, full, inset) in [
            ("", 1, 0),
            ("/Dark cs 0 0 0 scn 40 50 3 3 re f", 1, 0),
            ("/Dark cs 1 1 1 scn 40 50 3 3 re f", 0, 0),
            ("/Dark cs 0 0 0 scn 40 50 3 3 re f 1 g 40 50 3 3 re f", 0, 0),
            ("1 g 40 50 3 3 re f", 0, 0),
            ("1 g 30 50 40 0.2 re f", 0, 1),
        ] {
            let body = format!("/Dark cs 0 0 0 scn 30 50 40 3 re f {ops}");
            let mut doc = read(&bytes(&body, 0, res.clone(), Pdf::with_version("1.6"))).unwrap();
            let v = doc.pages[0]
                .finish_history
                .take()
                .unwrap()
                .certify_with_optional(1, vec![], vec![]);
            assert_eq!(
                (v.visible_core_ids.len(), v.inset_core_ids.len()),
                (full, inset),
                "{ops}"
            );
        }
    }

    #[test]
    fn optional_wall_panels_require_reset_of_both_overprint_controls() {
        let res = dictionary! {"ExtGState"=>dictionary!{
            "Active"=>dictionary!{"OP"=>true, "op"=>true},
            "Partial"=>dictionary!{"OP"=>false},
            "Reset"=>dictionary!{"OP"=>false, "op"=>false},
            "Unknown"=>dictionary!{"BM"=>"Multiply"},
        }};
        for (ops, expected) in [
            ("/Active gs", 0),
            ("/Active gs /Partial gs", 0),
            ("/Active gs /Reset gs", 1),
            ("/Active gs /Reset gs /Active gs", 0),
            ("/Active gs q /Reset gs Q", 0),
            ("/Unknown gs /Active gs /Reset gs", 0),
        ] {
            let body = format!("{ops} 0 g 30 50 40 3 re f");
            let mut doc = read(&bytes(&body, 0, res.clone(), Pdf::with_version("1.6"))).unwrap();
            let v = doc.pages[0]
                .finish_history
                .take()
                .unwrap()
                .certify_with_optional(1, vec![], vec![]);
            assert_eq!(v.visible_panels.len(), expected, "{ops}");
            assert!(v.dark_stock_ids.is_empty(), "legacy receipt for {ops}");
        }
    }

    #[test]
    fn hatch_cap_contacts_and_dark_curves_preserve_only_supported_paired_stock() {
        let res = dictionary! {"ExtGState"=>dictionary!{"State"=>dictionary!{"SM"=>0.02}}};
        for (pen, expected) in [
            ("0.66 G 0.5 w 50 54 m 50 53 l S", 1),
            ("0.66 G 0.5 w 50 54 m 50 52 l S", 0),
            ("0.66 G 0.5 w 30 53 m 70 53 l S", 0),
            ("0.66 G 2 w 50 54 m 50 53 l S", 0),
            ("1 G 0.5 w 50 54 m 50 53 l S", 0),
            ("0.3 G 0.3 w 40 54 m 44 51 46 53 48 54 c S", 1),
            ("1 G 0.3 w 40 54 m 44 51 46 53 48 54 c S", 0),
            (
                "0.3 G 0.3 w 40 54 m 44 51 46 53 48 54 c S 1 g 50 50 2 3 re f",
                0,
            ),
        ] {
            let body = format!(
                "/State gs 0 g 30 50 m 70 50 l 70 53 l f 30 50 m 30 53 l 70 53 l f 1 J {pen}"
            );
            let mut doc = read(&bytes(&body, 0, res.clone(), Pdf::with_version("1.6"))).unwrap();
            let v = doc.pages[0]
                .finish_history
                .take()
                .unwrap()
                .certify_with_optional(1, vec![], vec![]);
            assert_eq!(v.visible_panels.len(), expected, "{pen}");
        }
    }
    fn simple(content: &str, rotate: i64) -> Document {
        read(&bytes(
            content,
            rotate,
            dictionary! {},
            Pdf::with_version("1.5"),
        ))
        .unwrap()
    }

    const TERMINAL_SOURCE_STOCK: &str = concat!(
        "0.35 g 20 40 52 2 re f ",
        "0 G 0.28 w 20 40 m 72 40 l S 20 42 m 72 42 l S ",
    );

    #[test]
    fn terminal_stock_keeps_only_the_exposed_native_paint_and_two_pens() {
        let art = concat!("0.72 G 18 40 m 74 40 l S ", "1 g 16 36 28 12 re f");
        let content = format!("{TERMINAL_SOURCE_STOCK} {art}");
        for angle in [0, 90, 180, 270] {
            let doc = simple(&content, angle);
            let page = &doc.pages[0];
            let [proof] = page.terminal_stock.as_slice() else {
                panic!("expected one exposed source terminal at rotation {angle}");
            };
            assert_eq!(proof.paint_source_id, "pdf:p1:path:1:subpath:1");
            assert_eq!(proof.occluder_source_id, "pdf:p1:path:5:subpath:1");
            assert_eq!(
                proof
                    .face_overlay_source_ids
                    .iter()
                    .flatten()
                    .collect::<Vec<_>>(),
                [&"pdf:p1:path:4:subpath:1".to_owned()]
            );
            let p = |id: &str| page.primitives.iter().find(|p| p.id == id).unwrap();
            assert!(
                proof
                    .face_source_ids
                    .iter()
                    .all(|id| p(id).stroke_width.is_none()),
                "a partly erased pin must not acquire a whole-source width"
            );
            assert!((proof.outline[0].distance(proof.outline[3]) - 2.).abs() < 1e-6);
            let expected = 28. - 0.28 * std::f64::consts::FRAC_1_SQRT_2;
            assert!((proof.outline[0].distance(proof.outline[1]) - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn terminal_stock_withholds_interior_or_ambiguous_source_visibility() {
        for (name, after) in [
            ("interior", "1 g 40 36 8 12 re f"),
            ("covers only one face", "1 g 16 41 28 6 re f"),
            ("covers everything", "1 g 16 36 70 12 re f"),
            ("competing masks", "1 g 16 36 28 12 re f 41 36 8 12 re f"),
            (
                "duplicate face",
                "0 G 20 40 m 72 40 l S 1 g 16 36 28 12 re f",
            ),
            (
                "colored overwrite",
                "0 1 0 RG 18 40 m 74 40 l S 1 g 16 36 28 12 re f",
            ),
            (
                "unknown partial fill",
                "1 g 16 36 28 12 re f 1 0 0 rg 55 40 8 1 re f",
            ),
            ("missing original cap limit", "1 g 17 41.9 28 6 re f"),
        ] {
            let doc = simple(&format!("{TERMINAL_SOURCE_STOCK} {after}"), 0);
            assert!(doc.pages[0].terminal_stock.is_empty(), "{name}");
        }
    }

    #[test]
    fn terminal_stock_traces_the_body_and_each_pen_from_their_own_paint_order() {
        let stock = "0.35 g 20 40 52 2 re f ";
        let neighboring_trim = "0.65 g 53 39.9 6 0.07 re f ";
        let faces = "0 G 0.28 w 20 40 m 72 40 l S 20 42 m 72 42 l S ";
        let mask = "1 g 16 36 28 12 re f";
        let early = simple(&format!("{stock}{neighboring_trim}{faces}{mask}"), 0);
        let late = simple(&format!("{stock}{faces}{neighboring_trim}{mask}"), 0);
        assert_eq!(early.pages[0].terminal_stock.len(), 1);
        assert!(late.pages[0].terminal_stock.is_empty());
    }

    #[test]
    fn local_stock_uses_only_both_faces_inside_the_visible_source_paint() {
        let paint = |notch: &str| {
            format!(
                "0.35 g 20 40 m 72 40 l 72 42 l {notch} 20 42 l h 85 40 m 105 40 l 105 42 l 95 42 l 85 42 l h f "
            )
        };
        let upstream = paint("31 42 l 31 41.8 l 27 41.8 l 27 42 l");
        let crossing = paint("56 42 l 56 41.8 l 52 41.8 l 52 42 l");
        let hatch = "0.47 G 0.28 w 46 40 m 48 42 l S 53 40 m 55 42 l S 60 40 m 62 42 l S ";
        let pens = "0 G 0.28 w 40 40 m 72 40 l S 45 42 m 72 42 l S 0.7 w 72 39.95 m 72 42.05 l S";
        let safe = simple(&format!("{upstream}{hatch}{pens}"), 0);
        let [proof] = safe.pages[0].local_stock.as_slice() else {
            panic!("the short rectangle is inside the original upstream-notched stock");
        };
        assert!((proof.outline[0].distance(proof.outline[1]) - 27.).abs() < 1e-6);
        // Extend one hatch stroke beyond the authorized finite rectangle.
        let disjoint_hatch = "0.47 G 0.28 w 44 40 m 46 42 l S ";
        for after in [
            format!("{crossing}{pens}"),
            format!("{upstream}{pens} 1 g 52 38 5 6 re f"),
            format!("{upstream}{pens} {hatch}"),
            format!("{upstream}{disjoint_hatch}{pens}"),
        ] {
            let blocked = simple(&after, 0);
            assert!(blocked.pages[0].local_stock.is_empty(), "{after}");
        }
    }

    #[test]
    fn stepped_stock_preserves_finite_returns_and_limits_late_crossings() {
        let paint = concat!(
            "0.35 g 20 40 m 100 40 l 100 42 l 78 42 l 78 41.75 l ",
            "75 41.75 l 75 42 l 47 42 l 47 41.75 l 44 41.75 l 44 42 l 20.05 42 l h f ",
        );
        let pens = concat!(
            "0 G 0.28 w 20.05 40 m 100 40 l S 20.05 42 m 44 42 l S ",
            "44 41.75 m 47 41.75 l S 47 42 m 75 42 l S 75 41.75 m 78 41.75 l S ",
            "78 42 m 100 42 l S 44 42 m 44 41.75 l S 47 41.75 m 47 42 l S ",
            "75 42 m 75 41.75 l S 78 41.75 m 78 42 l S 100 40 m 100 42 l S ",
        );
        let survey = "0.75 G 45.5 25 m 45.5 55 l S";
        let visible = simple(&format!("{paint}{pens}{survey}"), 0);
        let [proof] = visible.pages[0].stepped_stock.as_slice() else {
            panic!("expected the two visible source returns and narrow survey crossing");
        };
        assert_eq!(proof.inner_face_source_ids.len(), 5);
        assert_eq!(proof.return_source_ids.len(), 4);
        assert_eq!(proof.neutral_crossing_source_ids.len(), 1);
        for cover in [
            "1 g 45 38 1 6 re f",
            "0.75 G 0.6 w 45.5 25 m 45.5 55 l S",
            "0.75 G 45.5 39 m 45.5 43 l S",
        ] {
            let obscured = simple(&format!("{paint}{pens}{cover}"), 0);
            assert!(obscured.pages[0].stepped_stock.is_empty(), "{cover}");
        }
    }

    #[test]
    fn capped_stock_uses_terminal_trim_and_independently_surviving_pen() {
        let paint = concat!(
            "0.35 g 20 40 m 100 40 l 100 42 l 20.05 42 l h f ",
            "0.35 g 16 39.95 4.75 2 re f 0.9 g 16 41.95 4.75 0.05 re f ",
        );
        let rails = "0 G 0.28 w 20.05 40 m 100 40 l S 20.05 42 m 98 42 l S ";
        let backing = concat!(
            "0 G 0.7 w 20.05 39.95 m 100.05 39.95 l S ",
            "20.05 42.05 m 97.95 42.05 l S 100.05 40 m 100.05 42 l S ",
        );
        let exposed = "0.75 G 0.28 w 30 42 m 65 42 l S";
        let doc = simple(&format!("{paint}{rails}{backing}{exposed}"), 0);
        let [proof] = doc.pages[0].capped_stock.as_slice() else {
            panic!("the backed native strip survives the measured terminal trim");
        };
        assert_eq!(proof.terminal_trim_source_ids.len(), 2);
        assert_eq!(proof.neutral_overlap_source_ids.len(), 1);
        assert!((proof.outline[0].distance(proof.outline[1]) - 79.25).abs() < 1e-6);
        for invalid in [
            format!("{paint}{rails}{exposed}"),
            format!("{paint}{rails}{backing} 1 g 45 38 2 6 re f"),
            format!("{paint}{rails}{backing} 0.75 G 0.6 w 30 42 m 65 42 l S"),
        ] {
            assert!(
                simple(&invalid, 0).pages[0].capped_stock.is_empty(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn finish_visibility_accounts_for_potentially_erasing_text_before_font_resolution() {
        use crate::finish_visibility::FinishRequirement;
        for (suffix, expected) in [
            ("BT /Missing 12 Tf 1 g (erase) Tj ET", false),
            ("BT /Missing 12 Tf 1 G 1 Tr (erase) Tj ET", false),
            ("BT /Missing 12 Tf 1 g 3 Tr (invisible) Tj ET", true),
            ("BT /Missing 12 Tf 0 g (unresolved annotation) Tj ET", false),
        ] {
            let mut doc = simple(&format!("0.1 w 20 40 m 20 80 l S {suffix}"), 0);
            let page = &mut doc.pages[0];
            let source = page.primitives[0].id.clone();
            let proof = page.finish_history.take().unwrap().certify(
                1,
                vec![FinishRequirement {
                    rectangle: [
                        Point::new(10., 140.),
                        Point::new(12., 140.),
                        Point::new(12., 180.),
                        Point::new(10., 180.),
                    ],
                    source_ids: vec![source],
                    contour_edges: vec![],
                }],
            );
            assert_eq!(!proof.receipts.is_empty(), expected, "{suffix}");
        }
    }

    #[test]
    fn concave_clip_retains_a_visible_arc_and_splits_a_crossing_stroke() {
        let doc = simple(
            "0 g 56 86 10 14 re f \
             q 20 40 m 100 40 l 100 140 l 75 140 l 75 70 l 45 70 l 45 140 l 20 140 l h W* n \
             q 25 60 60 100 re W n 0.5 w 15 110 m 105 110 l S Q \
             0.5 w 25 80 m 25 88.284271 31.715729 95 40 95 c S \
             20 105 80 10 re f 1 g 59 90 4 6 re f Q \
             15 120 m 105 120 l S",
            0,
        );
        let page = &doc.pages[0];
        let strokes: Vec<_> = page
            .primitives
            .iter()
            .filter_map(|p| match p.shape {
                Shape::Line { start, end } => Some([start, end]),
                _ => None,
            })
            .collect();
        assert_eq!(
            strokes,
            vec![
                [Point::new(15., 110.), Point::new(35., 110.)],
                [Point::new(65., 110.), Point::new(75., 110.)],
                [Point::new(5., 100.), Point::new(95., 100.)],
            ]
        );
        assert_eq!(
            page.primitives
                .iter()
                .filter(|p| matches!(p.shape, Shape::Arc { .. }))
                .count(),
            1
        );
        let fills: Vec<_> = page
            .primitives
            .iter()
            .filter(|p| matches!(p.shape, Shape::Polyline { filled: true, .. }))
            .collect();
        assert_eq!(
            fills.len(),
            1,
            "a rectangle with four visible corners can still cross the notch"
        );
        assert_eq!(
            page.placement_paint_ids.as_deref(),
            Some([fills[0].id.clone()].as_slice())
        );
    }

    #[test]
    fn source_stroke_width_uses_the_transformed_normal_and_survives_round_trip() {
        let input = "q 2 0 0 3 10 20 cm 2 w 10 10 m 30 10 l S 10 10 m 10 30 l S 10 10 m 30 10 l 30 30 l S Q 0 w 40 60 m 80 60 l S";
        let doc = simple(input, 90);
        let page = &doc.pages[0];
        let widths: Vec<_> = page.primitives.iter().map(|p| p.stroke_width).collect();
        assert_eq!(widths, vec![Some(6.), Some(4.), None, None]);
        let shear = simple("2 0 1 1 10 20 cm 2 w 10 10 m 20 20 l S", 90);
        // Source diagonal maps to (3,1). Area scales by det(M) = 2, hence
        // transverse width scales by 2 / (sqrt(10) / sqrt(2)).
        let measured = shear.pages[0].primitives[0].stroke_width.unwrap();
        assert!((measured - 4. / 5_f64.sqrt()).abs() < 1e-10);
        let mut scan =
            crate::pipeline::scan_document(doc, &Default::default(), None, true).unwrap();
        let bytes = serde_json::to_vec(&scan).unwrap();
        scan = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(scan.schema_version, crate::model::CURRENT_NATIVE_SCAN);
        crate::export::validate(&scan).unwrap();
        scan.schema_version = "openplantrace.rust.scan.v7".into();
        assert!(crate::export::validate(&scan).is_err());
        scan.pages[0].exterior_enclosures = None;
        scan.pages[0].exterior_connections = None;
        scan.pages[0].placement_polygon_paint_ids = None;
        scan.pages[0].finish_visibility = None;
        crate::export::validate(&scan).unwrap();
        scan.schema_version = "openplantrace.rust.scan.v6".into();
        assert!(crate::export::validate(&scan).is_err());
        for p in &mut scan.pages[0].primitives {
            p.stroke_width = None;
        }
        crate::export::validate(&scan).unwrap();
        scan.schema_version = "openplantrace.rust.scan.v7".into();
        scan.pages[0].primitives[0].stroke_width = Some(-1.);
        assert!(crate::export::validate(&scan).is_err());
    }

    #[test]
    fn source_stroke_width_requires_the_complete_unobscured_opaque_pen() {
        let content = "3 w 20 40 m 60 40 l 60 80 l S";
        for (name, before, after, width) in [
            ("uncovered", "", "", Some(3.)),
            ("white first", "1 g 44 38 4 4 re f", "", Some(3.)),
            ("one segment covered", "", "1 g 44 38 4 4 re f", None),
            ("inside elbow clear", "", "1 g 40 55 5 7 re f", Some(3.)),
            ("edge contact", "", "1 g 40 41.5 8 4 re f", Some(3.)),
            ("visible sliver erased", "", "1 g 40 41.25 8 4 re f", None),
            (
                "white stroke across",
                "",
                "q 1 G 3 w 40 35 m 40 49 l S Q",
                None,
            ),
            (
                "masked fill",
                "",
                "q 2 2 5 5 re W n 1 g 44 38 4 4 re f Q",
                Some(3.),
            ),
            ("half alpha pen", "/Faint gs", "", None),
            ("custom blending", "/Blend gs", "", None),
            ("inactive overprint mode", "/Mode gs", "", Some(3.)),
            (
                "smoothness alone cannot certify lineweight",
                "/Smooth gs",
                "",
                None,
            ),
            ("invalid smoothness", "/Malformed gs", "", None),
            (
                "erased under smoothness",
                "/Smooth gs",
                "1 g 44 38 4 4 re f",
                None,
            ),
            ("active overprint", "/Over gs", "", None),
            ("dash in graphics state", "/Dash gs", "", None),
        ] {
            let res = dictionary! {"ExtGState"=>dictionary!{
                "Faint"=>dictionary!{"CA"=>0.5},
                "Blend"=>dictionary!{"BM"=>"Multiply"},
                "Mode"=>dictionary!{"OPM"=>1}, "Over"=>dictionary!{"OP"=>true},
                "Smooth"=>dictionary!{"SM"=>0.02}, "Malformed"=>dictionary!{"SM"=>1.2},
                "Dash"=>dictionary!{"D"=>vec![Object::Array(vec![3.into(),2.into()]), 0.into()]}
            }};
            let doc = read(&bytes(
                &format!("{before} {content} {after}"),
                0,
                res,
                Pdf::with_version("1.7"),
            ))
            .unwrap();
            let path = doc.pages[0]
                .primitives
                .iter()
                .find(|p| matches!(p.shape, Shape::Polyline { filled: false, .. }))
                .unwrap();
            assert_eq!(path.stroke_width, width, "{name}");
        }
        let res = dictionary! {"ExtGState"=>dictionary!{"Wide"=>dictionary!{"LW"=>5}}};
        let doc = read(&bytes(
            "q /Wide gs 20 40 m 60 40 l S Q 20 50 m 60 50 l S",
            0,
            res,
            Pdf::with_version("1.7"),
        ))
        .unwrap();
        assert_eq!(
            doc.pages[0]
                .primitives
                .iter()
                .map(|p| p.stroke_width)
                .collect::<Vec<_>>(),
            vec![Some(5.), Some(1.)]
        );
    }

    #[test]
    fn a_single_native_black_dimension_slash_does_not_erase_a_long_rail() {
        let tick = "51.3 41.6 m 51.6 41.3 l 48.4 38.7 l h 51.6 41.3 m 48.4 38.7 l 48.7 38.4 l h";
        let source = "0 G 1 w 12 40 m 106 40 l S";
        let mark = "0 0 0 rg /DeviceGray CS 0 w";
        for (name, ink, op, next, keep) in [
            ("dimension", mark, "b", "", true),
            ("no matching pen", mark, "f", "", false),
            ("white", "1 1 1 rg 0 G 0 w", "b", "", false),
            ("white stroke", "0 0 0 rg 1 G 0 w", "b", "", false),
            ("spot", "/Spot cs 0 sc 0 G 0 w", "b", "", false),
            ("colored", "0 0.01 0 rg 0 G 0 w", "b", "", false),
            ("later cut", mark, "b", "1 g 75 39 3 3 re f", false),
            ("opaque mask", mark, "b", "0 0 0 rg 55 39 3 3 re f", false),
        ] {
            let doc = simple(&format!("{source} {ink} {tick} {op} {next}"), 90);
            assert_eq!(
                doc.pages[0].primitives[0].stroke_width,
                keep.then_some(1.),
                "{name}"
            );
        }
        for content in [
            format!("0 G 1 w 30 40 m 70 40 l S {mark} {tick} b"),
            format!("{source} {mark} 1 0 0 1 -34 0 cm {tick} b"),
            format!("{source} {mark} {tick} b 1 0 0 1 17 0 cm {tick} b"),
            format!("{source} {mark} 48 39 4 2 re b"),
            format!("{source} {mark} 2 0 0 2 -50 -40 cm {tick} b"),
        ] {
            assert_eq!(
                simple(&content, 0).pages[0].primitives[0].stroke_width,
                None,
                "{content}"
            );
        }
    }

    #[test]
    fn only_identical_native_black_under_ordinary_paint_preserves_the_stroke() {
        let glyph = "45 39 m 55 41 l 56 46 l 49 43 l h f*";
        for (name, pen, paint, yes) in [
            ("black glyph on black pen", "0 0 0 RG", "0 0 0 rg", true),
            ("black on default gray", "", "0 g", true),
            (
                "native selected space",
                "/DeviceRGB CS 0 0 0 SC",
                "/DeviceRGB cs 0 0 0 sc",
                true,
            ),
            ("inactive overprint mode", "/Mode gs 0 G", "0 g", true),
            ("white mask", "0 0 0 RG", "1 1 1 rg", false),
            ("colored mask", "0 0 0 RG", "0 0.01 0 rg", false),
            ("colored underneath black", "0.01 0 0 RG", "0 0 0 rg", false),
            ("distinct native spaces", "0 G", "0 0 0 rg", false),
            ("unknown color", "0 G", "/Spot cs 0 sc", false),
            ("overprinting black", "0 G", "/Over gs 0 g", false),
            ("unknown blend", "0 G", "/Blend gs 0 g", false),
            ("calibrated black", "0 0 0 RG", "/Cal cs 0 0 0 sc", false),
        ] {
            let res = dictionary! {
                "ColorSpace"=>dictionary!{"Cal"=>vec![Object::Name(b"CalRGB".to_vec()),Object::Dictionary(dictionary!{})]},
                "ExtGState"=>dictionary!{"Over"=>dictionary!{"op"=>true},"Blend"=>dictionary!{"BM"=>"Multiply"},"Mode"=>dictionary!{"OPM"=>1}}
            };
            let source = format!("{pen} 2 w 20 40 m 80 40 l S {paint} {glyph}");
            let doc = read(&bytes(&source, 0, res, Pdf::with_version("1.7"))).unwrap();
            assert_eq!(
                doc.pages[0].primitives[0].stroke_width,
                yes.then_some(2.),
                "{name}"
            );
        }
        let res = dictionary! {"ColorSpace"=>dictionary!{"DefaultRGB"=>"DeviceRGB"}};
        let doc = read(&bytes(
            &format!("0 0 0 RG 1 w 20 40 m 80 40 l S 0 0 0 rg {glyph}"),
            0,
            res,
            Pdf::with_version("1.7"),
        ))
        .unwrap();
        assert_eq!(doc.pages[0].primitives[0].stroke_width, None);
        let mut pdf = Pdf::with_version("1.7");
        let profile = pdf.add_object(Stream::new(
            dictionary! {"N"=>3,"Alternate"=>"DeviceRGB"},
            vec![],
        ));
        let res = dictionary! {"ColorSpace"=>dictionary!{"Profile"=>vec![Object::Name(b"ICCBased".to_vec()),profile.into()]}};
        let doc = read(&bytes(
            &format!("0 0 0 RG 2 w 20 40 m 80 40 l S /Profile cs 0 0 0 sc {glyph}"),
            0,
            res,
            pdf,
        ))
        .unwrap();
        assert_eq!(doc.pages[0].primitives[0].stroke_width, None);
    }

    #[test]
    fn two_contacts_and_outlines_cannot_bridge_erased_partition() {
        use crate::input::{DrawingFormat, load_bytes};
        use crate::placement::{WallReason, WallStatus};
        for outline in ["", "0 G 0.35 w 20 117 m 100 117 l S 20 123 m 100 123 l S"] {
            for cut in ["", "1 g 56 115 8 10 re f"] {
                let mut pdf = Pdf::with_version("1.6");
                let wall = pdf.add_object(
                    dictionary! {"Type"=>"OCG","Name"=>Object::string_literal("A-WALL")},
                );
                let res = dictionary! {"Properties"=>dictionary!{"Wall"=>wall}};
                let ops = format!(
                    "/OC /Wall BDC 0.25 g 17 55 6 130 re f 97 55 6 130 re f \
                     20 117 80 6 re f {outline} EMC {cut}"
                );
                let doc = load_bytes(DrawingFormat::Pdf, &bytes(&ops, 0, res, pdf)).unwrap();
                let scan =
                    crate::pipeline::scan_document(doc, &Default::default(), None, true).unwrap();
                let page = &scan.pages[0];
                let i = page
                    .walls
                    .iter()
                    .position(|w| w.start.y == w.end.y)
                    .unwrap();
                let d = &page.placement_decisions.as_ref().unwrap()[i];
                if cut.is_empty() {
                    assert_eq!(d.status, WallStatus::Ready);
                } else {
                    assert_eq!(d.status, WallStatus::Review);
                    assert_eq!(d.reason, WallReason::InterruptedPartition);
                    let mut pieces = page
                        .walls
                        .iter()
                        .zip(page.placement_decisions.as_ref().unwrap())
                        .filter(|(_, d)| d.reason == WallReason::VisiblePartitionFragment)
                        .map(|(w, d)| {
                            assert_eq!(d.status, WallStatus::Ready);
                            [w.start.x.min(w.end.x), w.start.x.max(w.end.x)]
                        })
                        .collect::<Vec<_>>();
                    pieces.sort_by(|a, b| a[0].total_cmp(&b[0]));
                    assert_eq!(pieces, [[10., 46.], [54., 90.]]);
                }
            }
        }
    }

    #[test]
    fn partition_receipts_keep_painted_junctions_but_retire_later_knockouts() {
        for (after, keep) in [
            ("", true),
            ("1 1 1 rg 43 48 6 12 re f", false),
            ("1 G 5 w 43 48 m 43 60 l S", false),
            ("1 g 43 58 6 12 re f", true),
            ("0.25 g 40 50 30 8 re f", false),
            ("1 g 43 48 6 12 re f 0 G 0.25 g 60 54 8 90 re B", false),
        ] {
            let mut pdf = Pdf::with_version("1.6");
            let wall = pdf
                .add_object(dictionary! {"Type"=>"OCG","Name"=>Object::string_literal("A-WALL")});
            let res = dictionary! {"Properties"=>dictionary!{"Wall"=>wall}};
            let ops = format!(
                "1 g 43 48 6 12 re f /OC /Wall BDC 0 G 0.25 g 0.55 w \
                 20 50 80 8 re B 60 54 8 90 re B EMC {after}"
            );
            let mut doc = read(&bytes(&ops, 90, res, pdf)).unwrap();
            let page = &mut doc.pages[0];
            let id = &page.primitives[0].id;
            assert!(!page.placement_paint_ids.as_ref().unwrap().contains(id));
            // The second bar is a later donor. It cannot claim the
            // earlier bar as a legitimate overpaint in reverse order.
            assert!(
                crate::finish_visibility::supported_junctions(
                    1,
                    &page.primitives[..2],
                    std::slice::from_ref(&page.primitives[1].id),
                )
                .is_empty()
            );
            let visible =
                page.finish_history
                    .take()
                    .unwrap()
                    .certify_with_optional(1, vec![], vec![]);
            assert_eq!(visible.unmasked_partition_ids.contains(id), keep, "{after}");
        }
    }

    #[test]
    fn painted_assembly_visibility_follows_order_compound_holes_and_clips() {
        let faces = "20 50 m 100 50 l S 100 58 m 20 58 l S";
        let bands = "0.2 g 20 50 80 1 re f 0.5 g 20 51 80 6 re f 0.2 g 20 57 80 1 re f";
        for (name, before, after, count) in [
            ("original", "", "", 3),
            ("white overpaint", "", "1 g 55 48 5 12 re f", 0),
            (
                "white erasing stroke",
                "",
                "q 1 G 4 w 53 45 m 53 64 l S Q",
                0,
            ),
            (
                "white pen boundary contact",
                "",
                "q 1 G 2 w 27 59 m 82 59 l S Q",
                3,
            ),
            (
                "white square cap",
                "",
                "q 1 G 4 w 2 J 48 60 m 48 59 l S Q",
                2,
            ),
            (
                "colored face stroke",
                "",
                "q 0.2 G 1 w 20 58 m 100 58 l S Q",
                3,
            ),
            ("white beneath", "1 g 55 48 5 12 re f", "", 3),
            ("touching edge", "", "1 g 55 58 5 4 re f", 3),
            (
                "small opaque colored cover",
                "",
                "0.7 0.1 0.2 rg 40 57.25 3 0.25 re f",
                2,
            ),
            (
                "translucent cover",
                "",
                "q /Faint gs 1 g 55 48 5 12 re f Q",
                3,
            ),
            (
                "clip avoids wall",
                "",
                "q 55 59 5 8 re W n 1 g 55 48 5 25 re f Q",
                3,
            ),
            (
                "clip covers lower finish",
                "",
                "q 55 50 5 0.8 re W n 1 g 55 48 5 25 re f Q",
                2,
            ),
            (
                "compound hole",
                "",
                "1 g 12 25 94 95 re 17 47 86 14 re f*",
                3,
            ),
            (
                "triangle covers wall",
                "",
                "1 g 48 46 m 53 46 l 51 64 l h f",
                0,
            ),
            ("shaded clip", "", "q 55 48 5 12 re W n /Shade sh Q", 0),
            ("transparent fill as source", "/Faint gs", "", 0),
        ] {
            let mut pdf = Pdf::with_version("1.6");
            let wall = pdf
                .add_object(dictionary! {"Type"=>"OCG","Name"=>Object::string_literal("A-WALL")});
            let res = dictionary! {"Properties"=>dictionary!{"Wall"=>wall}, "ExtGState"=>dictionary!{"Faint"=>dictionary!{"ca"=>0.5}}};
            let path = format!("{before} /OC /Wall BDC {faces} {bands} EMC {after}");
            let doc = read(&bytes(&path, 0, res, pdf)).unwrap();
            let page = &doc.pages[0];
            let positive = page.placement_paint_ids.as_ref().unwrap();
            let wall_fills: Vec<_> = page
                .primitives
                .iter()
                .filter(|p| {
                    p.layer.as_deref() == Some("A-WALL")
                        && matches!(p.shape, Shape::Polyline { filled: true, .. })
                })
                .collect();
            assert_eq!(wall_fills.len(), 3, "{name}: original geometry");
            assert_eq!(
                wall_fills
                    .iter()
                    .filter(|p| positive.contains(&p.id))
                    .count(),
                count,
                "{name}: visible complete bands"
            );
            let scan =
                crate::pipeline::scan_document(doc, &Default::default(), None, true).unwrap();
            crate::export::validate(&scan).unwrap();
            let placed = scan.pages[0]
                .placement_decisions
                .as_ref()
                .unwrap()
                .iter()
                .filter(|d| {
                    matches!(
                        d.reason,
                        crate::placement::WallReason::PaintedWallLayersBetweenFaces
                            | crate::placement::WallReason::PaintedCoreBetweenWallFaces
                    ) && d.status == crate::placement::WallStatus::Ready
                })
                .count();
            assert_eq!(
                placed,
                usize::from(count == 3),
                "{name}: ready painted assembly"
            );
        }
    }
    #[test]
    fn unresolved_graphics_state_and_malformed_cell_filter_cannot_certify_paint() {
        let receipts = |graphics: &str, invalid_filter: bool| {
            let mut pdf = Pdf::with_version("1.6");
            let mut header = dictionary! {
                "PatternType"=>1, "PaintType"=>1, "TilingType"=>1,
                "BBox"=>vec![0.into(),0.into(),100.into(),100.into()],
                "XStep"=>100, "YStep"=>100, "Resources"=>dictionary!{}
            };
            if invalid_filter {
                header.set("Filter", 1);
            }
            let pattern = pdf.add_object(Stream::new(header,
                b"0 G 1 w 0 100 m 18 80 l 9 20 l 25 0 l 41 20 l 32 80 l 50 100 l 68 80 l 59 20 l 75 0 l 91 20 l 82 80 l 100 100 l S".to_vec()));
            let resources = dictionary! {
                "Pattern"=>dictionary!{"Bat"=>pattern},
                "ExtGState"=>dictionary!{"Wrong"=>dictionary!{"ca"=>"Opaque"}}
            };
            let content = format!("{graphics} /Pattern cs /Bat scn 20 40 60 8 re f");
            read(&bytes(&content, 0, resources, pdf)).unwrap().pages[0]
                .material_tiles
                .len()
        };
        assert_eq!(receipts("", false), 1);
        assert_eq!(receipts("/Missing gs", false), 0);
        assert_eq!(receipts("/Wrong gs", false), 0);
        assert_eq!(receipts("q /Wrong gs Q", false), 1);
        assert_eq!(receipts("", true), 0);
    }
    #[test]
    fn only_black_one_bit_stencils_can_preserve_existing_layer_ink() {
        let mut state = Graphics::new(
            Mat::ID,
            Rect {
                l: 0.,
                t: 0.,
                r: 200.,
                b: 200.,
            },
        );
        let stencil = dictionary! {"ImageMask" => true, "BitsPerComponent" => 1};
        assert!(state.dark_stencil(&stencil));
        for invalid in [
            dictionary! {"BitsPerComponent" => 1},
            dictionary! {"ImageMask" => true, "BitsPerComponent" => 8},
            dictionary! {"ImageMask" => true, "BitsPerComponent" => 1, "SMask" => "Other"},
            dictionary! {"ImageMask" => true, "BitsPerComponent" => 1, "ColorSpace" => "DeviceGray"},
        ] {
            assert!(!state.dark_stencil(&invalid));
        }
        state.fill_ink = Some(visibility::NativeInk::Gray([1f64.to_bits()]));
        assert!(!state.dark_stencil(&stencil));
        state.fill_ink = Some(visibility::NativeInk::Rgb([0; 3]));
        state.panel_state_safe = false;
        assert!(!state.dark_stencil(&stencil));
    }
    #[test]
    fn image_overpaint_retires_only_touched_prior_insulation_tiles() {
        let mut pdf = Pdf::with_version("1.6");
        let pattern = pdf.add_object(Stream::new(
            dictionary! {
                "PatternType"=>1, "PaintType"=>1, "TilingType"=>1,
                "BBox"=>vec![0.into(),0.into(),100.into(),100.into()],
                "XStep"=>100, "YStep"=>100, "Resources"=>dictionary!{}
            },
            b"0 G 1 w 0 100 m 18 80 l 9 20 l 25 0 l 41 20 l 32 80 l 50 100 l 68 80 l 59 20 l 75 0 l 91 20 l 82 80 l 100 100 l S".to_vec(),
        ));
        let image = pdf.add_object(Stream::new(
            dictionary! {
                "Type"=>"XObject", "Subtype"=>"Image", "Width"=>1, "Height"=>1,
                "BitsPerComponent"=>8, "ColorSpace"=>"DeviceGray"
            },
            vec![255],
        ));
        let resources = dictionary! {
            "Pattern"=>dictionary!{"Bat"=>pattern},
            "XObject"=>dictionary!{"Patch"=>image},
            "ExtGState"=>dictionary!{"Clear"=>dictionary!{"ca"=>0}}
        };
        let paint = "/Pattern cs /Bat scn 20 40 60 8 re f 20 60 60 8 re f";
        let hit = "q 8 0 0 16 45 36 cm /Patch Do Q";
        for (before, after, remaining) in [
            (hit, "", 2),
            ("", hit, 1),
            ("", "q 5 0 0 8 80 40 cm /Patch Do Q", 2),
            ("", "q 90 90 10 10 re W n 8 0 0 16 45 36 cm /Patch Do Q", 2),
            ("", "q /Clear gs 8 0 0 16 45 36 cm /Patch Do Q", 2),
        ] {
            let content = format!("{before} {paint} {after}");
            let doc = read(&bytes(&content, 0, resources.clone(), pdf.clone())).unwrap();
            let tiles = &doc.pages[0].material_tiles;
            assert_eq!(tiles.len(), remaining, "{content}");
            assert!(tiles.iter().any(|t| t.outline[0].y == 160.));
        }
    }
    fn patterned_pdf(content: &str, rotate: i64) -> Document {
        let mut pdf = Pdf::with_version("1.6");
        let pattern = pdf.add_object(Stream::new(
            dictionary! {
                "PatternType"=>1, "PaintType"=>1, "TilingType"=>1,
                "BBox"=>vec![0.into(),0.into(),100.into(),100.into()],
                "XStep"=>100, "YStep"=>100, "Resources"=>dictionary!{}
            },
            b"0 G 1 w 0 100 m 18 80 l 9 20 l 25 0 l 41 20 l 32 80 l 50 100 l 68 80 l 59 20 l 75 0 l 91 20 l 82 80 l 100 100 l S".to_vec(),
        ));
        let resources = dictionary! {
            "Pattern"=>dictionary!{"Bat"=>pattern},
            "ExtGState"=>dictionary!{"Clear"=>dictionary!{"ca"=>0}},
        };
        read(&bytes(content, rotate, resources, pdf)).unwrap()
    }

    const TILING_RECTANGLE: &str = "20 40 60 8 re";
    const TILING_SUBDIVIDED: &str =
        "20 40 m 50 40 l 80 40 l 80 44 l 80 48 l 45 48 l 20 48 l 20 42 l h";

    #[test]
    fn subdivided_pattern_sides_keep_the_same_four_corners() {
        fn tile(content: &str, rotate: i64) -> MaterialTile {
            let mut page = patterned_pdf(content, rotate).pages.remove(0);
            assert_eq!(page.material_tiles.len(), 1, "{content}; {rotate}");
            page.material_tiles.remove(0)
        }
        let implicit_cap = "20 40 m 80 40 l 80 44 l 80 48 l 20 48 l 20 44 l";
        let single_station = "20 40 m 80 40 l 80 44 l 80 48 l 20 48 l";
        for angle in [0, 90, 180, 270] {
            for transform in ["", "0.8 0.6 -0.6 0.8 38 7 cm"] {
                let base = tile(
                    &format!("q {transform} /Pattern cs /Bat scn {TILING_RECTANGLE} f Q"),
                    angle,
                );
                for path in [TILING_SUBDIVIDED, implicit_cap, single_station] {
                    let split = tile(
                        &format!("q {transform} /Pattern cs /Bat scn {path} f* Q"),
                        angle,
                    );
                    assert_eq!(split.outline, base.outline);
                    assert_eq!(split.origin, base.origin);
                    assert_eq!(split.repeat, base.repeat);
                    assert_eq!(split.across, base.across);
                    assert_eq!(split.strokes, base.strokes);
                }
            }
        }
    }

    #[test]
    fn subdivided_pattern_rejects_notches_reversals_and_clipping() {
        for contour in [
            "20 40 m 80 40 l 80 48 l 50 48 l 50 47 l 40 47 l 40 48 l 20 48 l h",
            "20 40 m 50 40 l 40 40 l 80 40 l 80 48 l 20 48 l h",
            "20 40 m 50 40 l 50 40 l 80 40 l 80 48 l 20 48 l h",
            "20 40 m 50 40 l 80 40 l 80 44 l 80 48 l 20 48 l h 30 42 3 2 re",
            "20 40 m 50 40 l 80 40 l 81 41 81 47 80 48 c 20 48 l h",
        ] {
            let pdf = patterned_pdf(&format!("/Pattern cs /Bat scn {contour} f*"), 0);
            assert!(pdf.pages[0].material_tiles.is_empty(), "{contour}");
        }
        let clipped = patterned_pdf(
            &format!("q 30 36 60 20 re W n /Pattern cs /Bat scn {TILING_SUBDIVIDED} f Q"),
            0,
        );
        assert!(clipped.pages[0].material_tiles.is_empty());
    }

    #[test]
    fn only_visible_subdivided_pattern_evidence_survives_later_occlusion() {
        let plain = "1 g 43 38 4 14 re f";
        let mask = "43 38 m 45 38 l 47 38 l 47 52 l 45 52 l 43 52 l h";
        let triangle = "1 g 43 38 m 47 38 l 45 52 l h f";
        let legacy_triangle = "1 g 43 62 m 47 62 l 45 76 l h f";
        let stroke = "1 G 1 w 45 38 m 45 52 l S";
        let paint = format!("q /Pattern cs /Bat scn {TILING_SUBDIVIDED} f* 20 64 60 8 re f Q");
        for (before, after, retained) in [
            (triangle.to_owned(), String::new(), 2),
            (String::new(), plain.to_owned(), 1),
            (String::new(), format!("1 g {mask} f*"), 1),
            (String::new(), triangle.to_owned(), 1),
            (String::new(), stroke.to_owned(), 1),
            (String::new(), legacy_triangle.to_owned(), 2),
            (String::new(), format!("q /Clear gs {triangle} Q"), 2),
            (
                String::new(),
                format!("q 44 39 2 10 re W n {triangle} Q"),
                1,
            ),
            (
                String::new(),
                format!("q 90 90 10 10 re W n {triangle} Q"),
                2,
            ),
            (String::new(), "1 g 80 38 4 14 re f".to_owned(), 2),
        ] {
            let content = format!("{before} {paint} {after}");
            let pdf = patterned_pdf(&content, 0);
            let tiles = &pdf.pages[0].material_tiles;
            assert_eq!(tiles.len(), retained, "{content}");
            assert!(tiles.iter().any(|t| t.outline[0].y == 156.));
        }
        let prior = format!("/Pattern cs /Bat scn {TILING_RECTANGLE} f {TILING_SUBDIVIDED} f*");
        let pdf = patterned_pdf(&prior, 0);
        let tiles = &pdf.pages[0].material_tiles;
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].id, "pdf:p1:path:1:subpath:1:material");
    }

    #[test]
    fn crop_roundoff_preserves_only_the_visible_orthogonal_fill() {
        for (edge, expected) in [("19.9996", true), ("19.9", false)] {
            let content = format!(
                "q 20 40 70 50 re W n 0 g {edge} 41 m 80 41 l 80 45 l 25 45 l 25 84 l 80 84 l 80 88 l {edge} 88 l h f Q"
            );
            let doc = simple(&content, 0);
            let ps = &doc.pages[0].primitives;
            assert_eq!(ps.len(), usize::from(expected));
            if expected {
                let Shape::Polyline {
                    points,
                    filled: true,
                    ..
                } = &ps[0].shape
                else {
                    panic!()
                };
                assert!(points.iter().all(|p| p.x >= 10.));
                assert_eq!(points.iter().filter(|p| p.x == 10.).count(), 2);
            }
        }
    }

    #[test]
    fn only_visible_paint_and_finite_clipped_line_are_ingested() {
        let d = simple(
            "11 21 m 90 21 l n 1 G 20 30 m 40 30 l S q 0 G 20 40 20 30 re W n 10 45 m 70 45 l S Q 0.5 g 20 80 2 12 re f",
            0,
        );
        let ps = &d.pages[0].primitives;
        assert_eq!(ps.len(), 2);
        let Shape::Line { start, end } = ps[0].shape else {
            panic!()
        };
        assert_eq!(start, Point::new(10., 175.));
        assert_eq!(end, Point::new(30., 175.));
        assert!(matches!(
            &ps[1].shape,
            Shape::Polyline {
                filled: true,
                closed: true,
                ..
            }
        ));
        assert_eq!(d.pages[0].units_to_mm, None);
    }
    #[test]
    fn inherited_media_box_and_quarter_turn_rotate_both_geometry_and_size() {
        let d = simple("10 20 m 110 220 l S", 90);
        let p = &d.pages[0];
        assert_eq!((p.width, p.height), (200., 100.));
        let Shape::Line { start, end } = p.primitives[0].shape else {
            panic!()
        };
        assert_eq!(start, Point::new(0., 0.));
        assert_eq!(end, Point::new(200., 100.));
    }
    #[test]
    fn repeated_form_instances_get_local_matrix_clip_and_distinct_provenance() {
        let mut d = Pdf::with_version("1.5");
        let object=d.add_object(Stream::new(dictionary!{"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),10.into(),10.into()],
            "Matrix"=>vec![1.into(),0.into(),0.into(),1.into(),20.into(),40.into()]},b"0 0 m 20 0 l S".to_vec()));
        let d = read(&bytes(
            "/Fm Do q 1 0 0 1 30 0 cm /Fm Do Q",
            0,
            dictionary! {"XObject"=>dictionary!{"Fm"=>object}},
            d,
        ))
        .unwrap();
        let p = &d.pages[0].primitives;
        assert_eq!(p.len(), 2);
        assert_ne!(p[0].id, p[1].id);
        let Shape::Line { start: a, end: b } = p[0].shape else {
            panic!()
        };
        let Shape::Line { start: c, end: d } = p[1].shape else {
            panic!()
        };
        assert_eq!((a, b), (Point::new(10., 180.), Point::new(20., 180.)));
        assert_eq!((c, d), (Point::new(40., 180.), Point::new(50., 180.)));
    }
    #[test]
    fn circular_cubic_is_signed_arc_and_affine_ellipse_is_not() {
        let curve = "60 50 m 60 55.52285 55.52285 60 50 60 c S";
        let d = simple(curve, 0);
        let Shape::Arc {
            center,
            radius,
            sweep,
            ..
        } = d.pages[0].primitives[0].shape
        else {
            panic!()
        };
        assert!(center.distance(Point::new(40., 170.)) < 0.04);
        assert!((radius - 10.).abs() < 0.04);
        assert!((sweep + PI / 2.).abs() < 0.005);
        let e = simple(&format!("q 1.5 0 0 1 0 0 cm {curve} Q"), 0);
        assert!(matches!(
            e.pages[0].primitives[0].shape,
            Shape::Polyline { filled: false, .. }
        ));
    }
    #[test]
    fn holes_and_zero_alpha_are_not_positive_solid_observations() {
        let r = dictionary! {"ExtGState"=>dictionary!{"Invisible"=>dictionary!{"ca"=>0.0}}};
        let d = read(&bytes(
            "20 30 30 30 re 25 35 10 10 re f* q /Invisible gs 60 70 4 20 re f Q",
            0,
            r,
            Pdf::with_version("1.5"),
        ))
        .unwrap();
        assert!(d.pages[0].primitives.is_empty());
        assert!(d.warnings.iter().any(|x| x.contains("compound")));
    }
    #[test]
    fn image_routing_uses_real_intersection_for_tilted_form_clips() {
        let crop = Rect {
            l: 0.,
            t: 0.,
            r: 100.,
            b: 100.,
        };
        let mut g = Graphics::new(Mat::ID, crop);
        let p = Point::new;
        assert!(g.clip_to_polygon(&[p(10., 0.), p(100., 10.), p(90., 100.), p(0., 90.)]));
        let r = g
            .clipped_image(&rect_path(Mat::ID, [-15., -15., 130., 130.]))
            .unwrap();
        assert!(
            [r.l, r.t, r.r - 100., r.b - 100.]
                .into_iter()
                .all(|x| x.abs() < 1e-7)
        );
        assert!(
            g.clipped_image(&rect_path(Mat::ID, [0., 0., 5., 5.]))
                .is_none()
        );
        let r = g
            .clipped_image(&rect_path(Mat::ID, [0., 0., 15., 5.]))
            .unwrap();
        assert!((r.l - (10. - 5. / 9.)).abs() < 1e-7 && (r.r - 15.).abs() < 1e-7);
    }
    #[test]
    fn clips_strokes_to_a_convex_triangle_and_restores_the_outer_state() {
        let d = simple(
            "q 20 30 m 40 30 l 20 50 l h W n 10 40 m 60 40 l S Q 10 40 m 60 40 l S",
            0,
        );
        let p = &d.pages[0].primitives;
        assert_eq!(p.len(), 2);
        let Shape::Line { start, end } = p[0].shape else {
            panic!()
        };
        assert!(start.distance(Point::new(10., 180.)) < 1e-7);
        assert!(end.distance(Point::new(20., 180.)) < 1e-7);
        let Shape::Line { start, end } = p[1].shape else {
            panic!()
        };
        assert!(start.distance(end) > 49.);
    }
    #[test]
    fn positioned_glyphs_form_one_run_with_a_raised_exponent_but_not_an_adjacent_line() {
        let r = dictionary! {"Font"=>dictionary!{"F"=>dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"}}};
        let d=read(&bytes("BT /F 10 Tf 1 0 0 1 20 60 Tm (3) Tj 1 0 0 1 27 60 Tm (m) Tj /F 6 Tf 1 0 0 1 33 64 Tm (2) Tj /F 10 Tf 1 0 0 1 20 40 Tm (Next) Tj ET",0,r,Pdf::with_version("1.5"))).unwrap();
        let p = &d.pages[0].primitives;
        assert_eq!(p.len(), 2);
        let Shape::Text { value, .. } = &p[0].shape else {
            panic!()
        };
        assert_eq!(value, "3 m²");
        assert_eq!(p[0].id.matches(',').count(), 2);
    }
}
