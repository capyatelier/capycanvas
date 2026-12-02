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

pub use a11y::{BuiltTree, FocusPriority, NodeOwners, Region, TreeBuilder};
pub use component::{
    Component, ScrollController, ScrollView, SliderController, SliderGroup, SliderHit,
    slider_fraction,
};
pub use dispatch::{
    ActiveCapture, CaptureAction, DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS,
    DEFAULT_DRAG_SLOP, EventResponse, GestureArbiter, GestureDecision, InputDispatcher,
    MouseButton, PointerEvent, PointerPhase, PointerSource, ScrollInput,
};
pub use glass::{GlassOwnership, GlassSurfaceId, GlassSurfaceState, StillBackdropRect};
pub use hit::{
    HitEntry, HitRegistry, HitShape, MIN_SCROLLABLE_EXTENT, OwnedHits, RoutedHit,
    SCROLL_HIT_OVERSCAN_PX, ScrollHitOffset, circle_contains, in_scroll_hit_range,
    select_scrollable_index,
};
pub use motion::{
    AnimationStepOutcome, BUBBLE_SPRING_STEP_S, CompositorMotionState, DirectGestureBinding,
    DirectScrollTarget, OpacityAnim, ScrollFlingAnim, SpringBubbleAnim, TransformAnim,
    ZEN_FADE_DURATION_NS,
};
pub use palette::{PopupStyle, ResolvedColors, SliderStyle, WidgetStyle};
pub use placement::{
    Placement, PlacementAlign, PlacementRequest, PlacementSide, clamp_to_viewport,
    normalize_anchor, place_anchored,
};
pub use popup::{PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, paint_popup_scene};
pub use retained::{
    RetainedSubtree, SpliceOffsets, SubtreeBuilder, SubtreeCache, SubtreeSpliceTarget,
    SubtreeTransform, rect_bits, write_transform_node,
};
pub use sliders::{
    LabeledSliderLayout, MAX_POOLED_VISIBLE_ROWS, MenuButtonLayout, NavigatorOverviewSpec,
    ScrollBinding, ScrollKey, SliderId, VIRTUAL_OVERSCAN_ROWS, paint_axis_slider,
    paint_compact_slider, paint_labeled_slider, paint_menu_button, paint_separator,
    paint_toggle_switch, slider_thumb_offset, visible_row_range,
};
pub use text_edit::{
    ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry, InlineTextEditor,
    KeyModifiers, KeyPress,
};
pub use theme::ThemeMetrics;
pub use window_chrome::{
    DOUBLE_CLICK_DIST, DOUBLE_CLICK_MS, DOUBLE_CLICK_NS, FLOATING_WINDOW_CORNER_RADIUS,
    TiledEdges, WINDOW_CONTROL_SPACING, WINDOW_DRAG_SLOP, WindowCapabilities,
    WindowChromeInteraction, WindowChromeState, WindowCommand, WindowControlButton,
    WindowControlColors, WindowControlLabels, WindowControlMetrics, concentric_window_radii,
    paint_window_controls,
};

#[cfg(test)]
mod tests;
