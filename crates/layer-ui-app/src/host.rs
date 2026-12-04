use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Duration;

use accesskit::{ActionRequest, NodeId, Role, TreeUpdate};
use ctk::a11y::{TreeBuilder, labeled_node};
use ctk::text_edit::{KEYSYM_BACKSPACE, KEYSYM_ESCAPE, KEYSYM_KP_ENTER, KEYSYM_RETURN};
use ctk::{
    ActionBar, ActionBarItem, AnimProp, AnimTarget, Animation, Component, ComponentInput,
    Components, CompositorMotionState, Effect, EventResponse, ImeCursorState, ImeEvent,
    InlineTextEditor, Interaction, KeyPress, KeyedGenerations, MenuCatalog, MenuPopup, ModalDialog,
    ModalDialogButton, MouseButton, PodDamageTracker, PointerEvent, PointerPhase, PopupKind,
    RoutedHit, SceneAssembly, ScrollAreaKey, ScrollBinding, ScrollHitOffset, ScrollInput,
    SearchDialog, SearchDialogIds, StableTransformPool, StillBackdropRect, SurfaceTone,
    ToastBanner, ToastCatalog, TooltipCatalog, TooltipPopup, Transition, WindowChromeState,
    WindowCommand, WindowControlButton, WindowControlLabels, WindowOutcome, WindowShell,
    close_menu_popup, dispatch_accessibility_action, dispatch_component_input, dispatch_leave,
    dispatch_pointer_event, hash_key, live_scroll_hit_offsets, open_menu_popup,
    popup_pointer_click, toast_banner_rect,
};
pub use ctk::{DirectGestureBinding, DirectScrollTarget};
use ctk_scene::{Color, EffectId, Rect, SceneTransaction, TransformId};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, Bounds, COMMAND_SEARCH_STYLE, CanvasBarView, CloseDecision, ColorAction,
    CommandId, CommandSearchAction, CommandSearchView, ContactPhase, CustomizationAction,
    DockLayout, HeaderGeometry, HeaderItem, LayoutResolveInput, Localizer, MessageId, Panel,
    PanelVectorCache, Platform, PointerButton, ResolvedLayout, Theme, ToolOption, UiAction,
    UiLanguage, UiSnapshot, pending_close_confirm,
};
use layer_ui_kit::{
    BUBBLE_SPRING, CAPY_METRICS, CapyActionBar, CapyClass, CapyDialog, CapyTheme, CapyToast,
    DRAWER_ANIM_DURATION_NS, default_platform,
};

use crate::SliderId;
use crate::a11y;
use crate::bubbles::{self, BubblesController};
use crate::drawers::{
    DrawerComponent, all_drawers, drawer_column_group, drawer_key, drawer_slide_offset,
    resolve_drawer_placement,
};
use crate::glass::{GlassOwnership, GlassSurfaceId};
use crate::header::{
    self, HeaderComponent, resolve_header_geometry_with_chrome, window_control_labels,
};
use crate::hit::{ComponentKey, HitTarget, SceneHits, TargetQuery, hit_test_scroll};
use crate::inventory::WorkspaceInventory;
use crate::panel_ctx::{PanelRenderInput, scroll_keys};
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::panels::{
    AppMsg, PanelEvent, PanelEventCtx, PanelHostEvent, PanelModule, PanelRegistry,
};
use crate::popup::{AppPopupModel, menu_sections};
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes, SliderTransformBinding};
use crate::retained::{
    CHROME_DEP_CANVAS_BAR, CHROME_DEP_COMMAND_SEARCH, CHROME_DEP_HOST, CHROME_DEP_LAYOUT,
    CHROME_DEP_LOCALIZATION, CapyPaintCtx, StateGenerations,
};
use crate::workspace::{self, GroupComponent, WorkspaceController};

type CapyShell = WindowShell<ApplicationMenu, UiAction, GlassSurfaceId, HitTarget, ComponentKey>;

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
    pub a11y_changed: bool,
}

pub(crate) struct HostState {
    pub(crate) shell: CapyShell,
    pub(crate) snapshot: Option<Arc<UiSnapshot>>,
    pub(crate) platform: Platform,
    pub(crate) resolved: Option<ResolvedLayout>,
    pub(crate) header_geometry: Option<HeaderGeometry>,
    pub(crate) panels: PanelRegistry,
    pub(crate) workspace: WorkspaceController,
    pub(crate) open_drawers: Vec<u32>,
    pub(crate) bubbles: BubblesController,
    pub(crate) panel_vectors: PanelVectorCache,
    pub(crate) allocator: StableTransformPool<PropertyTarget>,
    pub(crate) property_nodes: ScenePropertyNodes,
    pub(crate) generations: StateGenerations,
    pub(crate) group_gens: KeyedGenerations<u32>,
    pub(crate) panel_config_gens: KeyedGenerations<Panel>,
    pub(crate) last_zen_mode: bool,
    pub(crate) zen_effect_id: EffectId,
    pub(crate) canvas_camera_moving: bool,
    pub(crate) workspace_close_recovery_open: bool,
    pub(crate) command_search_query: String,
    pub(crate) command_search_param_id: Option<String>,
    pub(crate) command_search_was_open: bool,
}

impl Deref for HostState {
    type Target = CapyShell;
    fn deref(&self) -> &Self::Target { &self.shell }
}

impl DerefMut for HostState {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.shell }
}

impl AsMut<CapyShell> for HostState {
    fn as_mut(&mut self) -> &mut CapyShell { &mut self.shell }
}

impl HostState {
    fn with_platform(platform: Platform) -> Self {
        Self {
            shell: WindowShell::new(
                ComponentKey::Header,
                ComponentKey::Popups,
                [
                    HitTarget::WindowControl { button: WindowControlButton::Minimize },
                    HitTarget::WindowControl { button: WindowControlButton::Maximize },
                    HitTarget::WindowControl { button: WindowControlButton::Close },
                ],
            ),
            snapshot: None, platform, resolved: None, header_geometry: None,
            panels: PanelRegistry::new(), workspace: WorkspaceController::new(),
            open_drawers: Vec::new(), bubbles: BubblesController::new(),
            panel_vectors: PanelVectorCache::default(), allocator: StableTransformPool::new(),
            property_nodes: ScenePropertyNodes::default(), generations: StateGenerations::new(),
            group_gens: KeyedGenerations::new(), panel_config_gens: KeyedGenerations::new(),
            last_zen_mode: false, zen_effect_id: EffectId::ROOT, canvas_camera_moving: false,
            workspace_close_recovery_open: false, command_search_query: String::new(),
            command_search_param_id: None, command_search_was_open: false,
        }
    }

