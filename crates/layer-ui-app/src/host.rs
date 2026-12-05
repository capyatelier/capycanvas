use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use accesskit::{ActionRequest, NodeId, TreeUpdate};
use ctk::text_edit::{KEYSYM_ESCAPE, KEYSYM_ISO_LEFT_TAB, KEYSYM_TAB};
use ctk::{
    ComponentInput, Components, CompositorMotionState, Effect,
    ImeCursorState, ImeEvent, InlineTextEditor, Interaction, KeyModifiers, KeyPress,
    LocalHit, MountId, MouseButton, PodDamageTracker, PointerEvent, PointerPhase,
    PointerSource, RoutedHit, ScrollAreaKey, ScrollHitOffset, ScrollInput, SearchDialogState,
    SecondaryClickEvent, StableTransformPool, StillBackdropRect, SurfaceTone, ToastCatalog,
    TooltipCatalog, UpdateOp, WindowChromeState, WindowCommand, WindowControlLabels, WindowOutcome,
    WindowShell, build_popup_scene, dispatch_accessibility_action, dispatch_component_input,
    dispatch_leave, dispatch_pointer_event, dispatch_secondary_click, dispatch_timers,
    fill_scroll_hit_offsets, live_scroll_hit_offsets, popup_pointer_click, toast_banner_rect,
};
pub use ctk::DirectScrollTarget;
use ctk_scene::{CursorIcon, EffectId, Rect, SceneTransaction, TransformId};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, CloseDecision, CommandId, ContactPhase, CustomizationAction, DockLayout,
    HeaderGeometry, LayerAction, Localizer, Panel, PanelVectorCache, Platform, PointerButton,
    ResolvedLayout, Theme, UiAction, UiLanguage, UiSnapshot, pending_close_confirm,
};
use layer_ui_kit::{CAPY_METRICS, CapyClass, CapyTheme, CapyToast, default_platform};

use crate::SliderId;
use crate::a11y;
use crate::bubbles::BubblesController;
use crate::glass::{GlassOwnership, GlassSurfaceId};
use crate::header::{HeaderPart, menu_node_id, window_control_labels, window_control_probes};
use crate::hit::{ComponentKey, DrawerId, SceneHits, TargetQuery};
use crate::inventory::WorkspaceInventory;
use crate::overlays::{close_menu_in, open_app_menu_in, open_blend_menu_in};
use crate::panel_ctx::scroll_keys;
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::panels::{AppIntent, PanelEventCtx, PanelModule, PanelPart, PanelRegistry};
use crate::popup::{AppPopupKey, AppPopupModel};
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes};
use crate::scene::{self, CapyComponent};
use crate::targets::{
    ScenePartTables, hit_probe, hit_test_scroll, target_rect, tooltip_for,
};
use crate::workspace::WorkspaceController;

type CapyShell = WindowShell<AppPopupKey, UiAction, GlassSurfaceId, LocalHit, ComponentKey>;

pub(crate) const ZEN_FADE_DURATION_NS: u64 = 180_000_000;

pub use layer_ui_kit::components::header::SystemStatus;

#[derive(Debug)]
pub enum AppOutputOp {
    Ui(UiAction), Proof(ProofAction), Effect(Effect), Window(WindowCommand),
    SelectDrawingTab(String), CloseDrawingTab(String),
    ReorderDrawingTab { id: String, before_id: Option<String> },
    RestartCanvas,
    CloseConfirm(u32, CloseDecision), WorkspaceCloseRecovery(bool),
}

#[derive(Debug, Default)]
pub struct UiEventOutcome {
    pub ops: Vec<AppOutputOp>,
    pub needs_rebuild: bool, pub glass_changed: bool, pub popup_changed: bool,
    pub ime_changed: bool, pub a11y_changed: bool, pub cursor_changed: bool, pub consumed: bool,
}

impl UiEventOutcome {
    pub fn actions_iter(&self) -> impl Iterator<Item = &UiAction> {
        self.ops.iter().filter_map(|op| match op { AppOutputOp::Ui(a) => Some(a), _ => None })
    }
    pub fn actions(&self) -> Vec<UiAction> { self.actions_iter().cloned().collect() }
    pub fn proof_actions(&self) -> Vec<ProofAction> {
        self.ops.iter().filter_map(|op| match op { AppOutputOp::Proof(a) => Some(a.clone()), _ => None })
            .collect()
    }
    pub fn effects(&self) -> Vec<Effect> {
        self.ops.iter().filter_map(|op| match op { AppOutputOp::Effect(e) => Some(*e), _ => None }).collect()
    }
    pub fn window_command(&self) -> Option<&WindowCommand> {
        self.ops.iter().find_map(|op| match op { AppOutputOp::Window(c) => Some(c), _ => None })
    }
    pub fn select_drawing_tab(&self) -> Option<&str> {
        self.ops.iter().rev()
            .find_map(|op| match op { AppOutputOp::SelectDrawingTab(id) => Some(id.as_str()), _ => None })
    }
    pub fn close_confirm_response(&self) -> Option<(u32, CloseDecision)> {
        self.ops.iter().rev()
            .find_map(|op| match op { AppOutputOp::CloseConfirm(id, d) => Some((*id, *d)), _ => None })
    }
    pub fn workspace_close_recovery(&self) -> Option<bool> {
        self.ops.iter().rev()
            .find_map(|op| match op { AppOutputOp::WorkspaceCloseRecovery(d) => Some(*d), _ => None })
    }
}

#[derive(Clone, Debug)]
pub struct BuiltScene {
    pub scene: SceneTransaction, pub still_backdrops: Vec<StillBackdropRect>,
    pub need_full_cache: bool, pub need_subsurface_sync: bool,
    pub motion: CompositorMotionState, pub zen_effect: EffectId,
    pub requested_thumbnails: Vec<(u64, u64, bool)>,
    pub requested_brush_swatches: Vec<u32>,
    pub requested_toolbar_stamp: bool,
    pub requested_filter_previews: Vec<std::sync::Arc<str>>,
    pub waveform_request: Option<layer_ui::snapshot::WaveformRequest>,
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
    pub property_nodes: Arc<ScenePropertyNodes>, pub a11y_changed: bool,
    pub animating: bool,
    pub actions: Vec<UiAction>, pub effects: Vec<Effect>,
}

#[derive(Clone, Default)]
pub(crate) struct LayoutTree {
    pub(crate) hits: Arc<SceneHits>,
    pub(crate) parts: ScenePartTables,
    pub(crate) tabs: Arc<crate::workspace::WorkspaceTabs>,
    pub(crate) resolved: Option<Arc<ResolvedLayout>>,
    pub(crate) optimistic_layout: Option<Arc<DockLayout>>,
    pub(crate) property_nodes: Arc<ScenePropertyNodes>,
    pub(crate) snapshot: Option<Arc<UiSnapshot>>,
    pub(crate) maximized: bool,
    pub(crate) zen_hidden: bool,
    pub(crate) scale: f32,
    pub(crate) viewport: [f32; 2],
    pub(crate) built_scroll_offsets: HashMap<ScrollAreaKey, f32>,
    pub(crate) semantics: Option<Arc<ctk::component::SemanticLayout<ComponentKey>>>,
}
impl LayoutTree {
    pub(crate) fn from_state(state: &HostState, optimistic_layout: Option<DockLayout>) -> Self {
        Self {
            hits: state.shell.hits.clone(), parts: state.parts.clone(), tabs: state.workspace.measured_tabs(),
            resolved: state.resolved.clone(), optimistic_layout: optimistic_layout.map(Arc::new), property_nodes: state.property_nodes.clone(),
            snapshot: state.snapshot.clone(), maximized: state.window_chrome.chrome().maximized, zen_hidden: state.zen_opacity == 0.0,
            scale: state.last_scale, viewport: state.last_viewport, semantics: None,
            built_scroll_offsets: state.property_nodes.scrolls.keys().map(|&k| (k, state.panels.built_scroll_offset(k))).collect(),
        }
    }
}

type CachedTheme = (Option<Arc<layer_ui::snapshot::SettingsSnapshot>>, Platform, bool, bool, CapyTheme);

pub(crate) struct HostState {
    pub(crate) shell: CapyShell, pub(crate) parts: ScenePartTables,
    pub(crate) parts_builder: crate::targets::ScenePartBuilder,
    pub(crate) snapshot: Option<Arc<UiSnapshot>>,
    pub(crate) platform: Platform, pub(crate) resolved: Option<Arc<ResolvedLayout>>,
    pub(crate) layout: Arc<LayoutTree>,
    pub(crate) header_geometry: Option<HeaderGeometry>, pub(crate) panels: PanelRegistry,
    pub(crate) workspace: WorkspaceController, pub(crate) open_drawers: Vec<DrawerId>,
    pub(crate) drawer_transitions: HashMap<DrawerId, crate::drawers::DrawerTransition>,
    pub(crate) bubbles: BubblesController, pub(crate) panel_vectors: PanelVectorCache,
    pub(crate) allocator: StableTransformPool<PropertyTarget>,
    pub(crate) property_nodes: Arc<ScenePropertyNodes>,
    pub(crate) last_zen_mode: bool, pub(crate) zen_opacity: f32, pub(crate) zen_fade: ctk::StyleTweens<(), f32>,
    pub(crate) canvas_camera_moving: bool, pub(crate) workspace_close_recovery_open: bool,
    pub(crate) command_search: SearchDialogState, pub(crate) high_contrast_override: Option<bool>,
    pub(crate) reduced_motion_override: Option<bool>,
    pub(crate) system_status: SystemStatus,
    pub(crate) window_control_order: ctk::WindowControlOrder,
    pub(crate) last_canvas_bar_measure: Option<layer_ui::CanvasBarMeasure>,
    canvas_bar_reveal: Option<(layer_ui::CanvasBarContext, u32, u64)>,
    notice_deadline: Option<(u64, u64)>,
    pub(crate) cached_theme: RefCell<Option<CachedTheme>>,
}

impl Deref for HostState { type Target = CapyShell; fn deref(&self) -> &CapyShell { &self.shell } }
impl DerefMut for HostState { fn deref_mut(&mut self) -> &mut CapyShell { &mut self.shell } }
impl AsMut<CapyShell> for HostState { fn as_mut(&mut self) -> &mut CapyShell { &mut self.shell } }

