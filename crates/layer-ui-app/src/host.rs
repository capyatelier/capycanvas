use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeUpdate};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, Bounds, COMMAND_SEARCH_STYLE, CanvasBarView, CloseDecision, ColorAction,
    CommandId, CommandSearchAction, CommandSearchView, ContactPhase,
    CustomizationAction, DockLayout, HeaderGeometry, HeaderItem, LayoutResolveInput, Localizer,
    MessageId, Panel, PanelVectorCache, Platform, PointerButton, ResolvedLayout, TabHit, Theme,
    ToolOption, UiAction, UiLanguage, UiSnapshot, pending_close_confirm,
};
use ctk_scene::{
    ClipTree, DisplayList, EffectId, EffectTree, Radii, Rect, SceneTransaction, ScrollTree,
    ShapeKind, Size, TextAlign, TextRun, TransformId, DrawCmd,
};
use ctk::a11y::{
    FocusPriority, TreeBuilder, action_button, ak_rect, labeled_button, set_click_enabled,
    text_run_node, toggled,
};
use ctk::text_edit::{KEYSYM_BACKSPACE, KEYSYM_ESCAPE, KEYSYM_KP_ENTER, KEYSYM_RETURN};
use ctk::{
    AnimProp, AnimTarget, Animation, ColorTokens, Component, ComponentInput, Components,
    CompositorMotionState, Effect, EventResponse, ImeCursorState, ImeEvent, InlineTextEditor,
    Interaction, KeyPress, MIN_SCROLLABLE_EXTENT, MouseButton, PointerEvent, PointerPhase,
    PointerSource, RoutedHit, ScrollAreaKey, ScrollHitOffset, ScrollInput, StillBackdropRect,
    SubtreeSpliceTarget, Transition, WindowChromeInteraction, WindowChromeState, WindowCommand,
    WindowControlButton, WindowControlLabels, concentric_window_radii,
};
use crate::SliderId;

use crate::a11y;
use crate::bubbles::{self, BubblesController};
use crate::drawers::{DrawerComponent, DrawersController, drawer_column_group, drawer_key};
use crate::header::{self, HeaderComponent, resolve_header_geometry_with_chrome, window_control_labels};
use crate::hit::{ComponentKey, HitTarget, SceneHits, TargetQuery};
use crate::inventory::WorkspaceInventory;
use crate::panel_ctx::{PanelRenderInput, PanelRenderOutput, scroll_keys};
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::panels::{AppMsg, PanelEventCtx, PanelHostEvent, PanelRegistry, PanelView};
use crate::popup::{
    AppPopupKind, AppPopupModel, menu_popup, paint_app_popup_scene, tooltip_popup,
};
use crate::property_nodes::{PropertyNodeAllocator, ScenePropertyNodes, SliderTransformBinding};
use crate::glass::{GlassOwnership, GlassSurfaceId};
use crate::retained::{
    CHROME_DEP_CANVAS_BAR, CHROME_DEP_COMMAND_SEARCH, CHROME_DEP_HOST, CHROME_DEP_LOCALIZATION,
    StateGenerations, SubtreeBuilder, SubtreeDamageTracker,
    SurfaceDamageKey, bounds_bits, colors_fingerprint, rebase_group_metadata, rebase_panel_output,
};
use crate::theme::{
    CAPY_TOKENS, CapyTokens, default_platform,
};
use crate::workspace::{self, GroupComponent, WorkspaceController};

const KEYSYM_UP: u32 = 0xff52;
const KEYSYM_DOWN: u32 = 0xff54;
pub(crate) const ZEN_FADE_DURATION_NS: u64 = 180_000_000;

#[derive(Clone, Debug, Default)]
pub struct UiEventOutcome {
    pub actions: Vec<UiAction>,
    pub proof_actions: Vec<ProofAction>,
    pub effects: Vec<Effect>,
    pub window_command: Option<WindowCommand>,
    pub select_drawing_tab: Option<String>,
    pub close_confirm_response: Option<(u32, CloseDecision)>,
    pub workspace_close_recovery: Option<bool>,
    pub needs_rebuild: bool,
    pub glass_changed: bool,
    pub popup_changed: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
    pub consumed: bool,
}

pub use ctk::{DirectGestureBinding, DirectScrollTarget};

#[derive(Clone, Debug)]
pub struct BuiltScene {
    pub scene: SceneTransaction,
    pub still_backdrops: Vec<StillBackdropRect>,
    pub need_full_cache: bool,
    pub need_subsurface_sync: bool,
    pub motion: CompositorMotionState,
    pub zen_effect: EffectId,
    pub requested_thumbnails: Vec<(u64, u64, bool)>,
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
    pub property_nodes: ScenePropertyNodes,
}

pub(crate) struct HostState {
    pub(crate) snapshot: Option<Arc<UiSnapshot>>,
    pub(crate) platform: Platform,
    pub(crate) resolved: Option<ResolvedLayout>,
    pub(crate) header_geometry: Option<HeaderGeometry>,
    pub(crate) hits: SceneHits,
    pub(crate) panels: PanelRegistry,
    pub(crate) workspace: WorkspaceController,
    pub(crate) drawers: DrawersController,
    pub(crate) bubbles: BubblesController,
    pub(crate) glass: GlassOwnership,
    pub(crate) motion: CompositorMotionState,
    pub(crate) panel_vectors: PanelVectorCache,
    pub(crate) allocator: PropertyNodeAllocator,
    pub(crate) property_nodes: ScenePropertyNodes,
    pub(crate) group_tabs: HashMap<u32, (Vec<TabHit>, Bounds)>,
    pub(crate) generations: StateGenerations,
    pub(crate) last_zen_mode: bool,
    pub(crate) zen_effect_id: EffectId,
    pub(crate) canvas_camera_moving: bool,
    pub(crate) next_action_seq: u64,
    pub(crate) chrome_rev_counter: u64,
    pub(crate) last_viewport: [f32; 2],
    pub(crate) last_scale: f32,
    pub(crate) active_menu_popup: Option<AppPopupModel>,
    pub(crate) active_tooltip_popup: Option<AppPopupModel>,
    pub(crate) next_popup_id: u64,
    pub(crate) window_chrome: WindowChromeInteraction,
    pub(crate) workspace_close_recovery_open: bool,
    pub(crate) pending_full_redraw: bool,
    pub(crate) command_search_query: String,
    pub(crate) command_search_param_id: Option<String>,
    pub(crate) command_search_was_open: bool,
}

impl HostState {
    fn with_platform(platform: Platform) -> Self {
        Self {
            snapshot: None,
            platform,
            resolved: None,
            header_geometry: None,
            hits: SceneHits::new(),
            panels: PanelRegistry::new(),
            workspace: WorkspaceController::new(),
            drawers: DrawersController::new(),
            bubbles: BubblesController::new(),
            glass: GlassOwnership::new(),
            motion: CompositorMotionState::new(),
            panel_vectors: PanelVectorCache::default(),
            allocator: PropertyNodeAllocator::new(),
            property_nodes: ScenePropertyNodes::default(),
            group_tabs: HashMap::new(),
            generations: StateGenerations::new(),
            last_zen_mode: false,
            zen_effect_id: EffectId::ROOT,
            canvas_camera_moving: false,
            next_action_seq: 1,
            chrome_rev_counter: 1,
            last_viewport: [1200.0, 900.0],
            last_scale: 1.0,
            active_menu_popup: None,
            active_tooltip_popup: None,
            next_popup_id: 1,
            window_chrome: WindowChromeInteraction::new(),
            workspace_close_recovery_open: false,
            pending_full_redraw: true,
            command_search_query: String::new(),
            command_search_param_id: None,
            command_search_was_open: false,
        }
    }

    pub(crate) fn localizer(&self) -> Arc<Localizer> {
        self.snapshot
            .as_deref()
            .map(|s| s.settings.localization.clone())
            .unwrap_or_else(|| Localizer::shared(UiLanguage::English))
    }

    pub(crate) fn window_control_labels(&self) -> WindowControlLabels<Arc<str>> {
        window_control_labels(&self.localizer())
    }

    pub(crate) fn pending_close_confirm(&self) -> Option<(u32, &str)> {
        pending_close_confirm(&self.snapshot.as_ref()?.host.requests)
    }

    pub(crate) fn canvas_view_info_rect(&self) -> Rect {
        let (vp, w, h) = (self.last_viewport, 96.0_f32, 24.0_f32);
        if let Some(resolved) = &self.resolved {
            let s = resolved.status;
            if s.width >= 48.0 && s.height >= 16.0 {
                let (bw, bh) = (w.min(s.width), h.min(s.height));
                return Rect::new((s.x + s.width - bw - 4.0).max(s.x), (s.y + s.height - bh - 2.0).max(s.y), bw, bh);
            }
        }
        Rect::new((vp[0] - w - 8.0).max(0.0), (vp[1] - h - 8.0).max(0.0), w.min(vp[0]), h.min(vp[1]))
    }

    pub(crate) fn host_banner_rect(&self) -> Rect { host_banner_rect(self.last_viewport) }

    pub(crate) fn next_action_seq(&mut self) -> u64 {
        let seq = self.next_action_seq;
        self.next_action_seq += 1;
        seq
    }

