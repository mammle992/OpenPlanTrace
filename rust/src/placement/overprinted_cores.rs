//! A structural core often has a separate fill and two subsequently stroked
//! outlines. Those are multiple observations of one strip, not parallel walls.
//! Only the surviving fill can provide material. The lines corroborate its
//! edges and can't extend it through a cut or past a mitred end.
use super::{WallReason, WallStatus};
use crate::model::{BodyEvidence, LayerKind, PageScan, Point, Primitive, Shape, Wall};
use std::collections::{BTreeSet, HashMap, HashSet};

type Row = (Wall, Vec<String>);
struct Core {
    sides: [[Point; 2]; 2],
    a: Point,
    b: Point,
    t: f64,
}
/// Exact polygon queried for the second, narrower exposure receipt.
pub(crate) fn inset_corners(q: [Point; 4]) -> Option<[Point; 4]> {
    let (a, b, t) = Core::measured(q)?.inset();
    Some(super::exterior_piers::corners(a, b, t))
}
impl Core {
    fn inset(&self) -> (Point, Point, f64) {
        let u = (self.b - self.a).unit();
        let trim = self.t * 0.1;
        (self.a + u * trim, self.b - u * trim, self.t - 2. * trim)
    }
    fn measured([a, mut b, c, mut d]: [Point; 4]) -> Option<Self> {
        if a.distance(d) > a.distance(b) {
            std::mem::swap(&mut b, &mut d);
        }
        let u = ((b - a).unit() + (c - d).unit()).unit();
        let mut n = Point::new(-u.y, u.x);
        if n.dot(d - a) < 0. {
            n = n * -1.;
        }
        // Inscribe a rectangle in the shared projection of both long sides.
        // This excludes even minor endpoint skew and bevels.
        let lo = u.dot(d - a).max(0.);
        let hi = u.dot(b - a).min(u.dot(c - a));
        let bottom = n.dot(b - a).max(0.);
        let top = n.dot(d - a).min(n.dot(c - a));
        let t = top - bottom;
        if !(t > 0. && hi - lo >= 12. * t)
            || n.dot(b - a).abs().max(n.dot(c - d).abs()) > 0.04 * t
            || u.dot(d - a).abs().max(u.dot(c - b).abs()) > 1.05 * t
        {
            return None;
        }
        let p = a + n * ((bottom + top) * 0.5);
        Some(Self {
            sides: [[a, b], [d, c]],
            a: p + u * lo,
            b: p + u * hi,
            t,
        })
    }
}

fn seated(page: &PageScan, c: &Core) -> bool {
    let axis = (c.b - c.a).unit();
    let len = c.a.distance(c.b);
    let Some(ds) = &page.placement_decisions else {
        return false;
    };
    page.walls.iter().zip(ds).any(|(q, d)| {
        if d.status != WallStatus::Ready
            || q.curve.is_some()
            || q.body != BodyEvidence::FilledBody
            || (c.t - q.thickness).abs() > c.t * 0.05
        {
            return false;
        }
        let w = super::effective_wall(q, Some(d));
        axis.dot((w.end - w.start).unit()).abs() < 1e-6
            && [w.start, w.end].iter().any(|&p| {
                let a = axis.dot(p - c.a);
                a > c.t
                    && a < len - c.t
                    && (axis.cross(p - c.a).abs() - 0.5 * c.t).abs() < 0.0005 * c.t
            })
    })
}

fn quad(p: &Primitive) -> Option<[Point; 4]> {
    let Shape::Polyline {
        points,
        closed: true,
        filled: true,
    } = &p.shape
    else {
        return None;
    };
    match points.as_slice() {
        [a, b, c, d] => Some([*a, *b, *c, *d]),
        [a, b, c, d, e] if a == e => Some([*a, *b, *c, *d]),
        _ => None,
    }
}

fn supported(c: &Core, ink: &[Primitive], layer: &Option<String>) -> Option<Vec<String>> {
    let mut evidence = BTreeSet::new();
    let mut doubled = true;
    for [a, b] in c.sides {
        let u = (b - a).unit();
        let len = a.distance(b);
        // Colour and line ledgers can use differently rounded PDF origins.
        // Allow this only on the outline. The solid's dimensions are exact.
        let eps = c.t * 0.0005;
        let mut faces = vec![];
        let mut full = 0;
        for p in ink {
            let Shape::Line { start, end } = p.shape else {
                continue;
            };
            if !p.id.starts_with("pdf:")
                || p.id.contains(":clip:")
                || p.layer != *layer
                || p.layer_category_override.is_some()
            {
                continue;
            }
            if u.cross(start - a).abs().max(u.cross(end - a).abs()) > eps {
                continue;
            }
            let x = u.dot(start - a);
            let y = u.dot(end - a);
            let (l, r) = (x.min(y), x.max(y));
            if l < -eps || r > len + eps || r - l < 0.2 * c.t {
                continue;
            }
            if l <= eps && r >= len - eps {
                full += 1
            }
            faces.push((l, r, p.id.as_str()));
        }
        doubled &= full >= 2;
        faces.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)));
        let mut covered = 0.;
        let mut previous = 0.;
        for (l, r, id) in faces {
            if l > previous + 1.08 * c.t {
                return None;
            }
            if r > previous + eps || full >= 2 && l <= eps && r >= len - eps {
                covered += (r - l.max(previous)).max(0.);
                previous = r.max(previous);
                evidence.insert(id.to_owned());
            }
        }
        if covered < 0.90 * len || len - previous > 1.08 * c.t {
            return None;
        }
    }
    if evidence.len() > 16 || c.a.distance(c.b) < 20. * c.t && !doubled {
        return None;
    }
    Some(evidence.into_iter().collect())
}

