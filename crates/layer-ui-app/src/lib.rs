#![forbid(unsafe_code)]

mod a11y;
mod bubbles;
mod dialogs;
mod drawers;
mod glass;
mod header;
mod hit;
mod host;
mod inventory;
mod overlays;
mod panel_ctx;
mod panels;
mod popup;
mod property_nodes;
mod retained;
mod scene;
mod targets;
mod workspace;
mod zoom;

pub use a11y::{DRAWING_CANVAS_NODE_ID, LAYERS_LIST_NODE_ID, LAYER_BLEND_NODE_ID, LAYER_RENAME_NODE_ID,
    ROOT_NODE_ID, HEADER_MENU_BASE, ZEN_NODE_ID, slider_node_id};
pub use bubbles::BRUSH_STAMP_TEXTURE_BASE;
pub use drawers::measure_column_drawers_action;
pub use hit::TargetQuery;
pub use host::{AppOutputOp, BuiltScene, UiEventOutcome, WorkspaceHost};
pub use inventory::{ElementKind, WorkspaceInventory};
pub use panels::layers::{LAYER_THUMB_POOL_CAPACITY, LAYER_THUMB_TEXTURE_BASE};
pub use panels::proof::{PROOF_DIAL_TEXTURE_EDGE, PROOF_DIAL_TEXTURE_ID};
pub use panels::{BRUSH_SWATCH_TEXTURE_BASE, COMPARISON_TEXTURE_IDS, SessionCommand, WAVEFORM_TEXTURE_ID, measure_header_action, measure_panel_batch};
pub use property_nodes::SliderId;

#[cfg(test)]
mod tests;
