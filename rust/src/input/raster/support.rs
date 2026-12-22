//! A composited PDF contains vector paint even over an image. Keep the vector
//! source authoritative in its own footprint and restrict all pixel analysis
//! to the remaining image support. Replay uses the same page-space mask.
use super::{PdfInput, PdfRoute, Point, Primitive, RasterBand, Shape, mask};

/// Verify bounded upright stock after the normal route and dimensions
/// checks. The numeric image coverage ratio cannot establish position.
pub(crate) fn validate_upright_support(
    info: &PdfInput,
    sources: &[Primitive],
    width: f64,
    height: f64,
) -> Result<(), String> {
    if info.route != PdfRoute::Raster || info.analysis_revision != 1 {
        return Err("upright stock requires a raster page".into());
    }
    let (w, h) = (info.render_width, info.render_height);
    if w == 0 || h == 0 || w.max(h) > super::MAX_RENDER_DIMENSION as usize {
        return Err("invalid upright survey dimensions".into());
    }
    if info.bands.is_empty() || info.bands.len() > 64 {
        return Err("invalid upright survey size".into());
    }
    // The normal full-page path needs no second allocation. A stack of
    // restricted image tiles still uses the exact same union as extraction.
    if sources.iter().any(|p| {
        matches!(p.shape, Shape::Image { min, max }
            if min.x <= 0. && min.y <= 0. && max.x >= width && max.y >= height)
    }) {
        return Ok(());
    }
    let pixels = eligible(info, sources, width, height)?;
    let scale = [width / w as f64, height / h as f64];
    if info
        .raster_source_ids
        .iter()
        .any(|id| id.starts_with("raster:trace:return:"))
    {
        // Return extraction checked the entire survey, including the
        // intervening gap. Replay that stronger condition for the trace.
        let partial = pixels.contains(&false).then_some(pixels.as_slice());
        if !survey_supported(partial, w, scale, &info.bands) {
            return Err("short return extends outside the source image".into());
        }
    } else if info
        .bands
        .iter()
        .any(|b| !supported_box(&pixels, w, band_bounds(b, scale)))
    {
        return Err("bounded raster wall extends outside the source image".into());
    }
    Ok(())
}

#[test]
fn moved_image_and_undeclared_void_cannot_supply_returns() {
    let mut info: PdfInput = serde_json::from_value(serde_json::json!({
        "analysisRevision":1,"route":"raster","vectorPrimitiveCount":0,
        "sourceImageIds":["source"],"imageCoverage":0.25,
        "renderWidth":200,"renderHeight":200,"threshold":174,
        "rasterSourceIds":["raster:trace:return:1","raster:trace:return:2"],
        "bands":[]
    }))
    .unwrap();
    let stock = |x| RasterBand {
        face_source_ids: Default::default(),
        start: Point::new(x, 40.),
        end: Point::new(x, 90.),
        thickness: 10.,
        width_pixels: 10.,
        dark_fraction: 1.,
        mean_luma: 20.,
        boundary_coverage: [1.; 2],
        hatch: None,
    };
    let image = |x, y| Primitive {
        id: format!("image {x}"),
        layer: None,
        stroke_width: None,
        layer_category_override: None,
        shape: Shape::Image {
            min: Point::new(x, 20.),
            max: Point::new(y, 120.),
        },
    };
    info.bands = vec![stock(45.), stock(95.)];
    let valid = |i: &PdfInput, images: &[Primitive]| {
        validate_upright_support(i, images, 200., 200.).is_ok()
    };
    assert!(valid(&info, &[image(20., 120.)]));
    assert!(valid(&info, &[image(20., 60.), image(60., 120.)]));
    assert!(!valid(&info, &[image(20., 60.), image(61., 120.)]));
    assert!(!valid(&info, &[image(90., 190.)]));
    info.raster_source_ids.clear();
    assert!(valid(&info, &[image(20., 60.), image(61., 120.)]));
    assert!(!valid(&info, &[image(90., 190.)]));
}

pub(super) fn supported_box(mask: &[bool], width: usize, [x, y, u, v]: [usize; 4]) -> bool {
    x < u
        && y < v
        && u <= width
        && v <= mask.len() / width
        && (y..v).all(|row| !mask[row * width + x..row * width + u].contains(&false))
}

/// A scan may sit in a larger paper rectangle. Require the entire survey,
/// including the interior, the gaps and a margin outside the faces, to be
/// inside image data. A missing tile must never supply a white wall break.
pub(super) fn survey_supported(
    mask: Option<&[bool]>,
    width: usize,
    scale: [f64; 2],
    bands: &[RasterBand],
) -> bool {
    let Some(mask) = mask else { return true };
    if width == 0 || bands.is_empty() || bands.len() > 64 {
        return false;
    }
    let mut low = [usize::MAX; 2];
    let mut high = [0; 2];
    for b in bands {
        for p in [b.start, b.end] {
            for (axis, v) in [p.x, p.y].into_iter().enumerate() {
                let margin = (b.thickness / scale[axis]).max(4.);
                let sample = v / scale[axis];
                if !sample.is_finite() || sample < margin {
                    return false;
                }
                low[axis] = low[axis].min((sample - margin).floor() as usize);
                high[axis] = high[axis].max((sample + margin).ceil() as usize);
            }
        }
    }
    supported_box(mask, width, [low[0], low[1], high[0], high[1]])
}

