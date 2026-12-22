//! A surveyed gap is only a candidate. Verify the two jambs, the empty
//! passage and a coherent door symbol in the original pixel lattice.
//! Ordinary assembly and the physical wall endpoints remain unchanged.
use super::pocket_sliding::{overlaps, physical_exclusions, strip};
use super::survey_patch::Patch;
use crate::{
    input::raster::{PdfInput, PdfRoute, RasterBand, RasterCoursePatch, glazing},
    model::*,
    semantics::{RoutingItem, RoutingKind, Span},
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

const PREFIX: &str = "survey-door:";
const ERR: &str = "survey door differs from its measured gap or source pixels";
const LIMIT: usize = 1_500_000;
const PATCH_LIMIT: usize = 1_200_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DoorReceipt {
    pub band_indices: [usize; 2],
    pub start: Point,
    pub end: Point,
    symbol: Symbol,
    pub patch: Patch,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Symbol {
    Hinged(Vec<Leaf>),
    Folding { height: f64 },
    Sliding { depth: f64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Leaf {
    pivot: Point,
    open: Point,
    closed: Point,
    clipped: bool,
}

#[derive(Clone, Copy)]
struct Gap {
    start: Point,
    end: Point,
    axis: Point,
    normal: Point,
    width: f64,
    length: f64,
}
impl Gap {
    fn between(bands: &[RasterBand], ij: [usize; 2]) -> Option<Self> {
        let [i, j] = ij;
        if i >= j {
            return None;
        }
        let (a, b) = (bands.get(i)?, bands.get(j)?);
        let (start, end) = [
            (a.start, b.start),
            (a.start, b.end),
            (a.end, b.start),
            (a.end, b.end),
        ]
        .into_iter()
        .min_by(|(p, q), (r, s)| p.distance(*q).total_cmp(&r.distance(*s)))?;
        let axis = (end - start).unit();
        let normal = Point::new(-axis.y, axis.x);
        let width = (a.thickness + b.thickness) * 0.5;
        let length = start.distance(end);
        let valid = |b: &RasterBand| {
            b.hatch.is_none()
                && b.width_pixels >= 8.
                && b.boundary_coverage.iter().all(|&c| c >= 0.85)
                && b.start.distance(b.end) >= 1.6 * width
                && b.thickness > 0.
                && b.thickness.is_finite()
        };
        if !valid(a)
            || !valid(b)
            || !(0.85..=1.15).contains(&(a.thickness / b.thickness))
            || !(2.5..=18.).contains(&(length / width))
            || (a.start + a.end - start - start).dot(axis) >= 0.
            || (b.start + b.end - end - end).dot(axis) <= 0.
            || [a, b]
                .iter()
                .any(|b| (b.end - b.start).unit().cross(axis).abs() * length > 0.13 * width)
        {
            return None;
        }
        // Do not borrow support across an intervening pier or crossing.
        let body = strip(start, end, width * 0.80);
        if bands
            .iter()
            .enumerate()
            .any(|(k, w)| k != i && k != j && overlaps(body, strip(w.start, w.end, w.thickness)))
        {
            return None;
        }
        Some(Self {
            start,
            end,
            axis,
            normal,
            width,
            length,
        })
    }
    fn at(self, x: f64, y: f64) -> Point {
        self.start + self.axis * x + self.normal * y
    }
    // Two independently fitted runs can be fractionally oblique to the
    // chord joining their tips. Project both corners of each finite cap
    // onto that chord, retaining only its clear interval. Nothing moves
    // on either wall, and the full material intersection veto still applies.
    fn clear_interval(self, supports: [&RasterBand; 2], pixel: f64) -> Option<[Point; 2]> {
        let [left, right] = supports.map(|b| {
            let tangent = (b.end - b.start).unit();
            tangent.cross(self.axis).abs() * b.thickness * 0.5
        });
        if left.max(right) > pixel * 0.10 || left + right >= self.length {
            return None;
        }
        Some([self.start + self.axis * left, self.end - self.axis * right])
    }
    fn bounds(self, dim: [usize; 2], scale: [f64; 2]) -> Option<[usize; 4]> {
        let padding = self.width * 0.70;
        let radius = self.length * 1.04 + self.width * 0.55;
        let mut l = dim;
        let mut h = [0; 2];
        for x in [-padding, self.length + padding] {
            for y in [-radius, radius] {
                let v = self.at(x, y);
                for (i, s) in [v.x, v.y].into_iter().enumerate() {
                    let z = s / scale[i];
                    if !z.is_finite() {
                        return None;
                    }
                    l[i] = l[i].min(z.floor() as usize);
                    h[i] = h[i].max((z.ceil() as usize).min(dim[i]));
                }
            }
        }
        (l[0] < h[0] && l[1] < h[1]).then_some([l[0], l[1], h[0], h[1]])
    }
}

struct Ink<'a> {
    patch: &'a RasterCoursePatch,
    scale: [f64; 2],
    gap: Gap,
}
impl Ink<'_> {
    fn index(&self, x: f64, y: f64) -> Option<usize> {
        let p = self.gap.at(x, y);
        let x = (p.x / self.scale[0]).floor() as i32;
        let y = (p.y / self.scale[1]).floor() as i32;
        let [l, t, r, b] = self.patch.bounds.map(|v| v as i32);
        if x < l || x >= r || y < t || y >= b {
            return None;
        }
        Some(((y - t) * (r - l) + x - l) as usize)
    }
    fn dark(&self, x: f64, y: f64) -> bool {
        self.index(x, y).is_some_and(|i| self.patch.neutral_ink[i])
    }
    fn px(&self) -> f64 {
        self.scale[0].max(self.scale[1])
    }
    fn tol(&self) -> f64 {
        (self.gap.width * 0.065).clamp(1.75 * self.px(), 4.0 * self.px())
    }
    fn jamb(&self, high: bool) -> Option<f64> {
        let w = self.gap.width;
        let d = if high { -1. } else { 1. };
        let p = if high { self.gap.length } else { 0. };
        let step = self.px();
        // Require one transverse cap, rather than a collection of
        // different first hits (a fold can obscure part of the jamb).
        // Scan inward from free space and allow a single pixel of shear.
        let at = |k: i32| p + d * step * k as f64;
        let n = (w * 0.30 / step).ceil().min(128.) as i32;
        let center = (-n..=n).rev().find(|&k| {
            (-8..=8)
                .filter(|&i| {
                    let y = w * i as f64 / 20.;
                    self.dark(at(k), y) || self.dark(at(k - 1), y)
                })
                .count()
                >= 15
        })?;
        let x = at(center - 1);
        // Verify both returning faces rather than inferring a jamb from
        // one narrow perpendicular stroke or a piece of the swing.
        for sign in [-1., 1.] {
            let count = (1..=8)
                .filter(|&k| {
                    let a = p - d * w * k as f64 / 17.;
                    (0..9).any(|j| self.dark(a, sign * w * (0.35 + j as f64 * 0.035)))
                })
                .count();
            if count < 7 {
                return None;
            }
        }
        Some(x)
    }

    // A line needs continuous narrow ink and clear flanks. Broad filled
    // strips, text boxes and hatch fields should fail the contrast check.
    fn stroke(&self, a: [f64; 2], b: [f64; 2]) -> bool {
        let u = Point::new(b[0] - a[0], b[1] - a[1]);
        let n = Point::new(-u.y, u.x).unit() * self.tol();
        let mut hits = 0;
        let mut flank = 0;
        let mut miss = 0;
        for i in 0..26 {
            let p = Point::new(a[0], a[1]) + u * (0.08 + 0.84 * i as f64 / 25.);
            let hit = |s: f64| self.dark(p.x + n.x * s, p.y + n.y * s);
            if (-4..=4).any(|k| hit(k as f64 / 4.)) {
                hits += 1;
                miss = 0;
            } else {
                miss += 1;
            }
            if miss > 3 {
                return false;
            }
            flank += i32::from(hit(-3.)) + i32::from(hit(3.));
        }
        hits >= 22 && flank <= 9
    }

    fn swing(&self, x: f64, target: f64, y: f64, side: f64) -> Option<Leaf> {
        let r = (target - x).abs();
        let dir = (target - x).signum();
        if r < 1.6 * self.gap.width || r < 40. * self.px() {
            return None;
        }
        // The capture rectangle encloses both entire swings unless it
        // was clipped by the sheet. Never project a tip beyond the page.
        let clipped = self.index(x, y + side * r).is_none();
        let (open, reach) = if clipped {
            let step = self.px() * 0.5;
            let last = (0..=(r * 0.12 / step).min(512.) as usize)
                .map(|i| r - step * i as f64)
                .find(|&t| self.index(x, y + side * t).is_some())?;
            let tip = (0..=4).find_map(|i| {
                let v = y + side * (last - step * i as f64);
                [0, 1, -1, 2, -2, 3, -3, 4, -4].into_iter().find_map(|k| {
                    let u = x + k as f64 * self.tol() / 4.;
                    self.dark(u, v).then(|| self.gap.at(u, v))
                })
            })?;
            (tip, last)
        } else {
            (self.gap.at(x, y + side * r), r)
        };
        if !self.stroke([x, y + side * self.gap.width * 0.48], [x, y + side * reach]) {
            return None;
        }
        let mut hits = [0; 3];
        let mut flank = 0;
        let tol = 1.6 * self.tol();
        // A partial arc can lose its start inside the host. Insist on
        // curvature and radius support in all three independent sectors.
        let end = if clipped {
            // Retain at least 63 degrees and re-test all three sectors
            // against the original radius, never the shortened leaf.
            (110..=148).rev().map(|q| q as f64 / 100.).find(|&theta| {
                self.index(x + r * dir * theta.cos(), y + r * side * theta.sin())
                    .is_some()
            })?
        } else {
            1.48
        };
        for i in 0..36 {
            let (sn, cs) = (0.18 + (end - 0.18) * i as f64 / 35.).sin_cos();
            let hit =
                |shift: f64| self.dark(x + (r + shift) * dir * cs, y + (r + shift) * side * sn);
            if (-6..=6).any(|j| hit(j as f64 / 6. * tol)) {
                hits[i / 12] += 1;
            }
            flank += i32::from(hit(-3. * tol)) + i32::from(hit(3. * tol));
        }
        if hits.iter().sum::<usize>() < 29 || hits.iter().any(|&n| n < 7) || flank > 11 {
            return None;
        }
        Some(Leaf {
            pivot: self.gap.at(x, y),
            closed: self.gap.at(target, y),
            open,
            clipped,
        })
    }
    fn evidence(&self) -> Option<Symbol> {
        let (l, r) = (self.jamb(false)?, self.jamb(true)?);
        let len = r - l;
        let w = self.gap.width;
        if len < 2.5 * w || len < 45. * self.px() {
            return None;
        }
        // A clear passage cannot have a continuous mullion or one long
        // furniture edge across its middle. Check several parallel runs.
        let full = (-4..=4).any(|j| {
            (1..20)
                .filter(|&i| self.dark(l + len * i as f64 / 20., w * j as f64 / 10.))
                .count()
                > 14
        });
        if full {
            return None;
        }
        let mut matches = vec![];
        for side in [-1., 1.] {
            for (x, z) in [(l, r), (r, l)] {
                let dir = (z - x).signum();
                // The jamb estimator reads the inner edge of a pen. Its
                // pivot can lie a few source samples back inside the stock.
                let swing = |x: f64, z: f64| {
                    [0., 0.45 * w].into_iter().find_map(|off| {
                        (0..=3).find_map(|k| {
                            let correction = k as f64 * self.px();
                            self.swing(x - dir * correction, z + dir * correction, side * off, side)
                        })
                    })
                };
                if let Some(leaf) = swing(x, z) {
                    matches.push(Symbol::Hinged(vec![leaf]));
                }
            }
            for off in [0., 0.45 * w] {
                let mid = (l + r) * 0.5;
                let pair = (0..=3).find_map(|k| {
                    let dx = k as f64 * self.px();
                    Some(vec![
                        self.swing(l - dx, mid, side * off, side)?,
                        self.swing(r + dx, mid, side * off, side)?,
                    ])
                });
                if let Some(pair) = pair {
                    matches.push(Symbol::Hinged(pair));
                    break;
                }
            }
            // Four independently drawn leaves must form two matching
            // folds with the shared ridge on the measured threshold.
            if let Some(height) = (16..=44)
                .map(|h| side * len * h as f64 / 100.)
                .find(|&height| {
                    let vertex = |i: usize| {
                        [
                            l + len * i as f64 / 4.,
                            if i % 2 == 0 { 0. } else { height },
                        ]
                    };
                    (0..4).all(|i| self.stroke(vertex(i), vertex(i + 1)))
                })
            {
                matches.push(Symbol::Folding { height });
            }
        }
        // A sliding pair has two distinct heights, a short overlap and
        // clear continuations at opposite ends. Continuous glazing fails.
        for sign in [-1., 1.] {
            if let Some(depth) = (10..=32)
                .map(|i| sign * w * i as f64 / 100.)
                .find(|&depth| {
                    if depth.abs() < 1.5 * self.tol() {
                        return false;
                    }
                    let a = l + len * 0.42;
                    let b = r - len * 0.42;
                    self.stroke([l, depth], [b, depth])
                        && self.stroke([a, -depth], [r, -depth])
                        // Both tracks must be visible simultaneously across a
                        // finite overlap. A pair of wall-side lines that ends
                        // near the middle does not establish sliding leaves.
                        && [-0.02, 0., 0.02].into_iter().all(|offset| {
                            let mid = l + len * (0.5 + offset);
                            !self.dark(mid, 0.) && [-depth, depth].into_iter().all(|y| {
                                (-4..=4).any(|k| self.dark(mid, y + self.tol() * k as f64 / 4.))
                            })
                        })
                        && (2..=8).all(|i| {
                            let x = len * i as f64 / 24.;
                            (-2..=2).all(|k| {
                                let s = k as f64 * self.tol() * 0.5;
                                !self.dark(l + x, -depth + s) && !self.dark(r - x, depth + s)
                            }) && !self.dark(l + x, 0.)
                                && !self.dark(r - x, 0.)
                        })
                })
            {
                matches.push(Symbol::Sliding { depth });
            }
        }
        if matches.len() == 1 {
            matches.pop()
        } else {
            None
        }
    }
}

fn setup(info: &PdfInput, size: [f64; 2]) -> Option<([usize; 2], [f64; 2])> {
    let dim = [info.render_width, info.render_height];
    if info.route != PdfRoute::Raster
        || info.analysis_revision != 1
        || info.threshold != 174
        || info.source_image_ids.len() != 1
        || info.vector_primitive_count != 0
        || !(2..=64).contains(&info.bands.len())
        || dim.iter().any(|&v| !(96..=3200).contains(&v))
        || !info.bands.iter().all(|b| {
            b.face_source_ids.iter().all(|id| {
                id.starts_with("raster:trace:inclined-")
                    || id.starts_with("raster:trace:outline:")
                    || id.starts_with("raster:trace:stock:")
            })
        })
    {
        return None;
    }
    let scale = [size[0] / dim[0] as f64, size[1] / dim[1] as f64];
    if !scale.iter().all(|v| v.is_finite() && *v > 0.)
        || !(0.99..=1.01).contains(&(scale[0] / scale[1]))
    {
        return None;
    }
    Some((dim, scale))
}

pub(crate) fn collect(
    info: &PdfInput,
    rgba: &[u8],
    eligible: &[bool],
    size: [f64; 2],
    remaining: &mut usize,
) -> Vec<DoorReceipt> {
    let Some(([w, h], scale)) = setup(info, size) else {
        return vec![];
    };
    if rgba.len() != w * h * 4 || eligible.len() != w * h {
        return vec![];
    }
    let mut out = vec![];
    let mut work = 6_000_000usize;
    let mut left = LIMIT.min(*remaining);
    for i in 0..info.bands.len() {
        for j in i + 1..info.bands.len() {
            let Some(gap) = Gap::between(&info.bands, [i, j]) else {
                continue;
            };
            let Some(rect @ [x, y, r, b]) = gap.bounds([w, h], scale) else {
                continue;
            };
            let count = (r - x) * (b - y);
            if count > left || count > PATCH_LIMIT || out.len() >= 8 {
                continue;
            }
            let Some(next) = work.checked_sub(count) else {
                continue;
            };
            work = next;
            if (y..b).any(|v| eligible[v * w + x..v * w + r].contains(&false)) {
                continue;
            }
            let patch = glazing::capture(rgba, w, rect);
            let view = Ink {
                patch: &patch,
                scale,
                gap,
            };
            if let Some(symbol) = view.evidence()
                && let Some(patch) = Patch::pack(&patch)
            {
                out.push(DoorReceipt {
                    band_indices: [i, j],
                    start: gap.start,
                    end: gap.end,
                    symbol,
                    patch,
                });
                *remaining -= count;
                left -= count;
            }
        }
    }
    out
}

pub(crate) fn verify(info: &PdfInput, src: &[Primitive], size: [f64; 2]) -> Result<(), String> {
    if info.survey_doors.is_empty() {
        return Ok(());
    }
    let (dim, scale) = setup(info, size).ok_or(ERR)?;
    let Some(Primitive {
        shape: Shape::Image { min, max },
        ..
    }) = src.iter().find(|p| p.id == info.source_image_ids[0])
    else {
        return Err(ERR.into());
    };
    if info.survey_doors.len() > 8 {
        return Err(ERR.into());
    }
    let mut budget = LIMIT;
    let mut previous = None;
    for r in &info.survey_doors {
        let gap = Gap::between(&info.bands, r.band_indices).ok_or(ERR)?;
        let bounds @ [x, y, u, v] = gap.bounds(dim, scale).ok_or(ERR)?;
        let count = (u - x) * (v - y);
        budget = budget.checked_sub(count).ok_or(ERR)?;
        if r.start != gap.start
            || r.end != gap.end
            || previous.is_some_and(|q| q >= r.band_indices)
            || count > PATCH_LIMIT
            || r.patch.bounds != bounds.map(|v| v as u32)
            || r.patch.samples() != Some(count)
            || x as f64 * scale[0] < min.x - scale[0]
            || y as f64 * scale[1] < min.y - scale[1]
            || u as f64 * scale[0] > max.x + scale[0]
            || v as f64 * scale[1] > max.y + scale[1]
        {
            return Err(ERR.into());
        }
        // Never unpack an unbounded receipt. The predicted geometry,
        // footprint and remaining page budget are authoritative here.
        let raw = r.patch.unpack().ok_or(ERR)?;
        if raw.luma.len() != count
            || raw.neutral_ink.len() != count
            || raw
                .neutral_ink
                .iter()
                .zip(&raw.luma)
                .any(|(&ink, &l)| ink && l >= 174)
        {
            return Err(ERR.into());
        }
        let ink = Ink {
            patch: &raw,
            gap,
            scale,
        };
        if ink.evidence().as_ref() != Some(&r.symbol) {
            return Err(ERR.into());
        }
        previous = Some(r.band_indices);
    }
    Ok(())
}

#[cfg(test)]
mod tests;

fn detect(page: &PageScan) -> Result<Vec<Opening>, String> {
    let Some(info) = &page.pdf_input else {
        return Ok(vec![]);
    };
    if info.survey_doors.is_empty() {
        return Ok(vec![]);
    }
    verify(info, &page.primitives, [page.width, page.height])?;
    let image = &info.source_image_ids[0];
    let mut blocked = physical_exclusions(page);
    blocked.extend(page.opening_evidence().map(|o| strip(o.start, o.end, 1.)));
    let mut out = vec![];
    for r in &info.survey_doors {
        let gap = Gap::between(&info.bands, r.band_indices).ok_or(ERR)?;
        let pixel =
            (page.width / info.render_width as f64).min(page.height / info.render_height as f64);
        let Some([start, end]) = gap.clear_interval(r.band_indices.map(|i| &info.bands[i]), pixel)
        else {
            continue;
        };
        let body = strip(start, end, gap.width);
        if blocked.iter().any(|&b| overlaps(body, b)) {
            continue;
        }
        let [Some(a), Some(b)] = r.band_indices.map(|i| {
            let band = &info.bands[i];
            let mut walls = page.walls.iter().filter(|w| {
                w.curve.is_none()
                    && w.source_ids.len() == 2
                    && band
                        .face_source_ids
                        .iter()
                        .all(|id| w.source_ids.contains(id))
                    && ((w.start == band.start && w.end == band.end)
                        || (w.end == band.start && w.start == band.end))
                    && (w.thickness - band.thickness).abs() < 1e-6
            });
            let wall = walls.next()?;
            walls.next().is_none().then_some(wall)
        }) else {
            continue;
        };
        if a.id == b.id {
            continue;
        }
        let mut swings = vec![];
        let operation = match &r.symbol {
            Symbol::Folding { .. } => "Folding",
            Symbol::Sliding { .. } => "Sliding",
            Symbol::Hinged(leaves) => {
                for l in leaves.iter().filter(|l| !l.clipped) {
                    swings.push(SwingObservation {
                        arc_source_id: image.clone(),
                        segment_source_ids: vec![],
                        hinge: l.pivot,
                        closed_tip: l.closed,
                        open_tip: l.open,
                        leaf_tolerance: 3. * page.width / info.render_width as f64,
                        open_leaf_source_ids: vec![image.clone()],
                        closed_leaf_source_ids: vec![],
                    });
                }
                "Hinged"
            }
        };
        let mut source_ids = vec![image.clone()];
        source_ids.extend(a.source_ids.iter().chain(&b.source_ids).cloned());
        blocked.push(body);
        out.push(Opening {
            id: format!("{PREFIX}{}:{}", page.page_number, out.len() + 1),
            page: page.page_number,
            kind: OpeningKind::Door,
            operation: operation.into(),
            host_wall_id: a.id.clone(),
            host_wall_ids: vec![a.id.clone(), b.id.clone()],
            start,
            end,
            hinge: match &r.symbol {
                Symbol::Hinged(leaves) => leaves.first().map(|s| s.pivot),
                _ => None,
            },
            swing_observations: swings,
            source_ids,
            evidence: OpeningEvidence::RasterSurveyDoor,
            requires_review: true,
            physical_jambs: None,
        });
    }
    Ok(out)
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
    let doors = detect(page)?;
    page.semantics.routing.extend(doors.iter().map(route));
    page.openings.extend(doors);
    Ok(())
}
pub(crate) fn rewind(page: &mut Cow<'_, PageScan>, enabled: bool) -> Result<(), String> {
    let first = page
        .openings
        .iter()
        .position(|o| o.id.starts_with(PREFIX) || o.evidence == OpeningEvidence::RasterSurveyDoor)
        .unwrap_or(page.openings.len());
    let n = page
        .semantics
        .routing
        .len()
        .checked_sub(page.openings.len() - first)
        .ok_or(ERR)?;
    if page.semantics.routing[..n]
        .iter()
        .any(|q| q.entity_id.starts_with(PREFIX))
    {
        return Err(ERR.into());
    }
    if !enabled {
        return if first < page.openings.len()
            || page
                .pdf_input
                .as_ref()
                .is_some_and(|i| !i.survey_doors.is_empty())
        {
            Err(ERR.into())
        } else {
            Ok(())
        };
    }
    if first == page.openings.len() {
        return if detect(page)?.is_empty() {
            Ok(())
        } else {
            Err(ERR.into())
        };
    }
    let p = page.to_mut();
    let doors = p.openings.split_off(first);
    let routing = p.semantics.routing.split_off(n);
    if doors != detect(p)?
        || serde_json::to_value(routing).map_err(|_| ERR)?
            != serde_json::to_value(doors.iter().map(route).collect::<Vec<_>>()).map_err(|_| ERR)?
    {
        return Err(ERR.into());
    }
    Ok(())
}
