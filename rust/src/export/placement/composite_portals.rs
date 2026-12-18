//! Measure the rough opening independently of the visible pane or leaf.
//! Only existing, complete bodies ending on the two measured caps can host
//! a portal. A missing wall, corner or return is never manufactured here.
use super::{bearing_junctions, insulated_returns::Passage};
use crate::openings::composite_swing::overlaps as conflicts;
use crate::{
    model::{
        LayerKind, Opening, OpeningEvidence, OpeningKind, PageScan, Point, Primitive, Shape, Wall,
    },
    placement::{WallReason, WallStatus, stroked::CornerJoint},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
struct Stroke<'a> {
    p: &'a Primitive,
    a: Point,
    b: Point,
    pen: f64,
}

impl<'a> Stroke<'a> {
    fn new(p: &'a Primitive, origin: Point, axis: Point) -> Option<Self> {
        let Shape::Line { start, end } = p.shape else {
            return None;
        };
        let pen = p.stroke_width?;
        if !p.id.starts_with("pdf:") || p.id.contains(":clip:") || pen <= 0. || !pen.is_finite() {
            return None;
        }
        let local = |q: Point| Point::new((q - origin).dot(axis), axis.cross(q - origin));
        let [a, b] = [start, end].map(local);
        Some(Self { p, a, b, pen })
    }
    fn vertical(&self, x: f64, eps: f64) -> Option<[f64; 2]> {
        ((self.a.x - x).abs().max((self.b.x - x).abs()) <= eps)
            .then(|| [self.a.y.min(self.b.y), self.a.y.max(self.b.y)])
    }
    fn horizontal(&self, left: f64, right: f64, eps: f64) -> Option<f64> {
        ((self.a.x.min(self.b.x) - left).abs() <= eps
            && (self.a.x.max(self.b.x) - right).abs() <= eps
            && (self.a.y - self.b.y).abs() <= eps)
            .then(|| (self.a.y + self.b.y) * 0.5)
    }
}

// The heavier transverse pen must tile the cap, including the central
// rebate. Identical overprints are allowed, gaps and crossings are not.
fn capped<'a>(strokes: impl Iterator<Item = Stroke<'a>>, x: f64, t: f64, pen: f64) -> bool {
    let eps = 0.001 * t;
    let mut pieces = Vec::new();
    for stroke in strokes {
        if stroke.pen < pen * 1.25 {
            continue;
        }
        if let Some([lo, hi]) = stroke.vertical(x, eps) {
            if pieces.len() >= 32 {
                return false;
            }
            pieces.push((lo, hi, stroke.pen));
        }
    }
    pieces.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let Some(&(_, _, weight)) = pieces.first() else {
        return false;
    };
    if pieces
        .iter()
        .any(|&(_, _, w)| (w - weight).abs() > 0.01 * weight)
    {
        return false;
    }
    pieces.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
    let mut y = -0.5 * t;
    if pieces.len() < 3 {
        return false;
    }
    for (lo, hi, _) in pieces {
        if (lo - y).abs() > eps || hi - lo <= eps {
            return false;
        }
        y = hi;
    }
    (y - 0.5 * t).abs() <= eps
}

struct Aperture {
    ends: [Point; 2],
    thickness: Option<f64>,
    pen: f64,
}

