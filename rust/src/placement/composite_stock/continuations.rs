//! Recover a repeated partition detail when a face pen is unavailable or a
//! transverse wall interrupts one face. An interruption in the *paint* is
//! never inferred away. All three plies have to tile the whole rectangle.
use super::*;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
struct Profile<'a> {
    face: Rail<'a>,
    thickness: f64,
    skin: f64,
    witness: [&'a str; 2],
}

impl<'a> Profile<'a> {
    fn from_wall(
        w: &Wall,
        rails: &[Rail<'a>],
        fills: &[&'a Primitive],
        cores: &HashSet<&str>,
    ) -> Option<Self> {
        // Only the earlier, conflict-free three-ply pass can supply a template.
        if w.source_ids.len() != 5 {
            return None;
        }
        let has = |id: &str| w.source_ids.iter().any(|s| s == id);
        let mut faces = rails.iter().copied().filter(|r| has(r.id));
        let (face, other) = (faces.next()?, faces.next()?);
        if !face.same_pen(other) || !(3.0..=5.0).contains(&(w.thickness / face.pen)) {
            return None;
        }
        let core = fills
            .iter()
            .find(|p| has(&p.id) && cores.contains(p.id.as_str()))?;
        let b = band(core, face, 0.002 * w.thickness)?;
        let skin = (w.thickness - (b.hi - b.lo)) * 0.5;
        (skin > 0. && skin < 0.18 * w.thickness).then_some(Self {
            face,
            thickness: w.thickness,
            skin,
            witness: [face.id, other.id],
        })
    }

    fn fits(self, r: Rail<'_>) -> bool {
        self.face.layer == r.layer && (r.pen == 0. || self.face.same_pen(r))
    }

    fn tiles(
        self,
        run: &Run<'a>,
        fills: &[&'a Primitive],
        cores: &HashSet<&str>,
        short_pier: bool,
        eps: f64,
    ) -> Option<Vec<&'a str>> {
        let boundaries = [run.lo, run.lo + self.skin, run.hi - self.skin, run.hi];
        let mut courses = [vec![], vec![], vec![]];
        for p in fills {
            let Some(b) = band(p, run.face, eps) else {
                continue;
            };
            if b.lo < run.lo - eps
                || b.hi > run.hi + eps
                || b.end <= run.start + eps
                || b.start >= run.end - eps
            {
                continue;
            }
            let index = boundaries
                .windows(2)
                .position(|pair| (b.lo - pair[0]).abs() <= eps && (b.hi - pair[1]).abs() <= eps)?;
            if courses[index].len() == 12 {
                return None;
            }
            courses[index].push(b);
        }
        if !short_pier && !courses[1].iter().any(|p| cores.contains(p.id)) {
            return None;
        }
        let mut ids = vec![];
        for mut row in courses {
            row.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
            let mut x = run.start;
            for b in row {
                if (b.start.max(run.start) - x).abs() > eps {
                    return None;
                }
                x = b.end;
                ids.push(b.id);
            }
            if x < run.end - eps {
                return None;
            }
        }
        Some(ids)
    }
}

// At a mitre, both faces must turn the same way at their corresponding
// stations. The two triangles outside the common rectangle remain unplaced.
fn turn<'a>(
    a: Rail<'a>,
    b: Rail<'a>,
    left: bool,
    family: &[Rail<'a>],
    eps: f64,
) -> Option<[&'a str; 2]> {
    let station = |r: Rail<'_>| if left { r.start } else { r.end };
    let extends = (station(a) < station(b)) == left;
    let positive = (a.at < b.at) == extends;
    let arm = |r: Rail<'a>| {
        family.iter().find(|f| {
            f.vertical != a.vertical
                && (f.at - station(r)).abs() <= eps
                && ((if positive { f.start } else { f.end }) - r.at).abs() <= eps
                && f.end - f.start >= (a.at - b.at).abs()
        })
    };
    Some([arm(a)?.id, arm(b)?.id])
}

fn branch<'a>(
    a: Rail<'a>,
    b: Rail<'a>,
    c: Rail<'a>,
    family: &[Rail<'a>],
    eps: f64,
) -> Option<[&'a str; 2]> {
    let t = (a.at - b.at).abs();
    if ((c.start - b.end) - t).abs() > eps {
        return None;
    }
    let arm = |x: f64| {
        family.iter().find(|f| {
            f.vertical != a.vertical
                && (f.at - x).abs() <= eps
                && ((if a.at < b.at { f.start } else { f.end }) - b.at).abs() <= eps
                && f.end - f.start > 0.4 * t
        })
    };
    Some([arm(b.end)?.id, arm(c.start)?.id])
}

struct Survey<'a, 'b> {
    profile: Profile<'a>,
    family: Vec<Rail<'a>>,
    rails: &'b [Rail<'a>],
    fills: &'b [&'a Primitive],
    cores: &'b HashSet<&'b str>,
    placed: &'b [Addition],
}

