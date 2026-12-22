//! Clip in local coordinates for every wall orientation. Never grow stock
//! through a pre-existing cut just because a label was removed.
use super::*;

const EPS: f64 = 1e-7;
fn interval(a: Point, b: Point, x: Point, y: Point, half: f64) -> Result<Option<(f64, f64)>> {
    let u = (b - a).unit();
    let (p, q) = ((x - a).dot(u), (y - a).dot(u));
    let (r, s) = (u.cross(x - a), u.cross(y - a));
    let len = a.distance(b);
    if p.max(q) < EPS || p.min(q) > len - EPS || r.min(s) > half + EPS || r.max(s) < -half - EPS {
        return Ok(None);
    }
    if (r - s).abs() <= EPS.max(x.distance(y) * 1e-7) {
        let (lo, hi) = (p.min(q).max(0.), p.max(q).min(len));
        return Ok((hi - lo > EPS).then_some((lo, hi)));
    }
    // Clip the actual threshold to the interior of the finite wall strip.
    // A contact at the end face is allowed, a transverse cut is ambiguous.
    let mut lo: f64 = 0.;
    let mut hi: f64 = 1.;
    for (v, d, min, max) in [
        (p, q - p, EPS, len - EPS),
        (r, s - r, -half + EPS, half - EPS),
    ] {
        if d.abs() < EPS {
            if v < min || v > max {
                return Ok(None);
            }
        } else {
            let (t, w) = ((min - v) / d, (max - v) / d);
            lo = lo.max(t.min(w));
            hi = hi.min(t.max(w));
        }
    }
    if hi > lo + 1e-9 {
        return Err("Opening crosses wall material at an angle. Align its endpoints to the wall or split the wall first.".into());
    }
    Ok(None)
}
fn duplicate(a: Point, b: Point, x: Point, y: Point, offset: f64) -> bool {
    let u = (b - a).unit();
    if u.cross((y - x).unit()).abs() > 1e-6 {
        return false;
    }
    let (r, s) = ((x - a).dot(u), (y - a).dot(u));
    u.cross(x - a).abs() <= offset && r.max(s).min(a.distance(b)) - r.min(s).max(0.) > EPS
}

// An opening can split a straight wall without disturbing the face which
// supports its corner. Keep the two original endpoints independent.
#[derive(Default)]
pub(super) struct Supports {
    pub intact: HashSet<String>,
    ends: BTreeMap<String, Vec<Seat>>,
}

struct Seat {
    tip: Point,
    inward: Point,
    width: f64,
}

impl Supports {
    pub fn seated(&self, owner: &str, corner: &Value) -> bool {
        let Some(ends) = self.ends.get(owner) else {
            return false;
        };
        if corner["requiresReview"] != false || items(&corner["wallIds"]).len() != 2 {
            return false;
        }
        let [a, b, c, d] = items(&corner["polygon"]) else {
            return false;
        };
        let [Ok(a), Ok(b), Ok(c), Ok(d)] = [a, b, c, d].map(point) else {
            return false;
        };
        let vertices = [a, b, c, d];
        // Require a full-width edge against the original end face and all
        // other vertices strictly outside the wall. Never infer a new patch.
        ends.iter().any(|s| {
            let side = Point::new(-s.inward.y, s.inward.x) * (s.width * 0.5);
            (0..4).any(|i| {
                let p = vertices[i];
                let q = vertices[(i + 1) % 4];
                let matches = |x: Point, y: Point| {
                    x.distance(s.tip + side) <= EPS && y.distance(s.tip - side) <= EPS
                };
                (matches(p, q) || matches(q, p))
                    && [2, 3]
                        .into_iter()
                        .all(|k| (vertices[(i + k) % 4] - s.tip).dot(s.inward) < -EPS)
            })
        })
    }

    pub fn has_tip(&self, owner: &str, a: Point, b: Point) -> bool {
        self.ends
            .get(owner)
            .is_some_and(|ends| ends.iter().any(|s| s.tip == a || s.tip == b))
    }
}

