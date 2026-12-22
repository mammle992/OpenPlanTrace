//! Hollow compound fills can be one connected wall body surrounding rooms.
//! Require an independently stroked copy and two different closed faces.
//! The original ink ledger is used before it is discarded. Do not restore
//! material across later glazing masks, knockout fills or uncertain paint.
use super::*;
use crate::model::{BodyEvidence, Wall};

#[derive(Default, Clone, Debug)]
pub(super) struct Ledger {
    fill: Option<usize>,
    pairs: Vec<(usize, u64)>,
    pub(super) sections: Vec<VisibleStroke>,
}

fn faces(w: &Wall, page: u32) -> Option<u64> {
    let [a, b] = w.source_ids.as_slice() else {
        return None;
    };
    let order = pdf_source_order(a, page)?;
    (a != b
        && pdf_source_order(b, page) == Some(order)
        && w.body == BodyEvidence::ParallelFaces
        && w.curve.is_none()
        && w.thickness > 0.
        && w.start.distance(w.end) >= 12. * w.thickness)
        .then_some(order)
}

fn in_material(q: &[Point; 4], e: &Event) -> bool {
    let center = (q[0] + q[2]) * 0.5;
    let n = winding(center, &e.paths);
    let outside = if e.even_odd { n % 2 == 0 } else { n == 0 };
    if outside {
        return false;
    }
    let eps = epsilon(q);
    !e.paths.iter().any(|p| {
        p.iter()
            .zip(p.iter().cycle().skip(1))
            .any(|(&a, &b)| segment_inside(a, b, q, eps))
    })
}
fn split(s: &VisibleStroke, obstacle: [f64; 4]) -> Vec<VisibleStroke> {
    let u = (s.end - s.start).unit();
    let [l, t, r, b] = obstacle;
    let v = [
        Point::new(l, t),
        Point::new(l, b),
        Point::new(r, b),
        Point::new(r, t),
    ]
    .map(|p| u.dot(p - s.start));
    let left = v.into_iter().fold(f64::INFINITY, f64::min);
    let right = v.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let end = s.start.distance(s.end);
    let margin = s.width * 0.1;
    [(0., left - margin), (right + margin, end)]
        .into_iter()
        .filter(|(a, b)| *b - *a >= 6. * s.width)
        .map(|(a, b)| VisibleStroke {
            start: s.start + u * a,
            end: s.start + u * b,
            ..s.clone()
        })
        .collect()
}

fn unclosed(points: &[Point]) -> &[Point] {
    if points.len() > 1 && points.first() == points.last() {
        &points[..points.len() - 1]
    } else {
        points
    }
}

// PDF re expands width and height from separately rounded operands.
// Compare in page units, then clip against the original fill, never the copy.
fn same_contours<'a>(fill: &[Vec<Point>], paths: impl Iterator<Item = &'a [Point]>) -> bool {
    let mut paths = paths;
    for p in fill {
        let Some(q) = paths.next() else { return false };
        let (a, b) = (unclosed(p), unclosed(q));
        if a.len() != b.len() || a.iter().zip(b).any(|(a, b)| a.distance(*b) > 1e-4) {
            return false;
        }
    }
    paths.next().is_none()
}

