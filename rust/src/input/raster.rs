//! Automatic PDF routing and pixel provenance. The original vectors remain authoritative.
mod extract;
pub(crate) mod faint;
pub(crate) mod glazing;
pub(crate) mod outlined;
pub(crate) mod parallel;
pub mod render;
mod rotation;
pub(crate) mod solid;
mod support;
pub(crate) use support::validate_upright_support;
#[cfg(test)]
mod tests;

use crate::model::{Document, Point, Primitive, Shape};
pub(crate) use extract::dense_material_tone;
pub(crate) use extract::verified_face_continuations;
pub(crate) use extract::verified_framed_doors;
pub(crate) use extract::verified_hinged_doors;
pub(crate) use extract::verified_interrupted_courses;
pub(crate) use extract::verified_jamb_stocks;
pub(crate) use extract::verified_window_frames;
pub(crate) use extract::{
    VerifiedRasterAlignedCourse, VerifiedRasterCornerCourse, verified_aligned_courses,
    verified_corner_courses,
};
pub(crate) use extract::{VerifiedRasterCourse, verified_course};
pub(crate) use extract::{VerifiedRasterJambReturn, verified_jamb_returns};
pub(crate) use extract::{VerifiedRasterNarrowCourse, verified_narrow_courses};
pub(crate) use extract::{VerifiedRasterSectionCourse, verified_section_courses};
pub(crate) use extract::{VerifiedRasterTransverseCourse, verified_transverse_courses};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PdfRoute {
    Vector,
    Raster,
    Mixed,
}

/// Measured repeated diagonal material and finite source-ink face extents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterHatch {
    pub crossing_count: usize,
    pub mean_pitch_pixels: f64,
    pub pitch_cv: f64,
    pub diagonal_support: f64,
    pub stationary_correlation: f64,
    pub contrast: f64,
    pub longitudinal_coverage: f64,
    pub face_ink_half_widths_pixels: [f64; 2],
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// Measurements from a rendered pair of faces, rather than an authored PDF pen width.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterBand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hatch: Option<RasterHatch>,
    pub face_source_ids: [String; 2],
    pub start: Point,
    pub end: Point,
    pub thickness: f64,
    pub dark_fraction: f64,
    pub mean_luma: f64,
    pub boundary_coverage: [f64; 2],
    pub width_pixels: f64,
}

/// Source pixels for one finite local raster witness, in row-major order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterCoursePatch {
    /// Half-open native pixel extent [x0, y0, x1, y1].
    pub bounds: [u32; 4],
    pub luma: Vec<u8>,
    pub neutral_ink: Vec<bool>,
}

/// Local measured ink at the bounded ends of a stepped raster wall course.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterCourseReceipt {
    /// Zero-based indices in `PdfInput::bands`, in course order.
    pub band_indices: [usize; 3],
    pub return_band_index: usize,
    pub cap: RasterCoursePatch,
    pub middle: RasterCoursePatch,
    pub shoulder: RasterCoursePatch,
}

/// Bounded source pixels and earlier band references for a review observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterFaceContinuationReceipt {
    pub retained_face_source_id: String,
    /// Earlier anchors immediately below/above the new interval along the axis.
    pub anchor_band_indices: [Option<usize>; 2],
    pub patch: RasterCoursePatch,
}

/// The measured orientation and rough cuts for a raster swing symbol.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterHingedDoorReceipt {
    pub vertical: bool,
    pub rough_jambs: [u32; 2],
    pub cross: [u32; 2],
    /// Wall-axis row of the open leaf and its free tip on the cross axis.
    pub leaf: [u32; 2],
    pub hinge_at_high: bool,
    pub opens_high: bool,
    pub patch: RasterCoursePatch,
}

/// A swing within a complete frame. The active leaf can be narrower than the
/// rough opening, for example when a fixed panel adjoins the working leaf.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterFramedDoorReceipt {
    pub vertical: bool,
    pub rough_jambs: [u32; 2],
    pub active_jambs: [u32; 2],
    pub cross: [u32; 2],
    pub leaf: [u32; 2],
    pub hinge_at_high: bool,
    pub opens_high: bool,
    pub patch: RasterCoursePatch,
}

/// The strip includes both structural end caps, rail profile and stock shoulders.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RasterWindowFrameReceipt {
    pub vertical: bool,
    pub caps: [u32; 2],
    pub cross: [u32; 2],
    pub patch: RasterCoursePatch,
}

/// Independently sampled finite material next to a hinged aperture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterJambStockReceipt {
    pub door_index: usize,
    pub at_high_end: bool,
    pub return_band_index: usize,
    pub along: [u32; 2],
    pub cross: [u32; 2],
    pub patch: RasterCoursePatch,
}

/// Local native pixels showing a narrow body at a verified jamb return.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterNarrowCourseReceipt {
    pub jamb_stock_index: usize,
    pub inner_band_index: usize,
    pub patch: RasterCoursePatch,
}

/// Two bounded witnesses for a measured course beyond a transverse section mark.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterSectionCourseReceipt {
    pub previous_course_index: usize,
    pub outer_band_index: usize,
    pub inner_band_index: usize,
    pub course_patch: RasterCoursePatch,
    pub section_patch: RasterCoursePatch,
}

/// Native pixels along exact continuations of an already verified wall course.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RasterAlignedCourseReceipt {
    pub section_course_index: usize,
    pub first: RasterCoursePatch,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<RasterCoursePatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seam: Option<RasterCoursePatch>,
}

/// Native wall and contact witnesses against two independently measured adjacent courses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RasterCornerCourseReceipt {
    pub aligned_course_index: usize,
    pub incoming_band_index: usize,
    pub body: RasterCoursePatch,
    pub north_seat: RasterCoursePatch,
    pub corner_seat: RasterCoursePatch,
}