impl Sheet {
    // Only cuts entirely inside a straight span, leaving at least one
    // thickness of untouched stock at each end, preserve terminal supports.
    pub(super) fn clip(&mut self, check_seats: bool) -> Result<Supports> {
        let mut supports = Supports::default();
        let openings: Vec<_> = self.openings.iter().map(threshold).collect::<Result<_>>()?;
        let mut budget = 8_000_000usize;
        let mut spend = |n| {
            budget = budget
                .checked_sub(n)
                .ok_or("Too much geometry for one correction")?;
            Ok::<_, String>(())
        };
        for o in openings.iter().filter(|o| self.portals.contains(&o.id)) {
            spend(openings.len())?;
            if openings
                .iter()
                .any(|q| q.id != o.id && duplicate(o.start, o.end, q.start, q.end, EPS))
            {
                return Err("Overlap with an existing opening".into());
            }
        }
        let mut stock = vec![];
        for w in &mut self.walls {
            let id = identify(w, "wallId")?.to_string();
            let moved = self.changed.contains(&id);
            let t = w["thickness"].as_f64().unwrap_or_default();
            let mut spans = vec![];
            let mut split = false;
            let mut interior = !moved && t > 0. && straight(w).is_ok();
            for s in items(&w["spans"]) {
                let a = point(&s["start"])?;
                let b = point(&s["end"])?;
                let u = (b - a).unit();
                let len = a.distance(b);
                let mut cuts = vec![];
                spend(openings.len())?;
                for o in &openings {
                    if !moved && !self.portals.contains(&o.id) {
                        continue;
                    }
                    if !s["curve"].is_null() {
                        let c = point(&s["curve"]["center"])?;
                        let r = s["curve"]["radius"].as_f64().ok_or("Invalid arc")?;
                        let d = (o.end - o.start).unit();
                        let p =
                            o.start + d * ((c - o.start).dot(d).clamp(0., o.start.distance(o.end)));
                        if p.distance(c) <= r + t * 0.5
                            && c.distance(o.start).max(c.distance(o.end)) >= r - t * 0.5
                        {
                            return Err(
                                "Check the curved wall before placing an opening here".into()
                            );
                        }
                        continue;
                    }
                    if let Some(cut) = interval(a, b, o.start, o.end, t * 0.5)? {
                        if self.portals.contains(&o.id) {
                            let tol = 32. * f64::EPSILON * a.norm().max(b.norm()).max(1.);
                            if u.cross(o.start - a).abs() > tol || u.cross(o.end - a).abs() > tol {
                                return Err("Opening is offset from the wall axis. Snap both endpoints onto the same wall.".into());
                            }
                        }
                        cuts.push(cut);
                    }
                }
                if cuts.is_empty() {
                    spans.push(s.clone());
                    continue;
                }
                split = true;
                interior &= cuts.iter().all(|&(lo, hi)| lo >= t && len - hi >= t);
                cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut pos: f64 = 0.;
                for (lo, hi) in cuts.into_iter().chain([(len, len)]) {
                    if lo - pos > EPS {
                        let start = if pos == 0. { a } else { a + u * pos };
                        let end = if lo == len { b } else { a + u * lo };
                        spans.push(json!({"start":start,"end":end,"curve":null}));
                    }
                    pos = pos.max(hi);
                }
            }
            if split {
                if spans.is_empty() {
                    return Err(
                        "Opening would erase a whole wall. Remove the wall explicitly first."
                            .into(),
                    );
                }
                self.changed.insert(id.clone());
                if interior {
                    supports.intact.insert(id.clone());
                } else if check_seats
                    && !moved
                    && t > EPS
                    && w["requiresReview"] == false
                    && let [original] = items(&w["spans"])
                    && original["curve"].is_null()
                {
                    let a = point(&original["start"])?;
                    let b = point(&original["end"])?;
                    let axis = (b - a).unit();
                    for (tip, inward, span, k) in [
                        (a, axis, &spans[0], "start"),
                        (b, axis * -1., spans.last().unwrap(), "end"),
                    ] {
                        if point(&span[k])? == tip {
                            supports.ends.entry(id.clone()).or_default().push(Seat {
                                tip,
                                inward,
                                width: t,
                            });
                        }
                    }
                }
                w["spans"] = Value::Array(spans);
            }
            for s in items(&w["spans"]) {
                if s["curve"].is_null() {
                    stock.push((point(&s["start"])?, point(&s["end"])?, t, moved));
                }
            }
        }
        for (i, &(a, b, t, moved)) in stock.iter().enumerate() {
            if !moved {
                continue;
            }
            spend(stock.len())?;
            if stock.iter().enumerate().any(|(j, &(x, y, v, _))| {
                i != j && duplicate(a, b, x, y, EPS.max((t + v) * 0.5 - EPS))
            }) {
                return Err("Overlapping parallel wall. Edit the existing wall instead.".into());
            }
        }
        Ok(supports)
    }

