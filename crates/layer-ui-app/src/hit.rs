use layer_ui::{
    ApplicationMenu, Axis, CanvasBarContext, CloseDecision, ColorShape, ColorSlot,
    HeaderItem, LayerAction, NumericControl, Panel, ResizeEdge, ToolbarControl, UiAction,
};
use ctk_scene::{Rect, ScrollId, TransformId};
use ctk::{HitRegistry as GenericHitRegistry, OwnedHits, ScrollAreaKey, ScrollHitOffset};
use crate::SliderId;
pub use ctk::{WindowCommand, WindowControlButton};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetQuery {
    WindowControl(WindowControlButton),
    HeaderDrag,
    CloseConfirm(CloseDecision),
    WorkspaceClose { discard: bool },
    CommandSearch,
    CanvasViewInfo,
    Zen,
    MainMenu,
    Menu(ApplicationMenu),
    PopupMenu,
    PopupTooltip,
    LayerRenameInput,
    SizeSlider,
    OpacitySlider,
    LayerOpacitySlider,
    BrushesList,
    LayersList,
    ProofDial,
    ColorWheel,
    ColorHdrArc,
    ColorSlot(ColorSlot),
    ColorSwap,
    NavigatorOverview,
    LayerRow(u64),
    RightColumnEdge,
    Drawer,
    DrawerGrip(Panel),
    GroupGrip(Panel),
    Grip(Panel),
    Tab(Panel),
    Collapsed(Panel),
    Bubble(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentKey {
    Header,
    Bridges,
    CollapsedColumn(u32),
    Group(u32),
    Workspace,
    DropHint,
    Drawer(u32),
    Bubble(u32),
    Canvas,
    Popups,
    Panel(Panel),
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitTarget {
    HeaderDragRegion,
    WindowControl { button: WindowControlButton },
    CloseConfirmBackdrop,
    CloseConfirmAction { id: u32, decision: CloseDecision },
    WorkspaceCloseRecoveryBackdrop,
    WorkspaceCloseRecoveryAction { discard: bool },
    ZenButton,
    HeaderMenuButton { menu: ApplicationMenu },
    HeaderItem { id: u32, item: HeaderItem },
    DrawingTab { id: String },
    WorkspaceSwitch { id: String },
    CommandSearchBackdrop,
    CommandSearchInput,
    CommandSearchClose,
    CommandSearchResult { index: usize, id: String, enabled: bool },
    CanvasBarAction { context: CanvasBarContext, action: UiAction, enabled: bool },
    GroupBody { group: u32, panel: Panel, transform_id: TransformId },
    GroupGrip { group: u32, panel: Panel, transform_id: TransformId },
    PanelTab { group: u32, panel: Panel, index: usize, transform_id: TransformId },
    ToolbarTile { panel: Panel, tile_id: u32, control: ToolbarControl },
    CollapsedColumnBody { column: u32, transform_id: TransformId },
    CollapsedColumnGrip { column: u32, transform_id: TransformId },
    CollapsedColumnIcon { column: u32, group: u32, panel: Panel },
    Divider { id: u32, band: bool, axis: Axis },
    FloatingResize { group: u32, edge: ResizeEdge },
    DrawerBackdrop,
    DrawerBody { drawer_key: u32, transform_id: TransformId },
    BubbleFace { id: u32, transform_id: TransformId },
    BubbleRing { id: u32, ring_index: usize },
    BubbleBead { id: u32, bead_index: usize },
    BubbleHistoryHalf { id: u32, index: usize },
    Slider {
        panel: Panel,
        id: SliderId,
        transform_id: TransformId,
        track_offset: Rect,
        vertical: bool,
        numeric: NumericControl,
        value: f32,
    },
    ScrollArea { key: ScrollAreaKey, transform_id: TransformId, max_scroll_y: f32 },
    ActionButton { action: UiAction },
    CircleActionButton { action: UiAction },
    LayerRow {
        id: u64,
        transform_id: TransformId,
        row_offset_x: f32,
        row_width: f32,
        can_swipe_left: bool,
        right_swipe: Option<LayerAction>,
    },
    LayerRenameInput { id: u64 },
    ProofDial { size: f32 },
    CurvePlot { layer_id: u64, key: String, label: String, epoch: u64 },
    ColorWheelStage {
        stage_size: f32,
        wheel_offset: [f32; 2],
        wheel_size: f32,
        shape: ColorShape,
        hdr_range: Option<[f32; 2]>,
        hdr_sensitive: bool,
    },
    NavigatorOverview,
    PopupItem { index: usize },
}

pub type HitRegistry = GenericHitRegistry<HitTarget>;
pub type SceneHits = OwnedHits<HitTarget, ComponentKey>;

pub fn hit_test_scroll(hits: &SceneHits, point: [f32; 2]) -> Option<(ComponentKey, ScrollAreaKey, ScrollId, TransformId, f32, Rect)> {
    hits.hit_test_scroll_viewport(point, |&owner, target, scroll_id, rect| match target {
        HitTarget::ScrollArea { key, transform_id, max_scroll_y } => {
            Some((*max_scroll_y, (owner, *key, scroll_id, *transform_id, *max_scroll_y, rect)))
        }
        _ => None,
    })
}

pub fn hit_test_slider(hits: &SceneHits, point: [f32; 2]) -> Option<(&SliderId, TransformId, Rect, bool)> {
    hits.hit_test_matching(point, |rect, _, target| match target {
        HitTarget::Slider { id, transform_id, track_offset, vertical, .. } => {
            Some((id, *transform_id, track_offset.translate(rect.x, rect.y), *vertical))
        }
        _ => None,
    })
}

pub fn hit_test_movable_panel(hits: &SceneHits, point: [f32; 2]) -> Option<(u32, TransformId, Rect)> {
    hits.hit_test_matching(point, |rect, _, target| match target {
        HitTarget::GroupGrip { group, transform_id, .. }
        | HitTarget::PanelTab { group, transform_id, .. }
        | HitTarget::GroupBody { group, transform_id, .. } => Some((*group, *transform_id, *rect)),
        _ => None,
    })
}

pub fn hit_test_layer_row_scrolled(hits: &SceneHits, point: [f32; 2], scrolls: &[ScrollHitOffset]) -> Option<(u64, Rect)> {
    hits.hit_test_scrolled_with(point, scrolls, |_, _, target, rect, _| match target {
        HitTarget::LayerRow { id, row_offset_x, row_width, .. } => {
            Some((*id, Rect::new(rect.x + row_offset_x, rect.y, *row_width, rect.height)))
        }
        _ => None,
    })
}
