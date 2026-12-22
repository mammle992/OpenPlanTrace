//! Repeated section profiles with a measured mitre at each end of a
//! facade. The two skins must be independently drawn. Never turn the
//! intervening hatch or the overlapping candidate axes into extra walls.
use super::{BodyEvidence, PageScan, Primitive, Shape, Strip, Wall};

#[derive(Clone, Copy)]
struct Rail {
    i: usize,
    v: bool,
    x: f64,
    lo: f64,
    hi: f64,
}
fn rail(i: usize, p: &Primitive) -> Option<Rail> {
    if !p.id.starts_with("pdf:") {
        return None;
    }
    let Shape::Line { start, end } = p.shape else {
        return None;
    };
    let (v, x, a, b) = if start.x == end.x {
        (true, start.x, start.y, end.y)
    } else if start.y == end.y {
        (false, start.y, start.x, end.x)
    } else {
        return None;
    };
    Some(Rail {
        i,
        v,
        x,
        lo: a.min(b),
        hi: a.max(b),
    })
}

struct Section {
    wall: Strip,
    pair: [usize; 2],
    proof: Vec<usize>,
    layers: [f64; 7],
    sign: f64,
}

// The insulation has a finite visible stroke width. Require repeated
// diagonals of both slopes throughout the actual common span.
fn lining(ink: &[Primitive], s: Strip, near: f64, far: f64) -> Option<Vec<usize>> {
    let core = (near - far).abs();
    let n = ((s.hi - s.lo) / s.t).floor() as usize;
    let mut stations = vec![[None, None]; n];
    for (i, p) in ink.iter().enumerate() {
        let Shape::Line { start, end } = p.shape else {
            continue;
        };
        let Some(pen) = p.stroke_width else { continue };
        if !p.id.starts_with("pdf:") {
            continue;
        }
        let (a, b) = s.xy(start);
        let (c, d) = s.xy(end);
        let across = (d - b).abs();
        let along = (a - c).abs();
        if !(0.01..0.08).contains(&(pen / core))
            || !(0.5..0.8).contains(&(across / core))
            || !(0.07..0.3).contains(&(along / across))
            || a.min(c) < s.lo
            || a.max(c) > s.hi
            || b.min(d) <= near.min(far)
            || b.max(d) >= near.max(far)
        {
            continue;
        }
        let index = (((a - s.lo) / (s.hi - s.lo)) * n as f64) as usize;
        let side = usize::from((a - c) * (d - b) > 0.);
        stations[index.min(n - 1)][side].get_or_insert(i);
    }
    stations.into_iter().flatten().collect()
}

fn profile(ink: &[Primitive], lines: &[Rail], a: Rail, b: Rail) -> Option<Section> {
    let t = (b.x - a.x).abs();
    let sign = (b.x - a.x).signum();
    if a.v != b.v
        || t <= 0.
        || a.lo > b.lo
        || a.hi < b.hi
        || !(12.0..=70.).contains(&((b.hi - b.lo) / t))
    {
        return None;
    }
    let eps = 0.001 * t;
    // Several exports repeat a full uncut reference line before the
    // physical jambs. Reject any shorter edge starting partway into
    // the mitre rather than at the corner or at a genuine clear break.
    if (b.lo - a.lo).min(a.hi - b.hi) < t - eps {
        return None;
    }
    let end = if (a.lo + t - b.lo).abs() < eps {
        false
    } else if (a.hi - t - b.hi).abs() < eps {
        true
    } else {
        return None;
    };
    let mut proof = vec![];
    for r in [a, b] {
        let along = if end { r.hi } else { r.lo };
        let returning = lines.iter().find(|q| {
            q.v != r.v
                && (q.x - along).abs() < eps
                && q.hi - q.lo > 3. * t
                && ((if sign > 0. { q.lo } else { q.hi }) - r.x).abs() < eps
        })?;
        proof.push(returning.i);
    }
    // Independent parallel strokes cover the whole proposed section.
    // Merging only identical coordinates preserves nearby lining faces.
    let mut rails: Vec<_> = lines
        .iter()
        .filter(|q| {
            q.v == a.v
                && q.i < a.i
                && a.i - q.i <= 64
                && q.lo <= b.lo + eps
                && q.hi >= b.hi - eps
                && (q.x - a.x) * sign >= -eps
                && (q.x - b.x) * sign <= eps
        })
        .map(|q| ((q.x - a.x) * sign, q.i))
        .collect();
    rails.sort_by(|a, b| a.0.total_cmp(&b.0));
    rails.dedup_by(|a, b| a.0 == b.0);
    let layers: [f64; 7] = rails
        .iter()
        .map(|&(x, _)| x)
        .collect::<Vec<_>>()
        .try_into()
        .ok()?;
    let [l, m, n, c, d, e, r] = layers;
    if l > eps
        || (r - t).abs() > eps
        || !(0.02..0.1).contains(&(m / t))
        || !(0.25..0.55).contains(&((c - n) / t))
        || !(0.3..0.6).contains(&((e - d) / t))
        || [n - m, d - c, r - e]
            .into_iter()
            .any(|x| (x - m).abs() > eps)
    {
        return None;
    }
    let wall = Strip {
        src: b.i,
        outline: None,
        v: b.v,
        axis: (a.x + b.x) * 0.5,
        lo: b.lo,
        hi: b.hi,
        t,
    };
    proof.extend(rails.iter().map(|r| r.1));
    proof.extend(lining(ink, wall, a.x + sign * d, a.x + sign * e)?);
    Some(Section {
        wall,
        pair: [a.i, b.i],
        proof,
        layers,
        sign,
    })
}

