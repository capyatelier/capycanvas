#![forbid(unsafe_code)]

pub mod a11y;
pub mod anim;
pub mod component;
pub mod dispatch;
pub mod glass;
pub mod hit;
pub mod interaction;
pub mod layout;
pub mod motion;
pub mod placement;
pub mod popup;
pub mod retained;
pub mod sliders;
pub mod style;
pub mod text_edit;
pub mod tree;
pub mod window_chrome;

pub use a11y::{FocusPriority, TreeBuilder};
pub use anim::{AnimProp, Curve, Transition};
pub use component::{
    Component, ComponentInput, Components, ScrollController, ScrollView, SliderController,
    SliderGroup, SliderHit,
};
pub use dispatch::{
    DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS, DEFAULT_DRAG_SLOP, Effect, EventResponse,
    GestureArbiter, GestureDecision, MouseButton, PointerEvent, PointerPhase, PointerSource,
    ScrollInput,
};
pub use glass::StillBackdropRect;
pub use hit::{
    HitRegistry, HitShape, MIN_SCROLLABLE_EXTENT, OwnedHits, RoutedHit, ScrollHitOffset,
    in_scroll_hit_range, select_scrollable_index,
};
pub use interaction::Interaction;
pub use layout::{
    Flex, Grid, MAX_POOLED_VISIBLE_ROWS, Main, ScrollExtent, Size, Span, VirtualList, place,
    visible_rows,
};
pub use motion::{
    AnimTarget, Animation, AnimationStepOutcome, CompositorMotionState, DirectGestureBinding,
    DirectScrollTarget, ScrollFlingAnim,
};
pub use placement::{Placement, PlacementAlign, PlacementRequest, PlacementSide, place_anchored};
pub use popup::{PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, PopupView};
pub use retained::{
    RetainedSubtree, SpliceOffsets, SubtreeBuilder, SubtreeSpliceTarget, SubtreeTransform,
    rect_bits,
};
pub use sliders::{
    AxisSlider, CompactSlider, LabeledSlider, LabeledSliderLayout, MenuButton, MenuButtonLayout,
    ScrollAreaKey, ScrollBinding, Separator, ToggleSwitch, slider_thumb_offset,
};
pub use style::{
    BorderTokens, ColorTokens, ElevationTokens, IconTokens, MotionTokens, PopupStyle,
    RadiusTokens, SliderStyle, SpacingTokens, StateStyle, Tokens, TypeStyle, TypographyTokens,
    Variant, WidgetStyle,
};
pub use text_edit::{
    ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry, InlineEditorView,
    InlineTextEditor, KeyModifiers, KeyPress,
};
pub use tree::{
    DepGenerations, DepMask, Element, PaintCtx, PodDamageTracker, StableTransformPool, Widget,
    WidgetId, paint_widget,
};
pub use window_chrome::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeInteraction, WindowChromeState, WindowCommand, WindowControlButton,
    WindowControlColors, WindowControlLabels, WindowControlMetrics, WindowControls,
    concentric_window_radii,
};

#[cfg(test)]
mod tests;
