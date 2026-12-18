use super::*;

const W: usize = 320;
const H: usize = 80;
fn image<F: Fn(usize, usize) -> bool>(pixel: F) -> (Vec<Primitive>, Vec<RasterBand>) {
    let mut ink = vec![false; W * H];
    for t in 20..300 {
        for c in 30..46 {
            ink[c * W + t] = pixel(t, c - 30);
        }
    }
    let gray: Vec<_> = ink.iter().map(|&v| if v { 0 } else { 255 }).collect();
    let mut primitives: Vec<_> = [(30., 20., 300.), (46., 22., 66.), (46., 210., 253.)]
        .into_iter()
        .enumerate()
        .map(|(i, (y, a, b))| Primitive {
            id: format!("raster:face:{}", i + 1),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Line {
                start: Point::new(a * 0.5, y * 0.25),
                end: Point::new(b * 0.5, y * 0.25),
            },
        })
        .collect();
    let mut bands = vec![];
    recover(
        [W, H],
        [0.5, 0.25],
        &ink,
        &gray,
        &mut primitives,
        &mut bands,
        [100, 100],
    );
    let counts = [primitives.len(), bands.len()];
    recover(
        [W, H],
        [0.5, 0.25],
        &ink,
        &gray,
        &mut primitives,
        &mut bands,
        [100, 100],
    );
    assert_eq!(
        [primitives.len(), bands.len()],
        counts,
        "existing stock has priority"
    );
    (primitives, bands)
}

#[test]
fn hatch_on_both_sides_of_an_open_door_stays_separate() {
    let (primitives, bands) =
        image(|t, c| !(124..174).contains(&t) && (c == 0 || c == 15 || (t + c) % 8 < 3));
    assert_eq!(bands.len(), 2);
    assert_eq!(primitives.len(), 7);
    assert!(bands.iter().all(|b| {
        b.thickness == 4.
            && b.width_pixels == 16.
            && b.start.y == 9.5
            && b.face_source_ids
                .iter()
                .all(|id| id.starts_with("raster:trace:"))
    }));
    assert!(bands.iter().any(|b| b.end.x == 62.));
    assert!(bands.iter().any(|b| b.start.x == 87.));
}

#[test]
fn fill_survives_a_chipped_edge_but_not_an_empty_section() {
    let (_, bands) = image(|t, c| t != 142 && !(c < 3 && t == 72));
    assert_eq!(bands.len(), 2);
    assert!(bands.iter().any(|b| b.start.x == 10. && b.end.x == 71.));
    assert!(bands.iter().any(|b| b.start.x == 71.5 && b.end.x == 150.));
}

#[test]
fn parallel_pens_glazing_and_stair_treads_do_not_witness_a_wall() {
    for pattern in 0..3 {
        let (_, bands) = image(|t, c| {
            !(2..14).contains(&c)
                || match pattern {
                    0 => false,
                    1 => (6..10).contains(&c),
                    _ => t % 12 < 2,
                }
        });
        assert!(bands.is_empty());
    }
}

#[test]
fn a_long_solid_cannot_hide_a_short_glazed_opening() {
    let (_, bands) =
        image(|t, c| !(123..150).contains(&t) || c == 0 || c == 15 || (7..9).contains(&c));
    assert!(bands.is_empty());
}

#[test]
fn terminal_sash_and_crossbar_do_not_extend_a_solid() {
    let (_, bands) = image(|t, c| t < 290 || c == 0 || c == 15 || c == 7 || t == 297);
    assert_eq!(bands.len(), 1);
    assert_eq!(bands[0].end.x, 145.);
}