    pub(crate) fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        let max_y = self.property_nodes.scroll_binding(key).map(|b| b.max_scroll_y);
        self.panels.sync_scroll_offset(key, offset_y, max_y)
    }

    pub(crate) fn scroll_layer_into_view(&mut self, layer_id: u64) -> bool {
        let Some(idx) = self.snapshot.as_ref().and_then(|s| s.document.layers.iter().position(|l| l.id == layer_id)) else {
            return false;
        };
        self.sync_scroll_offset(scroll_keys::LAYERS, idx as f32 * CAPY_TOKENS.layer_row_stride())
    }

    pub(crate) fn set_inline_rename_text(&mut self, text: &str) {
        let _ = self.panels.send_host_event(Panel::Layers, PanelHostEvent::SetInlineRenameText(text));
    }

    pub(crate) fn activate_popup_item_response(&mut self, index: usize) -> EventResponse<AppMsg> {
        let mut resp = EventResponse::default();
        let item = self.active_menu_popup.as_ref().and_then(|p| p.items.get(index)).cloned();
        if let Some(item) = item && item.enabled {
            if let Some(action) = item.action {
                resp.messages.push(AppMsg::Ui(action));
            }
            self.active_menu_popup = None;
            resp.popup_changed = true;
            resp.a11y_changed = true;
            resp.needs_rebuild = true;
            resp.consumed = true;
        }
        resp
    }

    pub(crate) fn with_panel<R>(
        &mut self,
        panel: Panel,
        scroll_offsets: &[ScrollHitOffset],
        f: impl FnOnce(&mut dyn PanelView, &mut PanelEventCtx<'_>) -> R,
    ) -> R {
        let mut ctx = PanelEventCtx {
            snapshot: self.snapshot.as_deref(),
            hits: &self.hits,
            scroll_offsets,
            property_nodes: &self.property_nodes,
            scale: self.last_scale,
            next_action_seq: &mut self.next_action_seq,
        };
        f(self.panels.get_mut(panel), &mut ctx)
    }

    pub(crate) fn target_rect(&self, target: TargetQuery) -> Option<Rect> {
        let vp_rect = Rect::new(0.0, 0.0, self.last_viewport[0], self.last_viewport[1]);
        let group_grip = |panel: Panel| {
            let gid = self.resolved.as_ref()?.groups.iter().find(|g| g.panels.contains(&panel))?.id;
            self.hits.find_rect(|t| matches!(t, HitTarget::GroupGrip { group, .. } if *group == gid))
        };
        match target {
            TargetQuery::WindowControl(btn) => self.hits.find_rect(|t| matches!(t, HitTarget::WindowControl { button } if *button == btn)),
            TargetQuery::HeaderDrag => self.hits.find_rect(|t| matches!(t, HitTarget::HeaderDragRegion)),
            TargetQuery::CloseConfirm(dec) => self.hits.find_rect(|t| matches!(t, HitTarget::CloseConfirmAction { decision, .. } if *decision == dec)),
            TargetQuery::WorkspaceClose { discard: d } => self.hits.find_rect(|t| matches!(t, HitTarget::WorkspaceCloseRecoveryAction { discard } if *discard == d)),
            TargetQuery::CommandSearch => self.hits.find_rect(|t| matches!(t, HitTarget::CommandSearchInput)),
            TargetQuery::CanvasViewInfo => Some(self.canvas_view_info_rect()),
            TargetQuery::Zen => self.hits.find_rect(|t| matches!(t, HitTarget::ZenButton)),
            TargetQuery::MainMenu => self.hits.find_rect(|t| matches!(t, HitTarget::HeaderMenuButton { menu: ApplicationMenu::Primary }))
                .or_else(|| self.hits.find_rect(|t| matches!(t, HitTarget::HeaderMenuButton { menu: ApplicationMenu::File }))),
            TargetQuery::Menu(m) => self.hits.find_rect(|t| matches!(t, HitTarget::HeaderMenuButton { menu } if *menu == m)),
            TargetQuery::PopupMenu => self.active_menu_popup.as_ref().map(|p| p.placed_rect(vp_rect)),
            TargetQuery::PopupTooltip => self.active_tooltip_popup.as_ref().map(|p| p.placed_rect(vp_rect)),
            TargetQuery::LayerRenameInput => self.hits.find_rect(|t| matches!(t, HitTarget::LayerRenameInput { .. }))
                .or_else(|| self.panels.inline_rename_editor().map(|(_, e)| e.box_rect)),
            TargetQuery::SizeSlider => self.hits.find_rect(|t| matches!(t, HitTarget::Slider { id: SliderId::ToolbarSize(_) | SliderId::ToolSetting("size"), .. })),
            TargetQuery::OpacitySlider => self.hits.find_rect(|t| matches!(t, HitTarget::Slider { id: SliderId::ToolbarStrength(_) | SliderId::ToolSetting("opacity" | "flow" | "strength"), .. })),
            TargetQuery::LayerOpacitySlider => self.hits.find_rect(|t| matches!(t, HitTarget::Slider { id: SliderId::LayerOpacity(_), .. })),
            TargetQuery::BrushesList => self.hits.find_rect(|t| matches!(t, HitTarget::ScrollArea { key, .. } if *key == scroll_keys::BRUSHES)),
            TargetQuery::LayersList => self.hits.find_rect(|t| matches!(t, HitTarget::ScrollArea { key, .. } if *key == scroll_keys::LAYERS)),
            TargetQuery::ProofDial => self.hits.find_rect(|t| matches!(t, HitTarget::ProofDial { .. })),
            TargetQuery::ColorWheel => self.hits.find_map(|t| match t { HitTarget::ColorWheelStage { wheel_rect, .. } => Some(*wheel_rect), _ => None }),
            TargetQuery::ColorHdrArc => self.hits.find_map(|t| match t { HitTarget::ColorWheelStage { stage_rect, hdr_range: Some(_), .. } => Some(*stage_rect), _ => None }),
            TargetQuery::ColorSlot(slot) => self.hits.find_rect(|t| matches!(t, HitTarget::CircleActionButton { action: UiAction::Color { action: ColorAction::Select { slot: s } } } if *s == slot)),
            TargetQuery::ColorSwap => self.hits.find_rect(|t| matches!(t, HitTarget::CircleActionButton { action: UiAction::Color { action: ColorAction::Swap } })),
            TargetQuery::NavigatorOverview => self.hits.find_rect(|t| matches!(t, HitTarget::NavigatorOverview { .. })),
            TargetQuery::LayerRow(id) => self.hits.find_rect(|t| matches!(t, HitTarget::LayerRow { id: rid, .. } if *rid == id)),
            TargetQuery::RightColumnEdge => {
                let resolved = self.resolved.as_ref()?;
                let middle = resolved.work_area.x + resolved.work_area.width * 0.5;
                let d = resolved.dividers.iter()
                    .filter(|d| d.band && !d.fixed && d.bounds.height > d.bounds.width && d.bounds.x > middle)
                    .min_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x))?;
                Some(Rect::new(d.bounds.x, d.bounds.y, d.bounds.width.max(6.0), d.bounds.height))
            }
            TargetQuery::Drawer => self.hits.find_rect(|t| matches!(t, HitTarget::DrawerBody { .. })),
            TargetQuery::DrawerGrip(panel) => {
                let snap = self.snapshot.as_deref()?;
                self.hits.find_rect(|t| {
                    matches!(
                        t,
                        HitTarget::GroupGrip { group, panel: p, .. }
                            if *p == panel
                                && snap.customization.column_drawers.iter().any(|d| {
                                    matches!(d.anchor, layer_ui::DrawerAnchor::Column { group: g, .. } if g == *group)
                                })
                    )
                })
            }
            TargetQuery::GroupGrip(panel) => group_grip(panel),
            TargetQuery::Grip(panel) => self.hits.find_rect(|t| matches!(t, HitTarget::PanelTab { panel: p, .. } if *p == panel))
                .or_else(|| group_grip(panel)),
            TargetQuery::Tab(panel) => self.hits.find_rect(|t| matches!(t, HitTarget::PanelTab { panel: p, .. } if *p == panel)),
            TargetQuery::Collapsed(panel) => self.hits.find_rect(|t| matches!(t, HitTarget::CollapsedColumnIcon { panel: p, .. } if *p == panel)),
            TargetQuery::Bubble(id) => self.hits.find_rect(|t| matches!(t, HitTarget::BubbleFace { id: bid, .. } if *bid == id)),
        }
    }
}

pub(crate) enum HostAccess<'a> {
    Read(&'a HostState),
    Mut(&'a mut HostState),
}

impl Deref for HostAccess<'_> {
    type Target = HostState;
    fn deref(&self) -> &HostState {
        match self { Self::Read(s) => s, Self::Mut(s) => s }
    }
}

impl HostAccess<'_> {
    pub(crate) fn as_mut(&mut self) -> &mut HostState {
        match self { Self::Mut(s) => s, Self::Read(_) => unreachable!("mutable access on read-only CapyCtx") }
    }
}

pub(crate) struct BuildFrameCtx<'a> {
    pub(crate) snapshot: Option<&'a UiSnapshot>,
    pub(crate) effective_layout: Option<&'a DockLayout>,
    pub(crate) resolved: Option<&'a ResolvedLayout>,
    pub(crate) header_geometry: Option<&'a HeaderGeometry>,
    pub(crate) tokens: CapyTokens,
    pub(crate) colors_fp: u64,
    pub(crate) dark: bool,
    pub(crate) chrome: WindowChromeState,
    pub(crate) window_control_states: [Interaction; 3],
    pub(crate) zen_effect: EffectId,
    pub(crate) drawer_progress: &'a HashMap<u32, f32>,
    pub(crate) panel_input: PanelRenderInput,
    pub(crate) viewport: [f32; 2],
    pub(crate) scale: f32,
    pub(crate) want_inventory: bool,
}

pub(crate) struct CapyCtx<'a> {
    state: HostAccess<'a>,
    frame: Option<BuildFrameCtx<'a>>,
    scroll_offsets: &'a [ScrollHitOffset],
    loc: Option<Arc<Localizer>>,
}

impl<'a> CapyCtx<'a> {
    fn build(state: &'a HostState, frame: BuildFrameCtx<'a>) -> Self {
        Self { state: HostAccess::Read(state), frame: Some(frame), scroll_offsets: &[], loc: None }
    }

    fn a11y_read(state: &'a HostState) -> Self {
        let loc = state.localizer();
        Self { state: HostAccess::Read(state), frame: None, scroll_offsets: &[], loc: Some(loc) }
    }

    fn event(state: &'a mut HostState, scroll_offsets: &'a [ScrollHitOffset]) -> Self {
        Self { state: HostAccess::Mut(state), frame: None, scroll_offsets, loc: None }
    }

    pub(crate) fn state(&self) -> &HostState { &self.state }
    pub(crate) fn state_mut(&mut self) -> &mut HostState { self.state.as_mut() }
    pub(crate) fn frame(&self) -> &BuildFrameCtx<'_> { self.frame.as_ref().expect("build frame context") }
    pub(crate) fn loc(&self) -> &Localizer { self.loc.as_deref().expect("a11y localizer") }
}

enum CapyComponent {
    Header(HeaderComponent),
    Bridges,
    CollapsedColumn(u32),
    Group(GroupComponent),
    Workspace,
    DropHint,
    Drawer(DrawerComponent),
    Bubble(u32),
    Canvas,
    Popups,
    Panel(Panel),
}

impl CapyComponent {
    fn from_key(key: &ComponentKey) -> Self {
        match *key {
            ComponentKey::Header => Self::Header(HeaderComponent::default()),
            ComponentKey::Bridges => Self::Bridges,
            ComponentKey::CollapsedColumn(id) => Self::CollapsedColumn(id),
            ComponentKey::Group(id) => Self::Group(GroupComponent::new(id)),
            ComponentKey::Workspace => Self::Workspace,
            ComponentKey::DropHint => Self::DropHint,
            ComponentKey::Drawer(key) => Self::Drawer(DrawerComponent::new(key)),
            ComponentKey::Bubble(id) => Self::Bubble(id),
            ComponentKey::Canvas => Self::Canvas,
            ComponentKey::Popups => Self::Popups,
            ComponentKey::Panel(panel) => Self::Panel(panel),
        }
    }
}

impl Component for CapyComponent {
    type Key = ComponentKey;
    type Ctx<'a> = CapyCtx<'a>;
    type Target = HitTarget;
    type Msg = AppMsg;

    fn key(&self) -> ComponentKey {
        match self {
            Self::Header(_) => ComponentKey::Header,
            Self::Bridges => ComponentKey::Bridges,
            Self::CollapsedColumn(id) => ComponentKey::CollapsedColumn(*id),
            Self::Group(g) => ComponentKey::Group(g.id),
            Self::Workspace => ComponentKey::Workspace,
            Self::DropHint => ComponentKey::DropHint,
            Self::Drawer(d) => ComponentKey::Drawer(d.key),
            Self::Bubble(id) => ComponentKey::Bubble(*id),
            Self::Canvas => ComponentKey::Canvas,
            Self::Popups => ComponentKey::Popups,
            Self::Panel(panel) => ComponentKey::Panel(*panel),
        }
    }

    fn visible(&self, ctx: &CapyCtx<'_>) -> bool {
        match self {
            Self::Header(_) => true,
            Self::Bridges => workspace::bridges_visible(ctx),
            Self::CollapsedColumn(id) => workspace::collapsed_column_visible(*id, ctx),
            Self::Group(g) => g.visible(ctx),
            Self::Workspace => workspace::workspace_visible(ctx),
            Self::DropHint => workspace::drop_hint_visible(ctx),
            Self::Drawer(d) => d.visible(ctx),
            Self::Bubble(id) => bubbles::bubble_visible(*id, ctx),
            Self::Canvas => canvas_overlay_visible(ctx),
            Self::Popups => popups_overlay_visible(ctx),
            Self::Panel(_) => false,
        }
    }

    fn translation(&self, ctx: &CapyCtx<'_>) -> [f32; 2] {
        match self {
            Self::Group(g) => g.translation(ctx),
            Self::Bubble(id) => bubbles::bubble_translation(*id, ctx),
            _ => [0.0, 0.0],
        }
    }

    fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        match self {
            Self::Header(h) => h.fingerprint(ctx),
            Self::Bridges => workspace::bridges_fingerprint(ctx),
            Self::CollapsedColumn(id) => workspace::collapsed_column_fingerprint(*id, ctx),
            Self::Group(g) => g.fingerprint(ctx),
            Self::Workspace => workspace::workspace_fingerprint(ctx),
            Self::DropHint => workspace::drop_hint_fingerprint(ctx),
            Self::Drawer(d) => d.fingerprint(ctx),
            Self::Bubble(id) => bubbles::bubble_fingerprint(*id, ctx),
            Self::Canvas => canvas_overlay_fingerprint(ctx),
            Self::Popups => popups_overlay_fingerprint(ctx),
            Self::Panel(_) => 0,
        }
    }

    fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
        match self {
            Self::Header(h) => h.build(ctx, out),
            Self::Bridges => workspace::build_bridges(ctx, out),
            Self::CollapsedColumn(id) => workspace::build_collapsed_column(*id, ctx, out),
            Self::Group(g) => g.build(ctx, out),
            Self::Workspace => workspace::build_workspace(ctx, out),
            Self::DropHint => workspace::build_drop_hint(ctx, out),
            Self::Drawer(d) => d.build(ctx, out),
            Self::Bubble(id) => bubbles::build_bubble(*id, ctx, out),
            Self::Canvas => build_canvas_overlay(ctx, out),
            Self::Popups => build_popups_overlay(ctx, out),
            Self::Panel(_) => {}
        }
    }

    fn accessibility(&self, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
        match self {
            Self::Header(_) => header::emit_drawing_tabs(ctx, tree),
            Self::Group(g) => a11y::panels::emit_group(g.id, ctx, tree),
            Self::Drawer(d) => a11y::panels::emit_drawer(d.key, ctx, tree),
            Self::Canvas => a11y::canvas::emit(ctx, tree),
            Self::Popups => a11y::popups::emit(ctx, tree),
            Self::Panel(_)
            | Self::Bridges
            | Self::CollapsedColumn(_)
            | Self::Workspace
            | Self::DropHint
            | Self::Bubble(_) => {}
        }
    }

    fn handle(
        &mut self,
        ctx: &mut CapyCtx<'_>,
        hit: Option<&RoutedHit<HitTarget, ComponentKey>>,
        hit_rect: Rect,
        input: ComponentInput<'_>,
    ) -> EventResponse<AppMsg> {
        let hit_target = hit.map(|h| &h.target);
        let down_hit = matches!(input, ComponentInput::Pointer(ev, _) if ev.phase == PointerPhase::Down)
            .then_some(hit_target)
            .flatten();
        match (self, input) {
            (Self::Header(h), ComponentInput::Pointer(ev, interaction)) => {
                h.handle_pointer(ctx, hit_target, hit_rect, ev, interaction)
            }
            (Self::CollapsedColumn(_), ComponentInput::Pointer(ev, _)) => {
                workspace::handle_collapsed_column_pointer(down_hit, ev)
            }
            (Self::Group(g), ComponentInput::Pointer(ev, _)) => g.handle_pointer(down_hit, ev),
            (Self::Workspace, ComponentInput::Pointer(ev, _)) => {
                WorkspaceController::handle_pointer_in(ctx.state_mut(), ev, down_hit)
            }
            (Self::Drawer(d), ComponentInput::Pointer(ev, _)) => d.handle_pointer(down_hit, ev),
            (Self::Bubble(_), ComponentInput::Pointer(ev, _)) => {
                BubblesController::handle_pointer_in(ctx.state_mut(), ev, down_hit)
            }
            (Self::Canvas, ComponentInput::Pointer(ev, _)) => handle_canvas_pointer(down_hit, ev),
            (Self::Popups, ComponentInput::Pointer(ev, _)) => handle_popups_pointer(ctx, down_hit, ev),
            (Self::Popups, ComponentInput::Key(key)) => handle_popups_key(ctx, key),
            (Self::Panel(panel), ComponentInput::Pointer(ev, _)) => {
                let scrolls = ctx.scroll_offsets;
                ctx.state.as_mut().with_panel(*panel, scrolls, |v, p| v.handle_pointer(ev, down_hit, p))
            }
            (Self::Panel(panel), ComponentInput::Scroll(scroll)) => {
                let Some(target) = hit_target else { return EventResponse::ignored(); };
                ctx.state.as_mut().with_panel(*panel, &[], |v, p| v.handle_scroll(scroll.delta, target, p))
            }
            (Self::Panel(panel), ComponentInput::Key(key)) => {
                ctx.state.as_mut().with_panel(*panel, &[], |v, p| v.handle_key(key, p))
            }
            (Self::Panel(panel), ComponentInput::Ime(ime)) => {
                ctx.state.as_mut().with_panel(*panel, &[], |v, p| v.handle_ime(ime, p))
            }
            _ => EventResponse::ignored(),
        }
    }

    fn accessibility_action(&mut self, ctx: &mut CapyCtx<'_>, req: &ActionRequest) -> Option<EventResponse<AppMsg>> {
        match self {
            Self::Header(_) => header::accessibility_action(ctx, req),
            Self::CollapsedColumn(id) => a11y::panels::action_collapsed_column(*id, ctx, req),
            Self::Group(g) => a11y::panels::action_group(g.id, ctx, req),
            Self::Canvas => a11y::canvas::action(ctx, req),
            Self::Popups => a11y::popups::action(ctx, req),
            Self::Panel(_) => a11y::panels::action_panel(ctx, req),
            Self::Bridges | Self::Workspace | Self::DropHint | Self::Drawer(_) | Self::Bubble(_) => None,
        }
    }
}

