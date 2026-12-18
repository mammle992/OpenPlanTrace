//! Bounded fallback for an opaque scan and a co-registered foreground
//! cut out by a one-bit soft mask. Color is sampled at a reduced JPEG 2000
//! resolution. The independent linework mask is always decoded at full size.
//! Do not use this compositor for any visible text, clipping or other paint.
use super::*;
use hayro_jpeg2000 as jpx;

pub(in crate::input::raster) struct Layers {
    extent: [f32; 2],
    turns: u8,
    w: usize,
    h: usize,
    base: Vec<u8>,
    ink: Vec<u8>,
    mask: Vec<u8>,
}

fn numbers<const N: usize>(items: &[Object]) -> Option<[f32; N]> {
    if items.len() != N {
        return None;
    }
    let mut result = [0.; N];
    for (n, item) in result.iter_mut().zip(items) {
        *n = item.as_float().ok()?;
        if !n.is_finite() {
            return None;
        }
    }
    Some(result)
}

// A no-op q cm Q pair and invisible OCR are common on archived scans.
// Match a closed grammar instead of assuming all page images are visible.
fn paint_order(content: &[u8], extent: [f32; 2]) -> Option<[Vec<u8>; 2]> {
    let mut images = Vec::new();
    let (mut saved, mut transform, mut drawn, mut text, mut hidden) =
        (false, false, false, false, false);
    for op in Content::decode_iter(content) {
        let op = op.ok()?;
        let args = op.operands.as_slice();
        match (op.operator.as_str(), args) {
            ("q", []) if !saved && !text => saved = true,
            ("cm", _) if saved && !transform && !drawn => {
                let [w, b, c, h, x, y] = numbers(args)?;
                if [b, c, x, y] != [0.; 4] || [w, h] != extent {
                    return None;
                }
                transform = true;
            }
            ("Do", [Object::Name(name)]) if saved && transform && !drawn && images.len() < 2 => {
                images.push(name.clone());
                drawn = true;
            }
            ("Q", []) if saved => {
                saved = false;
                transform = false;
                drawn = false;
            }
            ("BT", []) if !saved && !text => {
                text = true;
                hidden = false;
            }
            ("Tr", [Object::Integer(3)]) if text => hidden = true,
            ("Tm" | "Td" | "Tf" | "Tz", _) if text => (),
            ("TJ" | "Tj", _) if text && hidden => (),
            ("ET", []) if text => text = false,
            _ => return None,
        }
    }
    if saved || text {
        return None;
    }
    images.try_into().ok()
}

fn dimensions(stream: &Stream, mask: bool) -> Option<(usize, usize)> {
    let d = &stream.dict;
    let name = |k: &[u8]| d.get(k).and_then(Object::as_name).ok();
    let number = |k: &[u8]| d.get(k).and_then(Object::as_i64).ok();
    if name(b"Subtype")? != b"Image"
        || stream.content.is_empty()
        || [
            b"Decode".as_slice(),
            b"DecodeParms",
            b"ImageMask",
            b"Mask",
            b"Matte",
            b"OC",
            b"SMaskInData",
            b"Alternates",
            b"F",
        ]
        .iter()
        .any(|k| d.has(k))
    {
        return None;
    }
    if mask {
        if name(b"Filter")? != b"JBIG2Decode"
            || name(b"ColorSpace")? != b"DeviceGray"
            || number(b"BitsPerComponent")? != 1
            || d.has(b"SMask")
        {
            return None;
        }
    } else if name(b"Filter")? != b"JPXDecode"
        || name(b"ColorSpace")? != b"DeviceRGB"
        || number(b"BitsPerComponent")? != 8
    {
        return None;
    }
    let (w, h) = (
        usize::try_from(number(b"Width")?).ok()?,
        usize::try_from(number(b"Height")?).ok()?,
    );
    (w >= 4 && h >= 4 && w <= 16384 && h <= 16384 && w * h <= MAX_IMAGE_PIXELS as usize)
        .then_some((w, h))
}

