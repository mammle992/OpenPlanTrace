//! Rebuild the topology of a final, homogeneous set of layered sections.
//! A turn is an observed stack of concentric L-shaped rails. Centerlines
//! stop at their measured end planes, and the graph alone traverses a turn.
use super::*;
use crate::model::Shape;

pub(crate) const THRESHOLD: &str = "source_layered_frame_between_measured_hosts";
const TURN: &str = "nested_source_rails_no_material";
pub(super) const FLUSH_STEP: &str = "source_layered_flush_step_into_measured_corner";

pub(crate) fn applicable(page: &PageScan) -> bool {
    let Some(ds) = page.placement_decisions.as_ref() else {
        return false;
    };
    if page.pdf_input.is_none()
        || page.walls.len() != ds.len()
        || ds.len() > 4096
        || page.primitives.len() > 50_000
        || page.openings.len() > 512
        || page.openings.iter().any(|o| {
            !matches!(
                o.evidence,
                OpeningEvidence::RecessedGlazingFrame
                    | OpeningEvidence::StaggeredGlazedSlider
                    | OpeningEvidence::SampledJambSwing
            )
        })
    {
        return false;
    }
    let mut count = 0;
    for (w, d) in page.walls.iter().zip(ds) {
        if d.status != WallStatus::Ready {
            continue;
        }
        if d.wall_id != w.id
            || d.reason != WallReason::RepeatedLayerSection
            || d.placement_extent.is_some()
            || w.curve.is_some()
            || w.thickness <= 0.
            || !w.thickness.is_finite()
            || !w.start.finite()
            || !w.end.finite()
            || w.start == w.end
            || w.source_ids.len() < 4
        {
            return false;
        }
        count += 1;
    }
    (2..=512).contains(&count)
}

#[derive(Clone, Copy)]
struct End {
    p: Point,
    out: Point,
    width: f64,
}
fn ends(w: &Wall) -> [End; 2] {
    let dir = (w.end - w.start).unit();
    [
        End {
            p: w.start,
            out: dir * -1.,
            width: w.thickness,
        },
        End {
            p: w.end,
            out: dir,
            width: w.thickness,
        },
    ]
}

