//! Overlapping sliding leaves on two parallel tracks. These are native
//! frame observations only. Never remove wall stock to accommodate them.
use super::pocket_sliding::{overlaps, physical_exclusions, strip};
use crate::{
    model::*,
    placement::framed_stock::role,
    semantics::{RoutingItem, RoutingKind, Span},
};
use std::{borrow::Cow, collections::HashMap};

const PREFIX: &str = "capped-bypass:";
const WORK: usize = 4_000_000;
fn unique<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let v = it.next()?;
    it.next().is_none().then_some(v)
}
#[derive(Clone, Copy)]
struct Panel<'a> {
    p: &'a Primitive,
    group: &'a str,
    mid: Point,
    axis: Point,
    len: f64,
    thick: f64,
}
fn panel(p: &Primitive) -> Option<Panel<'_>> {
    let name = p.layer.as_deref()?.trim_end();
    let suffix = name.rsplit(|c: char| !c.is_alphanumeric()).next()?;
    if p.layer_kind() != LayerKind::Door || layer_kind(Some(suffix)) != LayerKind::Door {
        return None;
    }
    let Shape::Polyline {
        points,
        closed,
        filled: false,
    } = &p.shape
    else {
        return None;
    };
    let [a, mut b, c, mut d] = match points.as_slice() {
        [a, b, c, d] if *closed => [*a, *b, *c, *d],
        [a, b, c, d, e] if a == e => [*a, *b, *c, *d],
        _ => return None,
    };
    if a.distance(b) < a.distance(d) {
        std::mem::swap(&mut b, &mut d)
    }
    let axis = (b - a).unit();
    let len = a.distance(b);
    let thick = a.distance(d);
    if !(8.0..=180.).contains(&len)
        || !(0.022..=0.12).contains(&(thick / len))
        || (d - a).dot(axis).abs() > 0.025 * thick
        || (b + (d - a)).distance(c) > 0.025 * thick
    {
        return None;
    }
    Some(Panel {
        p,
        group: name.strip_suffix(suffix)?,
        mid: (a + b + c + d) * 0.25,
        axis,
        len,
        thick,
    })
}

#[derive(Clone, Copy)]
struct Rail<'a> {
    id: &'a str,
    group: &'a str,
    stud: bool,
    a: Point,
    b: Point,
    pen: Option<f64>,
}
impl Rail<'_> {
    fn mid(self) -> Point {
        (self.a + self.b) * 0.5
    }
    fn len(self) -> f64 {
        self.a.distance(self.b)
    }
}

struct Hit {
    door: Opening,
    clear: [Point; 4],
}
fn tracks(a: Panel<'_>, b: Panel<'_>) -> Option<Point> {
    let t = a.thick.min(b.thick);
    if a.p.layer != b.p.layer
        || a.axis.cross(b.axis).abs() > 0.003
        || (a.len - b.len).abs() > 0.025 * a.len
        || (a.thick - b.thick).abs() > 0.04 * t
        || !(a.p.stroke_width.is_some() || b.p.stroke_width.is_some())
    {
        return None;
    }
    let u = if (b.mid - a.mid).dot(a.axis) > 0. {
        a.axis
    } else {
        a.axis * (-1.)
    };
    let offset = b.mid - a.mid;
    let overlap = (a.len + b.len) * 0.5 - offset.dot(u);
    if !(0.05..=0.34).contains(&(overlap / a.len.min(b.len)))
        || (offset.cross(u).abs() - (a.thick + b.thick) * 0.5).abs() > 0.04 * t
    {
        return None;
    }
    Some(u)
}