pub(super) fn capture(
    doc: &Document,
    id: ObjectId,
    content: &[u8],
    remaining: &mut usize,
) -> Option<Box<Layers>> {
    if content.len() > 1024 * 1024 {
        return None;
    }
    let page = doc.get_dictionary(id).ok()?;
    if [b"Annots".as_slice(), b"Group", b"UserUnit"]
        .iter()
        .any(|k| page.has(k))
    {
        return None;
    }
    let [x, y, w, h] = numbers(page.get(b"MediaBox").ok()?.as_array().ok()?)?;
    if x != 0. || y != 0. || w <= 0. || h <= 0. {
        return None;
    }
    let mut current = page;
    let mut root = false;
    let mut turns = None;
    for _ in 0..48 {
        if turns.is_none()
            && let Ok(value) = current.get(b"Rotate")
        {
            let angle = doc
                .dereference(value)
                .ok()?
                .1
                .as_i64()
                .ok()?
                .rem_euclid(360);
            if angle % 90 != 0 {
                return None;
            }
            turns = Some((angle / 90) as u8);
        }
        if let Ok(crop) = current.get(b"CropBox") {
            let [x, y, r, t] = numbers(crop.as_array().ok()?)?;
            if x > 0. || y > 0. || r < w || t < h {
                return None;
            }
        }
        let Ok(parent) = current.get(b"Parent") else {
            root = true;
            break;
        };
        current = doc.get_dictionary(parent.as_reference().ok()?).ok()?;
    }
    if !root {
        return None;
    }
    let extent = [w, h];
    let [base, ink] = paint_order(content, extent)?;
    let res = page_resources(doc, id).ok()??;
    if res.has(b"ColorSpace") {
        return None;
    }
    let objects = resolved_dictionary(doc, res.get(b"XObject").ok()?).ok()?;
    let get = |r: &Object| {
        doc.get_object(r.as_reference().ok()?)
            .ok()?
            .as_stream()
            .ok()
    };
    let base = get(objects.get(&base).ok()?)?;
    let ink = get(objects.get(&ink).ok()?)?;
    let mask = get(ink.dict.get(b"SMask").ok()?)?;
    let (w, h) = dimensions(base, false)?;
    if base.dict.has(b"SMask")
        || dimensions(ink, false)? != (w, h)
        || dimensions(mask, true)? != (w, h)
    {
        return None;
    }
    let encoded = base
        .content
        .len()
        .checked_add(ink.content.len())?
        .checked_add(mask.content.len())?;
    if encoded > 16 * 1024 * 1024 {
        return None;
    }
    *remaining = remaining.checked_sub(encoded)?;
    Some(Box::new(Layers {
        extent,
        turns: turns.unwrap_or(0),
        w,
        h,
        base: base.content.clone(),
        ink: ink.content.clone(),
        mask: mask.content.clone(),
    }))
}

// Bound the embedded JBIG2 page before the decoder can allocate a region
// bitmap. Permit independent generic regions only. Symbol dictionaries,
// refinement chains and unknown-length stripes require separate budgets.
fn bounded_mask(mut data: &[u8], w: usize, h: usize) -> Option<()> {
    let read = |s: &[u8]| Some(u32::from_be_bytes(s.get(..4)?.try_into().ok()?) as usize);
    let mut pixels = 2 * w * h;
    let mut regions = 0;
    let mut ended = false;
    let mut sequence = None;
    for _ in 0..4096 {
        if data.is_empty() {
            return (regions > 0).then_some(());
        }
        let number = read(data)?;
        let flags = *data.get(4)?;
        let offset = if flags & 0x40 != 0 { 10 } else { 7 };
        if sequence.is_some_and(|prev| number <= prev) || data.get(5)? >> 5 != 0 {
            return None;
        }
        let len = read(data.get(offset..)?)?;
        let rest = data.get(offset + 4..)?;
        let segment = rest.get(..len)?;
        data = &rest[len..];
        match flags & 0x3f {
            48 if sequence.is_none()
                && len == 19
                && read(segment)? == w
                && read(&segment[4..])? == h =>
            {
                ()
            }
            38 | 39 if sequence.is_some() && !ended && len > 18 => {
                let (rw, rh) = (read(segment)?, read(&segment[4..])?);
                if rw == 0 || rh == 0 || rw > w || rh > h {
                    return None;
                }
                pixels = pixels.checked_sub(rw * rh)?;
                regions += 1;
            }
            49 if regions > 0 && len == 0 && !ended => ended = true,
            51 if regions > 0 && len == 0 && data.is_empty() => return Some(()),
            _ => return None,
        }
        sequence = Some(number);
    }
    None
}