struct Rail<'a> {
    a: Point,
    b: Point,
    id: &'a str,
}
struct Ink<'a> {
    pens: Option<&'a std::collections::BTreeMap<String, f64>>,
    rails: Vec<Rail<'a>>,
    masks: Vec<(Point, Point)>,
}
impl<'a> Ink<'a> {
    fn new(page: &'a PageScan) -> Self {
        let mut rails = vec![];
        let mut masks = vec![];
        for p in &page.primitives {
            match &p.shape {
                Shape::Line { start, end }
                    if p.id.starts_with("pdf:") && !p.id.contains(":clip:") =>
                {
                    rails.push(Rail {
                        a: *start,
                        b: *end,
                        id: &p.id,
                    });
                }
                Shape::Image { min, max } => masks.push((*min, *max)),
                Shape::Polyline {
                    points,
                    filled: true,
                    ..
                } if !points.is_empty() => {
                    let (mut l, mut h) = (points[0], points[0]);
                    for p in points {
                        l.x = l.x.min(p.x);
                        l.y = l.y.min(p.y);
                        h.x = h.x.max(p.x);
                        h.y = h.y.max(p.y);
                    }
                    masks.push((l, h));
                }
                _ => {}
            }
        }
        Self {
            rails,
            masks,
            pens: page.finish_visibility.as_ref().map(|v| &v.layer_pen_widths),
        }
    }
    // The projecting section needs an actual, visible end cap, against a
    // second independently visible face. A scaled drawing tolerance alone
    // is insufficient to bridge a gap between the authored lines.
    fn seam(
        &self,
        end: End,
        face: &[String],
        gap: f64,
        spill: f64,
        work: &mut usize,
    ) -> Option<Vec<String>> {
        let pens = self.pens?;
        if pens.is_empty() || gap < 0. || gap > 0.04 * end.width {
            return None;
        }
        *work = work.saturating_sub(self.rails.len() + 1);
        if *work == 0 {
            return None;
        }
        let tol = 1e-4f64.min(end.width * 1.25e-5);
        let half = end.width * 0.5;
        let (mut cap, mut rail) = (None, None);
        for r in &self.rails {
            let (a, b) = (r.a - end.p, r.b - end.p);
            let (x, y) = (a.dot(end.out), b.dot(end.out));
            if (x - y).abs() > tol || x.abs() > gap + tol {
                continue;
            }
            let (p, q) = (a.cross(end.out), b.cross(end.out));
            let (lo, hi) = (p.min(q), p.max(q));
            let Some(&pen) = pens.get(r.id) else {
                continue;
            };
            if pen * 0.5 < gap.max(spill) {
                continue;
            }
            if x.abs() <= tol
                && y.abs() <= tol
                && (lo + half).abs() <= tol
                && (hi - half).abs() <= tol
            {
                cap = Some(r.id);
            } else if (x - gap).abs() <= tol
                && (y - gap).abs() <= tol
                && lo <= -half + spill + tol
                && hi >= half - spill - tol
                && face.iter().any(|id| id == r.id)
            {
                rail = Some(r.id);
            }
            if let (Some(c), Some(r)) = (cap, rail) {
                return Some(vec![c.to_string(), r.to_string()]);
            }
        }
        None
    }
    fn turn(
        &self,
        a: End,
        b: End,
        allowance: bool,
        work: &mut usize,
    ) -> Option<(Point, Vec<String>)> {
        let u = a.out;
        let v = b.out;
        if u.dot(v).abs() > 1e-5 || (a.width - b.width).abs() > a.width * 0.02 {
            return None;
        }
        let delta = b.p - a.p;
        let (dx, dy) = (b.width * 0.5, a.width * 0.5);
        let eps = 0.0001 * a.width.min(b.width);
        let extra = delta.dot(u) - dx;
        if extra < -eps
            || extra > if allowance { dx * 0.02 } else { eps }
            || (delta.dot(v) + dy).abs() > eps
        {
            return None;
        }
        let c = a.p + u * delta.dot(u);
        *work = work.saturating_sub(self.masks.len() + self.rails.len() + 1);
        if *work == 0 {
            return None;
        }
        let sx = u.x.abs() * dx + v.x.abs() * dy;
        let sy = u.y.abs() * dx + v.y.abs() * dy;
        let masked = self.masks.iter().any(|(l, h)| {
            h.x > c.x - sx + eps
                && h.y > c.y - sy + eps
                && l.x < c.x + sx - eps
                && l.y < c.y + sy - eps
        });
        // Use the two independent axes as the local frame. Two pieces
        // sharing the same elbow must each run back to its own end plane.
        let mut along = vec![];
        let mut across = vec![];
        let mut extensions = vec![];
        for r in &self.rails {
            let p = r.a - c;
            let q = r.b - c;
            let (x, y) = (p.dot(u), p.dot(v));
            let (xx, yy) = (q.dot(u), q.dot(v));
            if (y - yy).abs() <= eps && y.abs() <= dy + eps {
                let (l, h) = (x.min(xx), x.max(xx));
                if (l + dx).abs() <= eps && h <= dx + eps && h > l + eps {
                    along.push((h, y, r.id))
                }
                if extra > eps && (l + dx + extra).abs() <= eps && (h + dx).abs() <= eps {
                    extensions.push((y, r.id))
                }
            } else if (x - xx).abs() <= eps && x.abs() <= dx + eps {
                let (l, h) = (y.min(yy), y.max(yy));
                if (l + dy).abs() <= eps && h <= dy + eps && h > l + eps {
                    across.push((x, h, r.id))
                }
            }
        }
        if along.len() > 64 || across.len() > 64 || extensions.len() > 64 {
            return None;
        }
        let mut pairs: Vec<(f64, f64)> = vec![];
        let mut proof = vec![];
        for (x, y, id) in along {
            if ((x + dx) / (2. * dx) - (y + dy) / (2. * dy)).abs() > 0.02
                || pairs
                    .iter()
                    .any(|(xx, yy)| (x - xx).abs() <= eps || (y - yy).abs() <= eps)
            {
                continue;
            }
            let Some(&(_, _, other)) = across
                .iter()
                .find(|&&(xx, yy, _)| (x - xx).abs() <= eps && (y - yy).abs() <= eps)
            else {
                continue;
            };
            if extra > eps {
                let Some(&(_, join)) = extensions.iter().find(|&&(yy, _)| (y - yy).abs() <= eps)
                else {
                    continue;
                };
                proof.push(join.to_string());
            }
            pairs.push((x, y));
            proof.extend([id.to_string(), other.to_string()]);
        }
        // Require both sides of the core. Repeated overdraw of the same
        // rail cannot count as a second section.
        if pairs.len() < 3
            || !pairs.iter().any(|&(x, y)| x < -dx * 0.25 && y < -dy * 0.25)
            || !pairs.iter().any(|&(x, y)| x > dx * 0.7 && y > dy * 0.7)
        {
            return None;
        }
        // Rotated image bounding boxes can overlap a turn even where
        // no paint touched it. Require intact ink on every claimed leg.
        if masked
            && proof
                .iter()
                .any(|id| self.pens.is_none_or(|p| !p.contains_key(id)))
        {
            return None;
        }
        Some((c, ids(proof)))
    }
}

