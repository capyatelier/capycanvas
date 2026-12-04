use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Duration;

use accesskit::{ActionRequest, NodeId, TreeUpdate};
use ctk::a11y::TreeBuilder;
use ctk::text_edit::{
    KEYSYM_ESCAPE, KEYSYM_ISO_LEFT_TAB, KEYSYM_KP_ENTER, KEYSYM_RETURN, KEYSYM_SPACE, KEYSYM_TAB,
};
use ctk::{
    AnimProp, AnimTarget, Animation, Component, ComponentInput, Components, CompositorMotionState,
    Effect, ImeCursorState, ImeEvent, InlineTextEditor, Interaction, KeyPress, KeyedGenerations,
    LocalHit, MenuCatalog, MountId, MouseButton, PodDamageTracker, PointerEvent, PointerPhase,
    RoutedHit, SceneAssembly, ScrollAreaKey, ScrollHitOffset, ScrollInput, SearchDialogState,
    StableTransformPool, StillBackdropRect, SurfaceTone, ToastCatalog, TooltipCatalog, Transition,
    Update, WindowChromeState, WindowCommand, WindowControlLabels, WindowOutcome, WindowShell,
    build_popup_scene, close_menu_popup, dispatch_accessibility_action, dispatch_component_input,
    dispatch_leave, dispatch_pointer_event, hash_key, live_scroll_hit_offsets, open_menu_popup,
    popup_pointer_click, toast_banner_rect,
};
pub use ctk::{DirectGestureBinding, DirectScrollTarget};
use ctk_scene::{CursorIcon, EffectId, Rect, SceneTransaction, TransformId};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, CloseDecision, CommandId, ContactPhase, CustomizationAction, DockLayout,
    HeaderGeometry, LayoutResolveInput, Localizer, Panel, PanelVectorCache, Platform,
    PointerButton, ResolvedLayout, Theme, UiAction, UiLanguage, UiSnapshot, pending_close_confirm,
};
use layer_ui_kit::metrics::overlay as overlay_metrics;
use layer_ui_kit::{
    BUBBLE_SPRING, CAPY_METRICS, CapyClass, CapyTheme, CapyToast, DRAWER_ANIM_DURATION_NS,
    default_platform,
};

use crate::SliderId;
use crate::a11y;
use crate::bubbles::{self, BubblesController};
use crate::drawers::{
    DrawerComponent, all_drawers, drawer_column_group, drawer_slide_offset,
    resolve_drawer_placement,
};
use crate::glass::{GlassOwnership, GlassSurfaceId};
use crate::header::{
    self, HeaderComponent, HeaderPart, resolve_header_geometry_with_chrome, window_control_labels,
    window_control_probes,
};
use crate::hit::{ComponentKey, DrawerId, SceneHits, TargetQuery};
use crate::inventory::WorkspaceInventory;
use crate::overlays::{
    OverlayPart, build_canvas_overlay, build_popups_overlay, canvas_overlay_fingerprint,
    canvas_overlay_visible, handle_canvas_pointer, handle_popups_key, handle_popups_pointer,
    popups_overlay_fingerprint, popups_overlay_visible,
};
use crate::panel_ctx::{PanelRenderInput, scroll_keys};
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelHostEvent, PanelModule, PanelPart, PanelRegistry,
};
use crate::popup::{AppPopupKey, AppPopupModel, menu_sections, selected_menu_action};
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes};
use crate::retained::{CapyPaintCtx, StateGenerations};
use crate::targets::{
    ScenePartTables, extract_scene_bindings, find_blend_button, hit_probe, hit_test_scroll,
    target_rect, tooltip_for,
};
use crate::workspace::{self, GroupComponent, WorkspaceController};

type CapyShell = WindowShell<AppPopupKey, UiAction, GlassSurfaceId, LocalHit, ComponentKey>;

pub(crate) const ZEN_FADE_DURATION_NS: u64 = 180_000_000;

#[derive(Debug, Default)]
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
    pub cursor_changed: bool,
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
    pub(crate) parts: ScenePartTables,
    pub(crate) snapshot: Option<Arc<UiSnapshot>>,
    pub(crate) platform: Platform,
    pub(crate) resolved: Option<ResolvedLayout>,
    pub(crate) header_geometry: Option<HeaderGeometry>,
    pub(crate) panels: PanelRegistry,
    pub(crate) workspace: WorkspaceController,
    pub(crate) open_drawers: Vec<DrawerId>,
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
    pub(crate) command_search: SearchDialogState,
}

impl Deref for HostState {
    type Target = CapyShell;
    fn deref(&self) -> &Self::Target {
        &self.shell
    }
}

impl DerefMut for HostState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.shell
    }
}

impl AsMut<CapyShell> for HostState {
    fn as_mut(&mut self) -> &mut CapyShell {
        &mut self.shell
    }
}

impl HostState {
    fn with_platform(platform: Platform) -> Self {
        Self {
            shell: WindowShell::new(
                ComponentKey::Header,
                ComponentKey::Popups,
                window_control_probes(),
            ),
            parts: ScenePartTables::new(),
            snapshot: None,
            platform,
            resolved: None,
            header_geometry: None,
            panels: PanelRegistry::new(),
            workspace: WorkspaceController::new(),
            open_drawers: Vec::new(),
            bubbles: BubblesController::new(),
            panel_vectors: PanelVectorCache::default(),
            allocator: StableTransformPool::new(),
            property_nodes: ScenePropertyNodes::default(),
            generations: StateGenerations::new(),
            group_gens: KeyedGenerations::new(),
            panel_config_gens: KeyedGenerations::new(),
            last_zen_mode: false,
            zen_effect_id: EffectId::ROOT,
            canvas_camera_moving: false,
            workspace_close_recovery_open: false,
            command_search: SearchDialogState::default(),
        }
    }

    pub(crate) fn show_scrollbars(&self) -> bool {
        !matches!(self.platform, Platform::Ios | Platform::Android)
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

    pub(crate) fn find_header_rect(&self, pred: impl Fn(&HeaderPart) -> bool) -> Option<Rect> {
        self.hits
            .iter()
            .find_map(|(r, hit)| self.parts.resolve_header(*hit).filter(|p| pred(p)).map(|_| *r))
    }

    pub(crate) fn canvas_view_info_rect(&self) -> Rect {
        let (vp, w, h) = (
            self.last_viewport,
            overlay_metrics::CAMERA_BADGE_WIDTH,
            overlay_metrics::CAMERA_BADGE_HEIGHT,
        );
        if let Some(resolved) = &self.resolved {
            let s = resolved.status;
            if s.width >= overlay_metrics::CAMERA_BADGE_STATUS_MIN_WIDTH
                && s.height >= overlay_metrics::CAMERA_BADGE_STATUS_MIN_HEIGHT
            {
                let (bw, bh) = (w.min(s.width), h.min(s.height));
                return Rect::new(
                    (s.x + s.width - bw - overlay_metrics::CAMERA_BADGE_STATUS_INSET_X).max(s.x),
                    (s.y + s.height - bh - overlay_metrics::CAMERA_BADGE_STATUS_INSET_Y).max(s.y),
                    bw,
                    bh,
                );
            }
        }
        let inset = overlay_metrics::CAMERA_BADGE_VIEWPORT_INSET;
        Rect::new(
            (vp[0] - w - inset).max(0.0),
            (vp[1] - h - inset).max(0.0),
            w.min(vp[0]),
            h.min(vp[1]),
        )
    }

    pub(crate) fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        let max_y = self.property_nodes.scroll(key).map(|b| b.max_scroll_y);
        self.panels.sync_scroll_offset(key, offset_y, max_y)
    }