/// Native stock and unfilled seats between a verified jamb return and corner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RasterTransverseCourseReceipt {
    pub jamb_return_index: usize,
    pub corner_course_index: usize,
    pub middle_band_index: usize,
    pub far_band_index: usize,
    pub head: RasterCoursePatch,
    pub body: [RasterCoursePatch; 2],
    pub short_seat: RasterCoursePatch,
    pub corner_seat: RasterCoursePatch,
}

/// Independent native samples surrounding a finite interrupted wall course.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RasterInterruptedCourseReceipt {
    pub turn_band_index: usize,
    pub near_band_index: usize,
    pub far_band_index: usize,
    pub core_patches: Vec<RasterCoursePatch>,
    pub stop_patch: RasterCoursePatch,
}

/// Pixels for a transverse wall where two verified hosts seat on opposite sides.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterJambReturnReceipt {
    pub jamb_stock_index: usize,
    pub incoming_band_index: usize,
    pub course_patches: [RasterCoursePatch; 2],
    pub shoulder_patch: RasterCoursePatch,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfInput {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub analysis_revision: u32,
    /// Display rotation of the native text exclusion boxes on mixed pages.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mask_quarter_turns: u32,
    pub route: PdfRoute,
    pub vector_primitive_count: usize,
    pub source_image_ids: Vec<String>,
    /// Union of all image footprints; summing or taking the largest tile is incorrect.
    pub image_coverage: f64,
    pub render_width: usize,
    pub render_height: usize,
    pub threshold: u8,
    pub raster_source_ids: Vec<String>,
    pub bands: Vec<RasterBand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_course_receipts: Vec<RasterCourseReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_face_continuations: Vec<RasterFaceContinuationReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_hinged_doors: Vec<RasterHingedDoorReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_framed_doors: Vec<RasterFramedDoorReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_window_frames: Vec<RasterWindowFrameReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_parallel_strips: Vec<parallel::Strip>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_solid_strips: Vec<solid::SolidReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_faint_strips: Vec<faint::Strip>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_outline_strips: Vec<outlined::Receipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_glazing: Vec<glazing::Receipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pixel_swings: Vec<crate::openings::pixel_swings::Receipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_survey_windows: Vec<crate::openings::survey_windows::WindowReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub survey_doors: Vec<crate::openings::survey_doors::DoorReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_cased_windows: Vec<crate::openings::pixel_windows::WindowReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_jamb_stocks: Vec<RasterJambStockReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_narrow_courses: Vec<RasterNarrowCourseReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_section_courses: Vec<RasterSectionCourseReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_jamb_returns: Vec<RasterJambReturnReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_aligned_courses: Vec<RasterAlignedCourseReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_corner_courses: Vec<RasterCornerCourseReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_transverse_courses: Vec<RasterTransverseCourseReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raster_interrupted_courses: Vec<RasterInterruptedCourseReceipt>,
}

const COVERAGE_SIDE: usize = 256;
const MAX_RENDER_DIMENSION: u32 = 3200;
/// Retained source patches use one luminance byte and one neutral-ink byte per
/// sample. Bound the document's combined payload to 64 MiB, with independent
/// per-sheet extraction limits. A later sheet must never evict earlier proofs.
pub(crate) const DOCUMENT_SAMPLE_LIMIT: usize = 32 * 1024 * 1024;

impl PdfInput {
    /// Mixed pages before revision 2 did not exclude authored ink locally.
    /// Replaying them must not authorize additional placement rules.
    pub(crate) fn allows_raster_recovery(&self) -> bool {
        matches!(
            (self.route, self.analysis_revision),
            (PdfRoute::Raster, 1) | (PdfRoute::Mixed, 2)
        )
    }

