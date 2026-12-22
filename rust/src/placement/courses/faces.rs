//! One uninterrupted pair of visible faces per candidate. Never interpolate
//! through an opening, a missing pen receipt or a staggered end. The caller
//! must independently establish the network and check the intervening space.
use crate::model::{Point, Primitive, Shape};

#[derive(Clone, Copy, Debug)]
pub(super) struct FacePair {
    pub(super) a: Point,
    pub(super) b: Point,
    pub(super) t: f64,
    pub(super) pen: f64,
    pub(super) faces: [usize; 2],
    pub(super) caps: [Option<usize>; 2],
}

#[derive(Clone, Copy)]
struct Stroke {
    a: Point,
    b: Point,
    pen: f64,
    index: usize,
}

const MAX_STROKES: usize = 1024;
const MAX_PAIRS: usize = 256;

fn paired(x: Stroke, y: Stroke, short_side: f64) -> Option<FacePair> {
    let axis = (x.b - x.a).unit();
    let (p, q) = if axis.dot(y.b - y.a) >= 0. {
        (y.a, y.b)
    } else {
        (y.b, y.a)
    };
    let pen = 0.5 * (x.pen + y.pen);
    let eps = pen * 0.01;
    let u = p - x.a;
    let v = q - x.b;
    if (x.pen - y.pen).abs() > eps
        || axis.dot(u).abs() > eps
        || axis.dot(v).abs() > eps
        || (u - v).norm() > eps
    {
        return None;
    }
    let t = 0.5 * axis.cross(u + v).abs();
    if !(3.0..=48.).contains(&(t / pen))
        || t > short_side * 0.08
        || x.a.distance(x.b).min(p.distance(q)) < 2.5 * t
    {
        return None;
    }
    Some(FacePair {
        a: (x.a + p) * 0.5,
        b: (x.b + q) * 0.5,
        t,
        pen,
        faces: [x.index, y.index],
        caps: [None; 2],
    })
}

fn cap(r: Stroke, pair: &FacePair, at: Point) -> bool {
    let axis = (pair.b - pair.a).unit();
    let off = Point::new(-axis.y, axis.x) * (pair.t * 0.5);
    let eps = 0.02 * pair.pen;
    (pair.pen - r.pen).abs() <= eps
        && [off, off * -1.]
            .iter()
            .any(|&n| (at + n).distance(r.a) <= eps && (at - n).distance(r.b) <= eps)
}

fn supported_tips(pairs: &[FacePair]) -> usize {
    let mut n = 0;
    for p in pairs {
        let axis = (p.b - p.a).unit();
        for (i, at) in [p.a, p.b].into_iter().enumerate() {
            if p.caps[i].is_some() {
                continue;
            }
            if pairs.iter().any(|q| {
                let u = (q.b - q.a).unit();
                let eps = 0.02 * p.pen;
                axis.dot(u).abs() < 0.001
                    && u.cross(at - q.a).abs() <= eps
                    && u.dot(at - q.a) >= -eps
                    && u.dot(at - q.b) <= eps
            }) {
                n += 1;
            }
        }
    }
    n
}

pub(super) fn collect(
    primitives: &[Primitive],
    width: f64,
    height: f64,
    allow_detached_detail: bool,
) -> Result<Vec<FacePair>, &'static str> {
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("invalid_page_size");
    }
    let inside = |p: Point| (0.0..=width).contains(&p.x) && (0.0..=height).contains(&p.y);
    let mut strokes = vec![];
    for (index, p) in primitives.iter().enumerate() {
        let Shape::Line { start: a, end: b } = p.shape else {
            continue;
        };
        // Native PDF import drops the pen when source ink is masked,
        // dashed, erased or otherwise indeterminate.
        let Some(pen) = p.stroke_width else { continue };
        if !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
            || !inside(a)
            || !inside(b)
            || !pen.is_finite()
            || pen <= 0.
            || a.distance(b) < 3. * pen
        {
            continue;
        }
        strokes.push(Stroke { a, b, pen, index });
        if strokes.len() > MAX_STROKES {
            return Err("stroke_budget");
        }
    }
    let Some(heaviest) = strokes.iter().map(|l| l.pen).max_by(f64::total_cmp) else {
        return Err("no_visible_faces");
    };
    strokes.retain(|l| l.pen >= 0.99 * heaviest);
    if strokes.len() < 8 {
        return Err("insufficient_heavy_faces");
    }
    match pair_strokes(&strokes, width.min(height)) {
        Err("competing_face_pairs") if allow_detached_detail => {
            // Do not reweigh the eligible pens on a subset. A competing rail
            // on the floor itself must still bar every ambiguous pair.
            let (axis, stop, plan) = super::isolation::plain_detail_separator(primitives, heaviest)
                .ok_or("competing_face_pairs")?;
            let mut halves = [vec![], vec![]];
            for s in strokes {
                halves[usize::from([s.a.x, s.a.y][axis] > stop)].push(s);
            }
            if !matches!(
                pair_strokes(&halves[1 - plan], width.min(height)),
                Err("competing_face_pairs")
            ) {
                return Err("competing_face_pairs");
            }
            pair_strokes(&halves[plan], width.min(height))
        }
        r => r,
    }
}

