//! A plain white partition falls below the filled-band threshold. Permit
//! the intersection of two long continuous faces only when its return
//! construction is independently legible. Do not interpolate missing ink.
use super::*;
#[cfg(test)]
mod tests;

type Row = (Wall, Vec<String>);
type Edges<'a> = [Line<'a>; 2];

fn vertical(a: Rail, b: Rail) -> bool {
    a.v != b.v
}
fn body(p: Edges<'_>) -> Rail {
    let [(_, a), (_, b)] = p;
    Rail {
        v: a.v,
        c: (a.c + b.c) * 0.5,
        lo: a.lo.max(b.lo),
        hi: a.hi.min(b.hi),
    }
}
fn row(page: u32, p: Edges<'_>, r: Rail, proof: Vec<&str>) -> Row {
    let mut ids = p.map(|(id, _)| id.to_owned()).to_vec();
    ids.sort();
    let mut support = ids.clone();
    support.extend(proof.into_iter().map(String::from));
    support.sort();
    support.dedup();
    (
        Wall {
            id: String::new(),
            page,
            start: r.point(r.lo),
            end: r.point(r.hi),
            curve: None,
            source_ids: ids,
            thickness: p[1].1.c - p[0].1.c,
            body: crate::model::BodyEvidence::ParallelFaces,
            requires_review: true,
        },
        support,
    )
}

// Window mullions can also have a frame on three sides. A continuous
// stile immediately beside either face is evidence against a divider.
fn tee<'a>(p: Edges<'a>, lines: &[Line<'a>], px: f64) -> Option<(Rail, Vec<&'a str>)> {
    let [(_, a), (_, b)] = p;
    let mut r = body(p);
    let t = b.c - a.c;
    if lines.iter().any(|(_, s)| {
        s.v == r.v
            && (0.8 * t..1.5 * t).contains(&(s.c - r.c).abs())
            && s.hi.min(r.hi) - s.lo.max(r.lo) > 0.55 * r.len()
    }) {
        return None;
    }
    for (sign, tip) in [(-1., r.lo), (1., r.hi)] {
        let mut ids = vec![];
        let mut station = tip;
        let mut ok = true;
        for (edge, side) in [(a, -1.), (b, 1.)] {
            let end = if sign > 0. { edge.hi } else { edge.lo };
            let Some(&(id, s)) = lines.iter().find(|(_, s)| {
                vertical(*s, r)
                    && s.len() > 3. * t
                    && (s.c - end).abs() < 0.3 * t
                    && ((if side < 0. { s.hi } else { s.lo }) - edge.c).abs() <= 2. * px
            }) else {
                ok = false;
                break;
            };
            if (s.c - tip).abs() > 0.4 * t {
                ok = false;
                break;
            }
            ids.push(id);
            station = s.c;
        }
        if !ok {
            continue;
        }
        let &(outer, _) = lines.iter().find(|(_, s)| {
            vertical(*s, r)
                && s.lo < r.c - 3. * t
                && s.hi > r.c + 3. * t
                && (0.8 * t..1.5 * t).contains(&((s.c - station) * sign))
        })?;
        let far = if sign > 0. { r.lo } else { r.hi };
        let &(branch, _) = lines.iter().find(|(_, s)| {
            vertical(*s, r)
                && (s.c - far).abs() < 0.3 * t
                && ((s.lo - b.c).abs().min((s.hi - a.c).abs()) <= 2. * px)
                && s.len() >= 5. * t
        })?;
        ids.extend([outer, branch]);
        r.lo += 2. * px;
        r.hi -= 2. * px;
        return Some((r, ids));
    }
    None
}

// A face can be split by dimension ink. Require a substantial overlap
// of aligned fragments, both terminating on the same perpendicular wall.
fn split<'a>(p: Edges<'a>, lines: &[Line<'a>], px: f64) -> Option<(Rail, Vec<&'a str>)> {
    let t = p[1].1.c - p[0].1.c;
    let mut r = body(p);
    if r.len() < 16. * t {
        return None;
    }
    for [(_, long), (_, short)] in [p, [p[1], p[0]]] {
        for sign in [-1., 1.] {
            let tip = |s: Rail| if sign > 0. { s.hi } else { s.lo };
            let stop = tip(long);
            if (stop - tip(short)) * sign < 4. * t {
                continue;
            }
            let &(id, ext) = lines.iter().find(|(_, s)| {
                s.v == r.v
                    && (s.c - short.c).abs() <= 2.1 * px
                    && s.hi.min(short.hi) - s.lo.max(short.lo) >= 4. * t
                    && (tip(*s) - stop).abs() <= px
            })?;
            let mut ids = vec![id];
            for (edge, other) in [(long, ext), (ext, long)] {
                let &(id, _) = lines.iter().find(|(_, s)| {
                    vertical(*s, r)
                        && (s.c - stop).abs() <= 2. * px
                        && ((if edge.c < other.c { s.hi } else { s.lo }) - edge.c).abs() <= 2.1 * px
                        && s.len() >= 3. * t
                })?;
                ids.push(id);
            }
            // At the far end, an overlapping jamb or leaf pen on each face.
            let far = if sign > 0. { r.lo } else { r.hi };
            for edge in [long, short] {
                let &(id, _) = lines.iter().find(|(id, s)| {
                    s.v == r.v
                        && p.iter().all(|q| q.0 != *id)
                        && (s.c - edge.c).abs() < t * 0.3
                        && (s.c - edge.c).abs() >= 0.5 * px
                        && s.spans(far, 0.)
                        && (s.lo - far).abs().min((s.hi - far).abs()) < 2. * t
                        && s.len() >= 2. * t
                })?;
                ids.push(id);
            }
            if sign > 0. {
                r.lo += 3. * t;
            } else {
                r.hi -= 3. * t;
            }
            return Some((r, ids));
        }
    }
    None
}

