use ctk::ScrollAreaKey;
pub use ctk::{SliderTransformBinding, TransformRegistry};
use layer_ui::Panel;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SliderId {
    ToolbarSize(u32),
    ToolbarStrength(u32),
    ToolSetting(&'static str),
    LayerOpacity(u64),
    LayerProperty { layer: u64, key: String },
    ProofNumber(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PropertyTarget {
    Group(u32),
    CollapsedColumn(u32),
    Drawer(u32),
    Bubble(u32),
    Scroll(ScrollAreaKey),
    SliderThumb(Panel, SliderId),
    LayerRow(u64),
}

pub type ScenePropertyNodes = TransformRegistry<PropertyTarget, (Panel, SliderId)>;
