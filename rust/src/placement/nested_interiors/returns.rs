//! Short jamb returns are frequently wider than they are long. Do not infer
//! their thickness from the shorter side of a rectangle. A finite insulation
//! path establishes the wall direction; the independent face strokes must
//! start and end on the same cut planes as that path.
use super::{Band, Frame, LayerKind, PageScan, Point, Shape, overlaps};
use crate::model::Primitive;

struct Rail<'a> {
    id: &'a str,
    a: Point,
    b: Point,
}

// Two independent CAD strokes can share a face before PDF floating-point
// quantization but overlap slightly afterwards. Shrink only the added piece,
// in its local basis. The original wall keeps its measured extent. A larger
// conflict remains under the placement pass's ordinary overlap veto.
pub(super) fn trim_roundoff(b: &mut Band, peer: &Band) {
    let len = b.a.distance(b.b);
    let u = (b.b - b.a).unit();
    let n = Point::new(-u.y, u.x);
    let v = (peer.b - peer.a).unit();
    if u.dot(v).abs() > 1e-6 {
        return;
    }
    let scale = b.a.norm().max(b.b.norm()).max(b.t);
    let eps = (4. * f64::from(f32::EPSILON) * scale).min(b.t.min(peer.t) * 0.0001);
    let project = |axis: Point| {
        let dots = peer.rect().map(|p| (p - b.a).dot(axis));
        (
            dots.into_iter().fold(f64::INFINITY, f64::min),
            dots.into_iter().fold(f64::NEG_INFINITY, f64::max),
        )
    };
    let (x0, x1) = project(u);
    let (y0, y1) = project(n);
    if x0 >= len || x1 <= 0. || y0 >= 0.5 * b.t || y1 <= -0.5 * b.t {
        return;
    }
    if x1 <= eps {
        b.a = b.a + u * x1;
    } else if len - x0 <= eps {
        b.b = b.a + u * x0;
    } else {
        let shift = if 0.5 * b.t + y1 <= eps {
            0.5 * b.t + y1
        } else if 0.5 * b.t - y0 <= eps {
            y0 - 0.5 * b.t
        } else {
            return;
        };
        b.a = b.a + n * (shift * 0.5);
        b.b = b.b + n * (shift * 0.5);
        b.t -= shift.abs();
    }
}

struct Batt<'a> {
    id: &'a str,
    start: Point,
    end: Point,
    width: f64,
}

impl<'a> Batt<'a> {
    fn measured(id: &'a str, points: &[Point]) -> Option<Self> {
        let (&start, &end) = (points.first()?, points.last()?);
        let len = start.distance(end);
        if len <= 1e-6 {
            return None;
        }
        let dir = (end - start).unit();
        let eps = len * 0.00001;
        let (mut lo, mut hi, mut travel) = (0_f64, 0_f64, 0_f64);
        let mut last = 0.;
        for segment in points.windows(2) {
            let delta = segment[1] - segment[0];
            if delta.dot(dir) < -eps {
                return None;
            }
            let y = dir.cross(segment[1] - start);
            lo = lo.min(y);
            hi = hi.max(y);
            travel += (y - last).abs();
            last = y;
        }
        let width = hi - lo;
        if width <= eps || !(0.2..=150.).contains(&(len / width)) || travel < 1.9 * width {
            return None;
        }
        // At least one complete back-and-forth transverse pass. Reject
        // monotone bows, sawtooth text strokes and rectangle outlines.
        let mut sign = 0.;
        let mut reversals = 0;
        for seg in points.windows(2) {
            let step = seg[1] - seg[0];
            let across = dir.cross(step);
            if across.abs() > 0.46 * width && step.dot(dir).abs() <= eps {
                if sign * across < 0. {
                    reversals += 1
                }
                sign = across;
            }
        }
        if reversals == 0 {
            return None;
        }
        let offset = Point::new(-dir.y, dir.x) * ((lo + hi) * 0.5);
        Some(Self {
            id,
            start: start + offset,
            end: end + offset,
            width,
        })
    }

