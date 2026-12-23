//! Proposals are geometry-only. Keep a finite section only when its own
//! dark paint event survives later fills, white strokes and unknown masks.
//! This does not grant opacity or placement to a whole Form or contour.
use super::*;
use crate::placement::recovery::{framed_profiles::proposed, junctions};

const LIMIT: usize = 512;

// The bounding box of a U-shaped wall also contains open rooms. A mark
// entirely in one of those rooms cannot hide any part of the contour.
fn mask_reaches(shape: &Shape, b: [f64; 4]) -> bool {
    let pad = 1e-7;
    let r = [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad];
    match shape {
        Shape::Polyline { points, filled, .. } => {
            (*filled && crate::model::inside(Point::new(r[0], r[1]), points))
                || crate::model::segment_iter(shape).any(|(a, b)| touches_segment(a, b, r))
        }
        Shape::Arc { center, radius, .. } => {
            // Annulus rejection, conservative even when the arc wraps.
            let near = Point::new(center.x.clamp(r[0], r[2]), center.y.clamp(r[1], r[3]));
            let far = Point::new(
                (center.x - r[0]).abs().max((center.x - r[2]).abs()),
                (center.y - r[1]).abs().max((center.y - r[3]).abs()),
            );
            near.distance(*center) <= *radius && far.norm() >= *radius
        }
        _ => true,
    }
}

// A single compact knockout can interrupt an inscribed wall section
// without touching the profile ends used to observe an opening. Require
// intact margins on both faces and a full wall depth at each end. The
// section itself stays out of the visible material inventory.
fn interior_mask(section: &VisibleStroke, bounds: [f64; 4]) -> bool {
    let [x, y, u, v] = bounds;
    let t = section.width;
    if !(x < u && y < v && (u - x).max(v - y) <= t * 0.5) {
        return false;
    }
    let span = section.end - section.start;
    let axis = span.unit();
    let length = span.norm();
    [
        Point::new(x, y),
        Point::new(x, v),
        Point::new(u, y),
        Point::new(u, v),
    ]
    .into_iter()
    .all(|p| {
        let d = p - section.start;
        let station = d.dot(axis);
        station > t && station < length - t && d.cross(axis).abs() < 0.4 * t
    })
}

// A small opaque black arrow across a dark leaf cannot erase that leaf.
// Never use a mark as a frame, pier or door. Only exempt single, compact
// concave arrowheads, not rectangles, unknown blends or covering panels.
fn arrow(e: &Event) -> bool {
    let [p] = e.paths.as_slice() else {
        return false;
    };
    let q = match p.as_slice() {
        [a, b, c, d] => [*a, *b, *c, *d],
        [a, b, c, d, x] if a == x => [*a, *b, *c, *d],
        _ => return false,
    };
    (0..4).any(|i| {
        let [a, b, c, d] = std::array::from_fn(|k| q[(i + k) % 4]);
        let u = d - (a + c) * 0.5;
        let v = b - (a + c) * 0.5;
        let width = a.distance(c);
        width > 1e-7
            && (1.1 * width..=5. * width).contains(&u.norm())
            && (0.1..=0.65).contains(&(v.dot(u) / u.dot(u)))
            && v.cross(u).abs() < 0.025 * width * u.norm()
            && (c - a).dot(u).abs() < 0.05 * width * u.norm()
    })
}

fn sections(page: &PageScan) -> Vec<(VisibleStroke, Vec<String>)> {
    let mut rows = proposed(page);
    let extra = crate::placement::recovery::short_profiles::proposed(page, &rows);
    if rows.len() + extra.len() <= LIMIT {
        rows.extend(extra);
    }
    if rows.len() > LIMIT {
        return vec![];
    }
    rows.into_iter()
        .map(|(w, proof)| {
            (
                VisibleStroke {
                    source_id: w.source_ids[0].clone(),
                    start: w.start,
                    end: w.end,
                    width: w.thickness,
                },
                proof,
            )
        })
        .collect()
}