    pub(crate) fn localizer(&self) -> Arc<Localizer> {
        self.snapshot.as_deref()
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
                return Rect::new(
                    (s.x + s.width - bw - 4.0).max(s.x), (s.y + s.height - bh - 2.0).max(s.y), bw, bh,
                );
            }
        }
        Rect::new(
            (vp[0] - w - 8.0).max(0.0), (vp[1] - h - 8.0).max(0.0), w.min(vp[0]), h.min(vp[1]),
        )
    }

    pub(crate) fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        let max_y = self.property_nodes.scroll(key).map(|b| b.max_scroll_y);
        self.panels.sync_scroll_offset(key, offset_y, max_y)
    }

    pub(crate) fn scroll_layer_into_view(&mut self, layer_id: u64) -> bool {
        let Some(idx) = self.snapshot.as_ref()
            .and_then(|s| s.document.layers.iter().position(|l| l.id == layer_id))
        else { return false; };
        self.sync_scroll_offset(scroll_keys::LAYERS, idx as f32 * CAPY_METRICS.layer_row_stride())
    }

    pub(crate) fn set_inline_rename_text(&mut self, text: &str) {
        let _ = self.panels.send_host_event(Panel::Layers, PanelHostEvent::SetInlineRenameText(text));
    }

    pub(crate) fn with_panel<R>(
        &mut self, panel: Panel, scroll_offsets: &[ScrollHitOffset],
        f: impl FnOnce(&mut dyn PanelModule, &mut PanelEventCtx<'_>) -> R,
    ) -> R {
        let mut ctx = PanelEventCtx {
            snapshot: self.snapshot.as_deref(), hits: &self.shell.hits, scroll_offsets,
            property_nodes: &self.property_nodes, scale: self.shell.last_scale,
            next_action_seq: &mut self.shell.next_action_seq,
        };
        f(self.panels.get_mut(panel), &mut ctx)
    }

    pub(crate) fn target_rect(&self, target: TargetQuery) -> Option<Rect> {
        use HitTarget as H;
        use TargetQuery as Q;
        let h = &self.hits;
        let vp_rect = Rect::new(0.0, 0.0, self.last_viewport[0], self.last_viewport[1]);
        let group_grip = |panel: Panel| {
            let gid = self.resolved.as_ref()?.groups.iter().find(|g| g.panels.contains(&panel))?.id;
            h.find_rect(|t| matches!(t, H::GroupGrip { group, .. } if *group == gid))
        };
        let menu_hit = |m| h.find_rect(|t| matches!(t, H::HeaderMenuButton { menu } if *menu == m));
        match target {
            Q::WindowControl(b) => h.find_rect(|t| {
                matches!(t, H::WindowControl { button } if *button == b)
            }),
            Q::HeaderDrag => h.find_rect(|t| matches!(t, H::HeaderDragRegion)),
            Q::CloseConfirm(d) => h.find_rect(|t| {
                matches!(t, H::CloseConfirmAction { decision, .. } if *decision == d)
            }),
            Q::WorkspaceClose { discard: d } => h.find_rect(|t| {
                matches!(t, H::WorkspaceCloseRecoveryAction { discard } if *discard == d)
            }),
            Q::CommandSearch => h.find_rect(|t| matches!(t, H::CommandSearchInput)),
            Q::CanvasViewInfo => Some(self.canvas_view_info_rect()),
            Q::Zen => h.find_rect(|t| matches!(t, H::ZenButton)),
            Q::MainMenu => {
                menu_hit(ApplicationMenu::Primary).or_else(|| menu_hit(ApplicationMenu::File))
            }
            Q::Menu(m) => menu_hit(m),
            Q::PopupMenu => self.popups.menu().map(|p| p.placed_rect(vp_rect)),
            Q::PopupTooltip => self.popups.tooltip().map(|p| p.placed_rect(vp_rect)),
            Q::LayerRenameInput => h
                .find_rect(|t| matches!(t, H::LayerRenameInput { .. }))
                .or_else(|| self.panels.inline_rename_editor().map(|(_, e)| e.box_rect)),
            Q::SizeSlider => h.find_rect(|t| matches!(
                t, H::Slider { id: SliderId::ToolbarSize(_) | SliderId::ToolSetting("size"), .. }
            )),
            Q::OpacitySlider => h.find_rect(|t| matches!(
                t,
                H::Slider {
                    id: SliderId::ToolbarStrength(_)
                        | SliderId::ToolSetting("opacity" | "flow" | "strength"),
                    ..
                }
            )),
            Q::LayerOpacitySlider => h.find_rect(|t| {
                matches!(t, H::Slider { id: SliderId::LayerOpacity(_), .. })
            }),
            Q::BrushesList => h.find_rect(|t| {
                matches!(t, H::ScrollArea { key, .. } if *key == scroll_keys::BRUSHES)
            }),
            Q::LayersList => h.find_rect(|t| {
                matches!(t, H::ScrollArea { key, .. } if *key == scroll_keys::LAYERS)
            }),
            Q::ProofDial => h.find_rect(|t| matches!(t, H::ProofDial { .. })),
            Q::ColorWheel => h.iter().find_map(|(rect, t)| match t {
                H::ColorWheelStage { wheel_offset, wheel_size, .. } => Some(Rect::new(
                    rect.x + wheel_offset[0], rect.y + wheel_offset[1], *wheel_size, *wheel_size,
                )),
                _ => None,
            }),
            Q::ColorHdrArc => h.find_rect(|t| {
                matches!(t, H::ColorWheelStage { hdr_range: Some(_), .. })
            }),
            Q::ColorSlot(slot) => h.find_rect(|t| matches!(
                t,
                H::CircleActionButton {
                    action: UiAction::Color { action: ColorAction::Select { slot: s } }
                } if *s == slot
            )),
            Q::ColorSwap => h.find_rect(|t| matches!(
                t, H::CircleActionButton { action: UiAction::Color { action: ColorAction::Swap } }
            )),
            Q::NavigatorOverview => h.find_rect(|t| matches!(t, H::NavigatorOverview)),
            Q::LayerRow(id) => h.find_rect(|t| matches!(t, H::LayerRow { id: r, .. } if *r == id)),
            Q::RightColumnEdge => {
                let resolved = self.resolved.as_ref()?;
                let middle = resolved.work_area.x + resolved.work_area.width * 0.5;
                let d = resolved.dividers.iter()
                    .filter(|d| {
                        d.band && !d.fixed && d.bounds.height > d.bounds.width && d.bounds.x > middle
                    })
                    .min_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x))?;
                Some(Rect::new(d.bounds.x, d.bounds.y, d.bounds.width.max(6.0), d.bounds.height))
            }
            Q::Drawer => h.find_rect(|t| matches!(t, H::DrawerBody { .. })),
            Q::DrawerGrip(panel) => {
                let snap = self.snapshot.as_deref()?;
                h.find_rect(|t| matches!(
                    t,
                    H::GroupGrip { group, panel: p, .. }
                        if *p == panel && snap.customization.column_drawers.iter().any(|d| matches!(
                            d.anchor, layer_ui::DrawerAnchor::Column { group: g, .. } if g == *group
                        ))
                ))
            }
            Q::GroupGrip(panel) => group_grip(panel),
            Q::Grip(p) => h.find_rect(|t| matches!(t, H::PanelTab { panel, .. } if *panel == p))
                .or_else(|| group_grip(p)),
            Q::Tab(p) => h.find_rect(|t| matches!(t, H::PanelTab { panel, .. } if *panel == p)),
            Q::Collapsed(p) => h.find_rect(|t| {
                matches!(t, H::CollapsedColumnIcon { panel, .. } if *panel == p)
            }),
            Q::Bubble(id) => h.find_rect(|t| matches!(t, H::BubbleFace { id: b, .. } if *b == id)),
        }
    }
}

pub(crate) struct BuildFrameCtx<'a> {
    pub(crate) snapshot: Option<&'a UiSnapshot>,
    pub(crate) effective_layout: Option<&'a DockLayout>,
    pub(crate) resolved: Option<&'a ResolvedLayout>,
    pub(crate) header_geometry: Option<&'a HeaderGeometry>,
    pub(crate) theme: CapyTheme,
    pub(crate) colors_fp: u64,
    pub(crate) dark: bool,
    pub(crate) chrome: WindowChromeState,
    pub(crate) window_control_states: [Interaction; 3],
    pub(crate) zen_effect: EffectId,
    pub(crate) panel_input: PanelRenderInput,
    pub(crate) viewport: [f32; 2],
    pub(crate) scale: f32,
    pub(crate) want_inventory: bool,
}

pub(crate) struct CapyCtx<'a> {
    state: &'a HostState,
    frame: Option<BuildFrameCtx<'a>>,
    loc: Option<Arc<Localizer>>,
}

impl<'a> CapyCtx<'a> {
    fn build(state: &'a HostState, frame: BuildFrameCtx<'a>) -> Self {
        Self { state, frame: Some(frame), loc: None }
    }

    fn a11y_read(state: &'a HostState) -> Self {
        Self { state, frame: None, loc: Some(state.localizer()) }
    }

    pub(crate) fn state(&self) -> &HostState { self.state }
    pub(crate) fn frame(&self) -> &BuildFrameCtx<'_> {
        self.frame.as_ref().expect("build frame context")
    }
    pub(crate) fn loc(&self) -> &Localizer { self.loc.as_deref().expect("a11y localizer") }
}

pub(crate) struct CapyEventCtx<'a> {
    state: &'a mut HostState,
    scroll_offsets: &'a [ScrollHitOffset],
}

impl<'a> CapyEventCtx<'a> {
    fn new(state: &'a mut HostState, scroll_offsets: &'a [ScrollHitOffset]) -> Self {
        Self { state, scroll_offsets }
    }

    pub(crate) fn state(&self) -> &HostState { self.state }
    pub(crate) fn state_mut(&mut self) -> &mut HostState { self.state }
}

fn empty_event_ctx(state: &mut HostState) -> CapyEventCtx<'_> { CapyEventCtx::new(state, &[]) }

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
            ComponentKey::Header => Self::Header(HeaderComponent),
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
    type BuildCtx<'a> = CapyCtx<'a>;
    type EventCtx<'a> = CapyEventCtx<'a>;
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

    fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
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
            Self::Panel(_) | Self::Bridges | Self::CollapsedColumn(_)
            | Self::Workspace | Self::DropHint | Self::Bubble(_) => {}
        }
    }

    fn handle(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<&RoutedHit<HitTarget, ComponentKey>>,
        hit_rect: Rect, input: ComponentInput<'_>,
    ) -> EventResponse<AppMsg> {
        let hit_target = hit.map(|h| &h.target);
        let down_hit =
            matches!(input, ComponentInput::Pointer(ev, _) if ev.phase == PointerPhase::Down)
                .then_some(hit_target).flatten();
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
            (Self::Popups, ComponentInput::Pointer(ev, _)) => {
                handle_popups_pointer(ctx, down_hit, ev)
            }
            (Self::Popups, ComponentInput::Key(key)) => handle_popups_key(ctx, key),
            (Self::Panel(panel), ComponentInput::Pointer(ev, _)) => {
                let scrolls = ctx.scroll_offsets;
                ctx.state.with_panel(*panel, scrolls, |v, p| {
                    v.event(PanelEvent::Pointer { event: ev, hit: down_hit, hit_rect, ctx: p })
                })
            }
            (Self::Panel(panel), ComponentInput::Scroll(scroll)) => {
                let Some(target) = hit_target else { return EventResponse::ignored(); };
                ctx.state.panels.get_mut(*panel)
                    .event(PanelEvent::Scroll { delta: scroll.delta, hit: target })
            }
            (Self::Panel(panel), ComponentInput::Key(key)) => {
                ctx.state.panels.get_mut(*panel).event(PanelEvent::Key(key))
            }
            (Self::Panel(panel), ComponentInput::Ime(ime)) => {
                ctx.state.panels.get_mut(*panel).event(PanelEvent::Ime(ime))
            }
            _ => EventResponse::ignored(),
        }
    }

    fn accessibility_action(
        &mut self, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
    ) -> Option<EventResponse<AppMsg>> {
        match self {
            Self::Header(_) => header::accessibility_action(ctx, req),
            Self::CollapsedColumn(id) => a11y::panels::action_collapsed_column(*id, ctx, req),
            Self::Group(g) => a11y::panels::action_group(g.id, ctx, req),
            Self::Canvas => a11y::canvas::action(ctx, req),
            Self::Popups => a11y::popups::action(ctx, req),
            Self::Panel(_) => a11y::panels::action_panel(ctx, req),
            Self::Bridges | Self::Workspace | Self::DropHint | Self::Drawer(_) | Self::Bubble(_) => {
                None
            }
        }
    }
}