// Two leaves can be drawn as separate fills with a narrow cavity between
// them. A partial inner lining supplies no evidence for a second wall if the
// same stations already have a longer, full-gauge parallel structural core.
fn embedded_lining(a: Point, b: Point, gauge: f64, start: Point, end: Point, other: f64) -> bool {
    let len = start.distance(end);
    if len <= a.distance(b) || (other - gauge).abs() > 0.09 * gauge {
        return false;
    }
    let axis = (end - start).unit();
    axis.cross((b - a).unit()).abs() < 1e-6
        && [a, b].iter().all(|&p| {
            (0.0..=len).contains(&axis.dot(p - start)) && axis.cross(p - start).abs() <= 2.5 * gauge
        })
}

pub(crate) fn recover(page: &PageScan) -> Vec<Row> {
    let Some(visible) = &page.finish_visibility else {
        return vec![];
    };
    let Some(ds) = page.placement_decisions.as_ref() else {
        return vec![];
    };
    let ids: HashSet<_> = visible
        .visible_core_ids
        .iter()
        .map(String::as_str)
        .collect();
    let layered: HashSet<_> = visible
        .composite_paint_ids
        .iter()
        .map(String::as_str)
        .collect();
    let inset: HashSet<_> = visible.inset_core_ids.iter().map(String::as_str).collect();
    if ids.is_empty() && layered.is_empty() && inset.is_empty() {
        return vec![];
    }
    let ink = &page.primitives;
    let excluded: HashSet<_> = page
        .objects
        .iter()
        .flat_map(|o| &o.source_ids)
        .chain(
            page.withheld_walls
                .iter()
                .flatten()
                .flat_map(|o| &o.wall.source_ids),
        )
        .collect();
    let paint: HashSet<_> = page
        .placement_paint_ids
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let mut sources = HashMap::new();
    for (i, p) in ink.iter().enumerate() {
        if excluded.contains(&p.id)
            || p.layer_category_override.is_some()
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        if (p.layer.is_none() && (ids.contains(p.id.as_str()) || inset.contains(p.id.as_str())))
            || (matches!(p.layer_kind(), LayerKind::Wall)
                && layered.contains(p.id.as_str())
                && paint.contains(p.id.as_str()))
        {
            sources.insert(p.id.as_str(), i);
        }
    }
    if sources.is_empty() {
        return vec![];
    }
    let mut pending = vec![];
    let mut work = 8_000_000usize;
    for (w, d) in page.walls.iter().zip(ds) {
        let [id] = w.source_ids.as_slice() else {
            continue;
        };
        if w.body != BodyEvidence::FilledBody
            || d.status != WallStatus::Review
            || !d.opening_ids.is_empty()
            || w.curve.is_some()
        {
            continue;
        }
        let Some(&i) = sources.get(id.as_str()) else {
            continue;
        };
        let p = &ink[i];
        let Some(c) = quad(p).and_then(Core::measured) else {
            continue;
        };
        let backed = d.reason == WallReason::OverlappingWallAxes && d.junction_node_ids.len() >= 2;
        let offset = inset.contains(id.as_str());
        if !backed
            && !(d.reason == WallReason::ConnectedWallNeedsReview
                && !d.junction_node_ids.is_empty()
                && c.a.distance(c.b) > 24. * c.t
                && seated(page, &c))
        {
            continue;
        }
        if (w.thickness - c.t).abs() > 0.06 * c.t {
            continue;
        }
        let u = (c.b - c.a).unit();
        if [w.start, w.end]
            .iter()
            .any(|q| u.cross(*q - c.a).abs() > 0.04 * c.t)
        {
            continue;
        }
        let Some(remaining) = work.checked_sub((ink.len() - i).saturating_add(page.walls.len()))
        else {
            return vec![];
        };
        work = remaining;
        let Some(proof) = supported(&c, &ink[i + 1..], &p.layer) else {
            continue;
        };
        let mut body = w.clone();
        (body.start, body.end, body.thickness) = if offset { c.inset() } else { (c.a, c.b, c.t) };
        pending.push((body, proof, c.t));
    }
    pending.retain(|(w, _, gauge)| {
        let axis = (w.end - w.start).unit();
        let mut mates = 0;
        let mut turn = false;
        for q in &page.walls {
            if q.id == w.id
                || q.body != BodyEvidence::FilledBody
                || q.source_ids.len() != 1
                || (gauge - q.thickness).abs() > 0.09 * gauge
                || q.start.distance(q.end) < 8. * q.thickness
            {
                continue;
            }
            mates += 1;
            turn |= axis.cross((q.end - q.start).unit()).abs() > 0.95;
        }
        mates >= 3 && turn
    });
    let intact: Vec<_> = pending
        .iter()
        .filter(|(w, _, gauge)| w.thickness == *gauge)
        .map(|(w, _, _)| (w.start, w.end, w.thickness))
        .collect();
    pending.retain(|(w, _, gauge)| {
        w.thickness == *gauge
            || !intact
                .iter()
                .any(|&(a, b, t)| embedded_lining(w.start, w.end, *gauge, a, b, t))
    });
    pending.into_iter().map(|(w, p, _)| (w, p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(i: u32, a: f64, b: f64, y: f64) -> Primitive {
        Primitive {
            id: format!("pdf:p1:path:{i}:subpath:1"),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Line {
                start: Point::new(a, y),
                end: Point::new(b, y),
            },
        }
    }
    fn block(l: f64, t: f64) -> Core {
        let q = Point::new;
        Core::measured([q(0., 0.), q(l, 0.), q(l, t), q(0., t)]).unwrap()
    }
    #[test]
    fn shorter_cavity_lining_is_not_an_independent_partition() {
        let q = Point::new;
        let a = q(50., 10.);
        let b = q(110., 10.);
        assert!(embedded_lining(a, b, 4., q(160., 1.), q(0., 1.), 4.2));
        assert!(!embedded_lining(a, b, 4., q(70., 1.), q(220., 1.), 4.));
        assert!(!embedded_lining(a, b, 4., q(0., 21.), q(160., 21.), 4.));
        assert!(!embedded_lining(a, b, 4., q(50., 1.), q(50., 161.), 4.));
    }
    #[test]
    fn exposure_inset_is_bounded_by_both_faces_and_the_shorter_bevel() {
        let q = block(90., 5.);
        assert_eq!(q.inset(), (Point::new(0.5, 2.5), Point::new(89.5, 2.5), 4.));
        let p = Point::new;
        let bevel = inset_corners([p(0., 0.), p(90., 0.), p(91., 5.), p(0., 5.)]).unwrap();
        assert!(
            bevel
                .iter()
                .all(|q| (0.5..=89.5).contains(&q.x) && (0.5..=4.5).contains(&q.y))
        );
        assert!(inset_corners([p(0., 0.), p(0., 0.), p(90., 5.), p(90., 0.)]).is_none());
    }
    #[test]
    fn skew_parallel_faces_inscribe_only_mutual_support() {
        let pt = |x: f64, y: f64| Point::new(0.8 * x - 0.6 * y, 0.6 * x + 0.8 * y);
        let b = Core::measured([pt(0., 0.), pt(100., 0.), pt(102., 4.), pt(3., 4.)]).unwrap();
        assert!(b.a.distance(pt(3., 2.)) < 1e-8);
        assert!(b.b.distance(pt(100., 2.)) < 1e-8);
        assert!((b.t - 4.).abs() < 1e-8);
        assert!(Core::measured([pt(0., 0.), pt(100., 0.), pt(102., 5.), pt(3., 4.)]).is_none());
    }
    #[test]
    fn exact_outline_survives_one_intersecting_wall_but_not_a_door_size_interruption() {
        let b = block(100., 4.);
        let mut ink = [
            line(1, 0., 100., 0.),
            line(2, 0., 50., 4.),
            line(3, 54., 100., 4.),
        ];
        assert_eq!(supported(&b, &ink, &None).unwrap().len(), 3);
        ink[2] = line(3, 60., 100., 4.);
        assert!(supported(&b, &ink, &None).is_none());
        ink[2] = line(3, 54., 100., 4.1);
        assert!(supported(&b, &ink, &None).is_none());
        ink[2] = line(3, 54., 100., 4.);
        ink[2].layer = Some("Cabinet".into());
        assert!(supported(&b, &ink, &None).is_none());
    }
    #[test]
    fn shorter_span_needs_overlaid_ink_on_both_faces() {
        let b = block(56., 4.);
        let ink = [
            line(1, 0., 56., 0.),
            line(2, 0., 56., 4.),
            line(3, 56., 0., 4.),
            line(4, 56., 0., 0.),
        ];
        assert!(supported(&b, &ink[..3], &None).is_none());
        assert_eq!(supported(&b, &ink, &None).unwrap().len(), 4);
    }
}
