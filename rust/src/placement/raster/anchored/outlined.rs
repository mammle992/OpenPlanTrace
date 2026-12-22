//! Follow the broken side of an already supported two-face raster wall.
//! Preserve the unobserved intervals, even very small ones.
use super::{Line, PageScan, PdfRoute, Rail, Shape, Wall, WallStatus};
use crate::model::BodyEvidence;

fn pieces<'a>(
    axis: Rail,
    t: f64,
    px: f64,
    [continuous, broken]: [Rail; 2],
    lines: &[Line<'a>],
    reversed: [bool; 2],
) -> Option<Vec<Line<'a>>> {
    let a = axis.in_frame(reversed);
    let u = continuous.in_frame(reversed);
    let b = broken.in_frame(reversed);
    let eps = 0.05 * px;
    if u.v != a.v
        || b.v != a.v
        || ((u.c - a.c).abs() - t * 0.5).abs() > eps
        || (b.c + u.c - 2. * a.c).abs() > eps
        || u.lo > a.lo + eps
        || b.lo > a.lo + eps
        || (b.hi - a.hi).abs() > 3. * px
        || !(3. * t..=6. * t).contains(&(u.hi - a.hi))
    {
        return None;
    }
    let mut parts = Vec::new();
    for &(id, r) in lines {
        if r.v != a.v {
            continue;
        }
        let r = r.in_frame(reversed);
        if r.hi <= a.hi || r.lo >= u.hi {
            continue;
        }
        // A frame rail continuing down the middle can indicate glazing.
        if (r.c - a.c).abs() < t * 0.25 && r.hi.min(u.hi) - r.lo.max(a.hi) > t * 2. {
            return None;
        }
        if (r.c - b.c).abs() <= eps && r.lo > a.hi {
            if r.len() < t || r.hi > u.hi || parts.len() == 3 {
                return None;
            }
            parts.push((id, r));
        }
    }
    parts.sort_unstable_by(|a, b| a.1.lo.total_cmp(&b.1.lo));
    let mut end = b.hi;
    for (_, p) in &parts {
        if p.lo <= end || p.lo - end > 0.5 * t {
            return None;
        }
        end = p.hi;
    }
    if parts.len() < 2 || u.hi - end > t * 0.3 {
        return None;
    }
    for (_, part) in &mut parts {
        *part = part.in_frame(reversed);
    }
    Some(parts)
}

// Observation uses lexical order. The band retains low/high cross-axis
// order, which reverses when a rotation reflects that axis.
fn same_faces(actual: &[String], measured: &[String; 2]) -> bool {
    let [a, b] = actual else {
        return false;
    };
    a != b && measured.contains(a) && measured.contains(b)
}