pub struct WorkspaceHost {
    state: HostState,
    components: Components<CapyComponent>,
    damage: PodDamageTracker,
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
        Self { state, components, damage: PodDamageTracker::new() }
    }

    pub fn set_accessibility_active(&mut self, active: bool) -> bool {
        self.components.set_accessibility_active(active)
    }
    pub fn focused_a11y_node(&self) -> Option<NodeId> { self.components.focused_node() }
    pub fn set_focused_a11y_node(&mut self, node: Option<NodeId>) { self.components.set_focus(node); }
    pub fn hovered_popup_item(&self) -> Option<usize> {
        match self.components.hovered() {
            Some((ComponentKey::Popups, HitTarget::PopupItem { index })) => Some(*index),
            _ => None,
        }
    }

    fn window_control_states(&self) -> [Interaction; 3] {
        self.state.window_control_states(&self.components)
    }
    pub fn command_search_query(&self) -> &str { &self.state.command_search_query }
    pub fn set_command_search_query(&mut self, query: String) {
        self.state.command_search_query = query;
    }
    pub fn scroll_layer_into_view(&mut self, layer_id: u64) -> bool {
        self.state.scroll_layer_into_view(layer_id)
    }
    pub fn canvas_view_info_rect(&self) -> Rect { self.state.canvas_view_info_rect() }
    pub fn host_banner_rect(&self) -> Rect {
        let style = CapyTheme::dark_default().toast_style(CapyToast::Info, SurfaceTone::Opaque);
        toast_banner_rect(self.state.last_viewport, &style)
    }
    pub fn workspace_close_recovery_open(&self) -> bool { self.state.workspace_close_recovery_open }
    pub fn window_chrome(&self) -> WindowChromeState { self.state.window_chrome.chrome() }
    pub fn window_control_labels(&self) -> WindowControlLabels<Arc<str>> {
        self.state.window_control_labels()
    }
    pub fn pending_close_confirm(&self) -> Option<(u32, &str)> { self.state.pending_close_confirm() }
    pub fn platform(&self) -> Platform { self.state.platform }
    pub fn property_nodes(&self) -> &ScenePropertyNodes { &self.state.property_nodes }
    pub fn transform(&self, key: &PropertyTarget) -> Option<TransformId> {
        self.state.property_nodes.transform(key)
    }
    pub fn last_viewport(&self) -> [f32; 2] { self.state.last_viewport }
    pub fn hits(&self) -> &SceneHits { &self.state.hits }
    pub fn hit_probe(&self, points: &[[f32; 2]]) -> Vec<Option<String>> {
        self.state.hit_probe(points, &self.live_scroll_hit_offsets())
    }
    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> {
        self.state.panels.optimistic_slider(id)
    }
    pub fn active_menu_popup(&self) -> Option<&AppPopupModel> { self.state.popups.menu() }
    pub fn active_tooltip_popup(&self) -> Option<&AppPopupModel> { self.state.popups.tooltip() }
    pub fn inline_rename_editor(&self) -> Option<&InlineTextEditor> {
        self.state.panels.inline_rename_editor().map(|(_, e)| e)
    }
    pub fn is_renaming_layer(&self) -> bool { self.state.panels.inline_rename_editor().is_some() }
    pub fn set_inline_rename_text(&mut self, text: &str) { self.state.set_inline_rename_text(text); }
    pub fn snapshot(&self) -> Option<&Arc<UiSnapshot>> { self.state.snapshot.as_ref() }
    pub fn resolved_layout(&self) -> Option<&ResolvedLayout> { self.state.resolved.as_ref() }
    pub fn header_geometry(&self) -> Option<&HeaderGeometry> { self.state.header_geometry.as_ref() }
    pub fn glass(&self) -> &GlassOwnership { &self.state.glass }
    pub fn motion(&self) -> &CompositorMotionState { &self.state.motion }
    pub fn has_pointer_capture(&self) -> bool { self.components.has_capture() }
    pub fn next_action_seq(&mut self) -> u64 { self.state.next_action_seq() }
    pub fn set_stamp_texture(&mut self, bubble_id: u32, texture_id: Option<u64>) -> bool {
        self.state.bubbles.set_stamp_texture(bubble_id, texture_id)
    }
    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 { self.state.panels.scroll_offset(key) }
    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        self.state.sync_scroll_offset(key, offset_y)
    }
    pub fn ime_state(&mut self) -> ImeCursorState { self.state.panels.ime_state() }
    pub fn target_rect(&self, target: TargetQuery) -> Option<Rect> { self.state.target_rect(target) }
    pub fn has_animating_drawers(&self) -> bool {
        self.state.open_drawers.iter().any(|&key| {
            self.state.allocator.lookup(&PropertyTarget::Drawer(key))
                .is_some_and(|tx| self.state.motion.has_active_target(AnimTarget::Transform(tx)))
        })
    }
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.state.motion.set_reduced_motion(reduced);
    }
    pub fn close_tooltip_popup(&mut self) -> bool { self.state.popups.close_tooltip() }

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
        self.state.set_window_chrome(&mut self.components, chrome)
    }

    pub fn secondary_click(&mut self, pos: [f32; 2], _now_ns: u64) -> UiEventOutcome {
        let win = self.state
            .secondary_click(&mut self.components, pos, |t| matches!(t, HitTarget::HeaderDragRegion));
        self.finish_outcome(win, 0)
    }

    pub fn set_platform(&mut self, platform: Platform) {
        if self.state.platform != platform {
            self.state.platform = platform;
            self.state.generations.bump_theme_and_header();
        }
    }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.state.workspace
            .active_direct_gesture(self.state.resolved.as_ref(), &self.state.property_nodes)
            .or_else(|| self.state.bubbles.active_direct_gesture())
            .or_else(|| self.state.panels.active_direct_gesture())
    }

    fn live_scroll_hit_offsets(&self) -> Vec<ScrollHitOffset> {
        live_scroll_hit_offsets(
            &self.state.property_nodes.scrolls,
            |key| self.state.panels.built_scroll_offset(key),
            |key| self.scroll_offset(key),
        )
    }

    pub fn direct_scroll_targets(&self) -> Vec<DirectScrollTarget> {
        self.state.direct_scroll_targets(
            &self.state.property_nodes.scrolls,
            |t| match t {
                HitTarget::ScrollArea { key, max_scroll_y, .. } => Some((*key, *max_scroll_y)),
                _ => None,
            },
            |key| self.scroll_offset(key),
        )
    }

    pub fn set_slider_value(
        &mut self, id: &SliderId, value: f32, phase: ContactPhase, out: &mut UiEventOutcome,
    ) {
        let release_seq = (phase == ContactPhase::Up).then(|| self.next_action_seq());
        let resp = self.state.panels.set_slider_value(id, value, phase, release_seq);
        let mut win = WindowOutcome::default();
        self.state.apply_response(&mut self.components, resp, &mut win);
        self.merge_outcome(win, 0, out);
    }

    pub fn open_menu_popup(
        &mut self, menu: ApplicationMenu, anchor_rect: Rect, input_ns: u64,
    ) -> bool {
        open_menu_in(&mut self.components, &mut self.state, menu, anchor_rect, input_ns)
    }

    pub fn close_menu_popup(&mut self) -> bool { close_menu_in(&mut self.components, &mut self.state) }

    pub fn open_tooltip_popup(&mut self, text: String, anchor_rect: Rect, input_ns: u64) -> bool {
        let style = self.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        !self.has_active_drag() && self.state.popups.open_tooltip(text, anchor_rect, &style, input_ns)
    }

    pub fn dismiss_top_popup(&mut self) -> bool { self.state.dismiss_top_popup(&mut self.components) }
    pub fn dismiss_all_popups(&mut self) -> bool { self.state.dismiss_all_popups(&mut self.components) }

    pub fn build_popup_scene(
        &self, popup: &AppPopupModel, dark_override: Option<bool>, scale: f32,
    ) -> SceneTransaction {
        let theme = self.resolved_theme(dark_override);
        self.build_popup_scene_with_theme(popup, &theme, scale)
    }

    pub fn build_popup_scene_with_theme(
        &self, popup: &AppPopupModel, theme: &CapyTheme, scale: f32,
    ) -> SceneTransaction {
        match popup.kind {
            PopupKind::Menu { .. } => MenuPopup {
                class: CapyClass, popup, hovered_item: self.hovered_popup_item(), scale,
            }
            .scene(theme),
            PopupKind::Tooltip { .. } => TooltipPopup { class: CapyClass, popup, scale }.scene(theme),
        }
    }

    pub fn popup_pointer_motion(&mut self, pos: [f32; 2]) -> bool {
        self.state
            .popup_pointer_motion(&mut self.components, |index| HitTarget::PopupItem { index }, pos)
    }

    pub fn popup_pointer_click(&mut self, pos: [f32; 2]) -> UiEventOutcome {
        let win = popup_pointer_click(
            &mut self.components, &mut self.state, pos, AppMsg::Ui, empty_event_ctx,
        );
        self.finish_outcome(win, 0)
    }

    pub fn activate_popup_item(&mut self, index: usize) -> UiEventOutcome {
        let win = self.state.activate_popup_item(&mut self.components, index, AppMsg::Ui);
        self.finish_outcome(win, 0)
    }

    pub fn pointer_hover(&mut self, pos: Option<[f32; 2]>, now_ns: u64) -> UiEventOutcome {
        let maximized = self.state.window_chrome.chrome().maximized;
        let loc = self.state.localizer();
        let control_labels = window_control_labels(&loc);
        let scrolls = self.live_scroll_hit_offsets();
        let style = self.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        let has_drag = self.has_active_drag();
        let win = self.state.dispatch_hover(
            &mut self.components, has_drag, pos, &scrolls, &style, now_ns,
            |target| match target {
                HitTarget::WindowControl { button } => {
                    Some(control_labels.label_for(*button, maximized).to_owned())
                }
                HitTarget::ZenButton => Some(loc.text(MessageId::COMMAND_ZEN_MODE).to_string()),
                HitTarget::HeaderItem { item: HeaderItem::Settings, .. } => {
                    Some(loc.text(MessageId::WORKSPACE_HEADER_SETTINGS).to_string())
                }
                HitTarget::HeaderItem { item: HeaderItem::Fullscreen, .. } => {
                    Some(loc.text(MessageId::WORKSPACE_HEADER_FULLSCREEN).to_string())
                }
                HitTarget::HeaderItem { item: HeaderItem::Workspaces, .. } => {
                    Some(loc.text(MessageId::WORKSPACE_WORKSPACES).to_string())
                }
                HitTarget::ToolbarTile { control, .. } => Some(format!("{control:?}")),
                _ => None,
            },
        );
        self.finish_outcome(win, now_ns)
    }

    pub fn pointer_leave(&mut self, viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let win =
            dispatch_leave(&mut self.components, &mut self.state, viewport, now_ns, empty_event_ctx);
        self.finish_outcome(win, now_ns)
    }

    fn dispatch_input(
        &mut self, key: &ComponentKey, hit: Option<&RoutedHit<HitTarget, ComponentKey>>,
        rect: Rect, input: ComponentInput<'_>,
    ) -> WindowOutcome<AppMsg> {
        dispatch_component_input(
            &mut self.components, &mut self.state, key, hit, rect, input, empty_event_ctx,
        )
    }

    pub fn key_event(&mut self, key: &KeyPress, now_ns: u64) -> UiEventOutcome {
        let popups =
            self.dispatch_input(&ComponentKey::Popups, None, Rect::ZERO, ComponentInput::Key(key));
        if popups.consumed { return self.finish_outcome(popups, now_ns); }
        let action_out = |action| UiEventOutcome {
            actions: vec![action], consumed: true, needs_rebuild: true, a11y_changed: true,
            ..Default::default()
        };
        if key.keysym == KEYSYM_ESCAPE
            && self.state.snapshot.as_ref().is_some_and(|s| s.customization.drawer.is_some())
        {
            return action_out(UiAction::Customize { action: CustomizationAction::CloseExpanded });
        }
        if !self.is_renaming_layer()
            && key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo
            && ((!key.modifiers.shift && matches!(key.keysym, 0x6b | 0x4b))
                || (key.modifiers.shift && matches!(key.keysym, 0x70 | 0x50)))
        {
            self.components.set_focus(Some(a11y::COMMAND_SEARCH_NODE_ID));
            return action_out(UiAction::Invoke { command: CommandId::SearchCommands });
        }
        let win = self.dispatch_input(
            &ComponentKey::Panel(Panel::Layers), None, Rect::ZERO, ComponentInput::Key(key),
        );
        self.finish_outcome(win, now_ns)
    }

    pub fn ime_event(&mut self, ime: &ImeEvent, now_ns: u64) -> UiEventOutcome {
        let win = self.dispatch_input(
            &ComponentKey::Panel(Panel::Layers), None, Rect::ZERO, ComponentInput::Ime(ime),
        );
        self.finish_outcome(win, now_ns)
    }

    pub fn build_accessibility_tree(&self) -> TreeUpdate {
        let (tree, root) = a11y::new_tree_builder(&self.state);
        self.components.build_accessibility(&CapyCtx::a11y_read(&self.state), tree, root)
    }

    pub fn apply_accessibility_action(&mut self, req: ActionRequest, now_ns: u64) -> UiEventOutcome {
        let win = dispatch_accessibility_action(
            &mut self.components, &mut self.state, &req, empty_event_ctx,
        );
        self.finish_outcome(win, now_ns)
    }

    fn resolved_theme(&self, dark_override: Option<bool>) -> CapyTheme {
        if let Some(snap) = &self.state.snapshot {
            let snap_dark = snap.settings.theme == Theme::Dark;
            let dark = dark_override.unwrap_or(snap_dark);
            if dark == snap_dark {
                return CapyTheme::from_palette(&snap.settings.palette, dark);
            }
            let theme = if dark { Theme::Dark } else { Theme::Light };
            CapyTheme::for_theme(&snap.settings.settings, theme, snap.settings.platform)
        } else {
            let theme = if dark_override.unwrap_or(true) { Theme::Dark } else { Theme::Light };
            CapyTheme::for_theme(&layer_ui::Settings::default(), theme, self.state.platform)
        }
    }

    pub fn has_active_drag(&self) -> bool {
        self.components.has_capture()
            || self.state.workspace.has_active_interaction()
            || self.state.bubbles.has_active_interaction()
            || self.state.panels.has_any_active_interaction()
    }

    pub fn set_proof_texture_ready(&mut self, ready: bool) -> bool {
        self.state.panels
            .send_host_event(Panel::Proof, PanelHostEvent::SetProofTextureReady(ready))
            .needs_rebuild
    }

    pub fn set_layer_thumbnail(
        &mut self, layer_id: u64, mask: bool, revision: u64, texture_id: u64,
    ) -> bool {
        self.state.panels
            .send_host_event(
                Panel::Layers,
                PanelHostEvent::SetThumbnail { layer_id, mask, revision, texture_id },
            )
            .needs_rebuild
    }

    pub fn scroll_event(&mut self, pos: [f32; 2], delta: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let Some((owner, key, _scroll_id, transform_id, max_scroll_y, rect)) =
            hit_test_scroll(&self.state.hits, pos)
        else { return UiEventOutcome::default(); };
        let routed = RoutedHit {
            owner, target: HitTarget::ScrollArea { key, transform_id, max_scroll_y },
        };
        let scroll = ScrollInput { pos, delta, now_ns };
        let win = self.dispatch_input(&owner, Some(&routed), rect, ComponentInput::Scroll(&scroll));
        self.finish_outcome(win, now_ns)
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
        let motion_cleared = self.state.motion.clear_active();
        let glass_settled = !self.has_active_drag() && self.state.settle_moving_glass();
        if glass_settled { self.state.generations.bump_glass(); }
        glass_settled || motion_cleared
    }

    pub fn update_snapshot(&mut self, next: Arc<UiSnapshot>, now_ns: u64) -> bool {
        let had_snapshot = self.state.snapshot.is_some();
        if !had_snapshot { self.state.pending_full_redraw = true; }
        self.state.platform = next.settings.platform;
        let snap_changed =
            self.state.generations.update_from_snapshot(self.state.snapshot.as_deref(), &next);
        if let Some(prev) = self.state.snapshot.as_deref()
            && !Arc::ptr_eq(&prev.layout, &next.layout)
        {
            let (pl, nl) = (&prev.layout.workspace.layout, &next.layout.workspace.layout);
            let custom_active = self.state.resolved.as_ref().into_iter()
                .flat_map(|r| &r.groups)
                .map(|g| g.active)
                .filter(|p| matches!(p, Panel::CustomToolbar(_)));
            for panel in self.state.panels.registered_panels().iter().copied().chain(custom_active) {
                self.state.panel_config_gens
                    .advance_if(panel, pl.panel(panel).ok() != nl.panel(panel).ok());
            }
        }

        let (ws_reconciled, ws_tx) = self.state.workspace.reconcile(next.acked_action_seq);
        let bubble_tx = self.state.bubbles.reconcile(next.acked_action_seq);
        let panels_reconciled = self.state.panels.reconcile_all(&next, self.state.last_scale);
        let reconciled = ws_reconciled || bubble_tx.is_some();
        if let Some(tx) = ws_tx { self.state.motion.clear_local_offset(tx); }
        if let Some(tx) = bubble_tx { self.state.motion.clear_local_offset(tx); }
        if reconciled && self.state.settle_moving_glass() { self.state.generations.bump_glass(); }

        let zen_now = next.layout.workspace.zen_mode;
        if had_snapshot && zen_now != self.state.last_zen_mode {
            let fade = Transition::new(
                AnimProp::Opacity, CAPY_METRICS.motion.ease_out,
                Duration::from_nanos(ZEN_FADE_DURATION_NS),
            );
            let (from, to) = if zen_now { (1.0, 0.0) } else { (0.0, 1.0) };
            let zen_id = self.state.zen_effect_id;
            self.state.shell.motion.start(Animation::tween(
                AnimTarget::Effect(zen_id), fade, [from, 0.0], [to, 0.0], now_ns,
            ));
            for idx in 0..32u32 {
                self.state.shell.glass.mark_moving(GlassSurfaceId::HeaderBar(idx));
            }
            self.state.generations.bump_glass();
        }
        self.state.last_zen_mode = zen_now;

        let next_drawer_keys: Vec<u32> = all_drawers(&next).map(|d| drawer_key(d.anchor)).collect();
        for &old_key in &self.state.open_drawers {
            if !next_drawer_keys.contains(&old_key)
                && let Some(tx) = self.state.allocator.lookup(&PropertyTarget::Drawer(old_key))
            {
                self.state.shell.motion.cancel_target(AnimTarget::Transform(tx));
            }
        }
        let slide_transition = Transition::new(
            AnimProp::Translation, CAPY_METRICS.motion.ease_out,
            Duration::from_nanos(DRAWER_ANIM_DURATION_NS),
        );
        for drawer in all_drawers(&next) {
            let key = drawer_key(drawer.anchor);
            if !self.state.open_drawers.contains(&key) {
                let tx = self.state.allocator.id_for(PropertyTarget::Drawer(key));
                let slide_from = resolve_drawer_placement(
                    drawer, &next.layout.workspace.layout, self.state.last_viewport, &CAPY_METRICS,
                )
                .map_or([0.0, 0.0], |p| drawer_slide_offset(&p));
                self.state.shell.motion.start(Animation::tween(
                    AnimTarget::Transform(tx), slide_transition, slide_from, [0.0, 0.0], now_ns,
                ));
                self.state.shell.glass.mark_moving(GlassSurfaceId::Drawer(key));
                self.state.generations.bump_glass();
            }
            ensure_component(&mut self.components, ComponentKey::Drawer(key));
            for &panel in drawer.columns.iter().flatten() {
                self.state.panels.ensure_panel(panel);
                ensure_component(&mut self.components, ComponentKey::Panel(panel));
            }
        }
        self.state.open_drawers = next_drawer_keys;

        for placement in next.bubble_placements.iter() {
            if let Some(tx) = self.state.property_nodes.transform(&PropertyTarget::Bubble(placement.id))
                && placement.homing
            {
                let prev_pos = self.state.snapshot.as_ref()
                    .and_then(|s| s.bubble_placements.iter().find(|p| p.id == placement.id))
                    .map_or(placement.center, |p| p.center);
                if self.state.motion.retarget(Animation::spring(
                    AnimTarget::Transform(tx), AnimProp::Translation, BUBBLE_SPRING,
                    prev_pos, placement.center, now_ns,
                )) {
                    self.state.glass.mark_moving(GlassSurfaceId::Bubble(placement.id));
                    self.state.generations.bump_glass();
                }
            }
        }

        match next.command_search.as_ref() {
            Some(search) => {
                let next_param_id = search.parameter.as_ref().map(|p| p.id.clone());
                if !self.state.command_search_was_open
                    || next_param_id != self.state.command_search_param_id
                {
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
            },
        }

        self.state.snapshot = Some(next);
        snap_changed || reconciled || panels_reconciled
    }

    pub fn pointer_event(
        &mut self, phase: ContactPhase, button: PointerButton,
        pos: [f32; 2], viewport: [f32; 2], now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer_event(PointerEvent::mouse(
            map_button(button), map_phase(phase), pos, viewport, now_ns,
        ))
    }

    pub fn touch_event(
        &mut self, touch_id: u64, phase: ContactPhase,
        pos: [f32; 2], viewport: [f32; 2], now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer_event(PointerEvent::touch(
            touch_id, map_phase(phase), pos, viewport, now_ns,
        ))
    }

    pub fn pen_event(
        &mut self, phase: ContactPhase, pos: [f32; 2], viewport: [f32; 2], now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer_event(PointerEvent::pen(map_phase(phase), pos, viewport, now_ns))
    }

    fn dispatch_pointer_event(&mut self, event: PointerEvent) -> UiEventOutcome {
        let now_ns = event.now_ns;
        let scrolls = self.live_scroll_hit_offsets();
        let win = dispatch_pointer_event(
            &mut self.components, &mut self.state, &scrolls, event,
            |components, state, ev, hit, out| {
                let prev_open_menu = state.popups.open_menu_key().copied();
                if prev_open_menu.is_some() {
                    close_menu_in(components, state);
                    out.popup_changed = true;
                    out.a11y_changed = true;
                    out.consumed = true;
                    if let Some((
                        RoutedHit { target: HitTarget::HeaderMenuButton { menu }, .. }, hit_rect,
                    )) = hit
                        && prev_open_menu != Some(*menu)
                    {
                        open_menu_in(components, state, *menu, *hit_rect, ev.now_ns);
                    }
                    return true;
                }
                if !matches!(hit.as_ref().map(|(r, _)| &r.target), Some(HitTarget::HeaderDragRegion)) {
                    state.window_chrome.clear_drag_click();
                }
                let clicked_rename = hit.as_ref().is_some_and(|(r, _)| {
                    matches!(r.target, HitTarget::LayerRenameInput { .. })
                });
                if state.panels.inline_rename_editor().is_some() && !clicked_rename {
                    let commit_resp = state.panels
                        .send_host_event(Panel::Layers, PanelHostEvent::CommitInlineRename);
                    state.apply_response(components, commit_resp, out);
                }
                if hit.is_none() && components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID)) {
                    out.a11y_changed = true;
                }
                false
            },
            |s, sc| CapyEventCtx::new(s, sc),
        );
        self.finish_outcome(win, now_ns)
    }

    fn finish_outcome(&mut self, win: WindowOutcome<AppMsg>, now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        self.merge_outcome(win, now_ns, &mut out);
        out
    }

    fn merge_outcome(&mut self, win: WindowOutcome<AppMsg>, now_ns: u64, out: &mut UiEventOutcome) {
        let mut pending_menu = None;
        for msg in win.messages {
            match msg {
                AppMsg::Ui(action) => out.actions.push(action),
                AppMsg::Proof(action) => out.proof_actions.push(action),
                AppMsg::Window(cmd) => out.window_command = Some(cmd),
                AppMsg::SelectDrawingTab(id) => out.select_drawing_tab = Some(id),
                AppMsg::CloseConfirm(id, dec) => out.close_confirm_response = Some((id, dec)),
                AppMsg::WorkspaceCloseRecovery(d) => out.workspace_close_recovery = Some(d),
                AppMsg::OpenMenu(menu, anchor) => pending_menu = Some((menu, anchor)),
            }
        }
        out.effects.extend(win.effects);
        if win.glass_changed {
            self.state.generations.bump_glass();
            out.glass_changed = true;
        }
        if let Some(cmd) = win.window_command { out.window_command.get_or_insert(cmd); }
        out.needs_rebuild |= win.needs_rebuild;
        out.popup_changed |= win.popup_changed;
        out.ime_changed |= win.ime_changed;
        out.a11y_changed |= win.a11y_changed;
        out.consumed |= win.consumed;
        if let Some((menu, anchor)) = pending_menu && self.open_menu_popup(menu, anchor, now_ns) {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
    }

    pub fn build_scene(
        &mut self, viewport: [f32; 2], scale: f32, dark_override: Option<bool>, now_ns: u64,
    ) -> BuiltScene {
        let theme = self.resolved_theme(dark_override);
        self.build_scene_inner(viewport, scale, theme, now_ns, None)
    }

    pub fn build_scene_with_theme(
        &mut self, viewport: [f32; 2], scale: f32, theme: CapyTheme, now_ns: u64,
    ) -> BuiltScene {
        self.build_scene_inner(viewport, scale, theme, now_ns, None)
    }

    pub fn build_scene_with_inventory(
        &mut self, viewport: [f32; 2], scale: f32, dark_override: Option<bool>, now_ns: u64,
    ) -> (BuiltScene, WorkspaceInventory) {
        let theme = self.resolved_theme(dark_override);
        let mut inventory = WorkspaceInventory::new(viewport, scale, [0.0; 4]);
        let built = self.build_scene_inner(viewport, scale, theme, now_ns, Some(&mut inventory));
        (built, inventory)
    }

    fn build_scene_inner(
        &mut self, viewport: [f32; 2], scale: f32, theme: CapyTheme, now_ns: u64,
        mut inventory: Option<&mut WorkspaceInventory>,
    ) -> BuiltScene {
        let (viewport, scale) = ([viewport[0].max(1.0), viewport[1].max(1.0)], scale.max(0.5));
        self.state.last_viewport = viewport;
        self.state.last_scale = scale;

        let chrome = self.state.window_chrome.chrome();
        let window_control_states = self.window_control_states();
        let mut assembly = SceneAssembly::new(
            self.state.allocator.build_tree(), viewport, scale, chrome.outer_corner_radius,
        );
        let (mut requested_thumbnails, mut navigator_overviews) = (Vec::new(), Vec::new());
        let mut property_nodes = ScenePropertyNodes::default();

        let snapshot = self.state.snapshot.clone();
        let mut motion_settled = false;
        let snapshot_missing = snapshot.is_none();
        let zen_opacity =
            snapshot.as_ref().map_or(1.0, |s| if s.layout.workspace.zen_mode { 0.0 } else { 1.0 });
        let zen_effect = assembly.effects.push(Some(EffectId::ROOT), zen_opacity);
        self.state.zen_effect_id = zen_effect;
        self.damage.begin_frame();

        let (dark, colors_fp) = (theme.palette.dark, theme.colors_fingerprint());
        let optimistic_layout_owned = self.state.workspace.optimistic_layout().cloned();
        let (mut header_geom, mut resolved_owned, mut panel_input) =
            (None, None, PanelRenderInput::default());

        if let Some(snap) = snapshot.as_ref() {
            header_geom = Some(resolve_header_geometry_with_chrome(
                snap, viewport[0], chrome, &theme.metrics,
            ));
            let mut resolved = if let Some(opt_layout) = optimistic_layout_owned.as_ref() {
                LayoutResolveInput::from(opt_layout.clone())
                    .with_phone(snap.layout.phone.clone())
                    .resolve(viewport)
                    .with_panel_bridges()
            } else {
                snap.layout_input.resolve(viewport).with_panel_bridges()
            };
            self.state.panel_vectors.resolve(&mut resolved, scale);
            if let Some(inv) = inventory.as_deref_mut() {
                let w = resolved.work_area;
                inv.viewport = viewport;
                inv.scale = scale;
                inv.work_area = [w.x, w.y, w.width, w.height];
            }

            let (open_drawers, allocator) = (&self.state.open_drawers, &self.state.allocator);
            if self.state.shell.settle_elapsed_motion(now_ns, |target| {
                let AnimTarget::Transform(tx) = target else { return None };
                open_drawers.iter().copied()
                    .find(|&k| allocator.lookup(&PropertyTarget::Drawer(k)) == Some(tx))
                    .map(GlassSurfaceId::Drawer)
            }) {
                self.state.generations.bump_glass();
                motion_settled = true;
            }

            for group in &resolved.groups {
                self.state.panels.ensure_panel(group.active);
                let prev = self.state.resolved.as_ref()
                    .and_then(|r| r.groups.iter().find(|g| g.id == group.id));
                self.state.group_gens.advance_if(group.id, prev != Some(group));
            }
            for drawer in all_drawers(snap) {
                for &panel in drawer.columns.iter().flatten() {
                    self.state.panels.ensure_panel(panel);
                }
            }

            let keys = scene_component_keys(&self.state, snap, &resolved);
            self.components.sync_order(&keys, CapyComponent::from_key);
            panel_input = PanelRenderInput { optimistic_sdr: self.state.panels.optimistic_sdr() };
            resolved_owned = Some(resolved);
        } else {
            let keys = static_component_keys(&self.state.panels);
            self.components.sync_order(&keys, CapyComponent::from_key);
        }

        let effective_layout = snapshot.as_deref()
            .map(|s| optimistic_layout_owned.as_ref().unwrap_or(&s.layout.workspace.layout));
        let want_inventory = inventory.is_some();
        let mut splice = assembly.splice_target();
        let frame = BuildFrameCtx {
            snapshot: snapshot.as_deref(), effective_layout, resolved: resolved_owned.as_ref(),
            header_geometry: header_geom.as_ref(), theme, colors_fp, dark, chrome,
            window_control_states, zen_effect, panel_input, viewport, scale, want_inventory,
        };
        let ctx = CapyCtx::build(&self.state, frame);
        let damage = &mut self.damage;
        self.components.build_scene_with(
            &ctx, viewport, scale, &mut splice,
            |comp, subtree, translation| {
                if let Some(tx) = subtree.root_transform {
                    let target = match comp {
                        CapyComponent::CollapsedColumn(id) => Some(PropertyTarget::CollapsedColumn(*id)),
                        CapyComponent::Group(g) => Some(PropertyTarget::Group(g.id)),
                        CapyComponent::Drawer(d) => {
                            if let Some(group) =
                                snapshot.as_deref().and_then(|s| drawer_column_group(s, d.key))
                            {
                                property_nodes.insert_transform(PropertyTarget::Group(group), tx);
                            }
                            Some(PropertyTarget::Drawer(d.key))
                        }
                        CapyComponent::Bubble(id) => Some(PropertyTarget::Bubble(*id)),
                        _ => None,
                    };
                    if let Some(target) = target { property_nodes.insert_transform(target, tx); }
                }
                let panel_out = match comp {
                    CapyComponent::Group(g) => {
                        if let (Some(ws_inv), Some(panel_inv)) =
                            (inventory.as_deref_mut(), g.inventory.as_ref())
                        {
                            ws_inv.insert(panel_inv.translated(translation[0], translation[1]));
                        }
                        Some(&g.panel_output)
                    }
                    CapyComponent::Drawer(d) => Some(&d.panel_output),
                    _ => None,
                };
                if let Some(out) = panel_out {
                    requested_thumbnails.extend_from_slice(&out.requested_thumbnails);
                    navigator_overviews.extend(out.navigator_overviews.iter().map(|ov| {
                        NavigatorOverviewSpec {
                            overview_rect: ov.overview_rect.translate(translation[0], translation[1]),
                            clip_rect: ov.clip_rect.translate(translation[0], translation[1]),
                            ..*ov
                        }
                    }));
                }
                damage.record_subtree(
                    comp.key(), subtree, translation,
                    &CAPY_METRICS.elevation, CAPY_METRICS.dirty_expand_pad,
                );
            },
        );

        let mut inline_rename_rect = None;
        for (&rect, scroll_id, _owner, target) in assembly.hits.iter_entries() {
            match target {
                HitTarget::ScrollArea { key, transform_id, max_scroll_y } => {
                    if let Some(scroll_id) = scroll_id {
                        property_nodes.insert_scroll(*key, ScrollBinding {
                            scroll_id, transform_id: *transform_id,
                            viewport_rect: rect, max_scroll_y: *max_scroll_y,
                        });
                    }
                }
                HitTarget::Slider { panel, id, transform_id, track_offset, vertical, .. } => {
                    property_nodes.insert_slider((*panel, id.clone()), SliderTransformBinding {
                        transform_id: *transform_id,
                        track: track_offset.translate(rect.x, rect.y),
                        vertical: *vertical,
                    });
                }
                HitTarget::LayerRow { id, transform_id, .. } => {
                    property_nodes.insert_transform(PropertyTarget::LayerRow(*id), *transform_id);
                }
                HitTarget::LayerRenameInput { .. } => inline_rename_rect = Some(rect),
                _ => {}
            }
        }

        if snapshot.is_some() {
            self.state.workspace.sync_drag_transform(&property_nodes);
            for (target, &tx) in &property_nodes.transforms {
                if let PropertyTarget::Bubble(id) = *target {
                    self.state.bubbles.sync_drag_transform(id, tx);
                }
            }
            for (&key, binding) in &property_nodes.scrolls {
                self.state.panels.on_scroll_built(key, *binding);
                self.state.motion.rebind_scroll_fling(
                    key, binding.scroll_id, binding.transform_id, binding.max_scroll_y,
                );
            }
            if let Some(rect) = inline_rename_rect {
                let _ = self.state.panels.send_host_event(
                    Panel::Layers, PanelHostEvent::SetInlineRenameRect { rect, scale },
                );
            }
            self.state.header_geometry = header_geom;
            self.state.resolved = resolved_owned;
        }
        self.state.property_nodes = property_nodes.clone();

        let force_full = snapshot_missing || std::mem::take(&mut self.state.pending_full_redraw);
        let surface_hash = hash_key((
            viewport.map(f32::to_bits), scale.to_bits(), dark,
            colors_fp, chrome, zen_opacity.to_bits(),
        ));
        let (scene, hits, still_backdrops) = assembly.finalize(
            viewport, chrome.outer_corner_radius, surface_hash, force_full,
            now_ns, &mut self.damage, &self.state.motion,
        );
        self.state.hits = hits;

        BuiltScene {
            scene, still_backdrops,
            need_full_cache: self.state.glass.need_full_cache() || self.state.motion.is_active(),
            need_subsurface_sync: self.state.glass.need_embedded_sync(self.state.canvas_camera_moving),
            motion: self.state.motion.clone(),
            zen_effect, requested_thumbnails, navigator_overviews, property_nodes,
            a11y_changed: motion_settled,
        }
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
    pub(crate) fn drawer_revision(&self, drawer_key: u32) -> Option<u64> {
        self.components.revision(&ComponentKey::Drawer(drawer_key))
    }

    #[cfg(test)]
    pub(crate) fn group_revisions(&self) -> std::collections::HashMap<u32, u64> {
        self.components.iter().filter_map(|c| match c.key() {
            ComponentKey::Group(id) => {
                self.components.revision(&ComponentKey::Group(id)).map(|r| (id, r))
            }
            _ => None,
        }).collect()
    }

    #[cfg(test)]
    pub(crate) fn bubble_revision(&self, id: u32) -> Option<u64> {
        self.components.revision(&ComponentKey::Bubble(id))
    }
}

fn ensure_component(components: &mut Components<CapyComponent>, key: ComponentKey) {
    if components.get(&key).is_none() { components.push(CapyComponent::from_key(&key)); }
}

fn open_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState,
    menu: ApplicationMenu, anchor: Rect, input_ns: u64,
) -> bool {
    let Some(snap) = state.snapshot.clone() else { return false; };
    let Some(model) = snap.application_menu(menu)
        .or_else(|| snap.application_menu(ApplicationMenu::File))
        .or_else(|| snap.application_menu(ApplicationMenu::Primary))
    else { return false; };
    let style =
        CapyTheme::dark_default().menu_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE);
    if open_menu_popup(
        components, state, menu, model.title.clone(), menu_sections(model),
        anchor, &style, input_ns, empty_event_ctx,
    ) {
        state.generations.bump_glass();
    }
    true
}