pub struct WorkspaceHost {
    state: HostState,
    components: Components<CapyComponent>,
    damage: SubtreeDamageTracker,
}

impl Default for WorkspaceHost {
    fn default() -> Self { Self::new() }
}

impl WorkspaceHost {
    pub fn new() -> Self { Self::with_platform(default_platform()) }

    pub fn with_platform(platform: Platform) -> Self {
        let state = HostState::with_platform(platform);
        let mut components = Components::new();
        let keys = static_component_keys(&state.panels);
        components.sync_order(&keys, CapyComponent::from_key);
        Self { state, components, damage: SubtreeDamageTracker::new() }
    }

    pub fn set_accessibility_active(&mut self, active: bool) -> bool { self.components.set_accessibility_active(active) }
    pub fn focused_a11y_node(&self) -> Option<accesskit::NodeId> { self.components.focused_node() }
    pub fn set_focused_a11y_node(&mut self, node: Option<accesskit::NodeId>) { self.components.set_focus(node); }
    pub fn hovered_popup_item(&self) -> Option<usize> {
        match self.components.hovered() {
            Some((ComponentKey::Popups, HitTarget::PopupItem { index })) => Some(*index),
            _ => None,
        }
    }

    fn window_control_states(&self) -> [Interaction; 3] {
        [
            WindowControlButton::Minimize,
            WindowControlButton::Maximize,
            WindowControlButton::Close,
        ]
        .map(|button| {
            let raw = self.components.target_interaction(
                &ComponentKey::Header,
                &HitTarget::WindowControl { button },
            );
            if raw.contains(Interaction::PRESSED) && !raw.contains(Interaction::HOVER) {
                Interaction::NONE
            } else {
                raw
            }
        })
    }
    pub fn command_search_query(&self) -> &str { &self.state.command_search_query }
    pub fn set_command_search_query(&mut self, query: String) { self.state.command_search_query = query; }
    pub fn scroll_layer_into_view(&mut self, layer_id: u64) -> bool { self.state.scroll_layer_into_view(layer_id) }
    pub fn canvas_view_info_rect(&self) -> Rect { self.state.canvas_view_info_rect() }
    pub fn host_banner_rect(&self) -> Rect { self.state.host_banner_rect() }
    pub fn workspace_close_recovery_open(&self) -> bool { self.state.workspace_close_recovery_open }
    pub fn window_chrome(&self) -> WindowChromeState { self.state.window_chrome.chrome() }
    pub fn window_control_labels(&self) -> WindowControlLabels<Arc<str>> { self.state.window_control_labels() }
    pub fn pending_close_confirm(&self) -> Option<(u32, &str)> { self.state.pending_close_confirm() }
    pub fn platform(&self) -> Platform { self.state.platform }
    pub fn property_nodes(&self) -> &ScenePropertyNodes { &self.state.property_nodes }
    pub fn group_transform(&self, group_id: u32) -> Option<TransformId> { self.state.property_nodes.group_transform(group_id) }
    pub fn collapsed_column_transform(&self, column_id: u32) -> Option<TransformId> { self.state.property_nodes.collapsed_column_transform(column_id) }
    pub fn drawer_transform(&self, drawer_key: u32) -> Option<TransformId> { self.state.property_nodes.drawer_transform(drawer_key) }
    pub fn bubble_transform(&self, bubble_id: u32) -> Option<TransformId> { self.state.property_nodes.bubble_transform(bubble_id) }
    pub fn scroll_transform(&self, key: ScrollAreaKey) -> Option<TransformId> { self.state.property_nodes.scroll_transform(key) }
    pub fn slider_transform(&self, id: &SliderId) -> Option<TransformId> { self.state.property_nodes.slider_transform(id) }
    pub fn slider_binding(&self, id: &SliderId) -> Option<SliderTransformBinding> { self.state.property_nodes.slider_binding(id) }
    pub fn panel_slider_transform(&self, panel: Panel, id: &SliderId) -> Option<TransformId> { self.state.property_nodes.panel_slider_transform(panel, id) }
    pub fn panel_slider_binding(&self, panel: Panel, id: &SliderId) -> Option<SliderTransformBinding> { self.state.property_nodes.panel_slider_binding(panel, id) }
    pub fn layer_row_transform(&self, layer_id: u64) -> Option<TransformId> { self.state.property_nodes.layer_row_transform(layer_id) }
    pub fn last_viewport(&self) -> [f32; 2] { self.state.last_viewport }
    pub fn hits(&self) -> &SceneHits { &self.state.hits }

    pub fn hit_probe(&self, points: &[[f32; 2]]) -> Vec<Option<String>> {
        let scrolls = self.live_scroll_hit_offsets();
        points.iter().map(|&pos| self.state.hits.hit_test_owned_scrolled(pos, &scrolls)
            .map(|(_, owner, target, rect)| format!("{owner:?} {target:?} {:?}", rect.to_array()))).collect()
    }
    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> { self.state.panels.optimistic_slider(id) }
    pub fn active_menu_popup(&self) -> Option<&AppPopupModel> { self.state.active_menu_popup.as_ref() }
    pub fn active_tooltip_popup(&self) -> Option<&AppPopupModel> { self.state.active_tooltip_popup.as_ref() }
    pub fn inline_rename_editor(&self) -> Option<&InlineTextEditor> { self.state.panels.inline_rename_editor().map(|(_, e)| e) }
    pub fn is_renaming_layer(&self) -> bool { self.state.panels.inline_rename_editor().is_some() }
    pub fn set_inline_rename_text(&mut self, text: &str) { self.state.set_inline_rename_text(text); }
    pub fn snapshot(&self) -> Option<&Arc<UiSnapshot>> { self.state.snapshot.as_ref() }
    pub fn resolved_layout(&self) -> Option<&ResolvedLayout> { self.state.resolved.as_ref() }
    pub fn header_geometry(&self) -> Option<&HeaderGeometry> { self.state.header_geometry.as_ref() }
    pub fn glass(&self) -> &GlassOwnership { &self.state.glass }
    pub fn motion(&self) -> &CompositorMotionState { &self.state.motion }
    pub fn has_pointer_capture(&self) -> bool { self.components.has_capture() }
    pub fn next_action_seq(&mut self) -> u64 { self.state.next_action_seq() }
    pub fn set_stamp_texture(&mut self, bubble_id: u32, texture_id: Option<u64>) -> bool { self.state.bubbles.set_stamp_texture(bubble_id, texture_id) }
    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 { self.state.panels.scroll_offset(key) }
    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool { self.state.sync_scroll_offset(key, offset_y) }
    pub fn ime_state(&mut self) -> ImeCursorState { self.state.panels.ime_state() }
    pub fn target_rect(&self, target: TargetQuery) -> Option<Rect> { self.state.target_rect(target) }
    pub fn has_animating_drawers(&self) -> bool { self.state.drawers.has_animating() }
    pub fn close_tooltip_popup(&mut self) -> bool { self.state.active_tooltip_popup.take().is_some() }

