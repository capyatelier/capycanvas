pub mod breadcrumb;
pub mod brush_library;
pub mod brush_slider;
pub mod bubble;
pub mod charts;
pub mod controls;
pub mod curve;
pub mod dock;
pub mod field;
pub mod form;
pub mod gallery;
pub mod header;
pub mod launch;
pub mod layer_row;
pub mod menu;
pub mod number_row;
pub mod panel_configuration;
pub mod panel_layout;
pub mod progress;
pub mod surface;
pub mod swipe;
pub mod tooltip;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ElementKind {
    TextRun, Slider, Toggle, Segmented, MenuButton, Icon, ListRow, Button, CustomDrawing, Separator,
}