fn window(o: &Opening, primitives: &[Primitive]) -> Option<Aperture> {
    if o.kind != OpeningKind::Window
        || o.evidence != OpeningEvidence::FiniteWindowAssembly
        || o.source_ids.len() != 4
        || !o.swing_observations.is_empty()
        || o.hinge.is_some()
    {
        return None;
    }
    let l = o.start.distance(o.end);
    if !l.is_finite() || l <= 0. {
        return None;
    }
    let u = (o.end - o.start).unit();
    let n = Point::new(-u.y, u.x);
    let eps = l * 0.0001;
    let local: Vec<_> = primitives
        .iter()
        .filter_map(|p| Stroke::new(p, o.start, u))
        .filter(|v| {
            [v.a, v.b]
                .iter()
                .all(|p| p.x >= -0.5 * l && p.x <= 1.5 * l && p.y.abs() <= 0.65 * l)
        })
        .take(257)
        .collect();
    if local.len() > 256 {
        return None;
    }
    let center: Vec<_> = local
        .iter()
        .filter(|v| o.source_ids.contains(&v.p.id))
        .collect();
    if center.len() != 4 {
        return None;
    }
    let p = center[0].p;
    let layer = p.layer.as_deref()?;
    let pen = center[0].pen;
    if layer.trim().is_empty()
        || !matches!(
            p.layer_kind(),
            LayerKind::Window | LayerKind::Wall | LayerKind::Unknown
        )
    {
        return None;
    }
    let fine = |v: &Stroke<'_>| v.p.layer == p.layer && (v.pen - pen).abs() < 0.01 * pen;
    if !center.iter().all(|v| fine(v)) {
        return None;
    }
    let mut rails: Vec<_> = center
        .iter()
        .filter_map(|v| v.horizontal(0., l, eps))
        .collect();
    rails.sort_by(f64::total_cmp);
    let [lo, hi] = *<&[f64; 2]>::try_from(rails.as_slice()).ok()?;
    if hi - lo < pen || hi - lo >= l * 0.45 {
        return None;
    }
    let mut left = 0.;
    let mut right = 0.;
    for (x, sign, station) in [(0., -1., &mut left), (l, 1., &mut right)] {
        if !center.iter().any(|v| {
            v.vertical(x, eps)
                .is_some_and(|[a, b]| (a - lo).abs().max((b - hi).abs()) <= eps)
        }) {
            return None;
        }
        let mut tips = [0.; 2];
        for (i, y) in [lo, hi].into_iter().enumerate() {
            let mut extensions = local.iter().filter(|v| fine(v)).filter_map(|v| {
                let [a, b] = if (v.a.x - x).abs() < (v.b.x - x).abs() {
                    [v.a, v.b]
                } else {
                    [v.b, v.a]
                };
                (a.distance(Point::new(x, y)) <= eps
                    && (b.y - y).abs() <= eps
                    && (0.04 * l..0.46 * l).contains(&((b.x - x) * sign)))
                .then_some(b.x)
            });
            tips[i] = extensions.next()?;
            if extensions.next().is_some() {
                return None;
            }
        }
        if (tips[0] - tips[1]).abs() > eps {
            return None;
        }
        *station = (tips[0] + tips[1]) * 0.5;
    }
    if (left + right - l).abs() > 0.001 * l {
        return None;
    }
    // The interior and exterior face lines each have to span exactly
    // between those same two jambs. A duplicate pane lacks these lines.
    let mut faces: Vec<_> = local
        .iter()
        .filter(|v| fine(v))
        .filter_map(|v| v.horizontal(left, right, eps))
        .collect();
    faces.sort_by(f64::total_cmp);
    let [bottom, top] = *<&[f64; 2]>::try_from(faces.as_slice()).ok()?;
    let t = top - bottom;
    if (bottom + top).abs() > eps || bottom >= lo - pen || top <= hi + pen || t * 1.5 > right - left
    {
        return None;
    }
    for x in [left, right] {
        if !capped(
            local
                .iter()
                .copied()
                .filter(|v| v.p.layer.is_none() || v.p.layer == p.layer),
            x,
            t,
            pen,
        ) {
            return None;
        }
    }
    Some(Aperture {
        ends: [left, right].map(|x| o.start + u * x + n * ((top + bottom) * 0.5)),
        thickness: Some(t),
        pen,
    })
}

/// Recover the two exact jambs before proposing adjacent wall segments.
pub(crate) fn full_window(o: &Opening, primitives: &[Primitive]) -> Option<[Point; 2]> {
    window(o, primitives).map(|w| w.ends)
}