pub(crate) fn corner_host(
    page: &PageScan,
    tip: Point,
    outward: Point,
    depth: f64,
) -> Option<String> {
    if !applicable(page) || !tip.finite() || !depth.is_finite() || depth <= 0. {
        return None;
    }
    let side = End {
        p: tip,
        out: outward,
        width: depth,
    };
    let mut hit = None;
    let mut ink = None;
    let mut work = MAX_WORK;
    for (w, d) in page.walls.iter().zip(page.placement_decisions.as_ref()?) {
        if d.status != WallStatus::Ready {
            continue;
        }
        for end in ends(w) {
            if end.p.distance(tip) > depth || end.out.dot(outward).abs() > 1e-5 {
                continue;
            }
            if ink
                .get_or_insert_with(|| Ink::new(page))
                .turn(side, end, true, &mut work)
                .is_some()
            {
                if hit.is_some() {
                    return None;
                }
                hit = Some(w.id.clone());
            }
        }
    }
    if work == 0 { None } else { hit }
}

struct Path {
    points: Vec<Point>,
    sources: Vec<String>,
}
fn seat(ink: &Ink, w: &Wall, p: Point, u: Point, t: f64, work: &mut usize) -> Option<Path> {
    for end in ends(w) {
        if p.distance(end.p) <= t * 0.0001 && end.out.dot(u) < -0.99999 {
            return Some(Path {
                points: vec![end.p],
                sources: vec![],
            });
        }
        if let Some((turn, sources)) = ink.turn(
            End {
                p,
                out: u,
                width: t,
            },
            end,
            true,
            work,
        ) {
            return Some(Path {
                points: vec![p, turn, end.p],
                sources,
            });
        }
    }
    None
}

fn turn_links(links: &mut Vec<Link>, path: &Path, walls: Vec<String>) -> Result<(), String> {
    for ends in path.points.windows(2) {
        push_link(
            links,
            Link {
                a: ends[0],
                b: ends[1],
                kind: ConnectionKind::LayerTurn,
                wall_ids: walls.clone(),
                opening_ids: vec![],
                source_ids: path.sources.clone(),
                evidence: TURN,
                anchors: [None, None],
            },
        )?;
    }
    Ok(())
}

pub(crate) fn build(page: &PageScan) -> Result<ConnectionPass, String> {
    build_layers(page, false)
}

pub(crate) fn build_v80(page: &PageScan) -> Result<ConnectionPass, String> {
    build_layers(page, true)
}

fn build_layers(page: &PageScan, flush_steps: bool) -> Result<ConnectionPass, String> {
    if !applicable(page) {
        return Err("layer connection inventory is inconsistent".into());
    }
    match measured(page, flush_steps) {
        Err(e) if e.contains("budget exceeded") => {
            let mut fallback = super::build_scan_v61(page)?;
            fallback.diagnostics.push("Layered turn review exceeded its work budget. Only independent contacts are retained.".into());
            Ok(fallback)
        }
        result => result,
    }
}