// PDF maps black to mask value zero. Keep the binary result bit-packed.
struct Mask {
    bytes: Vec<u8>,
    pos: usize,
}
impl hayro_jbig2::Decoder for Mask {
    fn push_pixel(&mut self, black: bool) {
        if !black {
            self.bytes[self.pos / 8] |= 1 << (self.pos % 8);
        }
        self.pos += 1;
    }
    fn push_pixel_chunk(&mut self, black: bool, n: u32) {
        let count = n as usize * 8;
        if !black {
            if self.pos % 8 == 0 {
                self.bytes[self.pos / 8..self.pos / 8 + n as usize].fill(255);
            } else {
                for _ in 0..count {
                    self.push_pixel(false);
                }
                return;
            }
        }
        self.pos += count;
    }
    fn next_line(&mut self) {}
}

fn color(bytes: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let settings = jpx::DecodeSettings {
        strict: true,
        ..Default::default()
    };
    let source = jpx::Image::new(bytes, &settings).ok()?;
    let valid = |image: &jpx::Image<'_>| {
        !image.has_alpha()
            && image.original_bit_depth() == 8
            && matches!(image.color_space(), jpx::ColorSpace::RGB)
    };
    if !valid(&source) || (source.width() as usize, source.height() as usize) != (w, h) {
        return None;
    }
    let settings = jpx::DecodeSettings {
        target_resolution: Some(((w / 4) as u32, (h / 4) as u32)),
        ..settings
    };
    let image = jpx::Image::new(bytes, &settings).ok()?;
    let size = (w.div_ceil(4), h.div_ceil(4));
    if !valid(&image) || (image.width() as usize, image.height() as usize) != size {
        return None;
    }
    let mut ctx = jpx::DecoderContext::default();
    let data = image.decode(&mut ctx).ok()?;
    if data.components().len() != 3 {
        return None;
    }
    let rgb = data.data_u8();
    (rgb.len() == size.0 * size.1 * 3).then_some(rgb)
}

// /Rotate is clockwise on the displayed page. Transform the requested
// rectangle into native top-left coordinates before rounding any samples.
fn native_origin(turns: u8, [l, t, r, b]: [f64; 4]) -> [f64; 2] {
    match turns {
        1 => [t, 1. - r],
        2 => [1. - r, 1. - b],
        3 => [1. - b, l],
        _ => [l, t],
    }
}

fn display_index(turns: u8, x: usize, y: usize, width: usize, height: usize) -> usize {
    match turns {
        1 => x * width + (width - 1 - y),
        2 => (height - 1 - y) * width + (width - 1 - x),
        3 => (height - 1 - x) * width + y,
        _ => y * width + x,
    }
}

