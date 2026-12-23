//! A Separation is not a gray ramp. Read a bounded, one-dimensional sampled
//! tint transform into an explicit RGB alternate, retaining the result only
//! as contrast evidence for opaque triangular stock. Keep this independent
//! from device ink, patterns and other placement paint budgets.
use super::{
    DOC_BUDGET, Dictionary, Graphics, HashMap, Object, Pdf, Point, Primitive, Rc, Rect, Shape,
    Subpath, Warnings, convex_paint_bounds, finite, numbers, obj,
    strokes::Device,
    visibility::{self, ExactFootprint, NativeInk, VisibleFills},
};
use flate2::{Decompress, FlushDecompress, Status};

const MAX_TABLES: usize = 64;
const MAX_SAMPLES: usize = 4096;
const MARK: &str = ":opt:sampled-rgb:";

fn stock_triangle(points: &[Point]) -> bool {
    let (a, b, c) = match points {
        [a, b, c] => (*a, *b, *c),
        [a, b, c, close] if a == close => (*a, *b, *c),
        _ => return false,
    };
    let [x, y, z] = [a.distance(b), b.distance(c), c.distance(a)];
    let scale = x.max(y).max(z);
    points.iter().copied().all(finite)
        && x.min(y).min(z) >= 1.
        && (b - a).cross(c - a).abs() > (scale * scale * 64. * f64::EPSILON).max(1e-12)
}

fn parse_ink(id: &str) -> Option<NativeInk> {
    let (prefix, color) = id.split_once(MARK)?;
    let (page, path) = prefix.strip_prefix("pdf:p")?.split_once(":path:")?;
    let path = path.strip_suffix(":subpath:1")?;
    let number = |v: &str| {
        !v.starts_with('0') && v.bytes().all(|b| b.is_ascii_digit()) && v.parse::<u32>().is_ok()
    };
    if !number(page)
        || !number(path)
        || color.len() != 48
        || !color
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    let mut rgb = [0; 3];
    for (i, value) in rgb.iter_mut().enumerate() {
        *value = u64::from_str_radix(&color[16 * i..16 * (i + 1)], 16).ok()?;
        let c = f64::from_bits(*value);
        if c.is_sign_negative() || !(0.0..=1.).contains(&c) {
            return None;
        }
    }
    Some(NativeInk::Rgb(rgb))
}

/// Validates the receipt syntax and geometry. The caller must also require
/// native PDF provenance and a surviving polygon paint receipt on this page.
pub(crate) fn valid_sampled_triangle(p: &Primitive) -> bool {
    p.stroke_width.is_none()
        && parse_ink(&p.id).is_some_and(NativeInk::dark_tint)
        && matches!(&p.shape, Shape::Polyline { points, closed: true, filled: true }
            if stock_triangle(points))
}

struct Table {
    samples: Vec<u8>,
    encode: [f64; 2],
}

fn interval<const N: usize>(d: &Dictionary, key: &[u8]) -> Option<[f64; N]> {
    numbers(d.get(key).ok()?.as_array().ok()?)
}

