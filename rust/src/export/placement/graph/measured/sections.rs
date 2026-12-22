//! Topology for independently recovered sections. A stem must actually touch
//! the placed face. A missing corner cell needs a continuous native outline
//! shared by both arms. Neither proof may extend the physical wall packet.
use super::super::assembly::{apertures, intersects_aperture};
use super::{Graph, HashMap, PageScan, Point, Wall, json, point_key, roundoff};
use crate::model::{BodyEvidence, Primitive, Shape, inside, segment_iter};
use crate::placement::recovery::junctions;
use crate::placement::{WallReason, WallStatus};

#[cfg(test)]
mod tests;

// Per-arm precision in PDF points, also enforced by the independent graph
// validator. This is only used with a single fully witnessed corner outline.
const OUTLINE_PRECISION: f64 = 1e-7;

// The placement replay verifies each section's source proof. Keep each
// family tied to its own receipt, even on mixed vector/raster pages.
fn witnessed(w: &Wall, reason: WallReason) -> bool {
    let (prefix, body) = match reason {
        WallReason::SourceBoundedWallSection => return w.id.starts_with("measured-section:"),
        WallReason::RepeatedLayerSection if w.source_ids.len() >= 4 => {
            ("layer-section:", BodyEvidence::ParallelFaces)
        }
        WallReason::SparseWallSection => ("sparse-body:", BodyEvidence::FilledBody),
        WallReason::OverprintedCore => ("overprinted-core:", BodyEvidence::FilledBody),
        WallReason::VerifiedWallSection
            if matches!(w.source_ids.as_slice(), [a,b] if a!=b)
                && w.body == BodyEvidence::ParallelFaces =>
        {
            ("verified-body:", BodyEvidence::ParallelFaces)
        }
        WallReason::VerifiedWallSection => ("verified-body:", BodyEvidence::FilledBody),
        WallReason::OutlinedRasterSection => ("outlined-raster:", BodyEvidence::ParallelFaces),
        WallReason::CompoundWallSection if w.source_ids.windows(2).any(|p| p[0] != p[1]) => {
            ("compound-body:", BodyEvidence::ParallelFaces)
        }
        _ => return false,
    };
    w.id.starts_with(prefix) && w.body == body
}

fn legacy_pair(a: &Wall, b: &Wall) -> bool {
    a.id.starts_with("measured-section:") && b.id.starts_with("measured-section:")
}

pub(super) struct Joint<'a> {
    ids: [&'a str; 2],
    ends: [Point; 2],
    center: Option<Point>,
    sources: Vec<&'a str>,
}

impl<'a> Joint<'a> {
    pub(super) fn through_cut(&self) -> Option<(&'a str, Point)> {
        self.center.is_none().then_some((self.ids[1], self.ends[1]))
    }
}

struct Sheet<'a> {
    source: HashMap<&'a str, &'a Primitive>,
    masks: Vec<(&'a str, Point, Point)>,
    openings: Vec<[Point; 2]>,
    budget: usize,
}

