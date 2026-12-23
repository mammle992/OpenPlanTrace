//! Restrict the possible cover of a simple, filled text run for the optional
//! panel ledger. On any uncertainty the caller retains the whole clip.
//! No font programs are executed or decompressed to obtain these bounds.
use super::{Dictionary, Graphics, Mat, Object, Pdf, Point, Rect, dict, num, numbers, obj};

const LIMIT: usize = 4096;

fn metrics<'a>(doc: &'a Pdf, font: &'a Dictionary) -> Option<(u8, &'a [Object], [f64; 4])> {
    let desc = dict(doc, font.get(b"FontDescriptor").ok()?)?;
    if font.get(b"Type").ok()?.as_name().ok()? != b"Font"
        || desc.get(b"Type").ok()?.as_name().ok()? != b"FontDescriptor"
        || font.has(b"FontMatrix")
        || font.has(b"CharProcs")
        || font.has(b"DescendantFonts")
        || desc.has(b"FontFile")
        || font.get(b"BaseFont").ok()?.as_name().ok()?
            != desc.get(b"FontName").ok()?.as_name().ok()?
    {
        return None;
    }
    // Neither substituted fonts, programmable Type 3 glyphs nor composite
    // encodings have the simple one-byte advance semantics used here.
    let key: &[u8] = match font.get(b"Subtype").ok()?.as_name().ok()? {
        b"TrueType" if !desc.has(b"FontFile3") => b"FontFile2",
        b"Type1" if !desc.has(b"FontFile2") => b"FontFile3",
        _ => return None,
    };
    let stream = obj(doc, desc.get(key).ok()?)?.as_stream().ok()?;
    if stream.content.is_empty()
        || stream.dict.has(b"F")
        || (key == b"FontFile3" && stream.dict.get(b"Subtype").ok()?.as_name().ok()? != b"Type1C")
    {
        return None;
    }
    let first = u8::try_from(font.get(b"FirstChar").ok()?.as_i64().ok()?).ok()?;
    let last = u8::try_from(font.get(b"LastChar").ok()?.as_i64().ok()?).ok()?;
    let widths = obj(doc, font.get(b"Widths").ok()?)?.as_array().ok()?;
    if widths.len() != usize::from(last.checked_sub(first)?) + 1 {
        return None;
    }
    Some((first, widths, descriptor_box(doc, desc)?))
}

fn descriptor_box(doc: &Pdf, desc: &Dictionary) -> Option<[f64; 4]> {
    let bbox = numbers::<4>(obj(doc, desc.get(b"FontBBox").ok()?)?.as_array().ok()?)?;
    let [l, b, r, t] = bbox;
    let ascent = num(desc.get(b"Ascent").ok()?)?;
    let descent = num(desc.get(b"Descent").ok()?)?;
    if l > 0.
        || b > 0.
        || r < 100.
        || t < 100.
        || ascent <= 0.
        || descent > 0.
        || ascent > t
        || descent < b
        || bbox.iter().any(|v| v.abs() > 8000.)
    {
        return None;
    }
    Some(bbox)
}

fn text_matrix(g: &Graphics, tm: Mat) -> Option<Mat> {
    if g.tr != 0
        || g.masked
        || g.finish_clip_unsafe
        || g.uncertain_clip.is_some()
        || g.size <= 0.
        || g.hscale == 0.
        || ![g.size, g.hscale, g.rise, g.spacing, g.word_spacing]
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 10000.)
    {
        return None;
    }
    let m = g.ctm.then(tm);
    (m.det().is_finite() && m.det().abs() >= 1e-12).then_some(m)
}