    fn visit_patches(
        &self,
        mut visit: impl FnMut(&'static str, &RasterCoursePatch) -> Result<(), String>,
    ) -> Result<(), String> {
        for r in &self.raster_course_receipts {
            for patch in [&r.cap, &r.middle, &r.shoulder] {
                visit("bounded course", patch)?;
            }
        }
        for r in &self.raster_face_continuations {
            visit("face continuation", &r.patch)?;
        }
        for r in &self.raster_hinged_doors {
            visit("hinged door", &r.patch)?;
        }
        for r in &self.raster_framed_doors {
            visit("framed hinged door", &r.patch)?;
        }
        for r in &self.raster_solid_strips {
            visit("solid raster strip", &r.patch)?;
        }
        for r in &self.raster_faint_strips {
            visit("faint raster strip", &r.patch)?;
        }
        for r in &self.raster_outline_strips {
            visit("outlined raster strip", &r.patch)?;
        }
        for r in &self.pixel_swings {
            visit("measured pixel swing", &r.patch)?;
        }
        for r in &self.raster_cased_windows {
            visit("measured pixel window", &r.patch)?;
        }
        for r in &self.raster_glazing {
            visit("glazing", &r.patch)?;
        }
        for r in &self.raster_parallel_strips {
            visit("parallel strip", &r.patch)?;
        }
        for r in &self.raster_window_frames {
            visit("window frame", &r.patch)?;
        }
        for r in &self.raster_jamb_stocks {
            visit("jamb stock", &r.patch)?;
        }
        for r in &self.raster_narrow_courses {
            visit("narrow course", &r.patch)?;
        }
        for r in &self.raster_section_courses {
            visit("section course", &r.course_patch)?;
            visit("section course", &r.section_patch)?;
        }
        for r in &self.raster_jamb_returns {
            for patch in &r.course_patches {
                visit("jamb return", patch)?;
            }
            visit("jamb return", &r.shoulder_patch)?;
        }
        for r in &self.raster_aligned_courses {
            visit("aligned course", &r.first)?;
            for patch in r.second.iter().chain(&r.seam) {
                visit("aligned course", patch)?;
            }
        }
        for r in &self.raster_corner_courses {
            for patch in [&r.body, &r.north_seat, &r.corner_seat] {
                visit("corner course", patch)?;
            }
        }
        for r in &self.raster_transverse_courses {
            for patch in [
                &r.head,
                &r.body[0],
                &r.body[1],
                &r.short_seat,
                &r.corner_seat,
            ] {
                visit("transverse course", patch)?;
            }
        }
        for r in &self.raster_interrupted_courses {
            for patch in &r.core_patches {
                visit("interrupted course", patch)?;
            }
            visit("interrupted course", &r.stop_patch)?;
        }
        Ok(())
    }
}

/// Charge a whole page atomically during both extraction and saved-scan replay.
pub(crate) fn charge_evidence(
    remaining: &mut usize,
    page: u32,
    info: &PdfInput,
) -> Result<(), String> {
    let mut available = *remaining;
    // Survey patches stay compressed until their local geometry is checked.
    // Charge their full decoded extent before a single sample is expanded.
    for patch in info
        .raster_survey_windows
        .iter()
        .map(|r| &r.patch)
        .chain(info.survey_doors.iter().map(|r| &r.patch))
    {
        available = patch
            .samples()
            .and_then(|n| available.checked_sub(n))
            .ok_or_else(|| format!("PDF page {page} has invalid or excessive survey evidence"))?;
    }
    info.visit_patches(|family, patch| {
        if patch.neutral_ink.len() != patch.luma.len() {
            return Err(format!("PDF page {page} has inconsistent {family} sample counts"));
        }
        available = available.checked_sub(patch.luma.len()).ok_or_else(|| {
            format!("PDF page {page} ({family}) exceeds the document raster evidence budget. Scan individual sheets with --scan-page N.")
        })?;
        Ok(())
    })?;
    *remaining = available;
    Ok(())
}

fn image_rectangles(primitives: &[Primitive]) -> Vec<(&str, Point, Point)> {
    primitives
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Image { min, max } if max.x > min.x && max.y > min.y => {
                Some((p.id.as_str(), min, max))
            }
            _ => None,
        })
        .collect()
}

fn mask(
    width: usize,
    height: usize,
    page_width: f64,
    page_height: f64,
    primitives: &[Primitive],
) -> Vec<bool> {
    let mut mask = vec![false; width * height];
    let mut seen = HashSet::new();
    for (_, a, b) in image_rectangles(primitives) {
        let x0 = (a.x / page_width * width as f64).floor().max(0.) as usize;
        let x1 = (b.x / page_width * width as f64).ceil().max(0.) as usize;
        let y0 = (a.y / page_height * height as f64).floor().max(0.) as usize;
        let y1 = (b.y / page_height * height as f64).ceil().max(0.) as usize;
        if !seen.insert((x0.min(width), x1.min(width), y0.min(height), y1.min(height))) {
            continue;
        }
        if x0 == 0 && y0 == 0 && x1 >= width && y1 >= height {
            mask.fill(true);
            return mask;
        }
        for y in y0.min(height)..y1.min(height) {
            mask[y * width + x0.min(width)..y * width + x1.min(width)].fill(true);
        }
    }
    mask
}

fn vector_count(primitives: &[Primitive]) -> usize {
    primitives
        .iter()
        .filter(|p| {
            matches!(
                p.shape,
                Shape::Line { .. } | Shape::Polyline { .. } | Shape::Arc { .. }
            )
        })
        .count()
}

pub(super) fn interpret_with_residual_hatch(
    bytes: &[u8],
    doc: &mut Document,
    selected: Option<u32>,
) -> Result<(), String> {
    interpret_with(doc, || render::Renderer::with_page(bytes, selected))
}

pub(super) fn interpret_owned_with_residual_hatch(
    bytes: Vec<u8>,
    pdf: lopdf::Document,
    doc: &mut Document,
    selected: Option<u32>,
) -> Result<(), String> {
    interpret_with(doc, move || {
        let budgets = render::Renderer::preflight(&pdf, selected)?;
        drop(pdf);
        render::Renderer::from_preflight(bytes, budgets)
    })
}

