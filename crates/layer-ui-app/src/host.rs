use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, Bounds, COMMAND_SEARCH_STYLE, CanvasBarView, CloseDecision, ColorAction,
    ColorSlot, CommandId, CommandSearchAction, CommandSearchView, ContactPhase,
    CustomizationAction, DockLayout, HeaderGeometry, HeaderItem, LayoutResolveInput, Localizer,
    MessageId, Panel, PanelVectorCache, Platform, PointerButton, ResolvedLayout, TabHit, Theme,
    ToolOption, UiAction, UiLanguage, UiSnapshot, pending_close_confirm,
};
use ctk_scene::{
    ClipTree, DisplayList, DrawCmd, EffectId, EffectTree, Radii, Rect, SceneTransaction,
    ScrollTree, ShapeKind, Size, TextAlign, TextRun, TransformId,
};
use ctk::text_edit::{KEYSYM_BACKSPACE, KEYSYM_ESCAPE, KEYSYM_KP_ENTER, KEYSYM_RETURN};

const KEYSYM_UP: u32 = 0xff52;
const KEYSYM_DOWN: u32 = 0xff54;
use ctk::{
    CompositorMotionState, EventResponse, GlassOwnership, GlassSurfaceId,
    ImeCursorState, ImeEvent, InlineTextEditor, InputDispatcher, KeyPress, MIN_SCROLLABLE_EXTENT,
    MouseButton, NavigatorOverviewSpec, OpacityAnim, PointerEvent, PointerPhase, PointerSource,
    ResolvedColors, ScrollFlingAnim, ScrollHitOffset, ScrollKey, SliderId, StillBackdropRect,
    WindowChromeInteraction, WindowChromeState, WindowCommand, WindowControlButton,
    WindowControlColors, WindowControlLabels, ZEN_FADE_DURATION_NS,
    concentric_window_radii,
};

use crate::inventory::WorkspaceInventory;
use crate::a11y;
use crate::bubbles::BubblesController;
use crate::drawers::DrawersController;
use crate::header::{
    HeaderCacheKey, HeaderController, resolve_header_geometry_with_chrome, window_control_labels,
    window_control_metrics,
};
use crate::hit::{ComponentKey, HitTarget, SceneHits};
use crate::panel_ctx::{PanelRenderInput, PanelRenderOutput, scroll_keys};
use crate::panels::{AppMsg, PanelEventCtx, PanelHostEvent, PanelRegistry};
use crate::popup::{
    AppPopupKind, AppPopupModel, menu_popup, paint_app_popup_scene, tooltip_popup,
};
use crate::property_nodes::{PropertyNodeAllocator, ScenePropertyNodes, SliderTransformBinding};
use crate::retained::{
    StateGenerations, SubtreeDamageTracker, SubtreeKey, SubtreeSpliceTarget, SurfaceDamageKey,
};
use crate::theme::{
    UI_THEME, UiTheme, colors_for_theme, colors_from_palette, default_platform,
};
use crate::workspace::WorkspaceController;

#[derive(Clone, Debug, Default)]
pub struct UiEventOutcome {
    pub actions: Vec<UiAction>,
    pub proof_actions: Vec<ProofAction>,
    pub compositor_override: Option<(TransformId, [f32; 2])>,
    pub clear_compositor_override: Option<TransformId>,
    pub scroll_update: Option<(ScrollKey, f32)>,
    pub start_scroll_fling: Option<ScrollFlingAnim>,
    pub cancel_scroll_fling: Option<ScrollKey>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum PressedHeaderControl {
    DrawingTab(String),
    WorkspaceSwitch(String),
}

pub struct WorkspaceHost {
    snapshot: Option<Arc<UiSnapshot>>,
    platform: Platform,
    theme: UiTheme,
    resolved: Option<ResolvedLayout>,
    header_geometry: Option<HeaderGeometry>,
    hits: SceneHits,
    dispatcher: InputDispatcher<ComponentKey>,
    panels: PanelRegistry,
    header: HeaderController,
    workspace: WorkspaceController,
    drawers: DrawersController,
    bubbles: BubblesController,
    glass: GlassOwnership,
    motion: CompositorMotionState,
    panel_vectors: PanelVectorCache,
    allocator: PropertyNodeAllocator,
    property_nodes: ScenePropertyNodes,
    group_tabs: HashMap<u32, (Vec<TabHit>, Bounds)>,
    generations: StateGenerations,
    damage: SubtreeDamageTracker,
    last_zen_mode: bool,
    zen_effect_id: EffectId,
    canvas_camera_moving: bool,
    next_action_seq: u64,
    chrome_rev_counter: u64,
    last_viewport: [f32; 2],
    last_scale: f32,
    active_menu_popup: Option<AppPopupModel>,
    active_tooltip_popup: Option<AppPopupModel>,
    next_popup_id: u64,
    window_chrome: WindowChromeInteraction,
    pressed_header: Option<PressedHeaderControl>,
    workspace_close_recovery_open: bool,
    pending_full_redraw: bool,
    last_overlay_key: u64,
    focused_a11y_node: Option<accesskit::NodeId>,
    a11y_owners: RefCell<ctk::a11y::NodeOwners>,
    command_search_query: String,
    command_search_param_id: Option<String>,
    command_search_was_open: bool,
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
        Self {
            snapshot: None,
            platform,
            theme: UI_THEME,
            resolved: None,
            header_geometry: None,
            hits: SceneHits::new(),
            dispatcher: InputDispatcher::new(),
            panels: PanelRegistry::new(),
            header: HeaderController::new(),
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
            damage: SubtreeDamageTracker::new(),
            last_zen_mode: false,
            zen_effect_id: EffectId(1),
            canvas_camera_moving: false,
            next_action_seq: 1,
            chrome_rev_counter: 1,
            last_viewport: [1200.0, 900.0],
            last_scale: 1.0,
            active_menu_popup: None,
            active_tooltip_popup: None,
            next_popup_id: 1,
            window_chrome: WindowChromeInteraction::new(),
            pressed_header: None,
            workspace_close_recovery_open: false,
            pending_full_redraw: true,
            last_overlay_key: 0,
            focused_a11y_node: None,
            a11y_owners: RefCell::new(ctk::a11y::NodeOwners::default()),
            command_search_query: String::new(),
            command_search_param_id: None,
            command_search_was_open: false,
        }
    }

    pub fn focused_a11y_node(&self) -> Option<accesskit::NodeId> {
        self.focused_a11y_node
    }

    pub fn set_focused_a11y_node(&mut self, node: Option<accesskit::NodeId>) {
        self.focused_a11y_node = node;
    }

    pub(crate) fn set_a11y_owners(&self, owners: ctk::a11y::NodeOwners) {
        *self.a11y_owners.borrow_mut() = owners;
    }

    pub(crate) fn a11y_owners_mut(&mut self) -> &mut ctk::a11y::NodeOwners {
        self.a11y_owners.get_mut()
    }

    pub fn focus_canvas(&mut self) -> bool {
        if self.focused_a11y_node == Some(a11y::DRAWING_CANVAS_NODE_ID) {
            return false;
        }
        self.focused_a11y_node = Some(a11y::DRAWING_CANVAS_NODE_ID);
        true
    }

    pub fn command_search_query(&self) -> &str {
        &self.command_search_query
    }

    pub fn set_command_search_query(&mut self, query: String) {
        self.command_search_query = query;
    }

