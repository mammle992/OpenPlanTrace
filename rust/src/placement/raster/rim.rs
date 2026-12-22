//! Bound legacy thresholded stock at measured interruptions. The two
//! longitudinal face runs can include an antialiased end cell, or a dark
//! transverse symbol. Do not turn that cell into a solid across a jamb.
use super::{BandIndex, WallDecision, WallReason, WallStatus, is_raster};
use crate::{
    input::raster::PdfRoute,
    model::{PageScan, Point, Shape, Wall},
    placement::PlacementExtent,
};

#[derive(Clone, Copy)]
struct Face<'a> {
    id: &'a str,
    a: Point,
    b: Point,
}

// Work in the outward frame of a single *original* endpoint. The support
// of the complete end plane matters at a skewed or stepped intersection.
fn inset<'a>(
    tip: Point,
    out: Point,
    radius: f64,
    px: f64,
    walls: &'a [Wall],
    faces: &[Face<'a>],
) -> Option<(f64, &'a str)> {
    let eps = px * 1e-5;
    if !tip.finite() || !out.finite() || !(radius > 0. && px > 0.) {
        return None;
    }
    let mut separated = None;
    for host in walls {
        let v = (host.end - host.start).unit();
        if out.dot(v).abs() > 0.012 {
            continue;
        }
        let t = (tip - host.start).dot(v);
        let length = host.start.distance(host.end);
        if t < -radius - eps || t > length + radius + eps {
            continue;
        }
        let side = out.cross(v);
        let distance = (host.start - tip).cross(v) * side.signum();
        let reach = host.thickness * 0.5 + radius * out.dot(v).abs();
        if distance.abs() <= reach + eps {
            // A true L or T contact has precedence over any distant rail.
            return None;
        }
        if t >= radius
            && t <= length - radius
            && distance > reach
            && distance - reach <= 2. * radius
        {
            separated = Some((0.5 * px, host.source_ids.first()?.as_str()));
        }
    }
    // Both axial faces must actually terminate here. A longer face
    // continuing through an intersection is not a free cap.
    let mut sides = [false; 2];
    let mut opposite = None;
    for face in faces {
        let a = face.a - tip;
        let b = face.b - tip;
        let offset = a.cross(out);
        if (offset.abs() - radius).abs() > px || (b.cross(out) - offset).abs() > px {
            continue;
        }
        let (lo, hi) = (a.dot(out).min(b.dot(out)), a.dot(out).max(b.dot(out)));
        if hi - lo < 4. * radius {
            continue;
        }
        if hi.abs() <= px {
            sides[usize::from(offset > 0.)] = true;
        } else if lo >= 4. * radius && lo <= 40. * radius {
            // Opposing dark rail across a broad cut. Allow the edge cell
            // and resampling on either side of the threshold. Limit the
            // uncertainty by the observed stock, even at low resolution.
            opposite = Some(((3. * px).min(radius / 7.), face.id));
        }
    }
    if sides != [true, true] {
        return None;
    }
    separated.or(opposite)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyEvidence;

    #[test]
    fn mirrored_jamb_and_stepped_return_preserve_contacts_and_cut() {
        for angle in [-0.08_f64, 0., 0.08] {
            for sign in [-1., 1.] {
                let origin = Point::new(110.123, 205.003);
                let axis = Point::new(angle.cos(), angle.sin()) * sign;
                let cross = Point::new(-axis.y, axis.x);
                let at = |s, t| origin + axis * s + cross * t;
                let faces = [
                    Face {
                        id: "left",
                        a: at(-72., -6.),
                        b: at(0., -6.),
                    },
                    Face {
                        id: "right",
                        a: at(0., 6.),
                        b: at(-72., 6.),
                    },
                    Face {
                        id: "return",
                        a: at(76., 6.),
                        b: at(123., 6.),
                    },
                ];
                let fit = |walls: &[Wall]| inset(origin, axis, 6., 0.2, walls, &faces).map(|s| s.0);
                // A single face at the jamb or an unopposed cap is insufficient.
                assert!(inset(origin, axis, 6., 0.2, &[], &faces[1..]).is_none());
                assert!(inset(origin, axis, 6., 0.2, &[], &faces[..2]).is_none());
                let trim = fit(&[]).unwrap();
                assert!((trim - 0.6).abs() < 1e-10 && 72. - trim > 71.);
                for skew in [-0.008, 0., 0.008] {
                    let host = |s, offset| Wall {
                        id: "cross".to_string(),
                        page: 1,
                        start: at(s - 40. * skew, offset - 40.),
                        end: at(s + 40. * skew, offset + 40.),
                        thickness: 16.,
                        body: BodyEvidence::ParallelFaces,
                        curve: None,
                        source_ids: vec!["other".into()],
                        requires_review: true,
                    };
                    // Face penetration, end return and a separated T.
                    assert_eq!(fit(&[host(8., 0.)]), None);
                    assert_eq!(fit(&[host(0., 40.)]), None);
                    assert_eq!(fit(&[host(10., 0.)]), Some(0.1));
                    assert!(fit(&[host(10., 50.)]).unwrap() > 0.5);
                }
            }
        }
    }
}