    pub fn focus_canvas(&mut self) -> bool {
        self.components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID))
    }

    pub fn set_workspace_close_recovery(&mut self, open: bool) -> bool {
        let changed = self.state.workspace_close_recovery_open != open;
        self.state.workspace_close_recovery_open = open;
        if changed { self.state.pending_full_redraw = true; }
        changed
    }

    pub fn set_window_chrome(&mut self, chrome: WindowChromeState) -> bool {
        let changed = self.state.window_chrome.set_chrome(chrome);
        if changed {
            self.components.clear_interaction_if(|key, target| {
                *key == ComponentKey::Header
                    && matches!(target, HitTarget::WindowControl { button } if !chrome.has_button(*button))
            });
            self.state.pending_full_redraw = true;
        }
        changed
    }

    pub fn secondary_click(&mut self, pos: [f32; 2], _now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        if self.dismiss_all_popups() {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        self.state.window_chrome.clear_pending_move();
        if let Some((_, target, _)) = self.state.hits.hit_test(pos) {
            out.consumed = true;
            if matches!(target, HitTarget::HeaderDragRegion) {
                out.window_command = self.state.window_chrome.drag_region_secondary_click(pos);
            }
        }
        out
    }

    pub fn set_platform(&mut self, platform: Platform) {
        if self.state.platform != platform {
            self.state.platform = platform;
            self.state.generations.bump_theme_and_header();
        }
    }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.state.workspace.active_direct_gesture(self.state.resolved.as_ref(), &self.state.property_nodes)
            .or_else(|| self.state.bubbles.active_direct_gesture())
            .or_else(|| self.state.panels.active_direct_gesture())
    }

    fn live_scroll_hit_offsets(&self) -> Vec<ScrollHitOffset> {
        self.state.property_nodes.scrolls.iter().map(|(&key, binding)| {
            let built = self.state.panels.built_scroll_offset(key);
            let current = self.scroll_offset(key).clamp(0.0, binding.max_scroll_y);
            ScrollHitOffset { scroll_id: binding.scroll_id, viewport_rect: binding.viewport_rect, delta_y: built - current }
        }).collect()
    }

    pub fn direct_scroll_targets(&self) -> Vec<DirectScrollTarget> {
        self.state.hits.iter().filter_map(|(rect, target)| match target {
            HitTarget::ScrollArea { key, max_scroll_y, .. } if *max_scroll_y > MIN_SCROLLABLE_EXTENT => {
                let binding = self.state.property_nodes.scroll_binding(*key)?;
                Some(DirectScrollTarget {
                    key: *key,
                    transform_id: binding.transform_id,
                    viewport_rect: *rect,
                    offset_y: self.scroll_offset(*key).clamp(0.0, *max_scroll_y),
                    max_scroll_y: *max_scroll_y,
                })
            }
            _ => None,
        }).collect()
    }

    pub fn set_slider_value(&mut self, id: &SliderId, value: f32, phase: ContactPhase, out: &mut UiEventOutcome) {
        let release_seq = (phase == ContactPhase::Up).then(|| self.next_action_seq());
        let resp = self.state.panels.set_slider_value(id, value, phase, release_seq);
        self.apply_event_response(resp, 0, out);
    }

    pub fn open_menu_popup(&mut self, menu: ApplicationMenu, anchor_rect: Rect, input_ns: u64) -> bool {
        let Some(snap) = self.state.snapshot.clone() else { return false; };
        let Some(model) = snap.application_menu(menu)
            .or_else(|| snap.application_menu(ApplicationMenu::File))
            .or_else(|| snap.application_menu(ApplicationMenu::Primary))
        else { return false; };
        let cancel_ev = PointerEvent {
            source: PointerSource::Mouse { button: MouseButton::Primary },
            phase: PointerPhase::Cancel,
            pos: [anchor_rect.x, anchor_rect.y],
            viewport: self.state.last_viewport,
            now_ns: input_ns,
        };
        self.cancel_active_capture(&cancel_ev, &mut UiEventOutcome::default());
        let id = self.state.next_popup_id;
        self.state.next_popup_id += 1;
        self.state.active_tooltip_popup = None;
        self.state.active_menu_popup = Some(menu_popup(id, menu, model, anchor_rect, &CAPY_TOKENS, input_ns));
        self.components.clear_hover_for(&ComponentKey::Popups);
        true
    }

    pub fn close_menu_popup(&mut self) -> bool {
        let cancel_ev = PointerEvent {
            source: PointerSource::Mouse { button: MouseButton::Primary },
            phase: PointerPhase::Cancel,
            pos: [0.0, 0.0],
            viewport: self.state.last_viewport,
            now_ns: 0,
        };
        self.cancel_active_capture(&cancel_ev, &mut UiEventOutcome::default());
        self.components.clear_hover_for(&ComponentKey::Popups);
        self.state.active_menu_popup.take().is_some()
    }

    pub fn open_tooltip_popup(&mut self, text: String, anchor_rect: Rect, input_ns: u64) -> bool {
        if self.state.active_menu_popup.is_some() || self.has_active_drag() { return false; }
        if let Some(existing) = &self.state.active_tooltip_popup {
            if matches!(&existing.kind, AppPopupKind::Tooltip { text: t } if t == &text)
                && (existing.anchor_rect.x - anchor_rect.x).abs() < 1.0
                && (existing.anchor_rect.y - anchor_rect.y).abs() < 1.0
            {
                return false;
            }
        }
        let id = self.state.next_popup_id;
        self.state.next_popup_id += 1;
        self.state.active_tooltip_popup = Some(tooltip_popup(id, text, anchor_rect, &CAPY_TOKENS, input_ns));
        true
    }

    pub fn dismiss_top_popup(&mut self) -> bool {
        if self.state.active_menu_popup.take().is_some() {
            self.components.clear_hover_for(&ComponentKey::Popups);
            return true;
        }
        self.state.active_tooltip_popup.take().is_some()
    }

    pub fn dismiss_all_popups(&mut self) -> bool {
        let a = self.state.active_menu_popup.take().is_some();
        if a {
            self.components.clear_hover_for(&ComponentKey::Popups);
        }
        let b = self.state.active_tooltip_popup.take().is_some();
        a || b
    }

    pub fn build_popup_scene(&self, popup: &AppPopupModel, dark_override: Option<bool>, scale: f32) -> SceneTransaction {
        let hovered = matches!(popup.kind, AppPopupKind::Menu { .. })
            .then(|| self.hovered_popup_item())
            .flatten();
        paint_app_popup_scene(popup, hovered, &self.resolved_tokens(dark_override), scale)
    }

    pub fn popup_pointer_motion(&mut self, pos: [f32; 2]) -> bool {
        let Some(popup) = self.state.active_menu_popup.as_ref() else {
            return false;
        };
        let prev = self.hovered_popup_item();
        match popup.hit_item(pos) {
            Some(index) => {
                self.components.set_hover(Some((ComponentKey::Popups, HitTarget::PopupItem { index })));
            }
            None => {
                self.components.clear_hover_for(&ComponentKey::Popups);
            }
        }
        self.hovered_popup_item() != prev
    }

    pub fn popup_pointer_click(&mut self, pos: [f32; 2]) -> UiEventOutcome {
        let Some(idx) = self.state.active_menu_popup.as_ref().and_then(|p| p.hit_item(pos)) else {
            let mut out = UiEventOutcome::default();
            if self.close_menu_popup() {
                out.popup_changed = true;
                out.a11y_changed = true;
                out.consumed = true;
            }
            return out;
        };
        self.activate_popup_item(idx)
    }

    pub fn activate_popup_item(&mut self, index: usize) -> UiEventOutcome {
        let resp = self.state.activate_popup_item_response(index);
        let mut out = UiEventOutcome::default();
        self.apply_event_response(resp, 0, &mut out);
        out
    }

    pub fn pointer_hover(&mut self, pos: Option<[f32; 2]>, now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let prev_wc = self.window_control_states();
        if self.state.active_menu_popup.is_none() {
            let next_hover = match pos {
                Some(pt) if !self.has_active_drag() => self
                    .state
                    .hits
                    .hit_test_owned(pt)
                    .map(|(_, owner, target, _)| (owner, target.clone())),
                _ => None,
            };
            self.components.route_hover(next_hover);
        } else {
            self.components.clear_hover_if(|k, _| *k != ComponentKey::Popups);
        }
        if self.window_control_states() != prev_wc {
            out.needs_rebuild = true;
            self.state.pending_full_redraw = true;
        }
        let Some(pt) = pos else {
            if self.close_tooltip_popup() { out.popup_changed = true; out.a11y_changed = true; }
            return out;
        };
        if self.state.active_menu_popup.is_some() || self.has_active_drag() {
            if self.close_tooltip_popup() { out.popup_changed = true; out.a11y_changed = true; }
            return out;
        }
        let maximized = self.state.window_chrome.chrome().maximized;
        let control_labels = self.window_control_labels();
        let scrolls = self.live_scroll_hit_offsets();
        let tip = self.state.hits.hit_test_scrolled(pt, &scrolls).and_then(|(_, target, rect)| {
            let label = match target {
                HitTarget::WindowControl { button } => Some(control_labels.label_for(button, maximized).to_owned()),
                HitTarget::ZenButton => Some("Zen Mode".to_owned()),
                HitTarget::HeaderItem { item: HeaderItem::Settings, .. } => Some("Settings".to_owned()),
                HitTarget::HeaderItem { item: HeaderItem::Fullscreen, .. } => Some("Fullscreen".to_owned()),
                HitTarget::HeaderItem { item: HeaderItem::Workspaces, .. } => Some("Workspaces".to_owned()),
                HitTarget::ToolbarTile { control, .. } => Some(format!("{control:?}")),
                _ => None,
            }?;
            Some((label, rect))
        });
        let changed = match tip {
            Some((text, rect)) => self.open_tooltip_popup(text, rect, now_ns),
            None => self.close_tooltip_popup(),
        };
        if changed {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        out
    }

    pub fn pointer_leave(&mut self, viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let event = PointerEvent {
            source: PointerSource::Mouse { button: MouseButton::Primary },
            phase: PointerPhase::Leave,
            pos: [0.0, 0.0],
            viewport,
            now_ns,
        };
        let mut out = UiEventOutcome::default();
        if self.close_tooltip_popup() { out.popup_changed = true; out.a11y_changed = true; }
        let prev_wc = self.window_control_states();
        self.cancel_active_capture(&event, &mut out);
        self.components.route_hover(None);
        if self.window_control_states() != prev_wc {
            out.needs_rebuild = true;
            self.state.pending_full_redraw = true;
        }
        out
    }

    pub fn key_event(&mut self, key: &KeyPress, now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let popups_resp = {
            let mut ctx = CapyCtx::event(&mut self.state, &[]);
            self.components.route_input(&ComponentKey::Popups, &mut ctx, None, Rect::ZERO, ComponentInput::Key(key))
        };
        if popups_resp.consumed {
            self.apply_event_response(popups_resp, now_ns, &mut out);
            return out;
        }
        if key.keysym == KEYSYM_ESCAPE && self.state.snapshot.as_ref().is_some_and(|s| s.customization.drawer.is_some()) {
            out.actions.push(UiAction::Customize { action: CustomizationAction::CloseExpanded });
            out.consumed = true;
            out.needs_rebuild = true;
            out.a11y_changed = true;
            return out;
        }
        if !self.is_renaming_layer()
            && key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo
            && ((!key.modifiers.shift && matches!(key.keysym, 0x6b | 0x4b))
                || (key.modifiers.shift && matches!(key.keysym, 0x70 | 0x50)))
        {
            out.actions.push(UiAction::Invoke { command: CommandId::SearchCommands });
            self.components.set_focus(Some(a11y::COMMAND_SEARCH_NODE_ID));
            out.consumed = true;
            out.needs_rebuild = true;
            out.a11y_changed = true;
            return out;
        }
        let resp = {
            let mut ctx = CapyCtx::event(&mut self.state, &[]);
            self.components.route_input(&ComponentKey::Panel(Panel::Layers), &mut ctx, None, Rect::ZERO, ComponentInput::Key(key))
        };
        self.apply_event_response(resp, now_ns, &mut out);
        out
    }

    pub fn ime_event(&mut self, ime: &ImeEvent, now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let resp = {
            let mut ctx = CapyCtx::event(&mut self.state, &[]);
            self.components.route_input(&ComponentKey::Panel(Panel::Layers), &mut ctx, None, Rect::ZERO, ComponentInput::Ime(ime))
        };
        self.apply_event_response(resp, now_ns, &mut out);
        out
    }

    pub fn build_accessibility_tree(&self) -> TreeUpdate {
        let (tree, root) = a11y::new_tree_builder(&self.state);
        self.components.build_accessibility(&CapyCtx::a11y_read(&self.state), tree, root)
    }

    pub fn apply_accessibility_action(&mut self, req: ActionRequest, now_ns: u64) -> UiEventOutcome {
        let resp = {
            let mut ctx = CapyCtx::event(&mut self.state, &[]);
            self.components.route_accessibility_action(&mut ctx, &req)
        };
        let mut out = UiEventOutcome::default();
        if let Some(resp) = resp {
            self.apply_event_response(resp, now_ns, &mut out);
        }
        out
    }

    fn resolved_tokens(&self, dark_override: Option<bool>) -> CapyTokens {
        if let Some(snapshot) = &self.state.snapshot {
            let dark = dark_override.unwrap_or(snapshot.settings.theme == Theme::Dark);
            if dark == (snapshot.settings.theme == Theme::Dark) {
                CapyTokens::from_palette(&snapshot.settings.palette, dark)
            } else {
                CapyTokens::for_theme(&snapshot.settings.settings, if dark { Theme::Dark } else { Theme::Light }, snapshot.settings.platform)
            }
        } else {
            let dark = dark_override.unwrap_or(true);
            CapyTokens::for_theme(&layer_ui::Settings::default(), if dark { Theme::Dark } else { Theme::Light }, self.state.platform)
        }
    }

    pub fn has_active_drag(&self) -> bool {
        self.components.has_capture()
            || self.state.workspace.has_active_interaction()
            || self.state.bubbles.has_active_interaction()
            || self.state.panels.has_any_active_interaction()
    }

    pub fn set_proof_texture_ready(&mut self, ready: bool) -> bool {
        self.state.panels.send_host_event(Panel::Proof, PanelHostEvent::SetProofTextureReady(ready)).needs_rebuild
    }

    pub fn set_layer_thumbnail(&mut self, layer_id: u64, mask: bool, revision: u64, texture_id: u64) -> bool {
        self.state.panels.send_host_event(Panel::Layers, PanelHostEvent::SetThumbnail { layer_id, mask, revision, texture_id }).needs_rebuild
    }

    pub fn scroll_event(&mut self, pos: [f32; 2], delta: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let Some((owner, key, scroll_id, transform_id, max_scroll_y, rect)) = self.state.hits.hit_test_scroll(pos) else {
            return out;
        };
        let routed = RoutedHit { owner, target: HitTarget::ScrollArea { key, scroll_id, transform_id, max_scroll_y } };
        let scroll = ScrollInput { pos, delta, now_ns };
        let resp = {
            let mut ctx = CapyCtx::event(&mut self.state, &[]);
            self.components.route_input(&owner, &mut ctx, Some(&routed), rect, ComponentInput::Scroll(&scroll))
        };
        self.apply_event_response(resp, now_ns, &mut out);
        out
    }

    pub fn set_canvas_camera_moving(&mut self, moving: bool) -> bool {
        let changed = self.state.canvas_camera_moving != moving;
        self.state.canvas_camera_moving = moving;
        changed
    }

    pub fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        let changed = self.state.glass.ack_chrome_presented(rev);
        if changed { self.state.generations.bump_glass(); }
        changed
    }

    pub fn on_compositor_settled(&mut self, _now_ns: u64) -> bool {
        let handoff = self.next_chrome_rev();
        let changed = !self.has_active_drag()
            && !self.state.drawers.has_animating()
            && self.state.glass.mark_all_moving_settled(handoff);
        if changed { self.state.generations.bump_glass(); }
        changed
    }

    pub fn update_snapshot(&mut self, next: Arc<UiSnapshot>, now_ns: u64) -> bool {
        let had_snapshot = self.state.snapshot.is_some();
        if !had_snapshot { self.state.pending_full_redraw = true; }
        self.state.platform = next.settings.platform;
        let snap_changed = self.state.generations.update_from_snapshot(self.state.snapshot.as_deref(), &next);

        let (ws_reconciled, ws_tx) = self.state.workspace.reconcile(next.acked_action_seq);
        let bubble_tx = self.state.bubbles.reconcile(next.acked_action_seq);
        let panels_reconciled = self.state.panels.reconcile_all(&next, self.state.last_scale);
        let reconciled = ws_reconciled || bubble_tx.is_some();
        if let Some(tx) = ws_tx { self.state.motion.clear_local_offset(tx); }
        if let Some(tx) = bubble_tx { self.state.motion.clear_local_offset(tx); }
        if reconciled {
            let handoff = self.next_chrome_rev();
            if self.state.glass.mark_all_moving_settled(handoff) {
                self.state.generations.bump_glass();
            }
        }

        let zen_now = next.layout.workspace.zen_mode;
        if had_snapshot && zen_now != self.state.last_zen_mode {
            let fade = Transition::new(AnimProp::Opacity, CAPY_TOKENS.motion.ease_out, Duration::from_nanos(ZEN_FADE_DURATION_NS));
            let (from, to) = if zen_now { (1.0, 0.0) } else { (0.0, 1.0) };
            self.state.motion.start(Animation::tween(AnimTarget::Effect(self.state.zen_effect_id), fade, [from, 0.0], [to, 0.0], now_ns));
            for idx in 0..32u32 { self.state.glass.mark_moving(GlassSurfaceId::HeaderBar(idx)); }
            self.state.generations.bump_glass();
        }
        self.state.last_zen_mode = zen_now;

        self.state.drawers.sync_from_snapshot(&next, now_ns, &mut self.state.glass);

        for drawer in next.customization.drawer.iter().chain(next.customization.column_drawers.iter()) {
            let key = ComponentKey::Drawer(drawer_key(drawer.anchor));
            if self.components.get(&key).is_none() { self.components.push(CapyComponent::from_key(&key)); }
            for &panel in drawer.columns.iter().flatten() {
                self.state.panels.ensure_panel(panel);
                let pkey = ComponentKey::Panel(panel);
                if self.components.get(&pkey).is_none() { self.components.push(CapyComponent::from_key(&pkey)); }
            }
        }

        for placement in next.bubble_placements.iter() {
            if let Some(tx) = self.state.property_nodes.bubble_transform(placement.id) && placement.homing {
                let prev_pos = self.state.snapshot.as_ref()
                    .and_then(|s| s.bubble_placements.iter().find(|p| p.id == placement.id))
                    .map_or(placement.center, |p| p.center);
                self.state.motion.retarget(Animation::spring(AnimTarget::Transform(tx), AnimProp::Translation, CAPY_TOKENS.motion.spring, prev_pos, placement.center, now_ns));
                self.state.glass.mark_moving(GlassSurfaceId::Bubble(placement.id));
                self.state.generations.bump_glass();
            }
        }

        match next.command_search.as_ref() {
            Some(search) => {
                let next_param_id = search.parameter.as_ref().map(|p| p.id.clone());
                if !self.state.command_search_was_open || next_param_id != self.state.command_search_param_id {
                    self.state.command_search_query = search.parameter.as_ref()
                        .and_then(|p| p.parameter.as_ref().map(|pm| pm.text.clone()))
                        .unwrap_or_else(|| search.query.clone());
                    self.state.command_search_param_id = next_param_id;
                    self.components.set_focus(Some(a11y::COMMAND_SEARCH_NODE_ID));
                }
                self.state.command_search_was_open = true;
            }
            None => if self.state.command_search_was_open {
                self.state.command_search_was_open = false;
                self.state.command_search_query.clear();
                self.state.command_search_param_id = None;
                if self.components.focused_node() == Some(a11y::COMMAND_SEARCH_NODE_ID) {
                    self.components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
                }
            }
        }

        self.state.snapshot = Some(next);
        snap_changed || reconciled || panels_reconciled
    }

    pub fn pointer_event(&mut self, phase: ContactPhase, button: PointerButton, pos: [f32; 2], viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        self.dispatch_pointer_event(PointerEvent {
            source: PointerSource::Mouse { button: map_button(button) },
            phase: map_phase(phase), pos, viewport, now_ns,
        })
    }

    pub fn touch_event(&mut self, touch_id: u64, phase: ContactPhase, pos: [f32; 2], viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        self.dispatch_pointer_event(PointerEvent {
            source: PointerSource::Touch { id: touch_id },
            phase: map_phase(phase), pos, viewport, now_ns,
        })
    }

    pub fn pen_event(&mut self, phase: ContactPhase, pos: [f32; 2], viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        self.dispatch_pointer_event(PointerEvent {
            source: PointerSource::Pen, phase: map_phase(phase), pos, viewport, now_ns,
        })
    }

    fn dispatch_pointer_event(&mut self, event: PointerEvent) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let scrolls = self.live_scroll_hit_offsets();
        let mut hit_for_down: Option<(RoutedHit<HitTarget, ComponentKey>, Rect)> = None;

        if event.phase == PointerPhase::Down {
            if self.close_tooltip_popup() { out.popup_changed = true; out.a11y_changed = true; }
            let hit = self.state.hits.hit_test_owned_scrolled(event.pos, &scrolls)
                .map(|(_, owner, target, rect)| (RoutedHit { owner, target }, rect));
            let prev_open_menu = self.state.active_menu_popup.as_ref().and_then(|p| match &p.kind {
                AppPopupKind::Menu { menu, .. } => Some(*menu),
                AppPopupKind::Tooltip { .. } => None,
            });
            if prev_open_menu.is_some() {
                self.close_menu_popup();
                out.popup_changed = true;
                out.a11y_changed = true;
                out.consumed = true;
                if let Some((RoutedHit { target: HitTarget::HeaderMenuButton { menu }, .. }, hit_rect)) = hit
                    && prev_open_menu != Some(menu)
                {
                    self.open_menu_popup(menu, hit_rect, event.now_ns);
                }
                return out;
            }
            if !matches!(hit.as_ref().map(|(r, _)| &r.target), Some(HitTarget::HeaderDragRegion)) {
                self.state.window_chrome.clear_drag_click();
            }
            let clicked_rename = hit.as_ref().is_some_and(|(r, _)| matches!(r.target, HitTarget::LayerRenameInput { .. }));
            if self.state.panels.inline_rename_editor().is_some() && !clicked_rename {
                let commit_resp = self.state.panels.send_host_event(Panel::Layers, PanelHostEvent::CommitInlineRename);
                self.apply_event_response(commit_resp, event.now_ns, &mut out);
            }
            if hit.is_none() && self.focus_canvas() { out.a11y_changed = true; }
            hit_for_down = hit;
        }

        let prev_wc = self.window_control_states();
        let hit_for_event = match event.phase {
            PointerPhase::Down => hit_for_down,
            PointerPhase::Move | PointerPhase::Up if self.components.has_capture() => self
                .state
                .hits
                .hit_test_owned_scrolled(event.pos, &scrolls)
                .map(|(_, owner, target, rect)| (RoutedHit { owner, target }, rect)),
            _ => None,
        };
        let resp = {
            let mut ctx = CapyCtx::event(&mut self.state, &scrolls);
            self.components.route_pointer_with_hit(&mut ctx, event, hit_for_event)
        };
        if self.window_control_states() != prev_wc {
            out.needs_rebuild = true;
        }
        let settling_glass = resp.glass_changed && matches!(event.phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave);
        self.apply_event_response(resp, event.now_ns, &mut out);
        if settling_glass {
            let handoff = self.next_chrome_rev();
            self.state.glass.mark_all_moving_settled(handoff);
            self.state.generations.bump_glass();
        }
        out
    }

    fn cancel_active_capture(&mut self, event: &PointerEvent, out: &mut UiEventOutcome) {
        let resp = {
            let mut ctx = CapyCtx::event(&mut self.state, &[]);
            self.components.cancel_capture(&mut ctx, event)
        };
        let settle = resp.glass_changed;
        self.apply_event_response(resp, event.now_ns, out);
        if settle {
            let handoff = self.next_chrome_rev();
            self.state.glass.mark_all_moving_settled(handoff);
            self.state.generations.bump_glass();
        }
    }

    fn apply_event_response(&mut self, resp: EventResponse<AppMsg>, now_ns: u64, out: &mut UiEventOutcome) {
        let mut pending_menu = None;
        for msg in resp.messages {
            match msg {
                AppMsg::Ui(action) => out.actions.push(action),
                AppMsg::Proof(action) => out.proof_actions.push(action),
                AppMsg::Window(cmd) => out.window_command = Some(cmd),
                AppMsg::SelectDrawingTab(id) => out.select_drawing_tab = Some(id),
                AppMsg::CloseConfirm(id, decision) => out.close_confirm_response = Some((id, decision)),
                AppMsg::WorkspaceCloseRecovery(discard) => out.workspace_close_recovery = Some(discard),
                AppMsg::OpenMenu(menu, anchor) => pending_menu = Some((menu, anchor)),
            }
        }
        for effect in &resp.effects {
            match *effect {
                Effect::ScrollTo(..) => {}
                Effect::CancelFling(key) => self.state.motion.cancel_scroll_fling(key),
                Effect::OverrideTransform(tx, offset) => self.state.motion.set_local_offset(tx, offset),
                Effect::ClearOverride(tx) => self.state.motion.clear_local_offset(tx),
                Effect::StartFling(fling) => self.state.motion.start_scroll_fling(fling),
            }
        }
        out.effects.extend(resp.effects);
        if resp.glass_changed {
            self.state.generations.bump_glass();
            out.glass_changed = true;
        }
        if resp.start_window_move { out.window_command.get_or_insert(WindowCommand::StartMove); }
        out.needs_rebuild |= resp.needs_rebuild;
        out.popup_changed |= resp.popup_changed;
        if resp.popup_changed && self.state.active_menu_popup.is_none() {
            self.components.clear_hover_for(&ComponentKey::Popups);
        }
        out.ime_changed |= resp.ime_changed;
        out.a11y_changed |= resp.a11y_changed;
        out.consumed |= resp.consumed;
        if let Some((menu, anchor)) = pending_menu && self.open_menu_popup(menu, anchor, now_ns) {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
    }

    pub fn build_scene(&mut self, viewport: [f32; 2], scale: f32, dark_override: Option<bool>, now_ns: u64) -> BuiltScene {
        self.build_scene_inner(viewport, scale, dark_override, now_ns, None)
    }

    pub fn build_scene_with_inventory(&mut self, viewport: [f32; 2], scale: f32, dark_override: Option<bool>, now_ns: u64) -> (BuiltScene, WorkspaceInventory) {
        let mut inventory = WorkspaceInventory::new(viewport, scale, [0.0; 4]);
        let built = self.build_scene_inner(viewport, scale, dark_override, now_ns, Some(&mut inventory));
        (built, inventory)
    }

    fn build_scene_inner(
        &mut self,
        viewport: [f32; 2],
        scale: f32,
        dark_override: Option<bool>,
        now_ns: u64,
        mut inventory: Option<&mut WorkspaceInventory>,
    ) -> BuiltScene {
        let viewport = [viewport[0].max(1.0), viewport[1].max(1.0)];
        let scale = scale.max(0.5);
        self.state.last_viewport = viewport;
        self.state.last_scale = scale;

        let chrome = self.state.window_chrome.chrome();
        let window_control_states = self.window_control_states();
        let mut transforms = self.state.allocator.build_tree();
        let mut clips = ClipTree::new();
        let mut effects = EffectTree::new();
        let mut scrolls = ScrollTree::new();
        let mut list = DisplayList::new(Size::new(viewport[0], viewport[1]), scale)
            .with_corner_radius(chrome.outer_corner_radius);
        let mut hits = SceneHits::new();
        let mut still_backdrops = Vec::new();
        let mut panel_output = PanelRenderOutput::default();
        let mut property_nodes = ScenePropertyNodes::default();
        let mut group_tabs = HashMap::new();

        let snapshot = self.state.snapshot.clone();
        let snapshot_missing = snapshot.is_none();
        let zen_opacity = snapshot.as_ref().map_or(1.0, |s| if s.layout.workspace.zen_mode { 0.0 } else { 1.0 });
        let zen_effect = effects.push(Some(EffectId::ROOT), zen_opacity);
        self.state.zen_effect_id = zen_effect;
        self.damage.begin_frame();

        let dark = snapshot.as_ref().map_or_else(
            || dark_override.unwrap_or(true),
            |s| dark_override.unwrap_or(s.settings.theme == Theme::Dark),
        );
        let tokens = self.resolved_tokens(dark_override);
        let colors_fp = colors_fingerprint(&tokens);

        let optimistic_layout_owned = self.state.workspace.optimistic_layout().cloned();
        let mut drawer_progress = HashMap::new();
        let mut header_geom = None;
        let mut resolved_owned = None;
        let mut panel_input = PanelRenderInput::default();

        if let Some(snap) = snapshot.as_ref() {
            header_geom = Some(resolve_header_geometry_with_chrome(snap, viewport[0], chrome, &CAPY_TOKENS));
            let mut resolved = if let Some(opt_layout) = optimistic_layout_owned.as_ref() {
                LayoutResolveInput::from(opt_layout.clone()).with_phone(snap.layout.phone.clone()).resolve(viewport).with_panel_bridges()
            } else {
                snap.layout_input.resolve(viewport).with_panel_bridges()
            };
            self.state.panel_vectors.resolve(&mut resolved, scale);
            if let Some(inv) = inventory.as_deref_mut() {
                inv.viewport = viewport;
                inv.scale = scale;
                inv.work_area = [resolved.work_area.x, resolved.work_area.y, resolved.work_area.width, resolved.work_area.height];
            }

            let prev_glass_rev = self.state.chrome_rev_counter;
            let mut next_rev = self.state.chrome_rev_counter.max(self.state.glass.chrome_presented() + 1);
            drawer_progress = self.state.drawers.step_animations(now_ns, &mut self.state.glass, || {
                let r = next_rev;
                next_rev += 1;
                r
            });
            if next_rev != prev_glass_rev {
                self.state.chrome_rev_counter = next_rev;
                self.state.generations.bump_glass();
            }

            for group in &resolved.groups { self.state.panels.ensure_panel(group.active); }
            for drawer in snap.customization.drawer.iter().chain(snap.customization.column_drawers.iter()) {
                for &panel in drawer.columns.iter().flatten() { self.state.panels.ensure_panel(panel); }
            }

            let keys = scene_component_keys(&self.state, snap, &resolved);
            self.components.sync_order(&keys, CapyComponent::from_key);
            panel_input = PanelRenderInput { optimistic_sdr: self.state.panels.optimistic_sdr() };
            resolved_owned = Some(resolved);
        } else {
            let keys = static_component_keys(&self.state.panels);
            self.components.sync_order(&keys, CapyComponent::from_key);
        }

        let effective_layout = snapshot.as_deref().map(|s| {
            optimistic_layout_owned.as_ref().unwrap_or(&s.layout.workspace.layout)
        });
        let want_inventory = inventory.is_some();
        let mut splice = SubtreeSpliceTarget {
            transforms: &mut transforms,
            clips: &mut clips,
            scrolls: &mut scrolls,
            list: &mut list,
            hits: &mut hits.0,
            still_backdrops: &mut still_backdrops,
        };
        let frame = BuildFrameCtx {
            snapshot: snapshot.as_deref(),
            effective_layout,
            resolved: resolved_owned.as_ref(),
            header_geometry: header_geom.as_ref(),
            tokens,
            colors_fp,
            dark,
            chrome,
            window_control_states,
            zen_effect,
            drawer_progress: &drawer_progress,
            panel_input,
            viewport,
            scale,
            want_inventory,
        };
        let ctx = CapyCtx::build(&self.state, frame);
        let damage = &mut self.damage;
        self.components.build_scene_with(
            &ctx,
            viewport,
            scale,
            &mut splice,
            HitTarget::translated_and_rebased,
            |comp, subtree, translation, offsets| {
                match comp {
                    CapyComponent::CollapsedColumn(id) => {
                        if let Some(tx) = subtree.root_transform { property_nodes.collapsed_columns.insert(*id, tx); }
                    }
                    CapyComponent::Group(g) => {
                        if let Some(tx) = subtree.root_transform { property_nodes.groups.insert(g.id, tx); }
                        rebase_panel_output(&g.panel_output, translation, offsets.scroll, &mut panel_output, &mut property_nodes);
                        rebase_group_metadata(g.id, g.group_tabs.as_ref(), g.inventory.as_ref(), translation, &mut group_tabs, inventory.as_deref_mut());
                    }
                    CapyComponent::Drawer(d) => {
                        if let Some(tx) = subtree.root_transform {
                            property_nodes.drawers.insert(d.key, tx);
                            if let Some(snap) = snapshot.as_deref() && let Some(group) = drawer_column_group(snap, d.key) {
                                property_nodes.groups.insert(group, tx);
                            }
                        }
                        rebase_panel_output(&d.panel_output, translation, offsets.scroll, &mut panel_output, &mut property_nodes);
                    }
                    CapyComponent::Bubble(id) => {
                        if let Some(tx) = subtree.root_transform { property_nodes.bubbles.insert(*id, tx); }
                    }
                    _ => {}
                }
                damage.record_subtree(comp.key(), subtree, translation, &CAPY_TOKENS);
            },
        );

        if snapshot.is_some() {
            self.state.workspace.sync_drag_transform(&property_nodes);
            for (&id, &tx) in &property_nodes.bubbles { self.state.bubbles.sync_drag_transform(id, tx); }
            for (&key, binding) in &panel_output.scroll_bindings {
                self.state.panels.on_scroll_built(key, *binding);
                self.state.motion.rebind_scroll_fling(key, binding.scroll_id, binding.transform_id, binding.max_scroll_y);
            }
            if let Some(rect) = panel_output.inline_rename_rect {
                let _ = self.state.panels.send_host_event(Panel::Layers, PanelHostEvent::SetInlineRenameRect { rect, scale });
            }
            self.state.header_geometry = header_geom;
            self.state.resolved = resolved_owned;
            self.state.group_tabs = group_tabs;
        }
        self.state.property_nodes = property_nodes.clone();

        if chrome.outer_corner_radius > 0.0 {
            let vp_rect = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
            for entry in &mut still_backdrops {
                let clipped = entry.rect.intersect(vp_rect);
                if clipped.is_empty() {
                    entry.rect = Rect::ZERO;
                } else {
                    entry.rect = clipped;
                    entry.radii = concentric_window_radii(clipped, entry.radii, viewport, chrome.outer_corner_radius);
                }
            }
            still_backdrops.retain(|entry| !entry.rect.is_empty());
        }

        transforms.resolve();
        effects.resolve();
        let hit_regions = hits.to_hit_test_regions();
        self.state.hits = hits;

        let force_full = snapshot_missing || std::mem::take(&mut self.state.pending_full_redraw);
        let surface_key = SurfaceDamageKey {
            viewport_bits: [viewport[0].to_bits(), viewport[1].to_bits()],
            scale_bits: scale.to_bits(),
            dark,
            chrome,
        };
        let (full_redraw, dirty_rects) = self.damage.finish_frame(surface_key, zen_opacity, viewport, force_full);

        let mut scene = SceneTransaction {
            display_list: Arc::new(list), transforms, clips, effects, scrolls, hit_regions, dirty_rects, full_redraw,
        };
        if self.state.motion.is_active() {
            let mut motion_copy = self.state.motion.clone();
            let step = motion_copy.apply_and_step(now_ns, &mut scene);
            if !step.dirty_rects.is_empty() && !scene.full_redraw {
                scene.dirty_rects.extend(step.dirty_rects);
            }
        }

        BuiltScene {
            scene,
            still_backdrops,
            need_full_cache: self.state.glass.need_full_cache() || self.state.drawers.has_animating() || self.state.motion.is_active(),
            need_subsurface_sync: self.state.glass.need_subsurface_sync(self.state.canvas_camera_moving),
            motion: self.state.motion.clone(),
            zen_effect,
            requested_thumbnails: panel_output.requested_thumbnails,
            navigator_overviews: panel_output.navigator_overviews,
            property_nodes,
        }
    }

    fn next_chrome_rev(&mut self) -> u64 {
        let rev = self.state.chrome_rev_counter.max(self.state.glass.chrome_presented() + 1);
        self.state.chrome_rev_counter = rev + 1;
        rev
    }

    #[cfg(test)]
    pub(crate) fn header_revision(&self) -> u64 {
        self.components.revision(&ComponentKey::Header).unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn group_revision(&self, group_id: u32) -> Option<u64> {
        self.components.revision(&ComponentKey::Group(group_id))
    }

    #[cfg(test)]
    pub(crate) fn group_revisions(&self) -> HashMap<u32, u64> {
        self.components.iter().filter_map(|c| match c.key() {
            ComponentKey::Group(id) => self.components.revision(&ComponentKey::Group(id)).map(|r| (id, r)),
            _ => None,
        }).collect()
    }

    #[cfg(test)]
    pub(crate) fn bubble_revision(&self, id: u32) -> Option<u64> {
        self.components.revision(&ComponentKey::Bubble(id))
    }
}

fn static_component_keys(panels: &PanelRegistry) -> Vec<ComponentKey> {
    let mut keys = vec![ComponentKey::Header, ComponentKey::Workspace, ComponentKey::Canvas, ComponentKey::Popups];
    keys.extend(panels.registered_panels().iter().copied().map(ComponentKey::Panel));
    keys
}

fn scene_component_keys(state: &HostState, snapshot: &UiSnapshot, resolved: &ResolvedLayout) -> Vec<ComponentKey> {
    let mut keys = vec![ComponentKey::Header, ComponentKey::Bridges];
    keys.extend(resolved.collapsed.iter().map(|c| ComponentKey::CollapsedColumn(c.id)));
    keys.extend(state.workspace.ordered_group_ids(resolved, snapshot.workspace_update.drag.as_ref()).into_iter().map(ComponentKey::Group));
    keys.push(ComponentKey::Workspace);
    keys.push(ComponentKey::DropHint);
    let drawers = snapshot.customization.drawer.iter().chain(snapshot.customization.column_drawers.iter());
    keys.extend(drawers.clone().map(|d| ComponentKey::Drawer(drawer_key(d.anchor))));
    keys.extend(snapshot.bubbles.iter().map(|b| ComponentKey::Bubble(b.view.id)));
    keys.push(ComponentKey::Canvas);
    keys.push(ComponentKey::Popups);
    keys.extend(state.panels.registered_panels().iter().copied().map(ComponentKey::Panel));
    for group in &resolved.groups {
        if matches!(group.active, Panel::CustomToolbar(_)) { keys.push(ComponentKey::Panel(group.active)); }
    }
    for drawer in drawers {
        for &panel in drawer.columns.iter().flatten() {
            if matches!(panel, Panel::CustomToolbar(_)) { keys.push(ComponentKey::Panel(panel)); }
        }
    }
    keys
}

fn canvas_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| s.canvas_bar.is_some() || s.host.host_error.is_some() || s.host.notice.is_some())
}