impl HostState {
    fn with_platform(platform: Platform, header_mount: MountId) -> Self {
        let probes = window_control_probes(header_mount);
        Self {
            shell: WindowShell::new(ComponentKey::Header, ComponentKey::Popups, probes),
            parts: ScenePartTables::new(), parts_builder: crate::targets::ScenePartBuilder::new(),
            snapshot: None, platform, resolved: None, layout: Arc::default(), header_geometry: None,
            panels: PanelRegistry::new(), workspace: WorkspaceController::new(), open_drawers: Vec::new(), drawer_transitions: HashMap::new(),
            bubbles: BubblesController::new(), panel_vectors: PanelVectorCache::default(),
            allocator: StableTransformPool::new(), property_nodes: Arc::default(),
            last_zen_mode: false, zen_opacity: 1.0, zen_fade: ctk::StyleTweens::new(),
            canvas_camera_moving: false, workspace_close_recovery_open: false,
            command_search: SearchDialogState::default(), high_contrast_override: None,
            reduced_motion_override: None,
            system_status: SystemStatus::default(),
            window_control_order: ctk::WindowControlOrder::default(),
            last_canvas_bar_measure: None, canvas_bar_reveal: None, notice_deadline: None,
            cached_theme: RefCell::new(None),
        }
    }
    pub(crate) fn show_scrollbars(&self) -> bool { !matches!(self.platform, Platform::Ios | Platform::Android) }
    pub(crate) fn resolved_theme(&self, dark_override: Option<bool>) -> CapyTheme {
        let (settings_arc, platform, dark) = match &self.snapshot {
            Some(snap) => (Some(&snap.settings), snap.settings.platform, dark_override.unwrap_or(snap.settings.theme == Theme::Dark)),
            None => (None, self.platform, dark_override.unwrap_or(true)),
        };
        let high_contrast = self.high_contrast_override
            .unwrap_or_else(|| settings_arc.is_some_and(|s| s.high_contrast));
        if let Some((cs, cp, cd, chc, theme)) = self.cached_theme.borrow().as_ref()
            && *cp == platform && *cd == dark && *chc == high_contrast
            && match (cs, settings_arc) { (Some(a), Some(b)) => Arc::ptr_eq(a, b), (None, None) => true, _ => false }
        { return *theme; }
        let theme_enum = if dark { Theme::Dark } else { Theme::Light };
        let computed = match settings_arc {
            Some(s) => CapyTheme::from_palette(&s.palette_for(theme_enum), dark),
            None => CapyTheme::for_theme(&layer_ui::Settings::default(), theme_enum, platform),
        }
        .with_high_contrast(high_contrast);
        *self.cached_theme.borrow_mut() = Some((settings_arc.cloned(), platform, dark, high_contrast, computed));
        computed
    }

    pub(crate) fn search_input_style(&self) -> ctk::style::TextInputStyle {
        ctk::TextInputCatalog::text_input_style(&self.resolved_theme(None), CapyClass, SurfaceTone::Opaque, ctk::Interaction::FOCUSED)
    }
    pub(crate) fn localizer(&self) -> Arc<Localizer> {
        self.snapshot.as_deref().map(|s| s.settings.localization.clone())
            .unwrap_or_else(|| Localizer::shared(UiLanguage::English))
    }
    pub(crate) fn pending_close_confirm(&self) -> Option<(u32, &str)> {
        pending_close_confirm(&self.snapshot.as_ref()?.host.requests)
    }
    pub(crate) fn find_header_rect(&self, pred: impl Fn(&HeaderPart) -> bool) -> Option<Rect> {
        self.hits.iter().find_map(|(r, h)| self.parts.with_header(*h, &pred).filter(|&ok| ok).map(|_| *r))
    }
    pub(crate) fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        let max_y = self.property_nodes.scroll(key).map(|b| b.max_scroll_y);
        self.panels.sync_scroll_offset(key, offset_y, max_y)
    }
    fn scroll_layer_to(&mut self, key: ScrollAreaKey, layer_id: u64) -> bool {
        let Some(idx) = self.snapshot.as_ref()
            .and_then(|s| s.document.layers.iter().position(|l| l.id == layer_id))
        else { return false };
        self.sync_scroll_offset(key, idx as f32 * CAPY_METRICS.layer_row_stride())
    }
    pub(crate) fn scroll_layer_into_view(&mut self, id: u64) -> bool {
        self.scroll_layer_to(scroll_keys::LAYERS, id)
    }
    pub(crate) fn scroll_layer_into_view_for(&mut self, mount: MountId, id: u64) -> bool {
        let Some(key) = self.panels.scroll_key_for(mount) else { return false };
        self.scroll_layer_to(key, id)
    }
    pub(crate) fn with_panel<R>(
        &mut self, layout: &LayoutTree, mount: MountId, scroll_offsets: &[ScrollHitOffset],
        f: impl FnOnce(&mut dyn PanelModule, &mut PanelEventCtx<'_>) -> R,
    ) -> Option<R> {
        let had_rename = self.panels.mount_has_inline_rename(mount);
        let result = {
            let mut ctx = PanelEventCtx {
                panel_mount: mount, is_primary: self.panels.is_primary(mount), snapshot: self.snapshot.as_deref(), hits: &layout.hits,
                parts: &layout.parts, scroll_offsets, property_nodes: &layout.property_nodes,
                scale: layout.scale, next_action_seq: &mut self.shell.next_action_seq,
            };
            f(self.panels.get_mut_by_mount(mount)?, &mut ctx)
        };
        let has_rename = self.panels.mount_has_inline_rename(mount);
        if has_rename {
            self.panels.claim_rename_owner(mount);
        } else if had_rename {
            self.panels.release_rename_owner(mount);
        }
        Some(result)
    }
}

pub(crate) struct BuildFrameCtx<'a> {
    pub(crate) snapshot: Option<&'a UiSnapshot>, pub(crate) effective_layout: Option<&'a DockLayout>,
    pub(crate) resolved: Option<&'a ResolvedLayout>,
    pub(crate) header_geometry: Option<&'a HeaderGeometry>,
    pub(crate) theme: CapyTheme,
    pub(crate) chrome: WindowChromeState, pub(crate) window_control_states: [Interaction; 3],
    pub(crate) zen_effect: EffectId, pub(crate) zen_hidden: bool, pub(crate) zen_fading: bool, pub(crate) optimistic_sdr: Option<layer_core::color::hdr::SdrRendition>,
    pub(crate) viewport: [f32; 2], pub(crate) scale: f32,
    pub(crate) want_inventory: bool, pub(crate) show_scrollbars: bool,
    pub(crate) system_status: &'a SystemStatus, pub(crate) now_ns: u64,
    pub(crate) window_control_order: ctk::WindowControlOrder,
}

pub(crate) struct CapyCtx<'a> {
    state: &'a HostState, frame: Option<BuildFrameCtx<'a>>, loc: Option<Arc<Localizer>>,
}
impl<'a> CapyCtx<'a> {
    pub(crate) fn build(state: &'a HostState, frame: BuildFrameCtx<'a>) -> Self {
        Self { state, frame: Some(frame), loc: None }
    }
    fn a11y_read(state: &'a HostState) -> Self {
        Self { state, frame: None, loc: Some(state.localizer()) }
    }
    pub(crate) fn state(&self) -> &HostState { self.state }
    pub(crate) fn frame(&self) -> &BuildFrameCtx<'_> { self.frame.as_ref().expect("build frame context") }
    pub(crate) fn loc(&self) -> &Localizer { self.loc.as_deref().expect("a11y localizer") }
}

pub(crate) struct CapyEventCtx<'a> {
    state: &'a mut HostState, layout: Arc<LayoutTree>, origin: Arc<LayoutTree>, scroll_offsets: &'a [ScrollHitOffset],
    focused: Option<NodeId>, now_ns: u64,
}
impl<'a> CapyEventCtx<'a> {
    pub(crate) fn new(
        state: &'a mut HostState, scroll_offsets: &'a [ScrollHitOffset],
        focused: Option<NodeId>, now_ns: u64,
    ) -> Self {
        let layout = state.layout.clone();
        Self::with_layout(state, layout, scroll_offsets, focused, now_ns)
    }
    pub(crate) fn with_layout(
        state: &'a mut HostState, layout: Arc<LayoutTree>, scroll_offsets: &'a [ScrollHitOffset],
        focused: Option<NodeId>, now_ns: u64,
    ) -> Self { Self::with_contact(state, layout.clone(), layout, scroll_offsets, focused, now_ns) }
    fn with_contact(
        state: &'a mut HostState, layout: Arc<LayoutTree>, origin: Arc<LayoutTree>, scroll_offsets: &'a [ScrollHitOffset],
        focused: Option<NodeId>, now_ns: u64,
    ) -> Self { Self { state, layout, origin, scroll_offsets, focused, now_ns } }
    pub(crate) fn layout(&self) -> &LayoutTree { &self.layout }
    pub(crate) fn layout_arc(&self) -> Arc<LayoutTree> { self.layout.clone() }
    pub(crate) fn parts(&self) -> &ScenePartTables { &self.origin.parts }
    pub(crate) fn hits(&self) -> &SceneHits { &self.layout.hits }

    pub(crate) fn state(&self) -> &HostState { self.state }
    pub(crate) fn state_mut(&mut self) -> &mut HostState { self.state }
    pub(crate) fn focused(&self) -> Option<NodeId> { self.focused }

    pub(crate) fn activate_panel_hit(&mut self, hit: LocalHit) -> Option<ctk::Update<AppIntent>> {
        let rect = self.layout.hits.visible_rect(self.scroll_offsets, |h| *h == hit)?;
        let (panel, part) = self.origin.parts.panel(hit)?;
        if panel == Panel::Layers && !crate::panels::layers::row_control_is_live(&part, self.state.snapshot.as_deref()?) {
            return Some(ctk::Update::ignored());
        }
        if let PanelPart::ToolbarTile { tile_id, .. } = part {
            return Some(ctk::Update::intent(AppIntent::Ui(UiAction::ActivateTile { panel, tile: tile_id })));
        }
        self.activate_panel_part(hit.mount, &part, rect)
    }

    pub(crate) fn show_panel_context_hit(&mut self, hit: LocalHit, opener: NodeId) -> Option<ctk::Update<AppIntent>> {
        let anchor = self.layout.hits.visible_rect(self.scroll_offsets, |h| *h == hit)?;
        let (_, part) = self.origin.parts.panel(hit)?;
        let update = self.with_panel(hit.mount, |v, ctx| v.event(crate::panels::PanelEvent::ContextMenu { part: &part, anchor, opener, ctx }));
        update.consumed.then_some(update)
    }