fn close_menu_in(components: &mut Components<CapyComponent>, state: &mut HostState) -> bool {
    let (closed, glass_changed) = close_menu_popup(components, state, empty_event_ctx);
    if glass_changed { state.generations.bump_glass(); }
    closed
}

fn static_component_keys(panels: &PanelRegistry) -> Vec<ComponentKey> {
    let mut keys = vec![
        ComponentKey::Header, ComponentKey::Workspace, ComponentKey::Canvas, ComponentKey::Popups,
    ];
    keys.extend(panels.registered_panels().iter().copied().map(ComponentKey::Panel));
    keys
}

fn scene_component_keys(
    state: &HostState, snapshot: &UiSnapshot, resolved: &ResolvedLayout,
) -> Vec<ComponentKey> {
    let mut keys = vec![ComponentKey::Header, ComponentKey::Bridges];
    keys.extend(resolved.collapsed.iter().map(|c| ComponentKey::CollapsedColumn(c.id)));
    let drag_pres = snapshot.workspace_update.drag.as_ref();
    keys.extend(
        state.workspace.ordered_group_ids(resolved, drag_pres)
            .into_iter().map(ComponentKey::Group),
    );
    keys.push(ComponentKey::Workspace);
    keys.push(ComponentKey::DropHint);
    let drawers = all_drawers(snapshot);
    keys.extend(drawers.clone().map(|d| ComponentKey::Drawer(drawer_key(d.anchor))));
    keys.extend(snapshot.bubbles.iter().map(|b| ComponentKey::Bubble(b.view.id)));
    keys.push(ComponentKey::Canvas);
    keys.push(ComponentKey::Popups);
    keys.extend(state.panels.registered_panels().iter().copied().map(ComponentKey::Panel));
    keys.extend(
        resolved.groups.iter().map(|g| g.active)
            .chain(drawers.flat_map(|d| d.columns.iter().flatten().copied()))
            .filter(|p| matches!(p, Panel::CustomToolbar(_)))
            .map(ComponentKey::Panel),
    );
    keys
}