impl PaintHistory {
    pub(crate) fn note_profile_arrow(&mut self, first: usize) {
        if self.events.len() == first + 1
            && self.profile_arrows.len() < 4096
            && arrow(&self.events[first])
        {
            self.profile_arrows.push(self.events[first].order);
        }
    }
    pub(crate) fn note_profile_inset(&mut self, order: u64) {
        if self.profile_insets.len() < 4096 {
            self.profile_insets.push(order);
        }
    }
    pub(crate) fn note_profile_hairline(&mut self, order: u64, bounds: [f64; 4]) {
        if self.profile_hairlines.len() <= 4096 {
            self.profile_hairlines.push((order, bounds));
        }
    }
    pub(crate) fn note_profile_cover(&mut self, first: usize) {
        if first < self.events.len() && self.profile_covers.len() <= 4096 {
            self.profile_covers.push((first, self.events.len()));
        }
    }
    pub(crate) fn note_profile_pen(&mut self, order: u64) {
        // Framed profile recovery has a 4096-primitive limit. Exhaustion
        // withholds optional evidence, never discards an erasure.
        if self.profile_pens.len() < 4096 {
            self.profile_pens.push(order);
        }
    }

    pub(crate) fn note_profile(&mut self, order: u64) {
        if self.profile_orders.len() <= LIMIT {
            self.profile_orders.push(order);
        }
    }

    pub(crate) fn measure_profiles(&mut self, page: &PageScan) {
        if self.exhausted
            || !(3..=LIMIT).contains(&self.profile_orders.len())
            || self.profile_covers.len() > 4096
            || self.local_covers.len() > 4096
            || self.profile_hairlines.len() > 4096
        {
            return;
        }
        let mut work = 2_000_000;
        let mut accepted = vec![];
        let mut covered_sections = vec![];
        let rows = sections(page);
        if rows.is_empty() {
            return;
        }
        let shapes: HashMap<_, _> = page
            .primitives
            .iter()
            .map(|p| (p.id.as_str(), &p.shape))
            .collect();
        let mut verified = HashMap::new();
        for (section, proof) in rows {
            let Some(order) = pdf_source_order(&section.source_id, page.page_number) else {
                return;
            };
            let mut supported = true;
            for id in proof {
                if let Some(valid) = verified.get(&id) {
                    supported &= *valid;
                    continue;
                }
                let Some(&shape) = shapes.get(id.as_str()) else {
                    return;
                };
                let Some(at) = pdf_source_order(&id, page.page_number) else {
                    return;
                };
                let Ok(valid) = self.supported(shape, at, &mut work) else {
                    return;
                };
                verified.insert(id, valid);
                supported &= valid;
            }
            if !supported || self.profile_orders.binary_search(&order).is_err() {
                continue;
            }
            match self.uncovered(&section, order, &mut work) {
                Ok(true) => accepted.push(section),
                Ok(false) => covered_sections.push(section),
                Err(()) => return,
            }
        }
        self.profile_sections = accepted;
        if !self.profile_sections.is_empty() {
            self.profile_junctions =
                Some(self.visible_junctions(page, &mut work).unwrap_or_default());
            self.measure_symbols(page, &covered_sections);
        }
    }

