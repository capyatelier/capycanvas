#![forbid(unsafe_code)]

pub mod a11y;
pub mod bubbles;
pub mod drawers;
pub mod glass;
pub mod header;
pub mod hit;
pub mod host;
pub mod inventory;
pub mod overlays;
pub mod panel_ctx;
pub mod panels;
pub mod popup;
pub mod property_nodes;
pub mod retained;
mod scene;
pub mod targets;
pub mod workspace;

pub use a11y::{apply_accessibility_action, build_tree_update};
pub use bubbles::BRUSH_STAMP_TEXTURE_BASE;
pub use ctk::{component, dispatch, motion, style, text_edit, window_chrome};
pub use drawers::measure_column_drawers_action;
pub use header::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlLabels, window_control_buttons, window_control_labels,
    window_control_metrics,
};
pub use hit::{
    ComponentKey, DrawerId, HitRegistry, PanelSlot, SceneHits, TargetQuery, WindowCommand,
    WindowControlButton,
};
pub use host::{
    AppOutputOp, BuiltScene, DirectGestureBinding, DirectScrollTarget, SystemStatus, UiEventOutcome,
    WorkspaceHost, waveform_cache_key,
};
pub use inventory::{ElementKind, InventoryElement, PanelInventory, WorkspaceInventory};
pub use layer_ui_kit::color_shaders::{
    self, ColorControlKind, GradientBarDraw, GradientBarStop, GradientInterpolation,
    color_control_cmd, color_control_node_id, gradient_bar_cmd, gradient_bar_node_id,
    is_color_control_cmd, register_capy_render_nodes,
};
pub use layer_ui_kit::icons;
pub use layer_ui_kit::theme::{self, CAPY_METRICS, CapyMetrics, CapyTheme};
pub use panel_ctx::scroll_keys;
pub use panels::layers::{LAYER_THUMB_POOL_CAPACITY, LAYER_THUMB_TEXTURE_BASE};
pub use panels::proof::{PROOF_DIAL_TEXTURE_EDGE, PROOF_DIAL_TEXTURE_ID};
pub use panels::{
    AppIntent, BRUSH_SWATCH_TEXTURE_BASE, PanelDeps, PanelEvent, PanelEventCtx, PanelMeasureContext,
    PanelModule, PanelPart, PanelRegistry, WAVEFORM_TEXTURE_ID, measure_header_action,
    measure_panel_batch, registered_content_panels,
};
pub use popup::{AppPopupItemLayout, AppPopupKey, AppPopupKind, AppPopupModel};
pub use property_nodes::{PropertyTarget, ScenePropertyNodes, SliderId, SliderTransformBinding};

#[cfg(test)]
mod tests;