fn canvas_overlay_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    if f.snapshot.is_none() { return 0; }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f.viewport.map(f32::to_bits).hash(&mut h);
    f.scale.to_bits().hash(&mut h);
    f.colors_fp.hash(&mut h);
    s.generations.stamp(CHROME_DEP_HOST | CHROME_DEP_CANVAS_BAR | CHROME_DEP_LOCALIZATION).hash(&mut h);
    h.finish()
}

fn build_canvas_overlay(ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
    let f = ctx.frame();
    let Some(snapshot) = f.snapshot else { return; };
    let mut union_bounds = Rect::ZERO;
    if let Some(bar) = snapshot.canvas_bar.as_ref()
        && let Some(bar_rect) = paint_canvas_bar_overlay(bar, f.viewport, &f.tokens.color, out)
    {
        union_bounds = union_bounds.union(bar_rect);
        out.content_damage_base.push(bar_rect);
    }
    let banner = host_banner_rect(f.viewport);
    if let Some(message) = snapshot.host.host_error.as_deref().or_else(|| snapshot.host.notice.as_ref().map(|n| n.text.as_str())) {
        let is_error = snapshot.host.host_error.is_some();
        union_bounds = union_bounds.union(banner);
        out.content_damage_base.push(banner);
        out.push_quad(banner, Radii::uniform(12.0), ShapeKind::Squircle, f.tokens.color.surface.0, if is_error { f.tokens.color.error.0 } else { f.tokens.color.border.0 }, 1.0, TransformId::ROOT, None, EffectId::ROOT);
        out.push_text(message, Rect::new(banner.x + 14.0, banner.y + 10.0, banner.width - 28.0, 16.0), 12.5, if is_error { f.tokens.color.error.0 } else { f.tokens.color.text.0 }, 400.0, TextAlign::Center, TransformId::ROOT, None, EffectId::ROOT);
    }
    if let Some(notice) = snapshot.host.notice.as_ref() {
        let frame = || {
            let mut frame = Node::new(Role::Status);
            frame.set_author_id("canvas-notice");
            frame.set_label(notice.text.as_str());
            frame.set_bounds(ak_rect(banner));
            frame
        };
        out.push_a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_NOTICE_NODE_ID, frame, ComponentKey::Canvas);
        out.push_a11y_owned(
            Some(a11y::CANVAS_NOTICE_NODE_ID),
            a11y::CANVAS_NOTICE_TEXT_NODE_ID,
            || a11y::label_node("canvas-notice-text", notice.text.as_str(), banner),
            ComponentKey::Canvas,
        );
    }
    if let Some(err) = snapshot.host.host_error.as_deref() {
        out.push_a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
            a11y::CANVAS_STATUS_NODE_ID,
            || a11y::label_node("canvas-status", err, banner),
            ComponentKey::Canvas,
        );
    }
    out.base_rect = union_bounds;
}