    pub(crate) fn activate_panel_part(&mut self, mount: MountId, part: &PanelPart, rect: Rect) -> Option<ctk::Update<AppIntent>> {
        match part {
            PanelPart::LayerBlendButton { document_id, layer_id, node } => {
                let snap = self.state.snapshot.as_deref()?;
                let tools = &snap.document.layer_tools;
                (crate::popup::active_document_id_str(snap) == document_id.as_deref() && tools.controls.blend && tools.blend_menu.is_some()
                    && tools.editing_layer.as_ref().is_some_and(|l| l.id == *layer_id)).then(|| {
                    ctk::Update::intent(AppIntent::OpenLayerBlendMenu { document_id: document_id.clone(), layer_id: *layer_id, anchor: rect,
                        opener: Some((mount, Some(*node))) }).with_focus(*node)
                })
            }
            PanelPart::LocalButton { key } => Some(self.with_panel(mount, |v, ctx| v.event(
                crate::panels::PanelEvent::Activate { key: *key, hit_rect: rect, ctx }
            ))),
            PanelPart::ProofMode { mode } => Some(ctk::Update::intent(AppIntent::Proof(ProofAction::Mode { mode: *mode }))),
            PanelPart::LayerRow { id, .. } => Some(ctk::Update::intent(AppIntent::Ui(UiAction::Layer { action: LayerAction::Select { id: *id, mask: false } }))),
            PanelPart::Menu { .. } => crate::panels::menu_part_update(part, rect, mount),
            other => other.button_action().cloned().map(|action| ctk::Update::intent(AppIntent::Ui(action))),
        }
    }
    pub(crate) fn now_ns(&self) -> u64 { self.now_ns }
    pub(crate) fn with_panel(
        &mut self, mount: MountId,
        f: impl FnOnce(&mut dyn PanelModule, &mut PanelEventCtx<'_>) -> ctk::Update<AppIntent>,
    ) -> ctk::Update<AppIntent> {
        self.state.with_panel(&self.layout, mount, self.scroll_offsets, f).unwrap_or_else(ctk::Update::ignored)
    }
}
pub(crate) fn empty_event_ctx(state: &mut HostState) -> CapyEventCtx<'_> {
    CapyEventCtx::new(state, &[], None, 0)
}

struct SubmittedLayout { scene_seq: u64, layout: Arc<LayoutTree> }

struct PendingLayerContext {
    request: u64,
    target: layer_ui::LayerContextTarget,
    anchor: Rect,
    mount: MountId,
    opener: Option<NodeId>,
    overflow: Vec<layer_ui::ContextMenuItem>,
}

pub struct WorkspaceHost {
    state: HostState, components: Components<CapyComponent>, damage: PodDamageTracker,
    submitted_inputs: VecDeque<SubmittedLayout>, latest_submitted_seq: u64,
    presented_scene_seq: u64, retain_from: u64, captured_input_seq: Option<u64>, scroll_offsets: Vec<ScrollHitOffset>,
    pending_layer_context: Option<PendingLayerContext>,
}
impl Default for WorkspaceHost { fn default() -> Self { Self::new() } }

impl WorkspaceHost {
    pub fn new() -> Self { Self::with_platform(default_platform()) }
    pub fn with_platform(platform: Platform) -> Self {
        let mut components = Components::new();
        components.set_fallback_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
        let keys = scene::static_component_keys();
        components.sync_order(&keys, CapyComponent::from_key);
        let header_mount = components.mounts().get(&ComponentKey::Header).expect("header mounted");
        let state = HostState::with_platform(platform, header_mount);
        Self {
            state, components, damage: PodDamageTracker::new(),
            submitted_inputs: VecDeque::new(), latest_submitted_seq: 0,
            presented_scene_seq: 0, retain_from: 0, captured_input_seq: None, scroll_offsets: Vec::new(),
            pending_layer_context: None,
        }
    }

    pub fn record_submitted_scene(&mut self, scene_seq: u64) {
        self.latest_submitted_seq = scene_seq;
        self.submitted_inputs.push_back(SubmittedLayout { scene_seq, layout: self.state.layout.clone() });
        self.prune_submitted_inputs();
    }