impl PaintHistory {
    pub(crate) fn compound_fill(&mut self, order: u64) {
        self.compound.fill = self
            .events
            .len()
            .checked_sub(1)
            .filter(|&i| self.events[i].order == order && self.events[i].paths.len() >= 4);
    }
    pub(crate) fn compound_outline<'a>(
        &mut self,
        order: u64,
        paths: impl Iterator<Item = &'a [Point]>,
    ) {
        if let Some(i) = self.compound.fill.take()
            && let Some(e) = self.events.get(i)
            && e.order + 2 == order
            && same_contours(&e.paths, paths)
            && self.compound.pairs.len() < 32
        {
            self.compound.pairs.push((i, order));
        }
    }

    pub(crate) fn measure_compound(&mut self, page: &PageScan) {
        if self.exhausted || self.compound.pairs.is_empty() || page.walls.len() > 2048 {
            return;
        }
        let mut work = MAX_WORK;
        let mut sections = vec![];
        for &(idx, order) in &self.compound.pairs {
            let fill = &self.events[idx];
            let candidates: Vec<_> = page
                .walls
                .iter()
                .filter(|w| faces(w, page.page_number) == Some(order))
                .collect();
            if candidates.len() < 6 || candidates.len() > 128 {
                continue;
            }
            let mut widths: Vec<_> = candidates.iter().map(|w| w.thickness).collect();
            widths.sort_by(f64::total_cmp);
            let gauge = widths[widths.len() / 2];
            let matching: Vec<_> = candidates
                .into_iter()
                .filter(|w| (w.thickness - gauge).abs() < 0.02 * gauge)
                .collect();
            let mut hosts = HashSet::new();
            for o in &page.openings {
                for id in &o.host_wall_ids {
                    hosts.insert(id.as_str());
                }
            }
            if matching
                .iter()
                .filter(|w| hosts.contains(w.id.as_str()))
                .count()
                < 2
                || [true, false].iter().any(|&v| {
                    matching
                        .iter()
                        .filter(|w| {
                            let d = (w.end - w.start).unit();
                            if v {
                                d.x.abs() < 1e-6
                            } else {
                                d.y.abs() < 1e-6
                            }
                        })
                        .count()
                        < 3
                })
            {
                continue;
            }
            for w in matching {
                let u = (w.end - w.start).unit();
                if u.x.abs().min(u.y.abs()) > 1e-6 {
                    continue;
                }
                let mut best = Vec::new();
                let mut best_area = 0.;
                // Permit an inscribed core when ink has bled over a face.
                // Compare total supported material, never join masked intervals.
                for factor in [1., 0.84] {
                    let s = VisibleStroke {
                        source_id: w.id.clone(),
                        start: w.start,
                        end: w.end,
                        width: w.thickness * factor,
                    };
                    let q = s.footprint();
                    if !in_material(&q, fill) {
                        continue;
                    }
                    let Some(bounds) = bbox(&q) else { continue };
                    let mut active = vec![s];
                    for (i, e) in self.events.iter().enumerate().skip(idx + 1) {
                        if spend(&mut work, 1).is_err() {
                            return;
                        }
                        if e.order <= order || !overlaps(bounds, e.bounds) {
                            continue;
                        }
                        let mut next = vec![];
                        for s in active {
                            if e.neutral_black
                                || self.panels.dark_mark(i, e.order)
                                || bbox(&s.footprint()).is_none_or(|b| !overlaps(b, e.bounds))
                            {
                                next.push(s);
                                continue;
                            }
                            match event_hits(&s.footprint(), e, &mut work) {
                                Ok(true) => next.extend(split(&s, e.bounds)),
                                Ok(false) => next.push(s),
                                Err(()) => return,
                            }
                        }
                        if next.len() > 24 {
                            return;
                        }
                        active = next;
                        if active.is_empty() {
                            break;
                        }
                    }
                    let area = active
                        .iter()
                        .map(|s| s.width * s.start.distance(s.end))
                        .sum::<f64>();
                    if area > best_area {
                        best = active;
                        best_area = area;
                    }
                }
                sections.extend(best);
                if sections.len() > 512 {
                    return;
                }
            }
        }
        self.compound.sections = sections;
    }
}

pub(super) fn validate(page: &PageScan, v: &FinishVisibility) -> Result<(), String> {
    if v.compound_sections.is_empty() {
        return Ok(());
    }
    let err = "invalid compound wall section";
    if v.status != VisibilityStatus::Available || v.compound_sections.len() > 512 {
        return Err(err.into());
    }
    let walls: HashMap<_, _> = page.walls.iter().map(|w| (w.id.as_str(), w)).collect();
    let mut previous = HashMap::new();
    for s in &v.compound_sections {
        let w = *walls.get(s.source_id.as_str()).ok_or(err)?;
        let u = (w.end - w.start).unit();
        let a = u.dot(s.start - w.start);
        let b = u.dot(s.end - w.start);
        if faces(w, page.page_number).is_none()
            || !s.start.finite()
            || !s.end.finite()
            || !s.width.is_finite()
            || ![w.thickness, 0.84 * w.thickness].contains(&s.width)
            || u.cross(s.start - w.start).abs() > 1e-7
            || u.cross(s.end - w.start).abs() > 1e-7
            || a < -1e-7
            || b > w.start.distance(w.end) + 1e-7
            || b - a + 1e-7 < 6. * s.width
            || previous
                .insert(&s.source_id, b)
                .is_some_and(|last| last >= a)
        {
            return Err(err.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(a: f64, b: f64) -> Vec<Point> {
        vec![
            Point::new(a, a),
            Point::new(b, a),
            Point::new(b, b),
            Point::new(a, b),
        ]
    }
    #[test]
    fn implicit_and_explicit_closed_contours_match_without_snapping() {
        let a = rect(1., 8.);
        let mut b = a.clone();
        b.push(a[0]);
        assert_eq!(unclosed(&a), unclosed(&b));
        b[1].y += 1e-5;
        assert!(same_contours(
            std::slice::from_ref(&a),
            [b.as_slice()].into_iter()
        ));
        b[4].x += 0.01;
        assert_ne!(unclosed(&a), unclosed(&b));
        assert!(!same_contours(&[a], [b.as_slice()].into_iter()));
    }

    #[test]
    fn respects_hollow_rooms_and_knockouts() {
        let e = Event {
            layer_ink: false,
            neutral_black: false,
            order: 1,
            clip: rect(0., 100.),
            bounds: [0., 0., 100., 100.],
            paths: vec![rect(0., 100.), rect(5., 95.)],
            even_odd: true,
        };
        let s = VisibleStroke {
            source_id: "a".into(),
            start: Point::new(0., 2.5),
            end: Point::new(100., 2.5),
            width: 5.,
        };
        assert!(in_material(&s.footprint(), &e));
        assert!(!in_material(&rect(8., 70.).try_into().unwrap(), &e));
        let parts = split(&s, [40., 0., 60., 5.]);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].end.x < 40. && parts[1].start.x > 60.);
    }
}
