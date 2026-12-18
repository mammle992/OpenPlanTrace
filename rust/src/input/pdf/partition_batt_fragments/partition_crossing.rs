//! One partition drawn across another can mask exactly one short transverse
//! junction. Only the two untouched ends supply longitudinal wall evidence.
use super::*;

pub(super) fn station(s: &Stock, outline: [Point; 4]) -> Option<[f64; 4]> {
    let p = outline.map(|v| s.local(v));
    let (mut lo, mut hi, mut near, mut far) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for (a, b) in p.into_iter().zip(p.into_iter().cycle().skip(1)) {
        let delta = b - a;
        if delta.x.abs().min(delta.y.abs()) > s.eps {
            return None;
        }
        lo = lo.min(a.x);
        hi = hi.max(a.x);
        near = near.min(a.y);
        far = far.max(a.y);
    }
    let extends = (near.abs() <= s.eps && far >= 1.2 * s.depth)
        || ((far - s.depth).abs() <= s.eps && near <= -0.2 * s.depth);
    (extends && lo > 2. * s.depth && hi < s.length - 2. * s.depth && hi - lo <= 1.5 * s.depth)
        .then_some([lo, hi, near, far])
}

// A few tiny internal, non-erasing dimension tips can annotate the core.
// A white mask, an arrow touching a face or a generic triangle cannot.
pub(super) fn dimension_arrow(
    seed: &Seed,
    layer: Option<&str>,
    paths: &[Subpath],
    g: &Graphics,
) -> bool {
    let [path] = paths else { return false };
    if seed.arrows >= 4
        || seed.partition != seed.tile.layer
        || path.curves != 0
        || g.opaque_native_ink().is_none()
        || super::super::white_nested::white(g)
        || g.finish_clip_unsafe
        || g.uncertain_clip.is_some()
        || !layer.is_some_and(|l| {
            l.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .any(|s| {
                    matches!(
                        s,
                        "dimension"
                            | "dimensions"
                            | "dim"
                            | "dims"
                            | "målsetting"
                            | "målsettinger"
                            | "maalsetting"
                    )
                })
        })
    {
        return false;
    }
    let Some([a, b, c]) = super::super::rectangular_remainders::convex_ring(&path.ps) else {
        return false;
    };
    let s = &seed.stock;
    let [a, b, c] = [*a, *b, *c].map(|p| s.local(p));
    if [a, b, c]
        .iter()
        .any(|p| p.x <= s.eps || p.x >= s.length - s.eps || p.y <= s.eps || p.y >= s.depth - s.eps)
    {
        return false;
    }
    let mut edges = [a.distance(b), b.distance(c), c.distance(a)];
    edges.sort_by(f64::total_cmp);
    edges[2] < 0.8 * s.depth && edges[0] < 0.65 * edges[1] && edges[2] - edges[1] < 0.01 * edges[1]
}

pub(super) fn append(seed: Seed, tiles: &mut Vec<MaterialTile>) {
    let s = &seed.stock;
    if seed.masks.len() != 3 {
        return;
    }
    let mut masks: Vec<_> = seed
        .masks
        .iter()
        .filter_map(|m| Some((station(s, m.outline)?, m)))
        .collect();
    masks.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    let [(a, _), (b, anchor), (c, _)] = masks.as_slice() else {
        return;
    };
    let gauge = b[1] - b[0];
    if !tiles.iter().any(|t| {
        t.id == anchor.source_id
            && t.layer == seed.tile.layer
            && t.outline == anchor.outline
            && t.repeat.unit().dot(s.axis).abs() < 1e-6
    }) || (a[1] - b[0]).abs().max((b[1] - c[0]).abs()) > s.eps
        || [a, c].into_iter().any(|v| {
            (v[2] - b[2]).abs().max((v[3] - b[3]).abs()) > s.eps || v[1] - v[0] > 0.2 * gauge
        })
        || !(0.65 * s.depth..=1.5 * s.depth).contains(&gauge)
    {
        return;
    }
    let parts = [s.piece(0., a[0]), s.piece(c[1], s.length)];
    if tiles.iter().any(|t| {
        parts
            .iter()
            .any(|part| material::overlaps(&t.outline, part))
    }) {
        return;
    }
    for (part, suffix) in parts.into_iter().zip([":crossing-a", ":crossing-b"]) {
        let mut t = seed.tile.clone();
        t.id.push_str(suffix);
        t.outline = part;
        tiles.push(t);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::Mat;
    use super::*;

    fn stock() -> (Seed, MaterialTile) {
        let p = Point::new;
        let rect = |a, b, c, d| [p(a, c), p(b, c), p(b, d), p(a, d)];
        let tile = MaterialTile {
            id: "batt".into(),
            layer: Some("Interior partition".into()),
            outline: rect(10., 170., 30., 40.),
            origin: p(10., 30.),
            repeat: p(10., 0.),
            across: p(0., 10.),
            strokes: vec![],
        };
        let mut tracker = Tracker::interior_ends();
        tracker.add(&tile);
        let mut seed = tracker.seeds.remove(0);
        seed.partition = tile.layer.clone();
        seed.masks = vec![
            PartitionMask {
                source_id: "back".into(),
                outline: rect(80., 81., 26., 40.),
            },
            PartitionMask {
                source_id: "front".into(),
                outline: rect(91., 92., 26., 40.),
            },
            PartitionMask {
                source_id: "pier".into(),
                outline: rect(81., 91., 26., 40.),
            },
        ];
        let pier = MaterialTile {
            id: "pier".into(),
            outline: seed.masks[2].outline,
            repeat: p(0., 10.),
            across: p(10., 0.),
            ..tile
        };
        (seed, pier)
    }

    #[test]
    fn accepts_only_one_fully_covered_structural_crossing() {
        for case in 0..5 {
            let (mut seed, mut pier) = stock();
            match case {
                0 => (),
                1 => pier.id = "unrelated".into(),
                2 => pier.repeat = Point::new(10., 0.),
                3 => {
                    seed.masks[0].outline[1].x -= 0.2;
                    seed.masks[0].outline[2].x -= 0.2;
                }
                _ => {
                    seed.masks[1].outline[2].y -= 1.;
                    seed.masks[1].outline[3].y -= 1.;
                }
            }
            let mut tiles = vec![pier];
            append(seed, &mut tiles);
            if case == 0 {
                assert_eq!(tiles.len(), 3);
                assert_eq!(tiles[1].outline[1], Point::new(80., 30.));
                assert_eq!(tiles[2].outline[0], Point::new(92., 30.));
            } else {
                assert_eq!(tiles.len(), 1);
            }
        }
    }

    #[test]
    fn only_small_internal_dimension_arrowheads_survive() {
        let p = Point::new;
        let (seed, _) = stock();
        let mut g = Graphics::new(Mat::ID, Rect::points(&seed.tile.outline).unwrap());
        let mut path = Subpath {
            ps: vec![p(35., 35.), p(40., 36.), p(40., 34.)],
            closed: true,
            lines: 3,
            curves: 0,
            curve_bounds: None,
        };
        let accepted = |layer, p: &Subpath, g: &Graphics| {
            dimension_arrow(&seed, Some(layer), std::slice::from_ref(p), g)
        };
        assert!(accepted("a-dimension", &path, &g));
        assert!(!accepted("furniture", &path, &g));
        path.ps[1].y = 40.;
        assert!(!accepted("a-dimension", &path, &g));
        path.ps[1].y = 36.;
        g.fill_ink = Some(visibility::NativeInk::Gray([1f64.to_bits()]));
        assert!(!accepted("a-dimension", &path, &g));
    }
}