#[test]
fn page_margin_is_allowed_but_a_hole_between_runs_is_not() {
    let band = |x| RasterBand {
        face_source_ids: Default::default(),
        start: Point::new(x, 22.),
        end: Point::new(x + 2., 65.),
        thickness: 6.,
        width_pixels: 12.,
        dark_fraction: 1.,
        mean_luma: 20.,
        boundary_coverage: [1.; 2],
        hatch: None,
    };
    let bands = [band(20.), band(74.)];
    let mut mask = vec![false; 200 * 200];
    for row in 20..174 {
        mask[row * 200 + 20..row * 200 + 180].fill(true);
    }
    let ok = |m: &[bool]| survey_supported(Some(m), 200, [0.5; 2], &bands);
    assert!(ok(&mask));
    mask[200 * 95 + 99] = false;
    assert!(!ok(&mask));
    mask[200 * 95 + 99] = true;
    mask[200 * 95 + 40] = false;
    assert!(!ok(&mask));
}

/// Authorize the whole measured material body, including its actual faces.
/// A masked region cannot become a synthetic air gap, wall outline or hatch.
pub(super) fn band_bounds(b: &RasterBand, [sx, sy]: [f64; 2]) -> [usize; 4] {
    let vertical = b.start.x == b.end.x;
    let dx = if vertical { b.width_pixels / 2. } else { 0. };
    let dy = if vertical { 0. } else { b.width_pixels / 2. };
    let x = b.start.x.min(b.end.x) / sx;
    let y = b.start.y.min(b.end.y) / sy;
    let u = b.start.x.max(b.end.x) / sx;
    let v = b.start.y.max(b.end.y) / sy;
    // Band endpoints are integral and face coordinates on half-pixels.
    // Undo only the native -> page -> native floating point roundoff.
    [
        (x - dx + 1e-7).floor() as usize,
        (y - dy + 1e-7).floor() as usize,
        (u + dx - 1e-7).ceil() as usize,
        (v + dy - 1e-7).ceil() as usize,
    ]
}

pub(super) fn validate(
    info: &PdfInput,
    sources: &[Primitive],
    width: f64,
    height: f64,
) -> Result<(), String> {
    if info.analysis_revision == 1
        && info
            .raster_source_ids
            .iter()
            .any(|id| id.starts_with("raster:trace:inclined-"))
    {
        let w = info.render_width;
        let h = info.render_height;
        if w.saturating_mul(h) > 9_000_000 {
            return Err("oversized inclined survey".into());
        }
        let pixels = eligible(info, sources, width, height)?;
        let partial = pixels.contains(&false).then_some(pixels.as_slice());
        if !survey_supported(
            partial,
            w,
            [width / w as f64, height / h as f64],
            &info.bands,
        ) {
            return Err("raster survey extends outside the source image".into());
        }
    }
    if info.analysis_revision != 2 {
        return Ok(());
    }
    // A mixed page carrying no bands or patch proofs cannot add raster
    // material. Avoid rebuilding large masks for small logos on such pages.
    let mut has_patch = false;
    info.visit_patches(|_, _| {
        has_patch = true;
        Ok(())
    })?;
    if info.bands.is_empty() && !has_patch {
        return Ok(());
    }
    let pixels = eligible(info, sources, width, height)?;
    let w = info.render_width;
    let scale = [width / w as f64, height / info.render_height as f64];
    // The local band test alone does not cover the opening between two
    // jambs. Require the same uninterrupted footprint as the pixel survey.
    if info
        .raster_source_ids
        .iter()
        .any(|id| super::FRAME_RAILS.contains(&id.as_str()))
        && (w.saturating_mul(info.render_height) > 9_000_000
            || !survey_supported(Some(&pixels), w, scale, &info.bands))
    {
        return Err("mixed raster survey crosses native ink or missing image data".into());
    }
    let mut work = 400_000_000usize;
    let mut check = |bounds: [usize; 4]| {
        let [x, y, u, v] = bounds;
        let Some(rest) = work.checked_sub(u.saturating_sub(x).saturating_mul(v.saturating_sub(y)))
        else {
            return false;
        };
        work = rest;
        supported_box(&pixels, w, bounds)
    };
    if info.bands.iter().any(|b| !check(band_bounds(b, scale))) {
        return Err("mixed PDF raster band lacks local image support".into());
    }
    info.visit_patches(|family, p| {
        if check(p.bounds.map(|k| k as usize)) {
            Ok(())
        } else {
            Err(format!(
                "mixed PDF raster {family} lacks local image support"
            ))
        }
    })
}

