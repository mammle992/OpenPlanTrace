//! Interpret visible straight strokes in a bounded coloured PDF tiling pattern.
use super::visibility::VisibleFills;
use super::{
    Content, Dictionary, MAX_ITEMS, Mat, Pdf, Point, Rect, Subpath, dict, num, numbers, obj,
    resource,
};
use crate::placement::insulation::{MAX_STROKES, MaterialTile, batting, rectangle};
use lopdf::Object;

const MAX_SUBDIVIDED_TILES: usize = 4096;
const MAX_SUBDIVIDED_STROKES: usize = 65_536;
const SUBDIVIDED_OVERLAP_WORK: usize = 250_000;

pub(super) struct Cell {
    pub origin: Point,
    pub repeat: Point,
    pub across: Point,
    pub strokes: Vec<[Point; 2]>,
}

pub(super) fn paint_rectangle(subs: &[Subpath]) -> Option<[Point; 4]> {
    let [sub] = subs else { return None };
    if sub.curves != 0 {
        return None;
    }
    let outline = match sub.ps.as_slice() {
        [a, b, c, d] => [*a, *b, *c, *d],
        [a, b, c, d, end] if a.distance(*end) <= 1e-7 => [*a, *b, *c, *d],
        _ => return None,
    };
    rectangle(&outline).then_some(outline)
}

/// Track only newly admitted subdivision proofs through the wider paint ledger.
pub(super) struct NormalizedTileVisibility {
    page: Rect,
    tiles: Vec<MaterialTile>,
    strokes: usize,
    overlap_work: usize,
    visible: Option<VisibleFills<usize>>,
}

impl NormalizedTileVisibility {
    pub(super) fn new(page: Rect) -> Self {
        Self {
            page,
            tiles: Vec::new(),
            strokes: 0,
            overlap_work: SUBDIVIDED_OVERLAP_WORK,
            visible: None,
        }
    }

    pub(super) fn active(&mut self) -> Option<&mut VisibleFills<usize>> {
        self.visible.as_mut()
    }

    pub(super) fn can_add(
        &mut self,
        outline: &[Point; 4],
        strokes: usize,
        legacy: &[MaterialTile],
    ) -> bool {
        self.overlap_work = self.overlap_work.saturating_sub(legacy.len() + 1);
        self.overlap_work > 0
            && self.tiles.len() < MAX_SUBDIVIDED_TILES
            && self.strokes + strokes <= MAX_SUBDIVIDED_STROKES
            && self
                .visible
                .as_ref()
                .is_none_or(|visibility| !visibility.exhausted())
            && !legacy.iter().any(|old| overlaps(outline, &old.outline))
    }

    pub(super) fn add(&mut self, tile: MaterialTile) {
        let page = self.page;
        self.visible
            .get_or_insert_with(|| VisibleFills::new(page))
            .add(self.tiles.len(), tile.outline);
        self.strokes += tile.strokes.len();
        self.tiles.push(tile);
    }

    pub(super) fn finish(self, legacy: &mut Vec<MaterialTile>) {
        let Some(visible) = self.visible else { return };
        let retained = visible.ids();
        if retained.is_empty() {
            return;
        }
        // Optional evidence must fit the existing material contract without
        // reducing the legacy inventory's budget or changing its ordering.
        let stroke_count: usize = legacy.iter().map(|tile| tile.strokes.len()).sum::<usize>()
            + retained
                .iter()
                .map(|&i| self.tiles[i].strokes.len())
                .sum::<usize>();
        if legacy.len() + retained.len() > 16_384 || stroke_count > MAX_ITEMS {
            return;
        }
        let mut ids = retained.into_iter().peekable();
        for (i, tile) in self.tiles.into_iter().enumerate() {
            if ids.peek() == Some(&i) {
                ids.next();
                legacy.push(tile);
            }
        }
    }
}

