//! Splayed facade with repeated paired sashes. The sash envelope sets a
//! local frame and a hard no-build boundary. Only the overlap of the two
//! opaque core faces on the other side of its jamb supplies wall stock.
use super::*;

#[derive(Clone, Copy)]
struct Track<'a> {
    a: f64,
    b: f64,
    low: f64,
    high: f64,
    id: &'a str,
}

fn section<'a>(
    origin: Point,
    end: Point,
    t: f64,
    mirror: f64,
    lines: &[Line<'a>],
    frame: &[String],
) -> Option<Body<'a>> {
    let u = (end - origin).unit();
    let n = Point::new(u.y, -u.x) * mirror;
    let length = end.distance(origin) / t;
    let position = |p| {
        let v = p - origin;
        Point::new(u.dot(v) / t, n.dot(v) / t + 0.5)
    };
    let mut support = BTreeSet::new();
    let mut envelope = [false; 2];
    let mut sash = [vec![], vec![]];
    let mut stock = vec![];
    for line in lines {
        let [a, b] = [line.a, line.b].map(position);
        if (a.y - b.y).abs() > 0.035 || a.y < -0.04 || a.y > 1.04 {
            continue;
        }
        let (x, y) = (a.x.min(b.x), a.x.max(b.x));
        let h = (a.y + b.y) * 0.5;
        if frame.iter().any(|id| id == line.id)
            && x.abs() < 0.03
            && (y - length).abs() < 0.03
            && h.min(1. - h).abs() < 0.03
        {
            envelope[usize::from(h > 0.5)] = true;
            support.insert(line.id);
        } else if x > 0.
            && y < length
            && (0.15..0.52).contains(&h)
            && (0.34..0.49).contains(&((y - x) / length))
        {
            if y < length * 0.5 && x < 0.32 {
                sash[0].push((h, line.id));
            } else if x > length * 0.5 && length - y < 0.32 {
                sash[1].push((h, line.id));
            }
        } else if (-0.90..0.04).contains(&y) && y - x >= 2.5 {
            stock.push(Track {
                a: x,
                b: y,
                low: a.y.min(b.y),
                high: a.y.max(b.y),
                id: line.id,
            });
        }
    }
    if envelope != [true; 2] || stock.len() > 48 || sash.iter().any(|v| v.len() > 24) {
        return None;
    }
    // Repeated drawing paths over one rail count only once. At least
    // three distinct tracks must continue in the other leaf.
    let mut count = 0;
    let mut last = -1.;
    sash[0].sort_by(|a, b| a.0.total_cmp(&b.0));
    for &(h, id) in &sash[0] {
        if h - last > 0.045
            && let Some(&(_, mate)) = sash[1].iter().find(|r| (r.0 - h).abs() < 0.03)
        {
            support.extend([id, mate]);
            count += 1;
            last = h;
        }
    }
    if count < 3 {
        return None;
    }
    // Both sides return to the outer edges of the opening. The outer
    // side has multiple cladding tracks. On the inner side the core
    // steps back from its lining, leaving the reveal clear.
    let left = stock
        .iter()
        .filter(|r| r.b.abs() < 0.04 && r.high < 0.40)
        .max_by(|a, b| a.high.total_cmp(&b.high))?;
    let right = stock
        .iter()
        .filter(|r| r.b < -0.2 && r.low > 0.60)
        .min_by(|a, b| a.low.total_cmp(&b.low).then_with(|| b.a.total_cmp(&a.a)))?;
    let lo = left.a.max(right.a);
    let hi = left.b.min(right.b);
    let width = right.low - left.high;
    if !(0.38..0.72).contains(&width) || hi - lo < 2.75 {
        return None;
    }
    let mut casings: Vec<_> = stock
        .iter()
        .filter(|r| r.b.abs() < 0.04 && r.a < hi - 0.85 * (hi - lo))
        .collect();
    casings.sort_by(|a, b| a.low.total_cmp(&b.low));
    let mut n_left = 0;
    let mut last = -1.;
    let mut stops = [false; 2];
    let mut lining = false;
    for r in casings {
        let h = (r.low + r.high) * 0.5;
        if h - last < 0.022 {
            continue;
        }
        if h.abs() < 0.03 {
            stops[0] = true;
        }
        if (h - 1.).abs() < 0.03 {
            stops[1] = true;
        }
        n_left += usize::from(h < left.high - 0.022 && h > 0.03);
        lining |= h > right.high + 0.025 && h < 0.975;
        last = h;
        support.insert(r.id);
    }
    if !lining || stops != [true; 2] || n_left < 2 {
        return None;
    }
    let center = origin + n * ((left.high + right.low - 1.) * 0.5 * t);
    support.extend([left.id, right.id]);
    Some(Body {
        a: center + u * (lo * t),
        b: center + u * (hi * t),
        t: t * width,
        sources: vec![left.id, right.id],
        support,
        kind: BodyEvidence::ParallelFaces,
    })
}

