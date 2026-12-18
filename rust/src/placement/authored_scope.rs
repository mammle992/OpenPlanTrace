//! Allow authored PDF assemblies when images are outside their source evidence.
use crate::{
    input::raster::PdfRoute,
    model::{LayerKind, OpeningEvidence, PageScan, Point, Primitive, Shape, Wall},
};
use std::collections::HashSet;

/// Frozen eligibility for saved scans produced before mixed evidence support.
pub(crate) fn legacy(page: &PageScan) -> bool {
    !page.material_tiles.is_empty()
        && page
            .pdf_input
            .as_ref()
            .is_some_and(|info| info.route == PdfRoute::Vector)
}

struct Bounds {
    min: Point,
    max: Point,
}

impl Bounds {
    fn empty() -> Self {
        Self {
            min: Point::new(f64::INFINITY, f64::INFINITY),
            max: Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY),
        }
    }

    fn include(&mut self, p: Point, margin: f64) -> Option<()> {
        if !p.finite() || !margin.is_finite() || margin < 0. {
            return None;
        }
        let lo = Point::new(p.x - margin, p.y - margin);
        let hi = Point::new(p.x + margin, p.y + margin);
        if !lo.finite() || !hi.finite() {
            return None;
        }
        self.min = Point::new(self.min.x.min(lo.x), self.min.y.min(lo.y));
        self.max = Point::new(self.max.x.max(hi.x), self.max.y.max(hi.y));
        Some(())
    }

    fn clear_of(&self, min: Point, max: Point) -> bool {
        min.finite()
            && max.finite()
            && min.x < max.x
            && min.y < max.y
            && (max.x < self.min.x
                || self.max.x < min.x
                || max.y < self.min.y
                || self.max.y < min.y)
    }
    fn wall(&mut self, wall: &Wall) -> Option<()> {
        // Account for half the solid width and the local reach of rail, cap,
        // and connector proofs beyond the observed wall's terminal planes.
        let reach = 2. * wall.thickness;
        self.include(wall.start, reach)?;
        self.include(wall.end, reach)?;
        if let Some(curve) = wall.curve {
            self.include(curve.center, curve.radius + reach)?;
        }
        Some(())
    }

    fn ink(&mut self, p: &Primitive) -> Option<()> {
        // Finite rails can witness assembly outside an observed wall extent.
        let pen = p.stroke_width.unwrap_or(0.) * 0.5;
        match &p.shape {
            Shape::Line { start, end } => {
                self.include(*start, pen)?;
                self.include(*end, pen)?;
            }
            Shape::Polyline { points, .. } => {
                for &point in points {
                    self.include(point, pen)?;
                }
            }
            Shape::Arc { center, radius, .. } => self.include(*center, radius + pen)?,
            _ => {}
        }
        Some(())
    }

    fn intersects(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && other.min.x <= self.max.x
            && self.min.y <= other.max.y
            && other.min.y <= self.max.y
    }
}

fn openings_and_tiles<'a>(
    page: &'a PageScan,
    bounds: &mut Bounds,
    source_ids: &mut HashSet<&'a str>,
) -> Option<()> {
    for opening in page.opening_evidence() {
        // Late authored openings can depend on this test and must never alter it.
        if matches!(
            opening.evidence,
            OpeningEvidence::ExteriorFrameGap
                | OpeningEvidence::AuthoredExteriorBattWindow
                | OpeningEvidence::AuthoredInteriorGap
                | OpeningEvidence::CompositeWindowFrame
                | OpeningEvidence::AuthoredWindowFrame
        ) {
            continue;
        }
        bounds.include(opening.start, 0.)?;
        bounds.include(opening.end, 0.)?;
        if let Some(hinge) = opening.hinge {
            bounds.include(hinge, 0.)?;
        }
        if let Some(jambs) = &opening.physical_jambs {
            bounds.include(jambs.original_start, 0.)?;
            bounds.include(jambs.original_end, 0.)?;
            source_ids.extend(jambs.rail_source_ids.iter().map(String::as_str));
            source_ids.extend(jambs.cap_source_ids.iter().map(String::as_str));
        }
        for swing in &opening.swing_observations {
            let radius = swing
                .hinge
                .distance(swing.closed_tip)
                .max(swing.hinge.distance(swing.open_tip));
            bounds.include(swing.hinge, radius + swing.leaf_tolerance)?;
        }
        source_ids.extend(opening.source_ids.iter().map(String::as_str));
    }
    for tile in &page.material_tiles {
        for p in tile.outline {
            bounds.include(p, 0.)?;
        }
    }
    Some(())
}