fn measure(a: Panel<'_>, b: Panel<'_>, u: Point, rails: &[Rail<'_>], page: u32) -> Option<Hit> {
    let t = a.thick.min(b.thick);
    let find = |p: Point| {
        let cap = |stud: bool| {
            unique(rails.iter().copied().filter(|s| {
                s.stud == stud
                    && a.group == s.group
                    && (s.b - s.a).unit().dot(u).abs() < 0.015
                    && [s.a, s.b].iter().all(|&q| (q - p).dot(u).abs() <= 0.04 * t)
                    && (s.mid() - p).cross(u).abs() <= 0.9 * t
                    && s.pen.is_some_and(|pen| {
                        let ratio = pen / s.len();
                        if stud {
                            (0.012..=0.075).contains(&ratio)
                        } else {
                            (0.06..=0.2).contains(&ratio)
                        }
                    })
            }))
        };
        let (wall, stud) = (cap(false)?, cap(true)?);
        if !(1.95..=3.6).contains(&(wall.len() / t))
            || !(0.62..0.86).contains(&(stud.len() / wall.len()))
            || (stud.mid() - wall.mid()).cross(u).abs() > 0.05 * wall.len()
        {
            return None;
        }
        let thin = stud.pen?;
        if ![a, b].iter().all(|leaf| {
            (leaf.mid - wall.mid()).cross(u).abs() + leaf.thick * 0.5 <= wall.len() * 0.55
                && leaf
                    .p
                    .stroke_width
                    .is_none_or(|w| (w - thin).abs() <= 0.1 * w)
        }) {
            return None;
        }
        Some((wall, stud))
    };
    let (w0, s0) = find(a.mid - u * (a.len * 0.5))?;
    let (w1, s1) = find(b.mid + u * (b.len * 0.5))?;
    let (start, end) = (w0.mid(), w1.mid());
    if w0.id == w1.id
        || s0.id == s1.id
        || (w0.len() - w1.len()).abs() > 0.13 * w0.len()
        || (s0.len() - s1.len()).abs() > 0.03 * t
        || (end - start).cross(u).abs() > 0.16 * t
    {
        return None;
    }
    let clear = strip(
        start + u * (0.05 * t),
        end - u * (0.05 * t),
        w0.len().min(w1.len()) * 0.95,
    );
    if rails
        .iter()
        .any(|s| overlaps(clear, strip(s.a, s.b, 0.001)))
    {
        return None;
    }
    Some(Hit {
        clear,
        door: Opening {
            id: String::new(),
            page,
            kind: OpeningKind::Door,
            operation: "Sliding".into(),
            host_wall_id: String::new(),
            host_wall_ids: vec![],
            start,
            end,
            hinge: None,
            swing_observations: vec![],
            source_ids: [w0.id, w1.id, s0.id, s1.id, &a.p.id, &b.p.id]
                .map(str::to_owned)
                .to_vec(),
            evidence: OpeningEvidence::CappedBypassDoor,
            requires_review: true,
            physical_jambs: None,
        },
    })
}

fn detect(page: &PageScan) -> Option<Vec<Opening>> {
    page.pdf_input.as_ref()?;
    let mut panels:Vec<_>=page.primitives.iter().filter(|p| {
        p.layer_category_override.is_none()
            && p.id.starts_with("pdf:")
            && !p.id.contains(":clip:")
            && matches!(&p.shape,Shape::Polyline{points,filled:false,..} if (4..=5).contains(&points.len()))
    }).filter_map(panel).collect();
    if panels.len() < 2 || panels.len().saturating_mul(panels.len()) > WORK {
        return None;
    }
    panels.sort_by_key(|p| &p.p.id);
    // A collection of boxed hinged leaves is common. Only index wall
    // geometry if the page really contains an overlapping pair of tracks.
    let mut pairs = vec![];
    for (i, &a) in panels.iter().enumerate() {
        for &b in &panels[i + 1..] {
            if let Some(axis) = tracks(a, b) {
                if pairs.len() >= 1024 {
                    return None;
                }
                pairs.push((a, b, axis))
            }
        }
    }
    if pairs.is_empty() {
        return None;
    }
    let mut roles = HashMap::new();
    let mut rails = vec![];
    let mut obstacles = physical_exclusions(page);
    obstacles.extend(
        page.opening_evidence()
            .map(|o| strip(o.start, o.end, 0.001)),
    );
    for p in &page.primitives {
        if let Shape::Image { min, max } = p.shape {
            obstacles.push([min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)])
        }
        if p.layer_category_override.is_some()
            || !p.id.starts_with("pdf:")
            || p.id.contains(":clip:")
        {
            continue;
        }
        let Some(name) = p.layer.as_deref() else {
            continue;
        };
        let classified = if roles.len() < 256 {
            *roles.entry(name).or_insert_with(|| role(name))
        } else {
            role(name)
        };
        let Some((group, stud)) = classified else {
            continue;
        };
        for (a, b) in segment_iter(&p.shape) {
            if a.distance(b) < 1e-6 {
                continue;
            }
            if rails.len() >= 131_072 {
                return None;
            }
            let pen = p
                .stroke_width
                .or_else(|| crate::input::local_pen::width(page, &p.id, a, b));
            rails.push(Rail {
                id: &p.id,
                group,
                stud,
                a,
                b,
                pen,
            })
        }
    }
    let mut hits = vec![];
    let mut remaining = WORK;
    for (a, b, u) in pairs {
        remaining = remaining.checked_sub(rails.len() * 5 + obstacles.len() + 1)?;
        if let Some(hit) = measure(a, b, u, &rails, page.page_number)
            && !obstacles.iter().any(|&q| overlaps(hit.clear, q))
        {
            hits.push(hit)
        }
    }
    if hits.len().saturating_mul(hits.len()) > WORK {
        return None;
    }
    let mut output = vec![];
    for (i, h) in hits.iter().enumerate() {
        if hits.iter().enumerate().any(|(j, g)| {
            i != j
                && (overlaps(h.clear, g.clear)
                    || h.door.source_ids[4..]
                        .iter()
                        .any(|id| g.door.source_ids[4..].contains(id)))
        }) {
            continue;
        }
        let mut o = h.door.clone();
        o.id = format!("{PREFIX}{}:{}", page.page_number, output.len() + 1);
        output.push(o)
    }
    Some(output)
}