    pub fn scroll_layer_into_view(&mut self, layer_id: u64) -> bool {
        let Some(idx) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.document.layers.iter().position(|l| l.id == layer_id))
        else {
            return false;
        };
        let target_y = idx as f32 * self.theme.layer_row_stride();
        self.sync_scroll_offset(scroll_keys::LAYERS, target_y)
    }

    pub fn canvas_view_info_rect(&self) -> Rect {
        let vp = self.last_viewport;
        let w = 96.0_f32;
        let h = 24.0_f32;
        if let Some(resolved) = &self.resolved {
            let s = resolved.status;
            if s.width >= 48.0 && s.height >= 16.0 {
                let bw = w.min(s.width);
                let bh = h.min(s.height);
                return Rect::new(
                    (s.x + s.width - bw - 4.0).max(s.x),
                    (s.y + s.height - bh - 2.0).max(s.y),
                    bw,
                    bh,
                );
            }
        }
        Rect::new(
            (vp[0] - w - 8.0).max(0.0),
            (vp[1] - h - 8.0).max(0.0),
            w.min(vp[0]),
            h.min(vp[1]),
        )
    }

    pub fn host_banner_rect(&self) -> Rect {
        host_banner_rect(self.last_viewport)
    }

    pub fn set_workspace_close_recovery(&mut self, open: bool) -> bool {
        let changed = self.workspace_close_recovery_open != open;
        self.workspace_close_recovery_open = open;
        if changed {
            self.pending_full_redraw = true;
        }
        changed
    }

    pub fn workspace_close_recovery_open(&self) -> bool {
        self.workspace_close_recovery_open
    }

    pub fn window_chrome(&self) -> WindowChromeState {
        self.window_chrome.chrome()
    }

    pub fn window_control_labels(&self) -> WindowControlLabels<Arc<str>> {
        if let Some(snap) = &self.snapshot {
            window_control_labels(&snap.settings.localization)
        } else {
            window_control_labels(&Localizer::shared(UiLanguage::English))
        }
    }

    pub fn set_window_chrome(&mut self, chrome: WindowChromeState) -> bool {
        let changed = self.window_chrome.set_chrome(chrome);
        if changed {
            self.pending_full_redraw = true;
        }
        changed
    }

    pub fn secondary_click(&mut self, pos: [f32; 2], _now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        if self.dismiss_all_popups() {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        self.window_chrome.clear_pending_move();
        if let Some((_, target, _)) = self.hits.hit_test(pos) {
            out.consumed = true;
            if matches!(target, HitTarget::HeaderDragRegion) {
                out.window_command = self.window_chrome.drag_region_secondary_click(pos);
            }
        }
        out
    }

    pub fn pending_close_confirm(&self) -> Option<(u32, &str)> {
        let snap = self.snapshot.as_ref()?;
        pending_close_confirm(&snap.host.requests)
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    pub fn set_platform(&mut self, platform: Platform) {
        if self.platform != platform {
            self.platform = platform;
            self.generations.theme_gen = self.generations.theme_gen.wrapping_add(1);
            self.generations.header_gen = self.generations.header_gen.wrapping_add(1);
        }
    }

    pub fn theme(&self) -> &UiTheme {
        &self.theme
    }

    pub fn property_nodes(&self) -> &ScenePropertyNodes {
        &self.property_nodes
    }

    pub fn group_transform(&self, group_id: u32) -> Option<TransformId> {
        self.property_nodes.group_transform(group_id)
    }

    pub fn collapsed_column_transform(&self, column_id: u32) -> Option<TransformId> {
        self.property_nodes.collapsed_column_transform(column_id)
    }

    pub fn drawer_transform(&self, drawer_key: u32) -> Option<TransformId> {
        self.property_nodes.drawer_transform(drawer_key)
    }

    pub fn bubble_transform(&self, bubble_id: u32) -> Option<TransformId> {
        self.property_nodes.bubble_transform(bubble_id)
    }

    pub fn scroll_transform(&self, key: ScrollKey) -> Option<TransformId> {
        self.property_nodes.scroll_transform(key)
    }

    pub fn slider_transform(&self, id: &SliderId) -> Option<TransformId> {
        self.property_nodes.slider_transform(id)
    }

    pub fn slider_binding(&self, id: &SliderId) -> Option<SliderTransformBinding> {
        self.property_nodes.slider_binding(id)
    }

    pub fn panel_slider_transform(&self, panel: Panel, id: &SliderId) -> Option<TransformId> {
        self.property_nodes.panel_slider_transform(panel, id)
    }

    pub fn panel_slider_binding(
        &self,
        panel: Panel,
        id: &SliderId,
    ) -> Option<SliderTransformBinding> {
        self.property_nodes.panel_slider_binding(panel, id)
    }

    pub fn layer_row_transform(&self, layer_id: u64) -> Option<TransformId> {
        self.property_nodes.layer_row_transform(layer_id)
    }

    pub fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        if let Some(binding) = self
            .workspace
            .active_direct_gesture(self.resolved.as_ref(), &self.property_nodes)
        {
            return Some(binding);
        }
        if let Some(binding) = self.bubbles.active_direct_gesture() {
            return Some(binding);
        }
        self.panels.active_direct_gesture()
    }

    fn live_scroll_hit_offsets(&self) -> Vec<ScrollHitOffset> {
        self.property_nodes
            .scrolls
            .iter()
            .map(|(&key, binding)| {
                let built = self.panels.built_scroll_offset(key);
                let current = self.scroll_offset(key).clamp(0.0, binding.max_scroll_y);
                ScrollHitOffset {
                    scroll_id: binding.scroll_id,
                    viewport_rect: binding.viewport_rect,
                    delta_y: built - current,
                }
            })
            .collect()
    }

    pub fn direct_scroll_targets(&self) -> Vec<DirectScrollTarget> {
        self.hits
            .iter()
            .filter_map(|(rect, target)| match target {
                HitTarget::ScrollArea {
                    key, max_scroll_y, ..
                } if *max_scroll_y > MIN_SCROLLABLE_EXTENT => {
                    let binding = self.property_nodes.scroll_binding(*key)?;
                    Some(DirectScrollTarget {
                        key: *key,
                        transform_id: binding.transform_id,
                        viewport_rect: *rect,
                        offset_y: self.scroll_offset(*key).clamp(0.0, *max_scroll_y),
                        max_scroll_y: *max_scroll_y,
                    })
                }
                _ => None,
            })
            .collect()
    }

    pub fn last_viewport(&self) -> [f32; 2] {
        self.last_viewport
    }

    pub fn hits(&self) -> &SceneHits {
        &self.hits
    }

    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> {
        self.panels.optimistic_slider(id)
    }

    pub fn set_slider_value(
        &mut self,
        id: &SliderId,
        value: f32,
        phase: ContactPhase,
        out: &mut UiEventOutcome,
    ) {
        let release_seq = (phase == ContactPhase::Up).then(|| self.next_action_seq());
        let resp = self.panels.set_slider_value(id, value, phase, release_seq);
        self.apply_event_response(resp, out);
    }

    pub fn active_menu_popup(&self) -> Option<&AppPopupModel> {
        self.active_menu_popup.as_ref()
    }

    pub fn active_tooltip_popup(&self) -> Option<&AppPopupModel> {
        self.active_tooltip_popup.as_ref()
    }

    pub fn inline_rename_editor(&self) -> Option<&InlineTextEditor> {
        self.panels.inline_rename_editor()
    }

    pub fn is_renaming_layer(&self) -> bool {
        self.panels.inline_rename_editor().is_some()
    }

    pub fn set_inline_rename_text(&mut self, text: &str) {
        let _ = self
            .panels
            .send_host_event(Panel::Layers, PanelHostEvent::SetInlineRenameText(text));
    }

    pub fn open_menu_popup(
        &mut self,
        menu: ApplicationMenu,
        anchor_rect: Rect,
        input_ns: u64,
    ) -> bool {
        let Some(snap) = self.snapshot.clone() else {
            return false;
        };
        let Some(model) = snap
            .application_menu(menu)
            .or_else(|| snap.application_menu(ApplicationMenu::File))
            .or_else(|| snap.application_menu(ApplicationMenu::Primary))
        else {
            return false;
        };
        let cancel_ev = PointerEvent {
            source: PointerSource::Mouse {
                button: MouseButton::Primary,
            },
            phase: PointerPhase::Cancel,
            pos: [anchor_rect.x, anchor_rect.y],
            viewport: self.last_viewport,
            now_ns: input_ns,
        };
        let mut ignored = UiEventOutcome::default();
        self.cancel_active_capture(&cancel_ev, &mut ignored);

        let id = self.next_popup_id;
        self.next_popup_id += 1;
        self.active_tooltip_popup = None;
        self.active_menu_popup = Some(menu_popup(
            id,
            menu,
            model,
            anchor_rect,
            &self.theme,
            input_ns,
        ));
        true
    }

    pub fn close_menu_popup(&mut self) -> bool {
        let cancel_ev = PointerEvent {
            source: PointerSource::Mouse {
                button: MouseButton::Primary,
            },
            phase: PointerPhase::Cancel,
            pos: [0.0, 0.0],
            viewport: self.last_viewport,
            now_ns: 0,
        };
        let mut ignored = UiEventOutcome::default();
        self.cancel_active_capture(&cancel_ev, &mut ignored);
        self.active_menu_popup.take().is_some()
    }

    pub fn open_tooltip_popup(
        &mut self,
        text: String,
        anchor_rect: Rect,
        input_ns: u64,
    ) -> bool {
        if self.active_menu_popup.is_some() || self.has_active_drag() {
            return false;
        }
        if let Some(existing) = &self.active_tooltip_popup {
            if matches!(&existing.kind, AppPopupKind::Tooltip { text: t } if t == &text)
                && (existing.anchor_rect.x - anchor_rect.x).abs() < 1.0
                && (existing.anchor_rect.y - anchor_rect.y).abs() < 1.0
            {
                return false;
            }
        }
        let id = self.next_popup_id;
        self.next_popup_id += 1;
        self.active_tooltip_popup = Some(tooltip_popup(
            id,
            text,
            anchor_rect,
            &self.theme,
            input_ns,
        ));
        true
    }

    pub fn close_tooltip_popup(&mut self) -> bool {
        self.active_tooltip_popup.take().is_some()
    }

    pub fn dismiss_top_popup(&mut self) -> bool {
        if self.active_menu_popup.take().is_some() {
            true
        } else {
            self.active_tooltip_popup.take().is_some()
        }
    }

    pub fn dismiss_all_popups(&mut self) -> bool {
        let a = self.active_menu_popup.take().is_some();
        let b = self.active_tooltip_popup.take().is_some();
        a || b
    }

    pub fn build_popup_scene(
        &self,
        popup: &AppPopupModel,
        dark_override: Option<bool>,
        scale: f32,
    ) -> SceneTransaction {
        let colors = self.resolved_colors(dark_override);
        paint_app_popup_scene(popup, &colors, &self.theme, scale)
    }

    pub fn popup_pointer_motion(&mut self, pos: [f32; 2]) -> bool {
        self.active_menu_popup
            .as_mut()
            .is_some_and(|p| p.set_hover(pos))
    }

    pub fn popup_pointer_click(&mut self, pos: [f32; 2]) -> UiEventOutcome {
        let Some(idx) = self.active_menu_popup.as_ref().and_then(|p| p.hit_item(pos)) else {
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
        let mut out = UiEventOutcome::default();
        let item = self
            .active_menu_popup
            .as_ref()
            .and_then(|p| p.items.get(index))
            .cloned();
        if let Some(item) = item {
            if item.enabled {
                if let Some(action) = item.action {
                    out.actions.push(action);
                }
                self.active_menu_popup = None;
                out.popup_changed = true;
                out.a11y_changed = true;
                out.needs_rebuild = true;
                out.consumed = true;
            }
        }
        out
    }

    pub fn pointer_hover(&mut self, pos: Option<[f32; 2]>, now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let next_hover = match pos {
            Some(pt) if self.active_menu_popup.is_none() && !self.has_active_drag() => {
                match self.hits.hit_test(pt) {
                    Some((_, HitTarget::WindowControl { button }, _)) => Some(*button),
                    _ => None,
                }
            }
            _ => None,
        };
        if self.window_chrome.hover(next_hover) {
            out.needs_rebuild = true;
            self.pending_full_redraw = true;
        }
        let Some(pt) = pos else {
            if self.close_tooltip_popup() {
                out.popup_changed = true;
                out.a11y_changed = true;
            }
            return out;
        };
        if self.active_menu_popup.is_some() || self.has_active_drag() {
            if self.close_tooltip_popup() {
                out.popup_changed = true;
                out.a11y_changed = true;
            }
            return out;
        }
        let maximized = self.window_chrome.chrome().maximized;
        let control_labels = self.window_control_labels();
        let scrolls = self.live_scroll_hit_offsets();
        let tip = self
            .hits
            .hit_test_scrolled(pt, &scrolls)
            .and_then(|(_, target, rect)| {
            let label = match target {
                HitTarget::WindowControl { button } => {
                    Some(control_labels.label_for(button, maximized).to_owned())
                }
                HitTarget::ZenButton => Some("Zen Mode".to_owned()),
                HitTarget::HeaderItem {
                    item: HeaderItem::Settings,
                    ..
                } => Some("Settings".to_owned()),
                HitTarget::HeaderItem {
                    item: HeaderItem::Fullscreen,
                    ..
                } => Some("Fullscreen".to_owned()),
                HitTarget::HeaderItem {
                    item: HeaderItem::Workspaces,
                    ..
                } => Some("Workspaces".to_owned()),
                HitTarget::ToolbarTile { control, .. } => Some(format!("{control:?}")),
                _ => None,
            }?;
            Some((label, rect))
        });
        match tip {
            Some((text, rect)) => {
                if self.open_tooltip_popup(text, rect, now_ns) {
                    out.popup_changed = true;
                    out.a11y_changed = true;
                }
            }
            None => {
                if self.close_tooltip_popup() {
                    out.popup_changed = true;
                    out.a11y_changed = true;
                }
            }
        }
        out
    }

    pub fn pointer_leave(&mut self, viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let event = PointerEvent {
            source: PointerSource::Mouse {
                button: MouseButton::Primary,
            },
            phase: PointerPhase::Leave,
            pos: [0.0, 0.0],
            viewport,
            now_ns,
        };
        let mut out = UiEventOutcome::default();
        if self.close_tooltip_popup() {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        self.cancel_active_capture(&event, &mut out);
        out
    }

    pub fn key_event(&mut self, key: &KeyPress, _now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        if self.workspace_close_recovery_open
            && (key.keysym == KEYSYM_ESCAPE || key.keysym == KEYSYM_RETURN)
        {
            out.workspace_close_recovery = Some(false);
            out.consumed = true;
            out.needs_rebuild = true;
            out.a11y_changed = true;
            return out;
        }
        if let Some((id, _)) = self.pending_close_confirm() {
            let decision = match key.keysym {
                KEYSYM_ESCAPE => Some(CloseDecision::Cancel),
                KEYSYM_RETURN => Some(CloseDecision::Save),
                _ => None,
            };
            if let Some(decision) = decision {
                out.close_confirm_response = Some((id, decision));
                out.consumed = true;
                out.needs_rebuild = true;
                out.a11y_changed = true;
                return out;
            }
        }
        if key.keysym == KEYSYM_ESCAPE && self.active_menu_popup.is_some() {
            self.active_menu_popup = None;
            out.popup_changed = true;
            out.a11y_changed = true;
            out.consumed = true;
            return out;
        }
        if let Some(search) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.command_search.as_ref().as_ref())
        {
            let entering_param = search.parameter.is_some();
            if key.keysym == KEYSYM_ESCAPE {
                out.actions.push(UiAction::CommandSearch {
                    action: CommandSearchAction::Back,
                });
                out.consumed = true;
                out.needs_rebuild = true;
                out.a11y_changed = true;
                return out;
            }
            if key.keysym == KEYSYM_RETURN || key.keysym == KEYSYM_KP_ENTER {
                out.actions.push(UiAction::CommandSearch {
                    action: CommandSearchAction::Commit {
                        text: self.command_search_query.clone(),
                    },
                });
                out.consumed = true;
                out.needs_rebuild = true;
                out.a11y_changed = true;
                return out;
            }
            if !entering_param && (key.keysym == KEYSYM_UP || key.keysym == KEYSYM_DOWN) {
                out.actions.push(UiAction::CommandSearch {
                    action: CommandSearchAction::Move {
                        delta: if key.keysym == KEYSYM_UP { -1 } else { 1 },
                    },
                });
                out.consumed = true;
                out.needs_rebuild = true;
                out.a11y_changed = true;
                return out;
            }
            if key.keysym == KEYSYM_BACKSPACE {
                self.command_search_query.pop();
                if !entering_param {
                    out.actions.push(UiAction::CommandSearch {
                        action: CommandSearchAction::Query {
                            text: self.command_search_query.clone(),
                        },
                    });
                }
                out.consumed = true;
                out.needs_rebuild = true;
                out.a11y_changed = true;
                return out;
            }
            if !key.modifiers.ctrl
                && !key.modifiers.alt
                && !key.modifiers.logo
                && !key.utf8.is_empty()
                && key.utf8.chars().all(|c| !c.is_control())
            {
                self.command_search_query.push_str(&key.utf8);
                if !entering_param {
                    out.actions.push(UiAction::CommandSearch {
                        action: CommandSearchAction::Query {
                            text: self.command_search_query.clone(),
                        },
                    });
                }
                out.consumed = true;
                out.needs_rebuild = true;
                out.a11y_changed = true;
                return out;
            }
        }
        if key.keysym == KEYSYM_ESCAPE
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.customization.drawer.is_some())
        {
            out.actions.push(UiAction::Customize {
                action: CustomizationAction::CloseExpanded,
            });
            out.consumed = true;
            out.needs_rebuild = true;
            out.a11y_changed = true;
            return out;
        }
        if !self.is_renaming_layer()
            && key.modifiers.ctrl
            && !key.modifiers.alt
            && !key.modifiers.logo
            && ((!key.modifiers.shift && matches!(key.keysym, 0x6b | 0x4b))
                || (key.modifiers.shift && matches!(key.keysym, 0x70 | 0x50)))
        {
            out.actions.push(UiAction::Invoke {
                command: CommandId::SearchCommands,
            });
            self.focused_a11y_node = Some(a11y::COMMAND_SEARCH_NODE_ID);
            out.consumed = true;
            out.needs_rebuild = true;
            out.a11y_changed = true;
            return out;
        }
        let mut ctx = PanelEventCtx {
            snapshot: self.snapshot.as_deref(),
            hits: &self.hits,
            scroll_offsets: &[],
            property_nodes: &self.property_nodes,
            scale: self.last_scale,
            next_action_seq: &mut self.next_action_seq,
        };
        let resp = self.panels.get_mut(Panel::Layers).handle_key(key, &mut ctx);
        self.apply_event_response(resp, &mut out);
        out
    }

    pub fn ime_event(&mut self, ime: &ImeEvent, _now_ns: u64) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let mut ctx = PanelEventCtx {
            snapshot: self.snapshot.as_deref(),
            hits: &self.hits,
            scroll_offsets: &[],
            property_nodes: &self.property_nodes,
            scale: self.last_scale,
            next_action_seq: &mut self.next_action_seq,
        };
        let resp = self.panels.get_mut(Panel::Layers).handle_ime(ime, &mut ctx);
        self.apply_event_response(resp, &mut out);
        out
    }

    pub fn ime_state(&mut self) -> ImeCursorState {
        self.panels.ime_state()
    }

    pub fn build_accessibility_tree(&self) -> accesskit::TreeUpdate {
        a11y::build_tree_update(self)
    }

    pub fn apply_accessibility_action(
        &mut self,
        req: accesskit::ActionRequest,
        now_ns: u64,
    ) -> UiEventOutcome {
        a11y::apply_accessibility_action(self, req, now_ns)
    }

    fn resolved_colors(&self, dark_override: Option<bool>) -> ResolvedColors {
        if let Some(snapshot) = &self.snapshot {
            let dark = dark_override.unwrap_or(snapshot.settings.theme == Theme::Dark);
            if dark == (snapshot.settings.theme == Theme::Dark) {
                colors_from_palette(&snapshot.settings.palette, dark)
            } else {
                colors_for_theme(
                    &snapshot.settings.settings,
                    if dark { Theme::Dark } else { Theme::Light },
                    snapshot.settings.platform,
                )
            }
        } else {
            let dark = dark_override.unwrap_or(true);
            colors_for_theme(
                &layer_ui::Settings::default(),
                if dark { Theme::Dark } else { Theme::Light },
                self.platform,
            )
        }
    }

    pub fn snapshot(&self) -> Option<&Arc<UiSnapshot>> {
        self.snapshot.as_ref()
    }

    pub fn resolved_layout(&self) -> Option<&ResolvedLayout> {
        self.resolved.as_ref()
    }

    pub fn header_geometry(&self) -> Option<&HeaderGeometry> {
        self.header_geometry.as_ref()
    }

    pub fn glass(&self) -> &GlassOwnership {
        &self.glass
    }

    pub fn motion(&self) -> &CompositorMotionState {
        &self.motion
    }

    pub fn has_active_drag(&self) -> bool {
        self.dispatcher.has_capture()
            || self.workspace.has_active_interaction()
            || self.bubbles.has_active_interaction()
            || self.panels.has_any_active_interaction()
    }

    pub fn has_pointer_capture(&self) -> bool {
        self.dispatcher.has_capture()
    }

    pub fn next_action_seq(&mut self) -> u64 {
        let seq = self.next_action_seq;
        self.next_action_seq += 1;
        seq
    }

    pub fn set_stamp_texture(&mut self, bubble_id: u32, texture_id: Option<u64>) -> bool {
        self.bubbles.set_stamp_texture(bubble_id, texture_id)
    }

    pub fn set_proof_texture_ready(&mut self, ready: bool) -> bool {
        self.panels
            .send_host_event(Panel::Proof, PanelHostEvent::SetProofTextureReady(ready))
            .needs_rebuild
    }

    pub fn set_layer_thumbnail(
        &mut self,
        layer_id: u64,
        mask: bool,
        revision: u64,
        texture_id: u64,
    ) -> bool {
        self.panels
            .send_host_event(
                Panel::Layers,
                PanelHostEvent::SetThumbnail {
                    layer_id,
                    mask,
                    revision,
                    texture_id,
                },
            )
            .needs_rebuild
    }

    pub fn scroll_offset(&self, key: ScrollKey) -> f32 {
        self.panels.scroll_offset(key)
    }

    pub fn sync_scroll_offset(&mut self, key: ScrollKey, offset_y: f32) -> bool {
        let max_y = self
            .property_nodes
            .scroll_binding(key)
            .map(|b| b.max_scroll_y);
        self.panels.sync_scroll_offset(key, offset_y, max_y)
    }

    pub fn scroll_event(
        &mut self,
        pos: [f32; 2],
        delta: [f32; 2],
        _now_ns: u64,
    ) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let Some((owner, key, scroll_id, transform_id, max_scroll_y, _rect)) =
            self.hits.hit_test_scroll(pos)
        else {
            return out;
        };
        let hit = HitTarget::ScrollArea {
            key,
            scroll_id,
            transform_id,
            max_scroll_y,
        };
        if let ComponentKey::Panel(panel) = owner {
            let mut ctx = PanelEventCtx {
                snapshot: self.snapshot.as_deref(),
                hits: &self.hits,
                scroll_offsets: &[],
                property_nodes: &self.property_nodes,
                scale: self.last_scale,
                next_action_seq: &mut self.next_action_seq,
            };
            let resp = self
                .panels
                .get_mut(panel)
                .handle_scroll(delta, &hit, &mut ctx);
            self.apply_event_response(resp, &mut out);
        }
        out
    }

    pub fn set_canvas_camera_moving(&mut self, moving: bool) -> bool {
        let changed = self.canvas_camera_moving != moving;
        self.canvas_camera_moving = moving;
        changed
    }

    pub fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        let changed = self.glass.ack_chrome_presented(rev);
        if changed {
            self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
        }
        changed
    }

    pub fn on_compositor_settled(&mut self, _now_ns: u64) -> bool {
        let handoff = self.next_chrome_rev();
        let mut changed = false;
        if !self.has_active_drag() && !self.drawers.has_animating() {
            changed |= self.glass.mark_all_moving_settled(handoff);
        }
        if changed {
            self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
        }
        changed
    }

    pub fn update_snapshot(&mut self, next: Arc<UiSnapshot>, now_ns: u64) -> bool {
        self.platform = next.settings.platform;
        let snap_changed = self
            .generations
            .update_from_snapshot(self.snapshot.as_deref(), &next);

        let (ws_reconciled, ws_tx) = self.workspace.reconcile(next.acked_action_seq);
        let bubble_tx = self.bubbles.reconcile(next.acked_action_seq);
        let panels_reconciled = self.panels.reconcile_all(&next, self.last_scale);
        let reconciled = ws_reconciled || bubble_tx.is_some();
        if let Some(tx) = ws_tx {
            self.motion.clear_local_offset(tx);
        }
        if let Some(tx) = bubble_tx {
            self.motion.clear_local_offset(tx);
        }
        if reconciled {
            let handoff = self.next_chrome_rev();
            if self.glass.mark_all_moving_settled(handoff) {
                self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
            }
        }

        let zen_now = next.layout.workspace.zen_mode;
        if self.snapshot.is_some() && zen_now != self.last_zen_mode {
            self.motion.start_opacity(OpacityAnim {
                id: self.zen_effect_id,
                from: if zen_now { 1.0 } else { 0.0 },
                to: if zen_now { 0.0 } else { 1.0 },
                start_ns: now_ns,
                duration_ns: ZEN_FADE_DURATION_NS,
            });
            for idx in 0..32u32 {
                self.glass.mark_moving(GlassSurfaceId::HeaderBar(idx));
            }
            self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
        }
        self.last_zen_mode = zen_now;

        self.drawers
            .sync_from_snapshot(&next, now_ns, &mut self.glass);

        for placement in next.bubble_placements.iter() {
            if let Some(tx) = self.property_nodes.bubble_transform(placement.id) {
                if placement.homing {
                    let prev_pos = self
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.bubble_placements.iter().find(|p| p.id == placement.id))
                        .map(|p| p.center)
                        .unwrap_or(placement.center);
                    self.motion.set_bubble_target(
                        placement.id,
                        tx,
                        prev_pos,
                        placement.center,
                        now_ns,
                    );
                    self.glass.mark_moving(GlassSurfaceId::Bubble(placement.id));
                    self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
                }
            }
        }

        match next.command_search.as_ref() {
            Some(search) => {
                let next_param_id = search.parameter.as_ref().map(|p| p.id.clone());
                if !self.command_search_was_open || next_param_id != self.command_search_param_id {
                    self.command_search_query = search
                        .parameter
                        .as_ref()
                        .and_then(|p| p.parameter.as_ref().map(|pm| pm.text.clone()))
                        .unwrap_or_else(|| search.query.clone());
                    self.command_search_param_id = next_param_id;
                    self.focused_a11y_node = Some(a11y::COMMAND_SEARCH_NODE_ID);
                }
                self.command_search_was_open = true;
            }
            None => {
                if self.command_search_was_open {
                    self.command_search_was_open = false;
                    self.command_search_query.clear();
                    self.command_search_param_id = None;
                    if self.focused_a11y_node == Some(a11y::COMMAND_SEARCH_NODE_ID) {
                        self.focused_a11y_node = Some(a11y::DRAWING_CANVAS_NODE_ID);
                    }
                }
            }
        }

        self.snapshot = Some(next);
        snap_changed || reconciled || panels_reconciled
    }

    pub fn pointer_event(
        &mut self,
        phase: ContactPhase,
        button: PointerButton,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> UiEventOutcome {
        let event = PointerEvent {
            source: PointerSource::Mouse {
                button: map_button(button),
            },
            phase: map_phase(phase),
            pos,
            viewport,
            now_ns,
        };
        self.dispatch_pointer_event(event)
    }

    pub fn touch_event(
        &mut self,
        touch_id: u64,
        phase: ContactPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> UiEventOutcome {
        let event = PointerEvent {
            source: PointerSource::Touch { id: touch_id },
            phase: map_phase(phase),
            pos,
            viewport,
            now_ns,
        };
        self.dispatch_pointer_event(event)
    }

    pub fn pen_event(
        &mut self,
        phase: ContactPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
    ) -> UiEventOutcome {
        let event = PointerEvent {
            source: PointerSource::Pen,
            phase: map_phase(phase),
            pos,
            viewport,
            now_ns,
        };
        self.dispatch_pointer_event(event)
    }

    fn dispatch_pointer_event(&mut self, event: PointerEvent) -> UiEventOutcome {
        let mut out = UiEventOutcome::default();
        let mut hit_for_down: Option<(ComponentKey, HitTarget, Rect)> = None;

        let scrolls = self.live_scroll_hit_offsets();
        if event.phase == PointerPhase::Down {
            if self.close_tooltip_popup() {
                out.popup_changed = true;
                out.a11y_changed = true;
            }
            let hit = self
                .hits
                .hit_test_owned_scrolled(event.pos, &scrolls)
                .map(|(_, owner, target, rect)| (owner, target, rect));
            let prev_open_menu = self.active_menu_popup.as_ref().and_then(|p| match &p.kind {
                AppPopupKind::Menu { menu, .. } => Some(*menu),
                AppPopupKind::Tooltip { .. } => None,
            });
            if prev_open_menu.is_some() {
                self.close_menu_popup();
                out.popup_changed = true;
                out.a11y_changed = true;
                out.consumed = true;
                if let Some((_, HitTarget::HeaderMenuButton { menu }, hit_rect)) = hit {
                    if prev_open_menu != Some(menu)
                        && self.open_menu_popup(menu, hit_rect, event.now_ns)
                    {
                        out.popup_changed = true;
                        out.a11y_changed = true;
                    }
                }
                return out;
            }
            if !matches!(hit.as_ref().map(|(_, t, _)| t), Some(HitTarget::HeaderDragRegion)) {
                self.window_chrome.clear_drag_click();
            }
            match hit.as_ref().map(|(_, t, _)| t) {
                Some(HitTarget::DrawingTab { id }) => {
                    self.pressed_header = Some(PressedHeaderControl::DrawingTab(id.clone()));
                    out.consumed = true;
                    return out;
                }
                Some(HitTarget::WorkspaceSwitch { id }) => {
                    self.pressed_header = Some(PressedHeaderControl::WorkspaceSwitch(id.clone()));
                    out.consumed = true;
                    return out;
                }
                Some(HitTarget::HeaderDragRegion) => {
                    out.window_command = self.window_chrome.drag_region_down(event.pos, event.now_ns);
                    out.consumed = true;
                    return out;
                }
                Some(HitTarget::WindowControl { button }) => {
                    self.window_chrome.button_down(*button);
                    out.consumed = true;
                    out.needs_rebuild = true;
                    return out;
                }
                Some(HitTarget::CloseConfirmBackdrop) => {
                    if let Some((id, _)) = self.pending_close_confirm() {
                        out.close_confirm_response = Some((id, CloseDecision::Cancel));
                        out.consumed = true;
                        out.needs_rebuild = true;
                        out.a11y_changed = true;
                    }
                    return out;
                }
                Some(HitTarget::CloseConfirmAction { id, decision }) => {
                    out.close_confirm_response = Some((*id, *decision));
                    out.consumed = true;
                    out.needs_rebuild = true;
                    out.a11y_changed = true;
                    return out;
                }
                Some(HitTarget::WorkspaceCloseRecoveryBackdrop) => {
                    out.workspace_close_recovery = Some(false);
                    out.consumed = true;
                    out.needs_rebuild = true;
                    out.a11y_changed = true;
                    return out;
                }
                Some(HitTarget::WorkspaceCloseRecoveryAction { discard }) => {
                    out.workspace_close_recovery = Some(*discard);
                    out.consumed = true;
                    out.needs_rebuild = true;
                    out.a11y_changed = true;
                    return out;
                }
                Some(HitTarget::CommandSearchBackdrop | HitTarget::CommandSearchClose) => {
                    out.actions.push(UiAction::CommandSearch {
                        action: CommandSearchAction::Close,
                    });
                    out.consumed = true;
                    out.needs_rebuild = true;
                    out.a11y_changed = true;
                    return out;
                }
                Some(HitTarget::CommandSearchInput) => {
                    self.focused_a11y_node = Some(a11y::COMMAND_SEARCH_NODE_ID);
                    out.consumed = true;
                    out.a11y_changed = true;
                    return out;
                }
                Some(HitTarget::CommandSearchResult { id, enabled, .. }) => {
                    if *enabled {
                        let value = self
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.command_search.as_ref().as_ref())
                            .and_then(|cs| cs.parameter.as_ref())
                            .map(|_| self.command_search_query.clone());
                        out.actions.push(UiAction::CommandSearch {
                            action: CommandSearchAction::Execute {
                                id: id.clone(),
                                value,
                            },
                        });
                        out.needs_rebuild = true;
                        out.a11y_changed = true;
                    }
                    out.consumed = true;
                    return out;
                }
                Some(HitTarget::CanvasBarAction {
                    context,
                    action,
                    enabled,
                    ..
                }) => {
                    if *enabled {
                        out.actions.push(UiAction::CanvasBarEdit {
                            context: *context,
                            action: Box::new(action.clone()),
                        });
                        out.needs_rebuild = true;
                        out.a11y_changed = true;
                    }
                    out.consumed = true;
                    return out;
                }
                _ => {}
            }
            let clicked_rename_input = hit
                .as_ref()
                .is_some_and(|(_, t, _)| matches!(t, HitTarget::LayerRenameInput { .. }));
            if self.panels.inline_rename_editor().is_some() && !clicked_rename_input {
                let commit_resp = self
                    .panels
                    .send_host_event(Panel::Layers, PanelHostEvent::CommitInlineRename);
                self.apply_event_response(commit_resp, &mut out);
            }
            if hit.is_none() && self.focus_canvas() {
                out.a11y_changed = true;
            }
            hit_for_down = hit;
        } else if event.phase == PointerPhase::Move {
            if self.pressed_header.is_some() {
                out.consumed = true;
                return out;
            }
            if let Some(cmd) = self.window_chrome.drag_region_move(event.pos) {
                out.consumed = true;
                out.window_command = cmd;
                return out;
            }
            let over_button = match self.hits.hit_test(event.pos) {
                Some((_, HitTarget::WindowControl { button }, _)) => Some(*button),
                _ => None,
            };
            if let Some(changed) = self.window_chrome.button_move(over_button) {
                out.consumed = true;
                out.needs_rebuild = changed;
                return out;
            }
        } else if event.phase == PointerPhase::Up {
            if let Some(pressed) = self.pressed_header.take() {
                match (pressed, self.hits.hit_test(event.pos).map(|(_, t, _)| t)) {
                    (
                        PressedHeaderControl::DrawingTab(id),
                        Some(HitTarget::DrawingTab { id: up_id }),
                    ) if *up_id == id => {
                        out.select_drawing_tab = Some(id);
                    }
                    (
                        PressedHeaderControl::WorkspaceSwitch(id),
                        Some(HitTarget::WorkspaceSwitch { id: up_id }),
                    ) if *up_id == id => {
                        out.actions.push(UiAction::WorkspaceManager {
                            command: layer_ui::WorkspaceCommand::Switch { id },
                        });
                    }
                    _ => {}
                }
                out.consumed = true;
                return out;
            }
            if self.window_chrome.drag_region_up() {
                out.consumed = true;
                return out;
            }
            let over_button = match self.hits.hit_test(event.pos) {
                Some((_, HitTarget::WindowControl { button }, _)) => Some(*button),
                _ => None,
            };
            if let Some(cmd) = self.window_chrome.button_up(over_button) {
                out.consumed = true;
                out.needs_rebuild = true;
                out.window_command = cmd;
                return out;
            }
        } else if matches!(event.phase, PointerPhase::Cancel | PointerPhase::Leave) {
            if self.pressed_header.take().is_some() {
                out.consumed = true;
                return out;
            }
            let (consumed, needs_rebuild) = self.window_chrome.cancel();
            if consumed {
                out.consumed = true;
                out.needs_rebuild = needs_rebuild;
                return out;
            }
        }

        let mut pending_menu_open: Option<(ApplicationMenu, Rect)> = None;
        let snapshot = self.snapshot.as_deref();
        let resolved = self.resolved.as_ref();
        let hits = &self.hits;
        let group_tabs = &self.group_tabs;
        let property_nodes = &self.property_nodes;
        let last_scale = self.last_scale;
        let next_action_seq = &mut self.next_action_seq;
        let header = &mut self.header;
        let workspace = &mut self.workspace;
        let bubbles = &mut self.bubbles;
        let panels = &mut self.panels;
        let glass = &mut self.glass;

        let resp = self.dispatcher.dispatch_pointer(
            event,
            |_| hit_for_down.as_ref().map(|(owner, _, _)| *owner),
            |owner, ev| {
                let target_and_rect = if ev.phase == PointerPhase::Down {
                    hit_for_down
                        .as_ref()
                        .map(|(_, target, rect)| (Some(target), *rect))
                        .unwrap_or((None, Rect::ZERO))
                } else {
                    (None, Rect::ZERO)
                };
                match owner {
                    ComponentKey::Header => {
                        let outcome =
                            header.handle_pointer(ev, target_and_rect.0, target_and_rect.1);
                        if outcome.open_menu.is_some() {
                            pending_menu_open = outcome.open_menu;
                        }
                        outcome.response
                    }
                    ComponentKey::Workspace => workspace.handle_pointer(
                        ev,
                        target_and_rect.0,
                        snapshot,
                        resolved,
                        group_tabs,
                        property_nodes,
                        glass,
                        next_action_seq,
                    ),
                    ComponentKey::Bubble(_) => bubbles.handle_pointer(
                        ev,
                        target_and_rect.0,
                        snapshot,
                        property_nodes,
                        glass,
                        next_action_seq,
                    ),
                    ComponentKey::Panel(panel) => {
                        let mut ctx = PanelEventCtx {
                            snapshot,
                            hits,
                            scroll_offsets: &scrolls,
                            property_nodes,
                            scale: last_scale,
                            next_action_seq,
                        };
                        panels
                            .get_mut(panel)
                            .handle_pointer(ev, target_and_rect.0, &mut ctx)
                    }
                }
            },
        );

        let settling_glass = resp.glass_changed
            && matches!(
                event.phase,
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave
            );
        self.apply_event_response(resp, &mut out);
        if settling_glass {
            let handoff = self.next_chrome_rev();
            self.glass.mark_all_moving_settled(handoff);
            self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
        }

        if let Some((menu, anchor)) = pending_menu_open {
            if self.open_menu_popup(menu, anchor, event.now_ns) {
                out.popup_changed = true;
                out.a11y_changed = true;
            }
        }

        out
    }

    fn cancel_active_capture(&mut self, event: &PointerEvent, out: &mut UiEventOutcome) {
        let snapshot = self.snapshot.as_deref();
        let hits = &self.hits;
        let property_nodes = &self.property_nodes;
        let last_scale = self.last_scale;
        let next_action_seq = &mut self.next_action_seq;
        let workspace = &mut self.workspace;
        let bubbles = &mut self.bubbles;
        let panels = &mut self.panels;

        let resp = self.dispatcher.cancel_active(|owner| match owner {
            ComponentKey::Header => EventResponse::default(),
            ComponentKey::Workspace => workspace.cancel_interaction(event),
            ComponentKey::Bubble(_) => bubbles.cancel_interaction(event),
            ComponentKey::Panel(panel) => {
                let mut ctx = PanelEventCtx {
                    snapshot,
                    hits,
                    scroll_offsets: &[],
                    property_nodes,
                    scale: last_scale,
                    next_action_seq,
                };
                panels.get_mut(panel).cancel_interaction(&mut ctx)
            }
        });
        let settle = resp.glass_changed;
        self.apply_event_response(resp, out);
        if settle {
            let handoff = self.next_chrome_rev();
            self.glass.mark_all_moving_settled(handoff);
            self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
        }
    }

    fn apply_event_response(&mut self, resp: EventResponse<AppMsg>, out: &mut UiEventOutcome) {
        for msg in resp.messages {
            match msg {
                AppMsg::Ui(action) => out.actions.push(action),
                AppMsg::Proof(action) => out.proof_actions.push(action),
            }
        }
        if let Some(update) = resp.scroll_update {
            out.scroll_update = Some(update);
        }
        if let Some(key) = resp.cancel_scroll_fling {
            self.motion.cancel_scroll_fling(key);
            out.cancel_scroll_fling = Some(key);
        }
        if let Some((tx, offset)) = resp.compositor_override {
            self.motion.set_local_offset(tx, offset);
            out.compositor_override = Some((tx, offset));
        }
        if let Some(tx) = resp.clear_compositor_override {
            self.motion.clear_local_offset(tx);
            out.clear_compositor_override = Some(tx);
        }
        if let Some(fling) = resp.start_scroll_fling {
            self.motion.start_scroll_fling(fling);
            out.start_scroll_fling = Some(fling);
        }
        if resp.glass_changed {
            self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
            out.glass_changed = true;
        }
        if resp.start_window_move {
            out.window_command.get_or_insert(WindowCommand::StartMove);
        }
        out.needs_rebuild |= resp.needs_rebuild;
        out.popup_changed |= resp.popup_changed;
        out.ime_changed |= resp.ime_changed;
        out.a11y_changed |= resp.a11y_changed;
        out.consumed |= resp.consumed;
    }

    pub fn build_scene(
        &mut self,
        viewport: [f32; 2],
        scale: f32,
        dark_override: Option<bool>,
        now_ns: u64,
    ) -> BuiltScene {
        self.build_scene_inner(viewport, scale, dark_override, now_ns, None)
    }

    pub fn build_scene_with_inventory(
        &mut self,
        viewport: [f32; 2],
        scale: f32,
        dark_override: Option<bool>,
        now_ns: u64,
    ) -> (BuiltScene, WorkspaceInventory) {
        let mut inventory = WorkspaceInventory::new(viewport, scale, [0.0; 4]);
        let built = self.build_scene_inner(
            viewport,
            scale,
            dark_override,
            now_ns,
            Some(&mut inventory),
        );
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
        self.last_viewport = viewport;
        self.last_scale = scale;

        let chrome = self.window_chrome.chrome();
        let hovered_control = self.window_chrome.hovered_button();
        let active_pressed_control = self.window_chrome.active_pressed_button();
        let mut transforms = self.allocator.build_tree();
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

        let zen_opacity = self
            .snapshot
            .as_ref()
            .map_or(1.0, |s| if s.layout.workspace.zen_mode { 0.0 } else { 1.0 });
        let zen_effect = effects.push(Some(EffectId(0)), zen_opacity);
        self.zen_effect_id = zen_effect;

        self.damage.begin_frame();
        let snapshot_missing = self.snapshot.is_none();

        if let Some(snapshot) = self.snapshot.clone() {
            let dark = dark_override.unwrap_or(snapshot.settings.theme == Theme::Dark);
            let colors = if dark == (snapshot.settings.theme == Theme::Dark) {
                colors_from_palette(&snapshot.settings.palette, dark)
            } else {
                colors_for_theme(
                    &snapshot.settings.settings,
                    if dark { Theme::Dark } else { Theme::Light },
                    snapshot.settings.platform,
                )
            };

            let optimistic_layout_owned = self.workspace.optimistic_layout().cloned();
            let effective_layout: &DockLayout = optimistic_layout_owned
                .as_ref()
                .unwrap_or(&snapshot.layout.workspace.layout);

            let header_geom =
                resolve_header_geometry_with_chrome(&snapshot, viewport[0], chrome, &self.theme);

            let mut resolved = if let Some(opt_layout) = optimistic_layout_owned.as_ref() {
                LayoutResolveInput::from(opt_layout.clone())
                    .with_phone(snapshot.layout.phone.clone())
                    .resolve(viewport)
                    .with_panel_bridges()
            } else {
                snapshot.layout_input.resolve(viewport).with_panel_bridges()
            };
            self.panel_vectors.resolve(&mut resolved, scale);
            if let Some(inv) = inventory.as_deref_mut() {
                inv.viewport = viewport;
                inv.scale = scale;
                inv.work_area = [
                    resolved.work_area.x,
                    resolved.work_area.y,
                    resolved.work_area.width,
                    resolved.work_area.height,
                ];
            }

            let prev_glass_rev = self.chrome_rev_counter;
            let mut next_rev = self.chrome_rev_counter.max(self.glass.chrome_presented() + 1);
            let drawer_progress = self.drawers.step_animations(now_ns, &mut self.glass, || {
                let r = next_rev;
                next_rev += 1;
                r
            });
            if next_rev != prev_glass_rev {
                self.chrome_rev_counter = next_rev;
                self.generations.glass_gen = self.generations.glass_gen.wrapping_add(1);
            }

            let panel_input = PanelRenderInput {
                optimistic_sdr: self.panels.optimistic_sdr(),
            };
            let want_inventory = inventory.is_some();

            let mut splice = SubtreeSpliceTarget {
                scene: ctk::SubtreeSpliceTarget {
                    transforms: &mut transforms,
                    clips: &mut clips,
                    scrolls: &mut scrolls,
                    list: &mut list,
                    hits: &mut hits.0,
                    still_backdrops: &mut still_backdrops,
                },
                panel_output: &mut panel_output,
                property_nodes: &mut property_nodes,
                group_tabs: &mut group_tabs,
                inventory,
            };

            let header_key = HeaderCacheKey {
                header_gen: self.generations.header_gen,
                theme_gen: self.generations.theme_gen,
                glass_gen: self.generations.glass_gen,
                viewport_w_bits: viewport[0].to_bits(),
                scale_bits: scale.to_bits(),
                dark,
                zen_mode: snapshot.layout.workspace.zen_mode,
                zen_effect,
                chrome,
                hovered_control,
                pressed_control: active_pressed_control,
                colors,
            };
            let header_subtree = self.header.ensure_built(
                header_key,
                &snapshot,
                &header_geom,
                chrome,
                hovered_control,
                active_pressed_control,
                &colors,
                &self.theme,
                &self.glass,
                zen_effect,
                viewport,
                scale,
            );
            splice.splice_subtree(header_subtree, [0.0, 0.0], None, None);
            self.damage
                .record_subtree(SubtreeKey::Header, header_subtree, [0.0, 0.0], &self.theme);

            self.workspace.assemble(
                &snapshot,
                effective_layout,
                &resolved,
                &colors,
                &self.theme,
                &self.glass,
                &self.generations,
                zen_effect,
                panel_input,
                &mut self.panels,
                viewport,
                chrome.outer_corner_radius,
                scale,
                want_inventory,
                &mut self.allocator,
                &mut splice,
                &mut self.damage,
            );

            self.drawers.assemble(
                &snapshot,
                effective_layout,
                viewport,
                scale,
                &colors,
                &self.theme,
                &self.glass,
                &self.generations,
                zen_effect,
                &drawer_progress,
                panel_input,
                &mut self.panels,
                &mut self.allocator,
                &mut splice,
                &mut self.damage,
            );

            self.bubbles.assemble(
                &snapshot,
                &colors,
                &self.theme,
                &self.glass,
                &self.generations,
                &self.motion,
                viewport,
                scale,
                &mut self.allocator,
                &mut splice,
                &mut self.damage,
            );

            for (&key, binding) in &panel_output.scroll_bindings {
                self.panels.on_scroll_built(key, *binding);
                self.motion.rebind_scroll_fling(
                    key,
                    binding.scroll_id,
                    binding.transform_id,
                    binding.max_scroll_y,
                );
            }
            if let Some(rect) = panel_output.inline_rename_rect {
                let _ = self.panels.send_host_event(
                    Panel::Layers,
                    PanelHostEvent::SetInlineRenameRect { rect, scale },
                );
            }

            let work_area = resolved.work_area;
            self.header_geometry = Some(header_geom);
            self.resolved = Some(resolved);
            self.group_tabs = group_tabs;
            self.property_nodes = property_nodes.clone();

            paint_host_overlays(
                &snapshot,
                self.workspace_close_recovery_open,
                &self.command_search_query,
                work_area,
                viewport,
                &colors,
                &mut list,
                &mut hits,
            );
        } else {
            let dark = dark_override.unwrap_or(true);
            let colors = colors_for_theme(
                &layer_ui::Settings::default(),
                if dark { Theme::Dark } else { Theme::Light },
                self.platform,
            );
            let header_size = layer_ui::HeaderSize::Small;
            let header_strip = Rect::new(0.0, 0.0, viewport[0], header_size.height());
            if !header_strip.is_empty() {
                hits.push(
                    header_strip,
                    true,
                    None,
                    ComponentKey::Header,
                    HitTarget::HeaderDragRegion,
                );
            }
            let inset = self.theme.header_fallback_inset;
            let fallback_rect = Rect::new(
                inset,
                inset,
                (viewport[0] - inset * 2.0).max(64.0),
                self.theme.header_fallback_height,
            );
            let radii = Radii::uniform(self.theme.surface_radius);
            list.push(ctk_scene::DrawCmd::GlassPanel {
                rect: fallback_rect,
                radii,
                tint: colors.chip_glass,
                border_color: colors.border,
                border_width: self.theme.border_standard,
                mode: ctk_scene::GlassMode::StillCanvasBlur,
                transform: TransformId(0),
                clip: None,
                effect: EffectId(0),
            });
            still_backdrops.push(StillBackdropRect {
                rect: fallback_rect,
                radii,
            });
            let buttons = ctk::paint_window_controls(
                window_control_metrics(header_size),
                viewport[0],
                chrome,
                hovered_control,
                active_pressed_control,
                WindowControlColors {
                    fill: colors.chip_glass,
                    border: colors.border,
                    icon: colors.text,
                },
                EffectId(0),
                &mut list,
            );
            for (button, rect) in buttons {
                hits.push(
                    rect,
                    true,
                    None,
                    ComponentKey::Header,
                    HitTarget::WindowControl { button },
                );
            }
            self.property_nodes = property_nodes.clone();
        }

        if chrome.outer_corner_radius > 0.0 {
            let vp_rect = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
            for entry in &mut still_backdrops {
                let clipped = entry.rect.intersect(vp_rect);
                if clipped.is_empty() {
                    entry.rect = Rect::ZERO;
                } else {
                    entry.rect = clipped;
                    entry.radii = concentric_window_radii(
                        clipped,
                        entry.radii,
                        viewport,
                        chrome.outer_corner_radius,
                    );
                }
            }
            still_backdrops.retain(|entry| !entry.rect.is_empty());
        }

        transforms.resolve();
        effects.resolve();
        let hit_regions = hits.to_hit_test_regions();
        self.hits = hits;

        let dark_effective = self.snapshot.as_ref().map_or_else(
            || dark_override.unwrap_or(true),
            |s| dark_override.unwrap_or(s.settings.theme == Theme::Dark),
        );
        let overlay_key = overlay_fingerprint(
            self.snapshot.as_deref(),
            self.workspace_close_recovery_open,
            &self.command_search_query,
        );
        let overlay_changed = overlay_key != self.last_overlay_key;
        self.last_overlay_key = overlay_key;
        let force_full = snapshot_missing
            || std::mem::take(&mut self.pending_full_redraw)
            || overlay_changed;
        let surface_key = SurfaceDamageKey {
            viewport_bits: [viewport[0].to_bits(), viewport[1].to_bits()],
            scale_bits: scale.to_bits(),
            dark: dark_effective,
            chrome,
        };
        let (full_redraw, dirty_rects) =
            self.damage
                .finish_frame(surface_key, zen_opacity, viewport, force_full);

        let mut scene = SceneTransaction {
            display_list: list,
            transforms,
            clips,
            effects,
            scrolls,
            hit_regions,
            dirty_rects,
            full_redraw,
        };

        if self.motion.is_active() {
            let mut motion_copy = self.motion.clone();
            let step = motion_copy.apply_and_step(now_ns, &mut scene);
            if !step.dirty_rects.is_empty() && !scene.full_redraw {
                scene.dirty_rects.extend(step.dirty_rects);
            }
        }

        let need_full_cache = self.glass.need_full_cache()
            || self.drawers.has_animating()
            || self.motion.is_active();
        let need_subsurface_sync = self.glass.need_subsurface_sync(self.canvas_camera_moving);

        BuiltScene {
            scene,
            still_backdrops,
            need_full_cache,
            need_subsurface_sync,
            motion: self.motion.clone(),
            zen_effect,
            requested_thumbnails: panel_output.requested_thumbnails,
            navigator_overviews: panel_output.navigator_overviews,
            property_nodes,
        }
    }

    pub fn query_target(&self, name: &str) -> Option<[f32; 4]> {
        let rect = match name {
            "window:minimize" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::WindowControl {
                        button: WindowControlButton::Minimize
                    }
                )
            }),
            "window:maximize" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::WindowControl {
                        button: WindowControlButton::Maximize
                    }
                )
            }),
            "window:close" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::WindowControl {
                        button: WindowControlButton::Close
                    }
                )
            }),
            "header:drag" => self
                .hits
                .find_rect(|t| matches!(t, HitTarget::HeaderDragRegion)),
            "close-confirm:cancel" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::CloseConfirmAction {
                        decision: CloseDecision::Cancel,
                        ..
                    }
                )
            }),
            "close-confirm:discard" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::CloseConfirmAction {
                        decision: CloseDecision::Discard,
                        ..
                    }
                )
            }),
            "close-confirm:save" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::CloseConfirmAction {
                        decision: CloseDecision::Save,
                        ..
                    }
                )
            }),
            "workspace-close:keep-open" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::WorkspaceCloseRecoveryAction { discard: false }
                )
            }),
            "workspace-close:discard" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::WorkspaceCloseRecoveryAction { discard: true }
                )
            }),
            "command-search" => self
                .hits
                .find_rect(|t| matches!(t, HitTarget::CommandSearchInput)),
            "canvas-view-info" => Some(self.canvas_view_info_rect()),
            "zen" => self.hits.find_rect(|t| matches!(t, HitTarget::ZenButton)),
            "menu:main" => self
                .hits
                .find_rect(|t| {
                    matches!(
                        t,
                        HitTarget::HeaderMenuButton {
                            menu: ApplicationMenu::Primary
                        }
                    )
                })
                .or_else(|| {
                    self.hits.find_rect(|t| {
                        matches!(
                            t,
                            HitTarget::HeaderMenuButton {
                                menu: ApplicationMenu::File
                            }
                        )
                    })
                }),
            "popup:menu" => self.active_menu_popup.as_ref().map(|p| {
                p.placed_rect(Rect::new(0.0, 0.0, self.last_viewport[0], self.last_viewport[1]))
            }),
            "popup:tooltip" => self.active_tooltip_popup.as_ref().map(|p| {
                p.placed_rect(Rect::new(0.0, 0.0, self.last_viewport[0], self.last_viewport[1]))
            }),
            "layer-rename-input" => self
                .hits
                .find_rect(|t| matches!(t, HitTarget::LayerRenameInput { .. }))
                .or_else(|| self.inline_rename_editor().map(|e| e.box_rect)),
            other if other.starts_with("menu:") => {
                let target_menu = match other.strip_prefix("menu:")? {
                    "file" => ApplicationMenu::File,
                    "edit" => ApplicationMenu::Edit,
                    "image" => ApplicationMenu::Image,
                    "layer" => ApplicationMenu::Layer,
                    "select" => ApplicationMenu::Select,
                    "filter" => ApplicationMenu::Filter,
                    "view" => ApplicationMenu::View,
                    "window" => ApplicationMenu::Window,
                    "primary" => ApplicationMenu::Primary,
                    _ => return None,
                };
                self.hits.find_rect(
                    |t| matches!(t, HitTarget::HeaderMenuButton { menu } if *menu == target_menu),
                )
            }
            "slider:size" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::Slider {
                        id: SliderId::ToolbarSize(_) | SliderId::ToolSetting("size"),
                        ..
                    }
                )
            }),
            "slider:opacity" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::Slider {
                        id: SliderId::ToolbarStrength(_)
                            | SliderId::ToolSetting("opacity" | "flow" | "strength"),
                        ..
                    }
                )
            }),
            "slider:layer-opacity" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::Slider {
                        id: SliderId::LayerOpacity(_),
                        ..
                    }
                )
            }),
            "list:brushes" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::ScrollArea {
                        key,
                        ..
                    } if *key == scroll_keys::BRUSHES
                )
            }),
            "list:layers" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::ScrollArea {
                        key,
                        ..
                    } if *key == scroll_keys::LAYERS
                )
            }),
            "proof:dial" => self
                .hits
                .find_rect(|t| matches!(t, HitTarget::ProofDial { .. })),
            "color:wheel" => self.hits.find_map(|t| match t {
                HitTarget::ColorWheelStage { wheel_rect, .. } => Some(*wheel_rect),
                _ => None,
            }),
            "color:hdr-arc" => self.hits.find_map(|t| match t {
                HitTarget::ColorWheelStage {
                    stage_rect,
                    hdr_range: Some(_),
                    ..
                } => Some(*stage_rect),
                _ => None,
            }),
            "color:fg" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::CircleActionButton {
                        action: UiAction::Color {
                            action: ColorAction::Select {
                                slot: ColorSlot::Foreground
                            }
                        }
                    }
                )
            }),
            "color:bg" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::CircleActionButton {
                        action: UiAction::Color {
                            action: ColorAction::Select {
                                slot: ColorSlot::Background
                            }
                        }
                    }
                )
            }),
            "color:transparent" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::CircleActionButton {
                        action: UiAction::Color {
                            action: ColorAction::Select {
                                slot: ColorSlot::Transparent
                            }
                        }
                    }
                )
            }),
            "color:swap" => self.hits.find_rect(|t| {
                matches!(
                    t,
                    HitTarget::CircleActionButton {
                        action: UiAction::Color {
                            action: ColorAction::Swap
                        }
                    }
                )
            }),
            "navigator:overview" => self
                .hits
                .find_rect(|t| matches!(t, HitTarget::NavigatorOverview { .. })),
            other if other.starts_with("layer-row:") => {
                let id: u64 = other.strip_prefix("layer-row:")?.parse().ok()?;
                self.hits
                    .find_rect(|t| matches!(t, HitTarget::LayerRow { id: rid, .. } if *rid == id))
            }
            "edge:right-column" => {
                let resolved = self.resolved.as_ref()?;
                let middle = resolved.work_area.x + resolved.work_area.width * 0.5;
                let divider = resolved
                    .dividers
                    .iter()
                    .filter(|d| {
                        d.band
                            && !d.fixed
                            && d.bounds.height > d.bounds.width
                            && d.bounds.x > middle
                    })
                    .min_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x))?;
                Some(Rect::new(
                    divider.bounds.x,
                    divider.bounds.y,
                    divider.bounds.width.max(6.0),
                    divider.bounds.height,
                ))
            }
            "drawer" => self
                .hits
                .find_rect(|t| matches!(t, HitTarget::DrawerBody { .. })),
            other if other.starts_with("drawer:") => {
                let panel_name = other.strip_prefix("drawer:")?;
                let panel = parse_panel_name(panel_name)?;
                self.hits
                    .find_rect(
                        |t| matches!(t, HitTarget::GroupGrip { panel: p, .. } if *p == panel),
                    )
                    .or_else(|| {
                        self.hits.find_rect(|t| {
                            matches!(
                                t,
                                HitTarget::CollapsedColumnIcon { panel: p, .. } if *p == panel
                            )
                        })
                    })
            }
            other if other.starts_with("group-grip:") => {
                let panel_name = other.strip_prefix("group-grip:")?;
                let panel = parse_panel_name(panel_name)?;
                let resolved = self.resolved.as_ref()?;
                let group = resolved
                    .groups
                    .iter()
                    .find(|g| g.panels.contains(&panel))?;
                self.hits.find_rect(|t| {
                    matches!(t, HitTarget::GroupGrip { group: gid, .. } if *gid == group.id)
                })
            }
            other if other.starts_with("grip:") => {
                let panel_name = other.strip_prefix("grip:")?;
                let panel = parse_panel_name(panel_name)?;
                if let Some(tab) = self.hits.find_rect(
                    |t| matches!(t, HitTarget::PanelTab { panel: p, .. } if *p == panel),
                ) {
                    Some(tab)
                } else {
                    let resolved = self.resolved.as_ref()?;
                    let group = resolved
                        .groups
                        .iter()
                        .find(|g| g.panels.contains(&panel))?;
                    self.hits.find_rect(|t| {
                        matches!(t, HitTarget::GroupGrip { group: gid, .. } if *gid == group.id)
                    })
                }
            }
            other if other.starts_with("tab:") => {
                let panel_name = other.strip_prefix("tab:")?;
                let panel = parse_panel_name(panel_name)?;
                self.hits
                    .find_rect(|t| matches!(t, HitTarget::PanelTab { panel: p, .. } if *p == panel))
            }
            other if other.starts_with("collapsed:") => {
                let panel_name = other.strip_prefix("collapsed:")?;
                let panel = parse_panel_name(panel_name)?;
                self.hits.find_rect(
                    |t| matches!(t, HitTarget::CollapsedColumnIcon { panel: p, .. } if *p == panel),
                )
            }
            other if other.starts_with("bubble:") => {
                let id: u32 = other.strip_prefix("bubble:")?.parse().ok()?;
                self.hits
                    .find_rect(|t| matches!(t, HitTarget::BubbleFace { id: bid, .. } if *bid == id))
            }
            _ => None,
        }?;
        Some(rect.to_array())
    }

    pub fn has_animating_drawers(&self) -> bool {
        self.drawers.has_animating()
    }

    fn next_chrome_rev(&mut self) -> u64 {
        let rev = self.chrome_rev_counter.max(self.glass.chrome_presented() + 1);
        self.chrome_rev_counter = rev + 1;
        rev
    }

    #[cfg(test)]
    pub(crate) fn header_revision(&self) -> u64 {
        self.header.revision()
    }

    #[cfg(test)]
    pub(crate) fn group_revision(&self, group_id: u32) -> Option<u64> {
        self.workspace.group_revision(group_id)
    }

    #[cfg(test)]
    pub(crate) fn group_revisions(&self) -> HashMap<u32, u64> {
        self.workspace.group_revisions()
    }

    #[cfg(test)]
    pub(crate) fn bubble_revision(&self, id: u32) -> Option<u64> {
        self.bubbles.bubble_revision(id)
    }
}