/// A single Identity-H code starts at the independently positioned origin.
/// There is no prior advance, kerning or decoding guess in this envelope.
/// Restrict the proof to one embedded, explicitly mapped TrueType glyph.
pub(super) fn single_cid_bounds(
    doc: &Pdf,
    font: &Dictionary,
    g: &Graphics,
    tm: Mat,
    values: &[Object],
) -> Option<[f64; 4]> {
    let [text] = values else { return None };
    let cid = u16::from_be_bytes(text.as_str().ok()?.try_into().ok()?);
    let m = text_matrix(g, tm)?;
    if cid == 0
        || font.get(b"Type").ok()?.as_name().ok()? != b"Font"
        || font.get(b"Subtype").ok()?.as_name().ok()? != b"Type0"
        || font.get(b"Encoding").ok()?.as_name().ok()? != b"Identity-H"
        || font.has(b"FontMatrix")
        || font.has(b"CharProcs")
        || font.has(b"Widths")
    {
        return None;
    }
    let [entry] = obj(doc, font.get(b"DescendantFonts").ok()?)?
        .as_array()
        .ok()?
        .as_slice()
    else {
        return None;
    };
    let child = dict(doc, entry)?;
    let base = font.get(b"BaseFont").ok()?.as_name().ok()?;
    let info = dict(doc, child.get(b"CIDSystemInfo").ok()?)?;
    if base.is_empty()
        || base.len() > 127
        || child.get(b"Type").ok()?.as_name().ok()? != b"Font"
        || child.get(b"Subtype").ok()?.as_name().ok()? != b"CIDFontType2"
        || child.get(b"BaseFont").ok()?.as_name().ok()? != base
        || child.get(b"CIDToGIDMap").ok()?.as_name().ok()? != b"Identity"
        || child.has(b"FontMatrix")
        || child.has(b"CharProcs")
        || info.get(b"Registry").ok()?.as_str().ok()? != b"Adobe"
        || info.get(b"Ordering").ok()?.as_str().ok()? != b"Identity"
        || info.get(b"Supplement").ok()?.as_i64().ok()? != 0
    {
        return None;
    }
    // Require positive width evidence for this exact code. Only the
    // unambiguous single-array form is considered, in constant time.
    let [first, widths] = obj(doc, child.get(b"W").ok()?)?.as_array().ok()?.as_slice() else {
        return None;
    };
    let first = u16::try_from(first.as_i64().ok()?).ok()?;
    let widths = obj(doc, widths)?.as_array().ok()?;
    let width = num(widths.get(usize::from(cid.checked_sub(first)?))?)?;
    if widths.len() > 65536 - usize::from(first) || width <= 0. || width > 8000. {
        return None;
    }
    let desc = dict(doc, child.get(b"FontDescriptor").ok()?)?;
    let name = desc.get(b"FontName").ok()?.as_name().ok()?;
    // A descriptor can carry a six-uppercase-letter subset tag while both
    // PDF font dictionaries use the same untagged name.
    if !(name == base
        || (name.len() == base.len() + 7
            && name[..6].iter().all(u8::is_ascii_uppercase)
            && name[6] == b'+'
            && &name[7..] == base))
        || desc.get(b"Type").ok()?.as_name().ok()? != b"FontDescriptor"
        || desc.has(b"FontFile")
        || desc.has(b"FontFile3")
    {
        return None;
    }
    let stream = obj(doc, desc.get(b"FontFile2").ok()?)?.as_stream().ok()?;
    if stream.content.is_empty() || stream.dict.has(b"F") {
        return None;
    }
    let advance = g.size * (width * 0.001) + g.spacing;
    envelope(
        g,
        m,
        descriptor_box(doc, desc)?,
        advance.min(0.),
        advance.max(0.),
    )
}