impl<'a> Sheet<'a> {
    fn matched_pens(&self, w: &Wall) -> bool {
        if !w.id.starts_with("verified-body:") || w.body != BodyEvidence::ParallelFaces {
            return true;
        }
        let [a, b] = w.source_ids.as_slice() else {
            return false;
        };
        let pen = |id: &str| self.source.get(id).and_then(|p| p.stroke_width);
        a != b && pen(a).is_some_and(|t| t.is_finite() && t > 0. && pen(b) == Some(t))
    }
    fn new(page: &'a PageScan) -> Self {
        let source = page.primitives.iter().map(|p| (p.id.as_str(), p)).collect();
        let masks = page
            .primitives
            .iter()
            .filter_map(|p| {
                let (lo, hi) = match &p.shape {
                    Shape::Polyline {
                        filled: true,
                        points,
                        ..
                    } => {
                        let (mut lo, mut hi) = (*points.first()?, *points.first()?);
                        for pt in points {
                            lo.x = lo.x.min(pt.x);
                            lo.y = lo.y.min(pt.y);
                            hi.x = hi.x.max(pt.x);
                            hi.y = hi.y.max(pt.y);
                        }
                        (lo, hi)
                    }
                    Shape::Image { min, max } => (*min, *max),
                    _ => return None,
                };
                Some((p.id.as_str(), lo, hi))
            })
            .collect();
        Self {
            source,
            masks,
            openings: apertures(page),
            budget: 8_000_000,
        }
    }
    fn elbow(&mut self, a: &'a Wall, b: &'a Wall, h: Point, u: Point, v: Point) -> Option<&'a str> {
        // Each arm stops at the inner plane of its neighbour. A common
        // drawing path must continue into both arms without a boundary,
        // cutout or foreign paint anywhere inside the shared cell.
        let mut common = a.source_ids.iter().filter(|s| b.source_ids.contains(s));
        let key = common.next()?.as_str();
        if common.next().is_some() {
            return None;
        }
        let p = *self.source.get(key)?;
        let Shape::Polyline {
            points,
            filled,
            closed,
        } = &p.shape
        else {
            return None;
        };
        if points.len() < 4
            || points.len() > 4096
            || (!*closed && points.first() != points.last())
            || (*filled
                && (a.body != BodyEvidence::FilledBody || b.body != BodyEvidence::FilledBody))
            || (!*filled
                && (a.body != BodyEvidence::ParallelFaces || b.body != BodyEvidence::ParallelFaces))
        {
            return None;
        }
        self.budget = self
            .budget
            .checked_sub(self.masks.len() + points.len() * 5)?;
        let (dx, dy) = (b.thickness * 0.5, a.thickness * 0.5);
        let e = if legacy_pair(a, b) && key.starts_with("pdf:") && key.contains(":path:") {
            OUTLINE_PRECISION
        } else {
            roundoff(a).max(roundoff(b))
        };
        let sx = dx * u.x.abs() + dy * v.x.abs();
        let sy = dx * u.y.abs() + dy * v.y.abs();
        if self.masks.iter().any(|&(id, lo, hi)| {
            id != key
                && hi.x > h.x - sx + e
                && hi.y > h.y - sy + e
                && lo.x < h.x + sx - e
                && lo.y < h.y + sy - e
        }) {
            return None;
        }
        let connected = |offset: Point| inside(h - offset, points);
        if !connected(Point::default()) || !connected(u * (dx * 1.1)) || !connected(v * (dy * 1.1))
        {
            return None;
        }
        // Require a real turn in both exterior faces, not an unrelated
        // enclosing outline or a diagonal chamfer over the corner.
        let outer = h + u * dx + v * dy;
        let mut x = false;
        let mut y = false;
        for (start, end) in segment_iter(&p.shape) {
            if intersects_aperture(&[[start, end]], h, u, v, dx - e, dy - e) {
                return None;
            }
            let reaches = |other: Point| {
                [outer, other].iter().all(|&s| {
                    super::on_segment(s, start, end).0.distance(s) <= e
                        && s.distance(start) + s.distance(end) <= start.distance(end) + e
                })
            };
            x |= reaches(outer - u * (2. * dx));
            y |= reaches(outer - v * (2. * dy));
        }
        (x && y).then_some(key)
    }
}

