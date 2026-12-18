//! The saved evidence must be self-consistent across rotation, mask holes,
//! finite paper gaps and an independently measured pair of opposite walls.
use openplantrace_rs::{
    input::raster::{PdfInput, RasterBand},
    model::{Point, Primitive, Shape},
};
use serde_json::json;

fn observation(vertical: bool) -> (PdfInput, Vec<Primitive>) {
    let pt = |a, c| {
        if vertical {
            Point::new(c, a)
        } else {
            Point::new(a, c)
        }
    };
    let source = |id: &str, shape| Primitive {
        id: id.into(),
        layer: None,
        layer_category_override: None,
        stroke_width: None,
        shape,
    };
    let mut sources = vec![source(
        "tile",
        Shape::Image {
            min: pt(0., 0.),
            max: pt(800., 800.),
        },
    )];
    for (a, room, area) in [(180., "Study", "18 m²"), (630., "Bedroom", "21 m²")] {
        for (c, value) in [(370., room), (382., area)] {
            sources.push(source(
                value,
                Shape::Text {
                    at: pt(a, c),
                    height: 10.,
                    value: value.into(),
                },
            ));
        }
    }
    let mut bands = vec![];
    let mut names = vec![];
    let mut rows = vec![];
    for (i, level) in [120., 660.].into_iter().enumerate() {
        let ids = [format!("raster:face:{i}a"), format!("raster:face:{i}b")];
        for (name, c) in ids.iter().zip([level - 6., level + 6.]) {
            sources.push(source(
                name,
                Shape::Line {
                    start: pt(300., c),
                    end: pt(500., c),
                },
            ));
            names.push(name.clone());
        }
        bands.push(RasterBand {
            hatch: None,
            face_source_ids: ids,
            start: pt(300., level),
            end: pt(500., level),
            thickness: 12.,
            dark_fraction: 1.,
            mean_luma: 140.,
            boundary_coverage: [1., 1.],
            width_pixels: 12.,
        });
        for (start, end, body) in [(265, 535, false), (80, 230, true)] {
            let near = if i == 0 { 126 } else { 654 };
            let pad = if body { 0 } else { 2 };
            let (lo, hi) = if i == 0 {
                (near - 12, near + pad)
            } else {
                (near - pad, near + 12)
            };
            let [x, y, u, v] = if vertical {
                [lo, start, hi, end]
            } else {
                [start, lo, end, hi]
            };
            let mut ink = vec![];
            let mut luma = vec![];
            for row in y..v {
                for col in x..u {
                    let cross = if vertical { col } else { row };
                    let k = if i == 0 {
                        near - 1 - cross
                    } else {
                        cross - near
                    };
                    ink.push(k >= 0);
                    luma.push(match k {
                        ..0 => 238,
                        0 => 125,
                        11 => 60,
                        _ => 160,
                    });
                }
            }
            rows.push(json!({"bandIndex":i,"oppositeIndex":1-i,"bodyOnly":body,
                "patch":{"bounds":[x,y,u,v],"luma":luma,"neutralInk":ink}}));
        }
    }
    let input = serde_json::from_value(json!({"route":"mixed","analysisRevision":2,
        "vectorPrimitiveCount":0,"sourceImageIds":["tile"],"imageCoverage":1.,
        "renderWidth":800,"renderHeight":800,"threshold":174,"rasterSourceIds":names,
        "bands":bands,"rasterParallelStrips":rows}))
    .unwrap();
    (input, sources)
}

#[test]
fn raster_band_width_and_source_inventory_are_independent_of_orientation() {
    use openplantrace_rs::input::raster::validate;
    for vertical in [false, true] {
        let (mut input, mut sources) = observation(vertical);
        // A real native line is required on a mixed page.
        let mut line = sources.last().unwrap().clone();
        line.id = "witness".into();
        line.shape = Shape::Line {
            start: Point::new(1., 1.),
            end: Point::new(10., 10.),
        };
        sources.push(line);
        input.vector_primitive_count = 1;
        validate(&input, &sources, 800., 800.).unwrap();
        for case in 0..8 {
            let (mut altered, mut raw) = (input.clone(), sources.clone());
            let proof = &mut altered.raster_parallel_strips;
            match case {
                0 => proof[0].patch.neutral_ink[650] = false,
                1 => proof[1].patch.luma[0] = 98,
                2 => proof[1].patch.bounds[0] = u32::MAX,
                3 => proof.push(proof[1].clone()),
                4 => {
                    proof.remove(0);
                }
                5 => {
                    raw.remove(2);
                }
                6 => proof[0].opposite_index = 0,
                _ => altered.bands[0].mean_luma = 85.,
            }
            assert!(
                validate(&altered, &raw, 800., 800.).is_err(),
                "{vertical} case {case}"
            );
        }
    }
}