    pub(crate) fn scroll_layer_into_view(&mut self, layer_id: u64) -> bool {
        let Some(idx) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.document.layers.iter().position(|l| l.id == layer_id))
        else {
            return false;
        };
        self.sync_scroll_offset(scroll_keys::LAYERS, idx as f32 * CAPY_METRICS.layer_row_stride())
    }

    pub(crate) fn set_inline_rename_text(&mut self, text: &str) {
        self.panels.layers.set_inline_rename_text(text);
    }

    pub(crate) fn with_panel<R>(
        &mut self,
        panel: Panel,
        scroll_offsets: &[ScrollHitOffset],
        f: impl FnOnce(&mut dyn PanelModule, &mut PanelEventCtx<'_>) -> R,
    ) -> R {
        let mut ctx = PanelEventCtx {
            snapshot: self.snapshot.as_deref(),
            hits: &self.shell.hits,
            parts: &self.parts,
            scroll_offsets,
            property_nodes: &self.property_nodes,
            scale: self.shell.last_scale,
            next_action_seq: &mut self.shell.next_action_seq,
        };
        f(self.panels.get_mut(panel), &mut ctx)
    }

    pub(crate) fn target_rect(&self, target: TargetQuery) -> Option<Rect> {
        target_rect(self, target)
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
    pub(crate) show_scrollbars: bool,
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

    pub(crate) fn state(&self) -> &HostState {
        self.state
    }
    pub(crate) fn frame(&self) -> &BuildFrameCtx<'_> {
        self.frame.as_ref().expect("build frame context")
    }
    pub(crate) fn loc(&self) -> &Localizer {
        self.loc.as_deref().expect("a11y localizer")
    }
}

pub(crate) struct CapyEventCtx<'a> {
    state: &'a mut HostState,
    scroll_offsets: &'a [ScrollHitOffset],
    now_ns: u64,
}

impl<'a> CapyEventCtx<'a> {
    fn new(state: &'a mut HostState, scroll_offsets: &'a [ScrollHitOffset], now_ns: u64) -> Self {
        Self { state, scroll_offsets, now_ns }
    }

    pub(crate) fn state(&self) -> &HostState {
        self.state
    }
    pub(crate) fn state_mut(&mut self) -> &mut HostState {
        self.state
    }
}

