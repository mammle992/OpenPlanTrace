//! Nonmaterial contacts for the replayed raster network. The placement
//! pass owns the cuts. Never snap, lengthen or reassign a physical barrier.
use super::{PageScan, PdfRoute, WallReason, WallStatus, is_raster};
use crate::model::{Point, Wall};

/// The network rule proves every participating run together before any contact is allowed.
/// Late survey observations describe the same measured voids. They cannot
/// change the physical contact test or suppress a previously seated turn.
pub(crate) fn network_scale(page: &PageScan) -> Option<f64> {
    let (ds, info) = (page.placement_decisions.as_ref()?, page.pdf_input.as_ref()?);
    let valid = (6..=64).contains(&ds.len())
        && ds.len() == page.walls.len()
        && page.openings.iter().all(|o| {
            matches!(
                o.evidence,
                crate::model::OpeningEvidence::RasterSurveyWindow
                    | crate::model::OpeningEvidence::RasterSurveyDoor
            )
        })
        && matches!(info.route, PdfRoute::Raster | PdfRoute::Mixed)
        && info.allows_raster_recovery()
        && ds
            .iter()
            .zip(&page.walls)
            .all(|(d, w)| d.wall_id == w.id && is_raster(w) && w.source_ids.len() == 2)
        && verified_set(&page.walls, ds);
    if !valid || info.render_width == 0 || info.render_height == 0 {
        return None;
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    (px.is_finite() && px > 0.).then_some(px)
}

fn verified_set(walls: &[Wall], ds: &[crate::placement::WallDecision]) -> bool {
    let member = |d: &crate::placement::WallDecision| {
        d.status == WallStatus::Ready && d.reason == WallReason::SourceBoundedRasterNetwork
    };
    if ds.iter().all(member) {
        return true;
    }
    let mut omitted = Vec::new();
    let mut ids = crate::input::raster::FRAME_RAILS
        .map(str::to_owned)
        .to_vec();
    let mut selected = Vec::new();
    for (w, d) in walls.iter().zip(ds) {
        if member(d) {
            selected.push(d);
            ids.extend(w.source_ids.iter().cloned());
        } else if d.status == WallStatus::Review
            && d.reason == WallReason::RasterFacesNeedReview
            && d.placement_extent.is_none()
            && d.opening_ids.is_empty()
        {
            omitted.extend(w.source_ids.iter());
        } else {
            return false;
        }
    }
    // Earlier surveys included the sources of skipped inserts. Only the
    // newer disjoint-circuit pass can certify a separate support inventory.
    // Graph export also requires a placed solid at both ends of every link.
    ids.sort();
    ids.dedup();
    selected.len() >= 6
        && omitted.len() >= 8
        && ids.len() == 2 * selected.len() + 2
        && omitted.iter().all(|id| !ids.contains(id))
        && selected.iter().all(|d| d.support_source_ids == ids)
}

/// One stem must end at the measured face of a run that either crosses
/// the joint or ends at the stem axis. Compare distances in the wall's own
/// frame. At a skewed cut the nearest stem corner must touch the host plane:
/// the center of the cap is exactly half the stem gauge times |u·v| farther
/// out. There is no pixel or drafting tolerance on that physical contact.
fn seated(host: &Wall, stem: &Wall, px: f64) -> Option<Vec<Point>> {
    let u = (host.end - host.start).unit();
    let v = (stem.end - stem.start).unit();
    let sin = u.cross(v);
    if sin.abs() < 0.99 || u.dot(v).abs() > 0.012 {
        return None;
    }
    let t = (stem.start - host.start).cross(v) / sin;
    let at = host.start + u * t;
    let distances = [stem.start, stem.end].map(|p| (p - host.start).cross(u));
    let side = usize::from(distances[1].abs() < distances[0].abs());
    let reach = 0.5 * (host.thickness + stem.thickness * u.dot(v).abs());
    let eps = crate::placement::roundoff(host).max(crate::placement::roundoff(stem)) * 4.;
    if !at.finite()
        || distances[0] * distances[1] <= 0.
        || (distances[side].abs() - reach).abs() > eps
    {
        return None;
    }
    let toe = [stem.start, stem.end][side];
    let length = host.start.distance(host.end);
    let end_distance = t.min(length - t);
    // At a source-fitted L, allow at most one pixel of terminal sampling
    // error. This never changes the preceding exact normal contact test.
    let turn_limit = 0.15 * stem.thickness + (0.05 * stem.thickness).min(px);
    if end_distance.abs() <= turn_limit + eps {
        let tip = if t <= length * 0.5 {
            host.start
        } else {
            host.end
        };
        // When the tip is short, follow the two axes to their common hub.
        // Never double back over a cap or strand a tiny unconnected tail.
        if end_distance < -eps {
            return Some(vec![tip, at, toe]);
        }
        return Some(vec![tip, toe]);
    }
    (end_distance + eps >= 0.5 * stem.thickness).then(|| vec![at, toe])
}

pub(crate) fn network_turn(a: &Wall, b: &Wall, px: f64) -> Option<Vec<Point>> {
    match (seated(a, b, px), seated(b, a, px)) {
        (Some(path), None) => Some(path),
        (None, Some(mut path)) => {
            path.reverse();
            Some(path)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_closed_outline_cannot_lend_its_faces_to_an_outer_joint() {
        use crate::placement::WallDecision;
        let walls: Vec<_> = (0..10)
            .map(|i| {
                let mut w = run(Point::new(0., 0.), Point::new(100., 0.));
                w.source_ids = vec![format!("a{i}"), format!("b{i}")];
                w
            })
            .collect();
        let mut ids = crate::input::raster::FRAME_RAILS
            .map(str::to_owned)
            .to_vec();
        ids.extend(walls[..6].iter().flat_map(|w| w.source_ids.clone()));
        ids.sort();
        let mut ds: Vec<_> = (0..10)
            .map(|i| WallDecision {
                wall_id: String::new(),
                status: if i < 6 {
                    WallStatus::Ready
                } else {
                    WallStatus::Review
                },
                reason: if i < 6 {
                    WallReason::SourceBoundedRasterNetwork
                } else {
                    WallReason::RasterFacesNeedReview
                },
                component_id: String::new(),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![],
                support_source_ids: if i < 6 { ids.clone() } else { vec![] },
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            })
            .collect();
        assert!(verified_set(&walls, &ds));
        ds[0]
            .support_source_ids
            .push(walls[8].source_ids[0].clone());
        assert!(!verified_set(&walls, &ds));
        ds[0].support_source_ids.pop();
        ds[8].status = WallStatus::Ready;
        assert!(!verified_set(&walls, &ds));
    }

    fn run(start: Point, end: Point) -> Wall {
        Wall {
            id: "pixel-band:1:1".into(),
            page: 1,
            start,
            end,
            thickness: 10.,
            curve: None,
            body: crate::model::BodyEvidence::ParallelFaces,
            source_ids: vec![],
            requires_review: true,
        }
    }

    #[test]
    fn only_a_finite_face_seat_can_link_rotated_stems() {
        for angle in [0_f64, 0.39, 1.57, 3.91] {
            let p = |x, y| {
                Point::new(angle.cos(), angle.sin()) * x + Point::new(-angle.sin(), angle.cos()) * y
            };
            let host = run(p(1., 0.), p(201., 0.));
            let stem = run(p(0., 5.), p(0., 110.));
            let path = network_turn(&host, &stem, 0.5).unwrap();
            assert_eq!(path.len(), 3);
            assert_eq!(path[0], host.start);
            assert_eq!(path[2], stem.start);
            let mut reverse = network_turn(&stem, &host, 0.5).unwrap();
            reverse.reverse();
            assert_eq!(reverse, path);
            for floating in [
                run(p(202., 0.), p(231., 0.)),  // facing tips
                run(p(-3., 5.), p(-3., 110.)),  // missed turn
                run(p(60., 6.), p(60., 110.)),  // visible gap
                run(p(60., 1.), p(60., 110.)),  // untrimmed overlap
                run(p(60., -10.), p(60., 70.)), // through crossing
                run(p(60., 5.), p(70., 110.)),  // unrelated direction
            ] {
                assert!(network_turn(&host, &floating, 0.5).is_none());
            }
        }
    }

    #[test]
    fn corner_tip_has_a_one_pixel_and_one_fifth_gauge_limit() {
        let p = Point::new;
        let stem = run(p(0., 5.), p(0., 90.));
        let joins = |x, px| network_turn(&run(p(x, 0.), p(77., 0.)), &stem, px).is_some();
        assert!(joins(1.7, 0.2));
        assert!(!joins(1.701, 0.2));
        assert!(joins(2., 1.));
        assert!(!joins(2.001, 1.));
    }

    #[test]
    fn exact_skew_face_survives_json_and_rejects_subpixel_separation() {
        for x in [0., 81.] {
            for angle in [0_f64, 0.016, 1.59, -2.77] {
                let p = |x, y| {
                    Point::new(812., 217.)
                        + Point::new(angle.cos(), angle.sin()) * x
                        + Point::new(-angle.sin(), angle.cos()) * y
                };
                let host = run(p(1., 0.), p(201., 0.));
                let rise = (1.0_f64 - 0.004 * 0.004).sqrt() * 100.;
                for shift in [0., 0.000_001, -0.000_001] {
                    let y = 5. + 5. * 0.004 + shift;
                    let stem = run(p(x, y), p(x + 0.4, y + rise));
                    let replay = |wall: &Wall| -> Wall {
                        serde_json::from_slice(&serde_json::to_vec(wall).unwrap()).unwrap()
                    };
                    let path = network_turn(&replay(&host), &replay(&stem), 0.5);
                    if shift == 0. {
                        assert_eq!(path.unwrap().len(), if x == 0. { 3 } else { 2 });
                    } else {
                        assert!(path.is_none());
                    }
                }
            }
        }
    }
}
