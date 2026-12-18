//! Splayed facade returns: measure both sides of the short crosspiece
//! independently. A through wall axis never authorises bridging a sash.
use super::*;

fn splayed(w: &Wall) -> bool {
    let u = (w.end - w.start).unit();
    is_stock(w) && w.body == BodyEvidence::ParallelFaces && u.x.abs().min(u.y.abs()) > 0.05
}

fn turn<'a>(anchor: &'a Wall, lines: &[Line<'a>], occupied: &[[Point; 4]]) -> Option<Body<'a>> {
    let d = (anchor.end - anchor.start).unit();
    let n = Point::new(d.y, -d.x);
    let t = anchor.thickness;
    let project = |p: Point| {
        let v = p - anchor.start;
        Point::new(v.dot(n) / t, v.dot(d) / t)
    };
    let mut cross = vec![];
    for l in lines {
        let [p, q] = [l.a, l.b].map(project);
        let (a, b) = (p.x.min(q.x), p.x.max(q.x));
        if a > 1.
            || b < 2.6
            || b - a < 2.5
            || (p.y - q.y).abs() > 0.04
            || !(-2.1..0.7).contains(&p.y)
        {
            continue;
        }
        if cross.len() >= 48 {
            return None;
        }
        cross.push((a, b, p.y.min(q.y), p.y.max(q.y), l.id));
    }
    // Two core faces beginning flush with the root of the elbow.
    // Endpoints in adjacent finishes can diverge at a miter.
    let aligned = |x: f64| (x - 0.5).abs() < 0.045;
    let near = cross
        .iter()
        .filter(|r| aligned(r.0) && (-0.3..0.02).contains(&r.3))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    let far = cross
        .iter()
        .filter(|r| {
            aligned(r.0) && (r.1 - near.1).abs() < 0.08 && ((near.2 - r.3) - 1.).abs() < 0.06
        })
        .max_by(|a, b| a.3.total_cmp(&b.3))?;
    let mut lo = 0.5_f64.max(near.0).max(far.0);
    let mut hi = near.1.min(far.1);
    let mut support = BTreeSet::from([near.4, far.4]);
    // Two more short tracks meet on the exposed outside corner and
    // reach the respective face roots. Both are required to turn the
    // axes in the logical graph. Missing corner evidence leaves a gap.
    let near_y = near.2;
    let far_y = far.3;
    let corners = [
        Point::new(-0.5, near_y),
        Point::new(-0.5, far_y),
        Point::new(0.5, far_y),
    ];
    let caps = [0, 1].map(|k| {
        lines.iter().find(|l| {
            let a = project(l.a);
            let b = project(l.b);
            let at = |p: Point, q: Point| {
                p.distance(corners[k]) < 0.05 && q.distance(corners[k + 1]) < 0.05
            };
            at(a, b) || at(b, a)
        })
    });
    if let [Some(x), Some(y)] = caps {
        support.extend([x.id, y.id]);
        support.extend(anchor.source_ids.iter().map(String::as_str));
    }
    // Confirm both finishing layers on either side. The outer casing
    // runs past the corner while the inside one begins at the inset.
    for (inner, face) in [(true, near.3), (false, far.2)] {
        let mut bands: Vec<_> = cross
            .iter()
            .filter(|r| {
                if inner {
                    r.0 >= lo && r.0 < 1. && r.1 > hi - 0.05
                } else {
                    r.0 < -0.35 && r.1 > hi - 0.6
                }
            })
            .map(|r| {
                (
                    (0.5 * (r.2 + r.3) - face) * if inner { 1. } else { -1. },
                    r.4,
                )
            })
            .filter(|r| (0.035..0.58).contains(&r.0))
            .collect();
        bands.sort_by(|a, b| a.0.total_cmp(&b.0));
        bands.dedup_by(|a, b| (a.0 - b.0).abs() < 0.05);
        if bands.len() < 2 {
            return None;
        }
        support.extend(bands.iter().map(|r| r.1));
    }
    // At a return that also meets a perpendicular interior partition,
    // trim to the closest occupied corner. Never displace old material.
    let low = far.3;
    let high = near.2.min(0.);
    for body in occupied {
        let pts = body.map(project);
        let min = |f: fn(&Point) -> f64| pts.iter().map(f).fold(f64::INFINITY, f64::min);
        let max = |f: fn(&Point) -> f64| pts.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
        if min(|p| p.y) >= high - 1e-8 || max(|p| p.y) <= low + 1e-8 {
            continue;
        }
        let start = min(|p| p.x);
        let end = max(|p| p.x);
        if end <= lo || start >= hi {
            continue;
        }
        if start >= hi - 0.6 {
            hi = start
        } else if end <= lo + 0.2 {
            lo = end
        }
    }
    if hi - lo < 2.5 || high - low < 0.90 {
        return None;
    }
    let center = anchor.start + d * ((low + high) * 0.5 * t);
    Some(Body {
        a: center + n * (lo * t),
        b: center + n * (hi * t),
        t: (high - low) * t,
        sources: vec![near.4, far.4],
        support,
        kind: BodyEvidence::ParallelFaces,
    })
}

pub(super) fn add(
    page: u32,
    lines: &[Line<'_>],
    out: &mut Vec<(Wall, Vec<String>)>,
    guards: &mut Vec<[Point; 4]>,
    count: usize,
    median_profile: bool,
) {
    let angled: Vec<_> = out.iter().filter(|(w, _)| splayed(w)).collect();
    if angled.len() < 3 || angled.len().saturating_mul(lines.len() + guards.len()) > LIMIT {
        return;
    }
    let mut extra = vec![];
    for (w, _) in &angled {
        if let Some(body) = turn(w, lines, guards) {
            extra.push(body);
        }
    }
    if extra.len() < 3 {
        return;
    }
    let i = if median_profile {
        skew::representative(
            angled
                .iter()
                .map(|(w, _)| (w.thickness, w.source_ids[0].as_str())),
        )
    } else {
        0
    };
    let (w, proof) = angled[i];
    let body = Body {
        a: w.start,
        b: w.end,
        t: w.thickness,
        sources: w.source_ids.iter().map(String::as_str).collect(),
        support: proof.iter().map(String::as_str).collect(),
        kind: w.body,
    };
    if let Some(pattern) = skew::profile(&body, lines) {
        extra.extend(
            skew::match_rails(lines, body.t, pattern, 2.5)
                .into_iter()
                .filter(|s| s.b.distance(s.a) < 4. * s.t),
        );
    }
    if extra.len().saturating_mul(guards.len()) > LIMIT {
        return;
    }
    let mut new = vec![];
    for c in extra {
        let w = Wall {
            id: format!("{PREFIX}{page}:{}", count + 1 + new.len()),
            page,
            start: c.a,
            end: c.b,
            thickness: c.t,
            body: c.kind,
            curve: None,
            source_ids: c.sources.iter().map(|s| s.to_string()).collect(),
            requires_review: true,
        };
        let quad = c.quad();
        if guards
            .iter()
            .any(|&o| overlaps(quad, o, 1e-7) || beside_ready_wall(&w, o))
        {
            continue;
        }
        guards.push(quad);
        new.push((w, c.support.into_iter().map(str::to_owned).collect()));
    }
    out.extend(new);
}

#[cfg(test)]
#[test]
fn rotated_short_return_uses_a_representative_section_without_relaxing_lining() {
    let profile = [-0.5, -0.35, -0.2, -0.085, 1.24, 0., 1.];
    for turn in 0..4 {
        let rotate = |mut v: Point| {
            for _ in 0..turn {
                v = Point::new(-v.y, v.x);
            }
            v
        };
        let mut lines = vec![];
        let mut walls = vec![];
        for (i, t) in [10.2, 10., 9.9].into_iter().enumerate() {
            let d = rotate(Point::new(0.6, 0.8));
            let n = Point::new(d.y, -d.x);
            let p = rotate(Point::new(100. + i as f64 * 200., 100.));
            let pos = |x, y| p + n * (x * t) + d * (y * t);
            for (a, b, h, id) in [
                (-0.8, 3.8, -1.2, "finish1"),
                (-0.9, 3.6, -1.4, "finish2"),
                (0.8, 4.3, 0.2, "finish3"),
                (0.9, 4.3, 0.3, "finish4"),
                (0.5, 4., -1., "far"),
                (0.5, 4., 0., "near"),
            ] {
                lines.push(Line {
                    id,
                    a: pos(a, h),
                    b: pos(b, h),
                });
            }
            let support: Vec<_> = (0..profile.len())
                .map(|j| format!("track-{i}-{j}"))
                .collect();
            let w = Wall {
                id: format!("{PREFIX}1:{i}"),
                page: 1,
                start: p,
                end: pos(0., 7.),
                thickness: t,
                body: BodyEvidence::ParallelFaces,
                curve: None,
                source_ids: support[5..].to_vec(),
                requires_review: true,
            };
            walls.push((w, support));
        }
        let tracks = walls.clone();
        for (i, (w, support)) in tracks.iter().enumerate() {
            let d = (w.end - w.start).unit();
            let n = Point::new(d.y, -d.x);
            for (j, mut h) in profile.into_iter().enumerate() {
                if j == 4 && i == 0 {
                    h -= 0.05;
                }
                let v = n * ((h - 0.5) * w.thickness);
                lines.push(Line {
                    id: &support[j],
                    a: w.start + v,
                    b: w.end + v,
                });
            }
        }
        for (h, id) in profile.into_iter().zip(["a", "b", "c", "d", "e", "f", "g"]) {
            lines.push(Line {
                id,
                a: rotate(Point::new(0., h * 10.)),
                b: rotate(Point::new(31., h * 10.)),
            });
        }
        let accepted = |walls: &[(Wall, Vec<String>)], lines: &[Line<'_>], median| {
            let mut out = walls.to_vec();
            add(1, lines, &mut out, &mut vec![], 3, median);
            out.iter()
                .any(|(w, proof)| w.source_ids == ["f", "g"] && proof.len() == 7)
        };
        assert!(!accepted(&walls, &lines, false));
        assert!(accepted(&walls, &lines, true));
        walls.reverse();
        assert!(accepted(&walls, &lines, true));
        lines.retain(|l| l.id != "e");
        assert!(!accepted(&walls, &lines, true));
    }
}

#[cfg(test)]
#[test]
fn measured_elbows_preserve_prior_partition_require_full_corner_for_join() {
    for angle in [0.15_f64, -0.91, 2.13] {
        let d = Point::new(angle.sin(), angle.cos());
        let n = Point::new(d.y, -d.x);
        let pos = |x, y| Point::new(150., 190.) + d * y + n * x;
        let anchor = Wall {
            id: "structural-face:1:1".into(),
            page: 1,
            start: pos(0., 0.),
            end: pos(0., 95.),
            thickness: 10.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["siding".into(), "core".into()],
            requires_review: true,
        };
        let line = |id, a, b| Line { id, a, b };
        let lines = [
            line("outer-a", pos(-8., -12.), pos(38., -12.)),
            line("outer-b", pos(-9., -14.), pos(36., -14.)),
            line("inner-a", pos(8., 2.), pos(43., 2.)),
            line("inner-b", pos(9., 3.), pos(43., 3.)),
            line("outer", pos(5., -10.), pos(40., -10.)),
            line("inner", pos(5., 0.), pos(40., 0.)),
            line("cap-1", pos(-5., 0.), pos(-5., -10.)),
            line("cap-2", pos(-5., -10.), pos(5., -10.)),
        ];
        let partition = corners(pos(36., -5.), pos(133., -5.), 3.);
        let b = turn(&anchor, &lines, &[partition]).unwrap();
        assert!(b.b.distance(pos(36., -5.)) < 1e-8);
        assert!(!overlaps(b.quad(), partition, 1e-7));
        assert!(b.support.contains("siding"));
        let b = turn(&anchor, &lines[..7], &[]).unwrap();
        assert!(!b.support.contains("siding"));
        assert!(turn(&anchor, &lines[1..], &[]).is_none());
        let mut mismatch = lines;
        mismatch[4].a = pos(5., -8.);
        mismatch[4].b = pos(40., -8.);
        assert!(turn(&anchor, &mismatch, &[]).is_none());
    }
}