/// A tiling footprint can contain intermediate straight stations on its sides.
/// Keep their original corners and winding. Solid placement evidence continues
/// to use `paint_rectangle` and its existing source shape requirement.
pub(super) fn tile_footprint_rectangle(subs: &[Subpath]) -> Option<[Point; 4]> {
    if let Some(outline) = paint_rectangle(subs) {
        return Some(outline);
    }
    let [sub] = subs else { return None };
    let mut points = sub.ps.as_slice();
    if sub.curves != 0 || !(5..=65).contains(&points.len()) {
        return None;
    }
    if points.first() == points.last() {
        points = &points[..points.len() - 1];
    }
    if !(5..=64).contains(&points.len()) || points.iter().any(|p| !p.finite()) {
        return None;
    }
    let scale = points
        .iter()
        .map(|p| p.x.abs().max(p.y.abs()))
        .fold(1., f64::max);
    let roundoff = 16. * f64::EPSILON * scale;
    let mut corners = [0; 4];
    let mut count = 0;
    let n = points.len();
    for (i, &p) in points.iter().enumerate() {
        let u = p - points[(i + n - 1) % n];
        let v = points[(i + 1) % n] - p;
        let (a, b) = (u.norm(), v.norm());
        if !a.is_finite() || !b.is_finite() || a.min(b) <= roundoff {
            return None;
        }
        if u.cross(v).abs() <= roundoff * (a + b) {
            if u.dot(v) <= 0. {
                return None;
            }
        } else {
            *corners.get_mut(count)? = i;
            count += 1;
        }
    }
    let outline = corners.map(|i| points[i]);
    if count != 4 || !rectangle(&outline) {
        return None;
    }
    // Check each original side against its retained endpoints. A sequence of
    // short slanted segments cannot accumulate into a different footprint.
    for (a, b) in corners.into_iter().zip(corners.into_iter().cycle().skip(1)) {
        let end = if b <= a { b + n } else { b };
        let axis = (points[b] - points[a]).unit();
        let mut previous = 0.;
        for i in a + 1..end {
            let offset = points[i % n] - points[a];
            let along = offset.dot(axis);
            if offset.cross(axis).abs() > roundoff || along <= previous {
                return None;
            }
            previous = along;
        }
        if previous >= points[a].distance(points[b]) {
            return None;
        }
    }
    Some(outline)
}

pub(super) fn overlaps(a: &[Point; 4], b: &[Point; 4]) -> bool {
    for axis in [a[1] - a[0], a[3] - a[0], b[1] - b[0], b[3] - b[0]] {
        let direction = axis.unit();
        let range = |p: &[Point; 4]| {
            p.iter()
                .map(|q| (*q - a[0]).dot(direction))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), t| {
                    (lo.min(t), hi.max(t))
                })
        };
        let (l, r) = range(a);
        let (s, t) = range(b);
        if r.min(t) - l.max(s) <= 1e-7 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod footprint_tests {
    use super::{Point, Subpath, paint_rectangle, tile_footprint_rectangle};

    #[test]
    fn intermediate_cap_vertices_do_not_change_legacy_solid_shape() {
        let outline = [
            Point::new(1., 2.),
            Point::new(4., 2.),
            Point::new(4., 6.),
            Point::new(1., 6.),
        ];
        let sub = Subpath {
            ps: vec![
                outline[0],
                Point::new(2., 2.),
                outline[1],
                outline[2],
                Point::new(2., 6.),
                outline[3],
            ],
            closed: true,
            ..Default::default()
        };
        assert_eq!(paint_rectangle(std::slice::from_ref(&sub)), None);
        assert_eq!(tile_footprint_rectangle(&[sub]), Some(outline));
    }
}

fn safe_state(doc: &Pdf, res: Option<&Dictionary>, name: &[u8]) -> bool {
    let Some(ext) = resource(doc, res, b"ExtGState", name).and_then(|o| dict(doc, o)) else {
        return false;
    };
    ext.iter().all(|(k, v)| match k.as_slice() {
        b"Type" => v.as_name().ok() == Some(b"ExtGState"),
        b"CA" | b"ca" => num(v) == Some(1.),
        b"BM" => v.as_name().ok() == Some(b"Normal"),
        b"SMask" => v.as_name().ok() == Some(b"None"),
        _ => false,
    })
}