fn handle_canvas_pointer(hit: Option<&HitTarget>, event: &PointerEvent) -> EventResponse<AppMsg> {
    if event.phase != PointerPhase::Down { return EventResponse::ignored(); }
    match hit {
        Some(HitTarget::CanvasBarAction { context, action, enabled, .. }) => {
            let mut resp = EventResponse::consumed();
            if *enabled {
                resp.messages.push(AppMsg::Ui(UiAction::CanvasBarEdit { context: *context, action: Box::new(action.clone()) }));
                resp.needs_rebuild = true;
                resp.a11y_changed = true;
            }
            resp
        }
        _ => EventResponse::ignored(),
    }
}

fn popups_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.state().workspace_close_recovery_open
        || ctx.frame().snapshot.is_some_and(|s| s.command_search.is_some() || pending_close_confirm(&s.host.requests).is_some())
}

fn popups_overlay_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f.viewport.map(f32::to_bits).hash(&mut h);
    f.scale.to_bits().hash(&mut h);
    f.colors_fp.hash(&mut h);
    f.resolved.map(|r| bounds_bits(r.work_area)).hash(&mut h);
    s.workspace_close_recovery_open.hash(&mut h);
    s.command_search_query.hash(&mut h);
    s.generations
        .stamp(CHROME_DEP_HOST | CHROME_DEP_COMMAND_SEARCH | CHROME_DEP_LOCALIZATION)
        .hash(&mut h);
    h.finish()
}