type Sources<'a> = HashMap<&'a str, &'a Primitive>;

fn point(v: &Value) -> Option<Point> {
    Some(Point::new(v["x"].as_f64()?, v["y"].as_f64()?))
}

#[derive(Clone, Copy)]
struct Terminal<'a> {
    w: &'a Wall,
    at: Point,
    away: Point,
    support: &'a [String],
}

fn terminals<'a>(page: &'a PageScan, barriers: &[Value]) -> Vec<Terminal<'a>> {
    let index: HashMap<_, _> = barriers
        .iter()
        .filter_map(|b| Some((b["wallId"].as_str()?, b)))
        .collect();
    let mut ends = vec![];
    for (w, d) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
    {
        if d.status != WallStatus::Ready
            || d.reason != WallReason::SourceBoundedCompositeStock
            || d.wall_id != w.id
            || w.curve.is_some()
            || w.thickness <= 0.
            || d.placement_extent.is_some()
            || d.support_source_ids.len() > 256
        {
            continue;
        }
        let Some(b) = index.get(w.id.as_str()) else {
            continue;
        };
        let Some([span]) = b["spans"].as_array().map(Vec::as_slice) else {
            continue;
        };
        if b["thickness"].as_f64() != Some(w.thickness)
            || !span["curve"].is_null()
            || point(&span["start"]) != Some(w.start)
            || point(&span["end"]) != Some(w.end)
        {
            continue;
        }
        for (at, other) in [(w.start, w.end), (w.end, w.start)] {
            ends.push(Terminal {
                w,
                at,
                away: (other - at).unit(),
                support: &d.support_source_ids,
            });
        }
    }
    ends
}

fn find<'a>(
    ends: &[Terminal<'a>],
    tip: Point,
    away: Point,
    aperture: &Aperture,
    sources: &Sources,
) -> Option<Terminal<'a>> {
    let mut matching = ends.iter().copied().filter(|e| {
        let t = e.w.thickness;
        let delta = e.at - tip;
        if e.away.dot(away) < 0.999999
            || delta.dot(away).abs() > 0.001 * t
            || delta.cross(away).abs() > 0.002 * t
            || aperture
                .thickness
                .is_some_and(|a| (a - t).abs() > 0.001 * t)
        {
            return false;
        }
        // The final body's recorded support must itself reconstruct a
        // complete stop. A nearby same-width run is not enough.
        capped(
            e.support
                .iter()
                .filter_map(|id| Stroke::new(sources.get(id.as_str())?, e.at, e.away)),
            0.,
            t,
            aperture.pen,
        )
    });
    let end = matching.next()?;
    matching.next().is_none().then_some(end)
}