fn structural_ink(p: &Primitive, tile_layers: &HashSet<&str>) -> bool {
    p.layer_kind() == LayerKind::Wall
        || (p.layer_category_override.is_none()
            && p.layer.as_deref().is_some_and(|layer| {
                tile_layers.contains(layer) || crate::layers::is_named_wall(layer)
            }))
}

fn tile_layers(page: &PageScan) -> HashSet<&str> {
    page.material_tiles
        .iter()
        .filter_map(|tile| tile.layer.as_deref())
        .collect()
}

fn original_walls(page: &PageScan) -> impl Iterator<Item = &Wall> {
    super::original_wall_observations(page)
        .iter()
        .filter(|wall| !super::raster::is_raster(wall))
}

fn protected_bounds(page: &PageScan) -> Option<Bounds> {
    let mut bounds = Bounds::empty();
    let mut source_ids = HashSet::new();
    for wall in original_walls(page) {
        bounds.wall(wall)?;
        source_ids.extend(wall.source_ids.iter().map(String::as_str));
    }
    openings_and_tiles(page, &mut bounds, &mut source_ids)?;
    let tile_layers = tile_layers(page);
    for p in &page.primitives {
        if source_ids.contains(p.id.as_str()) || structural_ink(p, &tile_layers) {
            bounds.ink(p)?;
        }
    }
    (bounds.min.finite() && bounds.max.finite()).then_some(bounds)
}

pub(crate) fn supports(page: &PageScan) -> bool {
    if legacy(page) {
        return true;
    }
    let Some(info) = page
        .pdf_input
        .as_ref()
        .filter(|info| info.route == PdfRoute::Mixed && !info.source_image_ids.is_empty())
    else {
        return false;
    };
    if page.material_tiles.is_empty() {
        return false;
    }
    let Some(bounds) = protected_bounds(page) else {
        return false;
    };
    let mut images = 0;
    for p in &page.primitives {
        if let Shape::Image { min, max } = p.shape {
            if !bounds.clear_of(min, max) || info.source_image_ids.binary_search(&p.id).is_err() {
                return false;
            }
            images += 1;
        }
    }
    images == info.source_image_ids.len()
}

fn protected_plan_bounds(page: &PageScan) -> Option<Bounds> {
    let tile_layers = tile_layers(page);
    // An unlayered hatch and speculative parallel lines do not establish a
    // plan region on their own.
    if !tile_layers
        .iter()
        .any(|layer| crate::layers::is_named_wall(layer))
    {
        return None;
    }
    let mut plan = Bounds::empty();
    let mut sources = HashSet::new();
    openings_and_tiles(page, &mut plan, &mut sources)?;
    sources.extend(
        page.placement_paint_ids
            .iter()
            .flatten()
            .chain(page.placement_polygon_paint_ids.iter().flatten())
            .map(String::as_str),
    );
    for p in &page.primitives {
        if structural_ink(p, &tile_layers) {
            sources.insert(p.id.as_str());
        }
        if sources.contains(p.id.as_str()) {
            plan.ink(p)?;
            if let Shape::Arc {
                center,
                radius,
                sweep,
                ..
            } = p.shape
                && (60.0..=120.0).contains(&sweep.abs().to_degrees())
            {
                // A native gap swing can use unlayered leaf witnesses. The
                // finite leaf fit admits its tolerance both on and across
                // the radial axis, so twice that tolerance bounds both.
                let tolerance = radius * crate::openings::AUTHORED_GAP_LEAF_TOLERANCE_RATIO;
                plan.include(center, radius + 2. * tolerance)?;
            }
        }
    }

    // Look for candidates and ink connected to this fixed region. An
    // unrelated rule does not expand the region used to admit another rule.
    let mut bounds = Bounds::empty();
    bounds.include(plan.min, 0.)?;
    bounds.include(plan.max, 0.)?;
    let mut connected_sources = HashSet::new();
    for wall in original_walls(page) {
        let mut envelope = Bounds::empty();
        envelope.wall(wall)?;
        if plan.intersects(&envelope)
            || wall
                .source_ids
                .iter()
                .any(|id| sources.contains(id.as_str()))
        {
            bounds.include(envelope.min, 0.)?;
            bounds.include(envelope.max, 0.)?;
            connected_sources.extend(wall.source_ids.iter().map(String::as_str));
        }
    }
    for p in &page.primitives {
        if connected_sources.contains(p.id.as_str()) {
            bounds.ink(p)?;
        }
    }
    Some(bounds)
}

