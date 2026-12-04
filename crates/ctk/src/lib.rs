#![forbid(unsafe_code)]

pub mod a11y;
pub mod anim;
pub mod component;
pub mod dispatch;
pub mod glass;
pub mod hit;
pub mod host;
pub mod interaction;
pub mod layout;
pub mod motion;
pub mod painter;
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
    SliderGroup, SliderHit, cancel_controls, controls_active, controls_direct_gesture,
    controls_revision,
};
pub use dispatch::{
    DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS, DEFAULT_DRAG_SLOP, DoubleClickTracker,
    Effect, EventResponse, GestureArbiter, GestureDecision, MouseButton, OptimisticDrag,
    PointerEvent, PointerPhase, PointerSource, ScrollInput, click_button_pointer,
};
pub use glass::{GlassOwnership, GlassSurfaceState, StillBackdropRect, clip_concentric_backdrops};
pub use hit::{
    HitRegistry, HitShape, MIN_SCROLLABLE_EXTENT, OwnedHits, RoutedHit, ScrollHitOffset,
    in_scroll_hit_range, live_scroll_hit_offsets, select_scrollable_index,
};
pub use host::{
    WindowOutcome, WindowShell, cancel_active_capture, close_menu_popup,
    dispatch_accessibility_action, dispatch_component_input, dispatch_leave,
    dispatch_pointer_event, open_menu_popup, popup_pointer_click,
};
pub use interaction::{Interaction, InteractionSnapshot};
pub use layout::{
    Flex, Grid, MAX_POOLED_VISIBLE_ROWS, Main, ScrollExtent, Size, Span, VirtualList, fit_strip,
    place, resize_rect_by_edges, strip_natural_width, visible_rows,
};
pub use motion::{
    AnimTarget, Animation, AnimationStepOutcome, CompositorMotionState, DirectGestureBinding,
    DirectScrollTarget, ScrollFlingAnim,
};
pub use painter::{PaintTarget, SubtreePaint, SubtreePainter};
pub use placement::{Placement, PlacementAlign, PlacementRequest, PlacementSide, place_anchored};
pub use popup::{
    ActionBarItem, ModalDialogButton, ModalDialogProps, PopupA11yIds, PopupItemLayout,
    PopupItemSpec, PopupKind, PopupModel, PopupStack, PopupView, SearchDialogIds,
    SearchDialogProps, paint_action_bar, paint_modal_dialog, paint_search_dialog,
    paint_toast_banner, toast_banner_rect,
};
pub use retained::{
    RetainedSubtree, SceneAssembly, SliderTransformBinding, SpliceOffsets, SubtreeBuilder,
    SubtreeSpliceTarget, SubtreeTransform, TransformRegistry, rect_bits,
};
pub use sliders::{
    AxisSlider, CompactSlider, DockTabItem, GripDots, LabeledSlider, LabeledSliderLayout,
    MenuButton, MenuButtonLayout, ScrollAreaKey, ScrollBinding, Separator, ToggleSwitch,
    connected_radii, emit_centered_icon, emit_centered_text, emit_dock_tab_bar,
    emit_document_tab_bar, emit_equal_tab_strip, emit_menu_bar, emit_pill_strip,
    emit_sheet_column, slider_thumb_offset,
};
pub use style::{
    BorderTokens, ColorTokens, ElevationTokens, IconNames, IconRole, IconTokens, MotionTokens,
    PopupStyle, RadiusTokens, SliderStyle, SpacingTokens, StateStyle, Tokens, TypeStyle,
    TypographyTokens, Variant, WidgetStyle,
};
pub use text_edit::{
    ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry, InlineEditorView,
    InlineTextEditor, KeyModifiers, KeyPress,
};
pub use tree::{
    DepGenerations, DepMask, Element, KeyedGenerations, PaintCtx, PodDamageTracker,
    StableTransformPool, Widget, WidgetId, hash_key, paint_widget,
};
pub use window_chrome::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeInteraction, WindowChromeState, WindowCommand, WindowControlA11yIds,
    WindowControlButton, WindowControlColors, WindowControlLabels, WindowControlLayout,
    WindowControlMetrics, WindowControls, concentric_window_radii, resolve_window_control_states,
};

#[cfg(test)]
mod tests;
