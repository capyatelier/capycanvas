#![forbid(unsafe_code)]

pub mod a11y;
pub mod anim;
pub mod async_results;
pub mod component;
pub mod coords;
pub mod dispatch;
pub mod drag;
pub mod drop;
pub mod epoch;
pub mod focus;
pub mod glass;
pub mod grid_reorder;
pub mod hit;
pub mod host;
pub mod interaction;
pub mod layout;
pub mod measure;
pub mod motion;
pub mod mount;
pub mod overlay;
pub mod paint;
pub mod placement;
pub mod pointer;
pub mod reorder;
pub mod retained;
pub mod scroll_swipe;
pub mod settle;
pub mod splitter;
pub mod style;
pub mod swipe;
pub mod text_edit;
pub mod tree;
pub mod update;
pub mod widget;
pub mod window_chrome;

pub use ctk_scene::{
    CanvasSurfacePlan, DismissPhase, PopupDecision, PopupPressState, SteerKey, SteerKeys, SteerTarget, SurfaceDecision,
    SurfaceEntry, SurfaceId, SurfaceOwner, SurfacePreset, SurfacePress, SurfacePressTarget, decide_ordinary_surfaces,
    decide_popups, decide_surfaces, resolve_close_ids,
};
pub use a11y::{FocusPriority, TreeBuilder};
pub use contact_gestures::{
    Axis as GestureAxis, CHORD_NS, DEFAULT_DOUBLE_TAP_NS, DEFAULT_HOLD_MS, DEFAULT_SLOP,
    EDGE_GRAB_DISTANCE, Intent as GestureIntent, MIN_DOUBLE_TAP_MS, MIN_DOUBLE_TAP_NS,
    Phase as GesturePhase, Policy as GesturePolicy, SecondTap, TransformAccum,
};
pub use contact_gestures::{EDGE_REACH, EdgeAxes, EdgeGrab, EdgeGrabProgress, EdgeReach, edge_claim, inward_edge_reach};
pub use async_results::{AsyncResult, AsyncResults};
pub use anim::{AnimProp, Curve, SPRING_EPSILON, SpringParams, Transition};
pub use settle::{DragGlide, DragSettle, DragVelocity, EdgeBackStep, EdgeBackTrack, EdgeReveal, FirstStopFling, GlideSpec, ReleaseHandoff, SCROLL_FLING_MAX, SettleSpec, SnapPoints, SwipeStep};
pub use splitter::Splitter;
pub use scroll_swipe::{GlideSource, SCROLL_GESTURE_GAP_NS, ScrollCoast, ScrollGesture, ScrollPacket, ScrollStep, ScrollSwipe};
pub use drag::{
    DirectDrag, DirectGlides, DirectStep, DirectSwipe, PageSwipeTrack, PullDragStep,
    SheetMotionMode, SheetTrack, SheetTrackStep, SwipeClaimStart, SwipeDirection,
    directional_swipe_claim,
};
pub use component::{
    BuildInputs, Component, ComponentInput, Components, Presence, ClaimProgress, ContactGesture, DirectionalClaim, DragClaim, GestureOffers, LayoutPhase, LeafOffers, ScrollController, ScrollEdgeMode, ScrollParent, ScrollParentDecl, ScrollParentStep, ScrollView, SliderController, wheel_delta,
    SliderGroup, SliderHit, controls_revision,
};
pub use coords::{
    ControlLocal, DisplayDensity, OutputScale, PhysicalPx, Point, PopupLocal, TextScale, WindowLogical,
};
pub use dispatch::{
    CONTROL_DOUBLE_TAP_DIST, CaptureCursorPolicy, CaptureTransition, ContactArbiter, ContactDevice, ContactLane,
    DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS, DoubleClickPolicy, DrawingHand, Effect,
    LARGE_CONTROL_DOUBLE_TAP_DIST, LEFT_HAND_ZONE_END_DEG, LEFT_HAND_ZONE_START_DEG, MouseButton, MultiTap,
    NOMINAL_PT_PER_MM, AckedSeq, OptimisticValue, ActivateOn, Activation, PALM_ZONE_RADIUS_MM,
    PALM_ZONE_SHORT_SIDE_FRACTION, PEN_TILT_HAND_THRESHOLD_RAD, PalmGeometry, PalmPolicy,
    PalmTouch, PenHandoffSource, PenTouchAction, ContainerDrag, ContainerHandle, PointerEvent, PointerPhase, PointerSource, PressId, PressMap, RIGHT_HAND_ZONE_END_DEG,
    RIGHT_HAND_ZONE_START_DEG, ScrollInput, TapBinding, TapRole, TouchDecision, TouchRisk,
    UNKNOWN_HAND_ZONE_END_DEG, UNKNOWN_HAND_ZONE_START_DEG, button_pointer_update, click_button_pointer, press_hold_update,
};
pub use epoch::{
    DesiredPlatformState, Epoch, PlatformDiff, PlatformReconciler, PopupSlot, PopupSurfaceSpec, ShellEpochs,
    Tracked,
};
pub use focus::{
    EscapeAction, FocusEntry, FocusManager, FocusModality, FocusScopeId, FocusScopeKind, ModalFocus,
};
pub use drop::{DropHover, drop_target_at};
pub use measure::MeasuredSurfaces;
pub use hit::{
    HitRegistry, HitShape, MIN_SCROLLABLE_EXTENT, OwnedHits, PresentedScroll, PressHitKind, ResolvedPress, RoutedHit, ScrollHitOffset,
    ScrollBindings, SurfaceShape, SurfaceSlot, in_scroll_hit_range, select_scrollable_index,
};
pub use host::{
    EdgeClaim, EventOutcome, PressSurfaces, PrimaryInput, SCROLLBAR_FADE_DELAY_NS, SCROLLBAR_FADE_NS, ScrollbarReveal, TimerDispatch, WindowOutcome, WindowShell, cancel_active_capture, cancel_matching_captures, cancel_press_capture, close_menu_popup,
    dispatch_accessibility_action, dispatch_bound_pointer_begin, dispatch_component_input, dispatch_leave, dispatch_wheel,
    dispatch_pointer_event, dispatch_secondary_click, dispatch_timers, hover_popup_group, open_menu_popup,
    popup_pointer_click, popup_touch_action, step_popup_group,
};
pub use interaction::{Interaction, InteractionSnapshot};
pub use layout::{
    Flex, Grid, ListRow, ListRowScope, ListRows, MAX_POOLED_VISIBLE_ROWS, Main, OverflowCell, OverflowRows, ScrollExtent, Size, Span, VirtualList, fit_strip,
    grid_nav, place, resize_rect_by_edges, strip_natural_width, visible_rows, wrap,
};
pub use motion::{
    AnimationStepOutcome, CompositorMotionState, DeclaredLiveTranslation, DeclaredOpacity,
    DeclaredScale, DeclaredSettleTranslation, DeclaredTranslation, DirectScrollTarget,
    ScrollFlingAnim,
};
pub use mount::{HitKey, LocalHit, LocalHitId, MountGeneration, MountId, MountRegistry, MountedPartBuilder, MountedParts, PartTable, Target};
pub use style::{PageLayerMotion, PageShow, PageSlide, PageSwipeHandoff};
pub use overlay::{
    AlertContent, AlertSpacing, AlertWidths, ChoiceIndicator, DialogAlign, DialogFooter, DialogFrame, DialogHeaderBar, DialogHeaderButton,
    DialogKey, DialogLayout, DialogMotion, DialogPage, DialogPull, DialogResponse, PageScope, PageSlideClock, PageStack, PageSwipe, Presented, StackCover, StackLook, StackTransition, DialogScrollArea, DialogSlot, DialogSurface, MenuKeyOutcome, MenuPopup, MenuTouchAction, PopupA11yIds,
    MorphFace, MorphSample, PopupFade, PopupGroup, PopupItemLayout, PopupItemSpec, PopupPicture, PopupKind, PopupModel, PopupTrigger, TriggerPress, InlineMenu, InlineMenuKey, InlineMenuNav, Popover, PopoverBlock, PopoverMenu, PopoverSurface, PopupStack, RectMorph, HeroPose, ScreenSwitch, ScreenSwitchSample, ScreenTarget, ScrubSample, next_popover_id,
    SearchDialog, SearchDialogIds, SearchDialogState, SearchKeyAction, SearchList, SearchListEvent, SearchListPlace, SearchResult, SearchResultsScroll, SurfaceMorph, TOOLTIP_DELAY_NS,
    TimedOutcome, TimedSurface, ToastBanner, TooltipContent, TooltipPhase, TooltipPopup, TooltipRow, dialog_key, toast_banner_rect,
};
pub use paint::{
    ActiveScroll, Element, GlassArcSpec, GlassRailSpec, MotionContent, MotionStandIn, PaintCtx, RetainedLayerScope, RingArcSpec,
    ScrollGuard, ScrollScope, ScrollSpec,
};
pub use placement::{Placement, PlacementAlign, PlacementRequest, PlacementSide, place_anchored};
pub use pointer::{
    CURSOR_DEVICES, CursorDecision, CursorDevice, CursorRole, HoverCursors, LONG_PRESS_NS, LongPressEvent, SecondaryClickEvent, allows_drag_scroll,
    allows_hover, allows_long_press, resolve_cursor,
};
pub use grid_reorder::{Arrangement, GridDrag, GridEvent, GridHit, GridStep, locate_grid, locate_visible_slot, slide_rect};
pub use reorder::{CopyBadge, DropIndicator, DropSlot, GhostScope, Pickup, PickupGhost, PullOut, PullStep, RemoveTarget, ReorderDrag, ReorderStep, SLOT_REST_NS, SPRING_LOAD_NS, SpringLoad, StackDropZone, drop_slot, reorder_index};
pub use retained::{
    RetainedSubtree, SceneAssembly, SpliceOffsets, SubtreeBuilder,
    SubtreeSpliceTarget, SubtreeTransform, rect_bits,
};
pub use style::{
    Border, BorderTokens, BoxShadow, BuildMeasureCtx,
    ButtonCatalog, ButtonStyle, CachedTextMeasurer, CheckboxCatalog, CheckboxStyle, ColorTokens,
    ControlTransitions, DefaultButtonClass, DefaultClass, DefaultDialogClass,
    DefaultSliderClass, DefaultSurfaceClass, DefaultTabBarClass, DefaultTheme, DefaultToastClass,
    DefaultWindowControlClass, DialogCatalog, DialogStyle, ElevationTokens, FocusRing,
    GlassSurfaceStyle, IconNames, IconRole, IconTokens, Lerp, ListMotion, MenuButtonCatalog, MenuButtonMetrics, MenuButtonStyle,
    MenuCatalog, MenuCheckRow, MenuStyle, MotionTokens, ParleyTextMeasurer, PopupMotion, PressStyle, RadiusTokens, ReorderCatalog, ReorderStyle, ScrollbarCatalog,
    ScrollbarStyle, SegmentedCatalog, SegmentedStyle, SeparatorCatalog, SeparatorStyle, Shadow, SharedElementMotion,
    SliderCatalog, SliderStyle, SpacingTokens, StyleTweens, SurfaceCatalog, SurfaceFrame, SurfaceMotion, SurfaceTone,
    ContrastFill, TabBarCatalog, TabBarStyle, TextInputCatalog, TextInputStyle, TextMeasureCache, ToastCatalog,
    ToastStyle, ToggleCatalog, ToggleStyle, Tokens, TooltipCatalog, TooltipStyle, TypeStyle,
    TypographyTokens, WindowControlsCatalog, WindowControlsStyle, estimate_text_width,
    with_shared_measurer,
};
pub use swipe::{SwipeReveal, claims_swipe, swipe_progress};
pub use text_edit::{
    ClipboardCommand, ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry, InlineTextEditor,
    HeldKey, KeyEnd, KeyEvent, KeyModifiers, KeyName, KeyPhase, KeyPress, KeyRepeat, ModifierKeys, ModifierReports, PrimaryModifier,
    keysym_eq_ignore_case,
};
pub use tree::{
    PodDamageTracker, StableTransformPool, WidgetId,
    hash_key,
};
pub use update::{NativeSerial, OutcomeOp, PressAuthority, PressGrant, Update, UpdateOp};
pub use widget::number_field::{
    NumberFieldPolicy, NumericBarGesture, NumericControlAction, NumericControlsState, NumericControlsUpdate, step_numeric_key,
    NumericDialBegin, NumericFieldBegin, NumericRangeBegin,
};
pub use widget::{
    SearchToggle,
    AxisSlider, Button, Checkbox, CompactSlider, Dial, DialOutcome, DialState, DialStyle,
    DockTabBar, DockTabItem, DocumentTabBar, EqualTabStrip, GripDots, IconButton, LabeledSlider,
    LabeledSliderLayout, LinearNumberPolicy, MenuBar, MenuButton, MenuButtonLayout,
    NumberFieldOutcome, NumberFieldState, NumberReadout, NumberReadoutStyle, PaintedButton, PillStrip,
    RANGE_SLIDER_INSET, READOUT_PAD_X, RangeSlider, RangeSliderLayout, RangeSliderOutcome,
    RangeSliderState, RangeSliderStyle, ScrollAreaKey, ScrollBinding, Scrollbar, ScrubDrag,
    SegmentedControl, SegmentedItem, SegmentedOptions, Separator, SheetColumn, SliderRowSlots, TabBar, TextField,
    TextFieldEvent, TextFieldKind, TextFieldView, TextInput, ToggleSwitch, connected_radii, slider_thumb_offset,
};
pub use window_chrome::{
    BREEZE_WINDOW_CORNER_RADIUS, CornerRadii, EdgeInsets, FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities, WindowConventions,
    WindowChromeInteraction, WindowChromeState, WindowCommand,
    CAPTION_BUTTON_MAX_HEIGHT, CAPTION_BUTTON_WIDTH, WindowControlButton, WindowControlLabels, WindowControlLayout, WindowControlMetrics, WindowControlOrder, WindowControlShape,
    WindowControls, WindowInsets, concentric_window_radii,
};

#[cfg(test)]
mod tests;