fn canvas_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| {
        s.canvas_bar.is_some() || s.host.host_error.is_some() || s.host.notice.is_some()
    })
}

fn canvas_overlay_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    if f.snapshot.is_none() { return 0; }
    s.generations.stamp_with(
        CHROME_DEP_HOST | CHROME_DEP_CANVAS_BAR | CHROME_DEP_LOCALIZATION,
        (f.viewport.map(f32::to_bits), f.scale.to_bits(), f.colors_fp),
    )
}

fn build_canvas_overlay(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let f = ctx.frame();
    let Some(snapshot) = f.snapshot else { return; };
    let (theme, loc) = (&f.theme, &snapshot.settings.localization);
    let mut union_bounds = Rect::ZERO;
    if let Some(bar) = snapshot.canvas_bar.as_ref()
        && let Some(bar_rect) = paint_canvas_bar_overlay(bar, f.viewport, loc, theme, out)
    {
        union_bounds = union_bounds.union(bar_rect);
        out.record_damage(bar_rect);
    }
    let toast_class =
        if snapshot.host.host_error.is_some() { CapyToast::Error } else { CapyToast::Info };
    let banner = toast_banner_rect(f.viewport, &theme.toast_style(toast_class, out.tone));
    if let Some(message) = snapshot.host.host_error.as_deref()
        .or_else(|| snapshot.host.notice.as_ref().map(|n| n.text.as_str()))
    {
        union_bounds = union_bounds.union(banner);
        ToastBanner { class: toast_class, rect: banner, message }.paint(out, theme);
    }
    if let Some(notice) = snapshot.host.notice.as_ref() {
        out.a11y_owned(
            Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_NOTICE_NODE_ID,
            ComponentKey::Canvas,
            || labeled_node(Role::Status, "canvas-notice", notice.text.as_str(), Some(banner)),
        );
        out.a11y_owned(
            Some(a11y::CANVAS_NOTICE_NODE_ID), a11y::CANVAS_NOTICE_TEXT_NODE_ID,
            ComponentKey::Canvas,
            || a11y::label_node("canvas-notice-text", notice.text.as_str(), banner),
        );
    }
    if let Some(err) = snapshot.host.host_error.as_deref() {
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID), a11y::CANVAS_STATUS_NODE_ID,
            ComponentKey::Canvas,
            || a11y::label_node("canvas-status", err, banner),
        );
    }
    out.set_base_rect(union_bounds, false);
}

