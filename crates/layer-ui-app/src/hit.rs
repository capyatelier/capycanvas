use std::ops::{Deref, DerefMut};

use layer_ui::{
    ApplicationMenu, Axis, Bounds, CanvasBarContext, CloseDecision, ColorShape, HeaderItem,
    LayerAction, NumericControl, Panel, ResizeEdge, ToolbarControl, UiAction,
};
use ctk_scene::{HitTestRegions, NodeId, Rect, ScrollId, TransformId};
use ctk::{
    HitRegistry as GenericHitRegistry, OwnedHits, ScrollHitOffset, ScrollKey, SliderId,
    select_scrollable_index,
};
pub use ctk::{WindowCommand, WindowControlButton};

use crate::panel_ctx::scroll_keys;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentKey {
    Header,
    Workspace,
    Panel(Panel),
    Bubble(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitTarget {
    HeaderDragRegion,
    WindowControl {
        button: WindowControlButton,
    },
    CloseConfirmBackdrop,
    CloseConfirmAction {
        id: u32,
        decision: CloseDecision,
    },
    WorkspaceCloseRecoveryBackdrop,
    WorkspaceCloseRecoveryAction {
        discard: bool,
    },
    ZenButton,
    HeaderMenuButton {
        menu: ApplicationMenu,
    },
    HeaderItem {
        id: u32,
        item: HeaderItem,
    },
    DrawingTab {
        id: String,
    },
    WorkspaceSwitch {
        id: String,
    },
    CommandSearchBackdrop,
    CommandSearchInput,
    CommandSearchClose,
    CommandSearchResult {
        index: usize,
        id: String,
        enabled: bool,
    },
    CanvasBarAction {
        context: CanvasBarContext,
        action: UiAction,
        author_id: String,
        label: String,
        enabled: bool,
        checkable: bool,
        selected: bool,
    },
    GroupBody {
        group: u32,
        panel: Panel,
        transform_id: TransformId,
    },
    GroupGrip {
        group: u32,
        panel: Panel,
        transform_id: TransformId,
    },
    PanelTab {
        group: u32,
        panel: Panel,
        index: usize,
        tab_clip: Bounds,
        transform_id: TransformId,
    },
    ToolbarTile {
        panel: Panel,
        tile_id: u32,
        control: ToolbarControl,
    },
    CollapsedColumnBody {
        column: u32,
        transform_id: TransformId,
    },
    CollapsedColumnGrip {
        column: u32,
        transform_id: TransformId,
    },
    CollapsedColumnIcon {
        column: u32,
        group: u32,
        panel: Panel,
    },
    Divider {
        id: u32,
        band: bool,
        axis: Axis,
    },
    FloatingResize {
        group: u32,
        edge: ResizeEdge,
    },
    DrawerBackdrop,
    DrawerBody {
        drawer_key: u32,
        transform_id: TransformId,
    },
    BubbleFace {
        id: u32,
        transform_id: TransformId,
    },
    BubbleRing {
        id: u32,
        ring_index: usize,
    },
    BubbleBead {
        id: u32,
        bead_index: usize,
    },
    BubbleHistoryHalf {
        id: u32,
        index: usize,
    },
    Slider {
        id: SliderId,
        transform_id: TransformId,
        track: Rect,
        vertical: bool,
        numeric: NumericControl,
        value: f32,
    },
    ScrollArea {
        key: ScrollKey,
        scroll_id: ScrollId,
        transform_id: TransformId,
        max_scroll_y: f32,
    },
    ActionButton {
        action: UiAction,
    },
    CircleActionButton {
        action: UiAction,
    },
    LayerRow {
        id: u64,
        transform_id: TransformId,
        row_rect: Rect,
        can_swipe_left: bool,
        right_swipe: Option<LayerAction>,
    },
    LayerRenameInput {
        id: u64,
    },
    ProofDial {
        rect: Rect,
        size: f32,
    },
    CurvePlot {
        layer_id: u64,
        key: String,
        label: String,
        epoch: u64,
        rect: Rect,
    },
    ColorWheelStage {
        stage_rect: Rect,
        stage_size: f32,
        wheel_rect: Rect,
        wheel_size: f32,
        shape: ColorShape,
        hdr_range: Option<[f32; 2]>,
        hdr_sensitive: bool,
    },
    NavigatorOverview {
        rect: Rect,
    },
}

impl HitTarget {
    pub fn default_owner(&self, panel_hint: Option<Panel>) -> ComponentKey {
        match self {
            Self::HeaderDragRegion
            | Self::WindowControl { .. }
            | Self::ZenButton
            | Self::HeaderMenuButton { .. }
            | Self::HeaderItem { .. }
            | Self::WorkspaceSwitch { .. }
            | Self::DrawingTab { .. }
            | Self::CommandSearchBackdrop
            | Self::CommandSearchInput
            | Self::CommandSearchClose
            | Self::CommandSearchResult { .. } => ComponentKey::Header,
            Self::CloseConfirmBackdrop
            | Self::CloseConfirmAction { .. }
            | Self::WorkspaceCloseRecoveryBackdrop
            | Self::WorkspaceCloseRecoveryAction { .. }
            | Self::CanvasBarAction { .. }
            | Self::GroupBody { .. }
            | Self::GroupGrip { .. }
            | Self::PanelTab { .. }
            | Self::CollapsedColumnBody { .. }
            | Self::CollapsedColumnGrip { .. }
            | Self::CollapsedColumnIcon { .. }
            | Self::Divider { .. }
            | Self::FloatingResize { .. }
            | Self::DrawerBackdrop
            | Self::DrawerBody { .. } => ComponentKey::Workspace,
            Self::BubbleFace { id, .. }
            | Self::BubbleRing { id, .. }
            | Self::BubbleBead { id, .. }
            | Self::BubbleHistoryHalf { id, .. } => ComponentKey::Bubble(*id),
            Self::ToolbarTile { panel, .. } => ComponentKey::Panel(*panel),
            Self::LayerRow { .. } | Self::LayerRenameInput { .. } => {
                ComponentKey::Panel(Panel::Layers)
            }
            Self::ProofDial { .. } => ComponentKey::Panel(Panel::Proof),
            Self::CurvePlot { .. } => ComponentKey::Panel(Panel::Properties),
            Self::ColorWheelStage { .. } => ComponentKey::Panel(Panel::Color),
            Self::NavigatorOverview { .. } => ComponentKey::Panel(Panel::Navigator),
            Self::ScrollArea { key, .. } => {
                let panel = panel_hint
                    .or_else(|| scroll_keys::panel_for_key(*key))
                    .unwrap_or(Panel::Layers);
                ComponentKey::Panel(panel)
            }
            Self::Slider { id, .. } => {
                if let Some(panel) = panel_hint {
                    ComponentKey::Panel(panel)
                } else {
                    match id {
                        SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) => {
                            ComponentKey::Panel(Panel::Toolbar)
                        }
                        SliderId::ToolSetting(_) => ComponentKey::Panel(Panel::ToolSettings),
                        SliderId::LayerOpacity(_) => ComponentKey::Panel(Panel::Layers),
                        SliderId::LayerProperty { .. } => ComponentKey::Panel(Panel::Properties),
                        SliderId::ProofNumber(_) => ComponentKey::Panel(Panel::Proof),
                    }
                }
            }
            Self::ActionButton { .. } | Self::CircleActionButton { .. } => {
                panel_hint.map_or(ComponentKey::Workspace, ComponentKey::Panel)
            }
        }
    }

    pub fn translated_and_rebased(&self, dx: f32, dy: f32, scroll_base: u32) -> Self {
        let mut copy = self.clone();
        match &mut copy {
            Self::PanelTab { tab_clip, .. } => {
                tab_clip.x += dx;
                tab_clip.y += dy;
            }
            Self::Slider { track, .. } => {
                *track = track.translate(dx, dy);
            }
            Self::ScrollArea { scroll_id, .. } => {
                *scroll_id = ScrollId(scroll_id.0 + scroll_base);
            }
            Self::LayerRow { row_rect, .. } => {
                *row_rect = row_rect.translate(dx, dy);
            }
            Self::ProofDial { rect, .. }
            | Self::CurvePlot { rect, .. }
            | Self::NavigatorOverview { rect } => {
                *rect = rect.translate(dx, dy);
            }
            Self::ColorWheelStage {
                stage_rect,
                wheel_rect,
                ..
            } => {
                *stage_rect = stage_rect.translate(dx, dy);
                *wheel_rect = wheel_rect.translate(dx, dy);
            }
            _ => {}
        }
        copy
    }

    pub fn translated_y(&self, dy: f32) -> Self {
        let mut copy = self.clone();
        if dy.abs() <= 1e-4 {
            return copy;
        }
        match &mut copy {
            Self::Slider { track, .. } => {
                *track = track.translate(0.0, dy);
            }
            Self::LayerRow { row_rect, .. } => {
                *row_rect = row_rect.translate(0.0, dy);
            }
            Self::ProofDial { rect, .. }
            | Self::CurvePlot { rect, .. }
            | Self::NavigatorOverview { rect } => {
                *rect = rect.translate(0.0, dy);
            }
            Self::ColorWheelStage {
                stage_rect,
                wheel_rect,
                ..
            } => {
                *stage_rect = stage_rect.translate(0.0, dy);
                *wheel_rect = wheel_rect.translate(0.0, dy);
            }
            _ => {}
        }
        copy
    }
}

pub type HitRegistry = GenericHitRegistry<HitTarget>;

#[derive(Clone, Debug, Default)]
pub struct SceneHits(pub OwnedHits<HitTarget, ComponentKey>);

impl Deref for SceneHits {
    type Target = OwnedHits<HitTarget, ComponentKey>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for SceneHits {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl SceneHits {
    pub fn new() -> Self {
        Self(OwnedHits::new())
    }

    pub fn hit_test_owned_scrolled(
        &self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
    ) -> Option<(NodeId, ComponentKey, HitTarget, Rect)> {
        self.0.hit_test_owned_scrolled(
            point,
            scrolls,
            |target| matches!(target, HitTarget::ScrollArea { .. }),
            HitTarget::translated_y,
        )
    }

    pub fn hit_test_scrolled(
        &self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
    ) -> Option<(NodeId, HitTarget, Rect)> {
        self.hit_test_owned_scrolled(point, scrolls)
            .map(|(node, _, target, rect)| (node, target, rect))
    }

    pub fn hit_test_scroll(
        &self,
        point: [f32; 2],
    ) -> Option<(ComponentKey, ScrollKey, ScrollId, TransformId, f32, Rect)> {
        let areas: Vec<(ComponentKey, ScrollKey, ScrollId, TransformId, f32, Rect)> = self
            .0
            .iter_owned()
            .filter_map(|(rect, &owner, target)| match target {
                HitTarget::ScrollArea {
                    key,
                    scroll_id,
                    transform_id,
                    max_scroll_y,
                } => Some((owner, *key, *scroll_id, *transform_id, *max_scroll_y, *rect)),
                _ => None,
            })
            .collect();
        let idx = select_scrollable_index(&areas, point, |a| a.5, |a| a.4)?;
        Some(areas[idx])
    }

    pub fn hit_test_slider(&self, point: [f32; 2]) -> Option<(&SliderId, TransformId, Rect, bool)> {
        self.0.hit_test_matching(point, |_rect, _owner, target| match target {
            HitTarget::Slider {
                id,
                transform_id,
                track,
                vertical,
                ..
            } => Some((id, *transform_id, *track, *vertical)),
            _ => None,
        })
    }

    pub fn hit_test_movable_panel(&self, point: [f32; 2]) -> Option<(u32, TransformId, Rect)> {
        self.0.hit_test_matching(point, |rect, _owner, target| match target {
            HitTarget::GroupGrip {
                group,
                transform_id,
                ..
            }
            | HitTarget::PanelTab {
                group,
                transform_id,
                ..
            }
            | HitTarget::GroupBody {
                group,
                transform_id,
                ..
            } => Some((*group, *transform_id, *rect)),
            _ => None,
        })
    }

    pub fn hit_test_layer_row(&self, point: [f32; 2]) -> Option<(u64, Rect)> {
        self.hit_test_layer_row_scrolled(point, &[])
    }

    pub fn hit_test_layer_row_scrolled(
        &self,
        point: [f32; 2],
        scrolls: &[ScrollHitOffset],
    ) -> Option<(u64, Rect)> {
        self.0.hit_test_scrolled_with(
            point,
            scrolls,
            |_| false,
            |_node, _owner, target, _rect, delta_y| match target {
                HitTarget::LayerRow { id, row_rect, .. } => {
                    Some((*id, row_rect.translate(0.0, delta_y)))
                }
                _ => None,
            },
        )
    }

    pub fn to_hit_test_regions(&self) -> HitTestRegions {
        self.0.to_hit_test_regions_clipped(|target| match target {
            HitTarget::ScrollArea { scroll_id, .. } => Some(*scroll_id),
            _ => None,
        })
    }
}