fn mate(a: &Section, b: &Section) -> bool {
    a.wall.v == b.wall.v
        && a.sign != b.sign
        && (b.wall.axis - a.wall.axis) * a.sign > 10. * a.wall.t
        && a.wall.hi.min(b.wall.hi) - a.wall.lo.max(b.wall.lo) > 8. * a.wall.t
        && a.layers
            .iter()
            .zip(b.layers)
            .all(|(u, v)| (u - v).abs() <= a.wall.t * 0.001)
}

pub(super) fn recover(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    let ink = &page.primitives;
    if ink.len() > 65_536
        || ink.iter().any(|p| {
            p.layer_category_override.is_some()
                || p.layer.is_some()
                || matches!(p.shape, Shape::Insert { .. })
        })
    {
        return vec![];
    }
    let mut found = vec![];
    let mut candidates = vec![];
    for (i, p) in ink.iter().enumerate() {
        let Some(a) = rail(i, p) else { continue };
        for (j, q) in ink.iter().enumerate().skip(i + 1).take(2) {
            let Some(b) = rail(j, q) else { continue };
            let t = (a.x - b.x).abs();
            if a.v == b.v
                && t > 0.
                && (12.0..=70.).contains(&((b.hi - b.lo) / t))
                && ((b.lo - a.lo - t).abs().min((a.hi - b.hi - t).abs()) < t * 0.001)
            {
                candidates.push((a, b));
                if candidates.len() > 192 {
                    return vec![];
                }
            }
        }
    }
    if candidates.is_empty() {
        return vec![];
    }
    let lines: Vec<_> = ink
        .iter()
        .enumerate()
        .filter_map(|(i, q)| rail(i, q))
        .collect();
    for (a, b) in candidates {
        if let Some(section) = profile(ink, &lines, a, b) {
            found.push(section);
        }
    }
    let mut out = vec![];
    for row in &found {
        let s = row.wall;
        let Some((anchor, peer)) = found
            .iter()
            .filter(|q| q.pair[0] == row.pair[0] && q.layers == row.layers)
            .find_map(|q| found.iter().find(|p| mate(q, p)).map(|p| (q, p)))
        else {
            continue;
        };
        // Reject a projected scan, illustration or unrelated raster
        // obscuring any part of this run.
        if ink.iter().any(|p| match p.shape {
            Shape::Image { min, max } => {
                let (a, b) = s.xy(min);
                let (c, d) = s.xy(max);
                a < s.hi && c > s.lo && b < s.axis + s.t / 2. && d > s.axis - s.t / 2.
            }
            Shape::Polyline {
                ref points,
                filled: true,
                ..
            } => ![
                points.iter().all(|&p| s.xy(p).0 <= s.lo),
                points.iter().all(|&p| s.xy(p).0 >= s.hi),
                points.iter().all(|&p| s.xy(p).1 <= s.axis - s.t / 2.),
                points.iter().all(|&p| s.xy(p).1 >= s.axis + s.t / 2.),
            ]
            .contains(&true),
            _ => false,
        }) {
            continue;
        }
        let source_ids = row.pair.iter().map(|&i| ink[i].id.clone()).collect();
        let proof = row
            .proof
            .iter()
            .chain(&peer.pair)
            .chain(&peer.proof)
            .chain(&anchor.proof)
            .map(|&i| ink[i].id.clone())
            .collect();
        out.push((
            Wall {
                id: String::new(),
                page: page.page_number,
                start: s.point(s.lo),
                end: s.point(s.hi),
                thickness: s.t,
                curve: None,
                body: BodyEvidence::ParallelFaces,
                source_ids,
                requires_review: true,
            },
            proof,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;
    #[test]
    fn insulation_requires_both_visible_diagonals_at_every_station() {
        let s = Strip {
            v: true,
            axis: 5.,
            t: 10.,
            lo: 0.,
            hi: 160.,
            src: 0,
            outline: None,
        };
        let mut ink = Vec::new();
        for y in 0..16 {
            for d in [0.5, -0.5] {
                let at = y as f64 * 10. + 5.;
                ink.push(Primitive {
                    id: format!("pdf:p1:path:{}:subpath:1", ink.len() + 1),
                    layer: None,
                    layer_category_override: None,
                    stroke_width: Some(0.15),
                    shape: Shape::Line {
                        start: Point::new(5.8, at),
                        end: Point::new(8.2, at + d),
                    },
                });
            }
        }
        assert_eq!(lining(&ink, s, 5., 9.).unwrap().len(), 32);
        ink[17].stroke_width = None;
        assert!(lining(&ink, s, 5., 9.).is_none());
    }
}