fn handle_canvas_pointer(hit: Option<&HitTarget>, event: &PointerEvent) -> EventResponse<AppMsg> {
    if event.phase != PointerPhase::Down { return EventResponse::ignored(); }
    match hit {
        Some(HitTarget::CanvasBarAction { context, action, enabled: true, .. }) => {
            a11y_action(AppMsg::Ui(UiAction::CanvasBarEdit {
                context: *context, action: Box::new(action.clone()),
            }))
        }
        Some(HitTarget::CanvasBarAction { .. }) => EventResponse::consumed(),
        _ => EventResponse::ignored(),
    }
}

fn popups_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.state().workspace_close_recovery_open || ctx.frame().snapshot.is_some_and(|s| {
        s.command_search.is_some() || pending_close_confirm(&s.host.requests).is_some()
    })
}

fn popups_overlay_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    s.generations.stamp_with(
        CHROME_DEP_HOST | CHROME_DEP_COMMAND_SEARCH | CHROME_DEP_LAYOUT | CHROME_DEP_LOCALIZATION,
        (
            f.viewport.map(f32::to_bits), f.scale.to_bits(), f.colors_fp,
            s.workspace.optimistic_layout_key(), s.workspace_close_recovery_open,
            s.command_search_query.as_str(),
        ),
    )
}