fn overlay_fingerprint(
    snapshot: Option<&UiSnapshot>,
    workspace_recovery: bool,
    command_search_query: &str,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    workspace_recovery.hash(&mut h);
    command_search_query.hash(&mut h);
    if let Some(snap) = snapshot {
        snap.host.host_error.hash(&mut h);
        snap.host.notice.as_ref().map(|n| n.text.as_str()).hash(&mut h);
        pending_close_confirm(&snap.host.requests).hash(&mut h);
        if let Some(search) = snap.command_search.as_ref() {
            true.hash(&mut h);
            search.query.hash(&mut h);
            search.selected.hash(&mut h);
            search.parameter.as_ref().map(|p| p.id.as_str()).hash(&mut h);
            search.results.len().hash(&mut h);
            for item in search.results.iter().take(12) {
                item.id.hash(&mut h);
                item.label.hash(&mut h);
                item.enabled.hash(&mut h);
                item.selected.hash(&mut h);
            }
        } else {
            false.hash(&mut h);
        }
        if let Some(bar) = snap.canvas_bar.as_ref() {
            true.hash(&mut h);
            bar.context.generation.hash(&mut h);
            bar.items.len().hash(&mut h);
            bar.completion.len().hash(&mut h);
            for item in bar.items.iter().chain(&bar.completion) {
                item.label.hash(&mut h);
                item.accent.hash(&mut h);
                if let ToolOption::Action { state, .. } = &item.option {
                    state.enabled.hash(&mut h);
                    state.selected.hash(&mut h);
                }
            }
        } else {
            false.hash(&mut h);
        }
    }
    h.finish()
}