// Exterior corner with independent inner and outer strokes, and
// a second measured wall band along the return beyond the joint.
fn corner<'a>(
    p: Edges<'a>,
    lines: &[Line<'a>],
    px: f64,
    info: &'a crate::input::raster::PdfInput,
) -> Option<(Rail, Vec<&'a str>)> {
    let mut r = body(p);
    let t = p[1].1.c - p[0].1.c;
    for [(_, inside), (_, outside)] in [p, [p[1], p[0]]] {
        let orient = (inside.c - outside.c).signum();
        let start = |s: Rail| if orient > 0. { s.lo } else { s.hi };
        for sign in [-1., 1.] {
            let tip = |s: Rail| if sign > 0. { s.hi } else { s.lo };
            let end = tip(inside);
            if !(0.65 * t..1.1 * t).contains(&((tip(outside) - end) * sign)) {
                continue;
            }
            let Some(&(id, inner)) = lines.iter().find(|(_, s)| {
                vertical(*s, r)
                    && (start(*s) - inside.c).abs() <= px * 1.5
                    && (s.c - end).abs() <= t * 0.4
                    && s.len() >= 8. * t
            }) else {
                continue;
            };
            let band = info.bands.iter().find(|b| {
                let q = Rail::new(b.start, b.end);
                q.v != r.v
                    && b.face_source_ids.iter().any(|x| x == id)
                    && (q.c - inner.c) * sign > 0.
                    && (0.8 * t..1.4 * t).contains(&b.thickness)
                    && ((start(q) - inside.c) * orient).abs() < 6.5 * t
                    && b.boundary_coverage.iter().all(|h| *h >= 0.98)
                    && b.dark_fraction > 0.55
            })?;
            let &(far, other) = lines.iter().find(|(_, s)| {
                s.v == r.v
                    && s.len() > 2. * r.len()
                    && (s.c - inside.c) * orient > 0.
                    && (s.c - inside.c).abs() < 0.3 * t
                    && s.hi.min(r.hi) - s.lo.max(r.lo) > 0.7 * r.len()
            })?;
            let far_end = if sign > 0. { other.lo } else { other.hi };
            let &(cross, _) = lines.iter().find(|(_, s)| {
                vertical(*s, r)
                    && (s.c - far_end).abs() <= px * 1.5
                    && (start(*s) - other.c).abs() <= 2.1 * px
                    && s.len() > 4. * t
            })?;
            if sign > 0. {
                r.hi = r.hi.min(inner.c) - px;
            } else {
                r.lo = r.lo.max(inner.c) + px;
            }
            let mut ids = vec![far, cross];
            ids.extend(band.face_source_ids.iter().map(String::as_str));
            return Some((r, ids));
        }
    }
    None
}

// A filled elbow is identified independently by two measured bands,
// matching corners on both rails and backing beyond each free end. Leave
// clearance for a jamb or window at each end.
fn elbow<'a>(
    p: Edges<'a>,
    a: &crate::input::raster::RasterBand,
    q: Edges<'a>,
    b: &crate::input::raster::RasterBand,
    px: f64,
) -> Option<[Rail; 2]> {
    let first = Rail::new(a.start, a.end);
    let second = Rail::new(b.start, b.end);
    let t = a.thickness;
    if first.v == second.v
        || first.len() < 8. * t
        || second.len() < 4.5 * t
        || (a.thickness - b.thickness).abs() > 2.1 * px
        || (a.dark_fraction - b.dark_fraction).abs() > 0.08
    {
        return None;
    }
    let mut result = [first, second];
    for (i, (r, cross, rails, width)) in [
        (first, second, p, b.thickness),
        (second, first, q, a.thickness),
    ]
    .into_iter()
    .enumerate()
    {
        let d = if cross.c > (r.lo + r.hi) * 0.5 {
            1.
        } else {
            -1.
        };
        let side = if r.c > (cross.lo + cross.hi) * 0.5 {
            1.
        } else {
            -1.
        };
        let inner = rails[usize::from(side < 0.)].1;
        let outer = rails[usize::from(side > 0.)].1;
        let tip = |s: Rail| if d > 0. { s.hi } else { s.lo };
        let rear = |s: Rail| if d > 0. { s.lo } else { s.hi };
        if (tip(inner) - cross.c + 0.5 * width * d).abs() > 3. * px
            || (tip(outer) - cross.c - 0.5 * width * d).abs() > 3. * px
            || (rear(inner) - rear(outer)) * d < t
            || (rear(r) - rear(inner)).abs() > px
        {
            return None;
        }
        let end = cross.c - 0.5 * d * width;
        if d > 0. {
            result[i].hi = r.hi.min(end);
            result[i].lo += 0.6 * t;
        } else {
            result[i].lo = r.lo.max(end);
            result[i].hi -= 0.6 * t;
        }
    }
    Some(result)
}