impl Table {
    fn read(doc: &Pdf, alias: &Object, decoded: &mut usize) -> Option<Self> {
        let [family, colorant, alternate, function] = alias.as_array().ok()?.as_slice() else {
            return None;
        };
        if family.as_name().ok()? != b"Separation"
            || matches!(colorant.as_name().ok()?, b"None" | b"All" | b"")
        {
            return None;
        }
        let alternate = obj(doc, alternate)?;
        if alternate.as_name().ok() != Some(b"DeviceRGB") {
            let [kind, profile] = alternate.as_array().ok()?.as_slice() else {
                return None;
            };
            let stream = obj(doc, profile)?.as_stream().ok()?;
            if kind.as_name().ok()? != b"ICCBased"
                || stream.dict.has(b"F")
                || DOC_BUDGET.saturating_sub(*decoded) < 128
            {
                return None;
            }
            *decoded += 128;
            if !visibility::stock_srgb(stream) {
                return None;
            }
        }

        let stream = obj(doc, function)?.as_stream().ok()?;
        let d = &stream.dict;
        let rgb = [0., 1., 0., 1., 0., 1.];
        if d.get(b"FunctionType").ok()?.as_i64().ok()? != 0
            || d.get(b"BitsPerSample").ok()?.as_i64().ok()? != 8
            || (d.has(b"Order") && d.get(b"Order").ok()?.as_i64().ok()? != 1)
            || interval(d, b"Domain")? != [0., 1.]
            || interval(d, b"Range")? != rgb
            || (d.has(b"Decode") && interval(d, b"Decode")? != rgb)
            || d.has(b"DecodeParms")
            || d.has(b"F")
            || d.has(b"FFilter")
            || stream.content.len() > 4 * MAX_SAMPLES
        {
            return None;
        }
        let [size] = d.get(b"Size").ok()?.as_array().ok()?.as_slice() else {
            return None;
        };
        let count = usize::try_from(size.as_i64().ok()?).ok()?;
        if !(2..=MAX_SAMPLES).contains(&count) {
            return None;
        }
        let last = (count - 1) as f64;
        let encode = if d.has(b"Encode") {
            interval(d, b"Encode")?
        } else {
            [0., last]
        };
        if !encode.iter().all(|x| (0.0..=last).contains(x)) {
            return None;
        }

        // One extra byte distinguishes exact streams from excess expansion.
        // Require a complete zlib stream, not a plausible-looking prefix.
        let n = 3 * count;
        if DOC_BUDGET.saturating_sub(*decoded) < n + 1 {
            return None;
        }
        *decoded += n + 1;
        let samples = if !d.has(b"Filter") {
            if stream.content.len() != n {
                return None;
            }
            stream.content.clone()
        } else {
            if d.get(b"Filter").ok()?.as_name().ok()? != b"FlateDecode" {
                return None;
            }
            let mut out = vec![0; n + 1];
            let mut zlib = Decompress::new(true);
            if zlib
                .decompress(&stream.content, &mut out, FlushDecompress::Finish)
                .ok()?
                != Status::StreamEnd
                || zlib.total_out() != n as u64
                || zlib.total_in() != stream.content.len() as u64
            {
                return None;
            }
            out.truncate(n);
            out
        };
        Some(Self { samples, encode })
    }

    fn sample(&self, tint: f64) -> Option<NativeInk> {
        if !(0.0..=1.).contains(&tint) {
            return None;
        }
        let [a, b] = self.encode;
        let last = self.samples.len() / 3 - 1;
        let index = (a + tint * (b - a)).clamp(0., last as f64);
        let left = index.floor() as usize;
        let right = (left + 1).min(last);
        let rgb = [0, 1, 2].map(|i| {
            let lo = f64::from(self.samples[3 * left + i]);
            let hi = f64::from(self.samples[3 * right + i]);
            ((lo + (index - left as f64) * (hi - lo)) / 255.).to_bits()
        });
        Some(NativeInk::Rgb(rgb))
    }
}

#[derive(Clone, Default)]
pub(super) struct Color {
    table: Option<Rc<Table>>,
    ink: Option<NativeInk>,
}

impl Color {
    pub(super) fn resolved(&self) -> bool {
        self.ink.is_some()
    }

    pub(super) fn select(&mut self, args: &[Object]) {
        self.ink = self
            .table
            .as_ref()
            .and_then(|t| t.sample(numbers::<1>(args)?[0]));
    }
}

pub(super) struct Inventory {
    page: Rect,
    tables: HashMap<usize, Option<Rc<Table>>>,
    visible: Option<VisibleFills<(String, NativeInk)>>,
}

fn safe(g: &Graphics) -> bool {
    g.panel_state_safe
        && g.panel_intent
        && !g.panel_overprint
        && !g.masked
        && !g.finish_clip_unsafe
        && g.uncertain_clip.is_none()
}