fn empty_event_ctx(state: &mut HostState) -> CapyEventCtx<'_> {
    CapyEventCtx::new(state, &[], 0)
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
            ComponentKey::Header => Self::Header(HeaderComponent),
            ComponentKey::Bridges => Self::Bridges,
            ComponentKey::CollapsedColumn(id) => Self::CollapsedColumn(id),
            ComponentKey::Group(id) => Self::Group(GroupComponent::new(id)),
            ComponentKey::Workspace => Self::Workspace,
            ComponentKey::DropHint => Self::DropHint,
            ComponentKey::Drawer(id) => Self::Drawer(DrawerComponent::new(id)),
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
    type Target = LocalHit;
    type Msg = AppIntent;

    fn key(&self) -> ComponentKey {
        match self {
            Self::Header(_) => ComponentKey::Header,
            Self::Bridges => ComponentKey::Bridges,
            Self::CollapsedColumn(id) => ComponentKey::CollapsedColumn(*id),
            Self::Group(g) => ComponentKey::Group(g.id),
            Self::Workspace => ComponentKey::Workspace,
            Self::DropHint => ComponentKey::DropHint,
            Self::Drawer(d) => ComponentKey::Drawer(d.id),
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
            Self::Drawer(d) => a11y::panels::emit_drawer(d.id, ctx, tree),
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
        ctx: &mut CapyEventCtx<'_>,
        hit: Option<&RoutedHit<LocalHit, ComponentKey>>,
        hit_rect: Rect,
        input: ComponentInput<'_>,
    ) -> Update<AppIntent> {
        let hit_target = hit.map(|h| h.target);
        let down_hit =
            matches!(input, ComponentInput::Pointer(ev, _) if ev.phase == PointerPhase::Down)
                .then_some(hit_target)
                .flatten();
        match (self, input) {
            (Self::Header(h), ComponentInput::Pointer(ev, interaction)) => {
                h.handle_pointer(ctx, hit_target, hit_rect, ev, interaction)
            }
            (Self::CollapsedColumn(_), ComponentInput::Pointer(ev, _)) => {
                workspace::handle_collapsed_column_pointer(ctx.state(), down_hit, ev)
            }
            (Self::Group(g), ComponentInput::Pointer(ev, _)) => {
                g.handle_pointer(ctx.state(), down_hit, ev)
            }
            (Self::Workspace, ComponentInput::Pointer(ev, _)) => {
                WorkspaceController::handle_pointer_in(ctx.state_mut(), ev, down_hit)
            }
            (Self::Drawer(d), ComponentInput::Pointer(ev, _)) => {
                d.handle_pointer(ctx.state(), down_hit, ev)
            }
            (Self::Bubble(_), ComponentInput::Pointer(ev, _)) => {
                BubblesController::handle_pointer_in(ctx.state_mut(), ev, down_hit)
            }
            (Self::Canvas, ComponentInput::Pointer(ev, _)) => {
                handle_canvas_pointer(ctx, down_hit, ev)
            }
            (Self::Popups, ComponentInput::Pointer(ev, _)) => {
                handle_popups_pointer(ctx, down_hit, ev)
            }
            (Self::Popups, ComponentInput::Key(key)) => handle_popups_key(ctx, key, ctx.now_ns),
            (Self::Panel(panel), ComponentInput::Pointer(ev, _)) => {
                let part = down_hit
                    .and_then(|h| ctx.state().parts.resolve_panel(h))
                    .map(|(_, p)| p);
                let scrolls = ctx.scroll_offsets;
                ctx.state.with_panel(*panel, scrolls, |v, p| {
                    v.event(PanelEvent::Pointer { event: ev, part: part.as_ref(), hit_rect, ctx: p })
                })
            }
            (Self::Panel(panel), ComponentInput::Scroll(scroll)) => {
                let Some((_, part)) = hit_target.and_then(|h| ctx.state().parts.resolve_panel(h))
                else {
                    return Update::ignored();
                };
                ctx.state.panels.get_mut(*panel).event(PanelEvent::Scroll {
                    delta: scroll.delta,
                    part: &part,
                })
            }
            (Self::Panel(panel), ComponentInput::Key(key)) => {
                ctx.state.panels.get_mut(*panel).event(PanelEvent::Key(key))
            }
            (Self::Panel(panel), ComponentInput::Ime(ime)) => {
                ctx.state.panels.get_mut(*panel).event(PanelEvent::Ime(ime))
            }
            _ => Update::ignored(),
        }
    }

    fn accessibility_action(
        &mut self,
        ctx: &mut CapyEventCtx<'_>,
        req: &ActionRequest,
    ) -> Option<Update<AppIntent>> {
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
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceHost {
    pub fn new() -> Self {
        Self::with_platform(default_platform())
    }

    pub fn with_platform(platform: Platform) -> Self {
        let mut state = HostState::with_platform(platform);
        let mut components = Components::new();
        let keys = static_component_keys(&state.panels);
        components.sync_order(&keys, CapyComponent::from_key);
        state.parts.sync_mounts(components.mounts(), &keys);
        Self { state, components, damage: PodDamageTracker::new() }
    }

    pub fn set_accessibility_active(&mut self, active: bool) -> bool {
        self.components.set_accessibility_active(active)
    }
    pub fn focused_a11y_node(&self) -> Option<NodeId> {
        self.components.focused_node()
    }
    pub fn set_focused_a11y_node(&mut self, node: Option<NodeId>) {
        self.components.set_focus(node);
    }
    pub fn set_focused_a11y_node_keyboard(&mut self, node: Option<NodeId>) {
        self.components.set_focus_with_modality(node, true);
    }
    pub fn desired_cursor(&self) -> CursorIcon {
        self.state.desired_cursor()
    }
    pub fn set_canvas_cursor_hint(&mut self, cursor: CursorIcon) -> bool {
        self.state.set_canvas_cursor_hint(cursor)
    }
    pub fn next_timer_ns(&self) -> Option<u64> {
        self.state.next_timer_ns()
    }
    pub fn tick_timers(&mut self, now_ns: u64) -> UiEventOutcome {
        let style = self.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        let (tooltip_opened, _long_press) = self.state.tick_timers(now_ns, &style);
        UiEventOutcome {
            popup_changed: tooltip_opened,
            a11y_changed: tooltip_opened,
            ..Default::default()
        }
    }
    pub fn control_takes_key(&self, key: &KeyPress) -> bool {
        self.components.focus().control_takes_key(key)
            || self.state.panels.has_ime_preedit()
            || self.state.popups.top_menu().is_some()
            || self.state.panels.inline_rename_editor().is_some()
            || self.state.pending_close_confirm().is_some()
            || self.state.workspace_close_recovery_open
            || self.state.snapshot.as_ref().is_some_and(|s| s.command_search.is_some())
    }
    pub fn hovered_popup_item(&self) -> Option<usize> {
        self.state.popups.highlighted_item().or_else(|| {
            let (ComponentKey::Popups, hit) = self.components.hovered()? else { return None };
            match self.state.parts.resolve_popups(*hit) {
                Some(OverlayPart::PopupItem { index }) => Some(index),
                _ => None,
            }
        })
    }

    fn window_control_states(&self) -> [Interaction; 3] {
        self.state.window_control_states(&self.components)
    }
    pub fn command_search_query(&self) -> &str {
        &self.state.command_search.query
    }
    pub fn set_command_search_query(&mut self, query: String) {
        self.state.command_search.query = query;
    }
    pub fn scroll_layer_into_view(&mut self, layer_id: u64) -> bool {
        self.state.scroll_layer_into_view(layer_id)
    }
    pub fn canvas_view_info_rect(&self) -> Rect {
        self.state.canvas_view_info_rect()
    }
    pub fn host_banner_rect(&self) -> Rect {
        let style = CapyTheme::dark_default().toast_style(CapyToast::Info, SurfaceTone::Opaque);
        toast_banner_rect(self.state.last_viewport, &style)
    }
    pub fn workspace_close_recovery_open(&self) -> bool {
        self.state.workspace_close_recovery_open
    }
    pub fn window_chrome(&self) -> WindowChromeState {
        self.state.window_chrome.chrome()
    }
    pub fn window_control_labels(&self) -> WindowControlLabels<Arc<str>> {
        self.state.window_control_labels()
    }
    pub fn pending_close_confirm(&self) -> Option<(u32, &str)> {
        self.state.pending_close_confirm()
    }
    pub fn platform(&self) -> Platform {
        self.state.platform
    }
    pub fn property_nodes(&self) -> &ScenePropertyNodes {
        &self.state.property_nodes
    }
    pub fn transform(&self, key: &PropertyTarget) -> Option<TransformId> {
        self.state.property_nodes.transform(key)
    }
    pub fn last_viewport(&self) -> [f32; 2] {
        self.state.last_viewport
    }
    pub fn hits(&self) -> &SceneHits {
        &self.state.hits
    }
    pub fn hit_probe(&self, points: &[[f32; 2]]) -> Vec<Option<String>> {
        hit_probe(&self.state, points, &self.live_scroll_hit_offsets())
    }
    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> {
        self.state.panels.optimistic_slider(id)
    }
    pub fn active_menu_popup(&self) -> Option<&AppPopupModel> {
        self.state.popups.top_menu()
    }
    pub fn active_tooltip_popup(&self) -> Option<&AppPopupModel> {
        self.state.popups.tooltip()
    }
    pub fn inline_rename_editor(&self) -> Option<&InlineTextEditor> {
        self.state.panels.inline_rename_editor().map(|(_, e)| e)
    }
    pub fn is_renaming_layer(&self) -> bool {
        self.state.panels.inline_rename_editor().is_some()
    }
    pub fn set_inline_rename_text(&mut self, text: &str) {
        self.state.set_inline_rename_text(text);
    }
    pub fn snapshot(&self) -> Option<&Arc<UiSnapshot>> {
        self.state.snapshot.as_ref()
    }
    pub fn resolved_layout(&self) -> Option<&ResolvedLayout> {
        self.state.resolved.as_ref()
    }
    pub fn header_geometry(&self) -> Option<&HeaderGeometry> {
        self.state.header_geometry.as_ref()
    }
    pub fn glass(&self) -> &GlassOwnership {
        &self.state.glass
    }
    pub fn motion(&self) -> &CompositorMotionState {
        &self.state.motion
    }
    pub fn has_pointer_capture(&self) -> bool {
        self.components.has_capture()
    }
    pub fn next_action_seq(&mut self) -> u64 {
        self.state.next_action_seq()
    }
    pub fn set_stamp_texture(&mut self, bubble_id: u32, texture_id: Option<u64>) -> bool {
        self.state.bubbles.set_stamp_texture(bubble_id, texture_id)
    }
    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 {
        self.state.panels.scroll_offset(key)
    }
    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        self.state.sync_scroll_offset(key, offset_y)
    }
    pub fn ime_state(&mut self) -> ImeCursorState {
        self.state.panels.ime_state()
    }
    pub fn target_rect(&self, target: TargetQuery) -> Option<Rect> {
        self.state.target_rect(target)
    }
    pub fn has_animating_drawers(&self) -> bool {
        self.state.open_drawers.iter().any(|&id| {
            self.state
                .allocator
                .lookup(&PropertyTarget::Drawer(id))
                .is_some_and(|tx| self.state.motion.has_active_target(AnimTarget::Transform(tx)))
        })
    }
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.state.motion.set_reduced_motion(reduced);
    }
    pub fn close_tooltip_popup(&mut self) -> bool {
        self.state.popups.close_tooltip()
    }
    pub fn focus_canvas(&mut self) -> bool {
        self.components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID))
    }

    pub fn set_workspace_close_recovery(&mut self, open: bool) -> bool {
        let changed = self.state.workspace_close_recovery_open != open;
        self.state.workspace_close_recovery_open = open;
        if changed {
            self.state.pending_full_redraw = true;
        }
        changed
    }

    pub fn set_window_chrome(&mut self, chrome: WindowChromeState) -> bool {
        self.state.set_window_chrome(&mut self.components, chrome)
    }

    pub fn secondary_click(&mut self, pos: [f32; 2], _now_ns: u64) -> UiEventOutcome {
        let parts = &self.state.parts;
        let win = self.state.shell.secondary_click(&mut self.components, pos, |hit| {
            matches!(parts.resolve_header(*hit), Some(HeaderPart::DragRegion))
        });
        self.finish_outcome(win, 0)
    }

    pub fn set_platform(&mut self, platform: Platform) {
        if self.state.platform != platform {
            self.state.platform = platform;
            self.state.generations.bump_theme_and_header();
        }
    }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.state
            .workspace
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
        let parts = &self.state.parts;
        self.state.shell.direct_scroll_targets(
            &self.state.property_nodes.scrolls,
            |hit| match parts.resolve_panel(*hit) {
                Some((_, PanelPart::ScrollArea { key, max_scroll_y, .. })) => {
                    Some((key, max_scroll_y))
                }
                _ => None,
            },
            |key| self.state.panels.scroll_offset(key),
        )
    }

    pub fn set_slider_value(
        &mut self,
        id: &SliderId,
        value: f32,
        phase: ContactPhase,
        out: &mut UiEventOutcome,
    ) {
        let release_seq = (phase == ContactPhase::Up).then(|| self.next_action_seq());
        let upd = self.state.panels.set_slider_value(id, value, phase, release_seq);
        let mut win = WindowOutcome::default();
        self.state.apply_update(&mut self.components, upd, &mut win);
        win.needs_rebuild = true;
        self.merge_outcome(win, 0, out);
    }

    pub fn open_menu_popup(
        &mut self,
        menu: ApplicationMenu,
        anchor_rect: Rect,
        input_ns: u64,
    ) -> bool {
        open_app_menu_in(&mut self.components, &mut self.state, menu, anchor_rect, input_ns, None)
    }

    pub fn close_menu_popup(&mut self) -> bool {
        close_menu_in(&mut self.components, &mut self.state)
    }

    pub fn open_tooltip_popup(&mut self, text: String, anchor_rect: Rect, input_ns: u64) -> bool {
        let style = self.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        !self.has_active_drag() && self.state.popups.open_tooltip(text, anchor_rect, &style, input_ns)
    }

    pub fn dismiss_top_popup(&mut self) -> bool {
        self.state.dismiss_top_popup(&mut self.components)
    }
    pub fn dismiss_all_popups(&mut self) -> bool {
        self.state.dismiss_all_popups(&mut self.components)
    }

    pub fn build_popup_scene(
        &self,
        popup: &AppPopupModel,
        dark_override: Option<bool>,
        scale: f32,
    ) -> SceneTransaction {
        let theme = self.resolved_theme(dark_override);
        self.build_popup_scene_with_theme(popup, &theme, scale)
    }

    pub fn build_popup_scene_with_theme(
        &self,
        popup: &AppPopupModel,
        theme: &CapyTheme,
        scale: f32,
    ) -> SceneTransaction {
        build_popup_scene(popup, CapyClass, CapyClass, self.hovered_popup_item(), scale, theme)
    }

    pub fn popup_pointer_motion(&mut self, pos: [f32; 2]) -> bool {
        let mount = self.state.parts.mount_for(ComponentKey::Popups);
        let mut popups_table = self.state.parts.popups.borrow_mut();
        let make_item = |index| {
            let p = OverlayPart::PopupItem { index };
            popups_table.register_hit(mount, p.part_key(), p)
        };
        self.state.shell.popup_pointer_motion(&mut self.components, make_item, pos)
    }

    pub fn popup_pointer_click(&mut self, pos: [f32; 2]) -> UiEventOutcome {
        let opener = self.state.popups.opener();
        let win = popup_pointer_click(
            &mut self.components,
            &mut self.state,
            pos,
            AppIntent::Ui,
            empty_event_ctx,
        );
        if self.state.popups.top_menu().is_none()
            && let Some((mount, Some(node))) = opener
            && self.state.parts.is_mount_live(mount)
        {
            self.components.set_focus(Some(node));
        }
        self.finish_outcome(win, 0)
    }

    pub fn activate_popup_item(&mut self, index: usize) -> UiEventOutcome {
        let opener = self.state.popups.opener();
        let win = self.state.activate_popup_item(&mut self.components, index, AppIntent::Ui);
        if self.state.popups.top_menu().is_none()
            && let Some((mount, Some(node))) = opener
            && self.state.parts.is_mount_live(mount)
        {
            self.components.set_focus(Some(node));
        }
        self.finish_outcome(win, 0)
    }

    pub fn pointer_hover(&mut self, pos: Option<[f32; 2]>, now_ns: u64) -> UiEventOutcome {
        let maximized = self.state.window_chrome.chrome().maximized;
        let loc = self.state.localizer();
        let scrolls = self.live_scroll_hit_offsets();
        let has_drag = self.has_active_drag();
        let parts = &self.state.parts;
        let snap = self.state.snapshot.as_deref();
        let win = self.state.shell.dispatch_hover(
            &mut self.components,
            has_drag,
            pos,
            &scrolls,
            now_ns,
            |hit| tooltip_for(parts, snap, *hit, &loc, maximized),
        );
        self.finish_outcome(win, now_ns)
    }

    pub fn pointer_leave(&mut self, viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let win =
            dispatch_leave(&mut self.components, &mut self.state, viewport, now_ns, empty_event_ctx);
        self.finish_outcome(win, now_ns)
    }

    fn dispatch_input(
        &mut self,
        key: &ComponentKey,
        hit: Option<&RoutedHit<LocalHit, ComponentKey>>,
        rect: Rect,
        input: ComponentInput<'_>,
        now_ns: u64,
    ) -> WindowOutcome<AppIntent> {
        let before_epochs = self.state.epochs;
        let mut win = dispatch_component_input(
            &mut self.components,
            &mut self.state,
            key,
            hit,
            rect,
            input,
            |s| CapyEventCtx::new(s, &[], now_ns),
        );
        if self.state.epochs.popup != before_epochs.popup {
            win.popup_changed = true;
            win.a11y_changed = true;
            win.cursor_changed = true;
        }
        if self.state.epochs.a11y != before_epochs.a11y {
            win.a11y_changed = true;
        }
        win
    }

    pub fn key_event(&mut self, key: &KeyPress, now_ns: u64) -> UiEventOutcome {
        let has_preedit = self.state.panels.has_ime_preedit();
        self.components.focus_mut().set_ime_composing(has_preedit);
        if has_preedit || self.is_renaming_layer() {
            let before_rev = self.state.panels.state_revision(Panel::Layers);
            let mut win = self.dispatch_input(
                &ComponentKey::Panel(Panel::Layers),
                None,
                Rect::ZERO,
                ComponentInput::Key(key),
                now_ns,
            );
            if self.state.panels.state_revision(Panel::Layers) != before_rev {
                win.needs_rebuild = true;
                win.ime_changed = true;
                win.a11y_changed = true;
            }
            if win.consumed {
                return self.finish_outcome(win, now_ns);
            }
        }
        let had_menu = self.state.popups.top_menu().is_some();
        let popups = self.dispatch_input(
            &ComponentKey::Popups,
            None,
            Rect::ZERO,
            ComponentInput::Key(key),
            now_ns,
        );
        if popups.consumed {
            if had_menu && self.state.popups.top_menu().is_none() {
                self.components.clear_hover_for(&ComponentKey::Popups);
                self.state.set_hovered_cursor(None);
            }
            let mut out = self.finish_outcome(popups, now_ns);
            if !out.actions.is_empty() || out.close_confirm_response.is_some()
                || out.workspace_close_recovery.is_some()
            {
                out.needs_rebuild = true;
                out.a11y_changed = true;
            }
            return out;
        }
        let action_out = |action| UiEventOutcome {
            actions: vec![action],
            consumed: true,
            needs_rebuild: true,
            a11y_changed: true,
            ..Default::default()
        };
        if key.keysym == KEYSYM_ESCAPE
            && self.state.snapshot.as_ref().is_some_and(|s| s.customization.drawer.is_some())
        {
            return action_out(UiAction::Customize { action: CustomizationAction::CloseExpanded });
        }
        let plain = !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo;
        if plain && matches!(key.keysym, KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB) {
            let backwards = key.modifiers.shift || key.keysym == KEYSYM_ISO_LEFT_TAB;
            if self.components.focus_mut().traverse(backwards).is_some() {
                return UiEventOutcome {
                    consumed: true,
                    needs_rebuild: true,
                    a11y_changed: true,
                    ..Default::default()
                };
            }
        }
        if plain
            && matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE)
            && self.components.focused_node() == Some(a11y::LAYER_BLEND_NODE_ID)
            && let Some((layer_id, container_mount, anchor)) = find_blend_button(&self.state)
            && open_blend_menu_in(
                &mut self.components,
                &mut self.state,
                layer_id,
                anchor,
                now_ns,
                Some((container_mount, Some(a11y::LAYER_BLEND_NODE_ID))),
            )
        {
            return UiEventOutcome {
                consumed: true,
                popup_changed: true,
                a11y_changed: true,
                cursor_changed: true,
                ..Default::default()
            };
        }
        if !self.is_renaming_layer()
            && key.modifiers.ctrl
            && !key.modifiers.alt
            && !key.modifiers.logo
            && ((!key.modifiers.shift && matches!(key.keysym, 0x6b | 0x4b))
                || (key.modifiers.shift && matches!(key.keysym, 0x70 | 0x50)))
        {
            self.components.set_focus(Some(a11y::COMMAND_SEARCH_NODE_ID));
            return action_out(UiAction::Invoke { command: CommandId::SearchCommands });
        }
        UiEventOutcome::default()
    }

    pub fn ime_event(&mut self, ime: &ImeEvent, now_ns: u64) -> UiEventOutcome {
        let before_rev = self.state.panels.state_revision(Panel::Layers);
        let mut win = self.dispatch_input(
            &ComponentKey::Panel(Panel::Layers),
            None,
            Rect::ZERO,
            ComponentInput::Ime(ime),
            now_ns,
        );
        self.components.focus_mut().set_ime_composing(self.state.panels.has_ime_preedit());
        if self.state.panels.state_revision(Panel::Layers) != before_rev {
            win.needs_rebuild = true;
            win.ime_changed = true;
            win.a11y_changed = true;
        }
        self.finish_outcome(win, now_ns)
    }

    pub fn build_accessibility_tree(&self) -> TreeUpdate {
        let (tree, root) = a11y::new_tree_builder(&self.state);
        self.components.build_accessibility(&CapyCtx::a11y_read(&self.state), tree, root)
    }

    pub fn apply_accessibility_action(&mut self, req: ActionRequest, now_ns: u64) -> UiEventOutcome {
        let before_epochs = self.state.epochs;
        let before_layers_rev = self.state.panels.state_revision(Panel::Layers);
        let mut win = dispatch_accessibility_action(
            &mut self.components,
            &mut self.state,
            &req,
            empty_event_ctx,
        );
        let layers_changed = self.state.panels.state_revision(Panel::Layers) != before_layers_rev;
        if self.state.epochs.popup != before_epochs.popup {
            win.popup_changed = true;
            win.cursor_changed = true;
        }
        let a11y_bumped = self.state.epochs.a11y != before_epochs.a11y
            || self.state.epochs.popup != before_epochs.popup
            || !win.intents.is_empty()
            || layers_changed;
        if a11y_bumped {
            win.a11y_changed = true;
        }
        let focus_needs_rebuild = win.focus.is_some_and(|node| {
            self.components
                .a11y_owner_of(node)
                .is_some_and(|owner| self.components.owner_uses_interaction(&owner))
        });
        if !win.intents.is_empty() || !win.effects.is_empty() || layers_changed || focus_needs_rebuild
        {
            win.needs_rebuild = true;
        }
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
        self.state.panels.send_host_event(Panel::Proof, PanelHostEvent::SetProofTextureReady(ready))
    }

    pub fn set_layer_thumbnail(
        &mut self,
        layer_id: u64,
        mask: bool,
        revision: u64,
        texture_id: u64,
    ) -> bool {
        self.state.panels.send_host_event(
            Panel::Layers,
            PanelHostEvent::SetThumbnail { layer_id, mask, revision, texture_id },
        )
    }

    pub fn scroll_event(&mut self, pos: [f32; 2], delta: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let Some((owner, key, _scroll_id, _tx, _max_scroll_y, rect)) =
            hit_test_scroll(&self.state.hits, &self.state.parts, pos)
        else {
            return UiEventOutcome::default();
        };
        let ComponentKey::Panel(panel) = owner else { return UiEventOutcome::default() };
        let mount = self.state.parts.mount_for(owner);
        let probe = LocalHit::probe(
            mount,
            PanelPart::ScrollArea { key, tx: TransformId::ROOT, max_scroll_y: 0.0 }.part_key(),
        );
        let routed = RoutedHit { owner, target: probe };
        let scroll = ScrollInput::new(pos, delta, now_ns);
        let before_rev = self.state.panels.state_revision(panel);
        let mut win =
            self.dispatch_input(&owner, Some(&routed), rect, ComponentInput::Scroll(&scroll), now_ns);
        if self.state.panels.state_revision(panel) != before_rev {
            win.needs_rebuild = true;
        }
        self.finish_outcome(win, now_ns)
    }

    pub fn set_canvas_camera_moving(&mut self, moving: bool) -> bool {
        let changed = self.state.canvas_camera_moving != moving;
        self.state.canvas_camera_moving = moving;
        changed
    }

    pub fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        let changed = self.state.glass.ack_chrome_presented(rev);
        if changed {
            self.state.generations.bump_glass();
        }
        changed
    }

    pub fn on_compositor_settled(&mut self, _now_ns: u64) -> bool {
        let motion_cleared = self.state.motion.clear_active();
        let glass_settled = !self.has_active_drag() && self.state.settle_moving_glass();
        if glass_settled {
            self.state.generations.bump_glass();
        }
        glass_settled || motion_cleared
    }

    pub fn update_snapshot(&mut self, next: Arc<UiSnapshot>, now_ns: u64) -> bool {
        let had_snapshot = self.state.snapshot.is_some();
        if !had_snapshot {
            self.state.pending_full_redraw = true;
        }
        self.state.platform = next.settings.platform;
        let snap_changed =
            self.state.generations.update_from_snapshot(self.state.snapshot.as_deref(), &next);
        if let Some(prev) = self.state.snapshot.as_deref()
            && !Arc::ptr_eq(&prev.layout, &next.layout)
        {
            let (pl, nl) = (&prev.layout.workspace.layout, &next.layout.workspace.layout);
            let custom_active = self
                .state
                .resolved
                .as_ref()
                .into_iter()
                .flat_map(|r| &r.groups)
                .map(|g| g.active)
                .filter(|p| matches!(p, Panel::CustomToolbar(_)));
            for panel in self.state.panels.registered_panels().iter().copied().chain(custom_active) {
                self.state
                    .panel_config_gens
                    .advance_if(panel, pl.panel(panel).ok() != nl.panel(panel).ok());
            }
        }

        let (ws_reconciled, ws_tx) = self.state.workspace.reconcile(next.acked_action_seq);
        let bubble_tx = self.state.bubbles.reconcile(next.acked_action_seq);
        let panels_reconciled = self.state.panels.reconcile_all(&next, self.state.last_scale);
        let reconciled = ws_reconciled || bubble_tx.is_some();
        if let Some(tx) = ws_tx {
            self.state.motion.clear_local_offset(tx);
        }
        if let Some(tx) = bubble_tx {
            self.state.motion.clear_local_offset(tx);
        }
        if reconciled && self.state.settle_moving_glass() {
            self.state.generations.bump_glass();
        }

        let zen_now = next.layout.workspace.zen_mode;
        if had_snapshot && zen_now != self.state.last_zen_mode {
            let fade = Transition::new(
                AnimProp::Opacity,
                CAPY_METRICS.motion.ease_out,
                Duration::from_nanos(ZEN_FADE_DURATION_NS),
            );
            let (from, to) = if zen_now { (1.0, 0.0) } else { (0.0, 1.0) };
            let zen_id = self.state.zen_effect_id;
            self.state.shell.motion.start(Animation::tween(
                AnimTarget::Effect(zen_id),
                fade,
                [from, 0.0],
                [to, 0.0],
                now_ns,
            ));
            for idx in 0..32u32 {
                self.state.shell.glass.mark_moving(GlassSurfaceId::HeaderBar(idx));
            }
            self.state.generations.bump_glass();
        }
        self.state.last_zen_mode = zen_now;

        let next_drawer_ids: Vec<DrawerId> =
            all_drawers(&next).map(|d| DrawerId::from_anchor(d.anchor)).collect();
        for &old_id in &self.state.open_drawers {
            if !next_drawer_ids.contains(&old_id) {
                if let Some(tx) = self.state.allocator.lookup(&PropertyTarget::Drawer(old_id)) {
                    self.state.shell.motion.cancel_target(AnimTarget::Transform(tx));
                }
                if self.state.shell.glass.remove(GlassSurfaceId::Drawer(old_id)) {
                    self.state.generations.bump_glass();
                }
            }
        }
        let slide_transition = Transition::new(
            AnimProp::Translation,
            CAPY_METRICS.motion.ease_out,
            Duration::from_nanos(DRAWER_ANIM_DURATION_NS),
        );
        for drawer in all_drawers(&next) {
            let id = DrawerId::from_anchor(drawer.anchor);
            if !self.state.open_drawers.contains(&id) {
                let tx = self.state.allocator.id_for(PropertyTarget::Drawer(id));
                let slide_from = resolve_drawer_placement(
                    drawer,
                    &next.layout.workspace.layout,
                    self.state.last_viewport,
                    &CAPY_METRICS,
                )
                .map_or([0.0, 0.0], |p| drawer_slide_offset(&p));
                self.state.shell.motion.start(Animation::tween(
                    AnimTarget::Transform(tx),
                    slide_transition,
                    slide_from,
                    [0.0, 0.0],
                    now_ns,
                ));
                self.state.shell.glass.mark_moving(GlassSurfaceId::Drawer(id));
                self.state.generations.bump_glass();
            }
            self.components.ensure(&ComponentKey::Drawer(id), CapyComponent::from_key);
            for &panel in drawer.columns.iter().flatten() {
                self.state.panels.ensure_panel(panel);
                self.components.ensure(&ComponentKey::Panel(panel), CapyComponent::from_key);
            }
        }
        self.state.open_drawers = next_drawer_ids;

        for placement in next.bubble_placements.iter() {
            if let Some(tx) =
                self.state.property_nodes.transform(&PropertyTarget::Bubble(placement.id))
                && placement.homing
            {
                let prev_pos = self
                    .state
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.bubble_placements.iter().find(|p| p.id == placement.id))
                    .map_or(placement.center, |p| p.center);
                if self.state.motion.retarget(Animation::spring(
                    AnimTarget::Transform(tx),
                    AnimProp::Translation,
                    BUBBLE_SPRING,
                    prev_pos,
                    placement.center,
                    now_ns,
                )) {
                    self.state.glass.mark_moving(GlassSurfaceId::Bubble(placement.id));
                    self.state.generations.bump_glass();
                }
            }
        }

        let search = next.command_search.as_ref().as_ref();
        let param_key = search.and_then(|s| s.parameter.as_ref()).map(|p| p.id.as_str());
        let initial_query = search
            .and_then(|s| s.parameter.as_ref())
            .and_then(|p| p.parameter.as_ref())
            .map(|pm| pm.text.as_str())
            .or_else(|| search.map(|s| s.query.as_str()))
            .unwrap_or("");
        match self.state.command_search.sync(search.is_some(), param_key, initial_query) {
            Some(true) => {
                self.components.set_focus(Some(a11y::COMMAND_SEARCH_NODE_ID));
            }
            Some(false) if self.components.focused_node() == Some(a11y::COMMAND_SEARCH_NODE_ID) => {
                self.components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
            }
            _ => {}
        }

        let stale_popup = self.state.popups.is_opener_stale(self.components.mounts())
            || matches!(
                self.state.popups.open_menu_key(),
                Some(AppPopupKey::LayerBlend { layer_id, .. })
                    if !next.document.layers.iter().any(|l| l.id == *layer_id)
            );
        if stale_popup {
            close_menu_in(&mut self.components, &mut self.state);
        }

        self.state.snapshot = Some(next);
        snap_changed || reconciled || panels_reconciled || stale_popup
    }

    pub fn pointer_event(
        &mut self,
        phase: ContactPhase,
        button: PointerButton,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer(PointerEvent::mouse(
            map_button(button),
            map_phase(phase),
            pos,
            viewport,
            now_ns,
        ))
    }

    pub fn touch_event(
        &mut self,
        touch_id: u64,
        phase: ContactPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer(PointerEvent::touch(touch_id, map_phase(phase), pos, viewport, now_ns))
    }

    pub fn pen_event(
        &mut self,
        phase: ContactPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> UiEventOutcome {
        self.pen_event_with_tool(0, phase, pos, viewport, now_ns)
    }

    pub fn pen_event_with_tool(
        &mut self,
        tool_id: u64,
        phase: ContactPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer(PointerEvent::pen(tool_id, map_phase(phase), pos, viewport, now_ns))
    }

    pub fn dispatch_pointer(&mut self, event: PointerEvent) -> UiEventOutcome {
        let now_ns = event.now_ns;
        let scrolls = self.live_scroll_hit_offsets();
        let before_layers_rev = self.state.panels.state_revision(Panel::Layers);
        let before_glass_gen = self.state.generations.glass();
        let mut win = dispatch_pointer_event(
            &mut self.components,
            &mut self.state,
            &scrolls,
            event,
            |components, state, ev, hit, out| {
                let prev_open_menu = state.popups.open_menu_key().cloned();
                if prev_open_menu.is_some() {
                    close_menu_in(components, state);
                    out.popup_changed = true;
                    out.a11y_changed = true;
                    out.cursor_changed = true;
                    out.consumed = true;
                    if let Some((routed, hit_rect)) = hit {
                        if let Some(HeaderPart::MenuButton(menu)) =
                            state.parts.resolve_header(routed.target)
                            && prev_open_menu != Some(AppPopupKey::Application(menu))
                        {
                            let mount = state.parts.mount_for(ComponentKey::Header);
                            open_app_menu_in(components, state, menu, *hit_rect, ev.now_ns, Some((mount, None)));
                        } else if let Some((_, PanelPart::LayerBlendButton { layer_id, container_mount })) =
                            state.parts.resolve_panel(routed.target)
                            && !matches!(prev_open_menu, Some(AppPopupKey::LayerBlend { layer_id: prev, .. }) if prev == layer_id)
                        {
                            open_blend_menu_in(
                                components,
                                state,
                                layer_id,
                                *hit_rect,
                                ev.now_ns,
                                Some((container_mount, Some(a11y::LAYER_BLEND_NODE_ID))),
                            );
                        }
                    }
                    return true;
                }
                let hit_header = hit.as_ref().and_then(|(r, _)| state.parts.resolve_header(r.target));
                if !matches!(hit_header, Some(HeaderPart::DragRegion)) {
                    state.window_chrome.clear_drag_click();
                }
                let clicked_rename = hit.as_ref().is_some_and(|(r, _)| {
                    matches!(
                        state.parts.resolve_panel(r.target),
                        Some((_, PanelPart::LayerRenameInput { .. }))
                    )
                });
                let focused_panel = components
                    .focused_owner()
                    .and_then(|k| match k {
                        ComponentKey::Panel(p) => Some(p),
                        _ => None,
                    })
                    .or_else(|| {
                        (components.focused_node() == Some(a11y::LAYER_RENAME_NODE_ID)
                            || state.panels.inline_rename_editor().is_some())
                        .then_some(Panel::Layers)
                    });
                if let Some(panel) = focused_panel
                    && !clicked_rename
                {
                    let upd = state.panels.get_mut(panel).event(PanelEvent::FocusLost);
                    if upd.consumed {
                        out.needs_rebuild = true;
                        out.ime_changed = true;
                        out.a11y_changed = true;
                    }
                    state.apply_update(components, upd, out);
                }
                if hit.is_none() && components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID)) {
                    out.a11y_changed = true;
                }
                false
            },
            |s, sc| CapyEventCtx::new(s, sc, now_ns),
        );
        if self.state.panels.state_revision(Panel::Layers) != before_layers_rev {
            win.needs_rebuild = true;
            win.ime_changed = true;
            win.a11y_changed = true;
        }
        if self.state.generations.glass() != before_glass_gen {
            win.glass_changed = true;
        }
        if !win.intents.is_empty() || !win.effects.is_empty() {
            win.needs_rebuild = true;
        }
        self.finish_outcome(win, now_ns)
    }

    fn finish_outcome(&mut self, win: WindowOutcome<AppIntent>, now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        self.merge_outcome(win, now_ns, &mut out);
        out
    }

    fn merge_outcome(
        &mut self,
        win: WindowOutcome<AppIntent>,
        now_ns: u64,
        out: &mut UiEventOutcome,
    ) {
        let mut pending_app_menu = None;
        let mut pending_blend_menu = None;
        let mut close_popup = None;
        for intent in win.intents {
            match intent {
                AppIntent::Ui(action) => out.actions.push(action),
                AppIntent::Proof(action) => out.proof_actions.push(action),
                AppIntent::Window(cmd) => out.window_command = Some(cmd),
                AppIntent::SelectDrawingTab(id) => out.select_drawing_tab = Some(id),
                AppIntent::CloseConfirm(id, dec) => out.close_confirm_response = Some((id, dec)),
                AppIntent::WorkspaceCloseRecovery(d) => out.workspace_close_recovery = Some(d),
                AppIntent::OpenAppMenu { menu, anchor, opener } => {
                    pending_app_menu = Some((menu, anchor, opener));
                }
                AppIntent::OpenLayerBlendMenu { layer_id, anchor, opener } => {
                    pending_blend_menu = Some((layer_id, anchor, opener));
                }
                AppIntent::CloseActivePopup { restore } => {
                    close_popup = Some(restore);
                }
            }
        }
        out.effects.extend(win.effects);
        if win.glass_changed {
            self.state.generations.bump_glass();
            out.glass_changed = true;
        }
        if let Some(cmd) = win.window_command {
            out.window_command.get_or_insert(cmd);
        }
        out.needs_rebuild |= win.needs_rebuild;
        out.popup_changed |= win.popup_changed;
        out.ime_changed |= win.ime_changed;
        out.a11y_changed |= win.a11y_changed;
        out.cursor_changed |= win.cursor_changed;
        out.consumed |= win.consumed;
        if let Some(restore) = close_popup {
            let active = self.state.popups.open_menu_key().cloned();
            let opener = self.state.popups.opener();
            if close_menu_in(&mut self.components, &mut self.state) {
                out.popup_changed = true;
                out.a11y_changed = true;
                out.cursor_changed = true;
            }
            if restore
                && let Some(AppPopupKey::LayerBlend { original_action: Some(orig), .. }) = active
            {
                out.actions.push(orig);
            }
            if let Some((mount, Some(node))) = opener
                && self.state.parts.is_mount_live(mount)
            {
                self.components.set_focus(Some(node));
            }
        }
        if let Some((menu, anchor, opener)) = pending_app_menu
            && open_app_menu_in(&mut self.components, &mut self.state, menu, anchor, now_ns, opener)
        {
            out.popup_changed = true;
            out.a11y_changed = true;
            out.cursor_changed = true;
        }
        if let Some((layer_id, anchor, opener)) = pending_blend_menu
            && open_blend_menu_in(
                &mut self.components,
                &mut self.state,
                layer_id,
                anchor,
                now_ns,
                opener,
            )
        {
            out.popup_changed = true;
            out.a11y_changed = true;
            out.cursor_changed = true;
        }
    }

    pub fn build_scene(
        &mut self,
        viewport: [f32; 2],
        scale: f32,
        dark_override: Option<bool>,
        now_ns: u64,
    ) -> BuiltScene {
        let theme = self.resolved_theme(dark_override);
        self.build_scene_inner(viewport, scale, theme, now_ns, None)
    }

    pub fn build_scene_with_theme(
        &mut self,
        viewport: [f32; 2],
        scale: f32,
        theme: CapyTheme,
        now_ns: u64,
    ) -> BuiltScene {
        self.build_scene_inner(viewport, scale, theme, now_ns, None)
    }

    pub fn build_scene_with_inventory(
        &mut self,
        viewport: [f32; 2],
        scale: f32,
        dark_override: Option<bool>,
        now_ns: u64,
    ) -> (BuiltScene, WorkspaceInventory) {
        let theme = self.resolved_theme(dark_override);
        let mut inventory = WorkspaceInventory::new(viewport, scale, [0.0; 4]);
        let built = self.build_scene_inner(viewport, scale, theme, now_ns, Some(&mut inventory));
        (built, inventory)
    }

    fn build_scene_inner(
        &mut self,
        viewport: [f32; 2],
        scale: f32,
        theme: CapyTheme,
        now_ns: u64,
        mut inventory: Option<&mut WorkspaceInventory>,
    ) -> BuiltScene {
        let (viewport, scale) = ([viewport[0].max(1.0), viewport[1].max(1.0)], scale.max(0.5));
        self.state.last_viewport = viewport;
        self.state.last_scale = scale;

        let chrome = self.state.window_chrome.chrome();
        let window_control_states = self.window_control_states();
        let mut assembly = SceneAssembly::new(
            self.state.allocator.build_tree(),
            viewport,
            scale,
            chrome.outer_corner_radius,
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

        let scene_keys = if let Some(snap) = snapshot.as_ref() {
            header_geom = Some(resolve_header_geometry_with_chrome(
                snap,
                viewport[0],
                chrome,
                &theme.metrics,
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
                open_drawers
                    .iter()
                    .copied()
                    .find(|&id| allocator.lookup(&PropertyTarget::Drawer(id)) == Some(tx))
                    .map(GlassSurfaceId::Drawer)
            }) {
                self.state.generations.bump_glass();
                motion_settled = true;
            }

            for group in &resolved.groups {
                self.state.panels.ensure_panel(group.active);
                let prev = self
                    .state
                    .resolved
                    .as_ref()
                    .and_then(|r| r.groups.iter().find(|g| g.id == group.id));
                self.state.group_gens.advance_if(group.id, prev != Some(group));
            }
            for drawer in all_drawers(snap) {
                for &panel in drawer.columns.iter().flatten() {
                    self.state.panels.ensure_panel(panel);
                }
            }

            let keys = scene_component_keys(&self.state, snap, &resolved);
            panel_input = PanelRenderInput { optimistic_sdr: self.state.panels.optimistic_sdr() };
            resolved_owned = Some(resolved);
            keys
        } else {
            static_component_keys(&self.state.panels)
        };

        self.components.sync_order(&scene_keys, CapyComponent::from_key);
        self.state.parts.sync_mounts(self.components.mounts(), &scene_keys);
        if self.state.popups.is_opener_stale(self.components.mounts()) {
            close_menu_in(&mut self.components, &mut self.state);
        }

        let effective_layout = snapshot
            .as_deref()
            .map(|s| optimistic_layout_owned.as_ref().unwrap_or(&s.layout.workspace.layout));
        let want_inventory = inventory.is_some();
        let show_scrollbars = self.state.show_scrollbars();
        let mut splice = assembly.splice_target();
        let frame = BuildFrameCtx {
            snapshot: snapshot.as_deref(),
            effective_layout,
            resolved: resolved_owned.as_ref(),
            header_geometry: header_geom.as_ref(),
            theme,
            colors_fp,
            dark,
            chrome,
            window_control_states,
            zen_effect,
            panel_input,
            viewport,
            scale,
            want_inventory,
            show_scrollbars,
        };
        let ctx = CapyCtx::build(&self.state, frame);
        let damage = &mut self.damage;
        self.components.build_scene_with(&ctx, viewport, scale, &mut splice, |comp, subtree, translation| {
            if let Some(tx) = subtree.root_transform {
                let target = match comp {
                    CapyComponent::CollapsedColumn(id) => Some(PropertyTarget::CollapsedColumn(*id)),
                    CapyComponent::Group(g) => Some(PropertyTarget::Group(g.id)),
                    CapyComponent::Drawer(d) => {
                        if let Some(group) =
                            snapshot.as_deref().and_then(|s| drawer_column_group(s, d.id))
                        {
                            property_nodes.insert_transform(PropertyTarget::Group(group), tx);
                        }
                        Some(PropertyTarget::Drawer(d.id))
                    }
                    CapyComponent::Bubble(id) => Some(PropertyTarget::Bubble(*id)),
                    _ => None,
                };
                if let Some(target) = target {
                    property_nodes.insert_transform(target, tx);
                }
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
                comp.key(),
                subtree,
                translation,
                &CAPY_METRICS.elevation,
                CAPY_METRICS.dirty_expand_pad,
            );
        });

        extract_scene_bindings(&assembly.hits, &self.state.parts, &mut property_nodes);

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
                    key,
                    binding.scroll_id,
                    binding.transform_id,
                    binding.max_scroll_y,
                );
            }
            self.state.header_geometry = header_geom;
            self.state.resolved = resolved_owned;
        }
        self.state.property_nodes = property_nodes.clone();

        let force_full = snapshot_missing || std::mem::take(&mut self.state.pending_full_redraw);
        let surface_hash = hash_key((
            viewport.map(f32::to_bits),
            scale.to_bits(),
            dark,
            colors_fp,
            chrome,
            zen_opacity.to_bits(),
        ));
        let (scene, hits, still_backdrops) = assembly.finalize(
            viewport,
            chrome.outer_corner_radius,
            surface_hash,
            force_full,
            now_ns,
            &mut self.damage,
            &self.state.motion,
        );
        self.state.hits = hits;

        BuiltScene {
            scene,
            still_backdrops,
            need_full_cache: self.state.glass.need_full_cache() || self.state.motion.is_active(),
            need_subsurface_sync: self.state.glass.need_embedded_sync(self.state.canvas_camera_moving),
            motion: self.state.motion.clone(),
            zen_effect,
            requested_thumbnails,
            navigator_overviews,
            property_nodes,
            a11y_changed: motion_settled,
        }
    }

    #[cfg(test)]
    pub(crate) fn parts(&self) -> &ScenePartTables {
        &self.state.parts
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
    pub(crate) fn drawer_revision(&self, id: DrawerId) -> Option<u64> {
        self.components.revision(&ComponentKey::Drawer(id))
    }

    #[cfg(test)]
    pub(crate) fn group_revisions(&self) -> std::collections::HashMap<u32, u64> {
        self.components
            .iter()
            .filter_map(|c| match c.key() {
                ComponentKey::Group(id) => {
                    self.components.revision(&ComponentKey::Group(id)).map(|r| (id, r))
                }
                _ => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn bubble_revision(&self, id: u32) -> Option<u64> {
        self.components.revision(&ComponentKey::Bubble(id))
    }
}

fn open_app_menu_in(
    components: &mut Components<CapyComponent>,
    state: &mut HostState,
    menu: ApplicationMenu,
    anchor: Rect,
    input_ns: u64,
    opener: Option<(MountId, Option<NodeId>)>,
) -> bool {
    let Some(snap) = state.snapshot.clone() else { return false };
    let Some(model) = snap
        .application_menu(menu)
        .or_else(|| snap.application_menu(ApplicationMenu::File))
        .or_else(|| snap.application_menu(ApplicationMenu::Primary))
    else {
        return false;
    };
    let style =
        CapyTheme::dark_default().menu_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE);
    if open_menu_popup(
        components,
        state,
        AppPopupKey::Application(menu),
        model.title.clone(),
        menu_sections(model),
        anchor,
        &style,
        input_ns,
        opener,
        empty_event_ctx,
    ) {
        state.generations.bump_glass();
    }
    true
}

fn open_blend_menu_in(
    components: &mut Components<CapyComponent>,
    state: &mut HostState,
    layer_id: u64,
    anchor: Rect,
    input_ns: u64,
    opener: Option<(MountId, Option<NodeId>)>,
) -> bool {
    let Some(snap) = state.snapshot.clone() else { return false };
    let Some(model) = snap.document.layer_tools.blend_menu.as_ref() else { return false };
    let original_action = selected_menu_action(model);
    let style =
        CapyTheme::dark_default().menu_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE);
    if open_menu_popup(
        components,
        state,
        AppPopupKey::LayerBlend { layer_id, original_action },
        model.title.clone(),
        menu_sections(model),
        anchor,
        &style,
        input_ns,
        opener,
        empty_event_ctx,
    ) {
        state.generations.bump_glass();
    }
    true
}

fn close_menu_in(components: &mut Components<CapyComponent>, state: &mut HostState) -> bool {
    let (closed, glass_changed) = close_menu_popup(components, state, empty_event_ctx);
    if glass_changed {
        state.generations.bump_glass();
    }
    closed
}

fn static_component_keys(panels: &PanelRegistry) -> Vec<ComponentKey> {
    let mut keys = vec![
        ComponentKey::Header,
        ComponentKey::Workspace,
        ComponentKey::Canvas,
        ComponentKey::Popups,
    ];
    keys.extend(panels.registered_panels().iter().copied().map(ComponentKey::Panel));
    keys
}

fn scene_component_keys(
    state: &HostState,
    snapshot: &UiSnapshot,
    resolved: &ResolvedLayout,
) -> Vec<ComponentKey> {
    let mut keys = vec![ComponentKey::Header, ComponentKey::Bridges];
    keys.extend(resolved.collapsed.iter().map(|c| ComponentKey::CollapsedColumn(c.id)));
    let drag_pres = snapshot.workspace_update.drag.as_ref();
    keys.extend(
        state
            .workspace
            .ordered_group_ids(resolved, drag_pres)
            .into_iter()
            .map(ComponentKey::Group),
    );
    keys.push(ComponentKey::Workspace);
    keys.push(ComponentKey::DropHint);
    let drawers = all_drawers(snapshot);
    keys.extend(drawers.clone().map(|d| ComponentKey::Drawer(DrawerId::from_anchor(d.anchor))));
    keys.extend(snapshot.bubbles.iter().map(|b| ComponentKey::Bubble(b.view.id)));
    keys.push(ComponentKey::Canvas);
    keys.push(ComponentKey::Popups);
    keys.extend(state.panels.registered_panels().iter().copied().map(ComponentKey::Panel));
    keys.extend(
        resolved
            .groups
            .iter()
            .map(|g| g.active)
            .chain(drawers.flat_map(|d| d.columns.iter().flatten().copied()))
            .filter(|p| matches!(p, Panel::CustomToolbar(_)))
            .map(ComponentKey::Panel),
    );
    keys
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