fn build_popups_overlay(ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snapshot) = f.snapshot else { return; };
    let loc = &snapshot.settings.localization;
    let work_area = f.resolved.map_or(Bounds { x: 0.0, y: 0.0, width: f.viewport[0], height: f.viewport[1] }, |r| r.work_area);
    let mut painted = false;
    if let Some(search) = snapshot.command_search.as_ref() {
        paint_command_search_overlay(search, &s.command_search_query, loc, work_area, f.viewport, &f.tokens.color, out);
        painted = true;
    }
    if let Some((req_id, heading)) = pending_close_confirm(&snapshot.host.requests) {
        let spec = layer_ui::new_document_spec(loc);
        let save_label = loc.text(MessageId::COMMON_SAVE);
        let buttons = [
            ModalDialogButton { label: spec.cancel.as_ref(), fill: f.tokens.color.control_fill.0, text_color: f.tokens.color.text.0, target: HitTarget::CloseConfirmAction { id: req_id, decision: CloseDecision::Cancel }, a11y_id: a11y::CLOSE_CONFIRM_CANCEL_NODE_ID },
            ModalDialogButton { label: spec.discard.as_ref(), fill: f.tokens.color.destructive_fill.0, text_color: f.tokens.color.destructive.0, target: HitTarget::CloseConfirmAction { id: req_id, decision: CloseDecision::Discard }, a11y_id: a11y::CLOSE_CONFIRM_DISCARD_NODE_ID },
            ModalDialogButton { label: save_label.as_ref(), fill: f.tokens.color.accent.0, text_color: f.tokens.color.accent_fg.0, target: HitTarget::CloseConfirmAction { id: req_id, decision: CloseDecision::Save }, a11y_id: a11y::CLOSE_CONFIRM_SAVE_NODE_ID },
        ];
        paint_modal_dialog(ModalDialogProps {
            viewport: f.viewport, card_w: 420.0, heading, description: spec.unsaved_description.as_ref(),
            backdrop: HitTarget::CloseConfirmBackdrop, buttons: &buttons, btn_gap: 8.0,
            dialog_id: a11y::CLOSE_CONFIRM_DIALOG_NODE_ID, focus_id: a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
        }, &f.tokens.color, out);
        painted = true;
    }
    if s.workspace_close_recovery_open {
        let copy = layer_ui::bootstrap_view(loc);
        let buttons = [
            ModalDialogButton { label: copy.common.keep_open.as_ref(), fill: f.tokens.color.control_fill.0, text_color: f.tokens.color.text.0, target: HitTarget::WorkspaceCloseRecoveryAction { discard: false }, a11y_id: a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID },
            ModalDialogButton { label: copy.recovery.close_without_saving.as_ref(), fill: f.tokens.color.destructive_fill.0, text_color: f.tokens.color.destructive.0, target: HitTarget::WorkspaceCloseRecoveryAction { discard: true }, a11y_id: a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID },
        ];
        paint_modal_dialog(ModalDialogProps {
            viewport: f.viewport, card_w: 400.0, heading: copy.recovery.workspace_not_saved.as_ref(),
            description: copy.recovery.close_save_failed.as_ref(),
            backdrop: HitTarget::WorkspaceCloseRecoveryBackdrop, buttons: &buttons, btn_gap: 10.0,
            dialog_id: a11y::WORKSPACE_CLOSE_DIALOG_NODE_ID, focus_id: a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
        }, &f.tokens.color, out);
        painted = true;
    }
    if painted {
        out.base_rect = Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]);
    }
}

fn a11y_action(msg: AppMsg) -> EventResponse<AppMsg> {
    let mut r = EventResponse::action(msg);
    r.a11y_changed = true;
    r
}

fn handle_popups_pointer(ctx: &mut CapyCtx<'_>, hit: Option<&HitTarget>, event: &PointerEvent) -> EventResponse<AppMsg> {
    if event.phase != PointerPhase::Down { return EventResponse::ignored(); }
    match hit {
        Some(HitTarget::CloseConfirmBackdrop) => ctx.state().pending_close_confirm()
            .map_or_else(EventResponse::ignored, |(id, _)| a11y_action(AppMsg::CloseConfirm(id, CloseDecision::Cancel))),
        Some(HitTarget::CloseConfirmAction { id, decision }) => a11y_action(AppMsg::CloseConfirm(*id, *decision)),
        Some(HitTarget::WorkspaceCloseRecoveryBackdrop) => a11y_action(AppMsg::WorkspaceCloseRecovery(false)),
        Some(HitTarget::WorkspaceCloseRecoveryAction { discard }) => a11y_action(AppMsg::WorkspaceCloseRecovery(*discard)),
        Some(HitTarget::CommandSearchBackdrop | HitTarget::CommandSearchClose) => {
            a11y_action(AppMsg::Ui(UiAction::CommandSearch { action: CommandSearchAction::Close }))
        }
        Some(HitTarget::CommandSearchInput) => {
            let mut r = EventResponse::consumed().with_focus(a11y::COMMAND_SEARCH_NODE_ID);
            r.a11y_changed = true;
            r
        }
        Some(HitTarget::CommandSearchResult { id, enabled, .. }) => {
            let mut r = EventResponse::consumed();
            if *enabled {
                let state = ctx.state();
                let value = state.snapshot.as_deref()
                    .and_then(|s| s.command_search.as_ref().as_ref())
                    .and_then(|cs| cs.parameter.as_ref())
                    .map(|_| state.command_search_query.clone());
                r.messages.push(AppMsg::Ui(UiAction::CommandSearch { action: CommandSearchAction::Execute { id: id.clone(), value } }));
                r.needs_rebuild = true;
                r.a11y_changed = true;
            }
            r
        }
        _ => EventResponse::ignored(),
    }
}

fn handle_popups_key(ctx: &mut CapyCtx<'_>, key: &KeyPress) -> EventResponse<AppMsg> {
    let state = ctx.state_mut();
    if state.workspace_close_recovery_open && (key.keysym == KEYSYM_ESCAPE || key.keysym == KEYSYM_RETURN) {
        return a11y_action(AppMsg::WorkspaceCloseRecovery(false));
    }
    if let Some((id, _)) = state.pending_close_confirm() {
        let decision = match key.keysym {
            KEYSYM_ESCAPE => Some(CloseDecision::Cancel),
            KEYSYM_RETURN => Some(CloseDecision::Save),
            _ => None,
        };
        if let Some(decision) = decision { return a11y_action(AppMsg::CloseConfirm(id, decision)); }
    }
    if key.keysym == KEYSYM_ESCAPE && state.active_menu_popup.is_some() {
        state.active_menu_popup = None;
        let mut r = EventResponse::consumed();
        r.popup_changed = true;
        r.a11y_changed = true;
        return r;
    }
    if let Some(entering_param) = state.snapshot.as_deref().and_then(|s| s.command_search.as_ref().as_ref()).map(|s| s.parameter.is_some()) {
        if key.keysym == KEYSYM_ESCAPE {
            return a11y_action(AppMsg::Ui(UiAction::CommandSearch { action: CommandSearchAction::Back }));
        }
        if key.keysym == KEYSYM_RETURN || key.keysym == KEYSYM_KP_ENTER {
            return a11y_action(AppMsg::Ui(UiAction::CommandSearch { action: CommandSearchAction::Commit { text: state.command_search_query.clone() } }));
        }
        if !entering_param && (key.keysym == KEYSYM_UP || key.keysym == KEYSYM_DOWN) {
            return a11y_action(AppMsg::Ui(UiAction::CommandSearch { action: CommandSearchAction::Move { delta: if key.keysym == KEYSYM_UP { -1 } else { 1 } } }));
        }
        let query_edited = if key.keysym == KEYSYM_BACKSPACE {
            state.command_search_query.pop();
            true
        } else if !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo
            && !key.utf8.is_empty() && key.utf8.chars().all(|c| !c.is_control())
        {
            state.command_search_query.push_str(&key.utf8);
            true
        } else {
            false
        };
        if query_edited {
            let mut r = EventResponse::consumed().with_rebuild();
            if !entering_param {
                r.messages.push(AppMsg::Ui(UiAction::CommandSearch { action: CommandSearchAction::Query { text: state.command_search_query.clone() } }));
            }
            r.a11y_changed = true;
            return r;
        }
    }
    EventResponse::ignored()
}

fn host_banner_rect(viewport: [f32; 2]) -> Rect {
    let (banner_w, banner_h) = ((viewport[0] - 48.0).clamp(220.0, 520.0), 36.0);
    Rect::new(((viewport[0] - banner_w) * 0.5).round(), (viewport[1] - banner_h - 18.0).max(8.0).round(), banner_w, banner_h)
}

fn paint_canvas_bar_overlay(bar: &CanvasBarView, viewport: [f32; 2], colors: &ColorTokens, out: &mut SubtreeBuilder) -> Option<Rect> {
    struct BarButton {
        author_id: String,
        label: String,
        display: String,
        action: UiAction,
        enabled: bool,
        accent: bool,
        checkable: bool,
        selected: bool,
    }

    let mut buttons: Vec<BarButton> = Vec::new();
    for item in bar.items.iter().chain(&bar.completion) {
        if let Some(menu) = item.menu {
            let ToolOption::Action { state, .. } = &item.option else { continue; };
            buttons.push(BarButton {
                author_id: format!("canvas-bar-menu-{}", menu.id()),
                label: item.label.to_string(), display: item.label.to_string(),
                action: UiAction::Invoke { command: state.id }, enabled: state.enabled,
                accent: item.accent, checkable: false, selected: false,
            });
            continue;
        }
        match &item.option {
            ToolOption::Action { state, checkable, .. } => {
                let slug = a11y::command_id_slug(state.id);
                let display = if item.label.is_empty() { state.label.to_string() } else { item.label.to_string() };
                buttons.push(BarButton {
                    author_id: format!("canvas-bar-{slug}"), label: state.label.to_string(), display,
                    action: UiAction::Invoke { command: state.id }, enabled: state.enabled,
                    accent: item.accent, checkable: *checkable, selected: state.selected,
                });
            }
            ToolOption::Choice { id, label, segmented, items, .. } => {
                if *segmented {
                    for (idx, entry) in items.iter().enumerate() {
                        buttons.push(BarButton {
                            author_id: format!("canvas-bar-choice-{id}-{idx}"),
                            label: entry.label.to_string(), display: entry.label.to_string(),
                            action: entry.action.clone(), enabled: entry.enabled,
                            accent: false, checkable: true, selected: entry.selected,
                        });
                    }
                } else if let Some(entry) = items.iter().find(|e| e.selected).or_else(|| items.first()) {
                    buttons.push(BarButton {
                        author_id: format!("canvas-bar-choice-{id}"),
                        label: label.to_string(), display: entry.label.to_string(),
                        action: entry.action.clone(), enabled: entry.enabled,
                        accent: false, checkable: false, selected: false,
                    });
                }
            }
            _ => {}
        }
    }
    if buttons.is_empty() { return None; }

    let (gap, pad, btn_h) = (6.0_f32, 6.0_f32, 32.0_f32);
    let widths: Vec<f32> = buttons.iter().map(|b| (b.display.chars().count() as f32 * 7.2 + 20.0).clamp(36.0, 148.0)).collect();
    let total_w = (widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32 + pad * 2.0)
        .min((viewport[0] - 24.0).max(120.0));
    let bar_h = btn_h + pad * 2.0;
    let bar_rect = Rect::new(((viewport[0] - total_w) * 0.5).round(), (viewport[1] - bar_h - 60.0).max(52.0).round(), total_w, bar_h);
    out.push_quad(bar_rect, Radii::uniform(14.0), ShapeKind::Squircle, colors.surface.0, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);

    let mut x = bar_rect.x + pad;
    let avail = (bar_rect.width - pad * 2.0 - gap * widths.len().saturating_sub(1) as f32).max(32.0);
    let raw_sum = widths.iter().sum::<f32>().max(1.0);
    let scale = (avail / raw_sum).min(1.0);
    let mut bar_children = Vec::with_capacity(buttons.len());
    let mut bar_a11y_bounds = Rect::ZERO;
    for (idx, (btn, raw_w)) in buttons.into_iter().zip(widths).enumerate() {
        let w = (raw_w * scale).max(24.0);
        let r = Rect::new(x, bar_rect.y + pad, w, btn_h);
        let fill = if btn.accent || btn.selected { colors.accent.0 } else { colors.control_fill.0 };
        let fg = if btn.accent || btn.selected { colors.accent_fg.0 } else if btn.enabled { colors.text.0 } else { colors.secondary_text.0 };
        out.push_quad(r, Radii::uniform(8.0), ShapeKind::Squircle, fill, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
        out.push_text(btn.display.as_str(), Rect::new(r.x + 6.0, r.y + (r.height - 16.0) * 0.5, (r.width - 12.0).max(8.0), 16.0), 12.5, fg, 400.0, TextAlign::Center, TransformId::ROOT, None, EffectId::ROOT);
        out.hits.push(r, true, None, HitTarget::CanvasBarAction {
            context: bar.context, action: btn.action, enabled: btn.enabled,
        });
        let bid = NodeId(a11y::CANVAS_BAR_ITEM_BASE + idx as u64);
        let node = || {
            let mut node = Node::new(Role::Button);
            node.set_author_id(btn.author_id);
            node.set_label(btn.label);
            node.set_bounds(ak_rect(r));
            if btn.checkable { node.set_toggled(toggled(btn.selected)); }
            set_click_enabled(&mut node, btn.enabled);
            node
        };
        out.push_a11y_owned(None, bid, node, ComponentKey::Canvas);
        bar_children.push(bid);
        bar_a11y_bounds = a11y::union_non_empty(bar_a11y_bounds, r);
        x += w + gap;
    }
    if !bar_children.is_empty() {
        let bar_node = || {
            let mut bar_node = Node::new(Role::Toolbar);
            bar_node.set_author_id("canvas-action-bar");
            bar_node.set_label("Canvas actions");
            bar_node.set_bounds(ak_rect(bar_a11y_bounds));
            bar_node.set_children(bar_children);
            bar_node
        };
        out.push_a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_ACTION_BAR_NODE_ID, bar_node, ComponentKey::Canvas);
    }
    Some(bar_rect)
}