impl Layers {
    pub(super) fn render(
        &self,
        extent: [f32; 2],
        region: [f64; 4],
        scale: f32,
        width: usize,
        height: usize,
    ) -> Result<RasterImage, String> {
        let mut native = extent;
        if self.turns % 2 == 1 {
            native.swap(0, 1);
        }
        if self.extent != native {
            return Err("Layered image extent disagrees with displayed page".into());
        }
        let [x, y] = native_origin(self.turns, region);
        let origin = [x * f64::from(native[0]), y * f64::from(native[1])];
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.compose(origin, scale, width, height)
        }))
        .ok()
        .flatten()
        .ok_or_else(|| "Bounded layered scan could not be composed".into())
    }
    fn compose(
        &self,
        origin: [f64; 2],
        scale: f32,
        width: usize,
        height: usize,
    ) -> Option<RasterImage> {
        let (w, h) = (self.w, self.h);
        let mut alpha = Mask {
            bytes: vec![0; (w * h).div_ceil(8)],
            pos: 0,
        };
        {
            bounded_mask(&self.mask, w, h)?;
            let settings = hayro_jbig2::DecodeSettings { strict: true };
            let mask = hayro_jbig2::Page::new_embedded(&self.mask, None, &settings).ok()?;
            if (mask.width() as usize, mask.height() as usize) != (w, h) {
                return None;
            }
            mask.decode(&mut alpha).ok()?;
            if alpha.pos != w * h {
                return None;
            }
        }
        // Separate codec contexts release wavelet workspace before decoding
        // the next RGB plane. Allocate the output only after both have gone.
        let base = color(&self.base, w, h)?;
        let ink = color(&self.ink, w, h)?;
        let mut rgba = vec![255; width * height * 4];
        let steps = |len: usize, axis: usize, src: usize| {
            let k = src as f64 / self.extent[axis] as f64;
            (0..len)
                .map(|n| {
                    let t = origin[axis] * k + n as f64 * k / f64::from(scale);
                    let d = k / f64::from(scale);
                    // Include a source pixel exactly when its centre lies
                    // inside this output pixel, half-open at the far edge.
                    let a = (t - 0.5).ceil() as usize;
                    let b = (t + d - 0.5).ceil() as usize;
                    if t + d * 0.5 < 0. || t + d * 0.5 >= src as f64 {
                        0..0
                    } else if a >= b {
                        let c = (t + d * 0.5) as usize;
                        c..c + 1
                    } else {
                        a.min(src)..b.min(src)
                    }
                })
                .collect::<Vec<_>>()
        };
        let (cols, rows) = if self.turns % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        };
        let xs = steps(cols, 0, w);
        let ys = steps(rows, 1, h);
        for (y, yr) in ys.into_iter().enumerate() {
            for (x, xr) in xs.iter().enumerate() {
                let mut sum = [0u64; 3];
                let n = (xr.len() * yr.len()) as u64;
                if n == 0 {
                    continue;
                }
                for j in yr.clone() {
                    for i in xr.clone() {
                        let p = j * w + i;
                        let layer = if alpha.bytes[p / 8] & (1 << (p % 8)) != 0 {
                            &ink
                        } else {
                            &base
                        };
                        let off = 3 * ((j / 4) * w.div_ceil(4) + i / 4);
                        for channel in 0..3 {
                            sum[channel] += u64::from(layer[off + channel]);
                        }
                    }
                }
                let pixel = display_index(self.turns, x, y, width, height);
                for channel in 0..3 {
                    rgba[4 * pixel + channel] = ((sum[channel] + n / 2) / n) as u8;
                }
            }
        }
        Some(RasterImage {
            width,
            height,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hayro_jbig2::Decoder;

    #[test]
    fn clockwise_quarter_turns_preserve_asymmetric_crops_and_all_pixels() {
        let origins = [
            [0.125, 0.25, 0.75, 0.5],
            [0.5, 0.125, 0.75, 0.75],
            [0.25, 0.5, 0.875, 0.75],
            [0.25, 0.25, 0.5, 0.875],
        ];
        let expected = [
            [0, 1, 2, 3, 4, 5],
            [3, 0, 4, 1, 5, 2],
            [5, 4, 3, 2, 1, 0],
            [2, 5, 1, 4, 0, 3],
        ];
        for turns in 0..4_u8 {
            assert_eq!(
                native_origin(turns, origins[usize::from(turns)]),
                [0.125, 0.25]
            );
            let (width, height) = if turns % 2 == 0 { (3, 2) } else { (2, 3) };
            let mut out = [usize::MAX; 6];
            for index in 0..6 {
                out[display_index(turns, index % 3, index / 3, width, height)] = index;
            }
            assert_eq!(out, expected[usize::from(turns)]);
        }
    }

    #[test]
    fn paint_order_permits_invisible_ocr_but_never_discards_other_artwork() {
        let pass = "q 12 0 0 20 0 0 cm /Background Do Q q 12 0 0 20 0 0 cm /Foreground Do Q";
        let check = |s: &str| paint_order(s.as_bytes(), [12., 20.]);
        let ok = check(&format!("BT 3 Tr (Invisible) Tj ET {pass}")).unwrap();
        assert_eq!(ok, [b"Background".to_vec(), b"Foreground".to_vec()]);
        for other in [
            "BT (Visible) Tj ET",
            "BT 3 Tr 0 Tr (Visible) Tj ET",
            "1 2 3 4 re f",
            "q 1 1 1 1 re W n Q",
            "/Other Do",
            "q",
            "/State gs",
        ] {
            assert!(check(&format!("{pass} {other}")).is_none(), "{other}");
        }
        assert!(check(&pass.replacen("12 0", "12 1", 1)).is_none());
        assert!(check(&pass.replacen("20 0", "20 2", 1)).is_none());
        assert!(check(&pass.replacen("12", "13", 1)).is_none());
    }

    #[test]
    fn reject_missing_truncated_and_oversized_mask_regions_before_decode() {
        let mut mask = Vec::new();
        for (number, kind, len) in [(0_u32, 48, 19_u32), (1, 38, 24)] {
            mask.extend(number.to_be_bytes());
            mask.extend([kind, 0, 1]);
            mask.extend(len.to_be_bytes());
            mask.extend(256_u32.to_be_bytes());
            mask.extend(128_u32.to_be_bytes());
            mask.resize(mask.len() + len as usize - 8, 0);
        }
        assert!(bounded_mask(&mask, 256, 128).is_some());
        for i in 0..mask.len() {
            assert!(bounded_mask(&mask[..i], 256, 128).is_none());
        }
        assert!(bounded_mask(&mask, 128, 256).is_none());
        let mut oversized = mask.clone();
        oversized[41..45].copy_from_slice(&65535_u32.to_be_bytes());
        assert!(bounded_mask(&oversized, 256, 128).is_none());
        mask[34] = 0; // A dictionary requires another memory model.
        assert!(bounded_mask(&mask, 256, 128).is_none());
    }

    #[test]
    fn mask_polarity_and_odd_width_rows_stay_registered() {
        let mut m = Mask {
            bytes: vec![0; 3],
            pos: 0,
        };
        m.push_pixel_chunk(false, 1);
        m.push_pixel(true);
        m.next_line();
        m.push_pixel_chunk(false, 1);
        m.push_pixel(true);
        assert_eq!(m.bytes, [255, 254, 1]);
        assert_eq!(m.pos, 18);
    }

    #[test]
    fn unsupported_mask_stencil_decode_or_false_extent_is_rejected() {
        let original = Stream::new(
            lopdf::dictionary! {"Subtype"=>"Image","Filter"=>"JBIG2Decode",
            "ColorSpace"=>"DeviceGray","Width"=>5200,"Height"=>5100,"BitsPerComponent"=>1},
            vec![1],
        );
        assert_eq!(dimensions(&original, true), Some((5200, 5100)));
        assert_eq!(dimensions(&original, false), None);
        for key in [
            "ImageMask",
            "Mask",
            "SMask",
            "Matte",
            "DecodeParms",
            "Decode",
        ] {
            let mut bad = original.clone();
            bad.dict.set(key, true);
            assert_eq!(dimensions(&bad, true), None);
        }
        let mut larger = original;
        larger.dict.set("Width", 10000);
        assert_eq!(dimensions(&larger, true), None);
    }
}