    pub fn ack_scene_presented(&mut self, scene_seq: u64) {
        self.ack_scene_presented_retaining(scene_seq, scene_seq);
    }
    pub fn ack_scene_presented_retaining(&mut self, scene_seq: u64, retain_from: u64) -> bool {
        let mut popup_changed = false;
        if scene_seq > self.presented_scene_seq {
            self.presented_scene_seq = scene_seq;
            if let Some(layout) = self.layout_for_scene(scene_seq) {
                popup_changed = self.sync_popup_viewport(layout.viewport);
            }
        }
        self.retain_from = self.retain_from.max(retain_from);
        self.prune_submitted_inputs();
        popup_changed
    }
    fn sync_popup_viewport(&mut self, viewport: [f32; 2]) -> bool {
        let vp = Rect::new(0., 0., viewport[0], viewport[1]);
        let changed = self.state.popups.viewport() != vp;
        let visible = self.state.popups.root_menu().is_some() || self.state.popups.tooltip().is_some();
        self.state.popups.set_viewport(vp);
        changed && visible
    }
    fn layout_for_scene(&self, scene_seq: u64) -> Option<Arc<LayoutTree>> {
        if scene_seq == 0 { return Some(self.state.layout.clone()); }
        self.submitted_inputs.iter().find(|entry| entry.scene_seq == scene_seq).map(|entry| entry.layout.clone())
    }
    pub(crate) fn presented_layout(&self) -> Option<Arc<LayoutTree>> {
        (self.presented_scene_seq != 0).then(|| self.layout_for_scene(self.presented_scene_seq)).flatten()
    }
    fn prune_submitted_inputs(&mut self) {
        let retained = self.retain_from;
        let captured = self.captured_input_seq;
        self.submitted_inputs.retain(|s| {
            s.scene_seq >= retained || Some(s.scene_seq) == captured || s.scene_seq == self.latest_submitted_seq
        });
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
    pub fn next_timer_ns(&self) -> Option<u64> {
        self.state.next_timer_ns(&self.components).into_iter()
            .chain(self.state.canvas_bar_reveal.map(|(_, _, due)| due))
            .chain(self.state.notice_deadline.map(|(_, due)| due)).min()
    }
    pub fn last_hover_source(&self) -> Option<PointerSource> { self.state.last_hover_source() }
    pub fn last_hover_modifiers(&self) -> KeyModifiers { self.state.last_hover_modifiers() }
    pub fn scroll_layer_into_view(&mut self, id: u64) -> bool { self.state.scroll_layer_into_view(id) }
    pub fn host_banner_rect(&self) -> Rect {
        let style = self.state.resolved_theme(None).toast_style(CapyToast::Info, SurfaceTone::Opaque);
        toast_banner_rect(self.state.last_viewport, &style)
    }
    pub fn workspace_close_recovery_open(&self) -> bool { self.state.workspace_close_recovery_open }
    pub fn window_chrome(&self) -> WindowChromeState { self.state.window_chrome.chrome() }
    pub fn window_control_labels(&self) -> WindowControlLabels<Arc<str>> {
        window_control_labels(&self.state.localizer())
    }
    pub fn pending_close_confirm(&self) -> Option<(u32, &str)> { self.state.pending_close_confirm() }
    pub fn platform(&self) -> Platform { self.state.platform }
    pub fn property_nodes(&self) -> &ScenePropertyNodes { &self.state.property_nodes }
    pub fn transform(&self, k: &PropertyTarget) -> Option<TransformId> { self.state.property_nodes.transform(k) }
    pub fn last_viewport(&self) -> [f32; 2] { self.state.last_viewport }
    pub fn hits(&self) -> &SceneHits { &self.state.hits }
    pub fn hit_probe(&self, pts: &[[f32; 2]]) -> Vec<Option<String>> {
        let offsets = live_scroll_hit_offsets(
            &self.state.property_nodes.scrolls,
            |k| self.state.panels.built_scroll_offset(k), |k| self.scroll_offset(k),
        );
        hit_probe(&self.state, pts, &offsets)
    }
    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> { self.state.panels.optimistic_slider(id) }
    pub fn active_menu_popup(&self) -> Option<&AppPopupModel> { self.state.popups.top_menu() }
    pub fn menu_surface(&self) -> Option<(&AppPopupModel, Rect)> {
        Some((self.state.popups.root_menu()?, self.state.popups.menu_bounds()?))
    }
    pub fn active_tooltip_popup(&self) -> Option<&AppPopupModel> { self.state.popups.tooltip() }
    pub fn popup_content_rev(&self, dark: Option<bool>) -> u64 {
        ctk::hash_key((self.state.popups.content_rev(), self.state.resolved_theme(dark).colors_fingerprint()))
    }
    pub fn inline_rename_editor(&self) -> Option<&InlineTextEditor> {
        self.state.panels.inline_rename_editor().map(|(_, e)| e)
    }
    pub fn is_renaming_layer(&self) -> bool { self.state.panels.inline_rename_editor().is_some() }
    fn search_input_focused(&self) -> bool {
        self.components.focused_node() == Some(a11y::COMMAND_SEARCH_NODE_ID)
            && self.state.command_search.editor().is_some()
            && !self.state.workspace_close_recovery_open && self.state.pending_close_confirm().is_none()
    }
    fn focused_mount_node(&self) -> Option<(MountId, NodeId)> {
        let node = self.components.focused_node()?;
        let mount = self.components.focus().mount_of(node)
            .or_else(|| self.components.focused_owner().and_then(|owner| self.components.mounts().get(&owner)))
            .or_else(|| self.state.panels.rename_mount_for_node(node))?;
        self.components.mounts().is_live(mount).then_some((mount, node))
    }
    fn focused_input_owner(&self) -> Option<ComponentKey> {
        self.focused_mount_node().filter(|(mount, node)| self.state.panels.active_editor(*mount, *node).is_some())
            .and_then(|(mount, _)| self.components.mounts().key_of(mount).copied())
            .or_else(|| self.components.focused_owner())
    }
    fn focused_panel_editor(&self) -> Option<&InlineTextEditor> {
        let (mount, node) = self.focused_mount_node()?;
        self.state.panels.active_editor(mount, node)
    }
    fn has_ime_preedit(&self) -> bool {
        (self.search_input_focused() && self.state.command_search.is_composing())
            || self.focused_panel_editor().is_some_and(InlineTextEditor::is_composing)
    }
    fn sync_ime_composing(&mut self) {
        let composing = self.has_ime_preedit();
        self.components.focus_mut().set_ime_composing(composing);
    }
    pub fn text_input_active(&self) -> bool { self.search_input_focused() || self.focused_panel_editor().is_some() }
    pub fn set_inline_rename_text(&mut self, text: &str) { self.state.panels.set_inline_rename_text(text); }
    pub fn snapshot(&self) -> Option<&Arc<UiSnapshot>> { self.state.snapshot.as_ref() }
    pub fn resolved_layout(&self) -> Option<&ResolvedLayout> { self.state.resolved.as_deref() }
    pub fn header_geometry(&self) -> Option<&HeaderGeometry> { self.state.header_geometry.as_ref() }
    pub fn glass(&self) -> &GlassOwnership { &self.state.glass }
    pub fn bind_glass_receipt(&mut self, revision: u64) { self.state.glass.bind_settling_receipt(revision); }
    pub fn motion(&self) -> &CompositorMotionState { &self.state.motion }
    pub fn has_pointer_capture(&self) -> bool { self.components.has_capture() }
    pub fn next_action_seq(&mut self) -> u64 { self.state.next_action_seq() }
    pub fn set_stamp_texture(&mut self, id: u32, tex: Option<u64>) -> bool {
        self.set_stamp_preview(id, tex.map(|texture| (texture, 1.0)))
    }
    pub fn set_stamp_preview(&mut self, id: u32, tex: Option<(u64, f32)>) -> bool {
        self.state.bubbles.set_stamp_preview(id, tex)
    }
    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 { self.state.panels.scroll_offset(key) }
    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        self.state.sync_scroll_offset(key, offset_y)
    }
    pub fn ime_state(&mut self) -> ImeCursorState {
        self.sync_ime_composing();
        let scale = self.state.last_scale;
        if self.search_input_focused()
            && let Some(line) = target_rect(&self.state, TargetQuery::CommandSearch)
                .map(|rect| ctk::widget::text_input::editor_line_rect(rect, self.state.search_input_style()))
            && let Some(editor) = self.state.command_search.editor_mut()
        {
            editor.set_box_rect(line, scale);
            return editor.ime_state();
        }
        self.focused_mount_node().map_or_else(ImeCursorState::default, |(mount, node)| self.state.panels.ime_state(mount, node))
    }
    pub fn target_rect(&self, target: TargetQuery) -> Option<Rect> { target_rect(&self.state, target) }
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.state.reduced_motion_override = Some(reduced);
        self.state.motion.set_reduced_motion(reduced);
        self.components.set_reduced_motion(reduced);
    }
    pub fn set_high_contrast(&mut self, high_contrast: bool) -> bool {
        let prev = self.state.high_contrast_override.replace(high_contrast);
        prev != Some(high_contrast)
    }
    pub fn has_active_transitions(&self) -> bool {
        self.components.has_active_transitions() || self.state.bubbles.has_layout_motion() || !self.state.zen_fade.is_empty() || self.state.workspace.has_size_transition() || !self.state.drawer_transitions.is_empty() || self.components.iter().any(|c| c.has_active_slide())
    }
    pub fn close_tooltip_popup(&mut self) -> bool { self.state.shell.close_tooltip() }
    pub fn focus_canvas(&mut self, now_ns: u64) -> UiEventOutcome {
        let focused = self.components.focused_node();
        let (changed, lost) = {
            let mut ctx = CapyEventCtx::new(&mut self.state, &[], focused, now_ns);
            self.components.transition_focus(&mut ctx, Some(a11y::DRAWING_CANVAS_NODE_ID), ctk::FocusModality::Pointer)
        };
        let mut win = WindowOutcome { a11y_changed: changed, needs_rebuild: changed, ..Default::default() };
        self.state.apply_update(&mut self.components, lost, &mut win);
        self.finish_outcome(win, now_ns)
    }
    pub fn set_window_control_order(&mut self, order: ctk::WindowControlOrder) -> bool {
        if self.state.window_control_order == order { return false; }
        self.state.window_control_order = order;
        if self.state.popups.opener().is_some_and(|(mount, _)|
            self.components.mounts().key_of(mount) == Some(&ComponentKey::Header))
        {
            self.close_menu_popup();
        }
        true
    }
    pub fn set_window_chrome(&mut self, chrome: WindowChromeState) -> bool {
        self.state.set_window_chrome(&mut self.components, chrome)
    }
    pub fn dismiss_toolbar_preview(&mut self, generation: u64) -> bool {
        self.state.panels.dismiss_toolbar_preview(generation)
    }
    pub fn dismiss_top_popup(&mut self) -> bool {
        let changed = self.state.dismiss_top_popup(&mut self.components);
        if changed { self.reconcile_closed_menu(&mut WindowOutcome::default()); }
        changed
    }
    pub fn dismiss_all_popups(&mut self) -> bool {
        let changed = self.state.dismiss_all_popups(&mut self.components)
            | self.state.panels.dismiss_toolbar_previews();
        if changed { self.reconcile_closed_menu(&mut WindowOutcome::default()); }
        changed
    }
    pub fn close_menu_popup(&mut self) -> bool {
        close_menu_in(&mut self.components, &mut self.state, 0, &mut WindowOutcome::default())
    }
    pub fn set_proof_texture_ready(&mut self, ready: bool) -> bool {
        self.state.panels.set_proof_texture_ready(ready)
    }
    pub fn set_layer_thumbnail(&mut self, id: u64, mask: bool, rev: u64, tex: u64) -> bool {
        self.state.panels.set_layer_thumbnail(id, mask, rev, tex)
    }
    pub fn filter_preview_texture(&self, id: &str, bundled: bool) -> Option<u64> {
        self.state.panels.shared.filter_preview_texture(id, bundled)
    }
    pub fn discard_filter_preview_slot(&mut self, tex: u64) -> bool {
        let shared = &mut self.state.panels.shared;
        let before = shared.filter_preview_textures.len();
        shared.filter_preview_textures.retain(|_, (_, existing)| *existing != tex);
        let changed = shared.filter_preview_textures.len() != before;
        if changed { shared.filter_preview_rev = shared.filter_preview_rev.wrapping_add(1); }
        changed
    }
    pub fn set_filter_preview_texture(&mut self, id: u64, bundled: bool, generation: u64, tex: u64) -> bool {
        let shared = &mut self.state.panels.shared;
        shared.filter_preview_textures.retain(|key, (_, existing)| *key == (id, bundled) || *existing != tex);
        let changed = shared.filter_preview_textures.insert((id, bundled), (generation, tex)) != Some((generation, tex));
        if changed { shared.filter_preview_rev = shared.filter_preview_rev.wrapping_add(1); }
        changed
    }
    pub fn retain_filter_previews(&mut self, generation: u64, rows: &[std::sync::Arc<str>]) -> bool {
        let shared = &mut self.state.panels.shared;
        let before = shared.filter_preview_textures.len();
        shared.filter_preview_textures.retain(|(id, bundled), (rev, _)| *bundled || (*rev == generation && rows.iter().any(|r| ctk::hash_key(r.as_ref()) == *id)));
        let changed = shared.filter_preview_textures.len() != before;
        if changed { shared.filter_preview_rev = shared.filter_preview_rev.wrapping_add(1); }
        changed
    }
    pub fn set_toolbar_stamp(&mut self, stamp: Option<(u64, u32, u32, f32, f32)>) -> bool {
        self.state.panels.set_toolbar_stamp(stamp)
    }
    pub fn resident_brush_swatch_rev(&self, id: u32) -> Option<u64> {
        self.state.panels.shared.brush_swatch_revs.get(&id).copied()
    }
    pub fn set_brush_swatch(&mut self, id: u32, rev: u64, tex: u64, width: u32, height: u32) -> bool {
        let shared = &self.state.panels.shared;
        let bubble_changed = self.state.snapshot.as_ref().is_some_and(|snap| snap.bubbles.iter().flat_map(|b| b.view.brush_previews()).any(|brush| {
            if brush == id {
                shared.brush_swatch_revs.get(&brush).copied() != Some(rev)
                    || shared.brush_swatches.get(&brush).copied() != Some((tex, width, height))
            } else {
                shared.brush_swatches.get(&brush).is_some_and(|&(old_tex, _, _)| old_tex == tex)
            }
        }));
        self.state.panels.set_brush_swatch(id, rev, tex, width, height) || bubble_changed
    }
    pub fn set_waveform_texture(&mut self, rev: u64, tex: u64, width: u32, height: u32) -> bool {
        self.state.panels.set_waveform_texture(rev, tex, width, height)
    }
    pub fn set_system_status(&mut self, status: SystemStatus) -> bool {
        if self.state.system_status == status {
            return false;
        }
        self.state.system_status = status;
        self.system_status_visible()
    }
    pub fn system_status_visible(&self) -> bool {
        self.state.snapshot.as_ref().is_some_and(|s| {
            !s.layout.workspace.zen_mode
                && (self.state.window_chrome.chrome().fullscreen || s.layout.fullscreen || s.customization.header_editing)
                && s.layout.workspace.layout.header.projected_for(s.settings.platform)
                    .entries().any(|e| matches!(e.item, layer_ui::HeaderItem::Clock | layer_ui::HeaderItem::Battery))
        })
    }
    pub fn set_canvas_camera_moving(&mut self, moving: bool) -> bool {
        std::mem::replace(&mut self.state.canvas_camera_moving, moving) != moving
    }
    pub fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        let changed = self.state.glass.ack_chrome_presented(rev);
        if changed { self.state.shell.epochs.bump_glass(); }
        changed
    }
    pub fn on_compositor_settled(&mut self, _now_ns: u64) -> bool {
        let motion = self.state.motion.clear_active();
        let glass = !self.has_active_drag() && self.state.settle_moving_glass();
        if glass { self.state.shell.epochs.bump_glass(); }
        glass || motion
    }
    pub fn set_workspace_close_recovery(&mut self, open: bool) -> bool {
        let changed = std::mem::replace(&mut self.state.workspace_close_recovery_open, open) != open;
        if changed { self.state.pending_full_redraw = true; }
        changed
    }
    pub fn set_platform(&mut self, platform: Platform) {
        self.state.platform = platform;
    }
    pub fn has_animating_drawers(&self) -> bool { !self.state.drawer_transitions.is_empty() }
    pub fn tick_timers(&mut self, now_ns: u64) -> UiEventOutcome {
        let style = self.state.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        let focused = self.components.focused_node();
        let layout = self.presented_layout().unwrap_or_else(|| self.state.layout.clone());
        let origin = self.captured_input_seq.and_then(|seq| self.layout_for_scene(seq)).unwrap_or_else(|| layout.clone());
        let mut win = dispatch_timers(&mut self.components, &mut self.state, now_ns, &style, |s| {
            CapyEventCtx::with_contact(s, layout, origin, &[], focused, now_ns)
        });
        if let Some((context, hold, due)) = self.state.canvas_bar_reveal
            && now_ns >= due
        {
            self.state.canvas_bar_reveal = None;
            win.ops.push(UpdateOp::Intent(AppIntent::Ui(UiAction::RevealCanvasBar { context, hold })));
        }
        if let Some((id, due)) = self.state.notice_deadline
            && now_ns >= due
        {
            self.state.notice_deadline = None;
            win.ops.push(UpdateOp::Intent(AppIntent::Ui(UiAction::Notice { id, accept: false, action: None })));
        }
        self.finish_outcome(win, now_ns)
    }
    pub fn control_takes_key(&self, key: &KeyPress) -> bool {
        self.components.focus().control_takes_key(key) || self.has_ime_preedit()
            || self.state.popups.top_menu().is_some() || self.is_renaming_layer()
            || self.text_input_active()
            || self.state.pending_close_confirm().is_some() || self.state.workspace_close_recovery_open
            || self.state.snapshot.as_ref().is_some_and(|s| s.command_search.is_some())
    }
    pub fn hovered_popup_item(&self) -> Option<usize> {
        self.state.popups.highlighted_item()
    }
    pub fn has_active_drag(&self) -> bool {
        self.components.has_capture() || self.state.workspace.has_active_interaction()
            || self.state.bubbles.has_active_interaction() || self.state.panels.has_any_active_interaction()
    }
    fn fill_live_scroll_hit_offsets(&mut self) {
        let layout = self.state.layout.clone();
        self.fill_layout_scroll_hit_offsets_live(&layout);
    }
    fn fill_layout_scroll_hit_offsets_live(&mut self, layout: &LayoutTree) {
        fill_scroll_hit_offsets(
            &layout.property_nodes.scrolls, |k| layout.built_scroll_offsets.get(&k).copied().unwrap_or(0.),
            |k| self.state.panels.scroll_offset(k), &mut self.scroll_offsets,
        );
    }
    pub(crate) fn fill_layout_scroll_hit_offsets(&mut self, layout: &LayoutTree) {
        fill_scroll_hit_offsets(
            &layout.property_nodes.scrolls, |k| layout.built_scroll_offsets.get(&k).copied().unwrap_or(0.),
            |k| layout.built_scroll_offsets.get(&k).copied().unwrap_or(0.), &mut self.scroll_offsets,
        );
    }
    pub fn direct_scroll_targets(&self) -> Vec<DirectScrollTarget> {
        let parts = &self.state.parts;
        self.state.shell.direct_scroll_targets(
            &self.state.property_nodes.scrolls,
            |h| parts.with_panel(*h, |_, part| match part {
                PanelPart::ScrollArea { key, max_scroll_y, .. } => Some((*key, *max_scroll_y)),
                _ => None,
            }).flatten(),
            |k| self.state.panels.scroll_offset(k),
        )
    }

    fn reconcile_closed_menu(&mut self, win: &mut WindowOutcome<AppIntent>) {
        ctk::host::reconcile_closed_menu(&mut self.components, &mut self.state, win, empty_event_ctx);
    }
    pub fn set_slider_value(
        &mut self, id: &SliderId, value: f32, phase: ContactPhase, out: &mut UiEventOutcome,
    ) {
        let seq = (phase == ContactPhase::Up).then(|| self.next_action_seq());
        let upd = self.state.panels.set_slider_value(id, value, phase, seq);
        let mut win = WindowOutcome { needs_rebuild: true, ..Default::default() };
        self.state.apply_update(&mut self.components, upd, &mut win);
        self.merge_outcome(win, 0, out);
    }
    pub fn open_menu_popup(&mut self, menu: ApplicationMenu, anchor: Rect, input_ns: u64) -> bool {
        let mut out = WindowOutcome::default();
        open_app_menu_in(&mut self.components, &mut self.state, menu, anchor, input_ns, None, &mut out)
    }
    pub fn open_tooltip_popup(&mut self, text: String, anchor: Rect, input_ns: u64) -> bool {
        let style = self.state.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        !self.has_active_drag() && self.state.popups.open_tooltip(text, anchor, &style, input_ns)
    }
    pub fn build_popup_scene(&self, popup: &AppPopupModel, dark: Option<bool>, s: f32) -> SceneTransaction {
        self.build_popup_scene_with_theme(popup, &self.state.resolved_theme(dark), s)
    }
    pub fn build_popup_scene_with_theme(
        &self, popup: &AppPopupModel, theme: &CapyTheme, scale: f32,
    ) -> SceneTransaction {
        if popup.grab && let Some(scene) = self.state.popups.menu_scene(CapyClass, scale, theme) {
            return scene;
        }
        build_popup_scene(popup, CapyClass, CapyClass, None, scale, theme)
    }
    pub fn popup_pointer_motion(&mut self, pos: [f32; 2]) -> bool {
        self.state.shell.popup_pointer_motion(pos)
    }
    fn record_popup_rename_invoker(&mut self, opener_mount: Option<MountId>, win: &WindowOutcome<AppIntent>) {
        if let Some(mount) = opener_mount && win.ops.iter().any(|op| matches!(
            op,
            UpdateOp::Intent(AppIntent::Ui(UiAction::Layer { action: LayerAction::BeginRename { .. } }))
        )) {
            self.state.panels.prefer_rename_mount(mount);
        }
    }
    pub fn popup_scroll(&mut self, pos: [f32; 2], delta_y: f32) -> bool {
        let changed = self.state.popups.scroll_menu(pos, delta_y);
        if changed { self.state.epochs.bump_popup(); }
        changed
    }
    pub fn popup_touch(&mut self, id: u64, phase: PointerPhase, pos: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let before = self.state.popups.content_rev();
        if let Some(click) = self.state.popups.touch_menu(id, phase, pos, now_ns) { return self.popup_pointer_click(click); }
        let changed = before != self.state.popups.content_rev();
        if changed { self.state.epochs.bump_popup(); }
        UiEventOutcome { consumed: true, popup_changed: changed, a11y_changed: changed, ..Default::default() }
    }
    pub fn popup_pointer_click(&mut self, pos: [f32; 2]) -> UiEventOutcome {
        let opener_mount = self.state.popups.opener().map(|(m, _)| m);
        let win = popup_pointer_click(
            &mut self.components, &mut self.state, pos, 0, AppIntent::Ui, empty_event_ctx,
        );
        self.record_popup_rename_invoker(opener_mount, &win);
        self.finish_outcome(win, 0)
    }
    pub fn activate_popup_item(&mut self, index: usize) -> UiEventOutcome {
        let opener_mount = self.state.popups.opener().map(|(m, _)| m);
        let win = self.state.activate_popup_item(&mut self.components, index, AppIntent::Ui);
        self.record_popup_rename_invoker(opener_mount, &win);
        self.finish_outcome(win, 0)
    }
    pub fn secondary_click(&mut self, pos: [f32; 2], now_ns: u64) -> UiEventOutcome {
        self.secondary_click_with(SecondaryClickEvent {
            source: PointerSource::Mouse { button: MouseButton::Secondary },
            pos, modifiers: KeyModifiers::default(), now_ns,
        })
    }
    pub fn secondary_click_with(&mut self, event: SecondaryClickEvent) -> UiEventOutcome {
        let layout = self.state.layout.clone();
        self.secondary_click_in_layout(event, layout, false)
    }
    fn secondary_click_in_layout(&mut self, event: SecondaryClickEvent, layout: Arc<LayoutTree>, presented: bool) -> UiEventOutcome {
        self.pending_layer_context = None;
        self.sync_popup_viewport(layout.viewport);
        if presented { self.fill_layout_scroll_hit_offsets(&layout); }
        else { self.fill_layout_scroll_hit_offsets_live(&layout); }
        if layout.hits.routed_hit_scrolled(event.pos, &self.scroll_offsets).is_some_and(|(r, _)| !self.components.mounts().is_live(r.target.mount)) {
            return UiEventOutcome::default();
        }
        let (focused, now_ns) = (self.components.focused_node(), event.now_ns);
        let ctx_layout = layout.clone();
        let win = dispatch_secondary_click(
            &mut self.components, &layout.hits, &mut self.state, &self.scroll_offsets, event,
            |_, h| matches!(layout.parts.header(*h), Some(HeaderPart::DragRegion)),
            |s, sc| CapyEventCtx::with_layout(s, ctx_layout, sc, focused, now_ns),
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
        let layout = self.presented_layout().unwrap_or_else(|| self.state.layout.clone());
        let drag = self.has_active_drag();
        if let Some(pt) = pos.filter(|_| source.is_none_or(ctk::allows_hover)) && !drag {
            let mut hover_menu_out = WindowOutcome::default();
            if crate::header::hover_switch_app_menu(&mut self.components, &mut self.state, &layout, pt, now_ns, &mut hover_menu_out) {
                self.state.shell.remember_hover(pos, source, modifiers);
                return self.finish_outcome(hover_menu_out, now_ns);
            }
        }
        self.derive_hover(&layout, pos, source, modifiers, now_ns)
    }
    pub fn presented_hover(
        &mut self, sample: Option<([f32; 2], PointerSource, KeyModifiers)>, now_ns: u64,
    ) -> UiEventOutcome {
        let Some(layout) = self.presented_layout() else { return UiEventOutcome::default() };
        let (pos, source, modifiers) = sample.map_or((None, None, KeyModifiers::default()), |(p, s, m)| (Some(p), Some(s), m));
        self.derive_hover(&layout, pos, source, modifiers, now_ns)
    }
    fn derive_hover(
        &mut self, layout: &LayoutTree, pos: Option<[f32; 2]>, source: Option<PointerSource>,
        modifiers: KeyModifiers, now_ns: u64,
    ) -> UiEventOutcome {
        self.fill_layout_scroll_hit_offsets(layout);
        let drag = self.has_active_drag();
        let snap = layout.snapshot.as_deref();
        let epoch = ctk::hash_key((snap.map(|s| (s.revision, std::mem::discriminant(&s.settings.localization.language()))), layout.maximized));
        let style = self.state.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        let win = self.state.shell.dispatch_hover(
            &mut self.components, &layout.hits, drag, pos, source, modifiers, &self.scroll_offsets, epoch, now_ns, &style,
            |h| {
                let loc = snap.map(|s| s.settings.localization.clone())
                    .unwrap_or_else(|| Localizer::shared(UiLanguage::English));
                tooltip_for(&layout.parts, snap, *h, &loc, layout.maximized)
            },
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
        let presented = self.presented_layout();
        let layout = presented.clone().unwrap_or_else(|| self.state.layout.clone());
        if presented.is_some() { self.fill_layout_scroll_hit_offsets(&layout); }
        else { self.fill_layout_scroll_hit_offsets_live(&layout); }
        self.dispatch_input_in_layout(key, hit, rect, input, now_ns, layout)
    }
    fn dispatch_input_in_layout(
        &mut self, key: &ComponentKey, hit: Option<&RoutedHit<LocalHit, ComponentKey>>,
        rect: Rect, input: ComponentInput<'_>, now_ns: u64, layout: Arc<LayoutTree>,
    ) -> WindowOutcome<AppIntent> {
        let focused = self.components.focused_node();
        dispatch_component_input(&mut self.components, &mut self.state, key, hit, rect, input, &self.scroll_offsets,
            |s, sc| CapyEventCtx::with_layout(s, layout, sc, focused, now_ns))
    }

    pub fn key_event(&mut self, key: &KeyPress, now_ns: u64) -> UiEventOutcome {
        if key.keysym == KEYSYM_ESCAPE { self.pending_layer_context = None; }
        let has_preedit = self.has_ime_preedit();
        self.components.focus_mut().set_ime_composing(has_preedit);
        if has_preedit && let Some(owner) = self.focused_input_owner() {
            let win = self.dispatch_input(&owner, None, Rect::ZERO, ComponentInput::Key(key), now_ns);
            self.sync_ime_composing();
            if win.consumed { return self.finish_outcome(win, now_ns); }
        }
        let opener_mount = self.state.popups.opener().map(|(m, _)| m);
        let popups = self.dispatch_input(&ComponentKey::Popups, None, Rect::ZERO, ComponentInput::Key(key), now_ns);
        if popups.consumed {
            self.record_popup_rename_invoker(opener_mount, &popups);
            let mut out = self.finish_outcome(popups, now_ns);
            if !out.ops.is_empty() { (out.needs_rebuild, out.a11y_changed) = (true, true); }
            return out;
        }
        if key.keysym == KEYSYM_ESCAPE && self.components.has_capture() {
            let mut win = WindowOutcome { consumed: true, ..Default::default() };
            let focused = self.components.focused_node();
            ctk::cancel_active_capture(&mut self.components, &mut self.state, now_ns, &mut win, |s| {
                CapyEventCtx::new(s, &[], focused, now_ns)
            });
            return self.finish_outcome(win, now_ns);
        }
        if key.keysym == KEYSYM_ESCAPE && self.state.panels.dismiss_toolbar_previews() {
            return UiEventOutcome { consumed: true, needs_rebuild: true, ..Default::default() };
        }
        if let Some(cap_owner) = self.components.captured_owner()
            && Some(cap_owner) != self.components.focused_owner()
        {
            let win = self.dispatch_input(&cap_owner, None, Rect::ZERO, ComponentInput::Key(key), now_ns);
            if win.consumed { return self.finish_outcome(win, now_ns); }
        }
        if let Some(owner) = self.focused_input_owner().filter(|o| !has_preedit && *o != ComponentKey::Popups) {
            let win = self.dispatch_input(&owner, None, Rect::ZERO, ComponentInput::Key(key), now_ns);
            self.sync_ime_composing();
            if win.consumed { return self.finish_outcome(win, now_ns); }
        }
        if key.keysym == KEYSYM_ESCAPE
            && self.state.snapshot.as_ref().is_some_and(|s| s.customization.drawer.is_some())
        {
            return UiEventOutcome {
                ops: vec![AppOutputOp::Ui(UiAction::Customize { action: CustomizationAction::CloseExpanded })],
                consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
            };
        }
        let plain = !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo;
        let context_menu = ctk::text_edit::context_menu_key(key);
        if (context_menu || crate::panels::activation_key(key))
            && let Some(entry) = self.components.focus().focused_entry().copied().filter(|e| !e.takes_text)
        {
            self.fill_live_scroll_hit_offsets();
            let mut ctx = CapyEventCtx::new(&mut self.state, &self.scroll_offsets, Some(entry.node), now_ns);
            let hit = LocalHit::probe(entry.mount, entry.part_key);
            let update = if context_menu { ctx.show_panel_context_hit(hit, entry.node) } else { ctx.activate_panel_hit(hit) };
            if let Some(update) = update {
                let mut win = WindowOutcome::default();
                self.state.apply_update(&mut self.components, update, &mut win);
                return self.finish_outcome(win, now_ns);
            }
        }
        if plain && matches!(key.keysym, KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB) {
            let back = key.modifiers.shift || key.keysym == KEYSYM_ISO_LEFT_TAB;
            let (next, upd) = {
                let mut ctx = CapyEventCtx::new(&mut self.state, &[], self.components.focused_node(), now_ns);
                self.components.traverse_focus(&mut ctx, back)
            };
            if next.is_some() {
                let mut win = WindowOutcome {
                    consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                };
                self.state.apply_update(&mut self.components, upd, &mut win);
                return self.finish_outcome(win, now_ns);
            }
        }
        if !self.components.focus().control_takes_key(key)
            && key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo
            && ((!key.modifiers.shift && matches!(key.keysym, 0x6b | 0x4b))
                || (key.modifiers.shift && matches!(key.keysym, 0x70 | 0x50)))
        {
            let mut win = WindowOutcome {
                consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
            };
            let (_, lost) = {
                let mut ctx = CapyEventCtx::new(&mut self.state, &[], self.components.focused_node(), now_ns);
                self.components.transition_focus(
                    &mut ctx, Some(a11y::COMMAND_SEARCH_NODE_ID), ctk::FocusModality::Keyboard,
                )
            };
            self.state.apply_update(&mut self.components, lost, &mut win);
            win.ops.push(UpdateOp::Intent(AppIntent::Ui(UiAction::Invoke { command: CommandId::SearchCommands })));
            return self.finish_outcome(win, now_ns);
        }
        UiEventOutcome::default()
    }

    pub fn ime_event(&mut self, ime: &ImeEvent, now_ns: u64) -> UiEventOutcome {
        if !self.text_input_active() { return UiEventOutcome::default(); }
        let Some(owner) = self.focused_input_owner() else { return UiEventOutcome::default() };
        let win = self.dispatch_input(&owner, None, Rect::ZERO, ComponentInput::Ime(ime), now_ns);
        self.sync_ime_composing();
        self.finish_outcome(win, now_ns)
    }
    fn capture_layout_semantics(&mut self) {
        if !self.components.accessibility_active() { return; }
        let (tree, root) = a11y::new_tree_builder(&self.state);
        let semantics = self.components.build_semantic_layout(&CapyCtx::a11y_read(&self.state), tree, root);
        Arc::make_mut(&mut self.state.layout).semantics = Some(Arc::new(semantics));
    }
    pub fn native_popup_a11y(&self) -> Option<TreeUpdate> {
        if self.state.popups.root_menu().is_none() && self.state.popups.tooltip().is_none() { return None; }
        Some(a11y::popups::native_tree(&self.state, self.components.focused_node().unwrap_or(a11y::DRAWING_CANVAS_NODE_ID)))
    }
    pub fn build_frame_a11y(&self, popup: Option<&TreeUpdate>) -> TreeUpdate {
        if let Some(layout) = self.presented_layout() && let Some(semantics) = &layout.semantics {
            let mut update = semantics.update.clone();
            if let Some(focus) = self.components.focused_node() && update.nodes.iter().any(|(id, _)| *id == focus) {
                update.focus = focus;
            }
            if let Some(popup) = popup { a11y::popups::append_native(&mut update, popup); }
            return update;
        }
        let (tree, root) = a11y::new_tree_builder(&self.state);
        let mut update = self.components.build_accessibility(&CapyCtx::a11y_read(&self.state), tree, root);
        if let Some(popup) = popup { a11y::popups::append_native(&mut update, popup); }
        update
    }
    pub fn build_accessibility_tree(&self) -> TreeUpdate {
        self.build_frame_a11y(self.native_popup_a11y().as_ref())
    }
    pub fn apply_accessibility_action(&mut self, req: ActionRequest, now_ns: u64) -> UiEventOutcome {
        let opener_mount = self.state.popups.opener().map(|(m, _)| m);
        let focused = self.components.focused_node();
        let presented = self.presented_layout();
        let layout = presented.clone().unwrap_or_else(|| self.state.layout.clone());
        if presented.is_some() { self.fill_layout_scroll_hit_offsets(&layout); }
        else { self.fill_layout_scroll_hit_offsets_live(&layout); }
        let popup_owner = a11y::popups::contains_native_node(&self.state, req.target_node).then_some(ComponentKey::Popups);
        let ctx_layout = layout.clone();
        let win = dispatch_accessibility_action(
            &mut self.components, &mut self.state, &req, presented.as_ref().and_then(|l| l.semantics.as_deref()), popup_owner, &self.scroll_offsets,
            |s, offsets| CapyEventCtx::with_layout(s, ctx_layout, offsets, focused, now_ns),
        );
        self.record_popup_rename_invoker(opener_mount, &win);
        self.finish_outcome(win, now_ns)
    }
    pub fn scroll_event(&mut self, pos: [f32; 2], delta: [f32; 2], now_ns: u64) -> UiEventOutcome {
        self.scroll_event_with_modifiers(pos, delta, KeyModifiers::default(), now_ns)
    }
    pub fn scroll_event_with_modifiers(&mut self, pos: [f32; 2], delta: [f32; 2], modifiers: KeyModifiers, now_ns: u64) -> UiEventOutcome {
        self.scroll_event_for_scene(pos, delta, modifiers, now_ns, 0)
    }
    pub fn scroll_event_for_scene(&mut self, pos: [f32; 2], delta: [f32; 2], modifiers: KeyModifiers, now_ns: u64, scene_seq: u64) -> UiEventOutcome {
        let Some(layout) = self.layout_for_scene(scene_seq) else { return UiEventOutcome::default(); };
        if scene_seq != 0 { self.fill_layout_scroll_hit_offsets(&layout); }
        else { self.fill_layout_scroll_hit_offsets_live(&layout); }
        if layout.hits.routed_hit_scrolled(pos, &self.scroll_offsets).is_some_and(|(h, _)| !self.components.mounts().is_live(h.target.mount)) {
            return UiEventOutcome::default();
        }
        if let Some((_, _, hit, _)) = layout.hits.hit_test_owned_scrolled(pos, &self.scroll_offsets) {
            let part = layout.parts.workspace(*hit);
            let group = match part {
                Some(crate::workspace::WorkspacePart::PanelTab { group, .. } | crate::workspace::WorkspacePart::GroupBody { group, .. }) => Some(group),
                _ => None,
            };
            if let Some(group) = group && let Some(changed) = self.state.workspace.scroll_tabs(&layout.tabs, group, pos, delta) {
                return UiEventOutcome { consumed: true, needs_rebuild: changed, ..Default::default() };
            }
            let column = match part {
                Some(crate::workspace::WorkspacePart::CollapsedColumnIcon { column, .. }
                    | crate::workspace::WorkspacePart::CollapsedColumnBody { column, .. }) => Some(column),
                _ => None,
            };
            if let Some(c) = layout.resolved.as_ref().and_then(|r| r.collapsed.iter().find(|c| Some(c.id) == column))
                && c.scroll_max > 0.0
            {
                let offset = (c.scroll_offset + delta[1]).clamp(0.0, c.scroll_max);
                return UiEventOutcome { consumed: true, needs_rebuild: true,
                    ops: vec![AppOutputOp::Ui(UiAction::MeasureColumnScroll { column: c.id, offset })], ..Default::default() };
            }
        }
        if let Some((_, owner @ ComponentKey::Panel(_, _), hit, rect)) =
            layout.hits.hit_test_owned_scrolled(pos, &self.scroll_offsets)
        {
            let hit = *hit;
            let numeric = layout.parts.with_panel(hit, |_, part| {
                matches!(
                    part,
                    PanelPart::NumericReadout { .. }
                        | PanelPart::NumericDial { .. }
                        | PanelPart::Slider { .. }
                )
            }).unwrap_or(false);
            if numeric {
                let (routed, scroll) = (RoutedHit { owner, target: hit }, ScrollInput::new(pos, delta, now_ns).with_modifiers(modifiers));
                let before = self.state.panels.state_revision(hit.mount);
                let mut win = self.dispatch_input_in_layout(&owner, Some(&routed), rect, ComponentInput::Scroll(&scroll), now_ns, layout.clone());
                if win.consumed {
                    if self.state.panels.state_revision(hit.mount) != before { win.needs_rebuild = true; }
                    return self.finish_outcome(win, now_ns);
                }
            }
        }
        let Some((owner @ ComponentKey::Panel(_, _), hit, _, _, _, _, rect)) =
            hit_test_scroll(&layout.hits, &layout.parts, pos)
        else { return UiEventOutcome::default() };
        let (routed, scroll) = (RoutedHit { owner, target: hit }, ScrollInput::new(pos, delta, now_ns).with_modifiers(modifiers));
        let before = self.state.panels.state_revision(hit.mount);
        let mut win = self.dispatch_input_in_layout(&owner, Some(&routed), rect, ComponentInput::Scroll(&scroll), now_ns, layout.clone());
        if self.state.panels.state_revision(hit.mount) != before { win.needs_rebuild = true; }
        self.finish_outcome(win, now_ns)
    }
    pub fn update_snapshot(&mut self, next: Arc<UiSnapshot>, now_ns: u64) -> bool {
        let notice_id = |snap: &UiSnapshot| snap.host.notice.as_ref().map(|notice| notice.id);
        let notice = notice_id(&next);
        if notice != self.state.snapshot.as_deref().and_then(notice_id) {
            self.state.notice_deadline = notice.map(|id| (id, now_ns.saturating_add(crate::overlays::NOTICE_TIMEOUT_NS)));
        }
        let previous = self.state.snapshot.as_ref().and_then(|s| s.workspace_update.canvas_bar);
        let current = next.workspace_update.canvas_bar;
        if current != previous {
            self.state.canvas_bar_reveal = current.filter(|p| p.layout.is_none() && p.hold.is_multiple_of(2))
                .map(|p| (p.context, p.hold, now_ns.saturating_add(u64::from(layer_ui::CANVAS_BAR_REAPPEAR_MS) * 1_000_000)));
        }
        let workspace_changed = self.state.snapshot.as_ref().is_some_and(|prev| prev.layout.workspace_id != next.layout.workspace_id);
        let toolbar_context_changed = self.state.snapshot.as_ref().is_some_and(|prev| prev.brush.toolbar_context != next.brush.toolbar_context);
        let captured = self.components.captured_owner();
        let cancel_workspace = workspace_changed && matches!(captured, Some(ComponentKey::Workspace));
        let cancel_toolbar = toolbar_context_changed
            && matches!(captured, Some(ComponentKey::Panel(_, Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_))))
            && self.state.panels.has_toolbar_brush_contact();
        let mut toolbar_changed = false;
        if cancel_workspace || cancel_toolbar {
            let mut canceled = WindowOutcome::default();
            let focused = self.components.focused_node();
            ctk::cancel_active_capture(&mut self.components, &mut self.state, now_ns, &mut canceled,
                |state| CapyEventCtx::new(state, &[], focused, now_ns));
            if canceled.glass_changed { self.state.shell.epochs.bump_glass(); }
            toolbar_changed |= canceled.needs_rebuild;
            self.captured_input_seq = None;
            self.prune_submitted_inputs();
        }
        if toolbar_context_changed {
            toolbar_changed |= self.state.panels.invalidate_toolbar_brush_context();
        }
        if self.pending_layer_context.is_some()
            && self.state.snapshot.as_deref().and_then(crate::popup::active_document_id_str) != crate::popup::active_document_id_str(&next)
        { self.pending_layer_context = None; }
        let changed = scene::update_snapshot(&mut self.state, &mut self.components, next.clone(), now_ns) | toolbar_changed;
        let Some(pending) = self.pending_layer_context.as_ref() else { return changed };
        let live = next.document.document_file.epoch == pending.target.document_epoch
            && self.components.mounts().is_live(pending.mount);
        if !live {
            self.pending_layer_context = None;
            return changed;
        }
        let receipt = next.layer_context_receipt.as_ref().filter(|r| r.request == pending.request && r.target == pending.target && r.document_revision == next.document.document_file.revision);
        if receipt.is_none() && next.acked_action_seq < pending.request { return changed; }
        let pending = self.pending_layer_context.take().unwrap();
        let Some(receipt) = receipt else { return changed };
        let selected = next.document.layer_tools.editing_layer.as_ref().is_some_and(|l| l.id == pending.target.layer && l.mask_selected == pending.target.mask);
        if !selected { return changed; }
        let mut model = receipt.menu.clone();
        if !pending.overflow.is_empty() { model.sections.insert(0, pending.overflow); }
        let mut out = WindowOutcome::default();
        let opened = crate::overlays::open_context_menu(
            &mut self.components, &mut self.state,
            crate::AppPopupKey::LayerContext { request: pending.request, target: pending.target },
            &model, pending.anchor, now_ns, Some((pending.mount, pending.opener)), &mut out,
        );
        opened || changed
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
    pub fn pen_event(&mut self, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now_ns: u64) -> UiEventOutcome {
        self.pen_event_with_tool(0, phase, pos, vp, now_ns)
    }
    pub fn pen_event_with_tool(
        &mut self, tool_id: u64, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now_ns: u64,
    ) -> UiEventOutcome {
        self.dispatch_pointer(PointerEvent::pen(tool_id, map_phase(phase), pos, vp, now_ns))
    }
    pub fn secondary_click_for_scene(&mut self, event: SecondaryClickEvent, scene_seq: u64) -> UiEventOutcome {
        let Some(layout) = self.layout_for_scene(scene_seq) else { return UiEventOutcome::default(); };
        self.secondary_click_in_layout(event, layout, scene_seq != 0)
    }
    pub fn dispatch_pointer_for_scene(&mut self, event: PointerEvent, scene_seq: u64) -> UiEventOutcome {
        let is_down = event.phase == PointerPhase::Down;
        let had_capture = self.components.has_capture();
        let geometry_seq = if is_down { scene_seq } else if scene_seq != 0 { scene_seq } else { self.presented_scene_seq };
        let Some(layout) = self.layout_for_scene(geometry_seq) else { return UiEventOutcome::default(); };
        let target_seq = if is_down { (scene_seq != 0).then_some(scene_seq) } else { self.captured_input_seq };
        let origin = match target_seq { Some(seq) => match self.layout_for_scene(seq) {
            Some(origin) => origin, None => return UiEventOutcome::default(),
        }, None => layout.clone() };
        let out = self.dispatch_pointer_in_layout(event, layout, origin, geometry_seq != 0);
        if is_down && self.components.has_capture() && !had_capture {
            self.captured_input_seq = target_seq;
        } else if !self.components.has_capture() {
            self.captured_input_seq = None;
            self.prune_submitted_inputs();
        }
        out
    }
    pub fn dispatch_pointer(&mut self, event: PointerEvent) -> UiEventOutcome {
        let layout = self.state.layout.clone();
        self.dispatch_pointer_in_layout(event, layout.clone(), layout, false)
    }
    fn dispatch_pointer_in_layout(&mut self, event: PointerEvent, layout: Arc<LayoutTree>, origin: Arc<LayoutTree>, presented: bool) -> UiEventOutcome {
        if event.phase == PointerPhase::Down {
            self.pending_layer_context = None;
            self.sync_popup_viewport(layout.viewport);
        }
        if presented { self.fill_layout_scroll_hit_offsets(&layout); }
        else { self.fill_layout_scroll_hit_offsets_live(&layout); }
        if event.phase == PointerPhase::Down && layout.hits.routed_hit_scrolled(event.pos, &self.scroll_offsets)
            .is_some_and(|(r, _)| !self.components.mounts().is_live(r.target.mount)) {
            return UiEventOutcome::default();
        }
        let ctx_layout = layout.clone();
        let (now_ns, focused, before_glass) =
            (event.now_ns, self.components.focused_node(), self.state.shell.epochs.glass.raw());
        let mut win = dispatch_pointer_event(
            &mut self.components, &layout.hits, &mut self.state, &self.scroll_offsets, event,
            |components, state, ev, hit, out| {
                if let Some(prev) = state.popups.open_menu_key().cloned() {
                    close_menu_in(components, state, ev.now_ns, out);
                    (out.popup_changed, out.a11y_changed, out.cursor_changed, out.consumed) =
                        (true, true, true, true);
                    if let Some((routed, r)) = hit {
                        if let Some(HeaderPart::MenuButton(menu)) = layout.parts.header(routed.target)
                            && prev != AppPopupKey::Application(menu)
                        {
                            let op = Some((routed.target.mount, Some(menu_node_id(menu))));
                            open_app_menu_in(components, state, menu, *r, ev.now_ns, op, out);
                        } else if let Some((_, part @ PanelPart::LayerBlendButton { .. })) =
                            layout.parts.panel(routed.target)
                            && !matches!((&prev, &part),
                                (AppPopupKey::LayerBlend { document_id: prev_doc, layer_id: prev_layer, opener_mount },
                                 PanelPart::LayerBlendButton { document_id, layer_id, .. })
                                    if prev_layer == layer_id && *opener_mount == routed.target.mount
                                        && prev_doc.as_deref() == document_id.as_deref())
                        {
                            if let Some(update) = CapyEventCtx::with_layout(state, layout.clone(), &[], focused, now_ns).activate_panel_part(routed.target.mount, &part, *r) {
                                state.apply_update(components, update, out);
                            }
                        }
                    }
                    return true;
                }
                if !matches!(hit.as_ref().and_then(|(r, _)| layout.parts.header(r.target)), Some(HeaderPart::DragRegion)) {
                    state.window_chrome.clear_drag_click();
                }
                false
            },
            |s, sc| CapyEventCtx::with_contact(s, ctx_layout, origin, sc, focused, now_ns),
        );
        if self.state.shell.epochs.glass.raw() != before_glass { win.glass_changed = true; }
        if win.has_intents() { win.needs_rebuild = true; }
        self.finish_outcome(win, now_ns)
    }

    fn finish_outcome(&mut self, mut win: WindowOutcome<AppIntent>, now_ns: u64) -> UiEventOutcome {
        self.reconcile_closed_menu(&mut win);
        let mut out = UiEventOutcome::default();
        self.merge_outcome(win, now_ns, &mut out);
        if out.ime_changed {
            let text_active = self.text_input_active();
            if !text_active && self.components.focused_node() == Some(a11y::DRAWING_CANVAS_NODE_ID) {
                self.components.focus_mut().set_focused_takes_text(false);
            }
            self.sync_ime_composing();
        }
        out
    }
    fn merge_outcome(&mut self, win: WindowOutcome<AppIntent>, now_ns: u64, out: &mut UiEventOutcome) {
        if win.glass_changed { self.state.shell.epochs.bump_glass(); out.glass_changed = true; }
        out.needs_rebuild |= win.needs_rebuild; out.popup_changed |= win.popup_changed;
        out.ime_changed |= win.ime_changed; out.a11y_changed |= win.a11y_changed;
        out.cursor_changed |= win.cursor_changed; out.consumed |= win.consumed;
        for op in win.ops {
            match op {
                UpdateOp::Effect(e) => out.ops.push(AppOutputOp::Effect(e)),
                UpdateOp::WindowCommand(c) => out.ops.push(AppOutputOp::Window(c)),
                UpdateOp::Focus(_) => {}
                UpdateOp::Intent(intent) => match intent {
                    AppIntent::Ui(UiAction::Phone { action: layer_ui::PhoneAction::Drawing { id, close } }) =>
                        out.ops.push(if close { AppOutputOp::CloseDrawingTab(id.to_string()) } else { AppOutputOp::SelectDrawingTab(id.to_string()) }),
                    AppIntent::Ui(a @ UiAction::Notice { id, .. }) => {
                        if self.state.notice_deadline.is_some_and(|(pending, _)| pending == id) { self.state.notice_deadline = None; }
                        out.ops.push(AppOutputOp::Ui(a));
                    }
                    AppIntent::Ui(a @ UiAction::PaletteCommand { request, command: layer_ui::PaletteCommand::RenameColor { id } }) => {
                        let ack_floor = self.next_action_seq();
                        if self.state.panels.arm_palette_name(request, id, ack_floor) {
                            out.ops.push(AppOutputOp::Ui(a));
                        }
                    }
                    AppIntent::Ui(a) => out.ops.push(AppOutputOp::Ui(a)),
                    AppIntent::Proof(a) => out.ops.push(AppOutputOp::Proof(a)),
                    AppIntent::Window(c) => out.ops.push(AppOutputOp::Window(c)),
                    AppIntent::SelectDrawingTab(id) => out.ops.push(AppOutputOp::SelectDrawingTab(id)),
                    AppIntent::CloseDrawingTab(id) => out.ops.push(AppOutputOp::CloseDrawingTab(id)),
                    AppIntent::ReorderDrawingTab { id, before_id } => {
                        out.ops.push(AppOutputOp::ReorderDrawingTab { id, before_id });
                    }
                    AppIntent::RestartCanvas => out.ops.push(AppOutputOp::RestartCanvas),
                    AppIntent::CloseConfirm(id, d) => out.ops.push(AppOutputOp::CloseConfirm(id, d)),
                    AppIntent::WorkspaceCloseRecovery(d) => out.ops.push(AppOutputOp::WorkspaceCloseRecovery(d)),
                    AppIntent::OpenAppMenu { menu, anchor, opener } => {
                        let mut nested = WindowOutcome::default();
                        if open_app_menu_in(
                            &mut self.components, &mut self.state, menu, anchor, now_ns, opener, &mut nested,
                        ) { self.merge_outcome(nested, now_ns, out); }
                    }
                    AppIntent::OpenContextMenu { key, model, anchor, opener } => {
                        let mut nested = WindowOutcome::default();
                        if crate::overlays::open_context_menu(
                            &mut self.components, &mut self.state, key, &model, anchor, now_ns, opener, &mut nested,
                        ) { self.merge_outcome(nested, now_ns, out); }
                    }
                    AppIntent::RequestLayerContextMenu { request, target, anchor, mount, opener, overflow } => {
                        self.pending_layer_context = Some(PendingLayerContext { request, target, anchor, mount, opener, overflow });
                        out.ops.push(AppOutputOp::Ui(UiAction::LayerContextMenu { request, target }));
                    }
                    AppIntent::OpenLayerBlendMenu { document_id, layer_id, anchor, opener } => {
                        let mut nested = WindowOutcome::default();
                        if open_blend_menu_in(
                            &mut self.components, &mut self.state, document_id, layer_id, anchor, now_ns, opener, &mut nested,
                        ) { self.merge_outcome(nested, now_ns, out); }
                    }
                    AppIntent::CloseActivePopup => {
                        let mut nested = WindowOutcome::default();
                        if close_menu_in(&mut self.components, &mut self.state, now_ns, &mut nested)
                            || nested.has_ops() || nested.glass_changed
                        { self.merge_outcome(nested, now_ns, out); }
                    }
                },
            }
        }
    }

    pub fn build_scene(&mut self, vp: [f32; 2], sc: f32, dark: Option<bool>, now_ns: u64) -> BuiltScene {
        self.build_scene_with_theme(vp, sc, self.state.resolved_theme(dark), now_ns)
    }
    pub fn build_scene_with_theme(&mut self, vp: [f32; 2], sc: f32, theme: CapyTheme, now_ns: u64) -> BuiltScene {
        if self.presented_scene_seq == 0 { self.sync_popup_viewport(vp); }
        let built = scene::build_scene_inner(
            &mut self.state, &mut self.components, &mut self.damage, vp, sc, theme, now_ns, None,
        );
        self.capture_layout_semantics();
        built
    }
    pub fn build_scene_with_inventory(
        &mut self, vp: [f32; 2], sc: f32, dark: Option<bool>, now_ns: u64,
    ) -> (BuiltScene, WorkspaceInventory) {
        if self.presented_scene_seq == 0 { self.sync_popup_viewport(vp); }
        let (theme, mut inv) = (self.state.resolved_theme(dark), WorkspaceInventory::new(vp, sc, [0.0; 4]));
        let built = scene::build_scene_inner(
            &mut self.state, &mut self.components, &mut self.damage, vp, sc, theme, now_ns, Some(&mut inv),
        );
        self.capture_layout_semantics();
        (built, inv)
    }

    #[cfg(test)]
    pub(crate) fn drain_window_outcome_for_test(&mut self, w: WindowOutcome<AppIntent>, t: u64) -> UiEventOutcome {
        self.finish_outcome(w, t)
    }
    #[cfg(test)] pub(crate) fn parts(&self) -> &ScenePartTables { &self.state.parts }
    #[cfg(test)] pub(crate) fn mount_parts_ptr(&self, key: &ComponentKey) -> Option<usize> {
        self.components.mounts().get(key).and_then(|m| self.state.parts.mount_parts_ptr(m))
    }
    #[cfg(test)] pub(crate) fn a11y_bindings_len(&self, key: &ComponentKey) -> usize {
        self.components.mounts().get(key).map_or(0, |m| self.state.parts.a11y_len(m))
    }
    #[cfg(test)] pub(crate) fn submitted_inputs_len(&self) -> usize { self.submitted_inputs.len() }
    #[cfg(test)] pub(crate) fn focus_entries(&self) -> &[ctk::FocusEntry] { self.components.focus().entries() }
    #[cfg(test)] pub(crate) fn focused_render_owner(&self) -> Option<ComponentKey> { self.components.focused_render_owner() }
    #[cfg(test)] pub(crate) fn header_revision(&self) -> u64 { self.components.revision(&ComponentKey::Header).unwrap_or(0) }
    #[cfg(test)] pub(crate) fn group_revision(&self, id: u32) -> Option<u64> { self.components.revision(&ComponentKey::Group(id)) }
    #[cfg(test)] pub(crate) fn drawer_revision(&self, id: DrawerId) -> Option<u64> { self.components.revision(&ComponentKey::Drawer(id)) }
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
        ContactPhase::Down => PointerPhase::Down, ContactPhase::Move => PointerPhase::Move,
        ContactPhase::Up => PointerPhase::Up, ContactPhase::Cancel => PointerPhase::Cancel,
    }
}