pub(super) fn collect<'a>(
    page: &'a PageScan,
    walls: &HashMap<&'a str, &'a Wall>,
) -> Vec<Joint<'a>> {
    // A short through cell may host a perpendicular stem. The same
    // exception must never turn arbitrary short strokes into hosts.
    let profiles = page
        .finish_visibility
        .as_ref()
        .filter(|v| v.profile_junctions.is_some());
    let through = profiles
        .and_then(|v| v.profile_junctions.as_deref())
        .unwrap_or_default();
    let sections: Vec<_> = page
        .placement_decisions
        .iter()
        .flatten()
        .filter_map(|d| {
            if d.status != WallStatus::Ready
                || !d.opening_ids.is_empty()
                || d.placement_extent.is_some()
            {
                return None;
            }
            let w = *walls.get(d.wall_id.as_str())?;
            (witnessed(w, d.reason)
                && w.curve.is_none()
                && w.thickness > 0.
                && (1..=32).contains(&w.source_ids.len())
                && (w.start.distance(w.end) > w.thickness
                    || (d.reason == WallReason::SourceBoundedWallSection
                        && through.iter().any(|s| junctions::matches(s, w)))))
            .then_some(w)
        })
        .collect();
    if !(2..=1024).contains(&sections.len()) || page.primitives.len() > 100_000 {
        return Vec::new();
    }
    let mut sheet = Sheet::new(page);
    let sections: Vec<_> = sections
        .into_iter()
        .filter(|w| sheet.matched_pens(w))
        .collect();
    let mut out = Vec::new();
    let profiled: Vec<_> = sections
        .iter()
        .map(|w| {
            profiles.is_some_and(|v| {
                v.profile_sections
                    .iter()
                    .chain(through)
                    .any(|s| junctions::matches(s, w))
            })
        })
        .collect();
    let mut visits = HashMap::new();
    for (i, &a) in sections.iter().enumerate() {
        for (p, back) in [(a.start, a.end), (a.end, a.start)] {
            let u = (p - back).unit();
            let ta = a.thickness * 0.5;
            for (j, &b) in sections.iter().enumerate() {
                let axis = (b.end - b.start).unit();
                if i == j || axis.dot(u).abs() > 1e-12 {
                    continue;
                }
                let tb = b.thickness * 0.5;
                let eps = roundoff(a).max(roundoff(b));
                let ideal = p + u * tb;
                let along = (ideal - b.start).dot(axis);
                let delta = (ideal - b.start).cross(axis).abs();
                // A recovered section may only meet the actual placed face.
                // The legacy drafting allowance is not a gap-filling rule.
                let legacy = legacy_pair(a, b);
                if !legacy && delta > eps {
                    continue;
                }
                // Some PDF transforms round the two separately drawn faces
                // to single precision before the scanner sees the coordinates.
                // Never use that allowance for a corner or for raster sources.
                let numeric = (2. * f64::from(f32::EPSILON) * ideal.x.abs().max(ideal.y.abs()))
                    .min(1.25e-5 * a.thickness.min(b.thickness));
                if delta > eps.max(numeric).max(2. * OUTLINE_PRECISION) {
                    continue;
                }
                let remaining = b.start.distance(b.end) - along;
                let h;
                if along >= ta - eps && remaining >= ta - eps {
                    if delta > eps.max(numeric) {
                        continue;
                    }
                    if delta > eps
                        && !a
                            .source_ids
                            .iter()
                            .chain(&b.source_ids)
                            .all(|s| s.starts_with("pdf:") && s.contains(":path:"))
                    {
                        continue;
                    }
                    // Split at the exact host projection. Neither wall is
                    // moved, trimmed or extended by the small discrepancy.
                    h = b.start + axis * along;
                    let depth = p.distance(h);
                    let Some(left) = sheet.budget.checked_sub(sheet.openings.len() + 1) else {
                        return vec![];
                    };
                    sheet.budget = left;
                    if intersects_aperture(
                        &sheet.openings,
                        (p + h) * 0.5,
                        axis,
                        u,
                        ta + eps,
                        depth * 0.5 + eps,
                    ) {
                        continue;
                    }
                    let mut sources: Vec<_> = a
                        .source_ids
                        .iter()
                        .chain(&b.source_ids)
                        .map(String::as_str)
                        .collect();
                    sources.sort_unstable();
                    sources.dedup();
                    if sources.iter().any(|s| !sheet.source.contains_key(s)) {
                        continue;
                    }
                    out.push(Joint {
                        ids: [&a.id, &b.id],
                        ends: [p, h],
                        center: None,
                        sources,
                    });
                } else if i < j && delta <= 2. * OUTLINE_PRECISION {
                    // v83 requires a visible, replayed material corner here.
                    // A native outline can survive an opaque erasure.
                    if profiled[i] || profiled[j] {
                        continue;
                    }
                    // A stack of independent rails proves only the placed
                    // faces. One of its rails cannot prove an entire elbow.
                    if !legacy && (a.source_ids.len() != 1 || b.source_ids.len() != 1) {
                        continue;
                    }
                    let (q, v) = if (along + ta).abs() <= 2. * OUTLINE_PRECISION {
                        (b.start, axis * -1.)
                    } else if (remaining + ta).abs() <= 2. * OUTLINE_PRECISION {
                        (b.end, axis)
                    } else {
                        continue;
                    };
                    // Each rail can inherit a slightly different centre when
                    // equivalent native faces are merged in rotated order.
                    // Do not privilege the first arm. Require the consensus
                    // point to satisfy both arms and the original outline.
                    let other = q + v * ta;
                    let tolerance = if legacy
                        && a.source_ids
                            .iter()
                            .chain(&b.source_ids)
                            .all(|s| s.starts_with("pdf:") && s.contains(":path:"))
                    {
                        OUTLINE_PRECISION
                    } else {
                        eps
                    };
                    h = (ideal + other) * 0.5;
                    if h.distance(ideal) > tolerance || h.distance(other) > tolerance {
                        continue;
                    }
                    let Some(left) = sheet.budget.checked_sub(sheet.openings.len() + 1) else {
                        return vec![];
                    };
                    sheet.budget = left;
                    if intersects_aperture(&sheet.openings, h, u, v, tb + tolerance, ta + tolerance)
                    {
                        continue;
                    }
                    let Some(source) = sheet.elbow(a, b, h, u, v) else {
                        continue;
                    };
                    out.push(Joint {
                        ids: [&a.id, &b.id],
                        ends: [p, q],
                        center: Some(h),
                        sources: vec![source],
                    });
                } else {
                    continue;
                }
                for pt in [p, h] {
                    *visits.entry(point_key(pt)).or_insert(0usize) += 1;
                }
                if let Some(j) = out.last().filter(|j| j.center.is_some()) {
                    *visits.entry(point_key(j.ends[1])).or_default() += 1;
                }
            }
        }
    }
    out.retain(|j| {
        j.ends
            .into_iter()
            .chain(j.center)
            .all(|pt| visits[&point_key(pt)] == 1)
    });
    out
}

pub(super) fn attach<'a>(g: &mut Graph<'a>, sections: Vec<Joint<'a>>) {
    let page = g.page;
    for (i, j) in sections.into_iter().enumerate() {
        let [Some(a), Some(b)] = [0, 1].map(|k| {
            let v = *g.at.get(&point_key(j.ends[k]))?;
            g.solids.contains(&(j.ids[k], v)).then_some(v)
        }) else {
            continue;
        };
        if g.vertices[a].degree != 1 {
            continue;
        }
        let (kind, hub) = if let Some(h) = j.center {
            if g.vertices[b].degree != 1 || g.at.contains_key(&point_key(h)) {
                continue;
            }
            ("section-corner", g.node(h))
        } else {
            if g.vertices[b].degree != 2 {
                continue;
            }
            ("section-through", b)
        };
        for tip in [a, b].into_iter().filter(|&v| v != hub) {
            if let Some(row) = g.link(tip, hub, &[]) {
                row["connectionId"] = json!(format!("p{page}:{kind}:{}", i + 1));
                row["connectionKind"] = json!("SourceBackedLiningContact");
                row["materialWallIds"] = json!(j.ids);
                row["sourceIds"] = json!(j.sources);
            }
        }
    }
}
