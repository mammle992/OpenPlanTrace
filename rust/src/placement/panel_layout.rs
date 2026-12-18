//! Project a certified panel-layout view without interpreting detached detail ink.
use super::{WallDecision, WallReason, WallStatus, authored_panel, panel_sheet_scope};
use crate::{
    finish_visibility::FinishVisibility,
    input::raster::{PdfInput, PdfRoute},
    model::{BodyEvidence, Edge, Node, PageScan, Primitive, Wall},
};

const REASON: WallReason = WallReason::SourceBoundedPrecastPanel;
const PANEL_ID: &str = "authored-precast-panel:";
const ROTATED_CAPTIONS_REVISION: u8 = 72;

pub(crate) struct Layout {
    pub walls: Vec<Wall>,
    pub decisions: Vec<WallDecision>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Layout {
    pub(crate) fn derive(
        page: u32,
        primitives: &[Primitive],
        width: f64,
        height: f64,
        pdf: Option<&PdfInput>,
    ) -> Option<Self> {
        Self::derive_for_revision(
            page,
            primitives,
            width,
            height,
            pdf,
            ROTATED_CAPTIONS_REVISION,
        )
    }

    pub(crate) fn derive_for_revision(
        page: u32,
        primitives: &[Primitive],
        width: f64,
        height: f64,
        pdf: Option<&PdfInput>,
        revision: u8,
    ) -> Option<Self> {
        let pdf = pdf?;
        if pdf.route == PdfRoute::Raster
            || !pdf.raster_source_ids.is_empty()
            || !pdf.bands.is_empty()
        {
            return None;
        }
        let panels = authored_panel::detect(primitives, width, height)?;
        if !panel_sheet_scope::authorize(primitives, &panels, revision >= ROTATED_CAPTIONS_REVISION)
        {
            return None;
        }
        let mut result = Self {
            walls: Vec::with_capacity(panels.len()),
            nodes: Vec::with_capacity(2 * panels.len()),
            edges: Vec::with_capacity(panels.len()),
            decisions: Vec::with_capacity(panels.len()),
        };
        for (index, panel) in panels.into_iter().enumerate() {
            let id = format!("{PANEL_ID}{page}:{}", index + 1);
            let first = result.nodes.len();
            for position in [panel.start, panel.end] {
                result.nodes.push(Node {
                    id: format!("p{page}:node:{}", result.nodes.len() + 1),
                    position,
                    wall_ids: vec![id.clone()],
                    requires_review: true,
                });
            }
            // Never snap the source cuts between independently drawn panels.
            result.edges.push(Edge {
                start_node: first,
                end_node: first + 1,
                wall_ids: vec![id.clone()],
                opening_ids: vec![],
            });
            result.decisions.push(WallDecision {
                wall_id: id.clone(),
                status: WallStatus::Ready,
                reason: REASON,
                component_id: format!("p{page}:{id}"),
                component_wall_count: 1,
                junction_node_ids: vec![],
                support_wall_ids: vec![],
                support_source_ids: panel.source_ids.clone(),
                opening_ids: vec![],
                room_ids: vec![],
                placement_extent: None,
            });
            result.walls.push(Wall {
                id,
                page,
                start: panel.start,
                end: panel.end,
                thickness: panel.thickness,
                body: BodyEvidence::ParallelFaces,
                curve: None,
                source_ids: panel.source_ids,
                requires_review: true,
            });
        }
        Some(result)
    }

    pub(crate) fn finish(decisions: Vec<WallDecision>, page: &mut PageScan) -> Result<(), String> {
        page.placement_decisions = Some(decisions);
        page.finish_visibility = Some(FinishVisibility::unavailable());
        // A panel-layout drawing does not provide a complete building envelope.
        page.exterior_enclosures = Some(vec![]);
        page.exterior_connections = Some(super::connections::build_joined_panels(page)?);
        Ok(())
    }

    pub(crate) fn validate(&self, page: &PageScan) -> Result<(), String> {
        let nodes_match = self.nodes.len() == page.nodes.len()
            && self.nodes.iter().zip(&page.nodes).all(|(a, b)| {
                a.id == b.id
                    && a.position == b.position
                    && a.wall_ids == b.wall_ids
                    && a.requires_review == b.requires_review
            });
        let edges_match = self.edges.len() == page.edges.len()
            && self.edges.iter().zip(&page.edges).all(|(a, b)| {
                a.start_node == b.start_node
                    && a.end_node == b.end_node
                    && a.wall_ids == b.wall_ids
                    && a.opening_ids == b.opening_ids
            });
        if self.walls != page.walls
            || page.placement_decisions.as_ref() != Some(&self.decisions)
            || !nodes_match
            || !edges_match
            || page.withheld_walls.as_ref().is_none_or(|w| !w.is_empty())
            || !page.openings.is_empty()
            || !page.window_panes.is_empty()
            || !page.rooms.is_empty()
            || !page.room_connections.is_empty()
            || !page.room_annotations.is_empty()
            || !page.objects.is_empty()
            || !page.object_groups.is_empty()
            || !page.exterior_jamb_backings.is_empty()
            || page.finish_visibility.as_ref() != Some(&FinishVisibility::unavailable())
            || page
                .exterior_enclosures
                .as_ref()
                .is_none_or(|r| !r.is_empty())
        {
            return Err("panel layout geometry disagrees with native source witnesses".into());
        }
        // The shared integrity validator also checks the complete routing inventory.
        Ok(())
    }
}

pub(crate) fn claims_panel_placement(page: &PageScan) -> bool {
    page.walls.iter().any(|wall| wall.id.starts_with(PANEL_ID))
        || page
            .placement_decisions
            .iter()
            .flatten()
            .any(|d| d.reason == REASON)
}

pub(crate) fn connections(
    page: &PageScan,
    revision: u8,
) -> Result<super::connections::ConnectionPass, String> {
    if revision >= 73 {
        super::connections::build_joined_panels(page)
    } else {
        super::connections::build_panel_layout(page)
    }
}