pub(super) fn eligible(
    info: &PdfInput,
    sources: &[Primitive],
    width: f64,
    height: f64,
) -> Result<Vec<bool>, String> {
    let (w, h) = (info.render_width, info.render_height);
    let mut pixels = mask(w, h, width, height, sources);
    if info.route == PdfRoute::Mixed {
        let mut scope = Scope {
            turns: info.mask_quarter_turns,
            pixels: &mut pixels,
            w,
            h,
            sx: w as f64 / width,
            sy: h as f64 / height,
            work: 160_000_000,
        };
        for p in sources {
            if info.raster_source_ids.binary_search(&p.id).is_err() {
                scope.exclude(p)?;
            }
        }
    }
    Ok(pixels)
}

struct Scope<'a> {
    turns: u32,
    pixels: &'a mut [bool],
    w: usize,
    h: usize,
    sx: f64,
    sy: f64,
    work: usize,
}

impl Scope<'_> {
    fn clear(&mut self, y: usize, a: f64, b: f64) -> Result<(), String> {
        let x0 = (a.floor() as usize).min(self.w);
        let x1 = (b.ceil() as usize).min(self.w);
        if x1 > x0 {
            self.work = self
                .work
                .checked_sub(x1 - x0)
                .ok_or("PDF mixed raster footprint work limit exceeded")?;
            let start = y * self.w;
            self.pixels[start + x0..start + x1].fill(false);
        }
        Ok(())
    }

    fn rect(&mut self, a: Point, b: Point, r: f64) -> Result<(), String> {
        let y0 = ((a.y * self.sy - r).floor() as usize).min(self.h);
        let y1 = ((b.y * self.sy + r).ceil() as usize).min(self.h);
        for y in y0..y1 {
            self.clear(y, a.x * self.sx - r, b.x * self.sx + r)?;
        }
        Ok(())
    }

    // Intersect the segment with each expanded row. A slanted dimension
    // excludes its own narrow swath, never its entire bounding rectangle.
    fn line(&mut self, mut a: Point, mut b: Point, r: f64) -> Result<(), String> {
        if a.y > b.y {
            std::mem::swap(&mut a, &mut b);
        }
        let (x, y) = (a.x * self.sx, a.y * self.sy);
        let (dx, dy) = ((b.x - a.x) * self.sx, (b.y - a.y) * self.sy);
        let y0 = ((y - r).floor() as usize).min(self.h);
        let y1 = ((y + dy + r).ceil() as usize).min(self.h);
        for row in y0..y1 {
            let (x0, x1) = if dy > 0. {
                let at = |v: f64| x + dx * ((v - y) / dy).clamp(0., 1.);
                (at(row as f64 - r), at(row as f64 + 1. + r))
            } else {
                (x, x + dx)
            };
            self.clear(row, x0.min(x1) - r, x0.max(x1) + r)?;
        }
        Ok(())
    }

    fn exclude(&mut self, p: &Primitive) -> Result<(), String> {
        // Include antialiasing and the subpixel error from render truncation.
        let density = self.sx.max(self.sy);
        let r = 2. + p.stroke_width.unwrap_or(0.).max(0.) * density * 0.5;
        match &p.shape {
            Shape::Line { start, end } => self.line(*start, *end, r)?,
            Shape::Polyline {
                points,
                filled,
                closed,
            } if !points.is_empty() => {
                if *filled {
                    let (mut lo, mut hi) = (points[0], points[0]);
                    for q in points {
                        lo = Point::new(lo.x.min(q.x), lo.y.min(q.y));
                        hi = Point::new(hi.x.max(q.x), hi.y.max(q.y));
                    }
                    self.rect(lo, hi, r)?;
                } else {
                    for pair in points.windows(2) {
                        self.line(pair[0], pair[1], r)?;
                    }
                    if *closed {
                        self.line(points[points.len() - 1], points[0], r)?;
                    }
                }
            }
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                let arc = crate::model::ArcGeometry {
                    center: *center,
                    radius: *radius,
                    start_angle: *start_angle,
                    sweep: *sweep,
                };
                let n = (sweep.abs() * (radius.abs() * density).sqrt())
                    .ceil()
                    .clamp(1., 512.) as usize;
                let sagitta = radius.abs() * density * (sweep / n as f64).powi(2) / 8.;
                let mut a = arc.at(0.);
                for i in 1..=n {
                    let b = arc.at(i as f64 / n as f64);
                    self.line(a, b, r + sagitta)?;
                    a = b;
                }
            }
            Shape::Text { at, value, height } => {
                let h = *height;
                let n = value.chars().count() as f64;
                // The anchor was transformed in the PDF importer. The
                // baseline and ascent must follow the very same rotation.
                let [x, y, u, v] = match self.turns {
                    0 => [-0.2, -1., n, 0.3],
                    1 => [-0.3, -0.2, 1., n],
                    2 => [-n, -0.3, 0.2, 1.],
                    3 => [-1., -n, 0.3, 0.2],
                    _ => return Err("invalid mixed text rotation".into()),
                };
                self.rect(
                    Point::new(at.x + x * h, at.y + y * h),
                    Point::new(at.x + u * h, at.y + v * h),
                    r,
                )?;
            }
            _ => {}
        }
        Ok(())
    }
}
