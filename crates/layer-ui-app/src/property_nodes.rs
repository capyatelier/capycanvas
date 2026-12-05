use ctk::{MountId, ScrollAreaKey};
pub use ctk::{SliderTransformBinding, TransformRegistry};
use layer_ui::Panel;

use crate::hit::DrawerId;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SliderId {
    ToolbarSize(u32),
    ToolbarStrength(u32),
    ToolSetting(&'static str),
    LayerOpacity(u64),
    LayerProperty { layer: u64, key: String },
    GradientPosition { target: layer_ui::GradientDestination, index: usize },
    ProofNumber(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PropertyTarget {
    Group(u32),
    CollapsedColumn(u32),
    Drawer(DrawerId),
    Bubble(u32),
    Scroll(ScrollAreaKey),
    SliderThumb(MountId, SliderId),
    LayerRow(MountId, u64),
}

pub type ScenePropertyNodes = TransformRegistry<PropertyTarget, (Panel, SliderId)>;