/// PDF real operands and translations arrive as f32 values. The same decimal
/// endpoint expressed as a sum on one side of a joint and directly on the
/// other can differ by one representable step. Never widen a receipt or
/// ignore a contained mark, a pale stroke, or a gap.
fn edge_roundoff(wall: &[Point; 4], cover: Rect) -> bool {
    fn touches(a: f64, b: f64, c: f64, d: f64) -> bool {
        let (lo, hi) = if a < c && b < d {
            (c, b)
        } else if c < a && d < b {
            (a, d)
        } else {
            return false;
        };
        let magnitude = lo.abs().max(hi.abs()) as f32;
        let step = f64::from(magnitude.next_up() - magnitude);
        hi > lo && hi - lo <= step.min(1e-4)
    }
    // These four corners come from convex_paint_bounds, always in page axes.
    touches(wall[0].x, wall[2].x, cover.l, cover.r)
        || touches(wall[0].y, wall[2].y, cover.t, cover.b)
}

impl Inventory {
    pub(super) fn new(page: Rect) -> Self {
        Self {
            page,
            tables: HashMap::new(),
            visible: None,
        }
    }
    pub(super) fn space(
        &mut self,
        doc: &Pdf,
        res: Option<&Dictionary>,
        alias: Option<&Object>,
        decoded: &mut usize,
    ) -> Color {
        let Some(alias) = alias else {
            return Color::default();
        };
        if Device::native(doc, res, b"DeviceRGB").is_none() {
            return Color::default();
        }
        // Resolved aliases are borrowed from the PDF throughout this page.
        let key = alias as *const _ as usize;
        if self.tables.len() >= MAX_TABLES && !self.tables.contains_key(&key) {
            return Color::default();
        }
        let table = self
            .tables
            .entry(key)
            .or_insert_with(|| Table::read(doc, alias, decoded).map(Rc::new))
            .clone();
        // Separation spaces initialize at full tint.
        let ink = table.as_ref().and_then(|t| t.sample(1.));
        Color { table, ink }
    }

    pub(super) fn cover(&mut self, bounds: Option<Rect>) {
        if let Some(v) = &mut self.visible {
            v.unknown(bounds);
        }
    }

    pub(super) fn text(&mut self, g: &Graphics, known_font: bool) {
        if self.visible.is_none() || g.tr == 3 {
            return;
        }
        // White or unknown glyphs can erase a band. No text is ever stock.
        if !known_font
            || g.tr != 0
            || !safe(g)
            || !(g.stock_dark || g.spot_fill.ink.is_some_and(NativeInk::dark_tint))
        {
            self.cover(g.clip.or(g.uncertain_clip));
        }
    }

    pub(super) fn paint(
        &mut self,
        subs: &[Subpath],
        g: &Graphics,
        fill: bool,
        stroke: bool,
        even_odd: bool,
    ) {
        let Some(v) = &mut self.visible else { return };
        if fill && (g.fill_alpha != 0. || !safe(g)) {
            // The same opaque ink at adjoining triangle edges preserves the
            // stock colour. Other paint must pass the exact overlap test.
            let same = if !stroke && safe(g) && g.fill_alpha == 1. {
                g.spot_fill.ink
            } else {
                None
            };
            let contact = match subs {
                [sub] if same.is_some_and(NativeInk::panel_outline) => {
                    visibility::triangle(sub).and_then(|points| Rect::points(&points))
                }
                _ => None,
            };
            v.paint_clipped_where(subs, g, even_odd, |(_, ink), corners, _| {
                Some(*ink) != same && !contact.is_some_and(|r| edge_roundoff(corners, r))
            });
        }
        if stroke
            && (g.stroke_alpha != 0. || !safe(g))
            && !(safe(g)
                && (g.panel_outline || g.spot_pen.ink.is_some_and(NativeInk::panel_outline)))
        {
            v.white_stroke(subs, g);
        }
    }

    pub(super) fn observe(&mut self, id: &str, g: &Graphics, sub: &Subpath) -> Option<String> {
        let ink = g.spot_fill.ink?;
        let NativeInk::Rgb([r, green, b]) = ink else {
            return None;
        };
        if !safe(g) || g.fill_alpha != 1. || !ink.dark_tint() {
            return None;
        }
        let points = visibility::triangle(sub)?;
        if !stock_triangle(&points) || !g.contains_subpath(sub, true) {
            return None;
        }
        let bounds = convex_paint_bounds(sub)?;
        let id = format!("{id}{MARK}{r:016x}{green:016x}{b:016x}");
        let v = self
            .visible
            .get_or_insert_with(|| VisibleFills::new(self.page));
        v.add_footprint(
            (id.clone(), ink),
            bounds,
            Some(ExactFootprint::Triangle(points)),
        );
        Some(id)
    }