impl<'a> Survey<'a, '_> {
    // A wider stem between two openings may use a different layer. Require
    // an unbroken pair of rails, two independently observed solid cores and
    // matching divisions in the paint of BOTH transverse walls.
    fn crossed_stem(&self, a: Rail<'a>, b: Rail<'a>, c: Rail<'a>, eps: f64) -> Option<Addition> {
        let width = c.start - b.end;
        if !(1.5..=2.5).contains(&(width / self.profile.thickness))
            || !a.same_pen(b)
            || !a.same_pen(c)
        {
            return None;
        }
        let forward = b.at > a.at;
        // A cabinet may terminate on one or both structural faces. Ignore
        // its outlines only if their layer cannot supply the two actual
        // core polygons. Ambiguity between plausible wall layers vetoes it.
        let mut bearing = std::collections::HashMap::<&str, usize>::new();
        for &p in self.fills {
            let Some(layer) = p.layer.as_deref() else {
                continue;
            };
            if !self.cores.contains(p.id.as_str()) || Some(layer) == a.layer {
                continue;
            }
            let rail = Rail {
                vertical: !a.vertical,
                layer: Some(layer),
                ..a
            };
            let Some(k) = band(p, rail, eps) else {
                continue;
            };
            if k.lo > b.end
                && k.hi < c.start
                && k.hi - k.lo >= 0.2 * width
                && k.end - k.start > 6. * width
                && ((if forward { k.start } else { k.end }) - b.at).abs() <= eps
            {
                *bearing.entry(layer).or_default() += 1;
            }
        }
        let mut paired = bearing.into_iter().filter(|(_, n)| *n >= 2);
        let (layer, count) = paired.next()?;
        if count != 2 || paired.next().is_some() {
            return None;
        }
        let leg = |x: f64| {
            let mut found = self.rails.iter().filter(|f| {
                f.vertical != a.vertical
                    && f.layer == Some(layer)
                    && (f.at - x).abs() <= eps
                    && ((if forward { f.start } else { f.end }) - b.at).abs() <= eps
                    && f.end - f.start > 6. * width
            });
            let leg = *found.next()?;
            found.next().is_none().then_some(leg)
        };
        let (left, right) = (leg(b.end)?, leg(c.start)?);
        if left.layer != right.layer
            || left.layer == a.layer
            || left.layer?.trim().is_empty()
            || (left.start - right.start).abs() > eps
            || (left.end - right.end).abs() > eps
        {
            return None;
        }
        let outer = if forward {
            left.end.min(right.end)
        } else {
            left.start.max(right.start)
        };
        let flank = |x: f64, before: bool| {
            self.rails.iter().find(|f| {
                f.vertical == a.vertical
                    && f.layer == left.layer
                    && (f.at - outer).abs() <= eps
                    && f.end - f.start >= width
                    && ((if before { f.end } else { f.start }) - x).abs() <= eps
            })
        };
        let mut proof = vec![
            b.id,
            c.id,
            flank(left.at, true)?.id,
            flank(right.at, false)?.id,
        ];
        let mut cross = vec![];
        for &p in self.fills {
            let Some(k) = band(p, left, eps) else {
                continue;
            };
            if k.lo >= left.at - eps
                && k.hi <= right.at + eps
                && k.start < outer.max(b.at) - eps
                && k.end > outer.min(b.at) + eps
            {
                cross.push(k);
                if cross.len() > 4 {
                    return None;
                }
            }
        }
        cross.sort_unstable_by(|u, v| u.lo.total_cmp(&v.lo));
        let [skin1, core1, core2, skin2] = cross.as_slice() else {
            return None;
        };
        let thickness = skin1.hi - skin1.lo;
        if !(0.08..=0.18).contains(&(thickness / width))
            || ((skin2.hi - skin2.lo) - thickness).abs() > eps
            || (skin1.lo - left.at).abs() > eps
            || (skin2.hi - right.at).abs() > eps
            || cross
                .windows(2)
                .any(|pair| (pair[0].hi - pair[1].lo).abs() > eps)
            || cross.iter().any(|k| {
                (k.start - outer.min(b.at)).abs() > eps || (k.end - outer.max(b.at)).abs() > eps
            })
        {
            return None;
        }
        for core in [core1, core2] {
            if core.hi - core.lo < 0.2 * width || !self.cores.contains(core.id) {
                return None;
            }
            for (x, layer, toward) in [(b.at, b.layer, !forward), (outer, left.layer, forward)] {
                let rail = Rail { layer, ..left };
                let piece = self
                    .fills
                    .iter()
                    .filter_map(|p| band(p, rail, eps))
                    .find(|k| {
                        (k.lo - core.lo).abs() <= eps
                            && (k.hi - core.hi).abs() <= eps
                            && ((if toward { k.start } else { k.end }) - x).abs() <= eps
                            && k.end - k.start > 0.04 * width
                    })?;
                proof.push(piece.id);
            }
        }
        let mut ids = vec![left.id, right.id, skin1.id, core1.id, core2.id, skin2.id];
        ids.sort_unstable();
        proof.sort_unstable();
        let at = |x| orient(Point::new(x, (left.at + right.at) * 0.5), left.vertical);
        let w = Wall {
            id: String::new(),
            page: 0,
            start: at(outer.min(b.at)),
            end: at(outer.max(b.at)),
            thickness: right.at - left.at,
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: true,
            source_ids: ids.into_iter().map(str::to_owned).collect(),
        };
        Some((w, proof.into_iter().map(str::to_owned).collect()))
    }

    fn candidate(&self, a: Rail<'a>, b: Rail<'a>, eps: f64) -> Option<Vec<Addition>> {
        let profile = self.profile;
        let mut proof = profile.witness.to_vec();
        let mut faces = vec![a.id, b.id];
        let mut far = b;
        let mut y = b.at;
        let mut companion = None;
        let t = profile.thickness;
        let split = a.end - b.end > t + eps;
        if split {
            let mut last = self.family.iter().filter(|c| {
                c.vertical == a.vertical
                    && (c.at - b.at).abs() <= eps
                    && c.start > b.end
                    && (c.end - a.end).abs() <= t + eps
            });
            far = *last.next()?;
            if last.next().is_some() {
                return None;
            }
            if let Some(arms) = branch(a, b, far, &self.family, eps) {
                proof.extend(arms);
            } else {
                let stem = self.crossed_stem(a, b, far, eps)?;
                companion = Some(stem);
            }
            faces.push(far.id);
            // Stay inside both measurements when PDF coordinates round at a tee.
            y = if a.at < b.at {
                b.at.min(far.at)
            } else {
                b.at.max(far.at)
            };
        } else if a.at > b.at {
            return None;
        }
        let run = Run {
            face: Rail {
                pen: profile.face.pen,
                ..a
            },
            start: a.start.max(b.start),
            end: a.end.min(far.end),
            lo: a.at.min(y),
            hi: a.at.max(y),
        };
        let length = run.end - run.start;
        let short = length < 6. * t;
        if short && (!split || length < 1.8 * t || length > 3. * t) {
            return None;
        }
        let mut caps = 0;
        let mut tees = 0;
        for (left, other, x, delta) in [
            (true, b, run.start, a.start - b.start),
            (false, far, run.end, a.end - far.end),
        ] {
            if delta.abs() <= eps {
                if let Some(cap) = run.cap(self.rails, x, eps) {
                    proof.extend(cap);
                    caps += 1;
                } else {
                    proof.extend(junction(self.rails, self.fills, &run, left, eps)?);
                    tees += 1;
                }
            } else if (delta.abs() - t).abs() <= eps {
                proof.extend(turn(a, other, left, &self.family, eps)?);
            } else {
                return None;
            }
        }
        if caps + tees == 0
            || (caps == 2 && !split)
            || (companion.is_some() && (caps != 2 || short))
        {
            return None;
        }
        if short {
            // A short pier between two jambs need not be long enough to
            // generate a core observation. Require a real placed cross wall.
            if caps != 2
                || !self.placed.iter().any(|(w, _)| {
                    [w.start, w.end].into_iter().any(|pt| {
                        let p = orient(pt, a.vertical);
                        (p.x - (b.end + far.start) * 0.5).abs() <= eps && (p.y - y).abs() <= eps
                    }) && (w.thickness - t).abs() <= eps
                        && (orient(w.start, a.vertical).x - orient(w.end, a.vertical).x).abs()
                            <= eps
                })
            {
                return None;
            }
        }
        let mut ids = profile.tiles(&run, self.fills, self.cores, short, eps)?;
        ids.extend(faces);
        ids.sort_unstable();
        proof.sort_unstable();
        proof.dedup();
        let at = |x| orient(Point::new(x, (run.lo + run.hi) * 0.5), a.vertical);
        let wall = Wall {
            id: String::new(),
            page: 0,
            start: at(run.start),
            end: at(run.end),
            thickness: run.hi - run.lo,
            curve: None,
            body: BodyEvidence::ParallelFaces,
            requires_review: true,
            source_ids: ids.into_iter().map(str::to_owned).collect(),
        };
        let mut group = vec![(
            wall,
            proof.into_iter().map(str::to_owned).collect::<Vec<_>>(),
        )];
        if let Some((stem, support)) = companion {
            group[0].1.extend(stem.source_ids.iter().cloned());
            group[0].1.sort_unstable();
            group.push((stem, support));
        }
        Some(group)
    }
}