    // Only issue receipts for the symbol's own paint, never by proximity to
    // an accepted wall. Use finite hairline bounds instead of a whole Form.
    fn measure_symbols(&mut self, page: &PageScan, covered_sections: &[VisibleStroke]) {
        let count = self
            .profile_covers
            .iter()
            .map(|&(lo, hi)| hi - lo)
            .sum::<usize>()
            + self.local_covers.len()
            + self.profile_hairlines.len();
        if page.primitives.len() > 4096 || page.primitives.len().saturating_mul(count) > 8_000_000 {
            return;
        }
        let mut work = 4_000_000usize;
        let mut mask_work = 500_000usize;
        for p in &page.primitives {
            let Some(order) = pdf_source_order(&p.id, page.page_number) else {
                continue;
            };
            let fill = matches!(p.shape, Shape::Polyline { filled: true, .. });
            if !profile_shape(&p.shape, fill)
                || (if fill {
                    &self.profile_orders
                } else {
                    &self.profile_pens
                })
                .binary_search(&order)
                .is_err()
            {
                continue;
            }
            let Some(b) = crate::semantics::bounds(&p.shape) else {
                continue;
            };
            let r = [
                b.min.x - 1e-7,
                b.min.y - 1e-7,
                b.max.x + 1e-7,
                b.max.y + 1e-7,
            ];
            let mut interior_seen = false;
            let mut covered = |later: u64, bounds, paint_event: bool| {
                if later <= order
                    || !overlaps(r, bounds)
                    || self.profile_pens.binary_search(&later).is_ok()
                    || self.profile_insets.binary_search(&later).is_ok()
                    || self.profile_orders.binary_search(&later).is_ok()
                {
                    return false;
                }
                let cost = match &p.shape {
                    Shape::Polyline { points, .. } => 2 * points.len(),
                    _ => 1,
                };
                if spend(&mut work, cost).is_err() {
                    return true;
                }
                if !mask_reaches(&p.shape, bounds) {
                    return false;
                }
                // Only the opening detector consumes profile_fill_ids. Never
                // exempt frame strokes, multiple masks, edge contact or a
                // contour without independently surviving wall material.
                if fill
                    && paint_event
                    && !interior_seen
                    && !covered_sections.is_empty()
                    && spend(
                        &mut mask_work,
                        cost + self.profile_sections.len() + covered_sections.len(),
                    )
                    .is_ok()
                    && self.profile_sections.iter().any(|s| s.source_id == p.id)
                    && covered_sections
                        .iter()
                        .any(|s| s.source_id == p.id && interior_mask(s, bounds))
                    && !crate::model::segment_iter(&p.shape)
                        .any(|(a, b)| touches_segment(a, b, bounds))
                {
                    interior_seen = true;
                    return false;
                }
                true
            };
            if self
                .profile_covers
                .iter()
                .flat_map(|&(lo, hi)| &self.events[lo..hi])
                .any(|e| {
                    covered(e.order, e.bounds, true)
                        && (fill || self.profile_arrows.binary_search(&e.order).is_err())
                })
                || self
                    .local_covers
                    .iter()
                    .chain(&self.profile_hairlines)
                    .any(|&(later, bounds)| covered(later, bounds, false))
            {
                continue;
            }
            if fill {
                self.profile_fill_ids.push(p.id.clone())
            } else {
                self.profile_symbol_ids.push(p.id.clone())
            }
        }
        for list in [&mut self.profile_fill_ids, &mut self.profile_symbol_ids] {
            list.sort_unstable();
            list.dedup();
        }
    }

    fn visible_junctions(
        &self,
        page: &PageScan,
        work: &mut usize,
    ) -> Result<Vec<VisibleStroke>, ()> {
        let mut visible = Vec::new();
        for joint in junctions::candidates(page, &self.profile_sections) {
            let order = pdf_source_order(&joint.cell.source_id, page.page_number).ok_or(())?;
            if self.uncovered_region(&joint.cell, order, work, true)? {
                visible.push(joint.cell);
            }
        }
        Ok(visible)
    }

    fn supported(&self, shape: &Shape, order: u64, work: &mut usize) -> Result<bool, ()> {
        // Geometry still describes a line under Screen blending or low
        // opacity. Only use a frame, leaf or swing whose own stroke passed
        // the paint checks, even if nothing was painted over it afterwards.
        if !matches!(shape, Shape::Polyline { filled: true, .. })
            && self.profile_pens.binary_search(&order).is_err()
        {
            return Ok(false);
        }
        match shape {
            Shape::Polyline { filled: true, .. } => {
                Ok(self.profile_orders.binary_search(&order).is_ok())
            }
            Shape::Line { start, end } => {
                // Profiles meet the frame at the two posts. Test the run
                // within each stroke, excluding its boundary contacts.
                let a = *start + (*end - *start) * 0.1;
                let b = *end + (*start - *end) * 0.1;
                spend(work, self.events.len())?;
                for e in self
                    .profile_covers
                    .iter()
                    .flat_map(|&(lo, hi)| &self.events[lo..hi])
                {
                    if e.order > order
                        && self.profile_pens.binary_search(&e.order).is_err()
                        && touches_segment(a, b, e.bounds)
                        && edge_event_hits(a, b, e, work)?
                    {
                        return Ok(false);
                    }
                }
                spend(work, self.local_covers.len() + self.profile_hairlines.len())?;
                Ok(
                    !self.local_covers.iter().chain(&self.profile_hairlines).any(
                        |&(later, bounds)| {
                            later > order
                                && self.profile_pens.binary_search(&later).is_err()
                                && touches_segment(a, b, bounds)
                        },
                    ),
                )
            }
            Shape::Polyline { filled: false, .. } | Shape::Arc { .. } => Ok(true),
            _ => Ok(false),
        }
    }