fn opening_lane(ends: [Terminal<'_>; 2]) -> Option<[Point; 4]> {
    let [a, b] = ends;
    let t = a.w.thickness.max(b.w.thickness);
    if a.w.id == b.w.id
        || a.away.dot(b.away) > -0.999999
        || (a.w.thickness - b.w.thickness).abs() > 0.002 * t
        || (b.at - a.at).cross(a.away).abs() > 0.003 * t
        || (b.at - a.at).dot(b.away) < 1.5 * t
    {
        return None;
    }
    let [p, q] = ends.map(|e| Point::new(-e.away.y, e.away.x) * (0.5 * e.w.thickness));
    Some([a.at + p, a.at - p, b.at + q, b.at - q])
}

fn slit(a: Point, b: Point) -> [Point; 4] {
    let u = (b - a).unit();
    let n = Point::new(-u.y, u.x) * 1e-6;
    [a + n, b + n, b - n, a - n]
}

fn eligible(o: &Opening) -> bool {
    matches!(
        (o.kind, o.evidence),
        (OpeningKind::Door, OpeningEvidence::CompositeJambSwing)
            | (OpeningKind::Window, OpeningEvidence::FiniteWindowAssembly)
    )
}

pub(super) fn attach<'a>(
    page: &'a PageScan,
    barriers: &[Value],
    corners: &[CornerJoint],
    rows: &mut [Value],
) -> Vec<Passage<'a>> {
    if !page.openings.iter().any(eligible) {
        return vec![];
    }
    let ends = terminals(page, barriers);
    if ends.len() < 2 {
        return vec![];
    }
    let Some((solids, _)) = bearing_junctions::footprints(barriers, corners) else {
        return vec![];
    };
    let sources: Sources = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
    let index: HashMap<_, _> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| Some((r["id"].as_str()?, i)))
        .collect();
    if index.len() != rows.len() {
        return vec![];
    }
    let Some(lanes) = rows
        .iter()
        .map(|row| {
            let t = row.get("placementThreshold").unwrap_or(row);
            Some(slit(point(&t["start"])?, point(&t["end"])?))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return vec![];
    };
    let mut work = 4_000_000usize;
    let mut proposals = vec![];
    for o in page.openings.iter().filter(|o| eligible(o)) {
        let Some(&i) = index.get(o.id.as_str()) else {
            continue;
        };
        let row = &rows[i];
        if row.get("placementThreshold").is_some()
            || !row["placementHostWallIds"]
                .as_array()
                .is_some_and(Vec::is_empty)
            || point(&row["start"]) != Some(o.start)
            || point(&row["end"]) != Some(o.end)
        {
            continue;
        }
        let Some(left) = work.checked_sub(
            2 * ends.len()
                + solids.len()
                + lanes.len()
                + page.openings.len()
                + page.window_panes.len()
                + if o.kind == OpeningKind::Window {
                    page.primitives.len()
                } else {
                    o.source_ids.len()
                },
        ) else {
            return vec![];
        };
        work = left;
        let aperture = if o.kind == OpeningKind::Window {
            let Some(w) = window(o, &page.primitives) else {
                continue;
            };
            w
        } else {
            if !crate::openings::validate_swing_sources(o, &sources) {
                continue;
            }
            let Some(pen) = o
                .swing_observations
                .first()
                .and_then(|obs| sources.get(obs.arc_source_id.as_str()))
                .and_then(|p| p.stroke_width)
            else {
                continue;
            };
            Aperture {
                ends: [o.start, o.end],
                thickness: None,
                pen,
            }
        };
        let [start, end] = aperture.ends;
        let u = (end - start).unit();
        let Some(a) = find(&ends, start, u * (-1.), &aperture, &sources) else {
            continue;
        };
        let Some(b) = find(&ends, end, u, &aperture, &sources) else {
            continue;
        };
        // Check the opening and the wall reports independently. The PDF may
        // overprint matching cap strokes on distinct layers, so compare their
        // measured extent rather than requiring the same primitive identity.
        if o.kind == OpeningKind::Door
            && [a, b].iter().any(|tip| {
                !capped(
                    o.source_ids
                        .iter()
                        .filter_map(|id| Stroke::new(sources.get(id.as_str())?, tip.at, tip.away)),
                    0.,
                    tip.w.thickness,
                    aperture.pen,
                )
            })
        {
            continue;
        }
        let Some(body) = opening_lane([a, b]) else {
            continue;
        };
        if solids.iter().any(|m| conflicts(body, m.outline))
            || lanes
                .iter()
                .enumerate()
                .any(|(j, l)| j != i && conflicts(body, *l))
            || page
                .openings
                .iter()
                .any(|q| q.id != o.id && conflicts(body, slit(q.start, q.end)))
            || page.window_panes.iter().any(|p| {
                p.frame_opening_id != o.id
                    && conflicts(body, slit(p.observation.start, p.observation.end))
            })
        {
            continue;
        }
        proposals.push((
            i,
            body,
            Passage {
                id: &o.id,
                hosts: [&a.w.id, &b.w.id],
                ends: [a.at, b.at],
            },
        ));
    }
    if proposals.len().saturating_mul(proposals.len()) > work {
        return vec![];
    }
    let mut reject = HashSet::new();
    for (k, (i, body, p)) in proposals.iter().enumerate() {
        for (j, other, q) in &proposals[..k] {
            if p.ends.iter().any(|v| q.ends.contains(v)) || conflicts(*body, *other) {
                reject.insert(*i);
                reject.insert(*j);
            }
        }
    }
    proposals
        .into_iter()
        .filter_map(|(i, _, p)| {
            if reject.contains(&i) {
                return None;
            }
            rows[i]["placementHostWallIds"] = json!(p.hosts);
            rows[i]["placementThreshold"] = json!({"start":p.ends[0],"end":p.ends[1]});
            Some(p)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(door: bool, angle: f64) -> (PageScan, Vec<Value>, Vec<Value>) {
        let (mut page, mut decisions) =
            crate::placement::adaptive_faces::face_fixture(0., 1., false);
        let (_, mut wall, mut o) = crate::openings::physical_jambs::tests::fixture();
        page.primitives.clear();
        page.openings.clear();
        let u = Point::new(angle.cos(), angle.sin());
        let n = Point::new(-u.y, u.x);
        let at = |x: f64, y: f64| Point::new(100., 100.) + u * x + n * y;
        let mut ink = vec![];
        let mut add = |shape, pen| {
            let id = format!("pdf:p1:path:{}:subpath:1", ink.len() + 1);
            ink.push(Primitive {
                id: id.clone(),
                layer: Some("A-WALL".into()),
                layer_category_override: None,
                stroke_width: Some(pen),
                shape,
            });
            id
        };
        if door {
            add(
                Shape::Arc {
                    center: at(0., 5.),
                    radius: 30.,
                    start_angle: angle,
                    sweep: std::f64::consts::FRAC_PI_2,
                },
                0.4,
            );
        }
        let mut stroke = |x, y, a, b, pen| {
            add(
                Shape::Line {
                    start: at(x, y),
                    end: at(a, b),
                },
                pen,
            )
        };
        if door {
            for (x, y, w, h) in [(0., 5., 1.5, 30.), (0., 5., -2., -5.), (30., 5., 2., -5.)] {
                stroke(x, y, x + w, y, 0.4);
                stroke(x, y, x, y + h, 0.4);
                stroke(x + w, y, x + w, y + h, 0.4);
                stroke(x, y + h, x + w, y + h, 0.4);
            }
            for i in 0..7 {
                let x = -2. + 5. * (i as f64);
                stroke(x, -5., x + 4., -5., 0.4);
            }
        } else {
            o.kind = OpeningKind::Window;
            o.evidence = OpeningEvidence::FiniteWindowAssembly;
            o.id = "glazing".into();
            o.start = at(4., 0.);
            o.end = at(26., 0.);
            o.hinge = None;
            o.swing_observations.clear();
            o.source_ids = vec![stroke(4., -1., 4., 2., 0.4), stroke(26., 2., 26., -1., 0.4)];
            for y in [-1., 2.] {
                o.source_ids.push(stroke(4., y, 26., y, 0.4));
                stroke(4., y, -2., y, 0.4);
                stroke(26., y, 32., y, 0.4);
            }
            for y in [-5., 5.] {
                stroke(-2., y, 32., y, 0.4);
            }
            page.openings.push(o);
        }
        let caps = [-2., 32.].map(|x| {
            vec![
                stroke(x, -5., x, -1., 0.9),
                stroke(x, -1., x, 2., 0.9),
                stroke(x, 2., x, 5., 0.9),
            ]
        });
        page.primitives = ink;
        page.pdf_input=Some(serde_json::from_value(json!({"analysisRevision":2,"route":"vector","vectorPrimitiveCount":page.primitives.len(),
             "sourceImageIds":[],"imageCoverage":0.,"renderWidth":0,"renderHeight":0,
             "threshold":0,"rasterSourceIds":[],"bands":[]})).unwrap());
        wall.start = at(-35., 0.);
        wall.end = at(-2., 0.);
        let mut other = wall.clone();
        other.id = "counterpart".into();
        other.start = at(32., 0.);
        other.end = at(85., 0.);
        page.walls = vec![wall, other];
        let mut d = decisions.pop().unwrap();
        d.reason = WallReason::SourceBoundedCompositeStock;
        d.status = WallStatus::Ready;
        d.placement_extent = None;
        page.placement_decisions = Some(
            page.walls
                .iter()
                .zip(caps)
                .map(|(w, ids)| {
                    let mut dec = d.clone();
                    dec.wall_id = w.id.clone();
                    dec.support_source_ids = ids;
                    dec
                })
                .collect(),
        );
        if door {
            crate::openings::composite_swing::append(&mut page).unwrap();
        }
        assert_eq!(page.openings.len(), 1);
        let o = &page.openings[0];
        let rows = vec![json!({"id":o.id,"start":o.start,"end":o.end,"placementHostWallIds":[]})];
        let barriers=page.walls.iter().map(|w|json!({"wallId":w.id,"thickness":w.thickness,"spans":[{"start":w.start,"end":w.end}]})).collect();
        (page, barriers, rows)
    }

    #[test]
    fn original_swing_and_glass_keep_their_measures() {
        for is_door in [true, false] {
            for angle in [0., 0.66, 2.5] {
                let (page, mut barriers, mut rows) = fixture(is_door, angle);
                let orig = rows.clone();
                barriers.reverse();
                let proof = attach(&page, &barriers, &[], &mut rows);
                assert_eq!(proof.len(), 1, "door={is_door} angle={angle}");
                assert_eq!(proof[0].hosts, ["observed wall", "counterpart"]);
                assert_eq!(proof[0].ends, [page.walls[0].end, page.walls[1].start]);
                assert_eq!(rows[0]["start"], orig[0]["start"]);
                assert_eq!(rows[0]["end"], orig[0]["end"]);
                assert_eq!(
                    rows[0]["placementThreshold"]["start"],
                    json!(page.walls[0].end)
                );
                assert!(attach(&page, &barriers, &[], &mut rows).is_empty());
            }
        }
    }
    #[test]
    fn short_pane_needs_both_frame_sides_full_caps_and_each_face() {
        let (page, _, _) = fixture(false, 0.);
        for i in 0..page.primitives.len() {
            let mut ink = page.primitives.clone();
            ink.remove(i);
            assert!(
                full_window(&page.openings[0], &ink).is_none(),
                "removed {i}"
            );
        }
        let mut ink = page.primitives.clone();
        ink[0].layer = Some("A-FURN".into());
        assert!(full_window(&page.openings[0], &ink).is_none());
    }
    #[test]
    fn reject_changed_signed_or_trimmed_geometry_and_occupied_lane() {
        for door in [false, true] {
            for change in 0..7 {
                let (mut page, mut barriers, mut rows) = fixture(door, 0.);
                match change{
                    0=>barriers[0]["spans"][0]["end"]["x"]=json!(97.9),
                    1=>{page.placement_decisions.as_mut().unwrap()[1].support_source_ids.pop();},
                    2=>barriers.push(json!({"wallId":"post","thickness":1.,"spans":[{"start":{"x":99.,"y":94.},"end":{"x":99.,"y":101.}}]})),
                    3=>rows[0]["placementHostWallIds"]=json!(["already-assigned"]),
                    4=>rows.push(json!({"id":"other","placementThreshold":{"start":{"x":102.,"y":94.},"end":{"x":102.,"y":105.}}})),
                    5=>page.placement_decisions.as_mut().unwrap()[0].status=WallStatus::Review,
                    _=>{page.primitives.remove(0);},
                }
                let old = rows.clone();
                assert!(
                    attach(&page, &barriers, &[], &mut rows).is_empty(),
                    "change {change}"
                );
                assert_eq!(old, rows);
            }
        }
    }
}