fn modal_btn<'a>(
    label: &'a str, fill: Color, text_color: Color, target: HitTarget, a11y_id: NodeId,
) -> ModalDialogButton<'a, HitTarget> {
    ModalDialogButton { label, fill, text_color, target, a11y_id }
}

fn build_popups_overlay(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snapshot) = f.snapshot else { return; };
    let (theme, c, loc) = (&f.theme, &f.theme.palette, &snapshot.settings.localization);
    let work_area = f.resolved.map_or(
        Bounds { x: 0.0, y: 0.0, width: f.viewport[0], height: f.viewport[1] }, |r| r.work_area,
    );
    let mut painted = false;
    if let Some(search) = snapshot.command_search.as_ref() {
        paint_command_search_overlay(
            search, &s.command_search_query, loc, work_area, f.viewport, theme, out,
        );
        painted = true;
    }
    if let Some((req_id, heading)) = pending_close_confirm(&snapshot.host.requests) {
        let (spec, save_label) = (layer_ui::new_document_spec(loc), loc.text(MessageId::COMMON_SAVE));
        let buttons = [
            modal_btn(
                spec.cancel.as_ref(), c.control_fill, c.text,
                HitTarget::CloseConfirmAction { id: req_id, decision: CloseDecision::Cancel },
                a11y::CLOSE_CONFIRM_CANCEL_NODE_ID,
            ),
            modal_btn(
                spec.discard.as_ref(), c.destructive_fill, c.destructive,
                HitTarget::CloseConfirmAction { id: req_id, decision: CloseDecision::Discard },
                a11y::CLOSE_CONFIRM_DISCARD_NODE_ID,
            ),
            modal_btn(
                save_label.as_ref(), c.accent, c.accent_fg,
                HitTarget::CloseConfirmAction { id: req_id, decision: CloseDecision::Save },
                a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
            ),
        ];
        ModalDialog {
            class: CapyDialog::Modal, viewport: f.viewport, card_w: 420.0,
            heading, description: spec.unsaved_description.as_ref(),
            backdrop: HitTarget::CloseConfirmBackdrop, buttons: &buttons, btn_gap: 8.0,
            root_id: a11y::ROOT_NODE_ID, dialog_id: a11y::CLOSE_CONFIRM_DIALOG_NODE_ID,
            focus_id: a11y::CLOSE_CONFIRM_SAVE_NODE_ID, owner: ComponentKey::Popups,
        }
        .paint(out, theme);
        painted = true;
    }
    if s.workspace_close_recovery_open {
        let copy = layer_ui::bootstrap_view(loc);
        let buttons = [
            modal_btn(
                copy.common.keep_open.as_ref(), c.control_fill, c.text,
                HitTarget::WorkspaceCloseRecoveryAction { discard: false },
                a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
            ),
            modal_btn(
                copy.recovery.close_without_saving.as_ref(), c.destructive_fill, c.destructive,
                HitTarget::WorkspaceCloseRecoveryAction { discard: true },
                a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID,
            ),
        ];
        ModalDialog {
            class: CapyDialog::Modal, viewport: f.viewport, card_w: 400.0,
            heading: copy.recovery.workspace_not_saved.as_ref(),
            description: copy.recovery.close_save_failed.as_ref(),
            backdrop: HitTarget::WorkspaceCloseRecoveryBackdrop, buttons: &buttons, btn_gap: 10.0,
            root_id: a11y::ROOT_NODE_ID, dialog_id: a11y::WORKSPACE_CLOSE_DIALOG_NODE_ID,
            focus_id: a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID, owner: ComponentKey::Popups,
        }
        .paint(out, theme);
        painted = true;
    }
    if painted {
        out.set_base_rect(Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]), false);
    }
}

fn a11y_action(msg: AppMsg) -> EventResponse<AppMsg> {
    let mut r = EventResponse::action(msg);
    r.a11y_changed = true;
    r
}

