#![forbid(unsafe_code)]
#![cfg_attr(test, allow(unused_must_use))]

mod a11y;
mod bubbles;
mod brush_library;
mod brush_settings;
mod calibration;
mod canvas_text;
mod dialogs;
mod drawers;
mod gallery;
mod header;
mod hit;
mod host;
mod inventory;
mod launch;
mod library_drag;
mod overlays;
mod panel_ctx;
mod panels;
mod phone;
mod popup;
mod property_nodes;
mod reading_popover;
mod retained;
mod scene;
mod set_list;
mod targets;
mod textures;
mod workspace;
mod zoom;

pub use a11y::{DRAWING_CANVAS_NODE_ID, LAYERS_LIST_NODE_ID, LAYER_BLEND_NODE_ID, LAYER_RENAME_NODE_ID,
    ROOT_NODE_ID, HEADER_MENU_BASE, ZEN_NODE_ID, divider_node_id, slider_node_id};
pub use dialogs::page_dialog_dismissal;
pub use drawers::measure_column_drawers_action;
pub use hit::TargetQuery;
pub use host::{AppOutputOp, BackGesture, BuiltScene, FileDrag, PresentedScene, UiEventOutcome, WorkspaceHost};
pub use inventory::{ElementKind, WorkspaceInventory};
pub use panels::layers::LAYER_THUMB_POOL_CAPACITY;
pub use panels::proof::PROOF_DIAL_TEXTURE_EDGE;
pub use panels::{SessionCommand, measure_header_action, measure_panel_batch};
pub use textures::{FontPictureDemand, FontPictureShown, FontPictureTexture, TextureNamespace, TileImage, TileImageRequest, gallery_thumb_key, gallery_thumb_stamp};
pub use property_nodes::SliderId;

pub fn command_modifiers(modifiers: ctk::KeyModifiers) -> layer_ui::Modifiers {
    layer_ui::Modifiers { command: modifiers.primary(), shift: modifiers.shift, alt: modifiers.alt }
}

pub(crate) fn command_shortcut(snap: &layer_ui::UiSnapshot, key: &ctk::KeyPress, command: layer_ui::CommandId) -> bool {
    key.name().is_some_and(|ctk::KeyName { name, latin }| {
        let chord = layer_ui::KeyChord::new(layer_ui::shortcut_key(&name, latin.as_deref()), command_modifiers(key.modifiers));
        snap.settings.settings.action_keys(&layer_ui::UiAction::Invoke { command }, snap.settings.platform).contains(&chord)
    })
}

#[cfg(test)]
mod tests;