pub(crate) fn clip(page: &PageScan, ds: &mut [WallDecision]) {
    super::apertures::recover_return(page, ds);
    let Some(info) = page.pdf_input.as_ref() else {
        return;
    };
    if info.route != PdfRoute::Raster
        || !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || info.vector_primitive_count != 0
        || !page.objects.is_empty()
        || !page.openings.is_empty()
        || !(3..=64).contains(&ds.len())
        || ds.len() != page.walls.len()
        || !(ds.len()..=64).contains(&info.bands.len())
        || page.primitives.len() > 512
    {
        return;
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    if !px.is_finite() || px <= 0. {
        return;
    }
    let index = BandIndex::new(info);
    let mut paired = std::collections::HashSet::new();
    let mut gauge = f64::INFINITY;
    for (d, w) in ds.iter().zip(&page.walls) {
        if !is_raster(w)
            || d.wall_id != w.id
            || d.placement_extent.is_some()
            || !d.opening_ids.is_empty()
            || !matches!(
                (d.status, d.reason),
                (WallStatus::Ready, WallReason::ConnectedRasterMaterialFaces)
                    | (WallStatus::Review, WallReason::RasterFacesNeedReview)
            )
        {
            return;
        }
        let Some(b) = index.get(w) else {
            return;
        };
        if b.start != w.start
            || b.end != w.end
            || b.thickness != w.thickness
            || b.hatch.is_some()
            || b.width_pixels < 10.
            || b.dark_fraction < 0.95
            || b.mean_luma > 64.
            || b.boundary_coverage.iter().any(|&v| v < 0.9)
            || !w.thickness.is_finite()
            || w.thickness <= 0.
            || !w.start.finite()
            || !w.end.finite()
            || !(b
                .face_source_ids
                .iter()
                .all(|s| s.starts_with("raster:face:"))
                || (d.status == WallStatus::Review
                    && b.face_source_ids == ["raster:trace:return:1", "raster:trace:return:2"]))
        {
            return;
        }
        paired.insert(&b.face_source_ids);
        if d.status == WallStatus::Ready {
            gauge = gauge.min(w.thickness);
        }
    }
    // Raster extraction also measures narrow symbols too thin to become
    // wall observations. Their existence cannot invalidate real jambs,
    // but they must never supply a facing witness for a cut.
    if !gauge.is_finite() || paired.len() != ds.len() {
        return;
    }
    let mut excluded = std::collections::HashSet::new();
    for band in &info.bands {
        if !paired.contains(&band.face_source_ids) || band.thickness <= 0.2 * gauge {
            if band.thickness > 0.2 * gauge || band.hatch.is_some() {
                return;
            }
            excluded.extend(&band.face_source_ids);
        }
    }
    let faces: Vec<_> = page
        .primitives
        .iter()
        .filter_map(|p| {
            if let Shape::Line { start, end } = p.shape
                && p.id.starts_with("raster:face:")
                && !excluded.contains(&p.id)
            {
                return Some(Face {
                    id: &p.id,
                    a: start,
                    b: end,
                });
            }
            None
        })
        .collect();
    for (d, w) in ds.iter_mut().zip(&page.walls) {
        if d.status != WallStatus::Ready || w.start.distance(w.end) < 3. * w.thickness {
            continue;
        }
        let axis = (w.end - w.start).unit();
        let mut ids = w.source_ids.clone();
        let mut bound = |tip: Point, out: Point| {
            if let Some((delta, id)) = inset(tip, out, w.thickness * 0.5, px, &page.walls, &faces) {
                ids.push(id.to_owned());
                tip - out * delta
            } else {
                tip
            }
        };
        let start = bound(w.start, axis * (-1.));
        let end = bound(w.end, axis);
        if start == w.start && end == w.end {
            continue;
        }
        ids.sort();
        ids.dedup();
        d.reason = WallReason::SourceBoundedRasterRim;
        d.support_source_ids.clone_from(&ids);
        d.placement_extent = Some(PlacementExtent {
            start,
            end,
            thickness: Some(w.thickness),
            source_ids: ids,
        });
    }
}