// Coordinates determine the input order of angled walls. A page turn can
// therefore put an outlier first. Transfer one actual measured section at
// the median thickness instead, resolving roundoff ties by source identity.
pub(super) fn representative<'a>(sections: impl Iterator<Item = (f64, &'a str)>) -> usize {
    let mut sections: Vec<_> = sections
        .enumerate()
        .map(|(i, (t, id))| (t, id, i))
        .collect();
    sections.sort_by(|a, b| a.0.total_cmp(&b.0));
    let median = sections[sections.len() / 2].0;
    sections
        .into_iter()
        .filter(|(t, _, _)| (t - median).abs() <= median * 1e-9)
        .min_by_key(|(_, id, _)| *id)
        .expect("at least three measured sections")
        .2
}

pub(super) fn runs<'a>(
    page: &'a PageScan,
    lines: &[Line<'a>],
    median_profile: bool,
) -> Vec<Body<'a>> {
    let seeds: Vec<_> = page
        .walls
        .iter()
        .filter(|w| {
            let u = (w.end - w.start).unit();
            w.body == BodyEvidence::ParallelFaces
                && w.source_ids.len() == 2
                && u.x.abs().min(u.y.abs()) > 0.05
                && w.thickness > 1e-6
                && (3.5..9.).contains(&(w.start.distance(w.end) / w.thickness))
        })
        .collect();
    if seeds.len().saturating_mul(lines.len()).saturating_mul(4) > LIMIT || seeds.len() > 128 {
        return vec![];
    }
    let mut found = vec![];
    for w in seeds {
        for (origin, end) in [(w.start, w.end), (w.end, w.start)] {
            for sign in [-1., 1.] {
                if let Some(body) = section(origin, end, w.thickness, sign, lines, &w.source_ids) {
                    found.push(body);
                }
            }
        }
    }
    let mut out = vec![];
    for c in &found {
        if found
            .iter()
            .filter(|b| {
                c.axis().dot(b.axis()) > 0.999
                    && (c.t / b.t - 1.).abs() < 0.08
                    && c.a.distance(b.a) > c.t * 4.
            })
            .count()
            >= 2
        {
            out.push(Body {
                a: c.a,
                b: c.b,
                t: c.t,
                sources: c.sources.clone(),
                support: c.support.clone(),
                kind: c.kind,
            });
        }
    }
    if out.len() >= 3 {
        let (t, pattern) = if median_profile {
            let i = representative(out.iter().map(|c| (c.t, c.sources[0])));
            (out[i].t, profile(&out[i], lines))
        } else {
            let mut widths: Vec<_> = out.iter().map(|b| b.t).collect();
            widths.sort_by(f64::total_cmp);
            let t = widths[widths.len() / 2];
            (t, out.iter().find_map(|c| profile(c, lines)))
        };
        if let Some(pattern) = pattern {
            let more = matching_sections(lines, t, pattern);
            for body in more {
                if out
                    .iter()
                    .all(|old| !overlaps(old.quad(), body.quad(), 1e-7))
                {
                    out.push(body);
                }
            }
        }
    }
    out
}

// Transfer a complete, measured facade section to an orthogonal return.
// Retain four distinct outside tracks plus the first inside lining.
pub(super) fn profile(c: &Body<'_>, lines: &[Line<'_>]) -> Option<[f64; 5]> {
    let u = c.axis();
    let offset = |l: &Line<'_>| u.cross((l.a + l.b) * 0.5 - c.a) / c.t;
    let front = offset(lines.iter().find(|l| l.id == c.sources[0])?);
    let mut outer = Vec::new();
    let mut inside = f64::INFINITY;
    for l in lines {
        if !c.support.contains(l.id)
            || (l.a - l.b).norm() < c.t * 3.
            || u.dot((l.a + l.b) * 0.5 - c.b) > 0.
        {
            continue;
        }
        let h = 0.5 - front.signum() * offset(l);
        if (-0.75..-0.04).contains(&h) {
            outer.push(h)
        }
        if (1.08..1.5).contains(&h) {
            inside = inside.min(h)
        }
    }
    outer.sort_by(f64::total_cmp);
    outer.dedup_by(|a, b| (*a - *b).abs() < 0.04);
    if outer.len() != 4 || !inside.is_finite() {
        return None;
    }
    Some([outer[0], outer[1], outer[2], outer[3], inside])
}

fn matching_sections<'a>(lines: &[Line<'a>], t: f64, pattern: [f64; 5]) -> Vec<Body<'a>> {
    match_rails(lines, t, pattern, 4.)
}