fn interpret_with(
    doc: &mut Document,
    renderer: impl FnOnce() -> Result<render::Renderer, String>,
) -> Result<(), String> {
    let _profile = crate::stage_profile::scope("pdf_raster_import");
    let setup = crate::stage_profile::scope("raster_renderer_setup");
    let mut source_count: usize = doc.pages.iter().map(|p| p.primitives.len()).sum();
    let band_limit = super::MAX_ITEMS / 4;
    let mut band_count = 0usize;
    let mut remaining = DOCUMENT_SAMPLE_LIMIT;
    let renderer = doc
        .pages
        .iter()
        .any(|p| !image_rectangles(&p.primitives).is_empty())
        .then(renderer)
        .transpose()?;
    drop(setup);
    for page in &mut doc.pages {
        let _profile = crate::stage_profile::page("pdf_route_page", page.number);
        let mut stage = crate::stage_profile::scope("pdf_route_and_image_coverage");
        let mut image_ids: Vec<_> = image_rectangles(&page.primitives)
            .iter()
            .map(|(id, _, _)| id.to_string())
            .collect();
        image_ids.sort();
        let vectors = vector_count(&page.primitives);
        let coverage = mask(
            COVERAGE_SIDE,
            COVERAGE_SIDE,
            page.width,
            page.height,
            &page.primitives,
        )
        .iter()
        .filter(|v| **v)
        .count() as f64
            / (COVERAGE_SIDE * COVERAGE_SIDE) as f64;
        let route = if image_ids.is_empty() {
            PdfRoute::Vector
        } else if vectors == 0 {
            PdfRoute::Raster
        } else {
            PdfRoute::Mixed
        };
        let mut info = PdfInput {
            mask_quarter_turns: 0,
            analysis_revision: if route == PdfRoute::Mixed { 2 } else { 1 },
            route,
            vector_primitive_count: vectors,
            source_image_ids: image_ids,
            image_coverage: coverage,
            render_width: 0,
            render_height: 0,
            threshold: 0,
            raster_source_ids: vec![],
            bands: vec![],
            raster_course_receipts: vec![],
            raster_face_continuations: vec![],
            raster_hinged_doors: vec![],
            raster_framed_doors: vec![],
            raster_window_frames: vec![],
            raster_parallel_strips: vec![],
            raster_solid_strips: vec![],
            raster_faint_strips: vec![],
            raster_outline_strips: vec![],
            raster_glazing: vec![],
            pixel_swings: vec![],
            raster_cased_windows: vec![],
            raster_survey_windows: vec![],
            survey_doors: vec![],
            raster_jamb_stocks: vec![],
            raster_narrow_courses: vec![],
            raster_section_courses: vec![],
            raster_jamb_returns: vec![],
            raster_aligned_courses: vec![],
            raster_corner_courses: vec![],
            raster_transverse_courses: vec![],
            raster_interrupted_courses: vec![],
        };
        if route != PdfRoute::Vector {
            // Spend fewer pixels on small raster assets without discarding their provenance.
            // Large tiled plans use the full budget regardless of individual tile size.
            let budget = if coverage < 0.025 && vectors > 0 {
                1024
            } else {
                MAX_RENDER_DIMENSION
            };
            stage.next("raster_render_page");
            // Image-backed mixed plans use the same source grid for the
            // raster pass. Native vectors and their exclusion mask stay in
            // display coordinates. Keep the existing renderer on compound
            // raster mosaics with multiple overlay planes for now.
            let source_frame = match route {
                PdfRoute::Raster => info.source_image_ids.len() <= 2,
                PdfRoute::Mixed => budget == MAX_RENDER_DIMENSION,
                PdfRoute::Vector => false,
            };
            let (mut rendered, turns) = renderer
                .as_ref()
                .ok_or("missing PDF renderer")?
                .for_extraction((page.number - 1) as usize, budget, source_frame)
                .map_err(|e| {
                    format!("PDF page {} raster interpretation failed: {e}", page.number)
                })?;
            stage.next("raster_image_mask");
            if route == PdfRoute::Mixed {
                info.mask_quarter_turns = u32::from(turns);
            }
            (info.render_width, info.render_height) = if turns % 2 == 1 {
                (rendered.height, rendered.width)
            } else {
                (rendered.width, rendered.height)
            };
            let eligible = support::eligible(&info, &page.primitives, page.width, page.height)?;
            let restricted = eligible.contains(&false).then_some(eligible.as_slice());
            stage.next("raster_extract");
            let extracted = rotation::extract(
                &mut rendered,
                [page.width, page.height],
                turns,
                restricted,
                route == PdfRoute::Raster && vectors == 0,
            )?;
            stage.next("raster_source_inventory");
            // A raster face can coincide with a vector grid or a real vector
            // wall. Keep both source witnesses; deduplicate physical placements
            // only after vector authority has been evaluated independently.
            let raster = extracted.primitives;
            info.bands = extracted.bands;
            info.threshold = extracted.threshold;
            info.raster_source_ids = raster.iter().map(|p| p.id.clone()).collect();
            info.raster_source_ids.sort();
            source_count = source_count
                .checked_add(raster.len())
                .filter(|n| *n <= super::MAX_ITEMS)
                .ok_or(
                    "PDF document exceeds total source geometry budget after raster interpretation",
                )?;
            band_count = band_count
                .checked_add(info.bands.len())
                .filter(|n| *n <= band_limit)
                .ok_or_else(|| format!("PDF page {} exceeds the document raster band budget. Scan individual sheets with --scan-page N.", page.number))?;
            info.raster_course_receipts = extracted.raster_course_receipts;
            info.raster_face_continuations = extracted.raster_face_continuations;
            info.raster_hinged_doors = extracted.raster_hinged_doors;
            info.raster_framed_doors = extracted.raster_framed_doors;
            info.raster_window_frames = extracted.raster_window_frames;
            info.raster_jamb_stocks = extracted.raster_jamb_stocks;
            info.raster_narrow_courses = extracted.raster_narrow_courses;
            info.raster_section_courses = extracted.raster_section_courses;
            info.raster_jamb_returns = extracted.raster_jamb_returns;
            info.raster_aligned_courses = extracted.raster_aligned_courses;
            info.raster_corner_courses = extracted.raster_corner_courses;
            info.raster_transverse_courses = extracted.raster_transverse_courses;
            info.raster_interrupted_courses = extracted.raster_interrupted_courses;
            charge_evidence(&mut remaining, page.number, &info)?;
            if route == PdfRoute::Mixed {
                let _stage = crate::stage_profile::scope("mixed_parallel_strip_measurement");
                info.raster_parallel_strips = parallel::collect(
                    &info,
                    &page.primitives,
                    [page.width, page.height],
                    &rendered.rgba,
                    &eligible,
                    &mut remaining,
                );
            }
            if route == PdfRoute::Raster {
                let _stage = crate::stage_profile::scope("local_pixel_profiles");
                info.raster_solid_strips = solid::collect(
                    rendered.width,
                    rendered.height,
                    &rendered.rgba,
                    &eligible,
                    &mut remaining,
                    turns,
                );
                info.raster_faint_strips = faint::collect(
                    &info,
                    &page.primitives,
                    [page.width, page.height],
                    &rendered.rgba,
                    &eligible,
                    &mut remaining,
                    turns,
                );
                info.raster_glazing =
                    glazing::collect(&info, &rendered.rgba, &eligible, &mut remaining);
                // Admit new review evidence only within the remaining document
                // budget. Do not evict prior physical wall or glazing proofs.
                if info.source_image_ids.len() == 1
                    && let Some(left) = extracted
                        .pixel_swings
                        .iter()
                        .try_fold(remaining, |left, r| left.checked_sub(r.patch.luma.len()))
                {
                    info.pixel_swings = extracted.pixel_swings;
                    remaining = left;
                }
                info.raster_cased_windows = crate::openings::pixel_windows::collect(
                    &info,
                    &rendered.rgba,
                    &eligible,
                    &mut remaining,
                    &raster,
                    [page.width, page.height],
                );
                info.raster_outline_strips = outlined::collect(
                    &info,
                    &raster,
                    [page.width, page.height],
                    &rendered.rgba,
                    &eligible,
                    &mut remaining,
                );
                // Evidence for already-empty intervals comes last. It may use the
                // remaining patch budget but cannot displace any wall evidence.
                let size = [page.width, page.height];
                info.raster_survey_windows = crate::openings::survey_windows::collect(
                    &info,
                    &rendered.rgba,
                    &eligible,
                    &mut remaining,
                    size,
                );
                info.survey_doors = crate::openings::survey_doors::collect(
                    &info,
                    &rendered.rgba,
                    &eligible,
                    size,
                    &mut remaining,
                );
            }
            page.primitives.extend(raster);
            doc.warnings.push(format!("PDF page {} automatically selected {:?}: {:.1}% combined image coverage, {} vector primitives, {} pixel-derived faces.", page.number, route, coverage*100., vectors, info.raster_source_ids.len()));
        }
        page.pdf_input = Some(info);
    }
    doc.warnings
        .retain(|w| !w.starts_with("PDF image footprint retained; raster contents not vectorized"));
    Ok(())
}

