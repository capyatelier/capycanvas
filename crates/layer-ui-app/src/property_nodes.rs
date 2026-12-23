use ctk::{MountId, ScrollAreaKey};

use crate::hit::DrawerId;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SliderId {
    ToolbarSize(u32),
    ToolbarStrength(u32),
    ToolSetting(&'static str),
    Configuration(layer_ui::PanelControl),
    LayerOpacity(u64),
    LayerProperty { layer: u64, key: String },
    GradientPosition { target: layer_ui::GradientDestination, index: usize },
    ProofNumber { key: &'static str, document_epoch: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PropertyTarget {
    Group(u32),
    CollapsedColumn(u32),
    Drawer(DrawerId),
    DrawerFade(DrawerId),
    SettingsBarFace,
    Bubble(u32),
    Scroll(ScrollAreaKey),
    SliderThumb(MountId, SliderId),
    SliderMirror(MountId, SliderId),
    CameraSlider(crate::zoom::CameraField),
    FormSlider(u64),
    ListRow(MountId, u64),
    Surface(accesskit::NodeId),
    BarEditor,
    DialogPage(accesskit::NodeId),
    PageLayer(u64),
    PhoneSheet,
    PhoneMenuContent,
    PhoneSliders,
    PhoneNameBarLabel,
    PhoneNameBarDot,
}
