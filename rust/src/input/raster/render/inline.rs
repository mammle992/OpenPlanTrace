//! Some CAD exporters interleave linework with thousands of one-row stencils.
//! lopdf omits filtered inline payloads; handing them straight to the renderer
//! would skip budget checks and can misinterpret a packed PNG predictor as 8 bpc.
//! On this specific failure, decode the row and keep all surrounding paint in
//! order in a private, single-page rendering copy. Never change the source PDF.
use super::*;
use flate2::{Decompress, FlushDecompress, Status};
use lopdf::dictionary;
use std::io::Write;

fn space(c: u8) -> bool {
    matches!(c, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

// Closed grammar. Never search the page for BI/ID/EI: strings, comments,
// arbitrary dictionaries and resource-dependent operators are not admitted.
fn token<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    *data = data.trim_ascii_start();
    let n = if data.starts_with(b"<<") || data.starts_with(b">>") {
        2
    } else {
        let start = usize::from(data.first()? == &b'/');
        let word = &data[start..data.len().min(48)];
        start
            + word
                .iter()
                .position(|&b| space(b) || matches!(b, b'/' | b'<' | b'>'))
                .unwrap_or(data.len() - start)
    };
    if n == 0 || n > 48 {
        return None;
    }
    let (word, rest) = data.split_at(n);
    *data = rest;
    Some(word)
}

fn integer(data: &mut &[u8]) -> Option<usize> {
    let s = token(data)?;
    if s.len() > 8 || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}

fn parameters(data: &mut &[u8]) -> Option<usize> {
    if token(data)? != b"<<" {
        return None;
    }
    let (mut columns, mut png, mut colors, mut bits) = (None, false, false, false);
    loop {
        match token(data)? {
            b"/Columns" if columns.is_none() => columns = Some(integer(data)?),
            b"/Predictor" if !png && integer(data)? == 15 => png = true,
            b"/Colors" if !colors && integer(data)? == 1 => colors = true,
            b"/BitsPerComponent" if !bits && integer(data)? == 1 => bits = true,
            b">>" if png => return columns,
            _ => return None,
        }
    }
}

fn inflate(data: &mut &[u8], bytes: usize, png: bool) -> Option<Vec<u8>> {
    // One extra byte lets us reject overlong output, even for a tiny mask.
    let expected = bytes + usize::from(png);
    let mut row = vec![0; expected + 1];
    let mut z = Decompress::new(true);
    let input = &data[..data.len().min(4096)];
    if z.decompress(input, &mut row, FlushDecompress::Finish)
        .ok()?
        != Status::StreamEnd
        || z.total_out() != expected as u64
    {
        return None;
    }
    *data = data.get(usize::try_from(z.total_in()).ok()?..)?;
    row.truncate(expected);
    if png {
        let filter = row.remove(0);
        // One packed bit per pixel. For the first (and only) scanline the
        // upper and upper-left neighbours are zero. Paeth selects the left.
        let mut left = 0;
        for x in &mut row {
            *x = x.wrapping_add(match filter {
                0 | 2 => 0,
                1 | 4 => left,
                3 => left / 2,
                _ => return None,
            });
            left = *x;
        }
    }
    Some(row)
}

fn stencil(data: &mut &[u8], pixels: &mut u64) -> Option<(usize, Vec<u8>, bool)> {
    let (mut width, mut columns) = (None, None);
    let (mut height, mut mask, mut bits, mut flate) = (false, false, false, false);
    loop {
        match token(data)? {
            b"/W" | b"/Width" if width.is_none() => width = Some(integer(data)?),
            b"/H" | b"/Height" if !height && integer(data)? == 1 => height = true,
            b"/IM" | b"/ImageMask" if !mask && token(data)? == b"true" => mask = true,
            b"/BPC" | b"/BitsPerComponent" if !bits && integer(data)? == 1 => bits = true,
            b"/F" | b"/Filter" if !flate && matches!(token(data)?, b"/Fl" | b"/FlateDecode") => {
                flate = true
            }
            b"/DP" | b"/DecodeParms" if columns.is_none() => columns = Some(parameters(data)?),
            b"ID" if mask && height => break,
            _ => return None,
        }
    }
    let w = width?;
    if !(1..=MAX_DIMENSION as usize).contains(&w)
        || columns.is_some_and(|n| n != w || !flate)
        || !space(*data.first()?)
    {
        return None;
    }
    *pixels = pixels.checked_add(w as u64)?;
    if *pixels > MAX_PAGE_IMAGE_BYTES / 4 {
        return None;
    }
    // Exactly one separator; whitespace and NUL bytes may be actual pixels.
    *data = data.strip_prefix(b"\r\n").unwrap_or(&data[1..]);
    let bytes = w.div_ceil(8);
    let encoded = *data;
    let raw = if flate {
        inflate(data, bytes, columns.is_some())?
    } else {
        let row = data.get(..bytes)?.to_vec();
        *data = &data[bytes..];
        row
    };
    // Refuse ambiguous inline terminators in either parser's representation.
    if (flate
        && encoded[..encoded.len() - data.len()]
            .windows(2)
            .any(|v| v == b"EI"))
        || !space(*data.first()?)
        || token(data)? != b"EI"
        || raw.windows(2).any(|v| v == b"EI")
    {
        return None;
    }
    Some((w, raw, flate))
}

fn normalize(content: &[u8], limit: usize) -> Option<Vec<u8>> {
    if content.len() > limit {
        return None;
    }
    let mut out = Vec::with_capacity(content.len());
    let mut data = content;
    let mut last = 0;
    let (mut masks, mut compressed, mut pixels) = (0, false, 0);
    let (mut operations, mut args) = (0, 0);
    let (mut path_empty, mut lone_flat_rect, mut exact_zero) = (true, false, false);
    while !data.trim_ascii_start().is_empty() {
        let name = token(&mut data)?;
        let arity = match name {
            b"BI" if args == 0 && masks < MAX_RESOURCE_OBJECTS => {
                let start = content.len() - data.len() - name.len();
                let (w, row, filtered) = stencil(&mut data, &mut pixels)?;
                if out.len() + start - last + row.len() + 64 > limit {
                    return None;
                }
                out.extend_from_slice(&content[last..start]);
                write!(out, "BI /IM true /W {w} /H 1 /BPC 1 ID ").ok()?;
                out.extend_from_slice(&row);
                out.extend_from_slice(b"\nEI");
                last = content.len() - data.len();
                masks += 1;
                compressed |= filtered;
                0
            }
            b"q" | b"Q" | b"S" | b"s" | b"f" | b"f*" | b"h" | b"n" | b"W" | b"W*" | b"B"
            | b"B*" => 0,
            b"w" | b"J" | b"j" | b"G" | b"g" | b"M" => 1,
            b"m" | b"l" => 2,
            b"rg" | b"RG" => 3,
            b"re" | b"k" | b"K" | b"v" | b"y" => 4,
            b"cm" | b"c" => 6,
            _ if args < 6
                && name
                    .iter()
                    .all(|c| c.is_ascii_digit() || matches!(*c, b'.' | b'+' | b'-'))
                && std::str::from_utf8(name)
                    .ok()?
                    .parse::<f32>()
                    .ok()?
                    .is_finite() =>
            {
                exact_zero = name.iter().all(|&c| matches!(c, b'0' | b'-' | b'+' | b'.'));
                args += 1;
                continue;
            }
            _ => return None,
        };
        operations += 1;
        if arity != args || operations > MAX_CONTENT_OPERATIONS {
            return None;
        }
        match name {
            b"re" => {
                lone_flat_rect = path_empty && exact_zero;
                path_empty = false;
            }
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"W" | b"W*" => {
                lone_flat_rect = false;
                path_empty = false;
            }
            b"S" | b"s" | b"f" | b"f*" | b"n" | b"B" | b"B*" => {
                // A lone zero-height rectangle has no interior. Rasterizing its
                // even-odd fill as a hairline produces false stripes under
                // adjacent masks. End this path without painting. Never alter
                // strokes, compound paths or pending clips.
                if lone_flat_rect && name == b"f*" {
                    let start = content.len() - data.len() - name.len();
                    if out.len() + start - last + 1 > limit {
                        return None;
                    }
                    out.extend_from_slice(&content[last..start]);
                    out.push(b'n');
                    last = content.len() - data.len();
                }
                path_empty = true;
                lone_flat_rect = false;
            }
            _ => {}
        }
        args = 0;
    }
    if !compressed || args != 0 || out.len() + content.len() - last > limit {
        return None;
    }
    out.extend_from_slice(&content[last..]);
    Some(out)
}

pub(super) fn capture(
    doc: &Document,
    id: ObjectId,
    content: &[u8],
    remaining: &mut usize,
) -> Option<Box<Pdf>> {
    let page = doc.get_dictionary(id).ok()?;
    if [b"Annots".as_slice(), b"Group", b"UserUnit"]
        .iter()
        .any(|key| page.has(key))
        || page_resources(doc, id)
            .ok()?
            .is_some_and(|r| r.has(b"ColorSpace"))
    {
        return None;
    }
    // Retain at most one encoded and one decoded page within the same shared
    // document allowance as the alternate layered-image renderer.
    let limit = (*remaining / 2).min(MAX_CONTENT_BYTES).checked_sub(2048)?;
    let normalized = normalize(content, limit)?;
    ImageBudget::default()
        .content(doc, &normalized, None, 0)
        .ok()?;

    let mut copy = Document::with_version("1.7");
    let parent = copy.new_object_id();
    let contents = copy.add_object(Stream::new(dictionary! {}, normalized));
    let mut dict = dictionary! {"Type"=>"Page", "Parent"=>parent, "Contents"=>contents, "Resources"=>dictionary!{}};
    for key in [b"MediaBox".as_slice(), b"CropBox"] {
        if let Some(value) = page_attribute(doc, id, key).ok()? {
            let coords = value.as_array().ok()?;
            if coords.len() != 4
                || !coords
                    .iter()
                    .all(|x| x.as_float().is_ok_and(f32::is_finite))
            {
                return None;
            }
            dict.set(key, coords.clone());
        } else if key == b"MediaBox" {
            return None;
        }
    }
    if let Some(rotation) = page_attribute(doc, id, b"Rotate").ok()? {
        let degrees = rotation.as_i64().ok()?;
        if degrees % 90 != 0 {
            return None;
        }
        dict.set("Rotate", degrees.rem_euclid(360));
    }
    let page_id = copy.add_object(dict);
    copy.objects.insert(
        parent,
        dictionary! {"Type"=>"Pages","Kids"=>vec![page_id.into()],"Count"=>1}.into(),
    );
    let root = copy.add_object(dictionary! {"Type"=>"Catalog","Pages"=>parent});
    copy.trailer.set("Root", root);
    let mut bytes = Vec::new();
    copy.save_to(&mut bytes).ok()?;
    let next = remaining.checked_sub(bytes.len().checked_mul(2)?)?;
    let pdf = Pdf::new(bytes).ok()?;
    if pdf.pages().len() != 1 {
        return None;
    }
    *remaining = next;
    Some(Box::new(pdf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::raster::render::tests::fixture;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    fn encoded(data: &[u8]) -> Vec<u8> {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        z.write_all(data).unwrap();
        z.finish().unwrap()
    }

    fn row(dictionary: &[u8], body: &[u8]) -> Vec<u8> {
        [b"BI\n".as_slice(), dictionary, b"\nID ", body, b"\nEI\n"].concat()
    }

    const MASK: &[u8] = b"/IM true /W 16 /H 1 /BPC 1";
    const PREDICTOR: &[u8] = b"/IM true /W 16 /H 1 /BPC 1 /F/Fl /DP<</Predictor 15 /Columns 16>>";

    #[test]
    fn zero_height_mask_backing_preserves_strokes_clips_and_compound_fills() {
        let mask = row(PREDICTOR, &encoded(&[1, 0, 0]));
        let retain = b"1 2 3 0 re S\n1 2 3 0 re W* f*\n1 2 3 0 re B*\n1 2 3 0.1 re f*\n1 1 2 2 re 1 2 3 0 re f*\n";
        let input = [b"1 2 3 0 re f*\n".as_slice(), retain, &mask].concat();
        let output = normalize(&input, 4096).unwrap();
        assert!(output.starts_with(&[b"1 2 3 0 re n\n".as_slice(), retain].concat()));
    }

    #[test]
    fn packed_mask_matches_unfiltered_pixels_in_page_and_region() {
        let paint = |middle: &[u8]| {
            [
                b"q 0 0 1 rg 80 0 0 20 10 50 cm ".as_slice(),
                &row(MASK, &[0xff, 0]),
                b"Q q 1 0 0 rg 80 0 0 20 10 10 cm ",
                middle,
                b"Q 0 g 0 36 100 8 re f\n",
            ]
            .concat()
        };
        let original = paint(&row(MASK, &[0, 255]));
        let filtered = paint(&row(PREDICTOR, &encoded(&[1, 0, 255])));
        for rotation in [0, 90, 180, 270] {
            let make = |content: &[u8]| {
                Renderer::new(&fixture(
                    content,
                    rotation,
                    Some(vec![5.into(), 5.into(), 95.into(), 75.into()]),
                ))
                .unwrap()
            };
            let expected = make(&original).render(0, 180).unwrap();
            let renderer = make(&filtered);
            let page = renderer.render(0, 180).unwrap();
            assert_eq!(page.rgba, expected.rgba, "rotation {rotation}");
            assert!(page.rgba.chunks_exact(4).any(|p| p == [255, 0, 0, 255]));
            assert!(page.rgba.chunks_exact(4).any(|p| p == [0, 0, 255, 255]));
            assert!(page.rgba.chunks_exact(4).any(|p| p == [0, 0, 0, 255]));
            let region = renderer.render_region(0, [0., 0., 1., 1.], 180).unwrap();
            assert_eq!(page.rgba, region.rgba);
        }
    }

    #[test]
    fn normalized_mask_inherits_crop_media_and_rotation_from_page_tree() {
        let mask = row(PREDICTOR, &encoded(&[1, 0, 255]));
        let data = [b"q 80 0 0 20 10 10 cm ".as_slice(), &mask, b"Q"].concat();
        let direct = fixture(
            &data,
            90,
            Some(vec![5.into(), 5.into(), 95.into(), 75.into()]),
        );
        let mut doc = Document::load_mem(&direct).unwrap();
        let id = doc.get_pages()[&1];
        let parent = doc
            .get_dictionary(id)
            .unwrap()
            .get(b"Parent")
            .unwrap()
            .as_reference()
            .unwrap();
        for key in [b"Rotate".as_slice(), b"CropBox", b"MediaBox"] {
            let value = doc.get_dictionary_mut(id).unwrap().remove(key).unwrap();
            doc.get_dictionary_mut(parent).unwrap().set(key, value);
        }
        let mut inherited = Vec::new();
        doc.save_to(&mut inherited).unwrap();
        assert_eq!(
            render(&direct, 0, 180).unwrap().rgba,
            render(&inherited, 0, 180).unwrap().rgba,
        );
    }

    #[test]
    fn packed_filters_preserve_partial_bytes_and_wrap_subtractions() {
        for (filter, residual) in [(0, 2), (1, 4), (2, 2), (3, 131), (4, 4)] {
            let compressed = encoded(&[filter, 254, residual]);
            let mut input = compressed.as_slice();
            assert_eq!(inflate(&mut input, 2, true).unwrap(), [254, 2]);
            assert!(input.is_empty());
        }
        let abbreviated = row(
            b"/ImageMask true /Width 13 /Height 1 /Filter/FlateDecode",
            &encoded(&[0, 0x30]),
        );
        let normalized = normalize(&abbreviated, 2048).unwrap();
        let mut budget = ImageBudget::default();
        budget
            .content(&Document::new(), &normalized, None, 0)
            .unwrap();
        assert_eq!(budget.source_bytes, 13 * 4);
        assert_eq!(budget.operations, 1);
    }

    #[test]
    fn packed_rows_refuse_ambiguous_unbounded_and_corrupt_images() {
        let valid = encoded(&[1, 0, 255]);
        for dictionary in [
            b"/IM false /W 16 /H 1 /BPC 1 /F/Fl".as_slice(),
            b"/IM true /W 16 /H 2 /BPC 1 /F/Fl",
            b"/IM true /W 16 /H 1 /BPC 8 /F/Fl",
            b"/IM true /W 16 /H 1 /F/DCT",
            b"/IM true /W 16 /H 1 /F/Fl /DP<</Predictor 15 /Columns 1>>",
            b"/IM true /W 16 /Width 16 /H 1 /F/Fl",
            b"/IM true /W 16 /H 1 /F/Fl /Decode[1 0]",
            b"/IM true /W 100000000000000 /H 1 /F/Fl",
        ] {
            assert!(normalize(&row(dictionary, &valid), 4096).is_none());
        }
        for body in [
            encoded(&[1, 255]),
            encoded(&[1, 255, 0, 0]),
            encoded(&[5, 0, 255]),
            encoded(&[0, b'E', b'I']),
            encoded(&[0; 65536]),
            valid[..valid.len() - 1].to_vec(),
            [valid.as_slice(), b"x"].concat(),
        ] {
            assert!(normalize(&row(PREDICTOR, &body), 4096).is_none());
        }
        let good = row(PREDICTOR, &valid);
        assert!(normalize(&good, good.len() - 1).is_none());
        assert!(normalize(&good[..good.len() - 3], 4096).is_none());
        for extra in [b"/Im Do".as_slice(), b"(BI) Tj", b"% comment", b"1 2 cm"] {
            let bytes = fixture(&[good.as_slice(), extra].concat(), 0, None);
            assert!(render(&bytes, 0, 100).is_err());
        }
    }

    #[test]
    fn packed_mask_enforces_page_and_document_caps() {
        let row = row(PREDICTOR, &encoded(&[1, 0, 255]));
        let mut pixels = MAX_PAGE_IMAGE_BYTES / 4 - 15;
        assert!(stencil(&mut &row[3..], &mut pixels).is_none());
        let bytes = fixture(&row, 0, None);
        let doc = Document::load_mem(&bytes).unwrap();
        let id = doc.get_pages()[&1];
        let mut retained = 3000;
        assert!(capture(&doc, id, &row, &mut retained).is_none());
        assert_eq!(retained, 3000);
        let mut retained = 65536;
        assert!(capture(&doc, id, &row, &mut retained).is_some());
        assert!(retained < 65536);
    }
}