fn paint_command_search_overlay(search: &CommandSearchView, query_text: &str, loc: &Localizer, work_area: Bounds, viewport: [f32; 2], colors: &ColorTokens, out: &mut SubtreeBuilder) {
    out.hits.push(Rect::new(0.0, 0.0, viewport[0], viewport[1]), true, None, HitTarget::CommandSearchBackdrop);

    let placed = COMMAND_SEARCH_STYLE.placement(viewport, work_area, false);
    let (inset, gap, row_h, row_gap) = (COMMAND_SEARCH_STYLE.inset as f32, COMMAND_SEARCH_STYLE.gap as f32, COMMAND_SEARCH_STYLE.row_height as f32, 2.0_f32);
    let card_w = placed.width.max(240.0).min((viewport[0] - 16.0).max(240.0));
    let (card_x, card_y) = (((viewport[0] - card_w) * 0.5).max(8.0).round(), placed.y.max(16.0).round());
    let entering_param = search.parameter.is_some();
    let max_rows = (((viewport[1] - card_y - 104.0) / (row_h + row_gap)).floor() as usize).clamp(1, 10);
    let visible_rows = if entering_param { 0 } else { search.results.len().min(max_rows) };
    let rows_h = if visible_rows > 0 { gap + visible_rows as f32 * row_h + visible_rows.saturating_sub(1) as f32 * row_gap } else { 0.0 };
    let card = Rect::new(card_x, card_y, card_w, (inset * 2.0 + 32.0 + rows_h + 24.0).min((viewport[1] - card_y - 8.0).max(96.0)));
    out.push_quad(card, Radii::uniform(COMMAND_SEARCH_STYLE.radius as f32), ShapeKind::Squircle, colors.surface.0, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);

    let close_sz = 32.0_f32;
    let input_rect = Rect::new(card.x + inset, card.y + inset, (card.width - inset * 2.0 - close_sz - gap).max(80.0), 32.0);
    let close_rect = Rect::new(card.max_x() - inset - close_sz, card.y + inset, close_sz, close_sz);

    out.push_quad(input_rect, Radii::uniform(8.0), ShapeKind::Squircle, colors.control_fill.0, colors.accent.0, 1.5, TransformId::ROOT, None, EffectId::ROOT);
    out.push_text(query_text, Rect::new(input_rect.x + 10.0, input_rect.y + 7.0, (input_rect.width - 20.0).max(8.0), 18.0), 13.0, colors.text.0, 400.0, TextAlign::Start, TransformId::ROOT, None, EffectId::ROOT);
    out.hits.push(input_rect, true, None, HitTarget::CommandSearchInput);

    out.push_a11y(None, a11y::COMMAND_SEARCH_RUN_NODE_ID, || text_run_node(query_text.to_owned(), input_rect));
    out.push_a11y(None, a11y::COMMAND_SEARCH_NODE_ID, || {
        let input_label = search.parameter.as_ref().map(|p| p.label.clone())
            .unwrap_or_else(|| loc.text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS).to_string());
        let mut input_node = Node::new(Role::SearchInput);
        input_node.set_author_id("command-search");
        input_node.set_label(input_label);
        input_node.set_value(query_text);
        input_node.set_bounds(ak_rect(input_rect));
        input_node.set_children(vec![a11y::COMMAND_SEARCH_RUN_NODE_ID]);
        input_node.add_action(Action::SetValue);
        input_node.add_action(Action::Focus);
        input_node
    });

    out.push_quad(close_rect, Radii::uniform(8.0), ShapeKind::Squircle, colors.control_fill.0, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
    out.push_icon(Rect::new(close_rect.x + 8.0, close_rect.y + 8.0, 16.0, 16.0), "window-close", colors.text.0, TransformId::ROOT, None, EffectId::ROOT);
    out.hits.push(close_rect, true, None, HitTarget::CommandSearchClose);
    out.push_a11y(None, a11y::COMMAND_SEARCH_CLOSE_NODE_ID, || labeled_button("command-search-close", loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH).as_ref(), close_rect));

    let mut bar_children = vec![a11y::COMMAND_SEARCH_NODE_ID, a11y::COMMAND_SEARCH_CLOSE_NODE_ID];
    let mut bar_bounds = input_rect.union(close_rect);

    if !entering_param {
        let mut ry = input_rect.max_y() + gap;
        let mut result_ids = Vec::with_capacity(visible_rows);
        let mut results_bounds = Rect::ZERO;
        for (idx, cmd) in search.results.iter().take(visible_rows).enumerate() {
            let row_rect = Rect::new(card.x + inset, ry, card.width - inset * 2.0, row_h);
            let is_selected = idx == search.selected;
            out.push_quad(row_rect, Radii::uniform(8.0), ShapeKind::Squircle, if is_selected { colors.selection.0 } else { [0.0; 4] }, if is_selected { colors.accent.0 } else { [0.0; 4] }, if is_selected { 1.0 } else { 0.0 }, TransformId::ROOT, None, EffectId::ROOT);
            let fg = if cmd.enabled { colors.text.0 } else { colors.secondary_text.0 };
            out.push_text(cmd.label.as_str(), Rect::new(row_rect.x + 12.0, row_rect.y + (row_rect.height - 18.0) * 0.5, (row_rect.width - 24.0).max(8.0), 18.0), 13.0, fg, 400.0, TextAlign::Start, TransformId::ROOT, None, EffectId::ROOT);
            out.hits.push(row_rect, true, None, HitTarget::CommandSearchResult { index: idx, id: cmd.id.clone(), enabled: cmd.enabled });
            let rid = NodeId(a11y::COMMAND_RESULT_BASE + idx as u64);
            out.push_a11y(None, rid, || {
                let mut row = Node::new(Role::Button);
                row.set_author_id(format!("command-result-{idx}"));
                row.set_label(cmd.label.as_str());
                row.set_bounds(ak_rect(row_rect));
                set_click_enabled(&mut row, cmd.enabled);
                row
            });
            result_ids.push(rid);
            results_bounds = a11y::union_non_empty(results_bounds, row_rect);
            ry += row_h + row_gap;
        }
        if !result_ids.is_empty() {
            out.push_a11y(None, a11y::COMMAND_RESULTS_NODE_ID, || {
                let mut list = Node::new(Role::Group);
                list.set_author_id("command-results");
                list.set_label(loc.text(MessageId::COMMANDS_COMMANDS).as_ref());
                list.set_bounds(ak_rect(results_bounds));
                list.set_children(result_ids);
                list
            });
            bar_children.push(a11y::COMMAND_RESULTS_NODE_ID);
            bar_bounds = bar_bounds.union(results_bounds);
        }
    }

    out.push_a11y(Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID), a11y::COMMAND_BAR_NODE_ID, || {
        let mut bar = Node::new(Role::Dialog);
        bar.set_author_id("command-bar");
        bar.set_label(loc.text(MessageId::NATIVE_SEARCH_TITLE).as_ref());
        bar.set_bounds(ak_rect(bar_bounds));
        bar.set_children(bar_children);
        bar
    });
    out.request_a11y_focus(FocusPriority::SEARCH, a11y::COMMAND_SEARCH_NODE_ID);
}

struct ModalDialogButton<'a> {
    label: &'a str,
    fill: [f32; 4],
    text_color: [f32; 4],
    target: HitTarget,
    a11y_id: NodeId,
}

struct ModalDialogProps<'a> {
    viewport: [f32; 2],
    card_w: f32,
    heading: &'a str,
    description: &'a str,
    backdrop: HitTarget,
    buttons: &'a [ModalDialogButton<'a>],
    btn_gap: f32,
    dialog_id: NodeId,
    focus_id: NodeId,
}

fn paint_modal_dialog(props: ModalDialogProps<'_>, colors: &ColorTokens, out: &mut SubtreeBuilder) {
    let vp_rect = Rect::new(0.0, 0.0, props.viewport[0], props.viewport[1]);
    out.push_quad(vp_rect, Radii::ZERO, ShapeKind::Squircle, colors.scrim.0, [0.0; 4], 0.0, TransformId::ROOT, None, EffectId::ROOT);
    out.hits.push(vp_rect, true, None, props.backdrop);

    let card_w = props.card_w.min((props.viewport[0] - 32.0).max(260.0));
    let card_h = 172.0_f32;
    let card = Rect::new(((props.viewport[0] - card_w) * 0.5).round(), ((props.viewport[1] - card_h) * 0.5).round(), card_w, card_h);
    out.push_quad(card, Radii::uniform(16.0), ShapeKind::Squircle, colors.surface.0, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
    out.push_text(props.heading, Rect::new(card.x + 20.0, card.y + 20.0, card.width - 40.0, 24.0), 15.0, colors.text.0, 600.0, TextAlign::Start, TransformId::ROOT, None, EffectId::ROOT);
    out.list.push(DrawCmd::TextRun(
        TextRun::new(props.description, Rect::new(card.x + 20.0, card.y + 52.0, card.width - 40.0, 48.0), 12.5, colors.secondary_text.0, TransformId::ROOT, None, EffectId::ROOT)
            .with_max_lines(Some(3)),
    ));
    let count = props.buttons.len().max(1) as f32;
    let btn_h = 34.0;
    let btn_w = (card.width - 40.0 - props.btn_gap * (count - 1.0)) / count;
    let btn_y = card.max_y() - btn_h - 18.0;
    let mut dialog_children = Vec::with_capacity(props.buttons.len());
    for (idx, btn) in props.buttons.iter().enumerate() {
        let r = Rect::new(card.x + 20.0 + idx as f32 * (btn_w + props.btn_gap), btn_y, btn_w, btn_h);
        out.push_quad(r, Radii::uniform(10.0), ShapeKind::Squircle, btn.fill, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
        out.push_text(btn.label, Rect::new(r.x + 8.0, r.y + (r.height - 16.0) * 0.5, r.width - 16.0, 16.0), 13.0, btn.text_color, 500.0, TextAlign::Center, TransformId::ROOT, None, EffectId::ROOT);
        out.hits.push(r, true, None, btn.target.clone());
        out.push_a11y_owned(None, btn.a11y_id, || action_button(btn.label, r), ComponentKey::Popups);
        dialog_children.push(btn.a11y_id);
    }
    if !dialog_children.is_empty() {
        let dialog = || {
            let mut dialog = Node::new(Role::AlertDialog);
            dialog.set_label(props.heading);
            dialog.set_description(props.description);
            dialog.set_bounds(ak_rect(vp_rect));
            dialog.set_children(dialog_children);
            dialog
        };
        out.push_a11y_owned(Some(a11y::ROOT_NODE_ID), props.dialog_id, dialog, ComponentKey::Popups);
        out.request_a11y_focus(FocusPriority::MODAL, props.focus_id);
    }
}

fn map_button(button: PointerButton) -> MouseButton {
    match button { PointerButton::Primary => MouseButton::Primary, _ => MouseButton::Secondary }
}

fn map_phase(phase: ContactPhase) -> PointerPhase {
    match phase {
        ContactPhase::Down => PointerPhase::Down,
        ContactPhase::Move => PointerPhase::Move,
        ContactPhase::Up => PointerPhase::Up,
        ContactPhase::Cancel => PointerPhase::Cancel,
    }
}