pub(super) fn match_rails<'a>(
    lines: &[Line<'a>],
    t: f64,
    pattern: [f64; 5],
    minimum: f64,
) -> Vec<Body<'a>> {
    let mut out = Vec::new();
    let mut budget = LIMIT;
    for u in [Point::new(1., 0.), Point::new(0., 1.)] {
        let n = Point::new(-u.y, u.x);
        let rails: Vec<_> = lines
            .iter()
            .filter_map(|l| {
                let x = u.dot(l.a);
                let y = u.dot(l.b);
                ((x - y).abs() > minimum * t && n.dot(l.b - l.a).abs() < 1e-7 * t).then_some(Rail {
                    a: x.min(y),
                    b: x.max(y),
                    h: n.dot(l.a),
                    id: l.id,
                })
            })
            .collect();
        if rails.len().saturating_mul(rails.len()) > budget {
            return vec![];
        }
        budget -= rails.len() * rails.len();
        for front in &rails {
            for back in &rails {
                let width = back.h - front.h;
                let mut lo = front.a.max(back.a);
                let mut hi = front.b.min(back.b);
                if (width.abs() / t - 1.).abs() > 0.04 || hi - lo < minimum * t {
                    continue;
                }
                let mut support = BTreeSet::from([front.id, back.id]);
                for h in pattern {
                    if budget < rails.len() {
                        return vec![];
                    }
                    budget -= rails.len();
                    let distance = |r: &Rail<'_>| ((r.h - front.h) / width - h).abs();
                    let Some(mate) = rails
                        .iter()
                        .filter(|r| {
                            r.a < lo + 0.45 * t && r.b > hi - 0.45 * t && distance(r) < 0.04
                        })
                        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
                    else {
                        break;
                    };
                    lo = lo.max(mate.a);
                    hi = hi.min(mate.b);
                    support.insert(mate.id);
                }
                if support.len() == 7 && hi - lo >= minimum * t {
                    let p = n * ((front.h + back.h) * 0.5);
                    out.push(Body {
                        a: p + u * lo,
                        b: p + u * hi,
                        t: width.abs(),
                        sources: vec![front.id, back.id],
                        support,
                        kind: BodyEvidence::ParallelFaces,
                    });
                    if out.len() > 128 {
                        return vec![];
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
#[test]
fn transferred_section_needs_all_seven_overlapping_faces() {
    let profile = [-0.5, -0.35, -0.2, -0.085, 1.24];
    let mut lines: Vec<_> = [-0.5, -0.35, -0.2, -0.085, 1.24, 0., 1.]
        .into_iter()
        .zip(["a", "b", "c", "d", "e", "f", "g"])
        .map(|(h, id)| Line {
            a: Point::new(if id == "e" { 3. } else { 0. }, h * 10.),
            b: Point::new(100., h * 10.),
            id,
        })
        .collect();
    let bodies = matching_sections(&lines, 10., profile);
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0].a, Point::new(3., 5.));
    assert!(matching_sections(&lines[1..], 10., profile).is_empty());
    lines[1].b.x = 60.;
    assert!(matching_sections(&lines, 10., profile).is_empty());
}

#[cfg(test)]
#[test]
fn mirrored_sashes_require_a_recessed_core_and_disjoint_sash_tracks() {
    for sign in [-1., 1.] {
        let origin = Point::new(80., 120.);
        let u = Point::new(0.6, 0.8);
        let n = Point::new(0.8, -0.6) * sign;
        let at = |x, y| origin + u * x + n * (y - 5.);
        let frame = ["outer".to_owned(), "inner".to_owned()];
        let make = |a, b, h, id| Line {
            id,
            a: at(a, h),
            b: at(b, h),
        };
        let mut lines = vec![
            make(0., 50., 0., "outer"),
            make(0., 50., 10., "inner"),
            make(-49., 0., 0., "A"),
            make(-47., 0., 0.8, "B"),
            make(-48., 0., 1.6, "C"),
            make(-46., 0., 2.6, "front"),
            make(-42., -6., 8.2, "rear"),
            make(-43., 0., 9.5, "D"),
            make(-42., 0., 10., "E"),
        ];
        for (a, b, h) in [
            (2., 23., 2.),
            (2., 23., 3.),
            (2., 23., 4.),
            (27., 48., 2.),
            (27., 48., 3.),
            (27., 48., 4.),
        ] {
            lines.push(make(a, b, h, "paired"));
        }
        let detect = |s: &[Line<'static>]| section(origin, at(50., 5.), 10., sign, s, &frame);
        let body = detect(&lines).unwrap();
        assert!(body.a.distance(at(-42., 5.4)) < 1e-7);
        assert!(body.b.distance(at(-6., 5.4)) < 1e-7);
        assert_eq!(body.sources, ["front", "rear"]);
        assert!(detect(&lines[1..]).is_none());
        let last = lines.len() - 1;
        lines[last] = lines[last - 1];
        assert!(detect(&lines).is_none());
        lines[last] = make(27., 48., 4., "paired");
        lines[6].b = at(0., 8.2);
        assert!(detect(&lines).is_none());
    }
}