    // Barrier clipping does not cut separate physical layers or corner
    // polygons. Never report a manual threshold through surviving stock.
    pub(super) fn check_solids(&self, corners: &[Value]) -> Result<()> {
        let edited = self
            .openings
            .iter()
            .filter(|o| o["id"].as_str().is_some_and(|id| self.portals.contains(id)))
            .map(threshold)
            .collect::<Result<Vec<_>>>()?;
        if edited.is_empty() {
            return Ok(());
        }
        let mut work = 8_000_000usize;
        let parts = self
            .walls
            .iter()
            .filter(|w| w["requiresReview"] != true)
            .flat_map(|w| {
                items(&w["materialLayers"])
                    .iter()
                    .chain(items(&w["junctionMaterial"]))
            })
            .map(|part| &part["outline"]);
        let turns = corners
            .iter()
            .filter(|c| c["materialAdded"] != false && c["requiresReview"] != true)
            .map(|c| &c["polygon"]);
        for outline in parts.chain(turns) {
            let n = items(outline).len();
            work = work
                .checked_sub(n.saturating_mul(edited.len()))
                .ok_or("Too many auxiliary solids to check")?;
            if n < 3 {
                return Err("Invalid auxiliary solid".into());
            }
            let polygon = items(outline)
                .iter()
                .map(point)
                .collect::<Result<Vec<_>>>()?;
            for o in &edited {
                if crosses_solid(o, &polygon, &mut work)? {
                    return Err("Opening crosses retained corner or wall material. Adjust the adjoining wall first.".into());
                }
            }
        }
        Ok(())
    }
}

// Split at all boundary intersections, then test open intervals. A single
// midpoint would miss an off-centre notch. Touching a face is legal.
fn crosses_solid(o: &Line, poly: &[Point], work: &mut usize) -> Result<bool> {
    let u = (o.end - o.start).unit();
    let len = o.start.distance(o.end);
    let edges = || {
        poly.iter()
            .copied()
            .zip(poly.iter().copied().cycle().skip(1))
    };
    let mut cuts = vec![0., len];
    for (a, b) in edges() {
        let (r, s) = (u.cross(a - o.start), u.cross(b - o.start));
        if r.abs() <= EPS {
            cuts.push(u.dot(a - o.start).clamp(0., len));
        }
        if (r < 0.) != (s < 0.) {
            cuts.push(u.dot(a + (b - a) * (r / (r - s)) - o.start).clamp(0., len));
        }
    }
    cuts.sort_by(f64::total_cmp);
    for ab in cuts.windows(2) {
        if ab[1] - ab[0] <= EPS {
            continue;
        }
        *work = work
            .checked_sub(2 * poly.len())
            .ok_or("Too many polygon contacts to check")?;
        let p = o.start + u * ((ab[0] + ab[1]) * 0.5);
        if crate::model::inside(p, poly)
            && !edges().any(|(a, b)| crate::model::on_segment(p, a, b).0.distance(p) <= EPS)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