pub(super) fn recover<'a>(
    page: &PageScan,
    rails: &[Rail<'a>],
    fills: &[&'a Primitive],
    cores: &HashSet<&str>,
    placed: &[Addition],
    work: &mut usize,
) -> Option<Vec<Addition>> {
    let mut profiles: Vec<Profile<'a>> = vec![];
    for (w, _) in placed {
        *work = work.checked_sub(rails.len() + fills.len())?;
        if let Some(p) = Profile::from_wall(w, rails, fills, cores)
            && !profiles.iter().any(|q| {
                q.fits(p.face)
                    && (p.thickness - q.thickness).abs() <= 0.002 * p.thickness
                    && (p.skin - q.skin).abs() <= 0.002 * p.thickness
            })
        {
            profiles.push(p);
        }
    }
    if profiles.is_empty() {
        return Some(vec![]);
    }
    let ready: Vec<_> = page
        .walls
        .iter()
        .zip(page.placement_decisions.iter().flatten())
        .filter(|(_, d)| d.status == WallStatus::Ready)
        .map(|(w, d)| (effective_wall(w, Some(d)), d))
        .collect();
    let mut blocked: Vec<_> = occupied(page, &ready)
        .into_iter()
        .map(|o| o.outline)
        .collect();
    blocked.extend(
        placed
            .iter()
            .map(|(w, _)| corners(w.start, w.end, w.thickness)),
    );
    let mut groups = vec![];
    let mut areas = vec![];
    for profile in profiles {
        *work = work.checked_sub(rails.len())?;
        let eps = profile.thickness * 0.002;
        let family = rails.iter().copied().filter(|r| profile.fits(*r)).collect();
        let survey = Survey {
            profile,
            family,
            rails,
            fills,
            cores,
            placed,
        };
        for &a in &survey.family {
            if a.end - a.start < 1.8 * profile.thickness {
                continue;
            }
            *work = work.checked_sub(survey.family.len())?;
            for &b in &survey.family {
                if a.vertical != b.vertical
                    || ((a.at - b.at).abs() - profile.thickness).abs() > eps
                    || (a.start - b.start).abs() > profile.thickness + eps
                    || b.end < a.start + eps
                    || b.end > a.end + profile.thickness + eps
                {
                    continue;
                }
                *work = work.checked_sub(
                    16 * rails.len() + 256 * fills.len() + 2 * blocked.len() + placed.len(),
                )?;
                let Some(group) = survey.candidate(a, b, eps) else {
                    continue;
                };
                let footprint: Vec<_> = group
                    .iter()
                    .map(|(w, _)| corners(w.start, w.end, w.thickness))
                    .collect();
                if group.iter().zip(&footprint).any(|((w, _), &bounds)| {
                    blocked
                        .iter()
                        .any(|&other| overlaps(bounds, other, 1e-7) || beside_ready_wall(w, other))
                }) || (group.len() == 2 && overlaps(footprint[0], footprint[1], 1e-7))
                {
                    continue;
                }
                areas.push(footprint);
                groups.push(group);
            }
        }
    }
    *work = work.checked_sub((2 * groups.len()).saturating_mul(2 * groups.len()))?;
    let mut accepted = vec![];
    for (i, group) in groups.into_iter().enumerate() {
        if group.iter().zip(&areas[i]).any(|((w, _), &bounds)| {
            areas.iter().enumerate().any(|(j, others)| {
                i != j
                    && others
                        .iter()
                        .any(|&other| overlaps(bounds, other, 1e-7) || beside_ready_wall(w, other))
            })
        }) {
            continue;
        }
        for (mut w, proof) in group {
            w.page = page.page_number;
            w.id = format!("{PREFIX}extension:{}:{}", w.page, accepted.len() + 1);
            accepted.push((w, proof));
        }
    }
    Some(accepted)
}
