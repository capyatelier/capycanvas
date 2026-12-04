use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use accesskit::{ActionRequest, NodeId, TreeUpdate};
use ctk::text_edit::{
    KEYSYM_ESCAPE, KEYSYM_ISO_LEFT_TAB, KEYSYM_KP_ENTER, KEYSYM_RETURN, KEYSYM_SPACE, KEYSYM_TAB,
};
use ctk::{
    AnimTarget, ComponentInput, Components, CompositorMotionState, Effect, ImeCursorState, ImeEvent,
    InlineTextEditor, Interaction, KeyModifiers, KeyPress, KeyedGenerations, LocalHit, MouseButton,
    PodDamageTracker, PointerEvent, PointerPhase, PointerSource, RoutedHit, ScrollAreaKey,
    ScrollHitOffset, ScrollInput, SearchDialogState, SecondaryClickEvent, StableTransformPool,
    StillBackdropRect, SurfaceTone, ToastCatalog, TooltipCatalog, WindowChromeState, WindowCommand,
    WindowControlLabels, WindowOutcome, WindowShell, build_popup_scene,
    dispatch_accessibility_action, dispatch_component_input, dispatch_leave,
    dispatch_pointer_event, dispatch_secondary_click, dispatch_timers, live_scroll_hit_offsets,
    popup_pointer_click, toast_banner_rect,
};
pub use ctk::{DirectGestureBinding, DirectScrollTarget};
use ctk_scene::{CursorIcon, EffectId, Rect, SceneTransaction, TransformId};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, CloseDecision, CommandId, ContactPhase, CustomizationAction, DockLayout,
    HeaderGeometry, Localizer, Panel, PanelVectorCache, Platform, PointerButton, ResolvedLayout,
    Theme, UiAction, UiLanguage, UiSnapshot, pending_close_confirm,
};
use layer_ui_kit::metrics::overlay as om;
use layer_ui_kit::{CAPY_METRICS, CapyClass, CapyTheme, CapyToast, default_platform};