fn validate_course_receipts(info: &PdfInput, width: f64, height: f64) -> Result<(), String> {
    if info.raster_course_receipts.len() > extract::MAX_COURSE_RECEIPTS {
        return Err("invalid raster course evidence inventory".into());
    }
    let mut seen = HashSet::new();
    for receipt in &info.raster_course_receipts {
        let [a, b, c] = receipt.band_indices;
        let mut indices = [a, b, c, receipt.return_band_index];
        indices.sort_unstable();
        if indices.windows(2).any(|pair| pair[0] == pair[1])
            || !seen.insert((receipt.band_indices, receipt.return_band_index))
            || verified_course(info, width, height, receipt).is_none()
        {
            return Err(
                "raster course evidence disagrees with its measured bands or pixels".into(),
            );
        }
    }
    Ok(())
}

/// Hayro uses one f32 scale and truncates both output dimensions. Measure
/// the discrepancy in short-axis pixels so rotation does not change the test.
fn render_scale_matches(w: f64, h: f64, x: usize, y: usize) -> bool {
    if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. {
        return false;
    }
    let delta = if w >= h {
        y as f64 - x as f64 * (h / w)
    } else {
        x as f64 - y as f64 * (w / h)
    };
    delta.abs() <= 1. + 4. * f32::EPSILON as f64 * x.max(y) as f64
}

pub(crate) const FRAME_RAILS: [&str; 2] = [
    "raster:trace:inclined-rail:1",
    "raster:trace:inclined-rail:2",
];

// The pixel trackers bound rise/run. A normalized axis has a slightly
// smaller minor component, leaving room for integer render dimensions.
const MAX_INCLINED_SLOPE: f64 = 0.15;

fn measured_axis_allowed(axis: Point, revision: u8) -> bool {
    let limit = if revision >= 81 {
        MAX_INCLINED_SLOPE
    } else {
        0.10
    };
    axis.finite() && axis.norm() >= 0.999 && axis.x.abs().min(axis.y.abs()) <= limit
}

/// Both original strokes must traverse the same finite, unobstructed
/// inter-band gap. Check independently of face order and PDF rotation.
pub(crate) fn matching_rail_gap(
    bands: &[RasterBand],
    rails: [(Point, Point); 2],
) -> Option<(usize, usize)> {
    if !(2..=64).contains(&bands.len()) {
        return None;
    }
    let mut found = None;
    for (i, a) in bands.iter().enumerate() {
        let axis = (a.end - a.start).unit();
        for (j, b) in bands.iter().enumerate().skip(i + 1) {
            let t = (a.thickness + b.thickness) * 0.5;
            if !(0.85..=1.15).contains(&(a.thickness / b.thickness))
                || axis.cross((b.end - b.start).unit()).abs() > 0.01
            {
                continue;
            }
            let (p, q) = [
                (a.start, b.start),
                (a.start, b.end),
                (a.end, b.start),
                (a.end, b.end),
            ]
            .into_iter()
            .min_by(|(x, y), (r, s)| x.distance(*y).total_cmp(&r.distance(*s)))?;
            let u = (q - p).unit();
            let len = p.distance(q);
            if !(1.5..=24.).contains(&(len / t))
                || (q - p).cross(axis).abs() > 0.16 * t
                || (a.start + a.end - p - p).dot(u) >= 0.
                || (b.start + b.end - q - q).dot(u) <= 0.
            {
                continue;
            }
            let offsets = rails.map(|(s, e)| {
                let (s, e) = if (e - s).dot(u) > 0. { (s, e) } else { (e, s) };
                let side = (s - p).cross(u);
                if ((s - p).dot(u) / len - 0.08).abs() > 1e-5
                    || ((q - e).dot(u) / len - 0.08).abs() > 1e-5
                    || ((e - q).cross(u) - side).abs() > 1e-5 * t
                    || side.abs() > 0.451 * t
                {
                    return None;
                }
                Some(side)
            });
            let [Some(left), Some(right)] = offsets else {
                continue;
            };
            if !(0.199..=0.881).contains(&((left - right).abs() / t)) {
                continue;
            }
            if bands.iter().enumerate().any(|(k, c)| {
                k != i && k != j && {
                    let (s, e) = (c.start - p, c.end - p);
                    s.cross(u).abs().min(e.cross(u).abs()) < t
                        && s.dot(u).max(e.dot(u)) > 0.
                        && s.dot(u).min(e.dot(u)) < len
                }
            }) {
                continue;
            }
            if found.replace((i, j)).is_some() {
                return None;
            }
        }
    }
    found
}