fn handle_popups_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<&HitTarget>, event: &PointerEvent,
) -> EventResponse<AppMsg> {
    if event.phase != PointerPhase::Down { return EventResponse::ignored(); }
    match hit {
        Some(HitTarget::CloseConfirmBackdrop) => ctx.state().pending_close_confirm().map_or_else(
            EventResponse::ignored,
            |(id, _)| a11y_action(AppMsg::CloseConfirm(id, CloseDecision::Cancel)),
        ),
        Some(HitTarget::CloseConfirmAction { id, decision }) => {
            a11y_action(AppMsg::CloseConfirm(*id, *decision))
        }
        Some(HitTarget::WorkspaceCloseRecoveryBackdrop) => {
            a11y_action(AppMsg::WorkspaceCloseRecovery(false))
        }
        Some(HitTarget::WorkspaceCloseRecoveryAction { discard }) => {
            a11y_action(AppMsg::WorkspaceCloseRecovery(*discard))
        }
        Some(HitTarget::CommandSearchBackdrop | HitTarget::CommandSearchClose) => {
            a11y_action(AppMsg::Ui(UiAction::CommandSearch { action: CommandSearchAction::Close }))
        }
        Some(HitTarget::CommandSearchInput) => {
            let mut r = EventResponse::consumed().with_focus(a11y::COMMAND_SEARCH_NODE_ID);
            r.a11y_changed = true;
            r
        }
        Some(HitTarget::CommandSearchResult { id, enabled: true, .. }) => {
            let state = ctx.state();
            let value = state.snapshot.as_deref()
                .and_then(|s| s.command_search.as_ref().as_ref())
                .and_then(|cs| cs.parameter.as_ref())
                .map(|_| state.command_search_query.clone());
            a11y_action(AppMsg::Ui(UiAction::CommandSearch {
                action: CommandSearchAction::Execute { id: id.clone(), value },
            }))
        }
        Some(HitTarget::CommandSearchResult { .. }) => EventResponse::consumed(),
        _ => EventResponse::ignored(),
    }
}

fn handle_popups_key(ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> EventResponse<AppMsg> {
    let state = ctx.state_mut();
    if state.workspace_close_recovery_open
        && (key.keysym == KEYSYM_ESCAPE || key.keysym == KEYSYM_RETURN)
    {
        return a11y_action(AppMsg::WorkspaceCloseRecovery(false));
    }
    if let Some((id, _)) = state.pending_close_confirm() {
        let decision = match key.keysym {
            KEYSYM_ESCAPE => Some(CloseDecision::Cancel),
            KEYSYM_RETURN => Some(CloseDecision::Save),
            _ => None,
        };
        if let Some(decision) = decision {
            return a11y_action(AppMsg::CloseConfirm(id, decision));
        }
    }
    if key.keysym == KEYSYM_ESCAPE && state.popups.close_menu() {
        let mut r = EventResponse::consumed();
        r.popup_changed = true;
        r.a11y_changed = true;
        return r;
    }
    if let Some(entering_param) = state.snapshot.as_deref()
        .and_then(|s| s.command_search.as_ref().as_ref())
        .map(|s| s.parameter.is_some())
    {
        if key.keysym == KEYSYM_ESCAPE {
            return a11y_action(AppMsg::Ui(UiAction::CommandSearch {
                action: CommandSearchAction::Back,
            }));
        }
        if key.keysym == KEYSYM_RETURN || key.keysym == KEYSYM_KP_ENTER {
            return a11y_action(AppMsg::Ui(UiAction::CommandSearch {
                action: CommandSearchAction::Commit { text: state.command_search_query.clone() },
            }));
        }
        if !entering_param && (key.keysym == KEYSYM_UP || key.keysym == KEYSYM_DOWN) {
            let delta = if key.keysym == KEYSYM_UP { -1 } else { 1 };
            return a11y_action(AppMsg::Ui(UiAction::CommandSearch {
                action: CommandSearchAction::Move { delta },
            }));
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
                r.messages.push(AppMsg::Ui(UiAction::CommandSearch {
                    action: CommandSearchAction::Query { text: state.command_search_query.clone() },
                }));
            }
            r.a11y_changed = true;
            return r;
        }
    }
    EventResponse::ignored()
}

fn paint_canvas_bar_overlay(
    bar: &CanvasBarView, viewport: [f32; 2], loc: &Localizer,
    theme: &CapyTheme, out: &mut CapyPaintCtx<'_>,
) -> Option<Rect> {
    let mut items = Vec::new();
    let mut push_btn = |author_id: String, label: String, display: String, action: UiAction,
                        enabled: bool, accent: bool, checkable: bool, selected: bool| {
        items.push(ActionBarItem {
            author_id, label, display,
            target: HitTarget::CanvasBarAction { context: bar.context, action, enabled },
            enabled, accent, checkable, selected,
        });
    };
    for item in bar.items.iter().chain(&bar.completion) {
        if let Some(menu) = item.menu {
            let ToolOption::Action { state, .. } = &item.option else { continue; };
            push_btn(
                format!("canvas-bar-menu-{}", menu.id()),
                item.label.to_string(), item.label.to_string(),
                UiAction::Invoke { command: state.id }, state.enabled, item.accent, false, false,
            );
            continue;
        }
        match &item.option {
            ToolOption::Action { state, checkable, .. } => {
                let display = if item.label.is_empty() {
                    state.label.to_string()
                } else {
                    item.label.to_string()
                };
                push_btn(
                    format!("canvas-bar-{}", a11y::command_id_slug(state.id)),
                    state.label.to_string(), display, UiAction::Invoke { command: state.id },
                    state.enabled, item.accent, *checkable, state.selected,
                );
            }
            ToolOption::Choice { id, label, segmented, items: entries, .. } => {
                if *segmented {
                    for (idx, entry) in entries.iter().enumerate() {
                        push_btn(
                            format!("canvas-bar-choice-{id}-{idx}"),
                            entry.label.to_string(), entry.label.to_string(), entry.action.clone(),
                            entry.enabled, false, true, entry.selected,
                        );
                    }
                } else if let Some(entry) =
                    entries.iter().find(|e| e.selected).or_else(|| entries.first())
                {
                    push_btn(
                        format!("canvas-bar-choice-{id}"),
                        label.to_string(), entry.label.to_string(), entry.action.clone(),
                        entry.enabled, false, false, false,
                    );
                }
            }
            _ => {}
        }
    }
    let bar_label = loc.text(MessageId::NATIVE_COLOR_CANVAS_ACTIONS);
    ActionBar {
        class_standard: CapyActionBar::Standard, class_accent: CapyActionBar::Accent,
        items, viewport, parent_id: a11y::WORKSPACE_CONTAINER_NODE_ID,
        bar_id: a11y::CANVAS_ACTION_BAR_NODE_ID, item_base: a11y::CANVAS_BAR_ITEM_BASE,
        bar_author_id: "canvas-action-bar", bar_label: bar_label.as_ref(),
        owner: ComponentKey::Canvas,
    }
    .paint(out, theme)
}

fn paint_command_search_overlay(
    search: &CommandSearchView, query_text: &str, loc: &Localizer,
    work_area: Bounds, viewport: [f32; 2], theme: &CapyTheme, out: &mut CapyPaintCtx<'_>,
) {
    let placed = COMMAND_SEARCH_STYLE.placement(viewport, work_area, false);
    let default_input = loc.text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS);
    let input_label = search.parameter.as_ref().map_or(default_input.as_ref(), |p| p.label.as_str());
    let dialog_title = loc.text(MessageId::NATIVE_SEARCH_TITLE);
    let close_label = loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH);
    let results_label = loc.text(MessageId::COMMANDS_COMMANDS);
    SearchDialog {
        class: CapyDialog::Search, viewport, card_w: placed.width, card_y: placed.y,
        radius: COMMAND_SEARCH_STYLE.radius as f32, inset: COMMAND_SEARCH_STYLE.inset as f32,
        gap: COMMAND_SEARCH_STYLE.gap as f32, row_h: COMMAND_SEARCH_STYLE.row_height as f32,
        query: query_text, dialog_title: dialog_title.as_ref(), input_label,
        close_label: close_label.as_ref(), results_label: results_label.as_ref(),
        selected: search.selected, show_results: search.parameter.is_none(),
        result_count: search.results.len(), backdrop: HitTarget::CommandSearchBackdrop,
        input_hit: HitTarget::CommandSearchInput, close_hit: HitTarget::CommandSearchClose,
        ids: SearchDialogIds {
            parent: a11y::DRAWING_WORKSPACE_ROOT_NODE_ID, dialog: a11y::COMMAND_BAR_NODE_ID,
            input: a11y::COMMAND_SEARCH_NODE_ID, run: a11y::COMMAND_SEARCH_RUN_NODE_ID,
            close: a11y::COMMAND_SEARCH_CLOSE_NODE_ID, results: a11y::COMMAND_RESULTS_NODE_ID,
            result_base: a11y::COMMAND_RESULT_BASE, dialog_author: "command-bar",
            input_author: "command-search", close_author: "command-search-close",
            results_author: "command-results", result_prefix: "command-result-",
        },
    }
    .paint(out, theme, |idx| {
        let cmd = &search.results[idx];
        (
            cmd.label.as_str(), cmd.enabled,
            HitTarget::CommandSearchResult { index: idx, id: cmd.id.clone(), enabled: cmd.enabled },
        )
    });
}

fn map_button(button: PointerButton) -> MouseButton {
    match button {
        PointerButton::Primary => MouseButton::Primary,
        _ => MouseButton::Secondary,
    }
}

fn map_phase(phase: ContactPhase) -> PointerPhase {
    match phase {
        ContactPhase::Down => PointerPhase::Down,
        ContactPhase::Move => PointerPhase::Move,
        ContactPhase::Up => PointerPhase::Up,
        ContactPhase::Cancel => PointerPhase::Cancel,
    }
}