impl Cell {
    pub(super) fn read(
        doc: &Pdf,
        raw: &Object,
        default_space: Mat,
        budget: &mut usize,
    ) -> Option<Self> {
        let stream = obj(doc, raw)?.as_stream().ok()?;
        let d = &stream.dict;
        let get = |key: &[u8]| obj(doc, d.get(key).ok()?);
        if get(b"PatternType")?.as_i64().ok()? != 1
            || get(b"PaintType")?.as_i64().ok()? != 1
            || !matches!(get(b"TilingType")?.as_i64().ok()?, 1..=3)
            || d.has(b"OC")
            || (d.has(b"Filter") && stream.filters().is_err())
        {
            return None;
        }
        let x = num(get(b"XStep")?)?;
        let y = num(get(b"YStep")?)?;
        if x <= 0. || y <= 0. {
            return None;
        }
        let [l, b, r, t] = numbers(get(b"BBox")?.as_array().ok()?)?;
        // Strokes used for proof must lie inside the visible pattern cell.
        let matrix = match get(b"Matrix") {
            Some(m) => Mat(numbers(m.as_array().ok()?)?),
            None => Mat::ID,
        };
        let m = default_space.then(matrix);
        let origin = m.point(Point::new(0., 0.));
        let repeat = m.point(Point::new(x, 0.)) - origin;
        let across = m.point(Point::new(0., y)) - origin;
        if !origin.finite()
            || !repeat.finite()
            || !across.finite()
            || repeat.norm() < 1e-6
            || across.norm() < 1e-6
            || repeat.unit().dot(across.unit()).abs() > 1e-5
        {
            return None;
        }
        let res = get(b"Resources").and_then(|o| o.as_dict().ok());
        let bytes = stream
            .get_plain_content_with_limit((*budget).min(32 * 1024))
            .ok()?;
        *budget = budget.checked_sub(bytes.len())?;
        // Require an explicit, visible pen whose width resolves individual marks.
        let (mut ink, mut pen) = (false, false);
        let mut path = Vec::new();
        let mut strokes = Vec::new();
        let mut states = Vec::new();
        for (i, op) in Content::decode_iter(&bytes).enumerate() {
            if i > 1024 {
                return None;
            }
            let op = op.ok()?;
            let a = &op.operands;
            match op.operator.as_str() {
                "q" if states.len() < 16 => states.push((ink, pen)),
                "Q" => (ink, pen) = states.pop()?,
                "G" => ink = numbers(a).is_some_and(|[v]| (0.0..0.99999).contains(&v)),
                "RG" => {
                    ink = numbers(a).is_some_and(|rgb: [f64; 3]| {
                        rgb.iter().all(|v| (0.0..=1.).contains(v))
                            && rgb.iter().any(|&v| v < 0.99999)
                    })
                }
                "K" => {
                    ink = numbers(a).is_some_and(|cmyk: [f64; 4]| {
                        cmyk.iter().all(|v| (0.0..=1.).contains(v))
                            && cmyk.iter().any(|&v| v > 1e-5)
                    })
                }
                "gs" if a.len() == 1 && safe_state(doc, res, a[0].as_name().ok()?) => {}
                "J" | "j" | "rg" | "g" | "k" => {}
                "w" => pen = numbers(a).is_some_and(|[w]| w > 0. && w <= x.min(y) * 0.25),
                "m" | "l" => {
                    let [px, py] = numbers(a)?;
                    if px < l
                        || px > r
                        || py < b
                        || py > t
                        || path.len() + strokes.len() >= 2 * MAX_STROKES
                    {
                        return None;
                    }
                    let pt = Point::new(px / x, py / y);
                    match op.operator.as_str() {
                        "m" => path.push((pt, false)),
                        _ if !path.is_empty() => path.push((pt, true)),
                        _ => return None,
                    }
                }
                "S" if ink && pen => {
                    for pair in path.windows(2) {
                        if pair[1].1 {
                            strokes.push([pair[0].0, pair[1].0]);
                        }
                    }
                    if strokes.len() > MAX_STROKES {
                        return None;
                    }
                    path.clear();
                }
                _ => return None,
            }
        }
        if !path.is_empty() || !states.is_empty() || !batting(&strokes) {
            return None;
        }
        Some(Self {
            origin,
            repeat,
            across,
            strokes,
        })
    }
}