fn route(o: &Opening) -> RoutingItem {
    RoutingItem {
        kind: RoutingKind::DoorPassageCandidate,
        entity_id: o.id.clone(),
        source_ids: o.source_ids.clone(),
        span: Some(Span {
            start: o.start,
            end: o.end,
        }),
        curve: None,
        room_ids: vec![],
        usable_for_routing: false,
        requires_review: true,
    }
}

pub(crate) fn append(page: &mut PageScan) -> Result<(), String> {
    let doors = detect(page).unwrap_or_default();
    page.semantics.routing.extend(doors.iter().map(route));
    page.openings.extend(doors);
    Ok(())
}

pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let failure = "capped bypass doors disagree with source geometry";
    let first = page
        .openings
        .iter()
        .position(|o| o.evidence == OpeningEvidence::CappedBypassDoor || o.id.starts_with(PREFIX))
        .unwrap_or(page.openings.len());
    let count = page.openings.len() - first;
    let routes = page
        .semantics
        .routing
        .len()
        .checked_sub(count)
        .ok_or(failure)?;
    if page.semantics.routing[..routes]
        .iter()
        .any(|r| r.entity_id.starts_with(PREFIX))
    {
        return Err(failure.into());
    }
    if count == 0 {
        return if enabled && detect(page).is_some_and(|o| !o.is_empty()) {
            Err(failure.into())
        } else {
            Ok(())
        };
    }
    if !enabled {
        return Err(failure.into());
    }
    let base = page.to_mut();
    let supplied = base.openings.split_off(first);
    let saved = base.semantics.routing.split_off(routes);
    let expected = detect(base).unwrap_or_default();
    if supplied != expected
        || serde_json::to_value(&saved).map_err(|_| failure)?
            != serde_json::to_value(expected.iter().map(route).collect::<Vec<_>>())
                .map_err(|_| failure)?
    {
        return Err(failure.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(angle: f64) -> PageScan {
        let mut p = crate::pipeline::scan_document(
            Document {
                pages: vec![super::super::tests::page(vec![])],
                warnings: vec![],
            },
            &Options::default(),
            None,
            false,
        )
        .unwrap()
        .pages
        .remove(0);
        let u = Point::new(angle.cos(), angle.sin());
        let v = Point::new(-u.y, u.x);
        let q = |x, y| Point::new(100., 100.) + u * x + v * y;
        let mut add = |shape, pen, layer: &str| {
            p.primitives.push(Primitive {
                id: format!("pdf:p1:path:{}:subpath:1", p.primitives.len() + 1),
                layer: Some(layer.into()),
                layer_category_override: None,
                shape,
                stroke_width: pen,
            })
        };
        for (depth, layer, pen) in [(4., "A-Wall", 1.), (3., "A-Stud", 0.2)] {
            for x in [0., 72.] {
                add(
                    Shape::Line {
                        start: q(x, -depth),
                        end: q(x, depth),
                    },
                    Some(pen),
                    layer,
                )
            }
        }
        for (x, y, pen) in [(0., -3., Some(0.2)), (32., 0., None)] {
            add(
                Shape::Polyline {
                    points: vec![q(x, y), q(x + 40., y), q(x + 40., y + 3.), q(x, y + 3.)],
                    closed: true,
                    filled: false,
                },
                pen,
                "A-Door",
            )
        }
        p.pdf_input = Some(
            serde_json::from_value(serde_json::json!({
                "analysisRevision":2,"route":"vector","vectorPrimitiveCount":p.primitives.len(),
                "sourceImageIds":[],"imageCoverage":0.,"renderWidth":0,"renderHeight":0,
                "threshold":0,"rasterSourceIds":[],"bands":[]
            }))
            .unwrap(),
        );
        p
    }

    #[test]
    fn slide_is_one_measured_threshold_without_a_swing_or_implicit_host() {
        for angle in [0., 0.71, 2.3] {
            let mut p = page(angle);
            append(&mut p).unwrap();
            append(&mut p).unwrap();
            assert_eq!(p.openings.len(), 1);
            let o = &p.openings[0];
            assert!((o.start.distance(o.end) - 72.).abs() < 1e-6);
            assert_eq!(o.operation, "Sliding");
            assert!(
                o.swing_observations.is_empty()
                    && o.hinge.is_none()
                    && o.host_wall_ids.is_empty()
                    && o.requires_review
            );
            assert!(p.walls.is_empty());
            assert!(!p.semantics.routing.last().unwrap().usable_for_routing);
            assert!(rewind(&mut Cow::Borrowed(&p), true).is_ok());
            assert!(rewind(&mut Cow::Borrowed(&p), false).is_err());
            p.openings[0].source_ids.swap(0, 1);
            assert!(rewind(&mut Cow::Borrowed(&p), true).is_err());
        }
    }

    #[test]
    fn incomplete_or_unpainted_frames_and_cabinets_are_never_thresholds() {
        for index in 0..6 {
            let mut p = page(0.);
            p.primitives.remove(index);
            append(&mut p).unwrap();
            assert!(p.openings.is_empty());
        }
        for i in 0..5 {
            let mut p = page(0.);
            p.primitives[i].stroke_width = None;
            append(&mut p).unwrap();
            assert!(p.openings.is_empty());
        }
        let mut p = page(0.);
        for s in &mut p.primitives {
            s.layer = Some(format!("Cabinet|{}", s.layer.as_ref().unwrap()))
        }
        append(&mut p).unwrap();
        assert!(p.openings.is_empty());
    }

    #[test]
    fn no_overlapping_panels_no_bypass_and_no_recovery_through_material() {
        for i in 0..4 {
            let mut p = page(0.);
            if i < 2 {
                for s in &mut p.primitives[4..] {
                    let Shape::Polyline { points, .. } = &mut s.shape else {
                        unreachable!()
                    };
                    for q in points {
                        if (q.x - 140.).abs() < 0.01 || (q.x - 132.).abs() < 0.01 {
                            if i == 0 { q.x = 136. } else { q.y += 1. }
                        }
                    }
                }
            } else {
                let mut obstacle = p.primitives[0].clone();
                obstacle.id.push('2');
                if i == 2 {
                    obstacle.shape = Shape::Line {
                        start: Point::new(130., 80.),
                        end: Point::new(130., 120.),
                    }
                }
                p.primitives.push(obstacle)
            }
            append(&mut p).unwrap();
            assert!(p.openings.is_empty(), "negative {i}");
        }
    }
}