/// Admit supported vector plan geometry with a separate title-block image.
/// Older scan schemas retain the page-wide original-candidate guard.
pub(crate) fn supports_local(page: &PageScan) -> bool {
    if supports(page) {
        return true;
    }
    let Some(info) = page.pdf_input.as_ref().filter(|info| {
        info.route == PdfRoute::Mixed
            && !info.source_image_ids.is_empty()
            && info
                .source_image_ids
                .windows(2)
                .all(|pair| pair[0] < pair[1])
    }) else {
        return false;
    };
    let Some(bounds) = protected_plan_bounds(page) else {
        return false;
    };
    let mut seen = HashSet::new();
    for p in &page.primitives {
        if let Shape::Image { min, max } = p.shape
            && (!bounds.clear_of(min, max)
                || info.source_image_ids.binary_search(&p.id).is_err()
                || !seen.insert(p.id.as_str()))
        {
            return false;
        }
    }
    seen.len() == info.source_image_ids.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        input::raster::PdfInput,
        model::{BodyEvidence, Document, Opening, OpeningKind, Options, Page},
        placement::insulation::MaterialTile,
    };

    fn mixed_page() -> PageScan {
        let p = Point::new;
        let mut page = crate::pipeline::scan_document(
            Document {
                pages: vec![Page {
                    finish_history: None,
                    pdf_input: None,
                    number: 1,
                    width: 600.,
                    height: 400.,
                    units_to_mm: None,
                    primitives: vec![],
                    placement_paint_ids: None,
                    placement_polygon_paint_ids: None,
                    placement_paint_remainders: vec![],
                    white_nested_walls: vec![],
                    exterior_white_stock: vec![],
                    partition_batt_fragments: vec![],
                    terminal_stock: vec![],
                    local_stock: vec![],
                    stepped_stock: vec![],
                    capped_stock: vec![],
                    recessed_stock: vec![],
                    masked_junction_stock: vec![],
                    masked_facade_ends: vec![],
                    masked_facade_corners: vec![],
                    pocket_door_cuts: vec![],
                    short_pocket_cuts: vec![],
                    pocket_stock: vec![],
                    placement_contact_paint: vec![],
                    material_tiles: vec![],
                }],
                warnings: vec![],
            },
            &Options::default(),
            None,
            false,
        )
        .unwrap()
        .pages
        .remove(0);
        page.walls.push(Wall {
            id: "wall".into(),
            page: 1,
            start: p(100., 150.),
            end: p(500., 150.),
            thickness: 6.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec![],
            requires_review: true,
        });
        page.material_tiles.push(MaterialTile {
            id: "tile".into(),
            layer: Some("Wall".into()),
            outline: [p(100., 147.), p(500., 147.), p(500., 153.), p(100., 153.)],
            origin: p(100., 147.),
            repeat: p(3., 0.),
            across: p(0., 6.),
            strokes: vec![],
        });
        page.pdf_input = Some(PdfInput {
            mask_quarter_turns: 0,
            analysis_revision: 1,
            route: PdfRoute::Mixed,
            vector_primitive_count: 1,
            source_image_ids: vec!["bitmap".into()],
            image_coverage: 0.001,
            render_width: 600,
            render_height: 400,
            threshold: 128,
            raster_source_ids: vec![],
            raster_course_receipts: vec![],
            raster_face_continuations: vec![],
            raster_hinged_doors: vec![],
            raster_framed_doors: vec![],
            raster_window_frames: vec![],
            raster_parallel_strips: vec![],
            raster_solid_strips: vec![],
            raster_faint_strips: vec![],
            raster_glazing: vec![],
            pixel_swings: vec![],
            raster_cased_windows: vec![],
            raster_jamb_stocks: vec![],
            raster_narrow_courses: vec![],
            raster_section_courses: vec![],
            raster_jamb_returns: vec![],
            raster_aligned_courses: vec![],
            raster_corner_courses: vec![],
            raster_transverse_courses: vec![],
            raster_interrupted_courses: vec![],
            bands: vec![],
        });
        page.primitives.push(Primitive {
            id: "bitmap".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Image {
                min: p(5., 5.),
                max: p(20., 20.),
            },
        });
        page
    }

    #[test]
    fn a_mixed_page_needs_geometric_image_separation_even_without_pixel_faces() {
        let p = Point::new;
        let mut page = mixed_page();
        assert!(supports(&page));
        assert!(supports_local(&page));
        assert!(!legacy(&page));
        page.primitives[0].shape = Shape::Image {
            min: p(280., 145.),
            max: p(295., 155.),
        };
        assert!(!supports(&page));
        assert!(!supports_local(&page));
    }

    fn title_rule(page: &mut PageScan) {
        let start = Point::new(5., 15.);
        let end = Point::new(40., 15.);
        page.primitives.push(Primitive {
            id: "unlayered-rule".into(),
            layer: None,
            stroke_width: None,
            layer_category_override: None,
            shape: Shape::Line { start, end },
        });
        page.walls.push(Wall {
            id: "unproven-wall".into(),
            page: 1,
            start,
            end,
            thickness: 3.,
            body: BodyEvidence::ParallelFaces,
            curve: None,
            source_ids: vec!["unlayered-rule".into()],
            requires_review: true,
        });
    }

    #[test]
    fn a_disconnected_candidate_near_an_image_does_not_disable_a_certified_plan() {
        let mut page = mixed_page();
        title_rule(&mut page);
        assert!(!supports(&page));
        assert!(supports_local(&page));

        // The same line would remain protected if it reached the plan.
        let start = page.walls[1].start;
        let end = Point::new(105., 150.);
        page.walls[1].end = end;
        page.primitives[1].shape = Shape::Line { start, end };
        assert!(!supports_local(&page));
    }

    #[test]
    fn local_scope_protects_licensed_ink_and_measured_openings() {
        let p = Point::new;
        let mut page = mixed_page();
        title_rule(&mut page);
        assert!(supports_local(&page));

        page.placement_paint_ids = Some(vec!["unlayered-rule".into()]);
        assert!(!supports_local(&page));
        page.placement_paint_ids = None;

        page.openings.push(Opening {
            id: "archived-opening".into(),
            page: 1,
            kind: OpeningKind::Door,
            operation: "Swing".into(),
            host_wall_id: "wall".into(),
            host_wall_ids: vec!["wall".into()],
            start: p(7., 9.),
            end: p(17., 9.),
            hinge: None,
            swing_observations: vec![],
            source_ids: vec![],
            evidence: OpeningEvidence::FiniteJambSwing,
            requires_review: true,
            physical_jambs: None,
        });
        assert!(!supports_local(&page));
    }

    #[test]
    fn local_scope_keeps_the_finite_leaf_witness_margin_clear() {
        let p = Point::new;
        let mut page = mixed_page();
        title_rule(&mut page);
        page.walls[1].end = p(14., 15.);
        page.walls[1].thickness = 1.;
        page.primitives[1].shape = Shape::Line {
            start: page.walls[1].start,
            end: page.walls[1].end,
        };
        let swing = |x| Shape::Arc {
            center: p(x, 13.),
            radius: 20.,
            start_angle: 0.,
            sweep: std::f64::consts::FRAC_PI_2,
        };
        page.primitives.push(Primitive {
            id: "named-swing".into(),
            layer: Some("Wall".into()),
            stroke_width: None,
            layer_category_override: None,
            shape: swing(41.),
        });
        assert!(!supports(&page));
        assert!(supports_local(&page));

        // The image misses the 20 pt arc's bare bounds (x >= 20.3)
        // but touches its authored leaf's permitted endpoint envelope.
        page.primitives[2].shape = swing(40.3);
        assert!(!supports_local(&page));
    }

    #[test]
    fn local_scope_requires_an_identified_image_and_named_material_support() {
        let mut page = mixed_page();
        title_rule(&mut page);
        let image = page.primitives[0].clone();
        page.primitives.push(image);
        assert!(!supports_local(&page));
        page.primitives.pop();

        page.pdf_input.as_mut().unwrap().source_image_ids[0] = "different-image".into();
        assert!(!supports_local(&page));
        page.pdf_input.as_mut().unwrap().source_image_ids[0] = "bitmap".into();

        page.material_tiles[0].layer = None;
        assert!(!supports_local(&page));
    }
}