    fn uncovered(&self, section: &VisibleStroke, order: u64, work: &mut usize) -> Result<bool, ()> {
        self.uncovered_region(section, order, work, false)
    }

    fn uncovered_region(
        &self,
        section: &VisibleStroke,
        order: u64,
        work: &mut usize,
        junction: bool,
    ) -> Result<bool, ()> {
        let rect = section.footprint();
        let bounds = bbox(&rect).ok_or(())?;
        let mut anchor = false;
        // A zero-width PDF hairline, or a blended stroke without a
        // general cover event, may still cross the actual solid.
        spend(work, self.local_covers.len() + self.profile_hairlines.len())?;
        if self
            .local_covers
            .iter()
            .chain(&self.profile_hairlines)
            .any(|&(later, b)| {
                later > order
                    && overlaps(bounds, b)
                    && self.profile_pens.binary_search(&later).is_err()
            })
        {
            return Ok(false);
        }
        spend(work, self.events.len())?;
        for e in &self.events {
            if e.order < order || !overlaps(bounds, e.bounds) {
                continue;
            }
            if e.order == order {
                if anchor || e.paths.len() != 1 || !event_hits(&rect, e, work)? {
                    return Ok(false);
                }
                anchor = true;
            } else if self.profile_pens.binary_search(&e.order).is_err()
                && !(junction
                    && self.profile_insets.binary_search(&e.order).is_ok()
                    && matches!(e.paths.as_slice(),[path] if path.iter().all(|p|
                        p.x>bounds[0] && p.y>bounds[1] && p.x<bounds[2] && p.y<bounds[3])))
                && event_hits(&rect, e, work)?
            {
                return Ok(false);
            }
        }
        Ok(anchor)
    }
}