    pub(super) fn finish(
        self,
        items: &mut Vec<Primitive>,
        ids: &mut Vec<String>,
        warnings: &mut Warnings,
    ) {
        let Some(v) = self.visible else { return };
        if v.exhausted() {
            warnings
                .add("PDF sampled tint visibility budget exhausted; sampled triangles withheld");
        }
        let visible = v.into_sorted_ids(|(id, _)| id);
        // Drop hidden triangles before any downstream geometric analysis.
        // Retain source order and never assign type by a user-supplied layer.
        items.retain(|p| !p.id.contains(MARK) || visible.binary_search(&p.id).is_ok());
        if !visible.is_empty() {
            ids.extend(visible);
            ids.sort_unstable();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use lopdf::{Stream, dictionary};
    use std::io::Write;

    fn space(raw: &[u8], truncate: bool, size: i64) -> Object {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(raw).unwrap();
        let mut compressed = encoder.finish().unwrap();
        if truncate {
            compressed.pop();
        }
        let table = Stream::new(
            dictionary! {
                "FunctionType"=>0, "BitsPerSample"=>8,
                "Domain"=>vec![0.into(), 1.into()],
                "Range"=>vec![0.into(), 1.into(), 0.into(), 1.into(), 0.into(), 1.into()],
                "Size"=>vec![size.into()], "Encode"=>vec![1.into(), 0.into()],
                "Filter"=>"FlateDecode",
            },
            compressed,
        );
        Object::Array(vec![
            "Separation".into(),
            "Ink".into(),
            "DeviceRGB".into(),
            Object::Stream(table),
        ])
    }

    #[test]
    fn sampled_spot_receipt_checks_ink_geometry_and_origin() {
        let id = format!(
            "pdf:p12:path:21:subpath:1{MARK}{}",
            "3fc0000000000000".repeat(3)
        );
        let mut p = Primitive {
            id: id.clone(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Polyline {
                points: vec![Point::new(0., 0.), Point::new(2., 0.), Point::new(2., 4.)],
                closed: true,
                filled: true,
            },
        };
        assert!(valid_sampled_triangle(&p));
        for bad in [
            id.replace("p12", "p0"),
            id.replace("path:21", "path:01"),
            id.replace("subpath:1", "subpath:2"),
            id.replace("3fc0", "3FC0"),
            id.replace("3fc0", "3ff0"),
            id.replace("3fc0", "7ff8"),
            id.replace("3fc0", "bfc0"),
            id.replace("3fc0", "123"),
            format!("{id}0"),
        ] {
            p.id = bad;
            assert!(!valid_sampled_triangle(&p), "{}", p.id);
        }
        p.id = id;
        if let Shape::Polyline { points, .. } = &mut p.shape {
            points[2] = Point::new(4., 0.);
        }
        assert!(!valid_sampled_triangle(&p));
    }

    #[test]
    fn sampled_spot_interpolates_reversed_encode_and_bounds_expansion() {
        let d = Pdf::with_version("1.7");
        let raw = [255, 255, 255, 0, 0, 0];
        let table = Table::read(&d, &space(&raw, false, 2), &mut 0).unwrap();
        assert!(table.sample(0.).unwrap().dark_tint());
        assert!(!table.sample(1.).unwrap().dark_tint());
        assert!(matches!(table.sample(0.5), Some(NativeInk::Rgb(v)) if v == [0.5f64.to_bits(); 3]));
        assert!(table.sample(-0.1).is_none());
        for input in [
            space(&raw, true, 2),
            space(&raw[..5], false, 2),
            space(&[0; 32768], false, 2),
            space(&raw, false, i64::MAX),
        ] {
            assert!(Table::read(&d, &input, &mut 0).is_none());
        }
        assert!(Table::read(&d, &space(&raw, false, 2), &mut (DOC_BUDGET - 1)).is_none());
    }
}