/// `tm` is the start of the run, before processing any TJ adjustments.
pub(super) fn bounds(
    doc: &Pdf,
    font: &Dictionary,
    g: &Graphics,
    tm: Mat,
    values: &[Object],
) -> Option<[f64; 4]> {
    if values.len() > LIMIT {
        return None;
    }
    let m = text_matrix(g, tm)?;
    let (first, widths, bbox) = metrics(doc, font)?;
    let mut n = 0usize;
    let (mut at, mut lo, mut hi) = (0f64, 0f64, 0f64);
    for value in values {
        if let Some(offset) = num(value) {
            if offset.abs() > 1e6 {
                return None;
            }
            at -= offset * 0.001 * g.size;
            lo = lo.min(at);
            hi = hi.max(at);
        } else {
            let raw = value.as_str().ok()?;
            n = n.checked_add(raw.len())?;
            if n > LIMIT {
                return None;
            }
            for &c in raw {
                let width = num(widths.get(usize::from(c.checked_sub(first)?))?)?;
                if width <= 0. || width > 8000. {
                    return None;
                }
                at += width * 0.001 * g.size
                    + g.spacing
                    + if c == b' ' { g.word_spacing } else { 0. };
                lo = lo.min(at);
                hi = hi.max(at);
            }
        }
    }
    if n == 0 {
        return None;
    }
    envelope(g, m, bbox, lo, hi)
}

