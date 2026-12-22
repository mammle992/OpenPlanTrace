//! Work in the unrotated crop's pixel lattice, then change coordinates once.
//! A half-open pixel interval reflects about the image extent, while its
//! individual sample indices reflect about extent - 1.
use super::{Point, Shape, extract, render::RasterImage};

pub(super) fn index(i: usize, w: usize, h: usize, turns: u8) -> usize {
    let (x, y) = (i % w, i / w);
    match turns {
        1 => x * h + h - 1 - y,
        2 => w * h - 1 - i,
        3 => (w - 1 - x) * h + y,
        _ => i,
    }
}

fn project(e: &mut extract::Extracted, [w, h]: [f64; 2], turns: u8) {
    let rotate = |p: Point| match turns {
        1 => Point::new(h - p.y, p.x),
        2 => Point::new(w - p.x, h - p.y),
        3 => Point::new(p.y, w - p.x),
        _ => p,
    };
    for p in &mut e.primitives {
        if let Shape::Line { start, end } = &mut p.shape {
            *start = rotate(*start);
            *end = rotate(*end);
            // Raster rails are undirected. Several consumers walk from
            // low to high pixel index to measure finite window frames.
            let d = *end - *start;
            if (if d.x.abs() > d.y.abs() { d.x } else { d.y }) < 0. {
                std::mem::swap(start, end);
            }
        }
    }
    for b in &mut e.bands {
        let d = b.end - b.start;
        let vertical = d.x.abs() < d.y.abs();
        b.start = rotate(b.start);
        b.end = rotate(b.end);
        // Faces, samples and pen extents share a low-to-high cross axis.
        if turns == 2 || (turns == 1 && !vertical) || (turns == 3 && vertical) {
            b.face_source_ids.swap(0, 1);
            b.boundary_coverage.swap(0, 1);
            if let Some(h) = &mut b.hatch {
                h.face_ink_half_widths_pixels.swap(0, 1);
            }
        }
    }
}

pub(super) fn extract(
    img: &mut RasterImage,
    page: [f64; 2],
    turns: u8,
    display_mask: Option<&[bool]>,
    pure_raster: bool,
) -> Result<extract::Extracted, String> {
    let [w, h] = [img.width, img.height];
    let source_size = if turns % 2 == 1 {
        [page[1], page[0]]
    } else {
        page
    };
    let measure = |im: &RasterImage, [x, y]: [f64; 2], mask: Option<&[bool]>| {
        extract::extract_with_residual_hatch(
            im.width,
            im.height,
            &im.rgba,
            x,
            y,
            mask,
            true,
            true,
            pure_raster,
        )
    };
    if turns == 0 {
        return measure(img, page, display_mask);
    }
    let mask = display_mask.map(|m| {
        (0..w * h)
            .map(|i| m[index(i, w, h, turns)])
            .collect::<Vec<_>>()
    });
    let mut e = measure(img, source_size, mask.as_deref())?;
    drop(mask);
    let mut rgba = vec![0; img.rgba.len()];
    for (i, src) in img.rgba.chunks_exact(4).enumerate() {
        let j = index(i, w, h, turns) * 4;
        rgba[j..j + 4].copy_from_slice(src);
    }
    img.rgba = rgba;
    if turns % 2 == 1 {
        img.width = h;
        img.height = w;
    }
    // Complex course receipts encode oriented patch order, not just points.
    // Re-measure those witnesses from these same pixels in the display frame.
    if !e.raster_course_receipts.is_empty()
        || !e.raster_face_continuations.is_empty()
        || !e.raster_hinged_doors.is_empty()
        || !e.raster_framed_doors.is_empty()
        || !e.raster_window_frames.is_empty()
        || !e.raster_jamb_stocks.is_empty()
        || !e.raster_narrow_courses.is_empty()
        || !e.raster_section_courses.is_empty()
        || !e.raster_jamb_returns.is_empty()
        || !e.raster_aligned_courses.is_empty()
        || !e.raster_corner_courses.is_empty()
        || !e.raster_transverse_courses.is_empty()
        || !e.raster_interrupted_courses.is_empty()
    {
        drop(e);
        return measure(img, page, display_mask);
    }
    project(&mut e, source_size, turns);
    if !e.pixel_swings.is_empty() {
        let (luma, ink) = extract::luma_and_ink(&img.rgba, display_mask);
        e.pixel_swings = crate::openings::pixel_swings::collect(
            [img.width, img.height],
            [page[0] / img.width as f64, page[1] / img.height as f64],
            &ink,
            &luma,
            &e.primitives,
            &e.bands,
        );
    }
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracting_a_quarter_turn_preserves_band_order_and_pixels() {
        let w = 803;
        let h = 601;
        let mut rgba = vec![255; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                if ((200..212).contains(&y) && (30..700).contains(&x))
                    || ((740..752).contains(&x) && (30..560).contains(&y))
                {
                    rgba[4 * (y * w + x)..4 * (y * w + x) + 3].fill(100);
                }
            }
        }
        let mut reference = vec![];
        for turns in 0..4 {
            let mut img = RasterImage {
                width: w,
                height: h,
                rgba: rgba.clone(),
            };
            let dims = if turns % 2 == 1 {
                [h as f64, w as f64]
            } else {
                [w as f64, h as f64]
            };
            let extracted = extract(&mut img, dims, turns, None, true).unwrap();
            assert!(!extracted.bands.is_empty());
            if turns == 0 {
                reference = extracted.bands.clone();
            }
            assert_eq!(extracted.bands.len(), reference.len());
            for (b, a) in extracted.bands.iter().zip(&reference) {
                assert_eq!(b.thickness, a.thickness);
                let mut expected = a.start;
                let mut height = h as f64;
                for i in 0..turns {
                    expected = Point::new(height - expected.y, expected.x);
                    height = if i % 2 == 0 { w as f64 } else { h as f64 };
                }
                assert_eq!(b.start, expected);
                let lane = |id: &str| {
                    let p = extracted.primitives.iter().find(|p| p.id == id).unwrap();
                    let Shape::Line { start, .. } = p.shape else {
                        panic!()
                    };
                    if b.start.x == b.end.x {
                        start.x
                    } else {
                        start.y
                    }
                };
                assert!(lane(&b.face_source_ids[0]) < lane(&b.face_source_ids[1]));
            }
            for i in 0..w * h {
                let k = index(i, w, h, turns);
                assert_eq!(img.rgba[4 * k], rgba[4 * i]);
                assert_eq!(index(k, img.width, img.height, (4 - turns) % 4), i);
            }
        }
    }
}