fn host_banner_rect(viewport: [f32; 2]) -> Rect {
    let banner_w = (viewport[0] - 48.0).clamp(220.0, 520.0);
    let banner_h = 36.0;
    Rect::new(
        ((viewport[0] - banner_w) * 0.5).round(),
        (viewport[1] - banner_h - 18.0).max(8.0).round(),
        banner_w,
        banner_h,
    )
}

fn paint_canvas_bar_overlay(
    bar: &CanvasBarView,
    viewport: [f32; 2],
    colors: &ResolvedColors,
    list: &mut DisplayList,
    hits: &mut SceneHits,
) {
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
            let (action, enabled) = match &item.option {
                ToolOption::Action { state, .. } => {
                    (UiAction::Invoke { command: state.id }, state.enabled)
                }
                _ => continue,
            };
            buttons.push(BarButton {
                author_id: format!("canvas-bar-menu-{}", menu.id()),
                label: item.label.to_string(),
                display: item.label.to_string(),
                action,
                enabled,
                accent: item.accent,
                checkable: false,
                selected: false,
            });
            continue;
        }
        match &item.option {
            ToolOption::Action {
                state, checkable, ..
            } => {
                let slug = a11y::command_id_slug(state.id);
                let display = if item.label.is_empty() {
                    state.label.to_string()
                } else {
                    item.label.to_string()
                };
                buttons.push(BarButton {
                    author_id: format!("canvas-bar-{slug}"),
                    label: state.label.to_string(),
                    display,
                    action: UiAction::Invoke { command: state.id },
                    enabled: state.enabled,
                    accent: item.accent,
                    checkable: *checkable,
                    selected: state.selected,
                });
            }
            ToolOption::Choice {
                id,
                label,
                segmented,
                items,
                ..
            } => {
                if *segmented {
                    for (idx, entry) in items.iter().enumerate() {
                        buttons.push(BarButton {
                            author_id: format!("canvas-bar-choice-{id}-{idx}"),
                            label: entry.label.to_string(),
                            display: entry.label.to_string(),
                            action: entry.action.clone(),
                            enabled: entry.enabled,
                            accent: false,
                            checkable: true,
                            selected: entry.selected,
                        });
                    }
                } else if let Some(entry) = items.iter().find(|e| e.selected).or_else(|| items.first()) {
                    buttons.push(BarButton {
                        author_id: format!("canvas-bar-choice-{id}"),
                        label: label.to_string(),
                        display: entry.label.to_string(),
                        action: entry.action.clone(),
                        enabled: entry.enabled,
                        accent: false,
                        checkable: false,
                        selected: false,
                    });
                }
            }
            _ => {}
        }
    }
    if buttons.is_empty() {
        return;
    }

    let gap = 6.0_f32;
    let pad = 6.0_f32;
    let btn_h = 32.0_f32;
    let widths: Vec<f32> = buttons
        .iter()
        .map(|b| (b.display.chars().count() as f32 * 7.2 + 20.0).clamp(36.0, 148.0))
        .collect();
    let total_w = (widths.iter().sum::<f32>()
        + gap * widths.len().saturating_sub(1) as f32
        + pad * 2.0)
        .min((viewport[0] - 24.0).max(120.0));
    let bar_h = btn_h + pad * 2.0;
    let bar_rect = Rect::new(
        ((viewport[0] - total_w) * 0.5).round(),
        (viewport[1] - bar_h - 60.0).max(52.0).round(),
        total_w,
        bar_h,
    );

    list.push(DrawCmd::QuadSdf {
        rect: bar_rect,
        radii: Radii::uniform(14.0),
        shape: ShapeKind::Squircle,
        fill: colors.panel_glass,
        border_color: colors.border,
        border_width: 1.0,
        transform: TransformId(0),
        clip: None,
        effect: EffectId(0),
    });

    let mut x = bar_rect.x + pad;
    let avail = (bar_rect.width - pad * 2.0 - gap * widths.len().saturating_sub(1) as f32).max(32.0);
    let raw_sum = widths.iter().sum::<f32>().max(1.0);
    let scale = (avail / raw_sum).min(1.0);
    for (btn, raw_w) in buttons.into_iter().zip(widths) {
        let w = (raw_w * scale).max(24.0);
        let r = Rect::new(x, bar_rect.y + pad, w, btn_h);
        let fill = if btn.accent || btn.selected {
            colors.accent
        } else {
            colors.control_fill
        };
        let fg = if btn.accent || btn.selected {
            colors.accent_fg
        } else if btn.enabled {
            colors.text
        } else {
            colors.secondary_text
        };
        list.push(DrawCmd::QuadSdf {
            rect: r,
            radii: Radii::uniform(8.0),
            shape: ShapeKind::Squircle,
            fill,
            border_color: colors.border,
            border_width: 1.0,
            transform: TransformId(0),
            clip: None,
            effect: EffectId(0),
        });
        list.push(DrawCmd::TextRun(
            TextRun::new(
                btn.display.as_str(),
                Rect::new(r.x + 6.0, r.y + (r.height - 16.0) * 0.5, (r.width - 12.0).max(8.0), 16.0),
                12.5,
                fg,
                TransformId(0),
                None,
                EffectId(0),
            )
            .with_align(TextAlign::Center)
            .with_max_lines(Some(1)),
        ));
        hits.push(
            r,
            true,
            None,
            ComponentKey::Workspace,
            HitTarget::CanvasBarAction {
                context: bar.context,
                action: btn.action,
                author_id: btn.author_id,
                label: btn.label,
                enabled: btn.enabled,
                checkable: btn.checkable,
                selected: btn.selected,
            },
        );
        x += w + gap;
    }
}

