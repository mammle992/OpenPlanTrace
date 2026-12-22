//! Additional evidence for units repeated along a single aisle, irregular
//! bays and short crosspieces. A similar outline alone carries no weight.
use super::{EPS, Point, Shape, Wall};

#[derive(Debug)]
pub(super) struct Profile {
    // Intervals include the bays between the outermost dividers and the
    // two end caps. Compare in either order for mirrored or reversed units.
    bays: Vec<f64>,
    rim: f64,
    pen: f64,
    projection: f64,
}

impl Profile {
    pub(super) fn needs_grid(&self) -> bool {
        self.projection > EPS
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        if self.bays.len() != other.bays.len()
            || self.needs_grid() != other.needs_grid()
            || (self.projection - other.projection).abs() > EPS
            || (self.pen - other.pen).abs() > EPS * self.pen.min(other.pen)
            || (self.rim - other.rim).abs() > EPS * self.rim.min(other.rim)
        {
            return false;
        }
        let near = |(a, b): (&f64, &f64)| (a - b).abs() <= EPS;
        self.bays.iter().zip(&other.bays).all(near)
            || self.bays.iter().zip(other.bays.iter().rev()).all(near)
    }
}

pub(super) fn profile(
    w: &Wall,
    outline: &Shape,
    rim: f64,
    lines: &[(Point, Point, f64)],
) -> Option<Profile> {
    let axis = (w.end - w.start).unit();
    let length = w.start.distance(w.end) / w.thickness;
    let local = |p: Point| {
        let v = (p - w.start) * (1. / w.thickness);
        Point::new(v.dot(axis), axis.cross(v))
    };
    // One independently closed perimeter. Never infer missing sides from
    // the ends of wall faces, or a box assembled from unrelated strokes.
    let Shape::Polyline {
        points,
        closed,
        filled: false,
    } = outline
    else {
        return None;
    };
    let corners = match points.as_slice() {
        [a, b, c, d] if *closed => [*a, *b, *c, *d],
        [a, b, c, d, e] if a == e => [*a, *b, *c, *d],
        _ => return None,
    }
    .map(local);
    let mut seen = [false; 4];
    for (i, p) in corners.iter().enumerate() {
        let q = corners[(i + 1) % 4];
        let side = usize::from(p.x > length * 0.5) * 2 + usize::from(p.y > 0.);
        if seen[side]
            || p.x.abs().min((length - p.x).abs()) > EPS
            || (p.y.abs() - 0.5).abs() > EPS
            || ((p.x - q.x).abs() <= EPS) == ((p.y - q.y).abs() <= EPS)
        {
            return None;
        }
        seen[side] = true;
    }
    let mut stations = Vec::new();
    let mut detail = None::<(f64, f64)>;
    for &(a, b, pen) in lines {
        let (a, b) = (local(a), local(b));
        // An interior rail or backing face is evidence against an array
        // of simple divided units, even with matching transverse lines.
        if (a.y - b.y).abs() <= EPS
            && a.y.abs() < 0.5 - EPS
            && (a.x.max(b.x).min(length) - a.x.min(b.x).max(0.)) >= length * 0.5
        {
            return None;
        }
        if (a.x - b.x).abs() > EPS
            || a.x <= EPS
            || a.x >= length - EPS
            || a.y.min(b.y) > -0.5 + EPS
            || a.y.max(b.y) < 0.5 - EPS
        {
            continue;
        }
        // Repeated hatch, grid lines and through-wall dimensions must not
        // act as dividers. Only allow the same short reveal on both sides,
        // with matching units on both axes for any projecting crosspieces.
        let projection = ((a.y - b.y).abs() - 1.) * 0.5;
        if pen >= rim * 0.8 || (a.y + b.y).abs() > EPS || projection > 0.5 || stations.len() >= 64 {
            return None;
        }
        let (width, overhang) = *detail.get_or_insert((pen, projection));
        if (pen - width).abs() > EPS * width || (projection - overhang).abs() > EPS {
            return None;
        }
        stations.push((a.x + b.x) * 0.5);
    }
    let (pen, projection) = detail?;
    stations.sort_unstable_by(f64::total_cmp);
    stations.dedup_by(|a, b| (*a - *b).abs() <= EPS);
    if stations.len() < 4 {
        return None;
    }
    let mut last = 0.;
    for position in &mut stations {
        let x = *position;
        *position = x - last;
        last = x;
    }
    stations.push(length - last);
    if !stations.iter().all(|v| (0.75..=3.).contains(v)) {
        return None;
    }
    Some(Profile {
        bays: stations,
        rim,
        pen,
        projection,
    })
}