    fn band(&self, rails: &[Rail<'_>]) -> Option<Band> {
        let length = self.start.distance(self.end);
        let dir = (self.end - self.start).unit();
        let normal = Point::new(-dir.y, dir.x);
        let eps = self.width * 0.0005;
        let mut levels = vec![];
        for r in rails {
            let (a, b) = if (r.b - r.a).dot(dir) > 0. {
                (r.a, r.b)
            } else {
                (r.b, r.a)
            };
            let d = (a - self.start).dot(normal);
            if d.abs() > 1.65 * self.width
                || (a - self.start).dot(dir).abs() > eps
                || (b - self.end).dot(dir).abs() > eps
                || (b - a).dot(normal).abs() > eps
            {
                continue;
            }
            levels.push((d, r.id));
            if levels.len() > 24 {
                return None;
            }
        }
        levels.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        levels.dedup_by(|a, b| (a.0 - b.0).abs() <= eps);
        let n = levels.len();
        if !(4..=9).contains(&n) {
            return None;
        }
        let low = levels.first()?.0;
        let high = levels.last()?.0;
        let t = high - low;
        let gaps: Vec<_> = levels
            .windows(2)
            .map(|pair| pair[1].0 - pair[0].0)
            .collect();
        let core = gaps.iter().copied().fold(0., f64::max);
        let contains_batt = levels.windows(2).any(|p| {
            let (lo, hi) = (p[0].0, p[1].0);
            lo < -0.5 * self.width
                && hi > 0.5 * self.width
                && (lo + hi).abs() <= 0.05 * t
                && hi - lo >= core - eps
        });
        if !(0.08..=80.).contains(&(length / t))
            || !(0.36..=0.88).contains(&(core / t))
            || !(0.60..=0.98).contains(&(self.width / core))
            || !contains_batt
            || gaps[0].max(gaps[n - 2]) > 0.18 * t
            || gaps.iter().any(|&w| w < 0.018 * t)
            || (n == 4 && (gaps[0] - gaps[2]).abs() > 0.025 * t)
        {
            return None;
        }
        let center = normal * ((high + low) * 0.5);
        let mut ids: Vec<String> = levels.into_iter().map(|(_, id)| id.to_owned()).collect();
        ids.push(self.id.to_owned());
        ids.sort_unstable();
        ids.dedup();
        if ids.len() != n + 1 {
            return None;
        }
        Some(Band {
            a: self.start + center,
            b: self.end + center,
            t,
            layers: gaps,
            ids,
        })
    }
}

fn read(primitives: &[Primitive]) -> Vec<Band> {
    let mut rails = vec![];
    let mut batts = vec![];
    let mut budget = 8_000_000usize;
    for p in primitives {
        if !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
            || !matches!(p.layer_kind(), LayerKind::Unknown | LayerKind::Wall)
        {
            continue;
        }
        let id = p.id.as_str();
        match &p.shape {
            Shape::Line { start, end } => rails.push(Rail {
                id,
                a: *start,
                b: *end,
            }),
            Shape::Polyline {
                closed: false,
                filled: false,
                points,
            } => {
                // A single stroke can continue across a corner square.
                // Each leg is evidence only for its actual endpoints.
                if let [a, b, c] = points.as_slice() {
                    let dir = (*b - *a).unit();
                    if dir.dot((*c - *b).unit()) > 0.99999999 {
                        rails.extend([Rail { id, a: *a, b: *b }, Rail { id, a: *b, b: *c }]);
                    }
                } else if (9..=8192).contains(&points.len()) {
                    let Some(next) = budget.checked_sub(points.len()) else {
                        return Vec::new();
                    };
                    budget = next;
                    if let Some(w) = Batt::measured(id, points) {
                        batts.push(w)
                    }
                }
            }
            _ => {}
        }
    }
    if rails.len() < 4 || batts.len().saturating_mul(rails.len()) > budget {
        return vec![];
    }
    let result: Vec<_> = batts
        .iter()
        .filter_map(|w| w.band(&rails))
        .take(513)
        .collect();
    if result.len() > 512 {
        return vec![];
    }
    result
}

// A differently sized interior branch is allowed only where the side
// of a measured partition continues into its face and the far end is
// capped against a perpendicular return. A floating symbol cannot qualify.
fn partition_return(target: &Band, peers: &[Band]) -> bool {
    if target.layers.len() != 3 || target.a.distance(target.b) < target.t {
        return false;
    }
    let u = (target.b - target.a).unit();
    let eps = target.t * 0.005;
    let meets = |at: Point, peer: &Band| {
        let v = (peer.b - peer.a).unit();
        if u.dot(v).abs() > 0.001 {
            return false;
        }
        [peer.a, peer.b].iter().any(|&p| {
            let delta = p - at;
            (delta.dot(v).abs() - 0.5 * target.t).abs() < eps
                && (delta.dot(u).abs() - (peer.t * 0.5 - target.layers[0])).abs() < eps
        })
    };
    [(target.a, target.b), (target.b, target.a)]
        .iter()
        .any(|&(at, far)| {
            peers.iter().any(|b| meets(at, b))
                && peers.iter().any(|b| {
                    let v = (b.b - b.a).unit();
                    u.dot(v).abs() < 0.001
                        && [b.a, b.b].iter().any(|&q| {
                            let delta = far - q;
                            (delta.dot(u).abs() - 0.5 * b.t).abs() < eps
                                && (delta.dot(v).abs() - (b.t - target.t * 0.5)).abs() < eps
                        })
                })
        })
}

pub(super) fn additions(page: &PageScan, frames: &[Frame], known: &[Band]) -> Vec<Band> {
    if frames.is_empty() || known.is_empty() {
        return vec![];
    }
    let raw = read(&page.primitives);
    let mut extra = vec![];
    let anchored: Vec<_> = known
        .iter()
        .filter(|w| frames.iter().any(|f| w.anchored(f)))
        .collect();
    for mut b in raw.iter().cloned() {
        let blocked = |rect| overlaps(b.rect(), rect, b.t * 0.0001);
        if frames.iter().any(|f| blocked(f.rect())) || known.iter().any(|w| blocked(w.rect())) {
            continue;
        }
        let repeated = anchored.iter().any(|w| w.same(&b));
        let touches = |a: Point| {
            raw.iter().any(|v| {
                v.same(&b)
                    && b.corner(v)
                    && [v.a, v.b]
                        .iter()
                        .any(|&p| (p.distance(a) - b.t.hypot(v.t) * 0.5).abs() < b.t * 0.01)
            })
        };
        let supported =
            repeated && (frames.iter().any(|f| b.anchored(f)) || (touches(b.a) && touches(b.b)));
        if !supported && !partition_return(&b, &raw) {
            continue;
        }
        for f in frames {
            b.stop_at(f.a, f.b, f.t, true)
        }
        extra.push(b);
    }
    extra
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insulated(scale: f64, angle: f64, mirror: f64) -> Vec<Primitive> {
        let u = Point::new(angle.cos(), angle.sin()) * scale;
        let v = Point::new(-angle.sin(), angle.cos()) * (scale * mirror);
        let at = |x, y| Point::new(-40., 68.) + u * x + v * y;
        let stroke = |i, shape| Primitive {
            id: format!("pdf:p1:path:{i}:subpath:1"),
            layer: None,
            layer_category_override: None,
            stroke_width: None,
            shape,
        };
        // The material is deeper than the remaining length. One face is
        // the second leg of a path that continues over the adjacent joint.
        let mut parts = vec![stroke(
            0,
            Shape::Polyline {
                points: vec![at(-6., -3.), at(0., -3.), at(2., -3.)],
                closed: false,
                filled: false,
            },
        )];
        for (i, y) in [-2.4, 2.4, 3.].into_iter().enumerate() {
            parts.push(stroke(
                i + 1,
                Shape::Line {
                    start: at(2., y),
                    end: at(0., y),
                },
            ));
        }
        let batt = [
            (0., 1.7),
            (0.2, 2.),
            (0.7, 2.),
            (1., 1.7),
            (1., -1.7),
            (1.2, -2.),
            (1.8, -2.),
            (2., -1.7),
            (2., 1.7),
        ];
        parts.push(stroke(
            4,
            Shape::Polyline {
                points: batt.map(|(x, y)| at(x, y)).to_vec(),
                closed: false,
                filled: false,
            },
        ));
        parts
    }

    #[test]
    fn measures_complete_short_return_from_folded_insulation_and_both_faces() {
        for (s, angle, hand) in [(1., 0., 1.), (0.5, 0.879, -1.), (240., 2.4, 1.)] {
            let mut parts = insulated(s, angle, hand);
            parts.reverse();
            let bands = read(&parts);
            assert_eq!(bands.len(), 1);
            let wall = &bands[0];
            assert!((wall.a.distance(wall.b) - 2. * s).abs() < 1e-7);
            assert!((wall.t - 6. * s).abs() < 1e-7);
            assert_eq!(wall.ids.len(), 5);
        }
    }
    #[test]
    fn no_extrapolation_from_partial_faces_or_fixture_layers() {
        let parts = insulated(2., 1., 1.);
        for n in 0..parts.len() {
            let mut missing = parts.clone();
            missing.remove(n);
            assert!(read(&missing).is_empty());
            let mut fixture = parts.clone();
            fixture[n].layer = Some("FURNITURE".into());
            assert!(read(&fixture).is_empty());
        }
        let mut partial = parts.clone();
        if let Shape::Line { start, end } = &mut partial[1].shape {
            *end = (*end + *start) * 0.5;
        }
        assert!(read(&partial).is_empty());
        let mut irregular = parts;
        if let Shape::Polyline { points, .. } = &mut irregular[4].shape {
            points.swap(2, 6);
        }
        assert!(read(&irregular).is_empty());
    }

    #[test]
    fn side_trim_only_consumes_roundoff_not_an_ambiguous_junction() {
        let stub = |a, b, t| Band {
            a,
            b,
            t,
            layers: vec![],
            ids: vec![],
        };
        let x = 100.;
        for (step, shrink) in [(0.00001, 0.00001), (0., 0.), (-0.2, 0.), (0.04, 0.)] {
            let mut p = stub(Point::new(x, 100.), Point::new(x, 200.), 8.);
            let other = stub(
                Point::new(x - 34., 142.),
                Point::new(x - 4. + step, 142.),
                6.,
            );
            trim_roundoff(&mut p, &other);
            assert!((p.t - (8. - shrink)).abs() < 1e-9);
            assert!((p.a.x + p.t * 0.5 - (x + 4.)).abs() < 1e-9);
            assert_eq!((p.a.y, p.b.y), (100., 200.));
        }
    }

    #[test]
    fn offset_branch_must_be_backed_at_both_ends() {
        let branch = Band {
            a: Point::new(0., 0.),
            b: Point::new(0., 20.),
            t: 4.,
            layers: vec![0.5, 3., 0.5],
            ids: vec![],
        };
        let left = Band {
            a: Point::new(-25., 2.5),
            b: Point::new(-2., 2.5),
            t: 6.,
            ..branch.clone()
        };
        let right = Band {
            a: Point::new(8., 25.),
            b: Point::new(58., 25.),
            t: 10.,
            ..branch.clone()
        };
        assert!(!partition_return(&branch, std::slice::from_ref(&left)));
        assert!(partition_return(&branch, &[left, right]));
    }
}
