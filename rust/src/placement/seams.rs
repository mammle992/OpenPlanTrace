//! Non-material assembly links for certified precast layouts. The layout
//! detector already proves the common family, laminate, two faces and caps.
//! Work in local axes and panel gauges, never drawing units or page scale.
use super::{WallReason, WallStatus, authored_panel};
use crate::model::{BodyEvidence, PageScan, Point, Shape, Wall};
use std::collections::{BTreeSet, HashMap};

pub(crate) struct Seam<'a> {
    pub(crate) walls: [&'a str; 2],
    pub(crate) ends: [Point; 2],
    pub(crate) corner: Option<Point>,
    pub(crate) sources: Vec<&'a str>,
}

#[derive(Clone, Copy)]
struct Tip {
    at: Point,
    out: Point,
    width: f64,
}

#[derive(Clone, Copy)]
struct Fit {
    // Free space between faces, divided by the mean stock thickness.
    gap: f64,
    corner: Option<Point>,
    center: Point,
}

const AXIS_EPS: f64 = 1e-6;
const STOCK_EPS: f64 = 0.002;
const MAX_SEAM: f64 = 0.10;
const WIDTH_SPREAD: f64 = 0.05;

fn fit(a: Tip, b: Tip) -> Option<Fit> {
    let gauge = (a.width + b.width) * 0.5;
    let eps = STOCK_EPS * gauge;
    let d = b.at - a.at;
    if (a.width - b.width).abs() > eps || d.norm() > gauge {
        return None;
    }
    let cross = a.out.cross(b.out);
    let dot = a.out.dot(b.out);
    let (clear, corner, center) = if cross.abs() <= AXIS_EPS && dot < 0. {
        if d.cross(a.out).abs() > eps {
            return None;
        }
        (d.dot(a.out), None, a.at + d * 0.5)
    } else if dot.abs() <= AXIS_EPS {
        // A return ends short of the through panel's face. Its *outside*
        // face must also align with the through panel's measured cap.
        let hub = a.at + a.out * (d.cross(b.out) / cross);
        let da = (hub - a.at).dot(a.out);
        let db = (hub - b.at).dot(b.out);
        let (butt, gap) = if (da + b.width * 0.5).abs() <= eps {
            (b, db - a.width * 0.5)
        } else if (db + a.width * 0.5).abs() <= eps {
            (a, da - b.width * 0.5)
        } else {
            return None;
        };
        (gap, Some(hub), butt.at + butt.out * (0.5 * gap))
    } else {
        return None;
    };
    let gap = clear / gauge;
    (gap > STOCK_EPS && gap <= MAX_SEAM).then_some(Fit {
        gap,
        corner,
        center,
    })
}

fn consistent(value: f64, nominal: f64) -> bool {
    (value - nominal).abs() <= WIDTH_SPREAD * nominal
}

/// Infer one repeated cut from independent straight pairs. Isolated outliers
/// never set the tolerance. Two incompatible recurring cuts veto inference.
fn nominal(mut gaps: Vec<f64>) -> Option<f64> {
    gaps.sort_by(f64::total_cmp);
    let mut modes = gaps
        .windows(3)
        .filter_map(|w| (consistent(w[0], w[1]) && consistent(w[2], w[1])).then_some(w[1]));
    let first = modes.next()?;
    let last = modes.next_back().unwrap_or(first);
    consistent(last, first).then_some((first + last) / 2.)
}

fn occupied(w: &Wall, at: Point, radius: f64) -> bool {
    // Conservatively test the entire cap neighborhood against other stock.
    let v = w.end - w.start;
    let d = at - w.start;
    let u = v.unit();
    let along = d.dot(u);
    let across = d.cross(u).abs();
    (along - along.clamp(0., v.norm())).hypot((across - w.thickness * 0.5).max(0.)) <= radius
}

fn infer<'a>(walls: &'a [Wall], levels: &[f64]) -> Vec<Seam<'a>> {
    let tips: Vec<_> = walls
        .iter()
        .flat_map(|w| {
            let dir = (w.end - w.start).unit();
            [
                Tip {
                    at: w.start,
                    out: dir * -1.,
                    width: w.thickness,
                },
                Tip {
                    at: w.end,
                    out: dir,
                    width: w.thickness,
                },
            ]
        })
        .collect();
    let mut candidates = Vec::new();
    let mut matches = vec![0; tips.len()];
    for (i, &a) in tips.iter().enumerate() {
        for (j, &b) in tips.iter().enumerate().skip(2 * (i / 2 + 1)) {
            if levels[i / 2] != levels[j / 2] {
                continue;
            }
            if let Some(pair) = fit(a, b) {
                matches[i] += 1;
                matches[j] += 1;
                candidates.push((i, j, pair));
            }
        }
    }
    // A tip with more than one potential mate cannot vote or be joined.
    candidates.retain(|&(i, j, pair)| {
        matches[i] == 1
            && matches[j] == 1
            && !walls.iter().enumerate().any(|(k, w)| {
                k != i / 2
                    && k != j / 2
                    && occupied(w, pair.center, 0.51 * tips[i].width.max(tips[j].width))
            })
    });
    // Independent levels may use different assembly details on the same
    // sheet. A lone pair cannot borrow votes from a better documented floor.
    let floor = |tip: usize| {
        let level = levels[tip / 2];
        if level == 0. { 0 } else { level.to_bits() }
    };
    let mut gaps = HashMap::<_, Vec<_>>::new();
    for &(i, _, f) in &candidates {
        if f.corner.is_none() {
            gaps.entry(floor(i)).or_default().push(f.gap);
        }
    }
    let cuts: HashMap<_, _> = gaps
        .into_iter()
        .filter_map(|(k, widths)| Some((k, nominal(widths)?)))
        .collect();
    candidates
        .into_iter()
        .filter(|(i, _, f)| {
            cuts.get(&floor(*i))
                .is_some_and(|&cut| consistent(f.gap, cut))
        })
        .map(|(i, j, f)| {
            let pair = [&walls[i / 2], &walls[j / 2]];
            Seam {
                walls: pair.map(|w| w.id.as_str()),
                ends: [tips[i].at, tips[j].at],
                corner: f.corner,
                sources: pair
                    .into_iter()
                    .flat_map(|w| w.source_ids.iter().map(String::as_str))
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            }
        })
        .collect()
}

