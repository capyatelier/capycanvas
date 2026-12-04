#![forbid(unsafe_code)]

pub mod a11y;
pub mod bench_scenes;
pub mod bubbles;
pub mod color_shaders;
pub mod drawers;
pub mod glass;
pub mod header;
pub mod hit;
pub mod host;
pub mod icons;
pub mod inventory;
pub mod panel_ctx;
pub mod panels;
pub mod popup;
pub mod property_nodes;
pub mod retained;
pub mod theme;
pub mod workspace;

pub use a11y::{apply_accessibility_action, build_tree_update};
pub use bench_scenes::{BenchmarkScene, g0_benchmark_scene, l1_benchmark_scene};
pub use bubbles::BRUSH_STAMP_TEXTURE_BASE;
pub use color_shaders::{
    ColorControlKind, GradientBarStop, GradientInterpolation, color_control_cmd,
    color_control_node_id, gradient_bar_cmd, gradient_bar_node_id, is_color_control_cmd,
    register_capy_render_nodes,
};
pub use drawers::measure_column_drawers_action;
pub use header::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlLabels, window_control_buttons, window_control_labels,
    window_control_metrics,
};
pub use hit::{
    ComponentKey, HitRegistry, HitTarget, SceneHits, TargetQuery, WindowCommand,
    WindowControlButton,
};
pub use host::{
    BuiltScene, DirectGestureBinding, DirectScrollTarget, UiEventOutcome, WorkspaceHost,
};
pub use ctk::{
    component, dispatch, motion, sliders, style, text_edit, window_chrome,
};
pub use inventory::{ElementKind, InventoryElement, PanelInventory, WorkspaceInventory};
pub use panel_ctx::scroll_keys;
pub use panels::layers::{LAYER_THUMB_POOL_CAPACITY, LAYER_THUMB_TEXTURE_BASE};
pub use panels::proof::{PROOF_DIAL_TEXTURE_EDGE, PROOF_DIAL_TEXTURE_ID};
pub use panels::{
    AppMsg, PanelDeps, PanelEventCtx, PanelMeasureContext, PanelRegistry, PanelView,
    measure_header_action, measure_panel_batch, registered_content_panels,
};
pub use popup::{AppPopupItemLayout, AppPopupKind, AppPopupModel};
pub use property_nodes::{PropertyTarget, ScenePropertyNodes, SliderId, SliderTransformBinding};
pub use theme::{CAPY_TOKENS, CapyTokens};

#[cfg(test)]
mod tests;