fn paint_command_search_overlay(
    search: &CommandSearchView,
    query_text: &str,
    work_area: Bounds,
    viewport: [f32; 2],
    colors: &ResolvedColors,
    list: &mut DisplayList,
    hits: &mut SceneHits,
) {
    let vp_rect = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
    hits.push(
        vp_rect,
        true,
        None,
        ComponentKey::Header,
        HitTarget::CommandSearchBackdrop,
    );

    let placed = COMMAND_SEARCH_STYLE.placement(viewport, work_area, false);
    let inset = COMMAND_SEARCH_STYLE.inset as f32;
    let gap = COMMAND_SEARCH_STYLE.gap as f32;
    let row_h = COMMAND_SEARCH_STYLE.row_height as f32;
    let row_gap = 2.0_f32;
    let card_w = placed.width.max(240.0).min((viewport[0] - 16.0).max(240.0));
    let card_x = ((viewport[0] - card_w) * 0.5).max(8.0).round();
    let card_y = placed.y.max(16.0).round();
    let entering_param = search.parameter.is_some();
    let max_rows = (((viewport[1] - card_y - 104.0) / (row_h + row_gap)).floor() as usize).clamp(1, 10);
    let visible_rows = if entering_param {
        0
    } else {
        search.results.len().min(max_rows)
    };
    let rows_h = if visible_rows > 0 {
        gap + visible_rows as f32 * row_h + visible_rows.saturating_sub(1) as f32 * row_gap
    } else {
        0.0
    };
    let card_h = (inset * 2.0 + 32.0 + rows_h + 24.0).min((viewport[1] - card_y - 8.0).max(96.0));
    let card = Rect::new(card_x, card_y, card_w, card_h);

    list.push(DrawCmd::QuadSdf {
        rect: card,
        radii: Radii::uniform(COMMAND_SEARCH_STYLE.radius as f32),
        shape: ShapeKind::Squircle,
        fill: colors.panel_glass,
        border_color: colors.border,
        border_width: 1.0,
        transform: TransformId(0),
        clip: None,
        effect: EffectId(0),
    });

    let close_sz = 32.0_f32;
    let input_rect = Rect::new(
        card.x + inset,
        card.y + inset,
        (card.width - inset * 2.0 - close_sz - gap).max(80.0),
        32.0,
    );
    let close_rect = Rect::new(
        card.max_x() - inset - close_sz,
        card.y + inset,
        close_sz,
        close_sz,
    );

    list.push(DrawCmd::QuadSdf {
        rect: input_rect,
        radii: Radii::uniform(8.0),
        shape: ShapeKind::Squircle,
        fill: colors.control_fill,
        border_color: colors.accent,
        border_width: 1.5,
        transform: TransformId(0),
        clip: None,
        effect: EffectId(0),
    });
    list.push(DrawCmd::TextRun(
        TextRun::new(
            query_text,
            Rect::new(input_rect.x + 10.0, input_rect.y + 7.0, (input_rect.width - 20.0).max(8.0), 18.0),
            13.0,
            colors.text,
            TransformId(0),
            None,
            EffectId(0),
        )
        .with_max_lines(Some(1)),
    ));
    hits.push(
        input_rect,
        true,
        None,
        ComponentKey::Header,
        HitTarget::CommandSearchInput,
    );

    list.push(DrawCmd::QuadSdf {
        rect: close_rect,
        radii: Radii::uniform(8.0),
        shape: ShapeKind::Squircle,
        fill: colors.control_fill,
        border_color: colors.border,
        border_width: 1.0,
        transform: TransformId(0),
        clip: None,
        effect: EffectId(0),
    });
    list.push(DrawCmd::Icon {
        rect: Rect::new(close_rect.x + 8.0, close_rect.y + 8.0, 16.0, 16.0),
        name: "window-close",
        tint: colors.text,
        transform: TransformId(0),
        clip: None,
        effect: EffectId(0),
    });
    hits.push(
        close_rect,
        true,
        None,
        ComponentKey::Header,
        HitTarget::CommandSearchClose,
    );

    if !entering_param {
        let mut ry = input_rect.max_y() + gap;
        for (idx, cmd) in search.results.iter().take(visible_rows).enumerate() {
            let row_rect = Rect::new(card.x + inset, ry, card.width - inset * 2.0, row_h);
            let is_selected = idx == search.selected;
            let fill = if is_selected {
                colors.selection_glass
            } else {
                [0.0; 4]
            };
            list.push(DrawCmd::QuadSdf {
                rect: row_rect,
                radii: Radii::uniform(8.0),
                shape: ShapeKind::Squircle,
                fill,
                border_color: if is_selected { colors.accent } else { [0.0; 4] },
                border_width: if is_selected { 1.0 } else { 0.0 },
                transform: TransformId(0),
                clip: None,
                effect: EffectId(0),
            });
            let fg = if cmd.enabled {
                colors.text
            } else {
                colors.secondary_text
            };
            list.push(DrawCmd::TextRun(
                TextRun::new(
                    cmd.label.as_str(),
                    Rect::new(row_rect.x + 12.0, row_rect.y + (row_rect.height - 18.0) * 0.5, (row_rect.width - 24.0).max(8.0), 18.0),
                    13.0,
                    fg,
                    TransformId(0),
                    None,
                    EffectId(0),
                )
                .with_max_lines(Some(1)),
            ));
            hits.push(
                row_rect,
                true,
                None,
                ComponentKey::Header,
                HitTarget::CommandSearchResult {
                    index: idx,
                    id: cmd.id.clone(),
                    enabled: cmd.enabled,
                },
            );
            ry += row_h + row_gap;
        }
    }
}