fn pair_strokes(strokes: &[Stroke], short: f64) -> Result<Vec<FacePair>, &'static str> {
    if strokes.len() < 8 {
        return Err("insufficient_heavy_faces");
    }
    let mut used = vec![false; strokes.len()];
    let mut pairs = vec![];
    for (i, &x) in strokes.iter().enumerate() {
        for (j, &y) in strokes.iter().enumerate().skip(i + 1) {
            let Some(mut pair) = paired(x, y, short) else {
                continue;
            };
            // Multiple possible pairings (e.g. three window rails) do not
            // establish a unique structural thickness. Abstain on conflict.
            if used[i] || used[j] {
                return Err("competing_face_pairs");
            }
            if pairs.len() >= MAX_PAIRS {
                return Err("face_pair_budget");
            }
            used[i] = true;
            used[j] = true;
            for (end, at) in [pair.a, pair.b].into_iter().enumerate() {
                for (k, &l) in strokes.iter().enumerate() {
                    if cap(l, &pair, at) {
                        if used[k] || pair.caps[end].is_some() {
                            return Err("ambiguous_jamb_cap");
                        }
                        used[k] = true;
                        pair.caps[end] = Some(l.index);
                    }
                }
            }
            pairs.push(pair);
        }
    }
    // A repeated bold convention should explain nearly all of the strong
    // ink. Grids spanning through each other have no actual tips on axis.
    if pairs.len() < 4
        || used.iter().filter(|&&x| x).count() * 8 < used.len() * 7
        || supported_tips(&pairs) < 2
    {
        return Err("insufficient_paired_support");
    }
    Ok(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(segments: &[(Point, Point)], scale: f64, angle: f64) -> Vec<Primitive> {
        let (s, c) = angle.sin_cos();
        let at = |p: Point| Point::new(300. + p.x * c - p.y * s, 300. + p.x * s + p.y * c) * scale;
        segments
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| {
                let [start, end] = if i % 2 == 0 { [a, b] } else { [b, a] };
                Primitive {
                    id: format!("pdf:p1:path:{}:subpath:1", i + 1),
                    layer: None,
                    layer_category_override: None,
                    stroke_width: Some(0.5 * scale),
                    shape: Shape::Line {
                        start: at(start),
                        end: at(end),
                    },
                }
            })
            .collect()
    }

    fn plan() -> Vec<(Point, Point)> {
        let p = Point::new;
        vec![
            (p(0., -5.), p(50., -5.)),
            (p(0., 5.), p(50., 5.)),
            (p(95., -5.), p(170., -5.)),
            (p(95., 5.), p(170., 5.)),
            (p(50., -5.), p(50., 5.)),
            (p(95., -5.), p(95., 5.)),
            (p(-5., 0.), p(-5., 120.)),
            (p(5., 0.), p(5., 120.)),
            (p(165., 0.), p(165., 120.)),
            (p(175., 0.), p(175., 120.)),
            (p(0., 115.), p(170., 115.)),
            (p(0., 125.), p(170., 125.)),
        ]
    }

    #[test]
    fn interrupted_faces_keep_each_jamb_and_the_actual_gap() {
        for scale in [0.017, 1., 7.] {
            let quarter = std::f64::consts::FRAC_PI_2;
            for angle in [0., 0.41, quarter, 2. * quarter, 3. * quarter] {
                let lines = draw(&plan(), scale, angle);
                let pairs = collect(&lines, 600. * scale, 600. * scale, true).unwrap();
                assert_eq!(pairs.len(), 5);
                assert_eq!(pairs[0].faces, [0, 1]);
                assert_eq!(pairs[1].faces, [2, 3]);
                assert_eq!(pairs[0].caps, [None, Some(4)]);
                assert_eq!(pairs[1].caps, [Some(5), None]);
                assert!((pairs[0].b.distance(pairs[1].a) / scale - 45.).abs() < 1e-8);
                assert!((pairs[0].t / scale - 10.).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn missing_pen_or_short_face_cannot_support_full_stock() {
        let mut source = plan();
        for erased in [true, false] {
            if !erased {
                source[1].1.x -= 5.;
            }
            let mut lines = draw(&source, 1., 0.);
            if erased {
                lines[1].stroke_width = None;
            }
            let pairs = collect(&lines, 600., 600., true).unwrap_or_default();
            assert!(pairs.iter().all(|p| !p.faces.contains(&0)));
        }
    }

    #[test]
    fn third_rail_and_grids_are_ambiguous_even_with_regular_pens() {
        let p = Point::new;
        let mut source = plan();
        source.push((p(0., 0.), p(50., 0.)));
        assert!(collect(&draw(&source, 1., 0.), 600., 600., true).is_err());
        let mut grid = vec![];
        for q in [20., 30., 90., 100.] {
            grid.push((p(q, 0.), p(q, 145.)));
            grid.push((p(0., q), p(145., q)));
        }
        assert!(collect(&draw(&grid, 1., 0.73), 600., 600., true).is_err());
    }
}