fn filled(page: u32, info: &crate::input::raster::PdfInput, lines: &[Line<'_>]) -> Vec<Row> {
    let exact = |id: &str| lines.iter().copied().find(|(name, _)| *name == id);
    let dense = info
        .bands
        .iter()
        .filter_map(|b| {
            if !(12. ..=24.).contains(&b.width_pixels)
                || b.start.distance(b.end) < 4.5 * b.thickness
                || b.boundary_coverage.iter().any(|&x| x < 0.99)
                || !(0.35..=0.55).contains(&b.dark_fraction)
            {
                return None;
            }
            let mut p = [exact(&b.face_source_ids[0])?, exact(&b.face_source_ids[1])?];
            if p[0].1.c > p[1].1.c {
                p.swap(0, 1);
            }
            Some((p, b))
        })
        .collect::<Vec<_>>();
    let px = info
        .bands
        .iter()
        .find(|b| b.width_pixels >= 12.)
        .map(|b| b.thickness / b.width_pixels)
        .unwrap_or(0.);
    if dense.len() > 64 {
        return vec![];
    }
    let mut out = vec![];
    for &(p, a) in &dense {
        for &(q, b) in &dense {
            if let Some([r, s]) = elbow(p, a, q, b, px) {
                out.push(row(page, p, r, q.map(|x| x.0).to_vec()));
                out.push(row(page, q, s, p.map(|x| x.0).to_vec()));
            }
        }
    }
    out
}

pub(crate) fn thin_stock(page: &PageScan) -> Vec<Row> {
    let Some(info) = &page.pdf_input else {
        return vec![];
    };
    if info.route != PdfRoute::Raster
        || !info.allows_raster_recovery()
        || info.render_width == 0
        || info.render_height == 0
        || page.primitives.len() > 6000
        || info.bands.len() > 400
        || !page.objects.is_empty()
        || page
            .withheld_walls
            .iter()
            .flatten()
            .any(|w| w.furniture_outline.is_some())
    {
        return vec![];
    }
    // This entry point runs only when the previous revision found no
    // stock. Repeat its asymmetric bay proof in the opposite direction.
    if let Some(initial) = page.placement_decisions.as_deref() {
        let mut decisions = initial.to_vec();
        select_oriented(page, &mut decisions, true);
        let restored: Vec<_> = page
            .walls
            .iter()
            .zip(decisions)
            .filter_map(|(wall, d)| {
                if d.status != WallStatus::Ready
                    || d.reason != WallReason::SourceBoundedRasterAnchors
                {
                    return None;
                }
                let mut result = wall.clone();
                let extent = d.placement_extent?;
                result.start = extent.start;
                result.end = extent.end;
                result.thickness = extent.thickness?;
                Some((result, d.support_source_ids))
            })
            .collect();
        if !restored.is_empty() {
            return restored;
        }
    }
    let px = (page.width / info.render_width as f64).max(page.height / info.render_height as f64);
    let lines = page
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
        .collect::<Vec<_>>();
    let mut out = filled(page.page_number, info, &lines);
    let mut long = lines
        .iter()
        .copied()
        .filter(|x| x.1.len() > 65. * px)
        .collect::<Vec<_>>();
    long.sort_unstable_by(|a, b| a.1.c.total_cmp(&b.1.c).then(a.0.cmp(b.0)));
    let mut count = 0;
    for (i, &a) in long.iter().enumerate() {
        for &b in &long[i + 1..] {
            let t = b.1.c - a.1.c;
            if t > 12.25 * px {
                break;
            }
            if a.1.v != b.1.v || t < 8. * px {
                continue;
            }
            let p = [a, b];
            let r = body(p);
            if r.len() < 10. * t {
                continue;
            }
            count += 1;
            if count > 128 {
                return vec![];
            }
            // Dense central glazing tracks, regular siding and section grids
            // invalidate a thin partition regardless of its junctions.
            if lines.iter().any(|(_, s)| {
                s.v == r.v
                    && (s.c - r.c).abs() < 0.32 * t
                    && s.hi.min(r.hi) - s.lo.max(r.lo) > 0.25 * r.len()
            }) {
                continue;
            }
            let Some((axis, source)) = tee(p, &lines, px)
                .or_else(|| split(p, &lines, px))
                .or_else(|| corner(p, &lines, px, info))
            else {
                continue;
            };
            out.push(row(page.page_number, p, axis, source));
        }
    }
    out
}