fn paint_modal_dialog(
    viewport: [f32; 2],
    card_w: f32,
    heading: &str,
    description: &str,
    backdrop: HitTarget,
    buttons: &[(&str, [f32; 4], [f32; 4], HitTarget)],
    btn_gap: f32,
    colors: &ResolvedColors,
    list: &mut DisplayList,
    hits: &mut SceneHits,
) {
    let vp_rect = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
    list.push(DrawCmd::QuadSdf {
        rect: vp_rect,
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        fill: colors.dialog_scrim,
        border_color: [0.0; 4],
        border_width: 0.0,
        transform: TransformId(0),
        clip: None,
        effect: EffectId(0),
    });
    hits.push(vp_rect, true, None, ComponentKey::Header, backdrop);

    let card_w = card_w.min((viewport[0] - 32.0).max(260.0));
    let card_h = 172.0_f32;
    let card = Rect::new(
        ((viewport[0] - card_w) * 0.5).round(),
        ((viewport[1] - card_h) * 0.5).round(),
        card_w,
        card_h,
    );
    list.push(DrawCmd::QuadSdf {
        rect: card,
        radii: Radii::uniform(16.0),
        shape: ShapeKind::Squircle,
        fill: colors.panel_glass,
        border_color: colors.border,
        border_width: 1.0,
        transform: TransformId(0),
        clip: None,
        effect: EffectId(0),
    });
    list.push(DrawCmd::TextRun(
        TextRun::new(
            heading,
            Rect::new(card.x + 20.0, card.y + 20.0, card.width - 40.0, 24.0),
            15.0,
            colors.text,
            TransformId(0),
            None,
            EffectId(0),
        )
        .with_weight(600.0)
        .with_max_lines(Some(1)),
    ));
    list.push(DrawCmd::TextRun(
        TextRun::new(
            description,
            Rect::new(card.x + 20.0, card.y + 52.0, card.width - 40.0, 48.0),
            12.5,
            colors.secondary_text,
            TransformId(0),
            None,
            EffectId(0),
        )
        .with_max_lines(Some(3)),
    ));
    let count = buttons.len().max(1) as f32;
    let btn_h = 34.0;
    let btn_w = (card.width - 40.0 - btn_gap * (count - 1.0)) / count;
    let btn_y = card.max_y() - btn_h - 18.0;
    for (idx, (label, fill, text_color, target)) in buttons.iter().enumerate() {
        let btn_rect = Rect::new(
            card.x + 20.0 + idx as f32 * (btn_w + btn_gap),
            btn_y,
            btn_w,
            btn_h,
        );
        list.push(DrawCmd::QuadSdf {
            rect: btn_rect,
            radii: Radii::uniform(10.0),
            shape: ShapeKind::Squircle,
            fill: *fill,
            border_color: colors.border,
            border_width: 1.0,
            transform: TransformId(0),
            clip: None,
            effect: EffectId(0),
        });
        list.push(DrawCmd::TextRun(
            TextRun::new(
                *label,
                Rect::new(
                    btn_rect.x + 8.0,
                    btn_rect.y + (btn_rect.height - 16.0) * 0.5,
                    btn_rect.width - 16.0,
                    16.0,
                ),
                13.0,
                *text_color,
                TransformId(0),
                None,
                EffectId(0),
            )
            .with_align(TextAlign::Center)
            .with_weight(500.0)
            .with_max_lines(Some(1)),
        ));
        hits.push(btn_rect, true, None, ComponentKey::Header, target.clone());
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_host_overlays(
    snapshot: &UiSnapshot,
    workspace_recovery: bool,
    command_search_query: &str,
    work_area: Bounds,
    viewport: [f32; 2],
    colors: &ResolvedColors,
    list: &mut DisplayList,
    hits: &mut SceneHits,
) {
    if let Some(bar) = snapshot.canvas_bar.as_ref() {
        paint_canvas_bar_overlay(bar, viewport, colors, list, hits);
    }

    if let Some(message) = snapshot
        .host
        .host_error
        .as_deref()
        .or_else(|| snapshot.host.notice.as_ref().map(|n| n.text.as_str()))
    {
        let is_error = snapshot.host.host_error.is_some();
        let banner = host_banner_rect(viewport);
        list.push(DrawCmd::QuadSdf {
            rect: banner,
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            fill: colors.panel_glass,
            border_color: if is_error { colors.error } else { colors.border },
            border_width: 1.0,
            transform: TransformId(0),
            clip: None,
            effect: EffectId(0),
        });
        list.push(DrawCmd::TextRun(
            TextRun::new(
                message,
                Rect::new(banner.x + 14.0, banner.y + 10.0, banner.width - 28.0, 16.0),
                12.5,
                if is_error { colors.error } else { colors.text },
                TransformId(0),
                None,
                EffectId(0),
            )
            .with_align(TextAlign::Center)
            .with_max_lines(Some(1)),
        ));
    }

    if let Some(search) = snapshot.command_search.as_ref() {
        paint_command_search_overlay(
            search,
            command_search_query,
            work_area,
            viewport,
            colors,
            list,
            hits,
        );
    }

    if let Some((req_id, heading)) = pending_close_confirm(&snapshot.host.requests) {
        let loc = &snapshot.settings.localization;
        let spec = layer_ui::new_document_spec(loc);
        let save_label = loc.text(MessageId::COMMON_SAVE);
        let buttons = [
            (
                spec.cancel.as_ref(),
                colors.control_fill,
                colors.text,
                HitTarget::CloseConfirmAction {
                    id: req_id,
                    decision: CloseDecision::Cancel,
                },
            ),
            (
                spec.discard.as_ref(),
                colors.destructive_fill,
                colors.destructive,
                HitTarget::CloseConfirmAction {
                    id: req_id,
                    decision: CloseDecision::Discard,
                },
            ),
            (
                save_label.as_ref(),
                colors.accent,
                colors.accent_fg,
                HitTarget::CloseConfirmAction {
                    id: req_id,
                    decision: CloseDecision::Save,
                },
            ),
        ];
        paint_modal_dialog(
            viewport,
            420.0,
            heading,
            spec.unsaved_description.as_ref(),
            HitTarget::CloseConfirmBackdrop,
            &buttons,
            8.0,
            colors,
            list,
            hits,
        );
    }

    if workspace_recovery {
        let copy = layer_ui::bootstrap_view(&snapshot.settings.localization);
        let buttons = [
            (
                copy.common.keep_open.as_ref(),
                colors.control_fill,
                colors.text,
                HitTarget::WorkspaceCloseRecoveryAction { discard: false },
            ),
            (
                copy.recovery.close_without_saving.as_ref(),
                colors.destructive_fill,
                colors.destructive,
                HitTarget::WorkspaceCloseRecoveryAction { discard: true },
            ),
        ];
        paint_modal_dialog(
            viewport,
            400.0,
            copy.recovery.workspace_not_saved.as_ref(),
            copy.recovery.close_save_failed.as_ref(),
            HitTarget::WorkspaceCloseRecoveryBackdrop,
            &buttons,
            10.0,
            colors,
            list,
            hits,
        );
    }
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

fn parse_panel_name(name: &str) -> Option<Panel> {
    match name {
        "toolbar" => Some(Panel::Toolbar),
        "commands" => Some(Panel::Commands),
        "brushes" => Some(Panel::Brushes),
        "brush_sets" => Some(Panel::BrushSets),
        "filter_types" => Some(Panel::FilterTypes),
        "sculpt_sets" => Some(Panel::SculptSets),
        "tools" => Some(Panel::Tools),
        "tool_settings" => Some(Panel::ToolSettings),
        "color" => Some(Panel::Color),
        "palettes" => Some(Panel::Palettes),
        "sizes" => Some(Panel::Sizes),
        "layers" => Some(Panel::Layers),
        "adjustments" => Some(Panel::Adjustments),
        "properties" => Some(Panel::Properties),
        "stats" => Some(Panel::Stats),
        "navigator" => Some(Panel::Navigator),
        "proof" => Some(Panel::Proof),
        "histogram" => Some(Panel::Histogram),
        "waveform" => Some(Panel::Waveform),
        _ => None,
    }
}