// A thinner return inserted into a layered corner can share the outside
// face while its axis is offset. Continue that axis up to the cross wall
// axis, then traverse the offset. Both legs stay inside the proven cell.
// An inward step would retrace the existing corner arm and is ineligible.
fn flush_bend(cap: End, hub: Point, stem: End, cross: End) -> Option<Point> {
    let tol = cap.width.min(cross.width) * 1.25e-5;
    let depth = (cap.p - hub).dot(stem.out);
    let shift = (cap.p - hub).dot(cross.out);
    if cap.out.cross(stem.out).abs() > 1e-6
        || cap.out.dot(stem.out) >= 0.
        || cap.out.dot(cross.out).abs() > 1e-6
        || depth <= tol
        || depth >= cross.width * 0.5 - tol
        || shift <= tol
        || (shift + (cap.width - stem.width) * 0.5).abs() > tol
    {
        return None;
    }
    Some(cap.p + cap.out * (hub - cap.p).dot(cap.out))
}

// Axis lines are a logical route, not permission to cross another body
// or split an unrelated graph edge. A single contact at cap/hub is legal.
fn clear_step(
    path: [Point; 3],
    solids: &[Solid],
    links: &[Link],
    apertures: &[Aperture],
    eps: f64,
    work: &mut usize,
) -> Result<bool, String> {
    let [cap, bend, hub] = path;
    for (a, b) in [(cap, bend), (hub, bend)] {
        charge(work, solids.len() + links.len())?;
        if crosses_aperture(a, b, apertures, None, eps, work)? {
            return Ok(false);
        }
        // Orient each leg towards the bend; only its start may touch.
        let occupied = |r: Rect| {
            r.clip(a, b, eps)
                .is_some_and(|(_, end)| end * a.distance(b) > eps)
        };
        if solids.iter().any(|s| occupied(s.rect()))
            || links.iter().any(|l| {
                occupied(Rect {
                    a: l.a,
                    b: l.b,
                    half: 0.,
                })
            })
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn measured(page: &PageScan, flush_steps: bool) -> Result<ConnectionPass, String> {
    let mut pass = ConnectionPass {
        revision: 2,
        page_number: page.page_number,
        nodes: vec![],
        edges: vec![],
        components: vec![],
        boundary_candidates: vec![],
        uncertain_gaps: vec![],
        omitted_walls: vec![],
        diagnostics: vec![],
        requires_review: true,
    };
    let mut work = MAX_WORK;
    let eps = epsilon(page);
    let ink = Ink::new(page);
    let mut solids = vec![];
    let mut lookup = HashMap::new();
    for (i, (w, d)) in page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .enumerate()
    {
        if d.status != WallStatus::Ready {
            pass.omitted_walls.push(OmittedWall {
                wall_id: w.id.clone(),
                reason: "wall_not_placement_ready".into(),
            });
            continue;
        }
        lookup.insert(w.id.as_str(), w);
        solids.push(Solid {
            a: w.start,
            b: w.end,
            axis_offset: Point::default(),
            half: w.thickness * 0.5,
            wall: i,
            cuts: vec![0., 1.],
        });
    }
    let mut links = vec![];
    let mut apertures = vec![];
    let mut seats = vec![];
    for o in &page.openings {
        let framed = (|| {
            let [a, b] = o.host_wall_ids.as_slice() else {
                return None;
            };
            let (wa, wb) = (*lookup.get(a.as_str())?, *lookup.get(b.as_str())?);
            let u = (o.end - o.start).unit();
            let x = seat(&ink, wa, o.start, u * -1., wb.thickness, &mut work)?;
            let y = seat(&ink, wb, o.end, u, wa.thickness, &mut work)?;
            Some((x, y, wa.thickness.max(wb.thickness) * 0.5))
        })();
        let rect = if let Some((x, y, half)) = framed {
            let r = Rect {
                a: x.points[0],
                b: y.points[0],
                half,
            };
            seats.push((o, r, x, y));
            r
        } else {
            pass.diagnostics.push(format!(
                "Opening {} has no verified pair of wall supports.",
                o.id
            ));
            Rect {
                a: o.start,
                b: o.end,
                half: 0.,
            }
        };
        apertures.push(Aperture {
            opening: o,
            rect,
            framed_door: None,
        });
    }
    'frame: for (o, r, x, y) in seats {
        for path in [&x, &y] {
            for leg in path.points.windows(2) {
                if crosses_aperture(leg[0], leg[1], &apertures, Some(&o.id), eps, &mut work)? {
                    continue 'frame;
                }
            }
        }
        if crosses_aperture(r.a, r.b, &apertures, Some(&o.id), eps, &mut work)? {
            continue;
        }
        turn_links(&mut links, &x, vec![o.host_wall_ids[0].clone()])?;
        turn_links(&mut links, &y, vec![o.host_wall_ids[1].clone()])?;
        push_link(
            &mut links,
            Link {
                a: r.a,
                b: r.b,
                kind: if o.kind == OpeningKind::Window {
                    ConnectionKind::WindowThreshold
                } else {
                    ConnectionKind::DoorThreshold
                },
                wall_ids: o.host_wall_ids.clone(),
                opening_ids: vec![o.id.clone()],
                source_ids: o.source_ids.clone(),
                evidence: THRESHOLD,
                anchors: [None, None],
            },
        )?;
    }
    let mut cells = vec![];
    for i in 0..solids.len() {
        for k in i + 1..solids.len() {
            charge(&mut work, 1)?;
            let a = &page.walls[solids[i].wall];
            let b = &page.walls[solids[k].wall];
            if solids[i].axis().dot(solids[k].axis()).abs() > 1e-5 {
                continue;
            }
            let ids = vec![a.id.clone(), b.id.clone()];
            // PDF path origins can round independently to float32. Permit
            // only the corresponding uncertainty at a finite physical tee.
            let ulp = (2. * f64::from(f32::EPSILON) * a.start.norm().max(b.start.norm()))
                .min(1.25e-5 * a.thickness.min(b.thickness));
            let exact = contact(&solids[i], &solids[k], eps);
            let mut seam = vec![];
            let tee = || {
                for (first, last, flip) in [
                    (&solids[i], &solids[k], false),
                    (&solids[k], &solids[i], true),
                ] {
                    for tip in [first.a, first.b] {
                        let hub = last.project(tip).0;
                        if (tip.distance(hub) - last.half).abs() <= ulp
                            && hub.distance(last.a).min(hub.distance(last.b)) >= first.half
                            && (tip - hub).dot(last.axis()).abs() <= ulp
                        {
                            return Some(if flip { (hub, tip) } else { (tip, hub) });
                        }
                        let cap = ends(&page.walls[first.wall])
                            .into_iter()
                            .find(|e| e.p == tip)?;
                        if hub.distance(last.a).min(hub.distance(last.b)) >= first.half
                            && (tip - hub).dot(last.axis()).abs() <= ulp
                            && let Some(src) = ink.seam(
                                cap,
                                &page.walls[last.wall].source_ids,
                                (hub - tip).dot(cap.out) - last.half,
                                0.,
                                &mut work,
                            )
                        {
                            seam = src;
                            return Some(if flip { (hub, tip) } else { (tip, hub) });
                        }
                    }
                }
                None
            };
            if let Some((p, q)) = exact.or_else(tee) {
                if !crosses_aperture(p, q, &apertures, None, eps, &mut work)? {
                    let x = solids[i].cut(p);
                    let y = solids[k].cut(q);
                    push_link(
                        &mut links,
                        Link {
                            a: solids[i].at(x),
                            b: solids[k].at(y),
                            kind: if exact.is_some() {
                                ConnectionKind::MaterialContact
                            } else {
                                ConnectionKind::LayerTurn
                            },
                            wall_ids: ids,
                            opening_ids: vec![],
                            source_ids: super::ids(
                                a.source_ids
                                    .iter()
                                    .chain(&b.source_ids)
                                    .chain(&seam)
                                    .cloned(),
                            ),
                            evidence: if exact.is_some() {
                                BODY_CONTACT
                            } else if !seam.is_empty() {
                                "visible_end_cap_and_face_ink_contact"
                            } else {
                                "paired_section_tee_at_pdf_precision"
                            },
                            anchors: [None, None],
                        },
                    )?;
                }
                continue;
            }
            for x in ends(a) {
                for y in ends(b) {
                    let Some((c, sources)) = ink.turn(x, y, false, &mut work) else {
                        continue;
                    };
                    if !crosses_aperture(x.p, c, &apertures, None, eps, &mut work)?
                        && !crosses_aperture(y.p, c, &apertures, None, eps, &mut work)?
                    {
                        cells.push((c, x, y, sources.clone(), ids.clone()));
                        turn_links(
                            &mut links,
                            &Path {
                                points: vec![x.p, c, y.p],
                                sources,
                            },
                            ids.clone(),
                        )?;
                    }
                }
            }
        }
    }
    // A partition can end on the unused face of an independently proved
    // turn. A full end plane must fit across that cell. The logical edge
    // joins the existing hub without extending either physical wall.
    for s in &solids {
        let w = &page.walls[s.wall];
        for cap in ends(w) {
            let mut found = None;
            charge(&mut work, cells.len() + links.len())?;
            if links.iter().any(|l| l.a == cap.p || l.b == cap.p) {
                continue;
            }
            'cells: for (c, x, y, proof, wall_ids) in &cells {
                if wall_ids.contains(&w.id) {
                    continue;
                }
                for (a, b) in [(x, y), (y, x)] {
                    if cap.out.dot(a.out) > -0.999999 {
                        continue;
                    }
                    let d = cap.p - *c;
                    let tol = cap.width * 1.25e-5;
                    let depth = d.dot(a.out);
                    let spill = d.dot(b.out).abs() + cap.width * 0.5 - a.width * 0.5;
                    if depth <= tol || depth > b.width * 0.5 + tol || spill > 0.015 * cap.width {
                        continue;
                    }
                    let mut evidence = proof.clone();
                    if spill > tol {
                        if depth < b.width * 0.5 - tol {
                            continue;
                        }
                        let Some(src) = ink.seam(cap, proof, 0., spill, &mut work) else {
                            continue;
                        };
                        evidence.extend(src);
                    }
                    let mut step = None;
                    if depth < b.width * 0.5 - tol {
                        // Partial insertion requires a drawn end cap and
                        // continuation of at least two facing source rails.
                        charge(&mut work, ink.rails.len())?;
                        let mut closed = None;
                        let mut through = vec![];
                        for line in &ink.rails {
                            let m = line.a - cap.p;
                            let n = line.b - cap.p;
                            let u = m.dot(a.out);
                            let v = n.dot(a.out);
                            let t = m.dot(b.out);
                            let r = n.dot(b.out);
                            if u.abs() <= tol
                                && v.abs() <= tol
                                && (t.abs() - s.half).abs() <= tol
                                && (r.abs() - s.half).abs() <= tol
                                && t * r < 0.
                            {
                                closed = Some(line.id);
                            }
                            if (t - r).abs() <= tol
                                && t.abs() <= s.half + tol
                                && u.min(v) < -tol
                                && u.max(v) > tol
                            {
                                through.push((t, line.id))
                            }
                        }
                        through.sort_by(|a, b| a.0.total_cmp(&b.0));
                        through.dedup_by(|a, b| (a.0 - b.0).abs() < tol);
                        let Some(end_rail) = closed else {
                            continue;
                        };
                        if through.len() < 2 {
                            continue;
                        }
                        if flush_steps && let Some(bend) = flush_bend(cap, *c, *a, *b) {
                            // Lost stroke evidence is a break in this seat.
                            // Never fall back to a diagonal across the erasure.
                            let Some(pens) = ink.pens else { continue };
                            if !pens.contains_key(end_rail)
                                || !proof.iter().all(|id| pens.contains_key(id))
                                || through
                                    .iter()
                                    .filter(|(_, id)| proof.iter().any(|s| s.as_str() == *id))
                                    .count()
                                    < 2
                            {
                                continue;
                            }
                            step = Some((bend, end_rail));
                        }
                    }
                    if found.is_some() {
                        found = None;
                        break 'cells;
                    }
                    found = Some((*c, evidence, wall_ids, step));
                }
            }
            if let Some((hub, proof, wall_ids, step)) = found
                && !crosses_aperture(cap.p, hub, &apertures, None, eps, &mut work)?
            {
                let link = Link {
                    a: cap.p,
                    b: hub,
                    kind: ConnectionKind::LayerTurn,
                    wall_ids: ids(wall_ids.iter().cloned().chain([w.id.clone()])),
                    source_ids: ids(proof.iter().chain(&w.source_ids).cloned()),
                    opening_ids: vec![],
                    evidence: "source_layered_tee_into_measured_corner",
                    anchors: [None, None],
                };
                if let Some((bend, end_rail)) = step {
                    if clear_step(
                        [cap.p, bend, hub],
                        &solids,
                        &links,
                        &apertures,
                        eps,
                        &mut work,
                    )? {
                        let mut leg = link;
                        leg.evidence = FLUSH_STEP;
                        leg.source_ids =
                            ids(leg.source_ids.into_iter().chain([end_rail.to_owned()]));
                        push_link(
                            &mut links,
                            Link {
                                b: bend,
                                ..leg.clone()
                            },
                        )?;
                        push_link(&mut links, Link { a: bend, ..leg })?;
                    }
                } else {
                    push_link(&mut links, link)?;
                }
            }
        }
    }
    let mut g = Builder::new(page.page_number);
    for s in &mut solids {
        s.cuts.sort_by(f64::total_cmp);
        let w = &page.walls[s.wall];
        for range in s.cuts.windows(2) {
            let (a, b) = (s.at(range[0]), s.at(range[1]));
            if a.distance(b) <= eps {
                continue;
            }
            g.edge(Link {
                a,
                b,
                kind: ConnectionKind::Wall,
                wall_ids: vec![w.id.clone()],
                opening_ids: vec![],
                source_ids: w.source_ids.clone(),
                evidence: "placement_ready_layer_axis",
                anchors: [None, None],
            })?;
        }
    }
    for link in links {
        g.edge(link)?
    }
    pass.nodes = g.nodes;
    pass.edges = g.edges;
    finish(
        page,
        &mut pass,
        eps,
        &mut work,
        &HashSet::new(),
        ExteriorLinks::None,
    )?;
    Ok(pass)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserted_parallel_return_keeps_its_own_axis_to_the_cross_wall() {
        for angle in [0_f64, 0.31, -1.27, 2.16] {
            let u = Point::new(angle.cos(), angle.sin());
            let v = Point::new(-u.y, u.x);
            let hub = Point::new(100., 70.);
            let stem = End {
                p: hub - u * 5.,
                out: u,
                width: 10.,
            };
            let cross = End {
                p: hub - v * 5.,
                out: v,
                width: 10.,
            };
            let cap = End {
                p: hub + u * 3. + v * 2.,
                out: u * -1.,
                width: 6.,
            };
            let bend = flush_bend(cap, hub, stem, cross).unwrap();
            assert!(bend.distance(hub + v * 2.) < 1e-10);
            // An inward offset doubles back over the existing cross arm.
            // A wider gap or an inconsistent outer face supplies no step.
            for (run, offset) in [(3., -2.), (3., 1.95), (5., 2.), (6., 2.)] {
                let other = End {
                    p: hub + u * run + v * offset,
                    ..cap
                };
                assert!(flush_bend(other, hub, stem, cross).is_none());
            }
        }
    }

    #[test]
    fn step_rejects_crossing_stock_and_graph_legs() {
        let path = [Point::new(2., 3.), Point::new(2., 0.), Point::default()];
        let wall = Solid {
            a: Point::new(2., 6.),
            b: path[0],
            axis_offset: Point::default(),
            half: 0.3,
            wall: 1,
            cuts: vec![],
        };
        let link = Link {
            a: Point::new(-2., 0.),
            b: path[2],
            kind: ConnectionKind::LayerTurn,
            wall_ids: vec![],
            opening_ids: vec![],
            source_ids: vec![],
            evidence: TURN,
            anchors: [None, None],
        };
        let free = |s: Solid, l: Link| clear_step(path, &[s], &[l], &[], 1e-9, &mut 1000).unwrap();
        assert!(free(wall.clone(), link.clone()));
        assert!(!free(
            Solid {
                b: Point::new(2., 2.99),
                ..wall.clone()
            },
            link.clone()
        ));
        assert!(!free(
            wall,
            Link {
                a: Point::new(1., -1.),
                b: Point::new(1., 1.),
                ..link
            }
        ));
    }

    fn first() -> End {
        End {
            p: Point::new(-5., 0.),
            out: Point::new(1., 0.),
            width: 10.,
        }
    }
    fn second() -> End {
        End {
            p: Point::new(0., -5.),
            out: Point::new(0., 1.),
            width: 10.,
        }
    }
    fn elbow(steps: &[f64], extension: f64) -> Ink<'static> {
        let mut rails = Vec::new();
        for &x in steps {
            let mid = Point::new(x, x);
            rails.push(Rail {
                a: Point::new(-5., x),
                b: mid,
                id: "first",
            });
            rails.push(Rail {
                a: mid,
                b: Point::new(x, -5.),
                id: "second",
            });
            if extension > 0. {
                rails.push(Rail {
                    a: Point::new(-5. - extension, x),
                    b: Point::new(-5., x),
                    id: "extension",
                });
            }
        }
        Ink {
            pens: None,
            rails,
            masks: vec![],
        }
    }
    #[test]
    fn finite_ink_contact_requires_a_true_cap_and_full_visible_face() {
        let pens = std::collections::BTreeMap::from([("cap".into(), 0.3), ("host".into(), 0.2)]);
        let mut ink = Ink {
            pens: Some(&pens),
            rails: vec![
                Rail {
                    a: Point::new(-5., -5.),
                    b: Point::new(-5., 5.),
                    id: "cap",
                },
                Rail {
                    a: Point::new(-4.91, -9.),
                    b: Point::new(-4.91, 9.),
                    id: "host",
                },
            ],
            masks: vec![],
        };
        let host = vec!["host".into()];
        let mut work = 100;
        assert!(ink.seam(first(), &host, 0.09, 0., &mut work).is_some());
        assert!(ink.seam(first(), &[], 0.09, 0., &mut work).is_none());
        ink.rails[0].b.y = 4.9;
        assert!(ink.seam(first(), &host, 0.09, 0., &mut work).is_none());
        ink.rails[0].b.y = 5.;
        ink.rails[1].a.x = -4.89;
        ink.rails[1].b.x = -4.89;
        assert!(ink.seam(first(), &host, 0.11, 0., &mut work).is_none());
    }
    #[test]
    fn layered_turn_requires_independent_elbows_and_rejects_masks() {
        let mut work = 1000;
        let mut good = elbow(&[-4., 1., 5.], 0.);
        assert_eq!(
            good.turn(second(), first(), false, &mut work).unwrap().0,
            Point::default()
        );
        let duplicate = elbow(&[-4., -4., 5., 5.], 0.);
        assert!(
            duplicate
                .turn(first(), second(), false, &mut work)
                .is_none()
        );
        good.masks.push((Point::new(-1., -1.), Point::new(1., 1.)));
        assert!(good.turn(first(), second(), false, &mut work).is_none());
    }
    #[test]
    fn short_window_offset_requires_an_independent_continuation_per_layer() {
        let mut work = 1000;
        let mut a = first();
        a.p.x -= 0.06;
        let bare = elbow(&[-4., 1., 5.], 0.);
        assert!(bare.turn(a, second(), true, &mut work).is_none());
        let mut full = elbow(&[-4., 1., 5.], 0.06);
        assert!(full.turn(a, second(), false, &mut work).is_none());
        assert!(full.turn(a, second(), true, &mut work).is_some());
        full.rails.pop();
        assert!(full.turn(a, second(), true, &mut work).is_none());
    }
}