fn profile_shape(s: &Shape, fill: bool) -> bool {
    if fill {
        matches!(s, Shape::Polyline { filled: true, .. })
    } else {
        matches!(
            s,
            Shape::Line { .. } | Shape::Arc { .. } | Shape::Polyline { filled: false, .. }
        )
    }
}
pub(super) fn validate(page: &PageScan, v: &FinishVisibility) -> Result<(), String> {
    if !v.profile_symbol_ids.is_empty() || !v.profile_fill_ids.is_empty() {
        if v.profile_sections.is_empty() || page.primitives.len() > 4096 {
            return Err("profile paint requires a finite section inventory".into());
        }
        let shapes: HashMap<_, _> = page
            .primitives
            .iter()
            .map(|p| (p.id.as_str(), &p.shape))
            .collect();
        for (list, fill) in [(&v.profile_symbol_ids, false), (&v.profile_fill_ids, true)] {
            if list.len() > shapes.len()
                || list.windows(2).any(|p| p[0] >= p[1])
                || list.iter().any(|id| {
                    pdf_source_order(id, page.page_number).is_none()
                        || !shapes
                            .get(id.as_str())
                            .is_some_and(|s| profile_shape(s, fill))
                })
            {
                return Err("invalid visible profile paint inventory".into());
            }
        }
    }
    if v.profile_sections.is_empty() {
        return Ok(());
    }
    if v.status != VisibilityStatus::Available || v.profile_sections.len() > LIMIT {
        return Err("invalid profile section inventory".into());
    }
    // Allow a subset (an erasure can hide any individual cell), but never
    // duplicates, a reordered ledger or a section outside the drawn profile.
    let mut all = sections(page).into_iter();
    if v.profile_sections
        .iter()
        .any(|q| !all.any(|(s, _)| s == *q))
    {
        return Err("visible section disagrees with framed source geometry".into());
    }
    if let Some(cells) = &v.profile_junctions {
        let mut candidates = junctions::candidates(page, &v.profile_sections).into_iter();
        if cells
            .iter()
            .any(|cell| !candidates.any(|c| c.cell == *cell))
        {
            return Err("visible junction disagrees with framed source geometry".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_side_masks_leave_a_profile_alone_but_an_ink_intersection_does_not() {
        let p = Point::new;
        let l = Shape::Polyline {
            closed: true,
            filled: true,
            points: vec![
                p(0., 0.),
                p(20., 0.),
                p(20., 4.),
                p(4., 4.),
                p(4., 16.),
                p(0., 16.),
            ],
        };
        assert!(!mask_reaches(&l, [7., 5., 12., 12.]));
        assert!(mask_reaches(&l, [3., 5., 12., 12.]));
        assert!(mask_reaches(&l, [1., 5., 3., 6.]));
        let mut h = PaintHistory::default();
        let frame = vec![p(-1., -1.), p(20., -1.), p(20., 20.), p(-1., 20.)];
        for (i, q) in [
            vec![p(0., 0.), p(3., 3.), p(6., 0.), p(3., 11.)],
            vec![p(0., 0.), p(6., 0.), p(6., 11.), p(0., 11.)],
        ]
        .into_iter()
        .enumerate()
        {
            h.record_paths(i as u64 + 1, vec![q], false, frame.clone());
            h.note_profile_arrow(i);
        }
        assert_eq!(h.profile_arrows, [1]);
    }
    #[test]
    fn remote_hairlines_and_dark_pens_do_not_erase_a_frame() {
        let frame = Shape::Line {
            start: Point::new(20., 10.),
            end: Point::new(60., 10.),
        };
        let mut h = PaintHistory::default();
        assert_eq!(h.supported(&frame, 2, &mut 10000), Ok(false));
        h.note_profile_pen(2);
        h.note_profile_hairline(4, [30., 20., 35., 20.]);
        h.record_bounds(6, Point::new(2., 3.), Point::new(100., 200.));
        h.note_profile_pen(6);
        h.note_profile_cover(0);
        let mut work = 10000;
        assert_eq!(h.supported(&frame, 2, &mut work), Ok(true));
        h.record_bounds(8, Point::new(39., 9.), Point::new(41., 11.));
        h.note_profile_cover(1);
        assert_eq!(h.supported(&frame, 2, &mut work), Ok(false));
        h.note_profile_pen(10);
        assert_eq!(h.supported(&frame, 10, &mut work), Ok(true));
        h.local_cover(12, [20., 9., 50., 11.]);
        assert_eq!(h.supported(&frame, 10, &mut work), Ok(false));
    }

    #[test]
    fn later_knockout_retires_only_the_affected_section() {
        let rect = |x: f64| {
            vec![
                Point::new(x, 0.),
                Point::new(x + 40., 0.),
                Point::new(x + 40., 10.),
                Point::new(x, 10.),
            ]
        };
        let section = |x| VisibleStroke {
            source_id: "source".into(),
            start: Point::new(x, 5.),
            end: Point::new(x + 40., 5.),
            width: 10.,
        };
        let mut h = PaintHistory::default();
        h.record_paths(2, vec![rect(0.)], false, rect(0.));
        h.record_paths(4, vec![rect(50.)], false, rect(50.));
        h.record_bounds(6, Point::new(11., 3.), Point::new(12., 4.));
        let mut work = 10000;
        assert_eq!(h.uncovered(&section(0.), 2, &mut work), Ok(false));
        assert_eq!(h.uncovered(&section(50.), 4, &mut work), Ok(true));
        assert_eq!(h.uncovered(&section(50.), 5, &mut work), Ok(false));
        assert!(h.uncovered(&section(50.), 4, &mut 0).is_err());
    }
}