pub fn validate(
    info: &PdfInput,
    sources: &[Primitive],
    width: f64,
    height: f64,
) -> Result<(), String> {
    validate_for_revision(info, sources, width, height, crate::model::CURRENT_REVISION)
}

pub(crate) fn validate_for_revision(
    info: &PdfInput,
    sources: &[Primitive],
    width: f64,
    height: f64,
    revision: u8,
) -> Result<(), String> {
    if info.analysis_revision > 2
        || (info.analysis_revision == 2 && info.route != PdfRoute::Mixed)
        || info.mask_quarter_turns > 3
        || info.mask_quarter_turns != 0 && info.analysis_revision != 2
    {
        return Err("unsupported raster analysis revision".into());
    }
    let ordered = |ids: &[String]| ids.windows(2).all(|w| w[0] < w[1]);
    if info.source_image_ids.len() > sources.len()
        || info.raster_source_ids.len() > sources.len()
        || !ordered(&info.source_image_ids)
        || !ordered(&info.raster_source_ids)
        || !info.image_coverage.is_finite()
        || !(0. ..=1.).contains(&info.image_coverage)
        || info.bands.len() > 100_000
    {
        return Err("invalid automatic PDF evidence inventory".into());
    }
    let raster: HashSet<_> = info.raster_source_ids.iter().map(String::as_str).collect();
    let source_index: HashMap<_, _> = sources
        .iter()
        .filter(|p| raster.contains(p.id.as_str()))
        .map(|p| (p.id.as_str(), p))
        .collect();
    let get = |id: &str| source_index.get(id).copied();
    let images = image_rectangles(sources);
    let mut image_ids: Vec<_> = images.iter().map(|(id, _, _)| id.to_string()).collect();
    image_ids.sort();
    let nvector = sources
        .iter()
        .filter(|p| {
            !raster.contains(p.id.as_str())
                && matches!(
                    p.shape,
                    Shape::Line { .. } | Shape::Polyline { .. } | Shape::Arc { .. }
                )
        })
        .count();
    let expected = if image_ids.is_empty() {
        PdfRoute::Vector
    } else if nvector == 0 {
        PdfRoute::Raster
    } else {
        PdfRoute::Mixed
    };
    let coverage = mask(COVERAGE_SIDE, COVERAGE_SIDE, width, height, sources)
        .iter()
        .filter(|v| **v)
        .count() as f64
        / (COVERAGE_SIDE * COVERAGE_SIDE) as f64;
    if info.route != expected
        || image_ids != info.source_image_ids
        || nvector != info.vector_primitive_count
        || coverage != info.image_coverage
    {
        return Err("automatic PDF route disagrees with source footprints".into());
    }
    if expected == PdfRoute::Vector {
        if info.render_width != 0
            || info.render_height != 0
            || !raster.is_empty()
            || !info.bands.is_empty()
            || info.threshold != 0
        {
            return Err("vector page contains raster evidence".into());
        }
    } else if info.render_width == 0
        || info.render_height == 0
        || info.render_width > MAX_RENDER_DIMENSION as usize
        || info.render_height > MAX_RENDER_DIMENSION as usize
        || info.threshold != extract::THRESHOLD
        || !render_scale_matches(width, height, info.render_width, info.render_height)
    {
        return Err("invalid raster render dimensions".into());
    }
    if sources
        .iter()
        .any(|p| p.id.starts_with("raster:") && !raster.contains(p.id.as_str()))
    {
        return Err("unlisted pixel-derived source".into());
    }
    let mut unpaired = HashSet::new();
    let mut rails = [None; 2];
    for id in &info.raster_source_ids {
        let p = get(id).ok_or("missing pixel-derived source")?;
        let rail = FRAME_RAILS.iter().position(|s| *s == id.as_str());
        let measured = id.starts_with("raster:trace:inclined-outline:")
            || id.starts_with("raster:trace:inclined-solid:");
        if id.starts_with("raster:trace:inclined-") && !measured && rail.is_none() {
            return Err("unknown inclined trace kind".into());
        }
        if measured || rail.is_some() {
            let upright_mixed = revision >= 84
                && rail.is_some()
                && info.analysis_revision == 2
                && info.route == PdfRoute::Mixed
                && (6..=64).contains(&info.bands.len())
                && info.bands.iter().all(|b| {
                    b.face_source_ids
                        .iter()
                        .all(|s| s.starts_with("raster:trace:outline:"))
                });
            if !(upright_mixed
                || info.analysis_revision == 1
                    && info.route == PdfRoute::Raster
                    && info.vector_primitive_count == 0)
                || info.bands.len() > 64
                || p.layer_category_override.is_some()
            {
                return Err("inclined trace outside a bounded raster survey".into());
            }
            if let Some(i) = rail {
                let Shape::Line { start, end } = p.shape else {
                    return Err("invalid raster frame witness".into());
                };
                if [start, end]
                    .iter()
                    .any(|p| p.x < 0. || p.y < 0. || p.x > width || p.y > height)
                {
                    return Err("raster frame witness outside page".into());
                }
                rails[i] = Some((start, end));
            } else {
                unpaired.insert(id.as_str());
            }
        }
        if !id.starts_with("raster:")
            || p.stroke_width.is_some()
            || p.layer.is_some()
            || !matches!(p.shape, Shape::Line { start, end }
                if start.finite() && end.finite() && start != end
                && (measured || rail.is_some() || start.x == end.x || start.y == end.y))
        {
            return Err("pixel-derived face cannot claim authored pen or fill".into());
        }
    }
    let mut dividers: HashSet<_> = raster
        .iter()
        .copied()
        .filter(|id| id.starts_with("raster:divider:"))
        .collect();
    if !dividers.is_empty() {
        for b in &info.bands {
            if !b
                .face_source_ids
                .iter()
                .any(|id| id.starts_with("raster:divider:"))
            {
                continue;
            }
            if revision < 86
                || b.hatch.is_some()
                || !(7.0..=100.).contains(&b.width_pixels)
                || b.dark_fraction < 0.975
                || b.mean_luma > 45.
                || b.boundary_coverage.iter().any(|&e| e < 0.8)
                || b.start.distance(b.end) <= 15. * b.thickness
                || !b
                    .face_source_ids
                    .iter()
                    .all(|id| dividers.remove(id.as_str()))
            {
                return Err("invalid measured raster divider".into());
            }
        }
        if !dividers.is_empty() {
            return Err("unpaired raster divider face".into());
        }
    }
    for b in &info.bands {
        if b.face_source_ids[0] == b.face_source_ids[1]
            || !b.start.finite()
            || !b.end.finite()
            || b.start.distance(b.end) <= 0.
            || !b.thickness.is_finite()
            || b.thickness <= 0.
            || !b.width_pixels.is_finite()
            || b.width_pixels <= 0.
            || !b.dark_fraction.is_finite()
            || !(0. ..=1.).contains(&b.dark_fraction)
            || !b.mean_luma.is_finite()
            || !(0. ..=255.).contains(&b.mean_luma)
            || b.boundary_coverage
                .iter()
                .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
        {
            return Err("invalid measured raster band".into());
        }
        if let Some(h) = &b.hatch {
            if info.analysis_revision == 0
                || h.crossing_count < 2
                || !h.mean_pitch_pixels.is_finite()
                || h.mean_pitch_pixels < 1.
                || !h.pitch_cv.is_finite()
                || h.pitch_cv < 0.
                || !h.diagonal_support.is_finite()
                || !(0. ..=1.).contains(&h.diagonal_support)
                || !h.stationary_correlation.is_finite()
                || !(-1. ..=1.).contains(&h.stationary_correlation)
                || !h.contrast.is_finite()
                || !(0. ..=255.).contains(&h.contrast)
                || !h.longitudinal_coverage.is_finite()
                || !(0. ..=1.).contains(&h.longitudinal_coverage)
                || h.face_ink_half_widths_pixels
                    .iter()
                    .any(|v| !v.is_finite() || !(0. ..=32.).contains(v))
            {
                return Err("invalid measured raster hatch evidence".into());
            }
        }
        let axis = (b.end - b.start).unit();
        if b.face_source_ids
            .iter()
            .any(|id| id.starts_with("raster:trace:inclined-"))
        {
            // Normal distances transform differently from along-axis distances
            // when integer raster dimensions round the X/Y scales unequally.
            let v = axis.y.abs() > axis.x.abs();
            let mut n = Point::new(-axis.y, axis.x);
            if (if v { n.x } else { n.y }) < 0. {
                n = n * -1.;
            }
            let pixel = (n.x * width / info.render_width as f64)
                .hypot(n.y * height / info.render_height as f64);
            let solid = b.face_source_ids[0].starts_with("raster:trace:inclined-solid:");
            if !pixel.is_finite()
                || pixel <= 0.
                || !measured_axis_allowed(axis, revision)
                || b.hatch.is_some()
                || (b.width_pixels * pixel - b.thickness).abs() > 1e-6 * pixel
            {
                return Err("invalid inclination or source scale of raster faces".into());
            }
            for (side, id) in b.face_source_ids.iter().enumerate() {
                if !unpaired.remove(id.as_str())
                    || id.starts_with("raster:trace:inclined-solid:") != solid
                {
                    return Err("inclined face has missing or conflicting ownership".into());
                }
                let Shape::Line { start, end } =
                    get(id).ok_or("missing inclined raster face")?.shape
                else {
                    return Err("inclined raster face is not linear".into());
                };
                let offset = n * (b.thickness * (side as f64 - 0.5));
                let a = b.start + offset;
                let z = b.end + offset;
                let eps = pixel * 1e-5;
                if !(start.distance(a) <= eps && end.distance(z) <= eps
                    || start.distance(z) <= eps && end.distance(a) <= eps)
                    || [start, end].iter().any(|p| {
                        p.x < -eps || p.y < -eps || p.x > width + eps || p.y > height + eps
                    })
                {
                    return Err("inclined band disagrees with its measured opposite faces".into());
                }
            }
            continue;
        }
        if b.start.x != b.end.x && b.start.y != b.end.y {
            return Err("raster band is not aligned to a pixel axis".into());
        }
        let pixel_width = if axis.x.abs() > axis.y.abs() {
            height / info.render_height as f64
        } else {
            width / info.render_width as f64
        };
        if (b.width_pixels - b.thickness / pixel_width).abs() > 1e-6 {
            return Err("raster band pixel scale disagrees with page coordinates".into());
        }
        // The two source faces must be in increasing cross-axis order even
        // when the wall itself runs backwards. A non-hatched strip has no
        // extra pen extents, so it must pass exactly the same separation test.
        {
            let cross = if axis.x.abs() > axis.y.abs() {
                Point::new(0., 1.)
            } else {
                Point::new(1., 0.)
            };
            let center = |id: &str| match get(id).map(|p| &p.shape) {
                Some(Shape::Line { start, .. }) => Some(start.dot(cross)),
                _ => None,
            };
            let ca = center(&b.face_source_ids[0]).ok_or("missing first raster face")?;
            let cb = center(&b.face_source_ids[1]).ok_or("missing second raster face")?;
            let [pa, pb] = b.hatch.as_ref().map_or([0., 0.], |h| {
                h.face_ink_half_widths_pixels.map(|v| v * pixel_width)
            });
            let expected_center = (ca + cb - pa + pb) * 0.5;
            let eps = pixel_width * 1e-4;
            if cb <= ca
                || ((cb - ca + pa + pb) - b.thickness).abs() > eps
                || (b.start.dot(cross) - expected_center).abs() > eps
                || (b.end.dot(cross) - expected_center).abs() > eps
            {
                return Err("raster band disagrees with opposite measured source faces".into());
            }
        }
        for (side, id) in b.face_source_ids.iter().enumerate() {
            if !raster.contains(id.as_str()) {
                return Err("raster band requires two pixel-derived faces".into());
            }
            let Shape::Line { start, end } = get(id).ok_or("missing raster face")?.shape else {
                return Err("raster face must be linear".into());
            };
            let tol = width / info.render_width as f64 * 2.;
            let face_axis = (end - start).unit();
            let along = [b.start, b.end].map(|p| (p - start).dot(face_axis));
            let offsets = [start, end].map(|p| (p - b.start).cross(axis));
            let expected_offset = b.thickness * 0.5
                - b.hatch
                    .as_ref()
                    .map_or(0., |h| h.face_ink_half_widths_pixels[side] * pixel_width);
            if face_axis.dot(axis).abs() < 0.999
                || offsets
                    .iter()
                    .any(|v| (v.abs() - expected_offset).abs() > tol)
                || (offsets[1] - offsets[0]).abs() > tol
                || along[0].min(along[1]) < -tol
                || along[0].max(along[1]) > start.distance(end) + tol
            {
                return Err("raster band disagrees with its measured faces".into());
            }
        }
    }
    if !unpaired.is_empty() {
        return Err("unpaired inclined raster face".into());
    }
    match rails {
        [None, None] => {}
        [Some(a), Some(b)] if matching_rail_gap(&info.bands, [a, b]).is_some() => {}
        _ => return Err("raster framing strokes do not share a measured gap".into()),
    }
    support::validate(info, sources, width, height)?;
    parallel::verify(info, sources, [width, height])?;
    if !info.raster_solid_strips.is_empty()
        || !info.raster_faint_strips.is_empty()
        || !info.raster_outline_strips.is_empty()
        || !info.raster_glazing.is_empty()
        || !info.pixel_swings.is_empty()
        || !info.raster_cased_windows.is_empty()
        || !info.raster_survey_windows.is_empty()
        || !info.survey_doors.is_empty()
    {
        if info.route != PdfRoute::Raster || info.analysis_revision != 1 {
            return Err("adaptive raster evidence on incompatible page".into());
        }
        solid::verify(info, sources, [width, height])?;
        faint::verify(info, sources, [width, height])?;
        outlined::verify(info, sources, [width, height])?;
        glazing::verify(info, sources, [width, height])?;
        crate::openings::pixel_swings::verify(info, sources, [width, height])?;
        crate::openings::pixel_windows::verify(info, sources, [width, height])?;
        crate::openings::survey_windows::verify(info, sources, [width, height])?;
        crate::openings::survey_doors::verify(info, sources, [width, height])?;
    }
    validate_course_receipts(info, width, height)?;
    verified_face_continuations(info, sources, width, height)?;
    verified_framed_doors(info, sources, width, height)?;
    verified_window_frames(info, sources, width, height)?;
    if !info.raster_interrupted_courses.is_empty() {
        verified_interrupted_courses(info, sources, width, height)?;
    }
    if !info.raster_transverse_courses.is_empty() {
        verified_transverse_courses(info, sources, width, height)?;
    } else if !info.raster_jamb_returns.is_empty() {
        verified_jamb_returns(info, sources, width, height)?;
    }
    if info.raster_transverse_courses.is_empty() && !info.raster_corner_courses.is_empty() {
        verified_corner_courses(info, sources, width, height)?;
    } else if info.raster_corner_courses.is_empty() && !info.raster_aligned_courses.is_empty() {
        verified_aligned_courses(info, sources, width, height)?;
    }
    if !info.raster_section_courses.is_empty() {
        verified_section_courses(info, sources, width, height).map(|_| ())
    } else if !info.raster_narrow_courses.is_empty() {
        verified_narrow_courses(info, sources, width, height).map(|_| ())
    } else if info.raster_jamb_stocks.is_empty() {
        verified_hinged_doors(info, sources, width, height).map(|_| ())
    } else {
        verified_jamb_stocks(info, sources, width, height).map(|_| ())
    }
}