fn envelope(g: &Graphics, m: Mat, [l, b, r, t]: [f64; 4], lo: f64, hi: f64) -> Option<[f64; 4]> {
    // Include the font's entire box at every pen position. Add a full em
    // to a minimum [-1, 2] em box to cover bearings, hinting and rounding.
    let left = (lo + g.size * ((l * 0.001).min(-1.) - 1.)) * g.hscale;
    let right = (hi + g.size * ((r * 0.001).max(2.) + 1.)) * g.hscale;
    let bottom = g.rise + g.size * ((b * 0.001).min(-1.) - 1.);
    let top = g.rise + g.size * ((t * 0.001).max(2.) + 1.);
    let rect = Rect::points(&[
        m.point(Point::new(left, bottom)),
        m.point(Point::new(right, bottom)),
        m.point(Point::new(right, top)),
        m.point(Point::new(left, top)),
    ])?;
    (rect.l < rect.r && rect.t < rect.b).then_some([rect.l, rect.t, rect.r, rect.b])
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Stream, dictionary};

    fn setup() -> (Pdf, Dictionary, Graphics) {
        let mut doc = Pdf::new();
        let data = doc.add_object(Stream::new(dictionary! {}, vec![0, 1, 0, 0]));
        let desc = doc.add_object(dictionary! {
            "Type"=>"FontDescriptor","FontName"=>"Test","FontFile2"=>data,
            "FontBBox"=>vec![(-100).into(),(-250).into(),1100.into(),950.into()],
            "Ascent"=>900,"Descent"=>-250
        });
        let font = dictionary! {
            "Type"=>"Font","Subtype"=>"TrueType","BaseFont"=>"Test",
            "FirstChar"=>32,"LastChar"=>33,"Widths"=>vec![250.into(),500.into()],
            "FontDescriptor"=>desc,
        };
        let mut g = Graphics::new(
            Mat::ID,
            Rect {
                l: 0.,
                t: 0.,
                r: 100.,
                b: 100.,
            },
        );
        g.size = 10.;
        (doc, font, g)
    }

    #[test]
    fn cid_text_requires_one_positioned_glyph_in_an_identified_embedded_font() {
        let (doc, simple, mut g) = setup();
        let mut desc = dict(&doc, simple.get(b"FontDescriptor").unwrap())
            .unwrap()
            .clone();
        desc.set("FontName", "ABCDEF+Test");
        let child = dictionary! {
            "Type"=>"Font", "Subtype"=>"CIDFontType2","BaseFont"=>"Test",
            "CIDToGIDMap"=>"Identity","FontDescriptor"=>desc.clone(),
            "CIDSystemInfo"=>dictionary!{
                "Registry"=>Object::string_literal("Adobe"),
                "Ordering"=>Object::string_literal("Identity"),"Supplement"=>0
            },
            "W"=>vec![12.into(),Object::Array(vec![400.into(),500.into()])]
        };
        let font = dictionary! {
            "Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"Test","Encoding"=>"Identity-H",
            "DescendantFonts"=>vec![Object::Dictionary(child.clone())]
        };
        let values = [Object::string_literal(vec![0, 13])];
        g.rise = 3.;
        g.hscale = -0.5;
        let tm = Mat([0., 1., -1., 0., 50., 60.]);
        assert_eq!(
            single_cid_bounds(&doc, &font, &g, tm, &values),
            Some([17., 42.5, 67., 70.])
        );
        assert!(bounds(&doc, &font, &g, tm, &values).is_none());
        let rejected = |font: &Dictionary, text: &[Object]| {
            assert!(single_cid_bounds(&doc, font, &g, tm, text).is_none());
        };
        for text in [
            vec![Object::string_literal(vec![0, 0])],
            vec![Object::string_literal(vec![0, 14])],
            vec![Object::string_literal(vec![0, 12, 0, 13])],
            vec![Object::string_literal("!")],
            vec![5.into(), values[0].clone()],
            vec![values[0].clone(), values[0].clone()],
        ] {
            rejected(&font, &text);
        }
        let mut vertical = font.clone();
        vertical.set("Encoding", "Identity-V");
        rejected(&vertical, &values);
        desc.set("FontName", "ABCDEf+Test");
        for (key, obj) in [
            ("CIDToGIDMap", Object::Null),
            ("BaseFont", "Other".into()),
            ("Subtype", "CIDFontType0".into()),
            ("W", Object::Array(vec![12.into(), 13.into(), 500.into()])),
            ("FontDescriptor", Object::Dictionary(desc)),
        ] {
            let mut bad = child.clone();
            bad.set(key, obj);
            let mut f = font.clone();
            f.set("DescendantFonts", vec![Object::Dictionary(bad)]);
            rejected(&f, &values);
        }
        g.finish_clip_unsafe = true;
        assert!(single_cid_bounds(&doc, &font, &g, tm, &values).is_none());
    }

    #[test]
    fn envelope_tracks_reversing_tj_offsets_word_spacing_rotation_and_rise() {
        let (doc, font, mut g) = setup();
        g.rise = 3.;
        g.spacing = 1.;
        g.word_spacing = 4.5;
        g.hscale = 0.5;
        // Pen stations 0, 6, 14, -26, -20. The start and end alone are
        // insufficient to bound the glyphs following intermediate shifts.
        let text = [
            Object::string_literal("! "),
            4000.into(),
            Object::string_literal("!"),
        ];
        let m = Mat([0., 1., -1., 0., 50., 60.]);
        assert_eq!(
            bounds(&doc, &font, &g, m, &text),
            Some([17., 37., 67., 82.])
        );
        g.hscale = -0.5;
        assert_eq!(
            bounds(&doc, &font, &g, m, &text),
            Some([17., 38., 67., 83.])
        );
    }

    #[test]
    fn unsupported_metrics_or_graphics_preserve_the_original_clipping_region() {
        let (doc, font, mut g) = setup();
        let text = [Object::string_literal("!")];
        for malformed in [
            vec![Object::string_literal("A")],
            vec![Object::Null],
            vec![Object::string_literal("!".repeat(LIMIT + 1))],
            vec![Object::Real(f32::NAN), Object::string_literal("!")],
        ] {
            assert!(bounds(&doc, &font, &g, Mat::ID, &malformed).is_none());
        }
        for (key, obj) in [
            ("FirstChar", Object::Integer(-1)),
            ("LastChar", 256.into()),
            ("Subtype", "Type3".into()),
            ("Subtype", "Type0".into()),
            ("BaseFont", "Missing".into()),
            ("FontDescriptor", Object::Null),
            ("Widths", Object::Array(vec![50.into(), 0.into()])),
        ] {
            let mut bad = font.clone();
            bad.set(key, obj);
            assert!(bounds(&doc, &bad, &g, Mat::ID, &text).is_none());
        }
        for mode in [1, 2, 3, 4, 5, 6, 7] {
            g.tr = mode;
            assert!(bounds(&doc, &font, &g, Mat::ID, &text).is_none());
        }
        g.tr = 0;
        g.masked = true;
        assert!(bounds(&doc, &font, &g, Mat::ID, &text).is_none());
    }
}
