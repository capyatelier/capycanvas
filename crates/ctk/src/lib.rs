#![forbid(unsafe_code)]

pub mod a11y;
pub mod component;
pub mod dispatch;
pub mod glass;
pub mod hit;
pub mod motion;
pub mod palette;
pub mod placement;
pub mod popup;
pub mod retained;
pub mod sliders;
pub mod text_edit;
pub mod theme;
pub mod window_chrome;

pub use a11y::{FocusPriority, TreeBuilder};
pub use component::{
    Component, ComponentInput, Components, ScrollController, ScrollView, SliderController,
    SliderGroup, SliderHit,
};
pub use dispatch::{
    DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS, DEFAULT_DRAG_SLOP, EventResponse,
    GestureArbiter, GestureDecision, MouseButton, PointerEvent, PointerPhase, PointerSource,
    ScrollInput,
};
pub use glass::{GlassOwnership, GlassSurfaceState, StillBackdropRect};
pub use hit::{
    HitRegistry, MIN_SCROLLABLE_EXTENT, OwnedHits, RoutedHit, ScrollHitOffset, in_scroll_hit_range,
    select_scrollable_index,
};
pub use motion::{
    AnimationStepOutcome, CompositorMotionState, DirectGestureBinding, DirectScrollTarget,
    OpacityAnim, ScrollFlingAnim, SpringBubbleAnim, TransformAnim,
};
pub use palette::{PopupStyle, ResolvedColors, SliderStyle, WidgetStyle};
pub use placement::{Placement, PlacementAlign, PlacementRequest, PlacementSide, place_anchored};
pub use popup::{PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, PopupSceneProps};
pub use retained::{
    RetainedSubtree, SpliceOffsets, SubtreeBuilder, SubtreeSpliceTarget, SubtreeTransform,
    rect_bits,
};
pub use sliders::{
    AxisSliderProps, CompactSliderProps, LabeledSliderLayout, LabeledSliderProps,
    MAX_POOLED_VISIBLE_ROWS, MenuButtonLayout, MenuButtonProps, ScrollAreaKey, ScrollBinding,
    SeparatorProps, SliderId, ToggleSwitchProps, VIRTUAL_OVERSCAN_ROWS, slider_thumb_offset,
    visible_row_range,
};
pub use text_edit::{
    ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry, InlineTextEditor,
    KeyModifiers, KeyPress,
};
pub use theme::ThemeMetrics;
pub use window_chrome::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeInteraction, WindowChromeState, WindowCommand, WindowControlButton,
    WindowControlColors, WindowControlLabels, WindowControlMetrics, WindowControlsProps,
    concentric_window_radii,
};

#[cfg(test)]
mod tests;
