//! Shared, toolkit-independent workspace publication contract.
//!
//! A consumer retains the models at `model_revision`. When that revision changes
//! it fetches the normal layout/content models before applying this presentation.
//! Otherwise it applies only absolute geometry at placement/draw time. Intermediate
//! presentations may be replaced; input actions and gesture completion may not.
//! This avoids a chain of deltas and keeps cancellation/undo in UiSession.
//!
//! `revision` orders presentations; `model_revision` identifies all retained UI
//! models, including content and settings, not just docking topology. Apply a
//! presentation only against its matching model revision. Host visibility changes
//! require a model refresh; layout-aware consumers may retain viewport content.
//! Native transports include this object as `workspace_update` in both full
//! snapshots and geometry-only packets; camera data can accompany either.
//!
//! Layout-aware consumers may additionally retain controls at `content_revision`.
//! NativeHost::take_layout_update_bytes opts into packets containing `layout`,
//! `workspace_layout`, `camera`, and `panel_measurements` when only viewport
//! dimensions or reflow measurements changed. Replace those absolute fields
//! against matching content_revision before advancing model_revision.
//! `workspace_layout` replaces
//! bands, floating groups, collapsed columns, column_stacks, fit_tab_groups and
//! fit_height_groups in the retained workspace. This is live gesture state, not
//! a persistence request. `header_presentation` separately publishes transient
//! measured header bounds. Collapse/expand, content edits, completion and
//! cancellation still publish full models. Consumers of take_update_bytes
//! refresh all models at each model_revision.
//!
//! Capture tab slots/clip with BeginTabDrag and publish displayed drawer bounds
//! with MeasureColumnDrawers. Tab presentation moves drawings, not the frozen
//! insertion slots. Group placement moves native hit/clip/overview allocations
//! together. Frontends retain native-resolution rendering; this contract carries
//! neither screenshots nor resampled control textures.
use crate::{Bounds, DropHint, Panel, TabDragPreview};
use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct WorkspaceUpdate {
    pub revision: u64,
    pub model_revision: u64,
    /// Opt-in layout consumers retain controls/resources at this revision, but
    /// must apply the accompanying resolved layout when model_revision changes.
    /// Other consumers refresh all models at model_revision.
    pub content_revision: u64,
    /// None ends the presentation, including cancellation and undo/redo.
    pub drag: Option<WorkspaceDragPresentation>,
    pub canvas_bar: Option<crate::CanvasBarPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_bar: Option<crate::CanvasBarPresentation>,
}

/// Absolute reflow publication shared by native transports and Wasm. Apply only
/// against retained models with the matching `content_revision`. This borrows
/// the live workspace, excluding panel definitions and all editor content.
#[derive(Serialize)]
pub struct WorkspaceLayoutUpdate<'a> {
    pub workspace_update: WorkspaceUpdate,
    pub layout: crate::ResolvedLayout,
    pub workspace_layout: WorkspaceLayoutState<'a>,
    pub header_presentation: &'a crate::HeaderPresentation,
    // Work area changes without a camera navigation revision.
    pub camera: &'a crate::Camera,
    pub panel_measurements: &'a [crate::PanelMeasurement],
}

#[derive(Serialize)]
pub struct WorkspaceLayoutState<'a> {
    pub bands: &'a [crate::DockBand],
    pub floating: &'a [crate::FloatingGroup],
    pub collapsed: &'a [crate::CollapsedColumn],
    pub column_stacks: &'a [crate::ColumnStack],
    pub fit_tab_groups: &'a [u32],
    pub fit_height_groups: &'a [u32],
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceDragPresentation {
    pub item: crate::DockItem,
    pub position: [f32; 2],
    pub group: Option<WorkspaceGroupPosition>,
    pub tab: Option<WorkspaceTabPresentation>,
    pub drop_hint: Option<DropHint>,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceGroupPosition {
    pub id: u32,
    /// Absolute displayed bounds, potentially outside the viewport during a
    /// drag. Hosts clip these without fitting or resizing the retained child.
    /// The ordinary layout supplies fitted geometry on completion/cancellation.
    pub bounds: Bounds,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceTabPresentation {
    pub group: u32,
    pub panel: Panel,
    pub clip: Bounds,
    pub source: Bounds,
    pub preview: TabDragPreview,
}