use crate::SliderId;
use crate::a11y;
use crate::bubbles::BubblesController;
use crate::glass::{GlassOwnership, GlassSurfaceId};
use crate::header::{HeaderPart, window_control_labels, window_control_probes};
use crate::hit::{ComponentKey, DrawerId, SceneHits, TargetQuery};
use crate::inventory::WorkspaceInventory;
use crate::overlays::{OverlayPart, close_menu_in, open_app_menu_in, open_blend_menu_in};
use crate::panel_ctx::{PanelRenderInput, scroll_keys};
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::panels::{
    AppIntent, PanelEvent, PanelEventCtx, PanelHostEvent, PanelModule, PanelPart, PanelRegistry,
};
use crate::popup::{AppPopupKey, AppPopupModel};
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes};
use crate::retained::StateGenerations;
use crate::scene::{self, CapyComponent};
use crate::targets::{
    ScenePartTables, find_blend_button, hit_probe, hit_test_scroll, target_rect, tooltip_for,
};
use crate::workspace::WorkspaceController;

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
    pub actions: Vec<UiAction>,
    pub effects: Vec<Effect>,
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
        let probes = window_control_probes();
        Self {
            shell: WindowShell::new(ComponentKey::Header, ComponentKey::Popups, probes),
            parts: ScenePartTables::new(), snapshot: None, platform, resolved: None, header_geometry: None,
            panels: PanelRegistry::new(), workspace: WorkspaceController::new(), open_drawers: Vec::new(),
            bubbles: BubblesController::new(), panel_vectors: PanelVectorCache::default(),
            allocator: StableTransformPool::new(), property_nodes: ScenePropertyNodes::default(),
            generations: StateGenerations::new(), group_gens: KeyedGenerations::new(),
            panel_config_gens: KeyedGenerations::new(), last_zen_mode: false, zen_effect_id: EffectId::ROOT,
            canvas_camera_moving: false, workspace_close_recovery_open: false,
            command_search: SearchDialogState::default(),
        }
    }

    pub(crate) fn show_scrollbars(&self) -> bool {
        !matches!(self.platform, Platform::Ios | Platform::Android)
    }
    pub(crate) fn localizer(&self) -> Arc<Localizer> {
        self.snapshot.as_deref().map(|s| s.settings.localization.clone())
            .unwrap_or_else(|| Localizer::shared(UiLanguage::English))
    }
    pub(crate) fn window_control_labels(&self) -> WindowControlLabels<Arc<str>> {
        window_control_labels(&self.localizer())
    }
    pub(crate) fn pending_close_confirm(&self) -> Option<(u32, &str)> {
        pending_close_confirm(&self.snapshot.as_ref()?.host.requests)
    }
    pub(crate) fn find_header_rect(&self, pred: impl Fn(&HeaderPart) -> bool) -> Option<Rect> {
        self.hits.iter().find_map(|(r, h)| self.parts.resolve_header(*h).filter(|p| pred(p)).map(|_| *r))
    }
    pub(crate) fn canvas_view_info_rect(&self) -> Rect {
        let (vp, w, h) = (self.last_viewport, om::CAMERA_BADGE_WIDTH, om::CAMERA_BADGE_HEIGHT);
        if let Some(s) = self.resolved.as_ref().map(|r| r.status)
            && s.width >= om::CAMERA_BADGE_STATUS_MIN_WIDTH
            && s.height >= om::CAMERA_BADGE_STATUS_MIN_HEIGHT
        {
            let (bw, bh) = (w.min(s.width), h.min(s.height));
            return Rect::new(
                (s.x + s.width - bw - om::CAMERA_BADGE_STATUS_INSET_X).max(s.x),
                (s.y + s.height - bh - om::CAMERA_BADGE_STATUS_INSET_Y).max(s.y),
                bw, bh,
            );
        }
        let i = om::CAMERA_BADGE_VIEWPORT_INSET;
        Rect::new((vp[0] - w - i).max(0.0), (vp[1] - h - i).max(0.0), w.min(vp[0]), h.min(vp[1]))
    }
    pub(crate) fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        let max_y = self.property_nodes.scroll(key).map(|b| b.max_scroll_y);
        self.panels.sync_scroll_offset(key, offset_y, max_y)
    }
    pub(crate) fn scroll_layer_into_view(&mut self, layer_id: u64) -> bool {
        let idx = self.snapshot.as_ref()
            .and_then(|s| s.document.layers.iter().position(|l| l.id == layer_id));
        let Some(idx) = idx else { return false };
        self.sync_scroll_offset(scroll_keys::LAYERS, idx as f32 * CAPY_METRICS.layer_row_stride())
    }
    pub(crate) fn set_inline_rename_text(&mut self, text: &str) {
        self.panels.layers.set_inline_rename_text(text);
    }
    pub(crate) fn target_rect(&self, target: TargetQuery) -> Option<Rect> { target_rect(self, target) }
    pub(crate) fn with_panel<R>(
        &mut self, panel: Panel, scroll_offsets: &[ScrollHitOffset],
        f: impl FnOnce(&mut dyn PanelModule, &mut PanelEventCtx<'_>) -> R,
    ) -> R {
        let mut ctx = PanelEventCtx {
            snapshot: self.snapshot.as_deref(), hits: &self.shell.hits, parts: &self.parts,
            scroll_offsets, property_nodes: &self.property_nodes, scale: self.shell.last_scale,
            next_action_seq: &mut self.shell.next_action_seq,
        };
        f(self.panels.get_mut(panel), &mut ctx)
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
    pub(crate) fn build(state: &'a HostState, frame: BuildFrameCtx<'a>) -> Self {
        Self { state, frame: Some(frame), loc: None }
    }
    fn a11y_read(state: &'a HostState) -> Self { Self { state, frame: None, loc: Some(state.localizer()) } }
    pub(crate) fn state(&self) -> &HostState { self.state }
    pub(crate) fn frame(&self) -> &BuildFrameCtx<'_> { self.frame.as_ref().expect("build frame context") }
    pub(crate) fn loc(&self) -> &Localizer { self.loc.as_deref().expect("a11y localizer") }
}

pub(crate) struct CapyEventCtx<'a> {
    state: &'a mut HostState,
    scroll_offsets: &'a [ScrollHitOffset],
    now_ns: u64,
}

impl<'a> CapyEventCtx<'a> {
    pub(crate) fn new(
        state: &'a mut HostState, scroll_offsets: &'a [ScrollHitOffset], now_ns: u64,
    ) -> Self {
        Self { state, scroll_offsets, now_ns }
    }
    pub(crate) fn state(&self) -> &HostState { self.state }
    pub(crate) fn state_mut(&mut self) -> &mut HostState { self.state }
    pub(crate) fn now_ns(&self) -> u64 { self.now_ns }
    pub(crate) fn with_panel<R>(
        &mut self, panel: Panel, f: impl FnOnce(&mut dyn PanelModule, &mut PanelEventCtx<'_>) -> R,
    ) -> R {
        self.state.with_panel(panel, self.scroll_offsets, f)
    }
}

pub(crate) fn empty_event_ctx(state: &mut HostState) -> CapyEventCtx<'_> {
    CapyEventCtx::new(state, &[], 0)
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
        let mut state = HostState::with_platform(platform);
        let mut components = Components::new();
        let keys = scene::static_component_keys(&state.panels);
        components.sync_order(&keys, CapyComponent::from_key);
        state.parts.sync_mounts(components.mounts(), &keys);
        Self { state, components, damage: PodDamageTracker::new() }
    }

    pub fn set_accessibility_active(&mut self, active: bool) -> bool {
        self.components.set_accessibility_active(active)
    }
    pub fn focused_a11y_node(&self) -> Option<NodeId> { self.components.focused_node() }
    pub fn set_focused_a11y_node(&mut self, node: Option<NodeId>) { self.components.set_focus(node); }
    pub fn set_focused_a11y_node_keyboard(&mut self, node: Option<NodeId>) {
        self.components.set_focus_with_modality(node, true);
    }
    pub fn desired_cursor(&self) -> CursorIcon { self.state.desired_cursor() }
    pub fn set_canvas_cursor_hint(&mut self, cursor: CursorIcon) -> bool {
        self.state.set_canvas_cursor_hint(cursor)
    }
    pub fn next_timer_ns(&self) -> Option<u64> { self.state.next_timer_ns(&self.components) }
    pub fn last_hover_source(&self) -> Option<PointerSource> { self.state.last_hover_source() }
    pub fn last_hover_modifiers(&self) -> KeyModifiers { self.state.last_hover_modifiers() }
    pub fn command_search_query(&self) -> &str { &self.state.command_search.query }
    pub fn set_command_search_query(&mut self, query: String) { self.state.command_search.query = query; }
    pub fn scroll_layer_into_view(&mut self, id: u64) -> bool { self.state.scroll_layer_into_view(id) }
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
    pub fn transform(&self, k: &PropertyTarget) -> Option<TransformId> {
        self.state.property_nodes.transform(k)
    }
    pub fn last_viewport(&self) -> [f32; 2] { self.state.last_viewport }
    pub fn hits(&self) -> &SceneHits { &self.state.hits }
    pub fn hit_probe(&self, pts: &[[f32; 2]]) -> Vec<Option<String>> {
        hit_probe(&self.state, pts, &self.live_scroll_hit_offsets())
    }
    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> {
        self.state.panels.optimistic_slider(id)
    }
    pub fn active_menu_popup(&self) -> Option<&AppPopupModel> { self.state.popups.top_menu() }
    pub fn active_tooltip_popup(&self) -> Option<&AppPopupModel> { self.state.popups.tooltip() }
    pub fn popup_content_rev(&self, dark: Option<bool>) -> u64 {
        let hover = self.hovered_popup_item().map_or(u64::MAX, |i| i as u64);
        let colors = self.resolved_theme(dark).colors_fingerprint();
        ctk::hash_key((self.state.popups.content_rev(), hover, colors))
    }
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
    pub fn set_stamp_texture(&mut self, id: u32, tex: Option<u64>) -> bool {
        self.state.bubbles.set_stamp_texture(id, tex)
    }
    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 { self.state.panels.scroll_offset(key) }
    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        self.state.sync_scroll_offset(key, offset_y)
    }
    pub fn ime_state(&mut self) -> ImeCursorState { self.state.panels.ime_state() }
    pub fn target_rect(&self, target: TargetQuery) -> Option<Rect> { self.state.target_rect(target) }
    pub fn set_reduced_motion(&mut self, reduced: bool) { self.state.motion.set_reduced_motion(reduced); }
    pub fn close_tooltip_popup(&mut self) -> bool { self.state.popups.close_tooltip() }
    pub fn focus_canvas(&mut self) -> bool { self.components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID)) }
    pub fn set_window_chrome(&mut self, chrome: WindowChromeState) -> bool {
        self.state.set_window_chrome(&mut self.components, chrome)
    }
    pub fn dismiss_top_popup(&mut self) -> bool { self.state.dismiss_top_popup(&mut self.components) }
    pub fn dismiss_all_popups(&mut self) -> bool { self.state.dismiss_all_popups(&mut self.components) }
    pub fn close_menu_popup(&mut self) -> bool {
        let mut out = WindowOutcome::default();
        close_menu_in(&mut self.components, &mut self.state, 0, &mut out)
    }
    pub fn set_proof_texture_ready(&mut self, ready: bool) -> bool {
        self.state.panels.send_host_event(Panel::Proof, PanelHostEvent::SetProofTextureReady(ready))
    }
    pub fn set_layer_thumbnail(&mut self, id: u64, mask: bool, rev: u64, tex: u64) -> bool {
        let ev = PanelHostEvent::SetThumbnail { layer_id: id, mask, revision: rev, texture_id: tex };
        self.state.panels.send_host_event(Panel::Layers, ev)
    }
    pub fn set_canvas_camera_moving(&mut self, moving: bool) -> bool {
        std::mem::replace(&mut self.state.canvas_camera_moving, moving) != moving
    }
    pub fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        let changed = self.state.glass.ack_chrome_presented(rev);
        if changed { self.state.generations.bump_glass(); }
        changed
    }
    pub fn on_compositor_settled(&mut self, _now_ns: u64) -> bool {
        let motion = self.state.motion.clear_active();
        let glass = !self.has_active_drag() && self.state.settle_moving_glass();
        if glass { self.state.generations.bump_glass(); }
        glass || motion
    }
    pub fn set_workspace_close_recovery(&mut self, open: bool) -> bool {
        let changed = std::mem::replace(&mut self.state.workspace_close_recovery_open, open) != open;
        if changed { self.state.pending_full_redraw = true; }
        changed
    }
    pub fn set_platform(&mut self, platform: Platform) {
        if self.state.platform != platform {
            self.state.platform = platform;
            self.state.generations.bump_theme_and_header();
        }
    }
    pub fn has_animating_drawers(&self) -> bool {
        self.state.open_drawers.iter().any(|&id| {
            self.state.allocator.lookup(&PropertyTarget::Drawer(id))
                .is_some_and(|tx| self.state.motion.has_active_target(AnimTarget::Transform(tx)))
        })
    }
    pub fn tick_timers(&mut self, now_ns: u64) -> UiEventOutcome {
        let style = self.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        let win = dispatch_timers(&mut self.components, &mut self.state, now_ns, &style, |s| {
            CapyEventCtx::new(s, &[], now_ns)
        });
        self.finish_outcome(win, now_ns)
    }
    pub fn control_takes_key(&self, key: &KeyPress) -> bool {
        self.components.focus().control_takes_key(key)
            || self.state.panels.has_ime_preedit()
            || self.state.popups.top_menu().is_some()
            || self.is_renaming_layer()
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
    pub fn has_active_drag(&self) -> bool {
        self.components.has_capture()
            || self.state.workspace.has_active_interaction()
            || self.state.bubbles.has_active_interaction()
            || self.state.panels.has_any_active_interaction()
    }
    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        let ws = self.state.workspace.active_direct_gesture(
            self.state.resolved.as_ref(), &self.state.property_nodes,
        );
        ws.or_else(|| self.state.bubbles.active_direct_gesture())
            .or_else(|| self.state.panels.active_direct_gesture())
    }
    fn live_scroll_hit_offsets(&self) -> Vec<ScrollHitOffset> {
        live_scroll_hit_offsets(
            &self.state.property_nodes.scrolls,
            |k| self.state.panels.built_scroll_offset(k),
            |k| self.scroll_offset(k),
        )
    }
    pub fn direct_scroll_targets(&self) -> Vec<DirectScrollTarget> {
        let parts = &self.state.parts;
        self.state.shell.direct_scroll_targets(
            &self.state.property_nodes.scrolls,
            |h| match parts.resolve_panel(*h) {
                Some((_, PanelPart::ScrollArea { key, max_scroll_y, .. })) => Some((key, max_scroll_y)),
                _ => None,
            },
            |k| self.state.panels.scroll_offset(k),
        )
    }

    pub fn set_slider_value(
        &mut self, id: &SliderId, value: f32, phase: ContactPhase, out: &mut UiEventOutcome,
    ) {
        let seq = (phase == ContactPhase::Up).then(|| self.next_action_seq());
        let upd = self.state.panels.set_slider_value(id, value, phase, seq);
        let mut win = WindowOutcome::default();
        self.state.apply_update(&mut self.components, upd, &mut win);
        win.needs_rebuild = true;
        self.merge_outcome(win, 0, out);
    }
    pub fn open_menu_popup(&mut self, menu: ApplicationMenu, anchor: Rect, input_ns: u64) -> bool {
        let mut out = WindowOutcome::default();
        open_app_menu_in(&mut self.components, &mut self.state, menu, anchor, input_ns, None, &mut out)
    }
    pub fn open_tooltip_popup(&mut self, text: String, anchor: Rect, input_ns: u64) -> bool {
        let style = self.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        !self.has_active_drag() && self.state.popups.open_tooltip(text, anchor, &style, input_ns)
    }
    pub fn build_popup_scene(&self, popup: &AppPopupModel, dark: Option<bool>, s: f32) -> SceneTransaction {
        self.build_popup_scene_with_theme(popup, &self.resolved_theme(dark), s)
    }
    pub fn build_popup_scene_with_theme(
        &self, popup: &AppPopupModel, theme: &CapyTheme, scale: f32,
    ) -> SceneTransaction {
        build_popup_scene(popup, CapyClass, CapyClass, self.hovered_popup_item(), scale, theme)
    }
    pub fn popup_pointer_motion(&mut self, pos: [f32; 2]) -> bool {
        let mount = self.state.parts.mount_for(ComponentKey::Popups);
        let mut table = self.state.parts.popups.borrow_mut();
        self.state.shell.popup_pointer_motion(&mut self.components, |index| {
            let p = OverlayPart::PopupItem { index };
            table.register_hit(mount, p.part_key(), p)
        }, pos)
    }
    fn restore_popup_opener(&mut self, opener: Option<(ctk::MountId, Option<NodeId>)>) {
        if self.state.popups.top_menu().is_none()
            && let Some((m, Some(n))) = opener && self.state.parts.is_mount_live(m)
        {
            self.components.set_focus(Some(n));
        }
    }
    pub fn popup_pointer_click(&mut self, pos: [f32; 2]) -> UiEventOutcome {
        let opener = self.state.popups.opener();
        let win = popup_pointer_click(
            &mut self.components, &mut self.state, pos, 0, AppIntent::Ui, empty_event_ctx,
        );
        self.restore_popup_opener(opener);
        self.finish_outcome(win, 0)
    }
    pub fn activate_popup_item(&mut self, index: usize) -> UiEventOutcome {
        let opener = self.state.popups.opener();
        let win = self.state.activate_popup_item(&mut self.components, index, AppIntent::Ui);
        self.restore_popup_opener(opener);
        self.finish_outcome(win, 0)
    }

    pub fn secondary_click(&mut self, pos: [f32; 2], now_ns: u64) -> UiEventOutcome {
        self.secondary_click_with(SecondaryClickEvent {
            source: PointerSource::Mouse { button: MouseButton::Secondary },
            pos, modifiers: KeyModifiers::default(), now_ns,
        })
    }
    pub fn secondary_click_with(&mut self, event: SecondaryClickEvent) -> UiEventOutcome {
        let scrolls = self.live_scroll_hit_offsets();
        let now_ns = event.now_ns;
        let win = dispatch_secondary_click(
            &mut self.components, &mut self.state, &scrolls, event,
            |s, h| matches!(s.parts.resolve_header(*h), Some(HeaderPart::DragRegion)),
            |s, sc| CapyEventCtx::new(s, sc, now_ns),
        );
        self.finish_outcome(win, now_ns)
    }
    pub fn pointer_hover(&mut self, pos: Option<[f32; 2]>, now_ns: u64) -> UiEventOutcome {
        self.pointer_hover_with(
            pos, pos.map(|_| PointerSource::Mouse { button: MouseButton::Primary }),
            KeyModifiers::default(), now_ns,
        )
    }
    pub fn pointer_hover_with(
        &mut self, pos: Option<[f32; 2]>, source: Option<PointerSource>,
        modifiers: KeyModifiers, now_ns: u64,
    ) -> UiEventOutcome {
        let (max, loc, scrolls, drag) = (
            self.state.window_chrome.chrome().maximized, self.state.localizer(),
            self.live_scroll_hit_offsets(), self.has_active_drag(),
        );
        let (parts, snap) = (&self.state.parts, self.state.snapshot.as_deref());
        let win = self.state.shell.dispatch_hover(
            &mut self.components, drag, pos, source, modifiers, &scrolls, now_ns,
            |h| tooltip_for(parts, snap, *h, &loc, max),
        );
        self.finish_outcome(win, now_ns)
    }
    pub fn pointer_leave(&mut self, viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let win = dispatch_leave(&mut self.components, &mut self.state, viewport, now_ns, empty_event_ctx);
        self.finish_outcome(win, now_ns)
    }

    fn dispatch_input(
        &mut self, key: &ComponentKey, hit: Option<&RoutedHit<LocalHit, ComponentKey>>,
        rect: Rect, input: ComponentInput<'_>, now_ns: u64,
    ) -> WindowOutcome<AppIntent> {
        let before = self.state.epochs;
        let mut win = dispatch_component_input(
            &mut self.components, &mut self.state, key, hit, rect, input,
            |s| CapyEventCtx::new(s, &[], now_ns),
        );
        if self.state.epochs.popup != before.popup {
            (win.popup_changed, win.a11y_changed, win.cursor_changed) = (true, true, true);
        }
        if self.state.epochs.a11y != before.a11y { win.a11y_changed = true; }
        win
    }

    pub fn key_event(&mut self, key: &KeyPress, now_ns: u64) -> UiEventOutcome {
        let has_preedit = self.state.panels.has_ime_preedit();
        self.components.focus_mut().set_ime_composing(has_preedit);
        if has_preedit || self.is_renaming_layer() {
            let before = self.state.panels.state_revision(Panel::Layers);
            let k = ComponentKey::Panel(Panel::Layers);
            let mut win = self.dispatch_input(&k, None, Rect::ZERO, ComponentInput::Key(key), now_ns);
            if self.state.panels.state_revision(Panel::Layers) != before {
                (win.needs_rebuild, win.ime_changed, win.a11y_changed) = (true, true, true);
            }
            if win.consumed { return self.finish_outcome(win, now_ns); }
        }
        let had_menu = self.state.popups.top_menu().is_some();
        let popups =
            self.dispatch_input(&ComponentKey::Popups, None, Rect::ZERO, ComponentInput::Key(key), now_ns);
        if popups.consumed {
            if had_menu && self.state.popups.top_menu().is_none() {
                self.components.clear_hover_for(&ComponentKey::Popups);
                self.state.set_hovered_cursor(None);
            }
            let mut out = self.finish_outcome(popups, now_ns);
            if !out.actions.is_empty()
                || out.close_confirm_response.is_some()
                || out.workspace_close_recovery.is_some()
            {
                (out.needs_rebuild, out.a11y_changed) = (true, true);
            }
            return out;
        }
        let action_out = |action| UiEventOutcome {
            actions: vec![action], consumed: true, needs_rebuild: true, a11y_changed: true,
            ..Default::default()
        };
        if key.keysym == KEYSYM_ESCAPE
            && self.state.snapshot.as_ref().is_some_and(|s| s.customization.drawer.is_some())
        {
            return action_out(UiAction::Customize { action: CustomizationAction::CloseExpanded });
        }
        let plain = !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo;
        if plain && matches!(key.keysym, KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB) {
            let back = key.modifiers.shift || key.keysym == KEYSYM_ISO_LEFT_TAB;
            if self.components.focus_mut().traverse(back).is_some() {
                return UiEventOutcome {
                    consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                };
            }
        }
        if plain && matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE)
            && self.components.focused_node() == Some(a11y::LAYER_BLEND_NODE_ID)
            && let Some((lid, mount, anchor)) = find_blend_button(&self.state)
        {
            let mut win = WindowOutcome::default();
            if open_blend_menu_in(
                &mut self.components, &mut self.state, lid, anchor, now_ns,
                Some((mount, Some(a11y::LAYER_BLEND_NODE_ID))), &mut win,
            ) {
                win.consumed = true;
                return self.finish_outcome(win, now_ns);
            }
        }
        if !self.is_renaming_layer() && key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo
            && ((!key.modifiers.shift && matches!(key.keysym, 0x6b | 0x4b))
                || (key.modifiers.shift && matches!(key.keysym, 0x70 | 0x50)))
        {
            self.components.set_focus(Some(a11y::COMMAND_SEARCH_NODE_ID));
            return action_out(UiAction::Invoke { command: CommandId::SearchCommands });
        }
        UiEventOutcome::default()
    }

    pub fn ime_event(&mut self, ime: &ImeEvent, now_ns: u64) -> UiEventOutcome {
        let before = self.state.panels.state_revision(Panel::Layers);
        let k = ComponentKey::Panel(Panel::Layers);
        let mut win = self.dispatch_input(&k, None, Rect::ZERO, ComponentInput::Ime(ime), now_ns);
        self.components.focus_mut().set_ime_composing(self.state.panels.has_ime_preedit());
        if self.state.panels.state_revision(Panel::Layers) != before {
            (win.needs_rebuild, win.ime_changed, win.a11y_changed) = (true, true, true);
        }
        self.finish_outcome(win, now_ns)
    }

    pub fn build_accessibility_tree(&self) -> TreeUpdate {
        let (tree, root) = a11y::new_tree_builder(&self.state);
        self.components.build_accessibility(&CapyCtx::a11y_read(&self.state), tree, root)
    }

    pub fn apply_accessibility_action(&mut self, req: ActionRequest, now_ns: u64) -> UiEventOutcome {
        let (before_ep, before_rev) = (self.state.epochs, self.state.panels.state_revision(Panel::Layers));
        let mut win = dispatch_accessibility_action(
            &mut self.components, &mut self.state, &req, empty_event_ctx,
        );
        let layers_changed = self.state.panels.state_revision(Panel::Layers) != before_rev;
        if self.state.epochs.popup != before_ep.popup {
            (win.popup_changed, win.cursor_changed) = (true, true);
        }
        if self.state.epochs.a11y != before_ep.a11y || self.state.epochs.popup != before_ep.popup
            || !win.intents.is_empty() || layers_changed
        {
            win.a11y_changed = true;
        }
        let focus_rebuilds = win.focus.is_some_and(|n| {
            self.components.a11y_owner_of(n).is_some_and(|o| self.components.owner_uses_interaction(&o))
        });
        if !win.intents.is_empty() || !win.effects.is_empty() || layers_changed || focus_rebuilds {
            win.needs_rebuild = true;
        }
        self.finish_outcome(win, now_ns)
    }

    pub fn scroll_event(&mut self, pos: [f32; 2], delta: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let Some((owner @ ComponentKey::Panel(panel), key, _, _, _, rect)) =
            hit_test_scroll(&self.state.hits, &self.state.parts, pos)
        else { return UiEventOutcome::default() };
        let probe = LocalHit::probe(
            self.state.parts.mount_for(owner),
            PanelPart::ScrollArea { key, tx: TransformId::ROOT, max_scroll_y: 0.0 }.part_key(),
        );
        let (routed, scroll) = (RoutedHit { owner, target: probe }, ScrollInput::new(pos, delta, now_ns));
        let before = self.state.panels.state_revision(panel);
        let mut win =
            self.dispatch_input(&owner, Some(&routed), rect, ComponentInput::Scroll(&scroll), now_ns);
        if self.state.panels.state_revision(panel) != before { win.needs_rebuild = true; }
        self.finish_outcome(win, now_ns)
    }

    pub fn update_snapshot(&mut self, next: Arc<UiSnapshot>, now_ns: u64) -> bool {
        scene::update_snapshot(&mut self.state, &mut self.components, next, now_ns)
    }

    pub fn pointer_event(
        &mut self, phase: ContactPhase, btn: PointerButton, pos: [f32; 2], vp: [f32; 2], now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer(PointerEvent::mouse(map_button(btn), map_phase(phase), pos, vp, now_ns))
    }
    pub fn touch_event(
        &mut self, id: u64, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer(PointerEvent::touch(id, map_phase(phase), pos, vp, now_ns))
    }
    pub fn pen_event(
        &mut self, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now_ns: u64,
    ) -> UiEventOutcome {
        self.pen_event_with_tool(0, phase, pos, vp, now_ns)
    }
    pub fn pen_event_with_tool(
        &mut self, tool_id: u64, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer(PointerEvent::pen(tool_id, map_phase(phase), pos, vp, now_ns))
    }

    pub fn dispatch_pointer(&mut self, event: PointerEvent) -> UiEventOutcome {
        let (now_ns, scrolls) = (event.now_ns, self.live_scroll_hit_offsets());
        let before_rev = self.state.panels.state_revision(Panel::Layers);
        let before_glass = self.state.generations.glass();
        let mut win = dispatch_pointer_event(
            &mut self.components, &mut self.state, &scrolls, event,
            |components, state, ev, hit, out| {
                if let Some(prev) = state.popups.open_menu_key().cloned() {
                    close_menu_in(components, state, ev.now_ns, out);
                    (out.popup_changed, out.a11y_changed, out.cursor_changed, out.consumed) =
                        (true, true, true, true);
                    if let Some((routed, r)) = hit {
                        if let Some(HeaderPart::MenuButton(menu)) =
                            state.parts.resolve_header(routed.target)
                            && prev != AppPopupKey::Application(menu)
                        {
                            let m = state.parts.mount_for(ComponentKey::Header);
                            open_app_menu_in(components, state, menu, *r, ev.now_ns, Some((m, None)), out);
                        } else if let Some((_, PanelPart::LayerBlendButton { layer_id, container_mount })) =
                            state.parts.resolve_panel(routed.target)
                            && !matches!(prev, AppPopupKey::LayerBlend { layer_id: p, .. } if p == layer_id)
                        {
                            let opener = Some((container_mount, Some(a11y::LAYER_BLEND_NODE_ID)));
                            open_blend_menu_in(components, state, layer_id, *r, ev.now_ns, opener, out);
                        }
                    }
                    return true;
                }
                let hit_hdr = hit.as_ref().and_then(|(r, _)| state.parts.resolve_header(r.target));
                if !matches!(hit_hdr, Some(HeaderPart::DragRegion)) {
                    state.window_chrome.clear_drag_click();
                }
                let clicked_rename = hit.as_ref().is_some_and(|(r, _)| {
                    matches!(
                        state.parts.resolve_panel(r.target),
                        Some((_, PanelPart::LayerRenameInput { .. }))
                    )
                });
                let focused_panel = components.focused_owner()
                    .and_then(|k| match k { ComponentKey::Panel(p) => Some(p), _ => None })
                    .or_else(|| {
                        (components.focused_node() == Some(a11y::LAYER_RENAME_NODE_ID)
                            || state.panels.inline_rename_editor().is_some())
                        .then_some(Panel::Layers)
                    });
                if let Some(panel) = focused_panel && !clicked_rename {
                    let upd = state.panels.get_mut(panel).event(PanelEvent::FocusLost);
                    if upd.consumed {
                        (out.needs_rebuild, out.ime_changed, out.a11y_changed) = (true, true, true);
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
        if self.state.panels.state_revision(Panel::Layers) != before_rev {
            (win.needs_rebuild, win.ime_changed, win.a11y_changed) = (true, true, true);
        }
        if self.state.generations.glass() != before_glass { win.glass_changed = true; }
        if !win.intents.is_empty() || !win.effects.is_empty() { win.needs_rebuild = true; }
        self.finish_outcome(win, now_ns)
    }

    fn finish_outcome(&mut self, win: WindowOutcome<AppIntent>, now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        self.merge_outcome(win, now_ns, &mut out);
        out
    }

    fn merge_outcome(&mut self, win: WindowOutcome<AppIntent>, now_ns: u64, out: &mut UiEventOutcome) {
        let (mut app_menu, mut blend_menu, mut close_popup) = (None, None, None);
        for intent in win.intents {
            match intent {
                AppIntent::Ui(a) => out.actions.push(a),
                AppIntent::Proof(a) => out.proof_actions.push(a),
                AppIntent::Window(c) => out.window_command = Some(c),
                AppIntent::SelectDrawingTab(id) => out.select_drawing_tab = Some(id),
                AppIntent::CloseConfirm(id, d) => out.close_confirm_response = Some((id, d)),
                AppIntent::WorkspaceCloseRecovery(d) => out.workspace_close_recovery = Some(d),
                AppIntent::OpenAppMenu { menu, anchor, opener } => {
                    app_menu = Some((menu, anchor, opener));
                }
                AppIntent::OpenLayerBlendMenu { layer_id, anchor, opener } => {
                    blend_menu = Some((layer_id, anchor, opener));
                }
                AppIntent::CloseActivePopup { restore } => close_popup = Some(restore),
            }
        }
        out.effects.extend(win.effects);
        if win.glass_changed { self.state.generations.bump_glass(); out.glass_changed = true; }
        if let Some(cmd) = win.window_command { out.window_command.get_or_insert(cmd); }
        out.needs_rebuild |= win.needs_rebuild;
        out.popup_changed |= win.popup_changed;
        out.ime_changed |= win.ime_changed;
        out.a11y_changed |= win.a11y_changed;
        out.cursor_changed |= win.cursor_changed;
        out.consumed |= win.consumed;
        if let Some(restore) = close_popup {
            let (active, opener) =
                (self.state.popups.open_menu_key().cloned(), self.state.popups.opener());
            let mut close_win = WindowOutcome::default();
            if close_menu_in(&mut self.components, &mut self.state, now_ns, &mut close_win) {
                (out.popup_changed, out.a11y_changed, out.cursor_changed) = (true, true, true);
            }
            if !close_win.intents.is_empty() || !close_win.effects.is_empty() || close_win.glass_changed {
                self.merge_outcome(close_win, now_ns, out);
            }
            if restore && let Some(AppPopupKey::LayerBlend { original_action: Some(orig), .. }) = active {
                out.actions.push(orig);
            }
            self.restore_popup_opener(opener);
        }
        if let Some((menu, anchor, opener)) = app_menu {
            let mut open_win = WindowOutcome::default();
            if open_app_menu_in(
                &mut self.components, &mut self.state, menu, anchor, now_ns, opener, &mut open_win,
            ) {
                self.merge_outcome(open_win, now_ns, out);
            }
        }
        if let Some((lid, anchor, opener)) = blend_menu {
            let mut open_win = WindowOutcome::default();
            if open_blend_menu_in(
                &mut self.components, &mut self.state, lid, anchor, now_ns, opener, &mut open_win,
            ) {
                self.merge_outcome(open_win, now_ns, out);
            }
        }
    }

    fn resolved_theme(&self, dark_override: Option<bool>) -> CapyTheme {
        if let Some(snap) = &self.state.snapshot {
            let snap_dark = snap.settings.theme == Theme::Dark;
            let dark = dark_override.unwrap_or(snap_dark);
            if dark == snap_dark { return CapyTheme::from_palette(&snap.settings.palette, dark); }
            let t = if dark { Theme::Dark } else { Theme::Light };
            CapyTheme::for_theme(&snap.settings.settings, t, snap.settings.platform)
        } else {
            let t = if dark_override.unwrap_or(true) { Theme::Dark } else { Theme::Light };
            CapyTheme::for_theme(&layer_ui::Settings::default(), t, self.state.platform)
        }
    }

    pub fn build_scene(&mut self, vp: [f32; 2], sc: f32, dark: Option<bool>, now_ns: u64) -> BuiltScene {
        let theme = self.resolved_theme(dark);
        scene::build_scene_inner(
            &mut self.state, &mut self.components, &mut self.damage, vp, sc, theme, now_ns, None,
        )
    }
    pub fn build_scene_with_theme(
        &mut self, vp: [f32; 2], sc: f32, theme: CapyTheme, now_ns: u64,
    ) -> BuiltScene {
        scene::build_scene_inner(
            &mut self.state, &mut self.components, &mut self.damage, vp, sc, theme, now_ns, None,
        )
    }
    pub fn build_scene_with_inventory(
        &mut self, vp: [f32; 2], sc: f32, dark: Option<bool>, now_ns: u64,
    ) -> (BuiltScene, WorkspaceInventory) {
        let theme = self.resolved_theme(dark);
        let mut inv = WorkspaceInventory::new(vp, sc, [0.0; 4]);
        let built = scene::build_scene_inner(
            &mut self.state, &mut self.components, &mut self.damage, vp, sc, theme, now_ns, Some(&mut inv),
        );
        (built, inv)
    }

    #[cfg(test)]
    pub(crate) fn parts(&self) -> &ScenePartTables { &self.state.parts }
    #[cfg(test)]
    pub(crate) fn header_revision(&self) -> u64 {
        self.components.revision(&ComponentKey::Header).unwrap_or(0)
    }
    #[cfg(test)]
    pub(crate) fn group_revision(&self, id: u32) -> Option<u64> {
        self.components.revision(&ComponentKey::Group(id))
    }
    #[cfg(test)]
    pub(crate) fn drawer_revision(&self, id: DrawerId) -> Option<u64> {
        self.components.revision(&ComponentKey::Drawer(id))
    }
    #[cfg(test)]
    pub(crate) fn bubble_revision(&self, id: u32) -> Option<u64> {
        self.components.revision(&ComponentKey::Bubble(id))
    }
    #[cfg(test)]
    pub(crate) fn group_revisions(&self) -> std::collections::HashMap<u32, u64> {
        use ctk::Component as _;
        self.components.iter().filter_map(|c| match c.key() {
            ComponentKey::Group(id) => self.components.revision(&ComponentKey::Group(id)).map(|r| (id, r)),
            _ => None,
        }).collect()
    }
}

fn map_button(b: PointerButton) -> MouseButton {
    match b { PointerButton::Primary => MouseButton::Primary, _ => MouseButton::Secondary }
}
fn map_phase(p: ContactPhase) -> PointerPhase {
    match p {
        ContactPhase::Down => PointerPhase::Down,
        ContactPhase::Move => PointerPhase::Move,
        ContactPhase::Up => PointerPhase::Up,
        ContactPhase::Cancel => PointerPhase::Cancel,
    }
}