pub(crate) fn contacts(page: &PageScan) -> Vec<Seam<'_>> {
    let Some(decisions) = &page.placement_decisions else {
        return vec![];
    };
    if !page.openings.is_empty()
        || !page.window_panes.is_empty()
        || !page.objects.is_empty()
        || !page.object_groups.is_empty()
        || page.walls.len() != decisions.len()
        || !(6..=128).contains(&page.walls.len())
    {
        return vec![];
    }
    let elevations: HashMap<_, _> = page
        .primitives
        .iter()
        .filter_map(|p| {
            let Shape::Text { value, .. } = &p.shape else {
                return None;
            };
            let text = value.trim();
            if !authored_panel::level(text) {
                return None;
            }
            let level = text.replace(',', ".").parse::<f64>().ok()?;
            level.is_finite().then_some((p.id.as_str(), level))
        })
        .collect();
    let mut levels = Vec::with_capacity(page.walls.len());
    for (w, d) in page.walls.iter().zip(decisions) {
        if d.status != WallStatus::Ready
            || d.reason != WallReason::SourceBoundedPrecastPanel
            || d.wall_id != w.id
            || d.support_source_ids != w.source_ids
            || d.placement_extent.is_some()
            || !d.opening_ids.is_empty()
            || w.curve.is_some()
            || w.body != BodyEvidence::ParallelFaces
            || !w.start.finite()
            || !w.end.finite()
            || !w.thickness.is_finite()
            || w.thickness <= 0.
            || w.start.distance(w.end) <= w.thickness
        {
            return vec![];
        }
        let mut signed = w
            .source_ids
            .iter()
            .filter_map(|k| elevations.get(k.as_str()));
        let (Some(&level), None) = (signed.next(), signed.next()) else {
            return vec![];
        };
        levels.push(level);
    }
    infer(&page.walls, &levels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Vec<Wall> {
        (0..6)
            .map(|i| {
                let x = f64::from(i) * 50.4;
                Wall {
                    id: format!("member-{i}"),
                    page: 1,
                    start: Point::new(x, 0.),
                    end: Point::new(x + 50., 0.),
                    body: BodyEvidence::ParallelFaces,
                    thickness: 10.,
                    curve: None,
                    source_ids: vec![format!("tag-{i}")],
                    requires_review: true,
                }
            })
            .collect()
    }

    #[test]
    fn joint_is_local_to_axes_not_page_direction_or_units() {
        let mut panels = row();
        panels[5].start = Point::new(246.6, 5.4);
        panels[5].end = Point::new(246.6, 70.);
        for scale in [0.01, 1., 37.] {
            for angle in [0_f64, 0.24, 1.39, 2.913, 4.17] {
                let (s, c) = angle.sin_cos();
                let rotate = |p: Point| {
                    Point::new(p.x * c - p.y * s, p.x * s + p.y * c) * scale + Point::new(45., -29.)
                };
                let mut changed = panels.clone();
                for (i, p) in changed.iter_mut().enumerate() {
                    p.start = rotate(p.start);
                    p.end = rotate(p.end);
                    if i % 2 == 0 {
                        std::mem::swap(&mut p.start, &mut p.end);
                    }
                    p.thickness *= scale;
                }
                let links = infer(&changed, &[0.; 6]);
                assert_eq!(links.len(), 5);
                assert!(
                    links[4]
                        .corner
                        .unwrap()
                        .distance(rotate(Point::new(246.6, 0.)))
                        < 1e-8
                );
            }
        }
    }

    #[test]
    fn one_mate_per_cap_and_no_obstructed_or_mismatched_links() {
        let mut levels = [0.; 6];
        levels[5] = 1.;
        assert_eq!(infer(&row(), &levels).len(), 4);
        levels[4] = 1.;
        assert_eq!(infer(&row(), &levels).len(), 3);
        levels[3] = 1.;
        assert!(infer(&row(), &levels).is_empty());
        for (offset, slip, width) in [
            (0., 0., 11.),
            (0., 0.1, 10.),
            (0.2, 0., 10.),
            (2., 0., 10.),
            (-0.5, 0., 10.),
        ] {
            let mut panels = row();
            panels[5].start.x += offset;
            panels[5].start.y += slip;
            panels[5].end.y += slip;
            panels[5].thickness = width;
            assert_eq!(infer(&panels, &[0.; 6]).len(), 4);
        }
        let mut panels = row();
        let mut other = panels[5].clone();
        other.id = "competitor".into();
        panels.push(other);
        assert_eq!(infer(&panels, &[0.; 7]).len(), 4);
        panels[6].start = Point::new(251.8, -30.);
        panels[6].end = Point::new(251.8, 30.);
        assert_eq!(infer(&panels, &[0.; 7]).len(), 4);
    }

    #[test]
    fn conflicting_repeats_or_too_few_straight_joints_must_abstain() {
        assert_eq!(nominal(vec![0.04, 0.04]), None);
        assert_eq!(nominal(vec![0.04, 0.04, 0.04, 0.08, 0.08, 0.08]), None);
        assert_eq!(nominal(vec![0.04, 0.04, 0.04, 0.08]), Some(0.04));
    }
}