pub(crate) fn recover(page: &PageScan) -> Vec<(Wall, Vec<String>)> {
    let (Some(info), Some(ds)) = (&page.pdf_input, &page.placement_decisions) else {
        return vec![];
    };
    if info.route != PdfRoute::Raster
        || !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || page.walls.len() != ds.len()
        || ds.len() > 512
        || page.primitives.len() > 12_000
        || !page.objects.is_empty()
        || page
            .withheld_walls
            .iter()
            .flatten()
            .any(|w| w.furniture_outline.is_some())
    {
        return vec![];
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    let lines: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Line { start, end }
                if p.id.starts_with("raster:face:") && (start.x == end.x || start.y == end.y) =>
            {
                Some((p.id.as_str(), Rail::new(start, end)))
            }
            _ => None,
        })
        .collect();
    let mut result = Vec::new();
    for (w, d) in page.walls.iter().zip(ds) {
        if d.wall_id != w.id
            || d.status != WallStatus::Ready
            || !d.opening_ids.is_empty()
            || d.placement_extent.is_some()
            || w.body != BodyEvidence::ParallelFaces
            || w.curve.is_some()
            || (w.start.x != w.end.x && w.start.y != w.end.y)
            || !(8. * px..=24. * px).contains(&w.thickness)
        {
            continue;
        }
        let a = Rail::new(w.start, w.end);
        let [one, two] = w.source_ids.as_slice() else {
            continue;
        };
        if a.len() < 7. * w.thickness {
            continue;
        }
        let lookup = |s: &str| lines.iter().find(|(id, _)| *id == s).copied();
        let (Some(first), Some(second)) = (lookup(one), lookup(two)) else {
            continue;
        };
        for (u, b) in [(first, second), (second, first)] {
            for reversed in [[false; 2], [!a.v, a.v]] {
                let Some(chain) = pieces(a, w.thickness, px, [u.1, b.1], &lines, reversed) else {
                    continue;
                };
                let mut witnesses = w.source_ids.clone();
                witnesses.extend(chain.iter().map(|(id, _)| id.to_string()));
                for (id, part) in chain {
                    let mut section = w.clone();
                    section.start = a.point(part.lo);
                    section.end = a.point(part.hi);
                    section.source_ids = vec![u.0.to_string(), id.to_string()];
                    result.push((section, witnesses.clone()));
                }
            }
        }
    }
    // Texture can confirm both faces through a short extraction break.
    // Require independent ready material of the same construction scale.
    let Ok(strips) =
        crate::input::raster::outlined::verify(info, &page.primitives, [page.width, page.height])
    else {
        return result;
    };
    for q in strips {
        let b = &info.bands[q.first];
        let ready = |i| {
            let b: &crate::input::raster::RasterBand = &info.bands[i];
            page.walls.iter().zip(ds).any(|(w, d)| {
                w.id == d.wall_id
                    && d.status == WallStatus::Ready
                    && d.placement_extent.is_none()
                    && same_faces(&w.source_ids, &b.face_source_ids)
                    && w.curve.is_none()
                    && w.thickness == b.thickness
                    && w.start == b.start
                    && w.end == b.end
            })
        };
        if let Some(second) = q.second {
            if !ready(q.first) || !ready(second) {
                continue;
            }
        } else if !page.walls.iter().zip(ds).any(|(w, d)| {
            w.id == d.wall_id
                && d.status == WallStatus::Ready
                && w.curve.is_none()
                && w.source_ids.len() == 2
                && w.source_ids.iter().all(|s| s.starts_with("raster:face:"))
                && (w.thickness - b.thickness).abs() <= 0.25 * b.thickness
                && w.start.distance(w.end) >= 6. * w.thickness
                && !w.source_ids.iter().any(|s| q.ids.contains(s))
        }) {
            continue;
        }
        let wall = Wall {
            id: String::new(),
            page: page.page_number,
            start: q.start,
            end: q.end,
            thickness: b.thickness,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: q.ids.clone(),
            requires_review: true,
        };
        result.push((wall, q.ids));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotated_band_must_match_both_distinct_faces() {
        let ids = ["a".to_string(), "b".to_string()];
        let swapped = ["b".to_string(), "a".to_string()];
        assert!(same_faces(&ids, &ids));
        assert!(same_faces(&ids, &swapped));
        assert!(!same_faces(&ids[0..1], &swapped));
        assert!(!same_faces(&["a".into(), "a".into()], &swapped));
        assert!(!same_faces(&["a".into(), "c".into()], &swapped));
    }
    #[test]
    fn both_faces_required_and_breaks_stay_empty() {
        for v in [false, true] {
            for rev in [[false; 2], [!v, v]] {
                let line = |c, lo, hi| Rail { v, c, lo, hi }.in_frame(rev);
                let axis = line(5., 0., 90.);
                let base = [line(0., 0., 134.), line(10., 0., 91.)];
                let parts = [("x", line(10., 94., 111.)), ("y", line(10., 114., 132.))];
                let run = |lines: &[Line<'_>]| {
                    pieces(axis, 10., 1., base, lines, rev).map(|p| {
                        p.into_iter()
                            .map(|(_, r)| {
                                let r = r.in_frame(rev);
                                (r.lo, r.hi)
                            })
                            .collect::<Vec<_>>()
                    })
                };
                assert_eq!(run(&parts), Some(vec![(94., 111.), (114., 132.)]));
                assert!(run(&parts[..1]).is_none());
                assert!(run(&[parts[0], ("out", line(10., 118., 132.))]).is_none());
                assert!(run(&[parts[0], ("short", line(10., 114., 128.))]).is_none());
                assert!(run(&[parts[0], ("off", line(11., 114., 132.))]).is_none());
                assert!(run(&[parts[0], parts[1], ("glazing", line(5., 95., 130.))]).is_none());
            }
        }
    }
}
