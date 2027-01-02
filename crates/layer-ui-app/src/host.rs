use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use accesskit::{ActionRequest, NodeId, TreeUpdate};
use ctk::text_edit::KEYSYM_ESCAPE;
use ctk::{
    ComponentInput, Components, CompositorMotionState, Effect, EventOutcome,
    ImeCursorState, ImeEvent, TextField, KeyModifiers, KeyPress,
    LocalHit, MountId, PodDamageTracker, PointerEvent, PointerPhase,
    PointerSource, RoutedHit, ScrollAreaKey, ScrollHitOffset, ScrollInput, ScrollView, SearchDialogState,
    SecondaryClickEvent, StableTransformPool, SurfaceTone,
    TooltipCatalog, UpdateOp, WindowChromeState, WindowOutcome,
    WindowShell, dispatch_accessibility_action, dispatch_component_input,
    dispatch_leave, dispatch_pointer_event, dispatch_secondary_click, dispatch_timers,
    popup_pointer_click,
};
use ctk::DirectScrollTarget;
use ctk_scene::{CursorIcon, EffectId, Rect, SceneTransaction};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    ApplicationMenu, CommandId, ContactPhase, CustomizationAction, DockLayout,
    HeaderGeometry, LayerAction, Localizer, Panel, PanelVectorCache, Platform,
    ResolvedLayout, Theme, UiAction, UiLanguage, UiSnapshot, pending_close_confirm,
};
use layer_ui_kit::{CapyClass, CapyTheme, default_platform};
use layer_ui_kit::components::header::ids::FloatingPanelId;

use crate::SliderId;
use crate::a11y;
use crate::bubbles::BubblesController;
use crate::canvas_text::{CanvasText, CanvasTextKey, ime_write};
use crate::header::{HeaderPart, window_control_probes};
use crate::hit::{ComponentKey, DrawerId, SceneHits, TargetQuery};
use crate::inventory::WorkspaceInventory;
use crate::overlays::{close_menu_in, open_menu};
use crate::panels::{AppIntent, SessionCommand, PanelEventCtx, PanelModule, PanelPart, PanelRegistry};
use crate::popup::{AppPopupKey, AppPopupModel, MenuSource};
use crate::property_nodes::PropertyTarget;
use crate::targets::ScrollBindings;
use crate::scene::{self, CapyComponent};
use crate::targets::{
    ScenePartTables, hit_probe, target_rect, tooltip_for,
};
use crate::workspace::WorkspaceController;

pub(crate) type CapyShell = WindowShell<AppPopupKey, UiAction, LocalHit, ComponentKey>;

pub(crate) const ZEN_FADE_DURATION_NS: u64 = 180_000_000;

use layer_ui_kit::components::header::SystemStatus;

pub type AppOutputOp = ctk::OutcomeOp<SessionCommand>;

pub type UiEventOutcome = EventOutcome<AppOutputOp>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDrag { Hover, Leave, Drop }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackGesture {
    Started,
    Progress(f32),
    Committed,
    CommittedImmediate,
    Cancelled,
}

pub type PresentedScene<'a> = (u64, Option<&'a [ctk::PresentedScroll]>, Option<&'a [(ctk_scene::TransformId, [f32; 2])]>);

#[derive(Clone, Debug)]
pub struct BuiltScene {
    pub scene: SceneTransaction,
    pub motion: CompositorMotionState, pub zen_effect: EffectId,
    pub panels: crate::panel_ctx::PanelRenderOutput,
    pub a11y_changed: bool,
    pub animating: bool,
    pub hides_live_canvas: bool,
    pub glass_still: Option<Arc<ctk_scene::GlassStill>>,
    pub blurs_artwork: bool,
    pub actions: Vec<UiAction>, pub proof_actions: Vec<ProofAction>, pub effects: Vec<Effect>,
    pub chrome: Option<ChromeChange>,
}

pub type ChromeChange = (layer_ui::ChromeEvent, layer_ui::ChromeFacts, [f32; 2]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MeasuredSurface { Floating(FloatingPanelId), BrushPad, Phone, CanvasBar(layer_ui::CanvasBarSlot), BubbleCard }

pub(crate) type SettingsBarPendingKey = (layer_ui::CanvasBarContext, [u32; 6], bool, layer_ui::SettingsBarPosition, u64);

pub(crate) type SettingsBarRequest = (layer_ui::SettingsBarPosition, u64);
pub(crate) type SettingsBarGrab = ([f32; 2], bool, SettingsBarRequest);

#[derive(Default)]
pub(crate) struct BarSettle { tweens: ctk::style::RetainedTweens<u8, f32>, last: Option<[f32; 2]>, was_dragging: bool }

impl BarSettle {
    pub(crate) fn is_active(&self) -> bool { self.tweens.active().next().is_some() }
    pub(crate) fn offset_at(&self, now_ns: u64) -> [f32; 2] { [self.tweens.sample_at(&0, 0.0, now_ns), self.tweens.sample_at(&1, 0.0, now_ns)] }
    pub(crate) fn start(&mut self, from: [f32; 2], to: [f32; 2], now_ns: u64, reduced: bool) {
        self.tweens.clear();
        let delta = [from[0] - to[0], from[1] - to[1]];
        if reduced || delta == [0.0, 0.0] { return; }
        let m = &layer_ui_kit::CAPY_METRICS.motion;
        let tr = ctk::Transition::new(ctk::AnimProp::Translation, m.ease_out, m.slide_sheet);
        for (axis, initial) in delta.into_iter().enumerate() { self.tweens.set_target(axis as u8, 0.0, initial, tr, now_ns, reduced); }
    }
    pub(crate) fn sync_drop(&mut self, origin: Option<[f32; 2]>, dragging: bool, now_ns: u64, reduced: bool) {
        self.tweens.step(now_ns);
        let dropped = std::mem::replace(&mut self.was_dragging, dragging) && !dragging;
        let Some(origin) = origin else { self.tweens.clear(); self.last = None; return };
        if let Some(prev) = self.last.replace(origin) && dropped && prev != origin {
            let off = self.offset_at(now_ns);
            self.start([prev[0] + off[0], prev[1] + off[1]], origin, now_ns, reduced);
        }
    }
    pub(crate) fn clear(&mut self) { self.tweens.clear(); self.last = None; self.was_dragging = false; }
}

#[derive(Default)]
pub(crate) struct SettingsBarMotion {
    pub(crate) drag: Option<ctk::DirectDrag<SettingsBarGrab>>,
    settle: BarSettle,
    last: Option<(layer_ui::SettingsBarPosition, [f32; 2])>,
    bounds: [[f32; 2]; 2],
    now_ns: u64,
}

impl SettingsBarMotion {
    pub(crate) fn is_dragging(&self) -> bool { self.drag.as_ref().is_some_and(ctk::DirectDrag::is_held) }
    pub(crate) fn is_drag_moving(&self) -> bool { self.drag.as_ref().is_some_and(|d| d.is_held() && d.payload.1) }
    pub(crate) fn is_settling(&self) -> bool {
        self.settle.is_active() || self.drag.as_ref().is_some_and(|d| d.is_settling(self.now_ns))
    }
    pub(crate) fn is_moving(&self) -> bool { self.is_drag_moving() || self.is_settling() }
    pub(crate) fn layout_origin(&self) -> Option<[f32; 2]> { self.last.map(|(_, origin)| origin) }
    pub(crate) fn request(&self, pos: layer_ui::SettingsBarPosition, acked_action_seq: u64) -> SettingsBarRequest {
        self.drag.as_ref().map(|d| d.payload.2).filter(|(_, floor)| *floor > acked_action_seq).unwrap_or((pos, 0))
    }
    pub(crate) fn start_settle(&mut self, from: [f32; 2], to: [f32; 2], now_ns: u64, reduced: bool) {
        self.settle.start(from, to, now_ns, reduced);
    }
    pub(crate) fn spring_into(&mut self, handoff: ctk::ReleaseHandoff, to: [f32; 2], request: SettingsBarRequest, reduced: bool) {
        self.settle.tweens.clear();
        let Some(drag) = self.drag.as_mut() else { return };
        drag.payload.2 = request;
        drag.spring_into(handoff, to, ctk::settle::CAROUSEL_SPRING, reduced, request.1);
    }
    fn released_at(&self, drag: &ctk::DirectDrag<SettingsBarGrab>, now_ns: u64) -> [f32; 2] {
        let ([lo, hi], shown, anchor, moved) = (self.bounds, drag.position(now_ns), drag.anchor(), drag.delta());
        [0, 1].map(|axis| {
            let from = anchor[axis] + moved[axis];
            shown[axis].clamp(lo[axis].min(from), hi[axis].max(lo[axis]).max(from))
        })
    }
    pub(crate) fn translation(&self, layout_origin: [f32; 2], now_ns: u64) -> [f32; 2] {
        let shown = self.drag.as_ref().map(|d| if !d.is_held() { self.released_at(d, now_ns) } else if d.payload.1 { d.target() } else { d.anchor() });
        shown.map_or_else(|| self.settle.offset_at(now_ns), |p| [p[0] - layout_origin[0], p[1] - layout_origin[1]])
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_layout(&mut self, (pos, rect): (layer_ui::SettingsBarPosition, Rect), area: Rect,
        place: impl FnOnce(layer_ui::SettingsBarPosition) -> Option<[f32; 2]>, acked_action_seq: u64, workspace_drag: bool, now_ns: u64, reduced: bool,
    ) {
        self.settle.tweens.step(now_ns);
        let dropped = self.settle.was_dragging && !workspace_drag;
        self.settle.was_dragging = workspace_drag;
        self.now_ns = now_ns;
        self.bounds = [[area.x, area.y], [area.max_x() - rect.width, area.max_y() - rect.height]];
        let origin = [rect.x, rect.y];
        let prev = self.last.replace((pos, origin));
        match self.drag.take() {
            Some(drag) if drag.is_held() => self.drag = Some(drag),
            Some(mut drag) => {
                if reduced { drag.stop_motion(); }
                let (slot, _) = drag.payload.2;
                let to = if slot == pos { Some(origin) } else if drag.is_confirmed(acked_action_seq) { None } else { Some(place(slot).unwrap_or(drag.target())) };
                if let Some(to) = to {
                    drag.retarget(to, now_ns, reduced);
                    self.drag = (!drag.can_retire(now_ns, acked_action_seq)).then_some(drag);
                } else {
                    let from = self.released_at(&drag, now_ns);
                    self.start_settle(from, origin, now_ns, reduced);
                }
            }
            None => if let Some((prev_pos, prev_origin)) = prev && (prev_pos != pos || (dropped && prev_origin != origin)) {
                let off = self.settle.offset_at(now_ns);
                self.start_settle([prev_origin[0] + off[0], prev_origin[1] + off[1]], origin, now_ns, reduced);
            }
        }
    }
    pub(crate) fn clear(&mut self) { self.drag = None; self.settle.clear(); self.last = None; }
}

#[derive(Default)]
pub(crate) struct SessionReports {
    pub(crate) surfaces: ctk::MeasuredSurfaces<MeasuredSurface, UiAction>,
    pub(crate) settings_bar_cache: Option<((layer_ui::CanvasBarContext, [u32; 4]), layer_ui::CanvasBarMeasure)>,
    pub(crate) settings_bar_pending: Option<(SettingsBarPendingKey, (layer_ui::CanvasBarLayout, layer_ui::SettingsBarFit))>,
    popup_open: bool,
    quick_menu_geometry: Option<(u32, Panel, layer_ui::Bounds, Vec<layer_ui::Bounds>)>,
    settings_bar_popover: Option<layer_ui::Bounds>,
}

pub(crate) type TransformOffsets = Arc<[(ctk_scene::TransformId, [f32; 2])]>;

#[derive(Clone)]
pub(crate) struct LayoutTree {
    pub(crate) theme: Option<CapyTheme>,
    pub(crate) hits: Arc<SceneHits>,
    pub(crate) parts: ScenePartTables,
    pub(crate) tabs: Arc<layer_ui_kit::components::dock::DockTabSnapshot>,
    pub(crate) resolved: Option<Arc<ResolvedLayout>>,
    pub(crate) bridges: Arc<layer_ui_kit::components::surface::PanelBridgeLayout>,
    pub(crate) drawers: Arc<[crate::drawers::PresentedDrawer]>,
    pub(crate) header_geometry: Option<Arc<HeaderGeometry>>,
    pub(crate) optimistic_layout: Option<Arc<DockLayout>>,
    pub(crate) scroll_bindings: Arc<ScrollBindings>,
    pub(crate) snapshot: Option<Arc<UiSnapshot>>,
    pub(crate) maximized: bool,
    pub(crate) copied: Option<crate::panels::CopyTarget>,
    pub(crate) zen_hidden: bool,
    pub(crate) scale: f32,
    pub(crate) viewport: [f32; 2],
    pub(crate) insets: ctk::WindowInsets,
    pub(crate) usable_viewport: Rect,
    pub(crate) sampled_scroll_offsets: Option<Arc<[ctk::PresentedScroll]>>,
    pub(crate) sampled_transform_offsets: Option<TransformOffsets>,
    pub(crate) semantics: Option<Arc<ctk::component::SemanticLayout<ComponentKey>>>,
    pub(crate) menu_a11y: Option<Arc<TreeUpdate>>,
    pub(crate) surfaces: Arc<[ctk_scene::SurfaceEntry]>,
    pub(crate) sheet_extent: Option<crate::phone::BuiltSheetExtent>,
    pub(crate) gallery_texture_gen: u64,
    pub(crate) settings_bar_popover: Option<Rect>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DraggedSurface {
    None,
    Bubble(Option<u32>),
    Group(u32),
    Column(u32),
    PhoneBar,
}

impl LayoutTree {
    pub(crate) fn quick_menu_bounds(&self) -> Option<layer_ui::Bounds> {
        self.drawers
            .iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .map(|d| d.outline().0)
    }

    pub(crate) fn quick_menu_rect(&self) -> Option<Rect> {
        self.quick_menu_bounds().map(layer_ui_kit::bounds_to_rect)
    }

    pub(crate) fn quick_menu_tabs(&self, menu: u32) -> Vec<layer_ui::Bounds> {
        self.tabs.group_bounds(layer_ui::quick_menu_tab_group(menu))
    }

    pub(crate) fn quick_menu_top_left(&self) -> Option<[f32; 2]> {
        self.quick_menu_bounds().map(|b| [b.x, b.y])
    }

    pub(crate) fn drop_surface_at(
        &self, pos: [f32; 2], scroll_offsets: &[ScrollHitOffset], source: Option<PointerSource>, dragged: DraggedSurface,
    ) -> layer_ui::DropSurface {
        let placements = self.snapshot.as_deref().map_or(&[][..], |s| &s.bubble_placements[..]);
        let press = self.hits.resolve_press_excluding(pos, scroll_offsets, source, |hit| match dragged {
            DraggedSurface::None => false,
            DraggedSurface::Bubble(lifted) => matches!(
                hit.owner,
                ComponentKey::Bubble(id) | ComponentKey::Panel(crate::hit::PanelSlot::Bubble(id), _)
                    if lifted == Some(id) || placements.iter().any(|p| p.id == id && p.lifted)
            ),
            DraggedSurface::Group(group) => matches!(
                hit.owner,
                ComponentKey::Group(g) | ComponentKey::Panel(crate::hit::PanelSlot::Group(g), _) if g == group
            ) || matches!(
                self.parts.workspace(hit.target),
                Some(
                    crate::workspace::WorkspacePart::GroupBody { group: g, .. }
                        | crate::workspace::WorkspacePart::GroupGrip { group: g, .. }
                        | crate::workspace::WorkspacePart::TabStripDrag { group: g }
                        | crate::workspace::WorkspacePart::PanelTab { group: g, .. }
                        | crate::workspace::WorkspacePart::Resize { target: crate::workspace::ResizeTarget::Floating { group: g }, .. }
                ) if g == group
            ),
            DraggedSurface::Column(column) => hit.owner == ComponentKey::CollapsedColumn(column)
                || matches!(
                    self.parts.workspace(hit.target),
                    Some(
                        crate::workspace::WorkspacePart::CollapsedColumnBody { column: c, .. }
                            | crate::workspace::WorkspacePart::CollapsedColumnGrip { column: c, .. }
                            | crate::workspace::WorkspacePart::CollapsedColumnIcon { column: c, .. }
                    ) if c == column
                ),
            DraggedSurface::PhoneBar => hit.owner == ComponentKey::Phone,
        });
        if let Some(surface) = press.surface()
            && self.snapshot.as_deref().is_some_and(|snap| snap.open_surfaces.iter().any(|s| s.id() == surface && matches!(s.kind, layer_ui::SurfaceKind::QuickMenu { .. })))
        {
            return layer_ui::DropSurface::QuickMenu;
        }
        match press.hit().map(|(hit, _)| hit.owner) {
            None | Some(ComponentKey::Bubble(_) | ComponentKey::Panel(crate::hit::PanelSlot::Bubble(_), _) | ComponentKey::Canvas) => layer_ui::DropSurface::Canvas,
            Some(_) => layer_ui::DropSurface::Chrome,
        }
    }
}

impl Default for LayoutTree {
    fn default() -> Self {
        Self {
            theme: None,
            hits: Arc::new(SceneHits::new(layer_ui::CAPY_CORNER_CURVE)),
            parts: ScenePartTables::default(),
            tabs: Arc::default(),
            resolved: None,
            bridges: Arc::default(),
            drawers: Arc::default(),
            header_geometry: None,
            optimistic_layout: None,
            scroll_bindings: Arc::default(),
            snapshot: None,
            maximized: false,
            copied: None,
            zen_hidden: false,
            scale: 0.0,
            viewport: [0.0; 2],
            insets: ctk::WindowInsets::default(),
            usable_viewport: Rect::default(),
            sampled_scroll_offsets: None,
            sampled_transform_offsets: None,
            semantics: None,
            menu_a11y: None,
            surfaces: Arc::default(),
            sheet_extent: None,
            gallery_texture_gen: 0,
            settings_bar_popover: None,
        }
    }
}
impl ctk::pointer::ContentGestureRegion for LayoutTree {
    fn content_revision(&self, point: [f32; 2]) -> Option<u64> {
        let snapshot = self.snapshot.as_ref()?;
        if let Some(drawer) = snapshot.customization.quick_menu.as_ref()
            && let Some(bounds) = self.quick_menu_bounds()
        {
            let active = drawer.columns.first().and_then(|c| c.first()).copied();
            let scrolls = active.is_some_and(|p| p.kind() == layer_ui::PanelKind::Content && !matches!(p, Panel::Color | Panel::Navigator));
            if let Some(grab) = layer_ui::quick_menu_edge_grab_at(
                bounds,
                drawer.tabs.is_some(),
                scrolls,
                point,
                layer_ui::PointerKind::Touch,
                layer_ui::EdgeContact::Free,
                snapshot.finger_drawing(),
            ) {
                return Some(grab.source_revision(snapshot.edge_workspace_revision));
            }
        }
        self.resolved.as_ref().filter(|_| !self.zen_hidden)?.edge_grab_at(point, layer_ui::PointerKind::Touch, layer_ui::EdgeContact::Free, snapshot.finger_drawing())
            .map(|grab| grab.source_revision(snapshot.edge_workspace_revision))
    }
}
impl LayoutTree {
    pub(crate) fn find_header_rect(&self, pred: impl Fn(&HeaderPart) -> bool) -> Option<Rect> {
        self.hits.iter().find_map(|(r, h)| self.parts.with_header(*h, &pred).filter(|&ok| ok).map(|_| *r))
    }
    pub(crate) fn scroll_hit_offsets(&self, live: Option<&HostState>, captured: Option<&[ctk::PresentedScroll]>, out: &mut Vec<ScrollHitOffset>) {
        let sampled = captured.or(self.sampled_scroll_offsets.as_deref());
        self.scroll_bindings.fill_hit_offsets(|key| {
            let entry = sampled.and_then(|s| s.iter().find(|p| p.key == key));
            let offset = live.and_then(|state| state.live_scroll_offset(key))
                .or_else(|| entry.map(|p| p.offset_y));
            (offset, entry.is_some_and(|p| p.coasting))
        }, out);
    }
}
fn notice_timer() -> u64 { ctk::hash_key("notice") }
fn copy_timer() -> u64 { ctk::hash_key("copy-confirmation") }
fn quick_menu_spring_timer() -> u64 { ctk::hash_key("quick-menu-tab-spring-load") }
fn brush_loading_timer() -> u64 { ctk::hash_key("brush-loading-bar") }
fn job_timer() -> u64 { ctk::hash_key("running-job") }
fn save_timer() -> u64 { ctk::hash_key("running-save") }

fn brush_loading_key(snap: &UiSnapshot) -> u64 {
    ctk::hash_key((
        snap.document.document_file.epoch,
        snap.document.document_file.drawing,
        snap.document_id,
        snap.layout.workspace_id.as_deref(),
        snap.workspace_adoption_serial,
        snap.brush.brush.preset,
        snap.brush.brush.base,
        snap.brush.brush.tool,
    ))
}

pub(crate) fn canvas_uncovered(state: &HostState, snap: &UiSnapshot, now_ns: u64) -> bool {
    snap.gallery.screen == layer_ui::gallery::ScreenMode::Canvas
        && !snap.launch.visible
        && !state.launch.covers()
        && state.screen_switch.primary_landed(now_ns, layer_ui_kit::CAPY_METRICS.motion.shared_element())
        && state.pending_open().is_none()
}

pub(crate) fn sync_brush_loading_notice_in(
    state: &mut HostState,
    components: &mut Components<CapyComponent>,
    snap: &UiSnapshot,
    due: bool,
    now_ns: u64,
) -> bool {
    let was_shown = state.brush_loading_notice.shown().is_some();
    let uncovered = canvas_uncovered(state, snap, now_ns);
    let loading = snap.brush_loading.filter(|_| uncovered);
    let complete = |loading: layer_ui::BrushLoadingView| layer_ui::BrushLoadingView { progress: loading.progress.map(|_| 1.0), ..loading };
    let next = state.brush_loading_notice.step(brush_loading_key(snap), loading, complete, uncovered, due, now_ns);
    components.schedule(brush_loading_timer(), next.map(|at| (at, ctk::Update::intent(AppIntent::BrushLoadingDue))));
    let changed = was_shown != state.brush_loading_notice.shown().is_some();
    state.pending_full_redraw |= changed;
    changed
}

#[derive(Default)]
pub(crate) enum LoadingNotice<T, const SHOW_DELAY_NS: u64> {
    #[default]
    Idle,
    Pending { since_ns: u64, key: u64 },
    Visible { since_ns: u64, key: u64, loading: T, settled: bool },
}

impl<T: Clone, const SHOW_DELAY_NS: u64> LoadingNotice<T, SHOW_DELAY_NS> {
    fn step(&mut self, key: u64, loading: Option<T>, complete: impl FnOnce(T) -> T, uncovered: bool, due: bool, now_ns: u64) -> Option<u64> {
        *self = if !uncovered {
            Self::Idle
        } else {
            match (std::mem::take(self), loading) {
                (Self::Idle, Some(_)) => Self::Pending { since_ns: now_ns, key },
                (Self::Pending { key: prev, .. }, Some(_)) if prev != key => Self::Pending { since_ns: now_ns, key },
                (Self::Pending { .. }, Some(loading)) if due => Self::Visible { since_ns: now_ns, key, loading, settled: false },
                (pending @ Self::Pending { .. }, Some(_)) => pending,
                (Self::Visible { key: prev, .. }, Some(_)) if prev != key => Self::Pending { since_ns: now_ns, key },
                (Self::Visible { key: prev, .. }, None) if prev != key => Self::Idle,
                (Self::Visible { since_ns, settled, .. }, Some(loading)) => Self::Visible { since_ns, key, loading, settled: settled || due },
                (Self::Visible { since_ns, loading, settled: false, .. }, None) if !due => {
                    Self::Visible { since_ns, key, loading: complete(loading), settled: false }
                }
                (_, None) => Self::Idle,
            }
        };
        match *self {
            Self::Pending { since_ns, .. } => Some(since_ns.saturating_add(SHOW_DELAY_NS)),
            Self::Visible { since_ns, settled: false, .. } => Some(since_ns.saturating_add(layer_ui::LOADING_MIN_SHOWN_NS)),
            _ => None,
        }
    }

    fn settle(&mut self) {
        if let Self::Visible { settled, .. } = self { *settled = true; }
    }

    pub(crate) fn shown(&self) -> Option<T> {
        match self {
            Self::Visible { loading, .. } => Some(loading.clone()),
            _ => None,
        }
    }
}

pub(crate) enum SettingsBarFace {
    Settings { snapshot: Arc<UiSnapshot>, rect: Rect, fit: layer_ui::SettingsBarFit },
    Loading { rect: Rect, loading: layer_ui::BrushLoadingView },
    WorkspaceName { rect: Rect, names: Vec<Arc<str>>, active: usize, landscape: bool },
}

impl SettingsBarFace {
    pub(crate) fn workspace_name_rect(&self) -> Option<Rect> {
        match self {
            Self::WorkspaceName { rect, .. } => Some(*rect),
            Self::Settings { .. } | Self::Loading { .. } => None,
        }
    }
}

impl ctk::MorphFace for SettingsBarFace {
    fn rect(&self) -> Rect {
        match self {
            Self::Settings { rect, .. } | Self::Loading { rect, .. } | Self::WorkspaceName { rect, .. } => *rect,
        }
    }

    fn radius(&self) -> f32 {
        layer_ui_kit::components::header::canvas_bar_surface_radius(self.rect())
    }

    fn same_source(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Settings { snapshot: a, .. }, Self::Settings { snapshot: b, .. }) => {
                a.bar_view(layer_ui::CanvasBarSlot::Settings).and_then(|bar| bar.key.as_deref())
                    == b.bar_view(layer_ui::CanvasBarSlot::Settings).and_then(|bar| bar.key.as_deref())
            }
            (Self::Loading { .. }, Self::Loading { .. }) | (Self::WorkspaceName { .. }, Self::WorkspaceName { .. }) => true,
            _ => false,
        }
    }

    fn fades_presence(&self) -> bool {
        matches!(self, Self::WorkspaceName { .. })
    }
}
pub(crate) fn sync_phone_timers(components: &mut Components<CapyComponent>, state: &HostState) {
    components.schedule(
        ctk::hash_key("phone-name-bar-wake"),
        state.phone.pager.name_bar.borrow().wake_at_ns().map(|at| (at, ctk::Update::consumed().with_rebuild())),
    );
    components.schedule(
        ctk::hash_key("phone-slider-park-wake"),
        state.phone.sliders.wake_at_ns().map(|at| (at, ctk::Update::consumed().with_rebuild())),
    );
}
type CachedTheme = (Option<Arc<layer_ui::snapshot::SettingsSnapshot>>, Platform, bool, bool, u32, CapyTheme);

#[derive(Clone)]
pub(crate) struct ClosingDocument {
    pub(crate) shown: Arc<UiSnapshot>,
    pub(crate) latest: Arc<UiSnapshot>,
}

impl ClosingDocument {
    pub(crate) fn overlay_live(&mut self, next: Arc<UiSnapshot>) -> Arc<UiSnapshot> {
        self.latest = next;
        let turns = u32::from(self.latest.applied_quarter_turns.wrapping_sub(self.shown.applied_quarter_turns) % 4);
        if self.latest.geometry_epoch != self.shown.geometry_epoch
            || turns != 0
            || self.latest.camera.viewport != self.shown.camera.viewport
        {
            let shown = Arc::make_mut(&mut self.shown);
            Arc::make_mut(&mut shown.camera).resize_rotated(self.latest.camera.viewport, turns);
            shown.geometry_epoch = self.latest.geometry_epoch;
            shown.applied_quarter_turns = self.latest.applied_quarter_turns;
        }
        let mut presented = (*self.shown).clone();
        presented.revision = self.latest.revision;
        presented.geometry_epoch = self.latest.geometry_epoch;
        presented.applied_quarter_turns = self.latest.applied_quarter_turns;
        presented.phone_turn_generation = self.latest.phone_turn_generation;
        presented.change = self.latest.change;
        presented.acked_action_seq = self.latest.acked_action_seq;
        presented.workspace_ready = self.latest.workspace_ready;
        presented.glass_prepared = self.latest.glass_prepared;
        presented.fullscreen = self.latest.fullscreen;
        presented.settings_open = self.latest.settings_open;
        presented.gallery = self.latest.gallery.clone();
        presented.host = self.latest.host.clone();
        presented.settings = self.latest.settings.clone();
        presented.launch = self.latest.launch;
        presented.startup_backdrop = self.latest.startup_backdrop;
        presented.discards_kept = self.latest.discards_kept;
        presented.system_bars = self.latest.system_bars;
        presented.phone_edge_mask = self.latest.phone_edge_mask;
        presented.phone_android_exclusions = self.latest.phone_android_exclusions.clone();
        presented.command_search = self.latest.command_search.clone();
        presented.preferences = self.latest.preferences.clone();
        presented.progress = self.latest.progress.clone();
        presented.save_progress = self.latest.save_progress.clone();
        presented.application_menus = self.latest.application_menus.clone();
        Arc::new(presented)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RunningEdit {
    pub(crate) press: ctk::PressId,
    pub(crate) id: layer_ui::ContactId,
    pub(crate) started: bool,
    pub(crate) dispatch_seq: Option<u64>,
}

#[derive(Default)]
pub(crate) struct RunningEdits { entries: Vec<RunningEdit> }

impl RunningEdits {
    pub(crate) fn begin(&mut self, stream: u64, press: ctk::PressId) -> layer_ui::ContactId {
        let id = crate::panels::alloc_contact_id(stream);
        self.entries.push(RunningEdit { press, id, started: false, dispatch_seq: None });
        id
    }
    pub(crate) fn step(&mut self, stream: u64, phase: ContactPhase, press: ctk::PressId) -> Option<layer_ui::ContactId> {
        match phase {
            ContactPhase::Down => Some(self.begin(stream, press)),
            _ => self.get(press),
        }
    }
    pub(crate) fn get(&self, press: ctk::PressId) -> Option<layer_ui::ContactId> {
        self.entries.iter().rev().find_map(|e| (e.press == press).then_some(e.id))
    }
    pub(crate) fn has(&self, press: ctk::PressId) -> bool { self.entries.iter().any(|e| e.press == press && e.started) }
    pub(crate) fn mark_started(&mut self, id: layer_ui::ContactId) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) { e.started = true; }
    }
    pub(crate) fn bind_dispatch_seq(&mut self, id: layer_ui::ContactId, seq: u64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) { e.dispatch_seq = Some(seq); }
    }
    pub(crate) fn get_by_id(&self, id: layer_ui::ContactId) -> Option<RunningEdit> { self.entries.iter().find(|e| e.id == id).copied() }
    pub(crate) fn remove_id(&mut self, id: layer_ui::ContactId) { self.entries.retain(|e| e.id != id); }
    pub(crate) fn drain_where(&mut self, mut drop_if: impl FnMut(RunningEdit) -> bool) -> Vec<RunningEdit> {
        let mut removed = Vec::new();
        self.entries.retain(|e| if drop_if(*e) { removed.push(*e); false } else { true });
        removed
    }
}

pub(crate) struct HostState {
    pub(crate) shell: CapyShell,
    pub(crate) running_edits: RunningEdits,
    pub(crate) parts_builder: crate::targets::ScenePartBuilder,
    pub(crate) snapshot: Option<Arc<UiSnapshot>>,
    pub(crate) platform: Platform,
    pub(crate) layout: Arc<LayoutTree>,
    pub(crate) panels: PanelRegistry,
    pub(crate) workspace: WorkspaceController,
    pub(crate) drawer_transitions: HashMap<DrawerId, crate::drawers::DrawerTransition>,
    pub(crate) drawer_swipe: Option<crate::drawers::DrawerSwipe>,
    pub(crate) bubbles: BubblesController, pub(crate) panel_vectors: PanelVectorCache,
    pub(crate) allocator: StableTransformPool<PropertyTarget>,
    pub(crate) last_zen_mode: bool, pub(crate) zen_opacity: f32, pub(crate) zen_fade: ctk::StyleTweens<(), f32>,
    pub(crate) launch: layer_ui_kit::components::launch::LaunchTimeline,
    pub(crate) window_question: Option<std::sync::Arc<layer_ui_kit::components::header::overlays::WindowQuestion>>,
    pub(crate) copied: Option<crate::panels::CopyTarget>,
    pub(crate) session_recovery: Option<std::sync::Arc<layer_ui_kit::components::header::overlays::RecoveryPrompt>>,
    pub(crate) command_search: SearchDialogState,
    pub(crate) set_list: ctk::SearchList<layer_ui::SetListKey>,
    pub(crate) dialogs: layer_ui_kit::components::form::FormHost<crate::dialogs::DialogItem>,
    pub(crate) brush_settings: crate::brush_settings::BrushSettingsHost,
    pub(crate) calibration: crate::calibration::CalibrationHost,
    pub(crate) reading: crate::reading_popover::ReadingPopoverHost,
    pub(crate) phone: crate::phone::PhoneHostState,
    pub(crate) last_phone_settings_bar_opacity: f32,
    pub(crate) last_phone_sliders_opacity: f32,
    pub(crate) reduced_motion_override: Option<bool>,
    pub(crate) system_status: SystemStatus,
    pub(crate) window_control_order: ctk::WindowControlOrder,
    pub(crate) reports: SessionReports,
    pub(crate) settings_bar_motion: SettingsBarMotion,
    pub(crate) command_bar_settle: BarSettle,
    pub(crate) brush_loading_notice: LoadingNotice<layer_ui::BrushLoadingView, { layer_ui::BRUSH_LOADING_SHOW_DELAY_NS }>,
    running_job: Option<Arc<layer_ui::snapshot::RequestProgress>>,
    job_notice: LoadingNotice<Arc<layer_ui::snapshot::RequestProgress>, { layer_ui::snapshot::JOB_SHOW_DELAY_NS }>,
    running_save: Option<Arc<layer_ui::snapshot::RequestProgress>>,
    pub(crate) save_notice: LoadingNotice<Arc<layer_ui::snapshot::RequestProgress>, { layer_ui::snapshot::JOB_SHOW_DELAY_NS }>,
    pub(crate) settings_bar_morph: ctk::SurfaceMorph<SettingsBarFace>,
    pub(crate) file_drop: ctk::DropHover<layer_ui::FileDropHint>,
    pub(crate) cached_theme: RefCell<Option<CachedTheme>>,
    pub(crate) strip_corner: Cell<layer_ui::ColorStripCorner>,
    pub(crate) notice: ctk::TimedSurface<u64>,
    pub(crate) bar_more_rects: [Cell<Option<Rect>>; 2],
    pub(crate) window_active: bool,
    pub(crate) demand: RefCell<crate::panel_ctx::PanelRenderOutput>,
    pub(crate) retained_demand: RefCell<HashMap<ComponentKey, crate::panel_ctx::PanelRenderOutput>>,
    pub(crate) screen_switch: ctk::ScreenSwitch,
    pub(crate) screen_switch_turns: u8,
    pub(crate) canvas_cursor: CursorIcon,
    pub(crate) gallery_screen_last: Option<layer_ui::gallery::ScreenMode>,
    pub(crate) gallery_last_ack: u64,
    pub(crate) gallery_highest_flight: Option<(u64, layer_ui::gallery::GalleryFlightDirection, layer_ui::gallery::GalleryFlightPhase)>,
    pub(crate) gallery_sidebar_open: Option<(bool, bool)>,
    pub(crate) gallery_phone_sidebar_open: bool,
    pub(crate) gallery_sidebar_progress: f32,
    pub(crate) gallery_sidebar_width: f32,
    pub(crate) gallery_sidebar_resize: Option<ctk::DirectDrag<ctk::Splitter>>,
    pub(crate) gallery_sidebar_tween: ctk::style::RetainedTweens<(), f32>,
    pub(crate) gallery_scroll: ScrollView,
    pub(crate) gallery_parent_offsets: HashMap<String, f32>,
    pub(crate) gallery_sidebar_scroll: ScrollView,
    pub(crate) gallery_sidebar_expanded: crate::gallery::SidebarExpansion,
    pub(crate) gallery_rename: TextField,
    pub(crate) gallery_rename_id: Option<u64>,
    pub(crate) gallery_rename_target: Option<layer_ui::gallery::RenameTarget>,
    pub(crate) gallery_thumbs: ctk::AsyncResults<u64, (u64, u64, [u32; 2])>,
    pub(crate) gallery_flight: Option<crate::gallery::ActiveGalleryFlight>,
    pub(crate) gallery_flight_thumb: Option<layer_ui::gallery::GalleryThumb>,
    pub(crate) consumed_gallery_flight_serial: u64,
    pub(crate) glass_still: Option<(u64, Arc<ctk_scene::GlassStill>)>,
    pub(crate) closing_document: Option<Box<ClosingDocument>>,
    pub(crate) gallery_item_rects: RefCell<HashMap<u64, Rect>>,
    pub(crate) has_presented_scene: bool,
    pub(crate) navigator_generation: u64,
    pub(crate) navigator_ready_generation: Option<u64>,
    pub(crate) navigator_handoff: Option<layer_ui::NavigatorHandoff>,
    pub(crate) quick_menu_spring_tab: Option<(u32, Panel)>,
    pub(crate) pending_quick_menu_focus: bool,
    pub(crate) popup_opener_surface: Option<ctk_scene::SurfaceId>,
    pub(crate) built_owner_popups: Vec<ctk_scene::SurfaceId>,
}

impl Deref for HostState { type Target = CapyShell; fn deref(&self) -> &CapyShell { &self.shell } }
impl DerefMut for HostState { fn deref_mut(&mut self) -> &mut CapyShell { &mut self.shell } }
impl AsMut<CapyShell> for HostState { fn as_mut(&mut self) -> &mut CapyShell { &mut self.shell } }

impl HostState {
    pub(crate) fn clear_gallery_flight(&mut self) { (self.gallery_flight, self.gallery_flight_thumb) = (None, None); }
    pub(crate) fn retire_gallery_flight_serial(&mut self) { if let Some(s) = self.gallery_flight.and_then(|f| f.serial) { self.consumed_gallery_flight_serial = self.consumed_gallery_flight_serial.max(s); } }
    pub(crate) fn settle_gallery_flight(&mut self) {
        if let Some(f) = self.gallery_flight.as_mut() && f.serial.is_none() && f.dispatch_seq.is_some() && f.phase == layer_ui::gallery::GalleryFlightPhase::Pending {
            (f.settled, f.whole, f.capture_pending, f.retain_gen, self.gallery_flight_thumb) = (true, None, false, 0, None);
            return;
        }
        self.retire_gallery_flight_serial();
        self.clear_gallery_flight();
    }
    pub(crate) fn pending_open(&self) -> Option<&crate::gallery::ActiveGalleryFlight> {
        self.gallery_flight.as_ref().filter(|f| !f.settled && f.direction == layer_ui::gallery::GalleryFlightDirection::Open && f.phase == layer_ui::gallery::GalleryFlightPhase::Pending)
    }

    pub(crate) fn document_stand_in_texture(&self, snapshot: &UiSnapshot) -> Option<u64> {
        snapshot.gallery.active_key().and_then(|k| crate::gallery::item_picture(self, &snapshot.gallery, k, true).0)
    }

    pub(crate) fn file_drop_row(&self, snapshot: &UiSnapshot) -> Option<layer_ui::LayerDropHint> {
        let hint = self.file_drop.current().filter(|hint| hint.accepted)?;
        let layer_ui::FileDropTarget::Layer { id, fraction } = hint.target else { return None };
        let row = snapshot.document.layers.iter().find(|layer| layer.id == id)?;
        Some(layer_ui::LayerDropHint { target: id, position: layer_ui::image_drop_position(row.group, row.bottom_paper, fraction), effect_owner: None })
    }
    pub(crate) fn has_layout_motion(&self) -> bool {
        self.bubbles.interaction.has_layout_motion() || !self.zen_fade.is_empty() || self.gallery_sidebar_tween.active().next().is_some() || self.workspace.has_size_transition() || !self.drawer_transitions.is_empty() || self.settings_bar_motion.is_settling() || self.settings_bar_morph.is_animating() || self.command_bar_settle.is_active() || self.phone.has_layout_motion()
    }
    pub(crate) fn is_hidden_open_for(&self, key: Option<layer_ui::gallery::DrawingKey>) -> bool {
        self.screen_switch.hides_live_canvas() && self.gallery_flight.is_some_and(|f| {
            !f.settled && f.direction == layer_ui::gallery::GalleryFlightDirection::Open && f.key().zip(key).is_some_and(|(a, b)| a == b)
        })
    }
    pub(crate) fn is_animating(&self, components: &Components<CapyComponent>) -> bool {
        self.has_layout_motion() || self.popups.is_animating() || self.launch.animating()
            || self.screen_switch.needs_tick(layer_ui_kit::CAPY_METRICS.motion.shared_element())
            || components.has_active_transitions() || components.iter().any(CapyComponent::has_active_slide)
            || self.snapshot.as_ref().is_some_and(|s| s.progress.is_some())
    }

    fn with_platform(platform: Platform, header_mount: MountId, corner_curve: ctk_scene::CornerCurve) -> Self {
        let probes = window_control_probes(header_mount);
        let shell = WindowShell::new(ComponentKey::Header, ComponentKey::Popups, probes, corner_curve);
        let shell = if platform.touch_primary() { shell.with_primary_input(ctk::PrimaryInput::Touch) } else { shell };
        Self {
            shell,
            running_edits: RunningEdits::default(),
            parts_builder: crate::targets::ScenePartBuilder::default(),
            snapshot: None, platform, layout: Arc::default(),
            panels: PanelRegistry::new(), workspace: WorkspaceController::new(), drawer_transitions: HashMap::new(), drawer_swipe: None,
            bubbles: BubblesController::new(), panel_vectors: PanelVectorCache::default(),
            allocator: StableTransformPool::new(),
            last_zen_mode: false, zen_opacity: 1.0, zen_fade: ctk::StyleTweens::new(),
            launch: Default::default(),
            window_question: None, copied: None, session_recovery: None,
            command_search: SearchDialogState::new(crate::panel_ctx::scroll_keys::OverlayScroll::CommandResults.key()).with_clear_on_escape(),
            set_list: ctk::SearchList::new(crate::panel_ctx::scroll_keys::OverlayScroll::SetList.key()),
            dialogs: Default::default(),
            brush_settings: Default::default(),
            calibration: Default::default(),
            reading: Default::default(),
            phone: crate::phone::PhoneHostState::new(),
            last_phone_settings_bar_opacity: 1.0,
            last_phone_sliders_opacity: 1.0,
            reduced_motion_override: None,
            system_status: SystemStatus::default(),
            window_control_order: ctk::WindowControlOrder::default(),
            reports: SessionReports::default(),
            settings_bar_motion: SettingsBarMotion::default(),
            command_bar_settle: BarSettle::default(),
            brush_loading_notice: LoadingNotice::Idle,
            running_job: None,
            job_notice: LoadingNotice::Idle,
            running_save: None,
            save_notice: LoadingNotice::Idle,
            settings_bar_morph: ctk::SurfaceMorph::default(),
            file_drop: ctk::DropHover::default(),
            cached_theme: RefCell::new(None),
            strip_corner: Cell::default(),
            notice: ctk::TimedSurface::default(),
            bar_more_rects: [Cell::new(None), Cell::new(None)],
            window_active: true,
            demand: RefCell::default(),
            retained_demand: RefCell::default(),
            screen_switch: ctk::ScreenSwitch::new(ctk::ScreenTarget::Primary),
            screen_switch_turns: 0,
            canvas_cursor: CursorIcon::Default,
            gallery_screen_last: None,
            gallery_last_ack: 0,
            gallery_highest_flight: None,
            gallery_sidebar_open: None,
            gallery_phone_sidebar_open: false,
            gallery_sidebar_progress: 0.0,
            gallery_sidebar_width: layer_ui::gallery::SIDEBAR_WIDTH,
            gallery_sidebar_resize: None,
            gallery_sidebar_tween: ctk::style::RetainedTweens::default(),
            gallery_parent_offsets: HashMap::new(),
            gallery_scroll: ScrollView::new(layer_ui_kit::components::gallery::gallery_scroll_key()),
            gallery_sidebar_scroll: ScrollView::new(layer_ui_kit::components::gallery::gallery_sidebar_scroll_key()),
            gallery_sidebar_expanded: HashMap::new(),
            gallery_rename: TextField::new(ctk::TextFieldKind::Text),
            gallery_rename_id: None,
            gallery_rename_target: None,
            gallery_thumbs: ctk::AsyncResults::default(),
            gallery_flight: None,
            gallery_flight_thumb: None,
            consumed_gallery_flight_serial: 0,
            glass_still: None,
            closing_document: None,
            gallery_item_rects: RefCell::new(HashMap::new()),
            has_presented_scene: false,
            navigator_generation: 0,
            navigator_ready_generation: None,
            navigator_handoff: None,
            quick_menu_spring_tab: None,
            pending_quick_menu_focus: false,
            popup_opener_surface: None,
            built_owner_popups: Vec::new(),
        }
    }
    pub(crate) fn drop_surface_at(
        &self,
        pos: [f32; 2],
        source: Option<PointerSource>,
        dragged: DraggedSurface,
    ) -> layer_ui::DropSurface {
        let mut offsets = Vec::new();
        self.layout.scroll_hit_offsets(Some(self), None, &mut offsets);
        self.layout.drop_surface_at(pos, &offsets, source, dragged)
    }
    pub(crate) fn glass_prepared(snapshot: &UiSnapshot) -> bool {
        let settings = &snapshot.settings;
        snapshot.glass_prepared || !CapyTheme::from_palette(&settings.palette, settings.theme == Theme::Dark).with_high_contrast(settings.high_contrast).uses_glass()
    }
    pub(crate) fn frame_theme(&self, dark: Option<bool>) -> CapyTheme {
        self.layout.theme.unwrap_or_else(|| self.resolved_theme(dark))
    }
    pub(crate) fn resolved_theme(&self, dark_override: Option<bool>) -> CapyTheme {
        let (settings_arc, platform, dark) = match &self.snapshot {
            Some(snap) => (Some(&snap.settings), snap.settings.platform, dark_override.unwrap_or(snap.settings.theme == Theme::Dark)),
            None => (None, self.platform, dark_override.unwrap_or(true)),
        };
        let high_contrast = settings_arc.is_some_and(|s| s.high_contrast);
        let hdr_headroom = self.snapshot.as_ref().map_or(1.0, |snap| snap.display_headroom);
        let hdr_bits = hdr_headroom.to_bits();
        if let Some((cs, cp, cd, chc, chdr, theme)) = self.cached_theme.borrow().as_ref()
            && *cp == platform && *cd == dark && *chc == high_contrast && *chdr == hdr_bits
            && match (cs, settings_arc) { (Some(a), Some(b)) => Arc::ptr_eq(a, b), (None, None) => true, _ => false }
        { return theme.with_backdrop(layer_ui_kit::theme::Backdrop::for_window(platform, self.window_chrome.chrome().control_shape, self.window_active)); }
        let theme_enum = if dark { Theme::Dark } else { Theme::Light };
        let computed = match settings_arc {
            Some(s) => CapyTheme::from_palette(&s.palette_for(theme_enum), dark),
            None => CapyTheme::for_theme(&layer_ui::Settings::default(), theme_enum, platform),
        }
        .with_high_contrast(high_contrast)
        .with_hdr_headroom(hdr_headroom);
        *self.cached_theme.borrow_mut() = Some((settings_arc.cloned(), platform, dark, high_contrast, hdr_bits, computed));
        computed.with_backdrop(layer_ui_kit::theme::Backdrop::for_window(platform, self.window_chrome.chrome().control_shape, self.window_active))
    }

    pub(crate) fn localizer(&self) -> Arc<Localizer> {
        self.snapshot.as_deref().map(|s| s.settings.localization.clone())
            .unwrap_or_else(|| Localizer::shared(UiLanguage::English))
    }
    pub(crate) fn pending_close_confirm(&self) -> Option<(u32, &str)> {
        pending_close_confirm(&self.snapshot.as_ref()?.host.requests)
    }
    pub(crate) fn front_modal_open(&self, snap: &UiSnapshot) -> bool {
        self.window_question.is_some() || snap.command_search.is_some()
            || pending_close_confirm(&snap.host.requests).is_some() || crate::overlays::modal_open(snap)
    }
    pub(crate) fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        let max_y = self.layout.scroll_bindings.get(&key).map(|b| b.max_scroll_y);
        self.scroll_view_mut(key).is_some_and(|view| view.sync_offset(offset_y, max_y))
    }
    fn form_hosts(&self) -> [(ComponentKey, &layer_ui_kit::components::form::FormHost<crate::dialogs::DialogItem>); 3] {
        [
            (ComponentKey::Popups, &self.dialogs),
            (ComponentKey::BrushSettings, &self.brush_settings.form),
            (ComponentKey::Calibration, &self.calibration.form),
        ]
    }
    pub(crate) fn has_active_form_editor(&self, node: NodeId) -> bool { self.form_field(node).is_some() }
    pub(crate) fn form_is_scrub(&self, item: &crate::dialogs::DialogItem) -> bool {
        self.dialogs.is_scrub(item) || self.brush_settings.form.is_scrub(item) || self.calibration.form.is_scrub(item)
    }
    fn form_field(&self, node: NodeId) -> Option<(ComponentKey, &TextField)> {
        self.form_hosts().into_iter().find_map(|(owner, form)| form.focused(Some(node)).map(|field| (owner, field)))
            .or_else(|| self.brush_settings.library.active_field(node).map(|field| (ComponentKey::BrushSettings, field)))
            .or_else(|| self.brush_settings.numeric_editor(node).map(|field| (ComponentKey::BrushSettings, field)))
            .or_else(|| crate::set_list::field(&self.set_list, node).map(|field| (ComponentKey::SetList, field)))
    }
    fn form_field_mut(&mut self, node: NodeId) -> Option<&mut TextField> {
        if let Some(field) = self.brush_settings.library.active_field_mut(node) {
            return Some(field);
        }
        [&mut self.dialogs, &mut self.brush_settings.form, &mut self.calibration.form]
            .into_iter()
            .find_map(|form| form.focused_field(Some(node)))
            .or_else(|| crate::set_list::field_mut(&mut self.set_list, node))
    }
    fn scroll_views(&self) -> impl Iterator<Item = &ScrollView> {
        self.panels.scroll_views().chain(self.dialogs.scroll_views())
            .chain(self.brush_settings.form.scroll_views())
            .chain(&self.brush_settings.dynamics_scroll)
            .chain(self.brush_settings.library.scroll_views())
            .chain(self.calibration.form.scroll_views())
            .chain([&self.gallery_scroll, &self.gallery_sidebar_scroll, self.workspace.zoom.scroll(), self.phone.menu_nav.scroll(), &self.phone.drawer_scroll, self.command_search.results(), self.set_list.search().results()])
    }
    pub(crate) fn scroll_view_mut(&mut self, key: ScrollAreaKey) -> Option<&mut ScrollView> {
        self.panels.scroll_views_mut().chain(self.dialogs.scroll_views_mut())
            .chain(self.brush_settings.form.scroll_views_mut())
            .chain(&mut self.brush_settings.dynamics_scroll)
            .chain(self.brush_settings.library.scroll_views_mut())
            .chain(self.calibration.form.scroll_views_mut())
            .chain([&mut self.gallery_scroll, &mut self.gallery_sidebar_scroll, self.workspace.zoom.scroll_mut(), self.phone.menu_nav.scroll_mut(), &mut self.phone.drawer_scroll, self.command_search.results_mut(), self.set_list.search_mut().results_mut()]).find(|view| view.key() == key)
    }
    pub(crate) fn live_scroll_offset(&self, key: ScrollAreaKey) -> Option<f32> { self.scroll_views().find(|view| view.key() == key).map(ScrollView::held_offset_y) }
    #[cfg(test)]
    pub(crate) fn requested_scroll_offset(&self, key: ScrollAreaKey) -> Option<f32> { self.scroll_views().find(|view| view.key() == key).map(ScrollView::offset_y) }
    pub(crate) fn show_under_rect(&self) -> Option<Rect> {
        self.brush_settings.library.show_under_rect().or_else(|| self.panels.show_under_rect())
    }
    pub(crate) fn presented_snapshot<'a>(&'a self, layout: &'a LayoutTree) -> Option<&'a UiSnapshot> {
        presented_snapshot_in(self.has_presented_scene, self.snapshot.as_deref(), layout)
    }
    pub(crate) fn bar_more_rect(&self, slot: layer_ui::CanvasBarSlot) -> Option<Rect> {
        self.bar_more_rects[usize::from(slot.is_settings())].get()
    }
    pub(crate) fn set_bar_more_rect(&self, slot: layer_ui::CanvasBarSlot, rect: Option<Rect>) {
        self.bar_more_rects[usize::from(slot.is_settings())].set(rect);
    }
    pub(crate) fn with_panel<R>(
        &mut self, layout: &LayoutTree, mount: MountId, scroll_offsets: &[ScrollHitOffset],
        f: impl FnOnce(&mut dyn PanelModule, &mut PanelEventCtx<'_>) -> R,
    ) -> Option<R> {
        let had_rename = self.panels.mount_has_inline_rename(mount);
        let area = crate::bubbles::bubble_work_area(self.snapshot.as_deref(), layout.resolved.as_deref(), layout.viewport);
        self.bubbles.interaction.set_work_area(area);
        let result = {
            let snap = presented_snapshot_in(self.has_presented_scene, self.snapshot.as_deref(), layout);
            let is_primary = self.panels.is_primary(mount);
            let control_surface = self.panels.control_surface_for(mount, snap);
            let bar_slot = self.panels.bar_slot_for(mount, snap);
            let outer_scroll = (self.panels.slot_for(mount) == Some(crate::hit::PanelSlot::Drawer(DrawerId::Phone)))
                .then_some(&mut self.phone.drawer_scroll);
            let mut ctx = panel_event_ctx(is_primary, control_surface, bar_slot, snap, self.snapshot.as_deref(), Some(&self.layout), layout, mount, scroll_offsets, outer_scroll, &mut self.shell.next_action_seq, &mut self.bubbles.interaction, &mut self.running_edits);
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

#[derive(Clone, Copy)]
pub(crate) struct BuildFrameCtx<'a> {
    pub(crate) snapshot: Option<&'a UiSnapshot>, pub(crate) effective_layout: Option<&'a DockLayout>,
    pub(crate) resolved: Option<&'a ResolvedLayout>,
    pub(crate) drawers: &'a [crate::drawers::PresentedDrawer],
    pub(crate) bridges: &'a layer_ui_kit::components::surface::PanelBridgeLayout,
    pub(crate) splice_moved: &'a [ComponentKey],
    pub(crate) header_geometry: Option<&'a HeaderGeometry>,
    pub(crate) theme: CapyTheme,
    pub(crate) chrome: WindowChromeState,
    pub(crate) zen_effect: EffectId, pub(crate) zen_fading: bool, pub(crate) zen_hidden: bool,
    pub(crate) launch: Option<(EffectId, layer_ui_kit::components::launch::LaunchFrame)>, pub(crate) optimistic_sdr: Option<layer_core::color::hdr::SdrRendition>,
    pub(crate) viewport: [f32; 2],
    pub(crate) usable_viewport: Rect,
    pub(crate) dialog_visible: layer_ui::Bounds,
    pub(crate) want_inventory: bool, pub(crate) scrollbars: &'a ctk::ScrollbarReveal,
    pub(crate) system_status: &'a SystemStatus, pub(crate) now_ns: u64,
    pub(crate) window_control_order: ctk::WindowControlOrder,
    pub(crate) gallery: ctk::Presence,
    pub(crate) gallery_effect: EffectId,
    pub(crate) gallery_sidebar_progress: f32,
    pub(crate) gallery_chrome_progress: f32,
    pub(crate) gallery_sidebar_width: f32,
    pub(crate) canvas_chrome: ctk::Presence,
    pub(crate) canvas_chrome_effect: EffectId,
    pub(crate) canvas_chrome_moving: bool,
    pub(crate) transition_backdrop: ctk::Presence,
    pub(crate) transition_backdrop_fill: bool,
    pub(crate) gallery_hidden_hero_index: Option<usize>,
    pub(crate) hero_frame: Option<(ctk::HeroPose, f32)>,
    pub(crate) hero_progress: f32,
    pub(crate) hero_doc_aspect: Option<f32>,
    pub(crate) hero_effect: EffectId,
    pub(crate) hero_backing: Option<ctk_scene::Color>,
    pub(crate) settings_bar_rect: Option<Rect>,
    pub(crate) settings_bar_fit: Option<&'a layer_ui::SettingsBarFit>,
    pub(crate) phone_sheet_progress: f32,
    pub(crate) phone_sliders_effect: EffectId,
    pub(crate) settings_bar_zen_hidden: bool,
    pub(crate) phone_settings_bar_effect: EffectId,
    pub(crate) phone_settings_bar_opacity: f32,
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
    state: &'a mut HostState, layout: Arc<LayoutTree>, origin: Option<Arc<LayoutTree>>, scroll_offsets: &'a [ScrollHitOffset],
    focused: Option<NodeId>, focused_hit: Option<LocalHit>, focus_hit: Option<(NodeId, LocalHit)>, now_ns: u64,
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
    ) -> Self { Self::with_contact(state, layout, None, scroll_offsets, focused, now_ns) }
    fn with_contact(
        state: &'a mut HostState, layout: Arc<LayoutTree>, origin: Option<Arc<LayoutTree>>, scroll_offsets: &'a [ScrollHitOffset],
        focused: Option<NodeId>, now_ns: u64,
    ) -> Self { Self { state, layout, origin, scroll_offsets, focused, focused_hit: None, focus_hit: None, now_ns } }
    pub(crate) fn layout(&self) -> &LayoutTree { &self.layout }
    pub(crate) fn layout_arc(&self) -> Arc<LayoutTree> { self.layout.clone() }
    pub(crate) fn hit_layout(&self) -> &LayoutTree { self.origin.as_deref().unwrap_or(&self.layout) }
    pub(crate) fn snapshot(&self) -> Option<&UiSnapshot> { self.state.presented_snapshot(self.hit_layout()) }
    pub(crate) fn snapshot_arc(&self) -> Option<Arc<UiSnapshot>> {
        let layout = self.hit_layout();
        if self.state.has_presented_scene || layout.snapshot.is_some() { layout.snapshot.clone() } else { self.state.snapshot.clone() }
    }
    pub(crate) fn ref_is_live(&self, source: layer_ui::ControlRef) -> bool {
        self.state.snapshot.as_deref().is_none_or(|live| live.controls.has_ref(source))
    }
    pub(crate) fn wrap_live_control(&self, surface: layer_ui::ControlSurface, action: UiAction) -> Option<UiAction> {
        let source = self.snapshot()?.controls.find_action(surface, &action)?;
        self.ref_is_live(source).then(|| layer_ui::ControlInput::activate(source, action))
    }
    pub(crate) fn parts(&self) -> &ScenePartTables { &self.hit_layout().parts }
    pub(crate) fn hits(&self) -> &SceneHits { &self.layout.hits }
    pub(crate) fn rect_of(&self, hit: LocalHit) -> Option<Rect> { self.layout.hits.rect_of(self.scroll_offsets, &hit) }
    pub(crate) fn whole_rect_of(&self, hit: LocalHit) -> Option<Rect> { self.layout.hits.whole_rect_of(self.scroll_offsets, &hit) }
    pub(crate) fn find_at<R>(&self, pos: [f32; 2], mut find: impl FnMut(&ScenePartTables, LocalHit) -> Option<R>) -> Option<R> {
        ctk::drop_target_at(&self.layout.hits, self.scroll_offsets, pos, |hit| find(&self.layout.parts, hit.target))
    }

    pub(crate) fn state(&self) -> &HostState { self.state }
    pub(crate) fn state_mut(&mut self) -> &mut HostState { self.state }
    pub(crate) fn focused_hit(&self) -> Option<LocalHit> { self.focused_hit }
    pub(crate) fn focus_hit(&self, node: NodeId) -> Option<LocalHit> {
        self.focus_hit
            .filter(|(id, _)| *id == node)
            .map(|(_, hit)| hit)
            .or_else(|| (self.focused == Some(node)).then_some(self.focused_hit).flatten())
    }
    pub(crate) fn focused(&self) -> Option<NodeId> { self.focused }

    pub(crate) fn tool_click(
        &mut self,
        surface: layer_ui::ControlSurface,
        declared: Option<(layer_ui::DrawerAnchor, &UiAction)>,
        fallback: Option<layer_ui::ControlInput>,
        event: &ctk::PointerEvent,
    ) -> Option<ctk::Update<AppIntent>> {
        let (anchor, raw) = declared?;
        if !event.is_double_click() { return None; }
        let source = self.snapshot()?.controls.surface(surface)?.find_tile_double_click(anchor, raw)?;
        if !self.ref_is_live(source) { return None; }
        Some(ctk::Update::intent(AppIntent::from(layer_ui::ControlInput::double_tap(source, raw.clone(), fallback))))
    }

    pub(crate) fn click_panel_hit(&mut self, hit: LocalHit, event: &ctk::PointerEvent) -> Option<ctk::Update<AppIntent>> {
        let snap = self.snapshot_arc();
        let part = self.parts().panel(hit);
        if let Some(reset) = self.parts().bar_reset(hit) {
            if matches!(part, Some((_, PanelPart::BarSettingReset { .. }))) {
                if !self.ref_is_live(reset.control) { return Some(ctk::Update::consumed()); }
                let action = if event.is_double_click() { layer_ui::ControlInput::double_tap_reset(reset.control, None) } else { layer_ui::ControlInput::tap(reset.control) };
                return Some(ctk::Update::intent(AppIntent::from(action)).with_rebuild());
            }
            if event.is_double_click() && let Some((_, PanelPart::Action { action, .. })) = &part && self.ref_is_live(reset.control) {
                let fb = match action { UiAction::Control { input } => Some(input.clone()), _ => None };
                return Some(ctk::Update::intent(AppIntent::from(layer_ui::ControlInput::double_tap_reset(reset.control, fb))).with_rebuild());
            }
        }
        let (declared, fallback) = match part {
            Some((panel, PanelPart::ToolbarTile { tile_id, control })) => {
                let raw = UiAction::ActivateTile { panel, tile: tile_id };
                let fb = snap.as_deref()
                    .and_then(|s| s.controls.find_action(layer_ui::ControlSurface::WorkspaceTiles, &raw))
                    .map(|source| layer_ui::ControlInput::Activate { source, action: Box::new(raw) });
                let dc = snap.as_deref().and_then(|snap| snap.toolbar_tile(panel, tile_id, control))
                    .and_then(|view| Some((layer_ui::DrawerAnchor::Tile { panel, tile: tile_id }, view.double_click.as_ref()?)));
                (dc, fb)
            }
            _ => (None, None),
        };
        self.tool_click(layer_ui::ControlSurface::WorkspaceTiles, declared, fallback, event).or_else(|| self.activate_panel_hit(hit))
    }

    pub(crate) fn activate_panel_hit(&mut self, hit: LocalHit) -> Option<ctk::Update<AppIntent>> {
        if let Some(part) = self.parts().workspace(hit) {
            match part {
                crate::workspace::WorkspacePart::PanelTab { group, panel, .. } => {
                    return Some(ctk::Update::intent(AppIntent::from(UiAction::SelectPanelTab { group, panel })));
                }
                crate::workspace::WorkspacePart::QuickMenuTab { menu, panel, .. } => {
                    return Some(ctk::Update::intent(AppIntent::from(UiAction::QuickMenu {
                        action: layer_ui::QuickMenuAction::SelectTab {
                            menu,
                            panel,
                            top_left: self.layout.quick_menu_top_left(),
                        },
                    })));
                }
                crate::workspace::WorkspacePart::ZoomItem(_) | crate::workspace::WorkspacePart::ZoomButton(_) => {
                    let snap = self.state.snapshot.clone()?;
                    return self.state.workspace.zoom.activate(part, &snap);
                }
                _ => {}
            }
        }
        let rect = self.layout.hits.visible_rect(self.scroll_offsets, |h| *h == hit)?;
        let (panel, part) = self.parts().panel(hit)?;
        let snap = self.snapshot_arc()?;
        if panel == Panel::Layers && !crate::panels::layers::row_control_is_live(&part, self.state.snapshot.as_deref()?) {
            return Some(ctk::Update::ignored());
        }
        if let PanelPart::ToolbarTile { tile_id, control } = part {
            let view = snap.toolbar_tile(panel, tile_id, control)?;
            if !view.enabled && !view.has_variants { return None; }
            if view.menu {
                let node = crate::panel_ctx::scoped_panel_node((!self.state.panels.is_primary(hit.mount)).then_some(hit.mount),
                    a11y::toolbar_tile_node_id(panel, tile_id));
                return crate::popup::tool_menu(&snap, layer_ui::DrawerAnchor::Tile { panel, tile: tile_id }, rect, (hit.mount, Some(node)))
                    .map(ctk::Update::intent);
            }
            if control.slider().is_none() {
                if let Some(action) = control.direct_gallery_action() {
                    return Some(ctk::Update::intent(AppIntent::from(action)));
                }
                let raw = UiAction::ActivateTile { panel, tile: tile_id };
                let Some(source) = snap.controls.find_action(layer_ui::ControlSurface::WorkspaceTiles, &raw) else {
                    debug_assert!(false, "enabled toolbar tile ({panel:?}, {tile_id}) has no live binding");
                    return Some(ctk::Update::consumed());
                };
                if !self.ref_is_live(source) { return Some(ctk::Update::consumed()); }
                return Some(ctk::Update::intent(AppIntent::from(layer_ui::ControlInput::activate(source, raw))));
            }
        }
        self.activate_panel_part(hit.mount, &part, rect)
    }

    pub(crate) fn show_context_hit(&mut self, hit: LocalHit, opener: NodeId) -> Option<ctk::Update<AppIntent>> {
        let anchor = self.layout.hits.visible_rect(self.scroll_offsets, |h| *h == hit)?;
        if let Some((_, part)) = self.parts().panel(hit) {
            let update = self.with_panel(hit.mount, |v, ctx| v.event(crate::panels::PanelEvent::ContextMenu { part: &part, anchor, opener, ctx }));
            if update.consumed { return Some(update); }
        }
        crate::popup::open_context_menu(self, hit, anchor, None, false, Some(opener))
    }

    pub(crate) fn activate_panel_part(&mut self, mount: MountId, part: &PanelPart, rect: Rect) -> Option<ctk::Update<AppIntent>> {
        match part {
            PanelPart::LayerBlendButton { document_id, layer_id, node } => {
                let key = AppPopupKey::LayerBlend { document_id: document_id.clone(), layer_id: *layer_id, opener_mount: mount };
                key.published_model(self.state.snapshot.as_deref()?).map(|_| ctk::Update::intent(
                    MenuSource::Published(key).open(rect, Some((mount, Some(*node))))
                ).with_focus(*node))
            }
            PanelPart::ToolbarTile { .. } | PanelPart::LocalButton { .. } | PanelPart::LayerFooterMore { .. } | PanelPart::LayerSwipeAction { .. } | PanelPart::PaletteChoice(_) | PanelPart::PaletteName { .. } | PanelPart::PaletteSwatch { .. } => Some(self.with_panel(mount, |v, ctx| v.event(
                crate::panels::PanelEvent::Activate { part, hit_rect: rect, ctx }
            ))),
            PanelPart::ProofMode { mode, document_epoch } => Some(ctk::Update::intent(AppIntent::from(ProofAction::Mode { mode: *mode, document_epoch: Some(*document_epoch) }))),
            PanelPart::LayerRow { document, id, .. } => {
                let snap = self.state.snapshot.as_ref()?;
                if snap.document.document_file.epoch != *document { return None; }
                let row = crate::a11y::layer_row_node_id(mount, *document, *id);
                let content = layer_ui::LayerRowControl::Content;
                let action = if self.focused == Some(layer_ui_kit::components::layer_row::LayerRowSemantics::control(row, content)) {
                    content.action(snap.document.layers.iter().find(|l| l.id == *id)?)?
                } else { UiAction::Layer { action: LayerAction::SelectRow { id: *id, extend: false, toggle: false } } };
                let action = match action {
                    UiAction::Layer { .. } | UiAction::Selection { .. } => UiAction::layer_edit(layer_ui::LayerEditTarget::document(*document), action),
                    other => other,
                };
                Some(ctk::Update::intent(AppIntent::from(action)))
            }
            PanelPart::Menu { .. } => crate::panels::menu_part_update(part, rect, mount, self.state.snapshot.as_deref()?),
            other => {
                let action = other.button_action()?;
                let typing = self.state.snapshot.as_ref().is_some_and(|snap| snap.text_typing.is_some());
                let inner = match action { UiAction::Control { input } => input.inner_action().unwrap_or(action), action => action.unscoped() };
                let action = match inner {
                    UiAction::Text { action: layer_ui::TextAction::Fonts { beside: None, layer } } if !typing => UiAction::Text { action: layer_ui::TextAction::Fonts {
                        layer: *layer, beside: Some([rect.x, rect.y, rect.width, rect.height].map(|side| side.round() as i32)),
                    } },
                    _ => action.clone(),
                };
                Some(ctk::Update::intent(AppIntent::from(action)))
            }
        }
    }
    pub(crate) fn now_ns(&self) -> u64 { self.now_ns }
    pub(crate) fn with_panel(
        &mut self, mount: MountId,
        f: impl FnOnce(&mut dyn PanelModule, &mut PanelEventCtx<'_>) -> ctk::Update<AppIntent>,
    ) -> ctk::Update<AppIntent> {
        let hit_layout = self.origin.as_deref().unwrap_or(&self.layout);
        self.state.with_panel(hit_layout, mount, self.scroll_offsets, f).unwrap_or_else(ctk::Update::ignored)
    }
}
fn presented_snapshot_in<'a>(has_presented_scene: bool, live: Option<&'a UiSnapshot>, layout: &'a LayoutTree) -> Option<&'a UiSnapshot> {
    if has_presented_scene || layout.snapshot.is_some() { layout.snapshot.as_deref() } else { live }
}

pub(crate) fn owner_popups_in(
    state: &HostState,
    snapshot: Option<&UiSnapshot>,
) -> Vec<ctk_scene::SurfaceEntry> {
    let Some(snap) = snapshot else { return Vec::new() };
    let mut out = Vec::new();
    if let Some(entry) = state.workspace.zoom.surface_entry(snap) {
        out.push(entry);
    }
    out.extend(crate::set_list::surface_entry(&state.set_list, snap));
    let brush_parent = snap
        .brush_settings
        .as_deref()
        .filter(|view| view.anchored)
        .and_then(|_| snap.customization.drawer.as_ref().filter(|drawer| drawer.is_picker()))
        .and_then(|drawer| crate::scene::drawer_surface(snap, crate::hit::DrawerId::from_anchor(drawer.anchor)));
    if let Some(entry) = crate::brush_settings::dynamics_surface_entry(state, snap, brush_parent) {
        out.push(entry);
    }
    state.panels.live_popups(snap, &mut out);
    if let Some(entry) = state.phone.slider_popup_entry(snap) {
        out.push(entry);
    }
    out
}

pub(crate) fn merge_live_surfaces(
    state: &HostState,
    components: &Components<CapyComponent>,
    snapshot: Option<&UiSnapshot>,
    owners: Vec<ctk_scene::SurfaceEntry>,
) -> Vec<ctk_scene::SurfaceEntry> {
    let mut live: Vec<_> = if snapshot.is_some_and(|snap| !state.front_modal_open(snap) && state.pending_open().is_none()) {
        snapshot.map(|s| s.open_surfaces.iter().map(|e| e.entry).collect()).unwrap_or_default()
    } else {
        Vec::new()
    };
    for &entry in components.scene_popups() {
        if state.built_owner_popups.contains(&entry.id) {
            if let Some(&updated) = owners.iter().find(|o| o.id == entry.id) {
                live.push(updated);
            }
            continue;
        }
        live.push(entry);
    }
    for entry in owners {
        if live.iter().any(|existing| existing.id == entry.id)
            || state.built_owner_popups.contains(&entry.id)
        {
            continue;
        }
        live.push(entry);
    }
    if let Some(entry) = state.popups.menu_surface_entry(state.popup_opener_surface) {
        live.push(entry);
    }
    live
}

pub(crate) fn live_surfaces_in(
    state: &HostState,
    components: &Components<CapyComponent>,
    snapshot: Option<&UiSnapshot>,
) -> Vec<ctk_scene::SurfaceEntry> {
    let owners = owner_popups_in(state, snapshot);
    merge_live_surfaces(state, components, snapshot, owners)
}
#[allow(clippy::too_many_arguments)]
fn panel_event_ctx<'a>(
    is_primary: bool, control_surface: Option<layer_ui::ControlSurface>, bar_slot: Option<layer_ui::CanvasBarSlot>, snapshot: Option<&'a UiSnapshot>, live_snapshot: Option<&'a UiSnapshot>, live_layout: Option<&'a LayoutTree>, layout: &'a LayoutTree, mount: MountId, scroll_offsets: &'a [ScrollHitOffset],
    outer_scroll: Option<&'a mut ScrollView>,
    next_action_seq: &'a mut u64, bubbles: &'a mut layer_ui_kit::components::bubble::BubbleInteraction,
    edits: &'a mut RunningEdits,
) -> PanelEventCtx<'a> {
    PanelEventCtx {
        panel_mount: mount, is_primary, control_surface, bar_slot,
        snapshot, live_snapshot, live_layout, hits: &layout.hits, parts: &layout.parts, scroll_offsets,
        scroll_bindings: &layout.scroll_bindings, outer_scroll, scale: layout.scale, next_action_seq, bubbles, edits,
    }
}
pub(crate) fn empty_event_ctx(state: &mut HostState) -> CapyEventCtx<'_> {
    CapyEventCtx::new(state, &[], None, 0)
}

struct PendingLayerContext {
    request: u64,
    target: layer_ui::LayerContextTarget,
    anchor: Rect,
    mount: MountId,
    opener: Option<NodeId>,
    overflow: Vec<layer_ui::ContextMenuItem>,
    button: bool,
    surface: Option<ctk_scene::SurfaceId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImeOwner {
    Canvas,
    Reading,
    Field(Option<NodeId>),
}

#[derive(Clone, Copy)]
enum ActiveContact {
    Rejected,
    Accepted(Option<ctk_scene::SurfaceId>),
}

pub struct WorkspaceHost {
    pub(crate) state: HostState, pub(crate) components: Components<CapyComponent>, damage: PodDamageTracker,
    inputs: ctk::retained::InputLayouts<LayoutTree>, scroll_offsets: Vec<ScrollHitOffset>,
    pending_layer_context: Option<PendingLayerContext>,
    text_edit_target: Option<NodeId>,
    canvas_text: CanvasText,
    ime_owner: Option<ImeOwner>,
    ime_reset_seq: u64,
    last_owner_reset: u64,
    key_modifiers: KeyModifiers,
    repaint: Option<scene::RepaintScope>,
    full_rebuild_dirty: bool,
    snapped_pointer_capture: bool,
    edge_back: ctk::EdgeBackTrack,
    active_contacts: Vec<(PointerSource, ActiveContact)>,
}
impl Default for WorkspaceHost { fn default() -> Self { Self::new() } }

pub(crate) fn usable_popup_rect(viewport: [f32; 2], insets: ctk::WindowInsets) -> Rect {
    let left = insets.safe_area.left.max(insets.system_bars.left).max(0.0);
    let top = insets.safe_area.top.max(insets.system_bars.top).max(0.0);
    let right = insets.safe_area.right.max(insets.system_bars.right).max(0.0);
    let bottom = insets.safe_area.bottom.max(insets.system_bars.bottom).max(insets.keyboard.bottom).max(0.0);
    Rect::new(
        left.min(viewport[0]),
        top.min(viewport[1]),
        (viewport[0] - left - right).max(1.0),
        (viewport[1] - top - bottom).max(1.0),
    )
}

impl WorkspaceHost {
    pub fn new() -> Self { Self::with_platform(default_platform()) }
    pub fn with_platform(platform: Platform) -> Self {
        let mut components = Components::new(layer_ui::CAPY_CORNER_CURVE);
        components.set_fallback_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
        if platform.touch_primary() { components.focus_mut().set_primary_input(ctk::PrimaryInput::Touch); }
        let keys = scene::static_component_keys();
        components.sync_order(&keys, CapyComponent::from_key);
        let header_mount = components.mounts().get(&ComponentKey::Header).expect("header mounted");
        let state = HostState::with_platform(platform, header_mount, components.corner_curve());
        Self {
            state, components, damage: PodDamageTracker::new(),
            inputs: Default::default(), scroll_offsets: Vec::new(),
            pending_layer_context: None, text_edit_target: None, canvas_text: CanvasText::default(),
            ime_owner: None, ime_reset_seq: 0, last_owner_reset: 0,
            key_modifiers: KeyModifiers::default(), repaint: None, full_rebuild_dirty: false,
            snapped_pointer_capture: false,
            edge_back: ctk::EdgeBackTrack::default(),
            active_contacts: Vec::new(),
        }
    }

    fn active_contact_surface(&self, source: PointerSource) -> Option<ctk_scene::SurfaceId> {
        self.active_contacts.iter().find_map(|&(s, contact)| match contact {
            ActiveContact::Accepted(surface) if s == source => surface,
            _ => None,
        })
    }

    pub fn record_submitted_scene(&mut self, scene_seq: u64) {
        self.inputs.submit(scene_seq, self.state.layout.clone());
    }

    pub fn note_animation_tick(&mut self) {
        self.state.screen_switch.note_frame_tick();
    }

    pub fn ack_scene_presented(&mut self, scene_seq: u64) {
        self.ack_scene_presented_retaining(scene_seq, scene_seq);
    }
    pub fn ack_scene_presented_retaining(&mut self, scene_seq: u64, retain_from: u64) -> bool {
        self.inputs.present(scene_seq, retain_from).is_some_and(|layout| {
            self.state.has_presented_scene = true;
            self.sync_popup_viewport(layout.usable_viewport)
        })
    }
    pub fn ack_presented_scrolls(&mut self, scene_seq: u64, offsets: Arc<[ctk::PresentedScroll]>) -> bool {
        if self.inputs.presented_seq() != scene_seq { return false; }
        let Some(layout) = self.inputs.at_mut(scene_seq) else { return false; };
        let sampled = (!offsets.iter().all(|s| !s.coasting && layout.scroll_bindings.get(&s.key).map_or(0., |b| b.built_offset_y) == s.offset_y)).then_some(offsets);
        if layout.sampled_scroll_offsets == sampled { return false; }
        Arc::make_mut(layout).sampled_scroll_offsets = sampled;
        true
    }
    pub fn ack_presented_transforms(
        &mut self,
        scene_seq: u64,
        offsets: Arc<[(ctk_scene::TransformId, [f32; 2])]>,
    ) -> bool {
        if self.inputs.presented_seq() != scene_seq { return false; }
        let Some(layout) = self.inputs.at_mut(scene_seq) else { return false; };
        let sampled = (!offsets.is_empty()).then_some(offsets);
        if layout.sampled_transform_offsets == sampled
            && sampled.as_deref().is_none_or(|offs| layout.hits.transform_offsets() == offs)
        {
            return false;
        }
        let layout_mut = Arc::make_mut(layout);
        if let Some(offs) = sampled.as_deref() {
            Arc::make_mut(&mut layout_mut.hits).set_transform_offsets(offs);
        }
        layout_mut.sampled_transform_offsets = sampled;
        true
    }
    fn sync_popup_viewport(&mut self, vp: Rect) -> bool {
        let changed = self.state.popups.viewport() != vp;
        let visible = self.state.popups.root_menu().is_some() || self.state.popups.tooltip().is_some();
        self.state.popups.set_viewport(vp);
        changed && visible
    }
    #[cfg(test)] pub(crate) fn popup_viewport(&self) -> Rect { self.state.popups.viewport() }
    #[cfg(test)] pub(crate) fn show_under_rect(&self) -> Option<Rect> { self.state.show_under_rect() }
    #[cfg(test)] pub(crate) fn has_contact(&self) -> bool { self.components.contact().is_some() }
    #[cfg(test)] pub(crate) fn has_pressed(&self) -> bool { self.components.pressed().is_some() }
    pub(crate) fn mounted_popover_scope(&self) -> Option<ctk::FocusScopeId> {
        if let Some((generation, _)) = self.state.snapshot.as_deref().and_then(|s| self.state.panels.bar_editor_target(s)) {
            return Some(ctk::FocusScopeId::popover(generation));
        }
        if let Some(generation) = self.state.workspace.zoom.generation() {
            return Some(ctk::FocusScopeId::popover(generation));
        }
        if let Some(generation) = self.state.set_list.generation() { return Some(ctk::FocusScopeId::popover(generation)); }
        self.state
            .snapshot
            .as_deref()
            .is_some_and(|s| s.customization.quick_menu.is_some())
            .then(crate::drawers::quick_menu_focus_scope)
    }
    pub fn pointer_hits_chrome(&self, position: [f32; 2], source: Option<PointerSource>) -> bool {
        let layout = self.presented_layout().unwrap_or_else(|| self.state.layout.clone());
        let mut offsets = Vec::new();
        layout.scroll_hit_offsets(Some(&self.state), None, &mut offsets);
        layout
            .hits
            .resolve_press(position, &offsets, source)
            .hit()
            .is_some_and(|(hit, _)| self.components.target_is_live(&hit.target))
    }
    pub(crate) fn has_mounted_transient(&self) -> bool {
        self.mounted_popover_scope().is_some()
            || self.state.panels.transient_opener(self.state.snapshot.as_deref()).is_some()
            || self.state.phone.has_open_slider_preview()
            || self.state.panels.has_toolbar_preview()
    }
    fn input_layout_at(&mut self, (seq, captured, captured_transforms): PresentedScene<'_>) -> Option<Arc<LayoutTree>> {
        let mut layout = if seq == 0 { &self.state.layout } else { self.inputs.at(seq)? }.clone();
        let (sc, tr) = if seq == 0 { (None, None) } else { (captured, captured_transforms) };
        layout.scroll_hit_offsets((seq == 0).then_some(&self.state), sc, &mut self.scroll_offsets);
        if let Some(transforms) = tr.filter(|offs| !offs.is_empty()) && layout.hits.transform_offsets() != transforms {
            Arc::make_mut(&mut Arc::make_mut(&mut layout).hits).set_transform_offsets(transforms);
        }
        Some(layout)
    }
    fn presented_input_layout(&mut self) -> Arc<LayoutTree> {
        let presented = self.presented_layout();
        let layout = presented.as_ref().unwrap_or(&self.state.layout).clone();
        self.fill_scroll_offsets(&layout, presented.is_some());
        layout
    }
    pub(crate) fn presented_layout(&self) -> Option<Arc<LayoutTree>> {
        self.inputs.presented().cloned()
    }
    pub fn set_accessibility_active(&mut self, active: bool) -> bool {
        self.components.set_accessibility_active(active)
    }
    pub fn focused_a11y_node(&self) -> Option<NodeId> { self.components.focused_node() }
    pub fn focused_divider(&self) -> Option<u32> { self.components.focused_node().and_then(a11y::divider_of) }
    pub fn set_focused_a11y_node_keyboard(&mut self, node: Option<NodeId>) {
        self.components.set_focus_with_modality(node, true);
        let reduced = self.state.motion.reduced_motion();
        self.state.phone.sync_slider_keyboard_focus(node, self.state.phone.last_now_ns(), reduced);
    }
    pub fn desired_cursor(&self) -> CursorIcon { self.state.desired_cursor() }
    pub fn cursor_decision(&self) -> ctk::CursorDecision { self.state.cursor_decision() }
    pub fn set_canvas_cursor_hint(&mut self, cursor: CursorIcon) -> bool {
        self.state.canvas_cursor = cursor;
        self.sync_canvas_cursor()
    }
    fn sync_canvas_cursor(&mut self) -> bool {
        let switch = &self.state.screen_switch;
        let canvas_live = !switch.has_layout_motion() && switch.target() == ctk::ScreenTarget::Primary && !self.popup_open() && !self.editing_title_bar();
        let cursor = if canvas_live { self.state.canvas_cursor } else { CursorIcon::Default };
        self.state.set_canvas_cursor_hint(cursor)
    }
    pub fn next_timer_ns(&self) -> Option<u64> {
        self.state.next_timer_ns(&self.components).into_iter().chain(self.focused_held_key().and_then(ctk::HeldKey::deadline)).min()
    }
    pub fn retained_hover(&self) -> Option<([f32; 2], Option<PointerSource>, KeyModifiers)> { self.state.retained_hover() }
    pub fn platform(&self) -> Platform { self.state.platform }
    pub(crate) fn latest_layout(&self) -> &LayoutTree { &self.state.layout }
    #[cfg(test)]
    pub(crate) fn drop_surface_at(
        &self,
        pos: [f32; 2],
        dragged: DraggedSurface,
    ) -> layer_ui::DropSurface {
        self.state.drop_surface_at(pos, None, dragged)
    }
    #[cfg(test)]
    pub(crate) fn sheet_rect(&self, now_ns: u64) -> Option<Rect> {
        let layout = &self.state.layout;
        let phone = layout.resolved.as_ref()?.phone.as_ref()?;
        self.state.phone.sheet.edge(phone, self.state.phone.keyboard_focused, layout.theme.as_ref()?, now_ns).map(|e| e.rect)
    }
    pub fn hit_probe(&self, pts: &[[f32; 2]]) -> Vec<Option<String>> {
        let presented = self.presented_layout();
        let layout = presented.as_ref().unwrap_or(&self.state.layout);
        let mut offsets = Vec::new();
        layout.scroll_hit_offsets(presented.is_none().then_some(&self.state), None, &mut offsets);
        hit_probe(layout, pts, &offsets)
    }
    pub fn optimistic_slider(&self, id: &SliderId) -> Option<f32> { self.state.panels.optimistic_slider(id) }
    #[cfg(test)]
    pub(crate) fn optimistic_sdr(&self) -> Option<layer_core::color::hdr::SdrRendition> { self.state.panels.optimistic_sdr() }
    pub(crate) fn active_menu_popup(&self) -> Option<&AppPopupModel> { self.state.popups.top_menu() }
    #[cfg(test)]
    pub(crate) fn live_scroll_offsets(&self) -> Vec<f32> {
        let mut out = Vec::new();
        self.state.layout.scroll_hit_offsets(Some(&self.state), None, &mut out);
        out.into_iter().map(|offset| offset.delta_y).collect()
    }
    #[cfg(test)]
    pub(crate) fn active_tooltip_popup(&self) -> Option<&AppPopupModel> { self.state.popups.tooltip() }
    #[cfg(test)]
    pub(crate) fn menu_opener_node(&self) -> Option<accesskit::NodeId> { self.components.interaction_snapshot().menu_opener }
    #[cfg(test)]
    pub(crate) fn hovered_owner(&self) -> Option<ComponentKey> { self.components.hovered().map(|(owner, _)| *owner) }
    #[cfg(test)]
    pub(crate) fn workspace(&self) -> &crate::workspace::WorkspaceController { &self.state.workspace }
    #[cfg(test)]
    pub(crate) fn has_mouse_press(&self) -> bool { self.components.has_lane_capture(ctk::ContactLane::Mouse) }
    #[cfg(test)]
    pub(crate) fn has_mouse_capture(&self) -> bool { self.components.captured_owner_in(ctk::ContactLane::Mouse).is_some() }
    #[cfg(test)]
    pub(crate) fn has_touch_press(&self) -> bool { self.components.has_lane_capture(ctk::ContactLane::Touch) }
    #[cfg(test)]
    pub(crate) fn has_touch_capture(&self) -> bool { self.components.captured_owner_in(ctk::ContactLane::Touch).is_some() }
    #[cfg(test)]
    pub(crate) fn has_held_window_grip(&self) -> bool {
        self.state.brush_settings.has_held_grip() || self.state.calibration.has_held_grip()
    }
    #[cfg(test)]
    pub(crate) fn is_dragging_bubble(&self) -> bool {
        self.state.bubbles.interaction.is_dragging_bubble()
    }
    #[cfg(test)]
    pub(crate) fn live_target_rects(&self, target: LocalHit) -> Option<(Rect, Rect)> {
        let mut offsets = Vec::new();
        self.state.layout.scroll_hit_offsets(Some(&self.state), None, &mut offsets);
        let whole = self.state.layout.hits.whole_rect_of(&offsets, &target)?;
        let visible = self.state.layout.hits.visible_rect(&offsets, |h| *h == target)?;
        Some((whole, visible))
    }
    #[cfg(test)]
    pub(crate) fn has_open_swipe(&self) -> bool {
        self.state.brush_settings.library.has_open_swipe() || self.state.panels.has_open_swipe()
    }
    #[cfg(test)]
    pub(crate) fn cancel_active_captures(&mut self, now_ns: u64) -> UiEventOutcome {
        let mut win = WindowOutcome::default();
        let focused = self.components.focused_node();
        ctk::cancel_active_capture(&mut self.components, &mut self.state, now_ns, &mut win, |state| {
            CapyEventCtx::new(state, &[], focused, now_ns)
        });
        self.finish_outcome(win, now_ns)
    }
    #[cfg(test)]
    pub(crate) fn blur_focus(&mut self, now_ns: u64) -> UiEventOutcome {
        let mut win = WindowOutcome::default();
        let focused = self.components.focused_node();
        let upd = {
            let mut ctx = CapyEventCtx::new(&mut self.state, &[], focused, now_ns);
            self.components.transition_focus(&mut ctx, None, ctk::FocusModality::Pointer).1
        };
        self.state.apply_update(&mut self.components, upd, &mut win);
        self.finish_outcome(win, now_ns)
    }
    #[cfg(test)]
    pub(crate) fn reset_scroll_offsets(&mut self) {
        for target in self.direct_scroll_targets() {
            if let Some(view) = self.state.scroll_view_mut(target.key) {
                let _ = view.stop_motion::<()>();
                let _ = view.sync_offset(0.0, None);
            }
        }
    }
    pub fn popup_surface(&self, slot: ctk::PopupSlot, dark: Option<bool>, scale: f32) -> Option<ctk::PopupSurfaceSpec> {
        self.state.popups.surface_spec(slot, scale, || self.state.frame_theme(dark).colors_fingerprint())
    }
    pub fn menu_live(&self) -> bool { self.state.popups.root_menu().is_some() }
    pub fn layer_rename_text(&self) -> Option<String> { self.state.panels.inline_rename_editor().map(|(_, field)| field.text().to_owned()) }
    fn dialog_focus(&self) -> Option<(NodeId, bool)> {
        if self.state.window_question.is_some()
            || self.state.session_recovery.is_some()
            || self.state.pending_close_confirm().is_some()
        {
            return None;
        }
        let node = self.components.focused_node()?;
        Some((node, node == a11y::COMMAND_SEARCH_NODE_ID && self.state.command_search.field().is_open()))
    }
    fn dialog_field(&self) -> Option<&TextField> {
        let (node, search) = self.dialog_focus()?;
        if search { Some(self.state.command_search.field()) } else { self.state.form_field(node).map(|(_, field)| field) }
    }
    fn dialog_field_mut(&mut self) -> Option<&mut TextField> {
        let (node, search) = self.dialog_focus()?;
        if search { Some(self.state.command_search.field_mut()) } else { self.state.form_field_mut(node) }
    }
    fn focused_mount_node(&self) -> Option<(MountId, NodeId)> {
        let node = self.components.focused_node()?;
        let mount = self.components.focus().mount_of(node)
            .or_else(|| self.components.focused_owner().and_then(|owner| self.components.mounts().get(&owner)))
            .or_else(|| self.state.panels.rename_mount_for_node(node))?;
        self.components.mounts().is_live(mount).then_some((mount, node))
    }
    fn focused_input_owner(&self) -> Option<ComponentKey> {
        if self.components.focused_node().is_some_and(|n| self.state.reading.owns_node(n)) {
            return Some(ComponentKey::Reading);
        }
        if self.state.gallery_rename.is_open()
            && self.components.focused_node() == self.state.gallery_rename.node()
        {
            return Some(ComponentKey::Gallery);
        }
        self.focused_mount_node().filter(|(mount, node)| self.state.panels.active_editor(*mount, *node).is_some())
            .and_then(|(mount, _)| self.components.mounts().key_of(mount).copied())
            .or_else(|| self.dialog_focus().and_then(|(node, search)| (!search).then(|| self.state.form_field(node).map(|(owner, _)| owner)).flatten()))
            .or_else(|| self.components.focused_owner())
    }
    fn focused_panel_editor(&self) -> Option<&TextField> {
        let (mount, node) = self.focused_mount_node()?;
        self.state.panels.active_editor(mount, node)
    }
    fn has_ime_preedit(&self) -> bool {
        self.state.reading.is_composing()
            || self.dialog_field().is_some_and(TextField::is_composing)
            || self.focused_panel_editor().is_some_and(TextField::is_composing)
            || self.state.gallery_rename.is_composing()
            || (self.typing_on_canvas() && self.canvas_text.is_composing())
    }
    fn sync_ime_composing(&mut self) {
        let composing = self.has_ime_preedit();
        self.components.focus_mut().set_ime_composing(composing);
    }
    pub fn text_input_active(&self) -> bool {
        self.state.reading.is_open()
            || self.dialog_field().is_some()
            || self.focused_panel_editor().is_some()
            || self.state.brush_settings.numeric.is_editing()
            || self.state.gallery_rename.is_open()
    }
    pub fn update_renderer_stats(&mut self, sample: &layer_ui::snapshot::RendererStatsUpdate) -> bool {
        self.state.panels.contains(Panel::Stats) && self.state.snapshot.as_mut().is_some_and(|current| sample.apply(current))
    }

    pub fn repaint_panel(&mut self, panel: Panel) {
        if !self.full_rebuild_dirty { self.repaint = Some(scene::RepaintScope::Panel(panel)); }
    }
    pub fn snapshot(&self) -> Option<&Arc<UiSnapshot>> { self.state.snapshot.as_ref() }
    pub fn content_gesture_region(&self) -> Option<Arc<dyn ctk::pointer::ContentGestureRegion>> {
        let layout = &self.state.layout;
        layout.resolved.is_some().then(|| layout.clone() as _)
    }
    pub fn resolved_layout(&self) -> Option<&ResolvedLayout> { self.state.layout.resolved.as_deref() }
    pub fn has_pointer_capture(&self) -> bool { self.components.has_capture() }
    pub fn peek_action_seq(&self) -> u64 { self.state.peek_action_seq() }
    pub fn next_action_seq(&mut self) -> u64 { self.state.next_action_seq() }
    pub fn set_stamp_preview(&mut self, id: u32, tex: Option<(u64, f32, bool)>) {
        self.state.bubbles.set_stamp_preview(id, tex);
    }
    pub fn scroll_offset(&self, key: ScrollAreaKey) -> f32 { self.state.live_scroll_offset(key).unwrap_or(0.0) }
    #[cfg(test)]
    pub(crate) fn requested_scroll_offset(&self, key: ScrollAreaKey) -> f32 { self.state.requested_scroll_offset(key).unwrap_or(0.0) }
    pub fn sync_scroll_offset(&mut self, key: ScrollAreaKey, offset_y: f32) -> bool {
        self.state.sync_scroll_offset(key, offset_y)
    }
    fn typing_on_canvas(&self) -> bool {
        self.canvas_text.is_open() && !self.text_input_active() && self.state.panels.inline_rename_editor().is_none()
            && !self.state.snapshot.as_deref().is_some_and(|snap| snap.command_search.is_some() || crate::overlays::modal_open(snap))
    }
    fn send_canvas_text_raw(&mut self, action: layer_ui::TextAction, now_ns: u64) -> UiEventOutcome {
        let had_composing = self.canvas_text.is_composing();
        let finish_only = matches!(action, layer_ui::TextAction::FinishMarked) && !had_composing;
        self.canvas_text.send(&action, self.peek_action_seq());
        let win = WindowOutcome {
            ops: vec![UpdateOp::Intent(AppIntent::from(UiAction::Text { action }))],
            consumed: true,
            ..Default::default()
        };
        let mut out = self.assemble_outcomes([(None, win)], now_ns);
        out.ime_changed = !finish_only;
        out
    }
    fn finish_canvas_text_word_raw(&mut self, now_ns: u64) -> Option<UiEventOutcome> {
        if self.typing_on_canvas() && self.canvas_text.has_open_word() {
            return Some(self.send_canvas_text_raw(layer_ui::TextAction::FinishMarked, now_ns));
        }
        self.has_ime_preedit().then(|| self.ime_event_raw(&ImeEvent { dropped: true, ..ImeEvent::default() }, now_ns))
    }
    pub fn finish_canvas_text_word(&mut self, now_ns: u64) -> Option<UiEventOutcome> {
        self.finish_canvas_text_word_raw(now_ns).map(|out| self.finalize_batch(out, BatchEndCause::Other))
    }
    fn canvas_text_key(&mut self, key: &KeyPress, now_ns: u64) -> Option<UiEventOutcome> {
        if key.keysym == KEYSYM_ESCAPE || self.popup_takes_keys() || !self.typing_on_canvas() { return None; }
        let (focused, by_key) = (self.components.focused_node(), self.components.focus().focus_visible());
        if let Some(fonts) = self.state.snapshot.as_deref().and_then(crate::brush_library::trying_fonts) {
            if crate::brush_library::font_drawer_takes(fonts, focused, by_key, key) { return None; }
            self.components.set_focus_with_modality(None, by_key);
        }
        Some(match self.canvas_text.key(key)? {
            CanvasTextKey::Action(action) => self.send_canvas_text_raw(action, now_ns),
            CanvasTextKey::Paste => UiEventOutcome {
                ops: vec![AppOutputOp::Effect(Effect::ReadClipboardText(a11y::DRAWING_CANVAS_NODE_ID))], consumed: true, ..Default::default()
            },
        })
    }
    pub fn ime_keyboard_request(&self) -> Option<u64> {
        if let Some(req) = self.state.reading.keyboard_request() {
            return Some(req);
        }
        let sheet_open = self.state.snapshot.as_deref().is_some_and(|snapshot| snapshot.active_phone_sheet.is_some());
        if !sheet_open && self.typing_on_canvas() && let Some(req) = self.canvas_text.keyboard_request() {
            let fonts_take_its_place = self.state.snapshot.as_deref().is_some_and(|snap| snap.brush_settings.as_deref().is_some_and(|view| view.phone) && crate::brush_library::trying_fonts(snap).is_some());
            return (!fonts_take_its_place).then_some(req);
        }
        if let Some(req) = self.state.gallery_rename.keyboard_request() {
            return Some(req);
        }
        if let Some(req) = self.dialog_field().and_then(TextField::keyboard_request) {
            return Some(req);
        }
        if let Some(req) = self.state.brush_settings.numeric.keyboard_request() {
            return Some(req);
        }
        self.focused_mount_node().and_then(|(mount, node)| self.state.panels.active_editor(mount, node)).and_then(TextField::keyboard_request)
    }
    fn raw_ime_state(&mut self) -> (Option<ImeOwner>, ImeCursorState) {
        self.sync_ime_composing();
        if let Some(state) = self.state.reading.ime_state() {
            return (Some(ImeOwner::Reading), state);
        }
        let sheet_open = self.state.snapshot.as_deref().is_some_and(|snapshot| snapshot.active_phone_sheet.is_some());
        if !sheet_open && self.typing_on_canvas() && let Some(state) = self.canvas_text.ime_state() {
            let fonts_take_its_place = self.state.snapshot.as_deref().is_some_and(|snap| snap.brush_settings.as_deref().is_some_and(|view| view.phone) && crate::brush_library::trying_fonts(snap).is_some());
            return if fonts_take_its_place { (None, ImeCursorState::default()) } else { (Some(ImeOwner::Canvas), state) };
        }
        if self.state.gallery_rename.is_open()
            && let Some(state) = self.state.gallery_rename.ime_state()
        {
            return (Some(ImeOwner::Field(self.state.gallery_rename.node())), state);
        }
        if let Some(state) = self.dialog_field_mut().and_then(TextField::ime_state) {
            return (Some(ImeOwner::Field(self.dialog_field().and_then(TextField::node))), state);
        }
        if let Some(state) = self.state.brush_settings.numeric.ime_state() {
            return (Some(ImeOwner::Field(self.components.focused_node())), state);
        }
        let state = self.focused_mount_node().map_or_else(ImeCursorState::default, |(mount, node)| self.state.panels.ime_state(mount, node));
        let owner = state.enabled.then(|| ImeOwner::Field(self.components.focused_node()));
        (owner, state)
    }
    pub fn ime_state(&mut self) -> ImeCursorState {
        let (owner, mut state) = self.raw_ime_state();
        if let Some(next) = owner {
            let switched = self.ime_owner.is_some_and(|prev| prev != next);
            let owner_changed = self.ime_owner == Some(next) && state.reset_seq != self.last_owner_reset;
            if switched {
                self.ime_reset_seq = self.ime_reset_seq.max(state.reset_seq) + 1;
            } else if self.ime_owner.is_none() {
                if next == ImeOwner::Canvas && self.ime_reset_seq == 0 {
                    self.ime_reset_seq = state.reset_seq;
                } else {
                    self.ime_reset_seq = self.ime_reset_seq.max(state.reset_seq) + 1;
                }
            } else if owner_changed {
                let prev = self.ime_reset_seq;
                self.ime_reset_seq = prev.max(state.reset_seq);
                if self.ime_reset_seq == prev {
                    self.ime_reset_seq += 1;
                }
            }
            self.ime_owner = Some(next);
            self.last_owner_reset = state.reset_seq;
            state.reset_seq = self.ime_reset_seq;
        } else {
            self.ime_owner = None;
        }
        state
    }
    pub fn target_rect(&self, target: TargetQuery) -> Option<Rect> {
        let presented = self.presented_layout();
        target_rect(&self.state, presented.as_deref().unwrap_or_else(|| self.latest_layout()), target)
    }
    pub fn gesture_policy(&self) -> ctk::GesturePolicy { self.components.gesture_policy() }
    pub fn set_gesture_policy(&mut self, policy: ctk::GesturePolicy) { self.components.set_gesture_policy(policy); }
    pub fn palm_policy(&self) -> ctk::PalmPolicy {
        let Some(s) = self.state.snapshot.as_deref() else { return ctk::PalmPolicy::default() };
        let drawing_hand = match s.settings.settings.drawing_hand { layer_ui::DrawingHand::Auto => ctk::DrawingHand::Auto, layer_ui::DrawingHand::Left => ctk::DrawingHand::Left, layer_ui::DrawingHand::Right => ctk::DrawingHand::Right };
        ctk::PalmPolicy { drawing_hand, ignore_fingers_on_controls: s.settings.settings.ignore_fingers_on_controls }
    }
    pub fn pen_seen(&self) -> bool { self.state.snapshot.as_deref().is_some_and(|s| s.settings.settings.pen_seen) }
    pub fn preferences_open(&self) -> bool { self.state.snapshot.as_deref().is_some_and(crate::dialogs::OpenDialog::is_preferences_owned) }
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        let changed = self.state.reduced_motion_override != Some(reduced);
        self.state.reduced_motion_override = Some(reduced);
        self.state.shell.set_reduced_motion(reduced);
        self.components.set_reduced_motion(reduced);
        if reduced {
            let now_ns = self.state.phone.last_now_ns();
            let phone = self.state.layout.resolved.as_deref().and_then(|r| r.phone.as_ref());
            let kb = self.state.phone.keyboard_focused;
            let _ = self.state.phone.apply_reduced_motion(phone, kb, now_ns, |h| crate::scene::handoff_phone_menu_swipe(&mut self.components, h));
        }
        if changed || reduced {
            self.state.pending_full_redraw = true;
        }
    }
    pub fn set_window_active(&mut self, active: bool) -> bool {
        let changed = std::mem::replace(&mut self.state.window_active, active) != active;
        if changed {
            if !active {
                self.state.reading.host_blur();
            } else if let Some(node) = self.state.reading.restore_focus_on_return() {
                self.set_focused_a11y_node_keyboard(Some(node));
            }
        }
        changed
    }
    pub fn has_active_transitions(&self) -> bool { self.state.is_animating(&self.components) }
    pub fn close_tooltip_popup(&mut self) -> bool { self.state.shell.close_tooltip() }
    pub fn file_drag(&mut self, drag: FileDrag, pos: [f32; 2], names: Option<&[&str]>, scene: Option<PresentedScene<'_>>,
    ) -> (UiEventOutcome, Option<layer_ui::FileDropHint>) {
        let hint = (drag != FileDrag::Leave).then(|| self.file_drop_hint(pos, names, scene)).flatten();
        let consumed = drag == FileDrag::Drop && hint.is_some();
        let needs_rebuild = self.state.file_drop.hover(hint.clone().filter(|_| drag == FileDrag::Hover));
        (self.finalize_batch(UiEventOutcome { needs_rebuild, consumed, ..Default::default() }, BatchEndCause::Other), hint)
    }
    fn file_drop_hint(&mut self, pos: [f32; 2], names: Option<&[&str]>, scene: Option<PresentedScene<'_>>) -> Option<layer_ui::FileDropHint> {
        let snap = self.state.snapshot.clone()?;
        let target = match scene {
            None => layer_ui::FileDropTarget::Canvas,
            Some(scene) => {
                let layout = self.input_layout_at(scene)?;
                ctk::drop_target_at(&layout.hits, &self.scroll_offsets, pos, |hit| layout.parts.file_drop_target(&layout.hits, &self.scroll_offsets, hit, pos))
                    .or_else(|| (!crate::overlays::modal_open(&snap) && names.is_some_and(|n| n.iter().any(|f| {
                        let p = std::path::Path::new(f);
                        layer_ui::ImportIntent::is_brush_path(p) || layer_ui::ImportIntent::is_workspace_package_path(p)
                    }))).then_some(layer_ui::FileDropTarget::Canvas))?
            }
        };
        let available = |id| snap.commands.iter().any(|command| command.id == id && command.enabled);
        Some(target.hint(names, available, &snap.settings.localization))
    }
    pub fn live_surfaces(&self) -> Vec<ctk_scene::SurfaceEntry> {
        live_surfaces_in(&self.state, &self.components, self.state.snapshot.as_deref())
    }

    pub fn drained_touch_ids(&self) -> Vec<u64> {
        self.components.drained_touch_ids()
    }

    fn stale_popup_surface(&self, surface: Option<ctk_scene::SurfaceId>) -> bool {
        surface.is_some_and(|id| {
            id.owner != ctk_scene::SurfaceOwner::Session
                && !self.live_surfaces().iter().any(|entry| entry.id == id)
        })
    }

    pub fn dismiss_surfaces(&mut self, ids: &[ctk_scene::SurfaceId], now_ns: u64) -> UiEventOutcome {
        let out = self.dismiss_surfaces_raw(ids, now_ns);
        self.finalize_batch(out, BatchEndCause::Other)
    }

    fn dismiss_surfaces_raw(&mut self, ids: &[ctk_scene::SurfaceId], now_ns: u64) -> UiEventOutcome {
        if ids.is_empty() { return UiEventOutcome::default(); }
        let live = self.live_surfaces();
        let targets = ctk_scene::resolve_close_ids(&live, ids);
        if targets.is_empty() {
            return UiEventOutcome::default();
        }
        let (mut out, mut session_ids) = (UiEventOutcome::default(), Vec::new());
        let mut absorb = |res: UiEventOutcome| { out.merge_changes(&res); out.ops.extend(res.ops); };
        for id in targets {
            match id.owner {
                ctk_scene::SurfaceOwner::Menu => absorb(self.dismiss_menu_raw(id.value)),
                ctk_scene::SurfaceOwner::Popover => absorb(self.dismiss_transient_raw(Some(id.value))),
                ctk_scene::SurfaceOwner::Session => session_ids.push(id),
            }
        }
        if !session_ids.is_empty() {
            let win = WindowOutcome { ops: vec![ctk::UpdateOp::Intent(AppIntent::from(UiAction::CloseSurfaces { ids: session_ids }))], needs_rebuild: true, consumed: true, ..Default::default() };
            absorb(self.assemble_outcomes([(None, win)], now_ns));
        }
        out
    }

    fn prepend_dismissed(&mut self, dismissed: Vec<ctk_scene::SurfaceId>, now_ns: u64, out: &mut UiEventOutcome) {
        if dismissed.is_empty() { return; }
        let mut dismissed_out = self.dismiss_surfaces_raw(&dismissed, now_ns);
        out.merge_changes(&dismissed_out);
        dismissed_out.ops.extend(std::mem::take(&mut out.ops));
        out.ops = dismissed_out.ops;
        out.surfaces_dismissed = dismissed;
    }

    pub fn begin_edge_claim(
        &mut self,
        claim: ctk::EdgeClaim,
        viewport: [f32; 2],
        scene_seq: u64,
        captured: Option<&[ctk::PresentedScroll]>,
        now_ns: u64,
    ) -> UiEventOutcome {
        if self.state.snapshot.as_deref().and_then(|s| s.phone_sheet_edge_revision) != Some(claim.revision) || self.state.phone.sheet.is_held() { return self.empty_batch(); }
        let lane = ctk::ContactLane::of(claim.source);
        if self.components.has_lane_capture(lane) { return self.empty_batch(); }
        let geometry_seq = if scene_seq != 0 { scene_seq } else { self.inputs.presented_seq() };
        let Some(layout) = self.input_layout_at((geometry_seq, captured, None)).or_else(|| self.input_layout_at((0, None, None))) else { return self.empty_batch(); };
        let Some(binding) = self.state.phone.sheet.active().and_then(|kind| crate::phone::sheet_grip_binding(&layout.hits, &layout.parts, kind)) else { return self.empty_batch(); };
        if claim.grip_binding != 0 && crate::phone::grip_binding_id(&binding.0) != claim.grip_binding { return self.empty_batch(); }
        let (ctx_layout, focused) = (layout.clone(), self.components.focused_node());
        let mut win = ctk::dispatch_bound_pointer_begin(
            &mut self.components, &layout.hits, &mut self.state, &self.scroll_offsets, claim, viewport, now_ns, binding,
            |s, sc| CapyEventCtx::with_contact(s, ctx_layout.clone(), None, sc, focused, now_ns),
        );
        if win.has_intents() { win.needs_rebuild = true; }
        let out = self.finish_outcome(win, now_ns);
        if let Some(press) = self.components.active_press(claim.source)
            && self.components.has_press_capture(press)
        {
            self.inputs.capture_for(press, geometry_seq, layout);
        }
        out
    }
    pub fn focus_canvas(&mut self, now_ns: u64) -> UiEventOutcome {
        let reduced = self.state.motion.reduced_motion();
        let focused = self.components.focused_node();
        let (changed, lost) = {
            let mut ctx = CapyEventCtx::new(&mut self.state, &[], focused, now_ns);
            self.components.transition_focus(&mut ctx, Some(a11y::DRAWING_CANVAS_NODE_ID), ctk::FocusModality::Pointer)
        };
        let slider_focus = self.state.phone.sync_slider_keyboard_focus(self.components.focused_node(), now_ns, reduced);
        let mut win = WindowOutcome { a11y_changed: changed, needs_rebuild: changed || slider_focus, ..Default::default() };
        self.state.apply_update(&mut self.components, lost, &mut win);
        self.finish_outcome(win, now_ns)
    }
    pub fn set_window_control_order(&mut self, order: ctk::WindowControlOrder) -> UiEventOutcome {
        if self.state.window_control_order == order { return self.empty_batch(); }
        self.state.window_control_order = order;
        let mut out = if self.state.popups.opener().is_some_and(|(m, _)| self.components.mounts().key_of(m) == Some(&ComponentKey::Header)) {
            self.close_menu_popup_raw()
        } else { UiEventOutcome::default() };
        (out.needs_rebuild, out.a11y_changed) = (true, true);
        self.finalize_batch(out, BatchEndCause::Other)
    }
    pub fn set_window_chrome(&mut self, chrome: WindowChromeState) -> bool {
        self.state.set_window_chrome(&mut self.components, chrome)
    }
    pub fn dismiss_transient(&mut self, generation: Option<u64>) -> UiEventOutcome {
        let out = self.dismiss_transient_raw(generation);
        self.finalize_batch(out, BatchEndCause::Other)
    }
    fn dismiss_transient_raw(&mut self, generation: Option<u64>) -> UiEventOutcome {
        let owner_popups = owner_popups_in(&self.state, self.state.snapshot.as_deref());
        let (mut changed, bar_closed) = self.state.panels.dismiss_transient(generation);
        if generation.is_none_or(|g| self.state.phone.slider_preview_generation() == g) {
            let reduced = self.state.motion.reduced_motion();
            changed |= self.state.phone.dismiss_slider_preview(reduced);
        }
        changed |= self.state.workspace.zoom.dismiss(generation)
            | crate::brush_settings::dismiss(&mut self.state, generation);
        let mut out = UiEventOutcome::default();
        if bar_closed {
            let mut win = WindowOutcome::default();
            let popover = ComponentKey::Panel(crate::hit::PanelSlot::SettingsBarPopover, Panel::ToolSettings);
            let focused = self.components.focused_node();
            if ctk::cancel_matching_captures(
                &mut self.components, &mut self.state, 0,
                |_, owner, _| *owner == popover,
                &mut win,
                |s| CapyEventCtx::new(s, &[], focused, 0),
            ) {
                self.inputs.retain_captures(|press| self.components.has_press_capture(press));
            }
            if let Some(mount) = self.components.mount_id(&popover) {
                let upd = self.state.panels.cancel_settings_bar_popover(mount);
                self.state.apply_update(&mut self.components, upd, &mut win);
            }
            self.merge_outcome(win, 0, None, &mut out);
        }
        if let Some(snapshot) = self.state.snapshot.as_deref()
            && let Some(receipt) = crate::panels::layers::opacity_receipt(snapshot)
            && generation.map_or_else(
                || owner_popups.iter().any(|entry| entry.id == ctk_scene::SurfaceId::popover(receipt)),
                |g| g == receipt,
            )
        {
            let generation = Some(snapshot.document.layer_tools.opacity_generation);
            out.ops.push(AppOutputOp::Action(SessionCommand::ui(UiAction::Layer { action: LayerAction::CloseOpacity { generation } })));
            changed = true;
        }
        if self.state.set_list.dismiss(generation) {
            self.leave_set_list();
            out.ops.push(AppOutputOp::Action(SessionCommand::ui(UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::CloseSetList })));
            changed = true;
        }
        out.consumed = changed;
        out.needs_rebuild = changed;
        out.a11y_changed = changed;
        out
    }
    fn move_focus(&mut self, node: NodeId) {
        let by_key = self.components.focus().focus_visible();
        self.components.set_focus_with_modality(Some(node), by_key);
    }
    fn leave_set_list(&mut self) {
        if self.components.focused_owner() == Some(ComponentKey::SetList) {
            self.move_focus(self.state.set_list.opener().unwrap_or(a11y::DRAWING_CANVAS_NODE_ID));
        }
    }
    fn dismiss_all_popups_raw(&mut self, out: &mut UiEventOutcome) {
        let mut win = WindowOutcome::default();
        let now_ns = self.state.phone.last_now_ns();
        let focused = self.components.focused_node();
        if ctk::cancel_matching_captures(
            &mut self.components, &mut self.state, now_ns,
            |state, owner, mount| {
                matches!(owner, ComponentKey::PhoneSliders)
                    || mount.is_some_and(|m| state.panels.has_toolbar_contact(m))
            },
            &mut win,
            |s| CapyEventCtx::new(s, &[], focused, now_ns),
        ) {
            self.inputs.retain_captures(|press| self.components.has_press_capture(press));
            self.merge_outcome(win, now_ns, None, out);
        }
        if self.state.dismiss_all_popups(&mut self.components) {
            let mut close_win = WindowOutcome::default();
            self.reconcile_closed_menu(&mut close_win);
            self.merge_outcome(close_win, now_ns, None, out);
            out.needs_rebuild = true;
            out.a11y_changed = true;
        }
        let transient = self.dismiss_transient_raw(None);
        out.merge_changes(&transient);
        out.ops.extend(transient.ops);
    }
    pub fn dismiss_all_popups(&mut self, out: &mut UiEventOutcome) {
        self.dismiss_all_popups_raw(out);
        self.check_running_edits(&mut out.ops, BatchEndCause::Other);
    }
    pub fn focus_lost(&mut self, now_ns: u64) -> UiEventOutcome {
        let mut out = self.end_key_raw(ctk::KeyEnd::Cancel, now_ns);
        self.dismiss_all_popups_raw(&mut out);
        if let Some(finish) = self.finish_canvas_text_word_raw(now_ns) {
            out.merge_changes(&finish);
            out.ops.extend(finish.ops);
        }
        self.finalize_batch(out, BatchEndCause::Other)
    }

    fn close_menu_popup_raw(&mut self) -> UiEventOutcome {
        let mut win = WindowOutcome::default();
        let closed = close_menu_in(&mut self.components, &mut self.state, 0, &mut win);
        self.assemble_menu_outcome(win, closed, 0)
    }
    pub fn close_menu_popup(&mut self) -> UiEventOutcome {
        let out = self.close_menu_popup_raw();
        self.finalize_batch(out, BatchEndCause::Other)
    }
    pub fn set_proof_texture_ready(&mut self) {
        self.state.panels.set_proof_texture_ready();
    }
    pub fn set_layer_thumbnail(&mut self, drawing: u64, id: u64, mask: bool, rev: u64, tex: u64) {
        self.state.panels.set_layer_thumbnail(drawing, id, mask, rev, tex);
    }
    pub fn release_layer_thumbnail(&mut self, texture: u64) {
        self.state.panels.release_layer_thumbnail(texture);
    }
    pub fn take_released_layer_thumbnails(&mut self, drawing: u64) -> Vec<(u64, u64, bool)> {
        self.state.panels.take_released_layer_thumbnails(drawing)
    }
    pub fn has_filter_preview_texture(&self, id: &str) -> bool {
        self.state.panels.shared.filter_preview_textures.peek(&ctk::hash_key(id)).is_some()
    }
    pub fn set_filter_preview_texture(&mut self, id: u64, tex: u64) -> bool {
        let shared = &mut self.state.panels.shared;
        let evicted = shared.filter_preview_textures.retain(|key, existing| *key == id || *existing != tex);
        shared.filter_preview_textures.insert(id, tex) | evicted
    }
    pub fn set_font_picture(&mut self, id: u64, picture: crate::FontPictureTexture) {
        let pictures = &mut self.state.panels.shared.font_pictures;
        pictures.retain(|key, existing| *key == id || existing.texture != picture.texture);
        pictures.insert(id, picture);
    }
    pub fn release_font_picture(&mut self, texture: u64) {
        self.state.panels.shared.font_pictures.retain(|_, existing| existing.texture != texture);
    }
    pub fn forget_font_pictures(&mut self) { self.state.panels.shared.font_pictures.retain(|_, _| false); }
    pub fn set_brush_pad(&mut self, texture: Option<u64>) {
        self.state.brush_settings.pad.set(texture);
    }
    pub fn set_toolbar_stamp(&mut self, stamp: Option<(u64, u32, u32, f32, f32, bool)>) {
        self.state.panels.set_toolbar_stamp(stamp);
    }
    pub fn claim_brush_swatch_requests(&mut self, requests: &mut Vec<u32>) {
        let snap = self.state.snapshot.as_deref();
        self.state.panels.claim_brush_swatch_requests(requests, |untinted| {
            snap.map_or(0, |snap| snap.brush_swatch_generation(untinted))
        });
    }
    pub fn release_brush_swatch_claim(&mut self, id: u32) {
        self.state.panels.release_brush_swatch_claim(id);
    }
    pub fn resident_brush_swatch_rev(&self, id: u32) -> Option<u64> {
        self.state.panels.shared.brush_swatch_revision(id)
    }
    pub fn set_brush_swatch(&mut self, id: u32, rev: u64, tex: u64, width: u32, height: u32, untinted: bool) {
        self.state.panels.set_brush_swatch(id, rev, tex, width, height, untinted);
    }
    pub fn set_tile_image(&mut self, key: u64, tex: u64) {
        self.state.dialogs.set_image(key, tex);
        self.state.brush_settings.form.set_image(key, tex);
        self.state.popups.fill_pictures(|picture| (picture == key).then_some(tex));
    }

    pub fn release_gallery_thumb(&mut self, texture: u64) {
        self.state.gallery_thumbs.retain(|_, (_, tex, _)| *tex != texture);
    }

    pub fn set_gallery_thumb(&mut self, key: u64, stamp: u64, tex: u64, size: [u32; 2]) {
        if self.state.gallery_thumbs.insert(key, (stamp, tex, size)) {
            if let Some(pinned) = self.state.gallery_flight_thumb.as_ref()
                && crate::textures::gallery_thumb_key(&pinned.id) == key && crate::textures::gallery_thumb_stamp(pinned.version) == stamp
                && let Some(flight) = self.state.gallery_flight.as_mut()
                && flight.whole.is_none()
            {
                flight.whole = Some(tex);
                if flight.doc_aspect.is_none() && size[0] > 0 && size[1] > 0 { flight.doc_aspect = Some(size[0] as f32 / size[1] as f32); }
                if flight.canvas_size.is_none() { flight.canvas_size = Some(size); }
            }
            self.state.pending_full_redraw = true;
        }
    }

    pub fn bind_gallery_dispatch_seq(&mut self, action: &UiAction, seq: u64) {
        use layer_ui::gallery::{GalleryAction as GA, GalleryFlightDirection as Dir};
        let dir = match action {
            UiAction::Gallery { action: GA::OpenDrawing { .. } | GA::OpenDrawingInNewTab { .. } | GA::ConfirmImportFile { .. } } => Dir::Open,
            UiAction::Gallery { action: GA::OpenScreen } => Dir::Close,
            _ => return,
        };
        if let Some(f) = self.state.gallery_flight.as_mut() && f.serial.is_none() && f.direction == dir { f.dispatch_seq = Some(seq); }
    }

    pub fn gallery_texture_retention_gen(&self) -> Option<u64> {
        if self.inputs.presented_seq() == 0 { return None; }
        self.inputs.retained().map(|l| l.gallery_texture_gen)
            .chain(self.state.gallery_flight.map(|f| f.retain_gen))
            .chain(self.state.closing_document.as_ref().map(|c| c.shown.gallery.texture_gen.min(c.latest.gallery.texture_gen)))
            .filter(|&g| g != 0)
            .min()
    }

    pub fn navigator_generation(&self) -> u64 {
        self.state.navigator_generation
    }

    pub fn clear_navigator_handoff(&mut self) -> bool {
        self.state.navigator_ready_generation = None;
        let cleared = self.state.navigator_handoff.take().is_some();
        if cleared {
            self.state.pending_full_redraw = true;
        }
        cleared
    }

    pub fn set_navigator_ready(&mut self, generation: u64, ready: bool) -> bool {
        if generation != 0 && generation < self.state.navigator_generation {
            return false;
        }
        let gen_changed = generation > self.state.navigator_generation;
        if gen_changed {
            self.state.navigator_generation = generation;
        }
        let current = self.state.navigator_generation;
        self.state.navigator_ready_generation = ready.then_some(current);
        let cleared = self.state.navigator_handoff.take().is_some();
        if cleared || gen_changed {
            self.state.pending_full_redraw = true;
        }
        cleared || gen_changed
    }

    pub fn is_gallery_visible(&self) -> bool {
        self.state.snapshot.as_ref().is_some_and(|s| s.gallery.screen == layer_ui::gallery::ScreenMode::Gallery)
            || self.state.screen_switch.has_layout_motion()
    }

    pub fn is_gallery_settled(&self) -> bool {
        !self.state.screen_switch.has_layout_motion()
            && self.state.screen_switch.target() == ctk::ScreenTarget::Secondary
    }

    pub fn gallery_transition_key(&self) -> Option<u64> {
        self.state.screen_switch.hero_key()
    }

    pub fn gallery_transition_thumb(&self) -> Option<&layer_ui::gallery::GalleryThumb> {
        self.state.gallery_flight_thumb.as_ref().filter(|thumb| thumb.version.file().is_some())
    }

    fn gallery_is_screen(&self) -> bool {
        self.is_gallery_settled() || self.state.pending_open().is_some()
    }

    fn gallery_edge_back_enabled(&self) -> bool {
        if !self.is_gallery_settled()
            || self.popup_takes_keys()
            || self.text_input_active()
            || self.state.gallery_rename.is_open()
            || self.state.gallery_phone_sidebar_open
        {
            return false;
        }
        let Some(snap) = self.state.snapshot.as_deref() else {
            return false;
        };
        !snap.gallery.select_mode && !matches!(snap.gallery.route, layer_ui::gallery::GalleryRoute::Root)
    }

    fn phone_layout(&self) -> Option<&layer_ui::PhoneLayout> {
        self.state.layout.resolved.as_deref().and_then(|r| r.phone.as_ref())
    }

    fn phone_sheet_blocks_gallery_back(&self) -> bool {
        if self.phone_layout().is_none() {
            return false;
        }
        self.state.phone.sheet.is_open()
            || self.state.snapshot.as_deref().and_then(crate::phone::active_sheet_in).is_some()
    }

    pub fn editor_edge_back(&self) -> Option<([f32; 2], Vec<ctk_scene::Rect>)> {
        let snap = self.state.snapshot.as_deref()?;
        if !snap.phone_editor_edge_back_enabled
            || self.gallery_is_screen()
            || self.popup_takes_keys()
            || self.popup_open()
            || self.text_input_active()
            || self.typing_on_canvas()
            || self.phone_sheet_blocks_gallery_back()
        {
            return None;
        }
        let phone = self.phone_layout()?;
        let insets = [phone.insets[0].max(phone.safe_area[0]), phone.insets[2].max(phone.safe_area[2])];
        let blocked = phone
            .edge_mask_for_fills(snap.phone_sliders_visible(phone), self.state.phone.slider_fills(snap))
            .blocked_rects()
            .into_iter()
            .map(layer_ui_kit::bounds_to_rect)
            .collect();
        Some((insets, blocked))
    }

    pub fn system_gesture_exclusions(&self) -> Vec<ctk_scene::Rect> {
        let Some(snap) = self.state.snapshot.as_deref() else { return Vec::new() };
        if !snap.phone_exclusions_enabled
            || self.gallery_is_screen()
            || self.phone_sheet_blocks_gallery_back()
            || self.popup_takes_keys()
            || self.popup_open()
        {
            return Vec::new();
        }
        let Some(resolved) = self.state.layout.resolved.as_deref() else {
            return snap
                .phone_android_exclusions
                .iter()
                .copied()
                .map(layer_ui_kit::bounds_to_rect)
                .collect();
        };
        let Some(phone) = resolved.phone.as_ref() else {
            return Vec::new();
        };
        phone
            .android_exclusion_rects_for_fills(
                snap.phone_exclusions_blocked(),
                snap.phone_sliders_visible(phone),
                self.state.phone.slider_fills(snap),
                self.state.last_scale.max(0.5),
            )
            .into_iter()
            .map(layer_ui_kit::bounds_to_rect)
            .collect()
    }

    pub fn system_bars(&self, dark_override: Option<bool>) -> Option<layer_ui::SystemBars> {
        let snap = self.state.snapshot.as_deref()?;
        let dark = dark_override.unwrap_or(snap.settings.theme == Theme::Dark);
        let theme = if dark { Theme::Dark } else { Theme::Light };
        let phone = self.phone_layout();
        if phone.is_none() && self.state.layout.resolved.is_none() {
            return Some(layer_ui::SystemBars {
                status_visible: snap.system_bars.status_visible,
                light_icons: matches!(theme, Theme::Dark),
            });
        }
        Some(layer_ui::SystemBars::for_phone(
            snap.settings.platform,
            snap.layout.phone.device_class,
            phone,
            snap.gallery.screen == layer_ui::gallery::ScreenMode::Gallery,
            theme,
        ))
    }

    fn phone_gallery_sidebar_open(&self) -> bool {
        self.is_gallery_settled()
            && self.phone_layout().is_some()
            && self.state.gallery_phone_sidebar_open
            && self.state.snapshot.as_deref().is_some_and(|s| !s.gallery.sidebar.is_empty())
    }

    pub fn back_navigable(&self) -> bool {
        if !self.is_gallery_settled() {
            return true;
        }
        if self.popup_takes_keys()
            || self.text_input_active()
            || self.state.gallery_rename.is_open()
            || self.phone_gallery_sidebar_open()
            || self.phone_sheet_blocks_gallery_back()
        {
            return true;
        }
        let Some(snap) = self.state.snapshot.as_deref() else {
            return false;
        };
        snap.gallery.select_mode
            || !matches!(snap.gallery.route, layer_ui::gallery::GalleryRoute::Root)
    }

    fn snap_screen_switch_and_rebuild(&mut self, now_ns: u64) -> Option<UiEventOutcome> {
        if !self.state.screen_switch.has_layout_motion() || self.state.pending_open().is_some() {
            return None;
        }
        if !self.state.screen_switch.snap_for_input() {
            return None;
        }
        self.state.pending_full_redraw = true;
        let theme = self.state.resolved_theme(None);
        let (viewport, scale) = (self.state.last_viewport, self.state.last_scale);
        let built = scene::build_scene_inner(
            &mut self.state,
            &mut self.components,
            &mut self.damage,
            viewport,
            scale,
            theme,
            now_ns,
            None,
            None,
        );
        let mut out = UiEventOutcome {
            needs_rebuild: true,
            a11y_changed: true,
            ..Default::default()
        };
        for action in built.actions {
            out.ops.push(AppOutputOp::Action(SessionCommand::ui(action)));
        }
        for action in built.proof_actions {
            out.ops.push(AppOutputOp::Action(SessionCommand::Proof(action)));
        }
        for effect in built.effects {
            out.ops.push(AppOutputOp::Effect(effect));
        }
        self.inputs.retain_captures(|press| self.components.has_press_capture(press));
        Some(out)
    }

    pub fn handle_back_gesture(&mut self, gesture: BackGesture, now_ns: u64) -> UiEventOutcome {
        let (out, cause) = self.handle_back_gesture_raw(gesture, now_ns);
        self.finalize_batch(out, cause)
    }

    fn handle_back_gesture_raw(&mut self, gesture: BackGesture, now_ns: u64) -> (UiEventOutcome, BatchEndCause) {
        if matches!(gesture, BackGesture::Committed | BackGesture::CommittedImmediate)
            && let Some(mut out) = self.dismiss_top_layer(ctk::KeyPhase::Down(None), now_ns, false)
        {
            if self.state.screen_switch.is_scrubbing() {
                self.state.screen_switch.cancel_scrub(now_ns, layer_ui_kit::CAPY_METRICS.motion.shared_element());
                self.state.pending_full_redraw = true;
                out.needs_rebuild = true;
            }
            return (out, BatchEndCause::EscapeOrBack);
        }
        (self.return_to_gallery_step(gesture, now_ns, self.peek_action_seq()), BatchEndCause::Other)
    }

    fn return_to_gallery_step(&mut self, gesture: BackGesture, now_ns: u64, dispatch_seq: u64) -> UiEventOutcome {
        let motion = layer_ui_kit::CAPY_METRICS.motion.shared_element();
        let reduced = self.state.motion.reduced_motion();
        let pending_open = self.state.pending_open().copied();
        let bounds = scene::gallery_canvas_bounds(
            &self.state,
            self.state.snapshot.as_deref(),
            self.state.layout.resolved.as_deref(),
            self.state.last_viewport,
            self.state.last_scale,
            None,
        );
        let active_key = pending_open.map_or_else(|| self.state.snapshot.as_deref().and_then(|s| s.gallery.active_key()), |f| f.key());
        let outside_file = pending_open.is_none() && self.state.snapshot.as_deref()
            .is_some_and(|s| s.gallery.active_drawing.is_none() && s.gallery.can_return_to_canvas);
        let hero_key = active_key.map_or(0, layer_ui::gallery::DrawingKey::get);
        let element = (!outside_file).then(|| (
            hero_key,
            scene::gallery_tile_paper_rect(
                &self.state,
                self.state.snapshot.as_deref(),
                self.state.layout.resolved.as_deref(),
                self.state.last_viewport,
                hero_key,
                false,
                pending_open.is_some(),
            ),
        ));
        let hiding_live = self.state.screen_switch.hides_live_canvas();
        let blocks_gallery_scrub = self.is_gallery_settled()
            || self.popup_takes_keys()
            || self.text_input_active()
            || self.typing_on_canvas()
            || self.canvas_bar_back_action().is_some()
            || self.phone_sheet_blocks_gallery_back()
            || self.has_mounted_transient();
        let hero_doc_aspect = crate::scene::active_document_size(&self.state, self.state.snapshot.as_deref())
            .map(|[w, h]| w as f32 / h as f32);
        let scrub_target = if outside_file { layer_ui::gallery::GalleryFlightTarget::LiveCanvas } else { active_key.map_or(layer_ui::gallery::GalleryFlightTarget::Missing, layer_ui::gallery::GalleryFlightTarget::Card) };
        let install_scrub_flight = |state: &mut HostState| -> Option<(u64, Option<Rect>)> {
            let Some(elem) = element else { state.retire_gallery_flight_serial(); state.clear_gallery_flight(); return None; };
            let keep = state.screen_switch.is_scrubbing() || state.snapshot.as_deref().is_some_and(|s| !s.document.document_file.modified);
            let matching = keep.then(|| state.gallery_flight.as_ref().filter(|f| !f.settled && f.key() == active_key)).flatten();
            let (whole, pinned, retain_gen) = match matching {
                Some(f) if f.whole.is_some() => (f.whole, state.gallery_flight_thumb.clone(), f.retain_gen),
                _ => active_key.and_then(|k| {
                    let gallery = &state.snapshot.as_deref()?.gallery;
                    let (tex, _, thumb) = crate::gallery::item_picture(state, gallery, k, false);
                    Some((tex, thumb.clone(), crate::gallery::ActiveGalleryFlight::retain_gen_for(tex.is_some(), thumb.is_some(), gallery.texture_gen)))
                }).unwrap_or((None, None, 0)),
            };
            state.retire_gallery_flight_serial();
            if whole.is_none() { state.clear_gallery_flight(); return None; }
            state.gallery_flight_thumb = pinned;
            state.gallery_flight = Some(crate::gallery::ActiveGalleryFlight {
                whole,
                paper_color: state.snapshot.as_deref().and_then(|s| s.gallery.active_paper_color), doc_aspect: hero_doc_aspect, retain_gen,
                ..crate::gallery::ActiveGalleryFlight::new(layer_ui::gallery::GalleryFlightDirection::Close, layer_ui::gallery::GalleryFlightPhase::Adopted, scrub_target, bounds)
            });
            Some(elem)
        };
        match gesture {
            BackGesture::Started | BackGesture::Progress(_) => {
                let progress = match gesture {
                    BackGesture::Started if !hiding_live && pending_open.is_none() => 0.0,
                    BackGesture::Progress(p) if self.state.screen_switch.is_scrubbing() => p,
                    _ => return UiEventOutcome::default(),
                };
                if blocks_gallery_scrub {
                    return UiEventOutcome::default();
                }
                let scrub_element = install_scrub_flight(&mut self.state);
                self.state.screen_switch.scrub_close(scrub_element, bounds.hero_pose(), ctk::ScrubSample { progress, now_ns }, reduced, motion);
                if let Some(snap) = self.state.snapshot.as_deref() {
                    self.state.screen_switch_turns = snap.applied_quarter_turns;
                }
                self.state.pending_full_redraw = true;
                UiEventOutcome { consumed: true, needs_rebuild: true, ..Default::default() }
            }
            BackGesture::Cancelled => {
                if !self.state.screen_switch.is_scrubbing() { return UiEventOutcome::default(); }
                self.state.screen_switch.cancel_scrub(now_ns, motion);
                self.state.pending_full_redraw = true;
                UiEventOutcome { consumed: true, needs_rebuild: true, ..Default::default() }
            }
            BackGesture::Committed | BackGesture::CommittedImmediate => {
                let immediate = gesture == BackGesture::CommittedImmediate;
                if self.is_gallery_settled() { return UiEventOutcome::default(); }
                if !self.state.screen_switch.is_scrubbing() && self.state.screen_switch.target() == ctk::ScreenTarget::Secondary {
                    if immediate {
                        self.state.screen_switch.settle(ctk::ScreenTarget::Secondary);
                        self.state.settle_gallery_flight();
                        self.state.pending_full_redraw = true;
                    }
                    return UiEventOutcome { consumed: true, needs_rebuild: immediate, a11y_changed: immediate, ..Default::default() };
                }
                let reversing_open = pending_open.is_some() || (!outside_file && self.state.is_hidden_open_for(active_key));
                if !immediate && self.state.screen_switch.is_scrubbing() {
                    self.state.screen_switch.commit_scrub(now_ns, motion);
                } else if reversing_open && let Some(prev) = self.state.gallery_flight {
                    self.state.screen_switch.begin_close(element, prev.canvas_bounds.hero_pose(), reduced || immediate, now_ns, motion);
                } else {
                    let close_element = install_scrub_flight(&mut self.state);
                    self.state.screen_switch.begin_close(close_element, bounds.hero_pose(), reduced || immediate, now_ns, motion);
                    if let Some(snap) = self.state.snapshot.as_deref() {
                        self.state.screen_switch_turns = snap.applied_quarter_turns;
                    }
                }
                let paper_color = self.state.snapshot.as_deref().and_then(|s| s.gallery.active_paper_color);
                self.state.retire_gallery_flight_serial();
                let flight = self.state.gallery_flight.get_or_insert(crate::gallery::ActiveGalleryFlight {
                    paper_color, doc_aspect: hero_doc_aspect,
                    ..crate::gallery::ActiveGalleryFlight::new(layer_ui::gallery::GalleryFlightDirection::Close, layer_ui::gallery::GalleryFlightPhase::Pending, scrub_target, bounds)
                });
                (flight.serial, flight.dispatch_seq, flight.direction, flight.phase, flight.target, flight.settled, flight.capture_pending, flight.reduced) = (None, Some(dispatch_seq), layer_ui::gallery::GalleryFlightDirection::Close, layer_ui::gallery::GalleryFlightPhase::Pending, scrub_target, false, !reversing_open, immediate);
                self.state.pending_full_redraw = true;
                UiEventOutcome {
                    ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Gallery { action: layer_ui::gallery::GalleryAction::OpenScreen }))],
                    consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                }
            }
        }
    }

    pub fn set_waveform_texture(&mut self, rev: u64, tex: u64, width: u32, height: u32) {
        self.state.panels.set_waveform_texture(rev, tex, width, height);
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
    pub fn on_compositor_settled(&mut self, now_ns: u64) -> bool {
        let motion = self.state.motion.clear_active();
        let drawers = crate::drawers::settle_drawer_transitions(&mut self.state, now_ns);
        motion || drawers
    }
    pub fn set_session_recovery(&mut self, prompt: Option<std::sync::Arc<layer_ui_kit::components::header::overlays::RecoveryPrompt>>) -> bool {
        let changed = self.state.session_recovery != prompt;
        self.state.session_recovery = prompt;
        if changed { self.state.pending_full_redraw = true; }
        changed
    }
    pub fn set_window_question(&mut self, question: Option<std::sync::Arc<layer_ui_kit::components::header::overlays::WindowQuestion>>) -> bool {
        let changed = self.state.window_question != question;
        self.state.window_question = question;
        if changed { self.state.pending_full_redraw = true; }
        changed
    }
    pub fn has_animating_drawers(&self) -> bool { !self.state.drawer_transitions.is_empty() }
    pub fn request_full_redraw(&mut self) { self.state.pending_full_redraw = true; }
    pub fn tick_timers(&mut self, now_ns: u64) -> UiEventOutcome {
        let mut held_outcomes = Vec::new();
        for _ in 0..ctk::ContactLane::COUNT {
            let Some(event) = self.components.take_held_pointer(now_ns) else { break };
            held_outcomes.push(self.dispatch_pointer_routed_raw(event, (0, None, None), ctk_scene::PopupPressState::NONE).0);
        }
        let style = self.state.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        let focused = self.components.focused_node();
        let layout = self.presented_layout().unwrap_or_else(|| self.state.layout.clone());
        let origin = self.inputs.captured().cloned();
        let mut timers = dispatch_timers(&mut self.components, &mut self.state, now_ns, &style, |s| {
            CapyEventCtx::with_contact(s, layout, origin, &[], focused, now_ns)
        });
        let reduced = self.state.motion.reduced_motion();
        timers.general.needs_rebuild |= self.state.phone.step_timers(now_ns, reduced);
        let gesture_outcomes: Vec<_> = timers
            .gestures
            .into_iter()
            .map(|(source, win)| (self.active_contact_surface(source), win))
            .collect();
        let mut out = self.assemble_outcomes(
            gesture_outcomes.into_iter().chain(std::iter::once((None, timers.general))),
            now_ns,
        );
        if let Some(mut key) = self.focused_held_key().filter(|k| k.deadline().is_some_and(|due| now_ns >= due)).map(|k| k.press.clone())
            && let Some(owner) = self.components.focused_owner() {
            key.modifiers = self.key_modifiers;
            let repeat = self.dispatch_focused_input(&owner, ComponentInput::Key(&key, ctk::KeyPhase::Repeat), now_ns);
            let repeated = self.assemble_outcomes([(None, repeat)], now_ns);
            out.merge_changes(&repeated);
            out.ops.extend(repeated.ops);
        }
        for held in held_outcomes {
            out.merge_changes(&held);
            out.ops.extend(held.ops);
        }
        self.finalize_batch(out, BatchEndCause::Other)
    }
    fn popup_takes_keys(&self) -> bool { self.popup_owner().is_some() }
    fn popup_owner(&self) -> Option<ComponentKey> {
        let modal = self.active_menu_popup().is_some()
            || self.state.window_question.is_some()
            || self.state.session_recovery.is_some()
            || self.state.pending_close_confirm().is_some()
            || self.state.snapshot.as_ref().is_some_and(|s| s.command_search.is_some() || crate::overlays::modal_open(s));
        if modal { Some(ComponentKey::Popups) } else { self.state.set_list.is_open().then_some(ComponentKey::SetList) }
    }
    fn quick_menu_space_passes_to_canvas(&self, key: &KeyPress) -> bool {
        key.keysym == ctk::text_edit::KEYSYM_SPACE
            && !key.modifiers.chorded()
            && !self.components.focus_visible()
            && self.state.snapshot.as_deref().is_some_and(|s| s.customization.quick_menu.is_some())
            && self.components.focus().focused_entry().is_some_and(|entry| {
                !entry.takes_text && entry.scope == crate::drawers::quick_menu_focus_scope()
            })
    }
    pub fn control_takes_key(&self, key: &KeyPress) -> bool {
        if self.state.snapshot.as_deref().is_some_and(crate::overlays::key_capture)
            || self.quick_menu_space_passes_to_canvas(key)
        {
            return false;
        }
        self.components.focus().control_takes_key(key) || self.text_input_active() || self.state.panels.inline_rename_editor().is_some() || self.popup_takes_keys()
    }
    pub fn has_active_drag(&self) -> bool {
        self.edge_back.is_claimed() || self.components.has_capture() || self.state.workspace.has_active_interaction()
            || self.state.bubbles.interaction.has_active_interaction() || self.state.panels.has_any_active_interaction()
            || self.state.settings_bar_motion.is_dragging()
            || self.state.brush_settings.library.has_active_drag()
            || self.state.phone.has_active_drag()
    }
    fn fill_scroll_offsets(&mut self, layout: &LayoutTree, presented: bool) {
        layout.scroll_hit_offsets((!presented).then_some(&self.state), None, &mut self.scroll_offsets);
    }
    pub fn direct_scroll_targets(&self) -> Vec<DirectScrollTarget> {
        self.state.layout.scroll_bindings.direct_targets(|key| self.state.live_scroll_offset(key).unwrap_or(0.0))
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
        self.merge_outcome(win, 0, None, out);
        self.check_running_edits(&mut out.ops, BatchEndCause::Other);
    }
    fn assemble_menu_outcome(&mut self, win: WindowOutcome<AppIntent>, changed: bool, now_ns: u64) -> UiEventOutcome {
        self.inputs.retain_captures(|press| self.components.has_press_capture(press));
        let mut out = UiEventOutcome::default();
        self.merge_outcome(win, now_ns, None, &mut out);
        out.consumed |= changed;
        out.needs_rebuild |= changed;
        out.popup_changed |= changed;
        out.a11y_changed |= changed;
        if out.needs_rebuild { (self.full_rebuild_dirty, self.repaint) = (true, None); }
        out
    }
    pub fn open_drawing_selector(&mut self, input_ns: u64) -> UiEventOutcome {
        let layout = &self.state.layout;
        let anchor = layout.find_header_rect(|part| matches!(part, HeaderPart::DrawingTabCompact { .. }))
            .or_else(|| layout.find_header_rect(|part| matches!(part, HeaderPart::DrawingTab { .. })))
            .unwrap_or_else(|| Rect::new(layout.viewport[0] / 2.0, 0.0, 1.0, 1.0));
        let mut win = WindowOutcome::default();
        let opened = open_menu(&mut self.components, &mut self.state, MenuSource::Published(AppPopupKey::DrawingSelector), anchor, input_ns, None, &mut win);
        let out = self.assemble_menu_outcome(win, opened, input_ns);
        self.finalize_batch(out, BatchEndCause::Other)
    }
    pub fn open_menu_popup(&mut self, menu: ApplicationMenu, anchor: Rect, input_ns: u64) -> UiEventOutcome {
        let mut win = WindowOutcome::default();
        let opened = self.open_menu_preserving_text_focus(MenuSource::Published(AppPopupKey::Application(menu)), anchor, input_ns, None, &mut win);
        let out = self.assemble_menu_outcome(win, opened, input_ns);
        self.finalize_batch(out, BatchEndCause::Other)
    }

    fn open_menu_preserving_text_focus(
        &mut self,
        source: MenuSource,
        anchor: Rect,
        input_ns: u64,
        opener: Option<(MountId, Option<NodeId>)>,
        out: &mut WindowOutcome<AppIntent>,
    ) -> bool {
        let text_opener = matches!(source.key(), AppPopupKey::Application(_))
            .then(|| self.text_input_active().then(|| self.focused_mount_node()).flatten())
            .flatten();
        let opened = open_menu(&mut self.components, &mut self.state, source, anchor, input_ns, opener, out);
        if opened && let Some(text_opener) = text_opener {
            self.components.focus_mut().replace_scope_opener(ctk::FocusScopeKind::MenuCascade, Some(text_opener));
        }
        opened
    }
    pub fn popup_scene(&self, slot: ctk::PopupSlot, dark: Option<bool>, scale: f32) -> Option<SceneTransaction> {
        let theme = self.state.frame_theme(dark);
        self.state.popups.surface_scene(slot, self.state.popups.open_menu_key().map(AppPopupKey::menu_class).unwrap_or_default(), scale, &theme)
    }
    #[cfg(test)]
    pub(crate) fn menu_scene(&self, dark: Option<bool>, scale: f32) -> Option<SceneTransaction> {
        let theme = self.state.frame_theme(dark);
        self.state.popups.menu_scene(self.state.popups.open_menu_key().map(AppPopupKey::menu_class).unwrap_or_default(), scale, &theme)
    }
    #[cfg(test)]
    pub(crate) fn presented_menu(&self) -> Option<ctk_scene::PresentedMenu> {
        self.state.popups.presented_menu()
    }
    pub fn menu_pointer_motion(&mut self, generation: u64, pos: [f32; 2], now_ns: u64) -> bool {
        self.state.popups.menu_generation() == Some(generation) && self.popup_pointer_motion(pos, now_ns)
    }
    pub fn popup_pointer_motion(&mut self, pos: [f32; 2], now_ns: u64) -> bool {
        let style = self.state.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        self.state.shell.popup_pointer_motion(pos, &style, now_ns)
    }
    fn record_popup_rename_invoker(&mut self, opener_mount: Option<MountId>, win: &WindowOutcome<AppIntent>) {
        if let Some(mount) = opener_mount && win.ops.iter().any(|op| matches!(
            op,
            UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui { action, .. }))
                if matches!(action.unscoped(), UiAction::Layer { action: LayerAction::BeginRename { .. } })
        )) {
            self.state.panels.prefer_rename_mount(mount);
        }
    }
    pub fn menu_scroll(&mut self, generation: u64, rows_id: u64, pos: [f32; 2], delta_y: f32) -> bool {
        self.state.popups.menu_matches(generation, Some(rows_id), Some(pos)) && self.popup_scroll(pos, delta_y)
    }
    pub fn popup_scroll(&mut self, pos: [f32; 2], delta_y: f32) -> bool {
        self.state.popups.scroll_menu(pos, delta_y)
    }
    pub fn menu_touch(&mut self, (generation, rows_id, row): (u64, u64, Option<usize>), source: PointerSource, phase: PointerPhase, pos: [f32; 2], times: [u64; 2], palm: ctk::PalmTouch) -> UiEventOutcome {
        if !self.state.popups.menu_matches_touch(generation, rows_id, phase, row, pos) { return self.empty_batch(); }
        self.popup_touch_with_palm(source, phase, pos, times, palm)
    }
    pub fn popup_touch(&mut self, source: PointerSource, phase: PointerPhase, pos: [f32; 2], device_ns: u64, now_ns: u64) -> UiEventOutcome {
        self.popup_touch_with_palm(source, phase, pos, [device_ns, now_ns], ctk::PalmTouch::NONE)
    }
    pub fn popup_touch_with_palm(&mut self, source: PointerSource, phase: PointerPhase, pos: [f32; 2], times: [u64; 2], palm: ctk::PalmTouch) -> UiEventOutcome {
        let before = self.state.popups.content_rev();
        if let Some((action, resolved)) = self.state.popups.touch_menu_with_palm(source, phase, pos, times, self.components.gesture_policy(), palm) {
            let blocked = resolved.controls_ignored && !self.preferences_open() && match action {
                ctk::MenuTouchAction::Dismiss => false,
                ctk::MenuTouchAction::Activate { level, row } => self.state.popups.menu_at(level)
                    .and_then(|menu| menu.items.get(row)).is_none_or(|item| !popup_item_reaches_preferences(item)),
            };
            if !blocked {
                let opener_mount = self.state.popups.opener().map(|(m, _)| m);
                let action_surface = self.state.popup_opener_surface;
                let win = ctk::popup_touch_action(&mut self.components, &mut self.state, action, times[1], AppIntent::from, empty_event_ctx);
                self.record_popup_rename_invoker(opener_mount, &win);
                return self.finish_outcome_from_surface(win, times[1], action_surface);
            }
        }
        let changed = before != self.state.popups.content_rev();
        self.finalize_batch(UiEventOutcome { consumed: true, needs_rebuild: changed, popup_changed: changed, a11y_changed: changed, ..Default::default() }, BatchEndCause::Other)
    }
    pub fn menu_pointer_click(&mut self, generation: u64, rows_id: u64, row: Option<usize>, pos: [f32; 2]) -> UiEventOutcome {
        if !self.state.popups.menu_matches_row(generation, rows_id, row, pos) { return self.empty_batch(); }
        self.popup_pointer_click(pos)
    }
    pub fn popup_pointer_click(&mut self, pos: [f32; 2]) -> UiEventOutcome {
        let opener_mount = self.state.popups.opener().map(|(m, _)| m);
        let action_surface = self.state.popup_opener_surface;
        let win = popup_pointer_click(
            &mut self.components, &mut self.state, pos, 0, AppIntent::from, empty_event_ctx,
        );
        self.record_popup_rename_invoker(opener_mount, &win);
        self.finish_outcome_from_surface(win, 0, action_surface)
    }
    fn dismiss_menu_raw(&mut self, generation: u64) -> UiEventOutcome {
        if self.state.popups.menu_generation() != Some(generation) {
            return UiEventOutcome::default();
        }
        self.close_menu_popup_raw()
    }
    pub fn dismiss_menu(&mut self, generation: u64) -> UiEventOutcome {
        let out = self.dismiss_menu_raw(generation);
        self.finalize_batch(out, BatchEndCause::Other)
    }
    pub fn secondary_click_for_scene(&mut self, event: SecondaryClickEvent, scene_seq: u64, captured: Option<&[ctk::PresentedScroll]>) -> UiEventOutcome {
        self.secondary_click_for_sample(event, (scene_seq, captured, None))
    }
    pub fn secondary_click_for_sample(&mut self, event: SecondaryClickEvent, sample: PresentedScene<'_>) -> UiEventOutcome {
        self.secondary_click_routed(event, sample, ctk_scene::PopupPressState::NONE)
    }
    pub fn secondary_click_routed(
        &mut self,
        event: SecondaryClickEvent,
        (scene_seq, captured, transforms): PresentedScene<'_>,
        popup_state: ctk_scene::PopupPressState,
    ) -> UiEventOutcome {
        let snapped = self.snap_screen_switch_and_rebuild(event.now_ns);
        let geometry_seq = if snapped.is_some() { 0 } else if scene_seq != 0 { scene_seq } else { self.inputs.presented_seq() };
        let Some(layout) = self.input_layout_at((geometry_seq, captured, transforms)) else {
            return self.finalize_batch(snapped.unwrap_or_default(), BatchEndCause::Other);
        };
        self.pending_layer_context = None;
        self.sync_popup_viewport(layout.usable_viewport);
        let (focused, now_ns) = (self.components.focused_node(), event.now_ns);
        let press = layout.hits.resolve_press(event.pos, &self.scroll_offsets, Some(event.source));
        if self.stale_popup_surface(press.surface()) {
            return self.finalize_batch(merge_snapped_outcome(snapped, UiEventOutcome { consumed: true, ..Default::default() }), BatchEndCause::Other);
        }
        let hit = press.hit();
        let takes_secondary = hit.is_some_and(|(routed, _)| {
            let ctx = CapyEventCtx::with_layout(&mut self.state, layout.clone(), &self.scroll_offsets, focused, now_ns);
            self.components.takes_secondary_click(&ctx, event.source, &routed.target)
        });
        let text_entry = (!takes_secondary)
            .then(|| hit.and_then(|(routed, _)| self.components.focus().entries()
                .iter().find(|e| e.takes_text && LocalHit::probe(e.mount, e.part_key) == routed.target).map(|e| e.node)))
            .flatten();
        let action_surface = press.surface();
        let contact = self.chrome_contact(&layout, &press, layout.viewport);
        if let Some(SessionCommand::Chrome { facts, .. }) = &contact {
            self.state.reports.popup_open = facts.popup_open;
        }
        let allow_dismiss = self.allows_surface_dismiss(&layout, &press);
        let mut out = if let Some(node) = text_entry {
            let hit_live = hit.is_some_and(|(h, _)| self.components.target_is_live(&h.target));
            let surface_check = ctk::PressSurfaces::before(
                &press.with_surfaces(&layout.surfaces, allow_dismiss && hit_live).with_popup_state(popup_state),
                event.source, None, self.state.popups.top_menu().is_some(),
            );
            let mut text_out = self.open_text_edit_menu(node, Rect::new(event.pos[0], event.pos[1], 1.0, 1.0), action_surface, now_ns);
            if let Some(ps) = surface_check {
                let mut win = WindowOutcome::default();
                let ctx_layout = layout.clone();
                ps.finish(&layout.surfaces, &mut self.components, &mut self.state, &self.scroll_offsets, None, true, &mut win,
                    |s, sc| CapyEventCtx::with_layout(s, ctx_layout.clone(), sc, focused, now_ns));
                self.prepend_dismissed(win.surfaces_dismissed, now_ns, &mut text_out);
            }
            text_out
        } else {
            let ctx_layout = layout.clone();
            let scrollbar_changed = self.state.shell.observe_input_device(event.source);
            let mut win = dispatch_secondary_click(
                &mut self.components,
                press.with_surfaces(&layout.surfaces, allow_dismiss).with_popup_state(popup_state),
                &mut self.state, event,
                |state| !state.snapshot.as_deref().is_some_and(|snap| snap.customization.header_editing),
                |s, sc| CapyEventCtx::with_layout(s, ctx_layout.clone(), sc, focused, now_ns),
            );
            win.needs_rebuild |= scrollbar_changed;
            let dismissed = std::mem::take(&mut win.surfaces_dismissed);
            let mut res = self.assemble_outcomes([(action_surface, win)], now_ns);
            self.prepend_dismissed(dismissed, now_ns, &mut res);
            res
        };
        if let Some(contact) = contact {
            out.ops.insert(0, AppOutputOp::Action(contact));
        }
        let out = merge_snapped_outcome(snapped, out);
        self.finalize_batch(out, BatchEndCause::Other)
    }
    pub fn pointer_hover_with(
        &mut self, pos: Option<[f32; 2]>, source: Option<PointerSource>,
        modifiers: KeyModifiers, now_ns: u64,
    ) -> UiEventOutcome {
        let layout = self.presented_layout().unwrap_or_else(|| self.state.layout.clone());
        let scrollbar_changed = source.is_some_and(|s| self.state.shell.observe_input_device(s));
        let drag = self.has_active_drag();
        if let Some(pt) = pos.filter(|_| source.is_none_or(ctk::allows_hover)) && !drag {
            let mut hover_menu_out = WindowOutcome::default();
            let focused = self.components.focused_node();
            let press = layout.hits.resolve_press(pt, &self.scroll_offsets, source);
            if ctk::hover_popup_group(&mut self.components, &mut self.state, &press, &mut hover_menu_out,
                |s| CapyEventCtx::with_layout(s, layout.clone(), &[], focused, now_ns)) {
                self.state.shell.remember_hover(pos, source, modifiers);
                hover_menu_out.needs_rebuild |= scrollbar_changed;
                return self.finish_outcome(hover_menu_out, now_ns);
            }
        }
        let mut out = self.derive_hover(&layout, pos, source, modifiers, now_ns);
        out.needs_rebuild |= scrollbar_changed;
        out
    }
    pub fn presented_hover(
        &mut self, sample: Option<([f32; 2], PointerSource, KeyModifiers)>, now_ns: u64,
    ) -> UiEventOutcome {
        let Some(layout) = self.presented_layout() else { return self.empty_batch() };
        let (pos, source, modifiers) = sample.map_or((None, None, KeyModifiers::default()), |(p, s, m)| (Some(p), Some(s), m));
        self.derive_hover(&layout, pos, source, modifiers, now_ns)
    }
    fn derive_hover(
        &mut self, layout: &LayoutTree, pos: Option<[f32; 2]>, source: Option<PointerSource>,
        modifiers: KeyModifiers, now_ns: u64,
    ) -> UiEventOutcome {
        let win = self.dispatch_hover(layout, pos, source, modifiers, now_ns);
        self.finish_outcome(win, now_ns)
    }
    fn dispatch_hover(
        &mut self, layout: &LayoutTree, pos: Option<[f32; 2]>, source: Option<PointerSource>,
        modifiers: KeyModifiers, now_ns: u64,
    ) -> WindowOutcome<AppIntent> {
        self.fill_scroll_offsets(layout, true);
        let drag = self.has_active_drag();
        let snap = layout.snapshot.as_deref();
        let epoch = ctk::hash_key((snap.map(|s| (s.revision, std::mem::discriminant(&s.settings.localization.language()))), layout.maximized, layout.copied));
        let style = self.state.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
        let mut win = self.state.shell.dispatch_hover(
            &mut self.components, &layout.hits, drag, pos, source, modifiers, &self.scroll_offsets, epoch, now_ns, &style,
            |h| {
                let loc = snap.map(|s| s.settings.localization.clone())
                    .unwrap_or_else(|| Localizer::shared(UiLanguage::English));
                tooltip_for(&layout.parts, snap, *h, &loc, layout.maximized)
            },
        );
        let hovered = self.components.hovered()
            .filter(|(owner, _)| *owner == ComponentKey::SetList)
            .map(|(_, hit)| *hit);
        if crate::set_list::hover(&mut self.state, &layout.parts, hovered, pos) {
            win.needs_rebuild = true;
        }
        win
    }
    pub fn pointer_leave(&mut self, viewport: [f32; 2], now_ns: u64) -> UiEventOutcome {
        let focused = self.components.focused_node();
        let mut win = dispatch_leave(&mut self.components, &mut self.state, viewport, now_ns, |s| CapyEventCtx::new(s, &[], focused, now_ns));
        if self.state.set_list.is_open() && self.state.set_list.hover(None, None, &[]) {
            win.needs_rebuild = true;
        }
        self.finish_outcome(win, now_ns)
    }

    fn dispatch_focused_input(&mut self, key: &ComponentKey, input: ComponentInput<'_, LocalHit, ComponentKey>, now_ns: u64) -> WindowOutcome<AppIntent> {
        let layout = self.presented_input_layout();
        self.dispatch_input_in_layout(key, None, input, now_ns, layout)
    }
    fn dispatch_input_in_layout(
        &mut self, key: &ComponentKey, hit: Option<(RoutedHit<LocalHit, ComponentKey>, Rect)>,
        input: ComponentInput<'_, LocalHit, ComponentKey>, now_ns: u64, layout: Arc<LayoutTree>,
    ) -> WindowOutcome<AppIntent> {
        let focused = self.components.focused_node();
        let focused_hit = self.components.focus().focused_entry().filter(|e| self.components.mounts().key_of(e.mount) == Some(key))
            .map(|e| LocalHit::probe(e.mount, e.part_key));
        dispatch_component_input(&mut self.components, &mut self.state, key, hit, input, &self.scroll_offsets, now_ns,
            |state, offsets| CapyEventCtx { focused_hit, ..CapyEventCtx::with_layout(state, layout.clone(), offsets, focused, now_ns) })
    }

    fn focused_surface(&self, layout: &LayoutTree) -> Option<ctk_scene::SurfaceId> {
        let entry = self.components.focus().focused_entry()?;
        let hit = LocalHit::probe(entry.mount, entry.part_key);
        layout.hits.surface_of(&hit)
    }

    fn route_key(&mut self, owner: ComponentKey, key: &KeyPress, phase: ctk::KeyPhase, now_ns: u64) -> Option<UiEventOutcome> {
        if owner == ComponentKey::Popups && matches!(phase, ctk::KeyPhase::Down(_)) {
            let (layout, focused, mut win) = (self.presented_input_layout(), self.components.focused_node(), WindowOutcome::default());
            if ctk::step_popup_group(&mut self.components, &mut self.state, key, &mut win,
                |s| CapyEventCtx::with_layout(s, layout, &[], focused, now_ns)) {
                return Some(self.assemble_outcomes([(None, win)], now_ns));
            }
        }
        let opener = self.state.popups.opener().map(|(mount, _)| mount);
        let action_surface = if owner == ComponentKey::Popups {
            self.state.popup_opener_surface
        } else {
            let layout = self.presented_input_layout();
            self.focused_surface(&layout)
        };
        let focused = self.components.focused_node();
        let mut win = self.dispatch_focused_input(&owner, ComponentInput::Key(key, phase), now_ns);
        if !win.consumed { return None; }
        if self.components.focused_node() != focused && let Some(reveal) = self.reveal_focused_entry() {
            self.state.apply_update(&mut self.components, reveal, &mut win);
        }
        if owner == ComponentKey::Popups { self.record_popup_rename_invoker(opener, &win); }
        let mut out = self.assemble_outcomes([(action_surface, win)], now_ns);
        if owner == ComponentKey::Popups && !out.ops.is_empty() { (out.needs_rebuild, out.a11y_changed) = (true, true); }
        Some(out)
    }
    fn focused_held_key(&self) -> Option<&ctk::HeldKey> {
        let entry = self.components.focus().focused_entry()?;
        self.state.panels.held_key(entry.mount, entry.node)
    }
    pub fn update_key_modifiers(&mut self, modifiers: KeyModifiers) { self.key_modifiers = modifiers; }
    fn end_key_raw(&mut self, end: ctk::KeyEnd, now_ns: u64) -> UiEventOutcome {
        if self.focused_held_key().is_none_or(|k| matches!(end, ctk::KeyEnd::Released(sym) if k.press.keysym != sym)) {
            return UiEventOutcome::default();
        }
        let Some(owner) = self.components.focused_owner() else { return UiEventOutcome::default(); };
        let win = self.dispatch_focused_input(&owner, ComponentInput::KeyEnd(end), now_ns);
        self.assemble_outcomes([(None, win)], now_ns)
    }
    pub fn end_key(&mut self, end: ctk::KeyEnd, now_ns: u64) -> UiEventOutcome {
        let out = self.end_key_raw(end, now_ns);
        self.finalize_batch(out, BatchEndCause::Other)
    }
    pub fn key_event(&mut self, key: &KeyPress, now_ns: u64) -> UiEventOutcome {
        self.key_press(key, ctk::KeyPhase::Down(None), now_ns)
    }
    fn is_same_target_pointer_reversal(
        &self,
        animating: ctk::ScreenSwitch,
        layout: &LayoutTree,
        pos: [f32; 2],
    ) -> bool {
        let Some((routed, _)) = layout.hits.routed_hit_scrolled(pos, &self.scroll_offsets) else {
            return false;
        };
        let Some(snap) = layout.snapshot.as_deref() else {
            return false;
        };
        match animating.target() {
            ctk::ScreenTarget::Primary => {
                layout.parts.toolbar_control(routed.target, snap).is_some_and(layer_ui::ToolbarControl::returns_to_gallery)
            }
            ctk::ScreenTarget::Secondary => {
                let Some(leaving_key) = animating.hero_key().filter(|&k| k != 0) else {
                    return false;
                };
                if snap.gallery.select_mode {
                    return false;
                }
                let Some(layer_ui_kit::components::gallery::GalleryPart::Item(card_id)) =
                    layout.parts.gallery(routed.target)
                else {
                    return false;
                };
                card_id
                    .find_actionable(&snap.gallery)
                    .and_then(|index| snap.gallery.item_key(&snap.gallery.items[index]))
                    .map(layer_ui::gallery::DrawingKey::get)
                    == Some(leaving_key)
            }
        }
    }

    fn is_same_target_key_reversal(&self, key: &KeyPress) -> bool {
        if !self.state.screen_switch.has_layout_motion() || self.popup_takes_keys() || self.text_input_active() {
            return false;
        }
        let Some(snap) = self.state.snapshot.as_deref() else {
            return false;
        };
        match self.state.screen_switch.target() {
            ctk::ScreenTarget::Primary => {
                crate::command_shortcut(snap, key, CommandId::Gallery) || key.keysym == KEYSYM_ESCAPE
            }
            ctk::ScreenTarget::Secondary => {
                key.keysym == KEYSYM_ESCAPE
                    && !snap.gallery.select_mode
                    && snap.gallery.route == layer_ui::gallery::GalleryRoute::Root
                    && snap.gallery.can_return_to_canvas
            }
        }
    }

    pub fn key_press(&mut self, key: &KeyPress, phase: ctk::KeyPhase, now_ns: u64) -> UiEventOutcome {
        let (out, cause) = self.key_press_raw(key, phase, now_ns);
        self.finalize_batch(out, cause)
    }
    fn key_press_raw(&mut self, key: &KeyPress, phase: ctk::KeyPhase, now_ns: u64) -> (UiEventOutcome, BatchEndCause) {
        let cause = if key.keysym == KEYSYM_ESCAPE { BatchEndCause::EscapeOrBack } else { BatchEndCause::Other };
        if matches!(phase, ctk::KeyPhase::Down(_)) && key.is_modifier() {
            return (self.key_press_inner(key, phase, now_ns), cause);
        }
        if matches!(phase, ctk::KeyPhase::Down(_)) && self.is_same_target_key_reversal(key) {
            if self.state.screen_switch.target() == ctk::ScreenTarget::Secondary {
                return (UiEventOutcome {
                    ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Gallery {
                        action: layer_ui::gallery::GalleryAction::ReturnToCanvas,
                    }))],
                    consumed: true,
                    needs_rebuild: true,
                    ..Default::default()
                }, cause);
            }
            if key.keysym == KEYSYM_ESCAPE {
                return self.handle_back_gesture_raw(BackGesture::Committed, now_ns);
            }
            return (self.key_press_inner(key, phase, now_ns), cause);
        }
        let snapped = matches!(phase, ctk::KeyPhase::Down(_))
            .then(|| self.snap_screen_switch_and_rebuild(now_ns))
            .flatten();
        let out = self.canvas_text_key(key, now_ns).unwrap_or_else(|| self.key_press_inner(key, phase, now_ns));
        (merge_snapped_outcome(snapped, out), cause)
    }
    fn dismiss_top_layer(&mut self, phase: ctk::KeyPhase, now_ns: u64, is_escape: bool) -> Option<UiEventOutcome> {
        let esc = KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
        self.pending_layer_context = None;
        self.sync_ime_composing();
        let focused = self.focused_input_owner();
        let composing = focused.filter(|_| self.components.focus().is_ime_composing());
        let popup = self.popup_owner();
        let capture = self.components.captured_primary_owner();
        let priority = [composing, popup, capture];
        for (index, &owner) in priority.iter().enumerate() {
            if let Some(target) = owner && !priority[..index].contains(&owner)
                && let Some(out) = self.route_key(target, &esc, phase, now_ns)
            {
                return Some(out);
            }
        }
        if capture.is_some() {
            let mut win = WindowOutcome { consumed: true, ..Default::default() };
            let node = self.components.focused_node();
            ctk::cancel_active_capture(&mut self.components, &mut self.state, now_ns, &mut win, |s| CapyEventCtx::new(s, &[], node, now_ns));
            return Some(self.assemble_outcomes([(None, win)], now_ns));
        }
        if self.typing_on_canvas() && self.canvas_text.holds_letters() {
            return Some(self.send_canvas_text_raw(layer_ui::TextAction::Done, now_ns));
        }
        if let Some(owner) = focused && !priority.contains(&focused) && self.text_input_active()
            && let Some(out) = self.route_key(owner, &esc, phase, now_ns)
        {
            return Some(out);
        }
        if self.state.reading.is_open() {
            return Some(UiEventOutcome {
                ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Text { action: layer_ui::TextAction::CancelReading }))],
                consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
            });
        }
        if self.editing_title_bar() {
            return Some(UiEventOutcome {
                ops: vec![AppOutputOp::Action(SessionCommand::ui(layer_ui::HeaderAction::Cancel.action()))],
                consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
            });
        }
        let opener = self.state.panels.transient_opener(self.state.snapshot.as_deref())
            .or_else(|| self.state.workspace.zoom.is_open().then_some(a11y::CANVAS_VIEW_INFO_NODE_ID));
        let dismissed = self.dismiss_transient_raw(None);
        if dismissed.consumed {
            if opener.is_some() { self.set_focused_a11y_node_keyboard(opener); }
            return Some(dismissed);
        }
        if self.state.gallery_rename.is_open() {
            if let Some(out) = self.route_key(ComponentKey::Gallery, &esc, phase, now_ns) {
                return Some(out);
            }
            if let Some(id) = self.state.gallery_rename_id {
                return Some(UiEventOutcome {
                    ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Gallery {
                        action: layer_ui::gallery::GalleryAction::CancelRename { id },
                    }))],
                    consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                });
            }
        }
        if is_escape && let Some(owner) = focused && !priority.contains(&focused)
            && let Some(out) = self.route_key(owner, &esc, phase, now_ns)
        {
            return Some(out);
        }
        if self.phone_gallery_sidebar_open() {
            self.state.gallery_phone_sidebar_open = false;
            return Some(UiEventOutcome {
                consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
            });
        }
        if self.is_gallery_settled() {
            if is_escape {
                if focused != Some(ComponentKey::Gallery)
                    && let Some(out) = self.route_key(ComponentKey::Gallery, &esc, phase, now_ns)
                {
                    return Some(out);
                }
            } else if let Some(snap) = self.state.snapshot.as_deref() {
                if snap.gallery.select_mode {
                    return Some(UiEventOutcome {
                        ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Gallery { action: layer_ui::gallery::GalleryAction::ToggleSelectMode }))],
                        consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                    });
                }
                if !matches!(snap.gallery.route, layer_ui::gallery::GalleryRoute::Root) {
                    return Some(UiEventOutcome {
                        ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Gallery { action: layer_ui::gallery::GalleryAction::LeaveStack }))],
                        consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                    });
                }
            }
            return None;
        }
        if self.state.pending_open().is_none() && let Some(snap) = self.state.snapshot.as_deref() {
            if self.phone_layout().is_some() {
                if snap.layout.phone.menu && snap.layout.phone.menu_navigation.parent().is_some() {
                    return Some(UiEventOutcome {
                        ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Phone {
                            action: layer_ui::PhoneAction::MenuBack { route: snap.layout.phone.menu_navigation.current(), menu: None },
                        }))],
                        consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                    });
                }
                if crate::phone::active_sheet_in(snap).is_some() {
                    if self.state.panels.step_back_phone_bar_menu() {
                        return Some(UiEventOutcome {
                            consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                        });
                    }
                    return Some(UiEventOutcome {
                        ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Phone {
                            action: layer_ui::PhoneAction::DismissSheet { sheet: None },
                        }))],
                        consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                    });
                }
                if snap.layout.phone.menu {
                    return Some(UiEventOutcome {
                        ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Phone {
                            action: layer_ui::PhoneAction::Menu,
                        }))],
                        consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                    });
                }
            }
            if snap.customization.drawer.is_some() {
                return Some(UiEventOutcome {
                    ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::Customize { action: CustomizationAction::CloseExpanded }))],
                    consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                });
            }
            if snap.customization.quick_menu.is_some() {
                return Some(UiEventOutcome {
                    ops: vec![AppOutputOp::Action(SessionCommand::ui(UiAction::QuickMenu { action: layer_ui::QuickMenuAction::Close }))],
                    consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                });
            }
            let session_closes_more = is_escape && snap.customization.has_drawer();
            if self.typing_on_canvas() && !session_closes_more && phase != ctk::KeyPhase::Repeat {
                return Some(self.send_canvas_text_raw(layer_ui::TextAction::Done, now_ns));
            }
            if !is_escape && let Some(action) = self.canvas_bar_back_action() {
                return Some(UiEventOutcome {
                    ops: vec![AppOutputOp::Action(SessionCommand::ui(action))],
                    consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default()
                });
            }
        }
        None
    }

    fn canvas_bar_back_action(&self) -> Option<UiAction> {
        let snap = self.state.snapshot.as_deref()?;
        if snap.finger_object_held {
            return Some(UiAction::ReleaseFingerObject);
        }
        let bar = snap.canvas_bar.as_ref().as_ref()?;
        if !matches!(bar.context.kind, layer_ui::CanvasBarKind::VectorPaths | layer_ui::CanvasBarKind::VectorPoints) {
            return None;
        }
        let done = bar.completion.first()?;
        match &done.option {
            layer_ui::ToolOption::Action { state, .. } => Some(UiAction::Invoke { command: state.id }),
            layer_ui::ToolOption::Choice { items, .. } => items.first().map(|item| item.action.clone()),
            _ => None,
        }
    }

    fn step_quick_menu_arrow(&mut self, direction: ctk::focus::FocusDirection, now_ns: u64) -> Option<UiEventOutcome> {
        let scope = crate::drawers::quick_menu_focus_scope();
        let entries: Vec<ctk::FocusEntry> = self
            .components
            .focus()
            .entries()
            .iter()
            .copied()
            .filter(|e| e.scope == scope)
            .collect();
        if entries.is_empty() {
            return Some(UiEventOutcome { consumed: true, ..Default::default() });
        }
        let layout = self.presented_input_layout();
        let focused = self.components.focused_node().filter(|node| entries.iter().any(|e| e.node == *node));
        let next_node = match focused {
            None => {
                let drawer = self.state.snapshot.as_deref().and_then(|s| s.customization.quick_menu.as_ref());
                crate::drawers::quick_menu_initial_focus(&entries, drawer).unwrap_or(entries[0].node)
            }
            Some(current) => {
                let items: Vec<(NodeId, Option<Rect>)> = entries
                    .iter()
                    .map(|e| {
                        let hit = LocalHit::probe(e.mount, e.part_key);
                        (e.node, layout.hits.visible_rect(&self.scroll_offsets, |h| *h == hit))
                    })
                    .collect();
                ctk::focus::step_directional(&items, Some(current), direction)?
            }
        };
        let mut ctx = CapyEventCtx::new(&mut self.state, &[], self.components.focused_node(), now_ns);
        let (_, mut lost) = self.components.transition_focus(&mut ctx, Some(next_node), ctk::FocusModality::Keyboard);
        if let Some(reveal) = self.reveal_focused_entry() {
            lost.merge(reveal);
        }
        let mut win = WindowOutcome { consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default() };
        self.state.apply_update(&mut self.components, lost, &mut win);
        Some(self.assemble_outcomes([(None, win)], now_ns))
    }

    fn key_press_inner(&mut self, key: &KeyPress, phase: ctk::KeyPhase, now_ns: u64) -> UiEventOutcome {
        self.update_key_modifiers(key.modifiers);
        if key.keysym == KEYSYM_ESCAPE {
            return self.dismiss_top_layer(phase, now_ns, true).unwrap_or_default();
        }
        self.sync_ime_composing();
        let focused = self.focused_input_owner();
        let composing = focused.filter(|_| self.components.focus().is_ime_composing());
        if composing.is_none() && ctk::text_edit::context_menu_key(key)
            && let Some(entry) = self.components.focus().focused_entry().copied().filter(|e| e.takes_text) {
            let hit = LocalHit::probe(entry.mount, entry.part_key);
            let anchor = self.state.layout.hits.visible_rect(&self.scroll_offsets, |h| *h == hit).unwrap_or_default();
            let surface = self.state.layout.hits.surface_of(&hit);
            return self.open_text_edit_menu(entry.node, anchor, surface, now_ns);
        }
        let popup = self.popup_owner();
        let capture = self.components.captured_primary_owner();
        let priority = [composing, popup, capture];
        for (index, &owner) in priority.iter().enumerate() {
            if let Some(target) = owner && !priority[..index].contains(&owner)
                && let Some(out) = self.route_key(target, key, phase, now_ns) { return out; }
        }
        if let Some(owner) = focused && !priority.contains(&focused)
            && let Some(out) = self.route_key(owner, key, phase, now_ns) { return out; }
        if self.is_gallery_settled() && !self.popup_takes_keys()
            && focused != Some(ComponentKey::Gallery)
            && let Some(out) = self.route_key(ComponentKey::Gallery, key, phase, now_ns)
        {
            return out;
        }
        let context_menu = ctk::text_edit::context_menu_key(key);
        if (context_menu || (crate::panels::activation_key(key) && !self.quick_menu_space_passes_to_canvas(key)))
            && let Some(entry) = self.components.focus().focused_entry().copied().filter(|e| !e.takes_text)
        {
            let layout = self.presented_input_layout();
            let hit = LocalHit::probe(entry.mount, entry.part_key);
            let action_surface = layout.hits.surface_of(&hit);
            let mut ctx = CapyEventCtx::with_layout(&mut self.state, layout, &self.scroll_offsets, Some(entry.node), now_ns);
            let update = if context_menu { ctx.show_context_hit(hit, entry.node) } else { ctx.activate_panel_hit(hit) };
            if let Some(update) = update {
                let mut win = WindowOutcome::default();
                self.state.apply_update(&mut self.components, update, &mut win);
                return self.assemble_outcomes([(action_surface, win)], now_ns);
            }
        }
        if matches!(phase, ctk::KeyPhase::Down(_))
            && let Some(direction) = ctk::focus::step_direction(key)
            && self.state.snapshot.as_deref().is_some_and(|s| s.customization.quick_menu.is_some())
            && !self.popup_takes_keys()
            && !self.text_input_active()
            && let Some(out) = self.step_quick_menu_arrow(direction, now_ns)
        {
            return out;
        }
        let traversal = ctk::focus::traversal_direction(key);
        let search = matches!(phase, ctk::KeyPhase::Down(_))
            && !self.components.focus().control_takes_key(key)
            && key.modifiers.primary_chord()
            && self.state.snapshot.as_deref().is_some_and(|snap| crate::command_shortcut(snap, key, CommandId::SearchCommands));
        if traversal.is_none() && !search { return UiEventOutcome::default(); }
        let popover_scope = self.mounted_popover_scope();
        let mut ctx = CapyEventCtx::new(&mut self.state, &[], self.components.focused_node(), now_ns);
        let update = if let Some(backwards) = traversal {
            let (node, mut lost) = self.components.traverse_focus_in(&mut ctx, popover_scope, backwards);
            if node.is_none() { return UiEventOutcome::default(); }
            if let Some(reveal) = self.reveal_focused_entry() { lost.merge(reveal); }
            if self.components.focused_owner() == Some(ComponentKey::BrushSettings) {
                lost.push_intent(AppIntent::from(UiAction::BrushSettings {
                    action: layer_ui::BrushSettingsAction::Focus { focused: true },
                }));
            }
            lost
        } else {
            ctk::Update::intent(AppIntent::from(UiAction::Invoke { command: CommandId::SearchCommands }))
        };
        let mut win = WindowOutcome { consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default() };
        self.state.apply_update(&mut self.components, update, &mut win);
        self.assemble_outcomes([(None, win)], now_ns)
    }

    fn reveal_focused_entry(&mut self) -> Option<ctk::Update<AppIntent>> {
        let (scroll_tx, start, size) = self.components.focus().focused_entry()?.scroll_reveal?;
        let (&key, &binding) = self.state.layout.scroll_bindings.iter().find(|(_, b)| b.transform_id == scroll_tx)?;
        if binding.length() <= 0.0 { return None; }
        Some(self.state.scroll_view_mut(key)?.reveal::<AppIntent>(start as f32, size as f32, binding))
    }

    fn open_text_edit_menu(
        &mut self,
        node: NodeId,
        anchor: Rect,
        surface: Option<ctk_scene::SurfaceId>,
        now_ns: u64,
    ) -> UiEventOutcome {
        let Some(snap) = self.state.snapshot.as_deref() else { return UiEventOutcome::default() };
        let model = layer_ui::text_edit_context_menu(snap.settings.platform, &snap.settings.localization);
        let mount = self.components.focus().entries().iter().find(|e| e.node == node).map(|e| e.mount);
        self.set_focused_a11y_node_keyboard(Some(node));
        self.text_edit_target = Some(node);
        let mut win = WindowOutcome { consumed: true, needs_rebuild: true, a11y_changed: true, ..Default::default() };
        let source = MenuSource::Frozen(AppPopupKey::TextEdit, std::sync::Arc::new(model));
        if open_menu(&mut self.components, &mut self.state, source, anchor, now_ns, mount.map(|mount| (mount, Some(node))), &mut win) {
            self.state.popup_opener_surface = surface;
        }
        self.assemble_outcomes([(None, win)], now_ns)
    }

    fn primary_modifier(&self) -> ctk::PrimaryModifier {
        if matches!(self.state.platform, Platform::Mac | Platform::Ios | Platform::WebApple) {
            ctk::PrimaryModifier::Command
        } else {
            ctk::PrimaryModifier::Control
        }
    }

    fn text_edit_key_for_command(&self, command: CommandId) -> Option<KeyPress> {
        let (keysym, shift) = match command {
            CommandId::SelectAll => (u32::from('a'), false),
            CommandId::Cut => (u32::from('x'), false),
            CommandId::Copy => (u32::from('c'), false),
            CommandId::PasteImage => (u32::from('v'), false),
            CommandId::Undo => (u32::from('z'), false),
            CommandId::Redo => (u32::from('z'), true),
            _ => return None,
        };
        let mut modifiers = KeyModifiers::press_primary(self.primary_modifier());
        modifiers.shift = shift;
        Some(KeyPress { keysym, utf8: String::new(), modifiers })
    }

    fn try_dispatch_text_edit_command(&mut self, action: &UiAction, now_ns: u64) -> Option<UiEventOutcome> {
        let UiAction::Invoke { command } = action else { return None };
        let key = self.text_edit_key_for_command(*command)?;
        let modal_active = self.popup_takes_keys()
            && self.active_menu_popup().is_none()
            && !self.state.snapshot.as_deref().is_some_and(crate::overlays::key_capture);
        if !matches!(command, CommandId::Undo | CommandId::Redo) && let Some(typed) = self.canvas_text_key(&key, now_ns) { return Some(typed); }
        if self.text_input_active() || modal_active || (*command == CommandId::SelectAll && self.is_gallery_settled()) {
            let mut edited = self.key_press_raw(&key, ctk::KeyPhase::Down(None), now_ns).0;
            edited.consumed = true;
            return Some(edited);
        }
        None
    }

    pub fn dispatch_menu_action(&mut self, action: UiAction, now_ns: u64) -> UiEventOutcome {
        let win = WindowOutcome {
            ops: vec![UpdateOp::Intent(AppIntent::from(action))],
            consumed: true,
            ..Default::default()
        };
        self.finish_outcome(win, now_ns)
    }

    fn run_text_edit(&mut self, action: layer_ui::TextEditAction, now_ns: u64) -> UiEventOutcome {
        let Some(node) = self.text_edit_target.take() else { return UiEventOutcome::default() };
        self.set_focused_a11y_node_keyboard(Some(node));
        let keysym = action.letter().chars().next().map_or(0, u32::from);
        self.key_press_raw(&KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::press_primary(self.primary_modifier()) }, ctk::KeyPhase::Down(None), now_ns).0
    }

    pub fn paste_text(&mut self, node: NodeId, text: String, now_ns: u64) -> UiEventOutcome {
        if node == layer_ui_kit::components::header::ids::PAGE_DIALOG_NODE_ID {
            let layout = self.presented_input_layout();
            let snap = if self.state.has_presented_scene || layout.snapshot.is_some() {
                layout.snapshot.as_deref()
            } else {
                self.state.snapshot.as_deref()
            };
            let action = snap.and_then(crate::dialogs::OpenDialog::of).and_then(|dialog| dialog.paste(text));
            let out = action.map_or_else(UiEventOutcome::default, |action| UiEventOutcome {
                ops: vec![AppOutputOp::Action(SessionCommand::ui(action))], consumed: true, needs_rebuild: true, ..Default::default()
            });
            return self.finalize_batch(out, BatchEndCause::Other);
        }
        if node == a11y::reading_input_node_id() {
            if !self.state.reading.accepts_paste(node) || self.components.focused_node() != Some(node) { return self.empty_batch(); }
            return self.ime_event(&ImeEvent { commit: Some(text), ..ImeEvent::default() }, now_ns);
        }
        if node == a11y::DRAWING_CANVAS_NODE_ID && self.typing_on_canvas() {
            let out = self.send_canvas_text_raw(layer_ui::TextAction::Paste { text }, now_ns);
            return self.finalize_batch(out, BatchEndCause::Other);
        }
        if self.components.focused_node() != Some(node) { return self.empty_batch(); }
        self.ime_event(&ImeEvent { commit: Some(text), ..ImeEvent::default() }, now_ns)
    }

    fn ime_event_raw(&mut self, ime: &ImeEvent, now_ns: u64) -> UiEventOutcome {
        if ime.reset_seq.is_some() { let _ = self.ime_state(); }
        if self.typing_on_canvas() {
            if ime.reset_seq.is_some_and(|seq| seq < self.ime_reset_seq) { return UiEventOutcome::default(); }
            if ime.dropped {
                return if self.canvas_text.has_open_word() { self.send_canvas_text_raw(layer_ui::TextAction::FinishMarked, now_ns) } else { UiEventOutcome::default() };
            }
            let ime_reset = ime.reset_seq.map(|_| self.last_owner_reset);
            return self.send_canvas_text_raw(layer_ui::TextAction::Write { write: ime_write(ime, ime_reset) }, now_ns);
        }
        if !self.text_input_active() || ime.reset_seq.is_some_and(|seq| seq != self.ime_reset_seq) { return UiEventOutcome::default(); }
        let Some(owner) = self.focused_input_owner() else { return UiEventOutcome::default(); };
        let win = self.dispatch_focused_input(&owner, ComponentInput::Ime(ime), now_ns);
        self.assemble_outcomes([(None, win)], now_ns)
    }
    pub fn ime_event(&mut self, ime: &ImeEvent, now_ns: u64) -> UiEventOutcome {
        let out = self.ime_event_raw(ime, now_ns);
        self.finalize_batch(out, BatchEndCause::Other)
    }
    fn build_live_semantics(&self, transform_offset: impl Fn(ctk_scene::TransformId) -> Option<[f32; 2]> + Copy) -> ctk::component::SemanticLayout<ComponentKey> {
        let (tree, root) = a11y::new_tree_builder(&self.state);
        let mut semantics = self.components.build_semantic_layout_with(&CapyCtx::a11y_read(&self.state), tree, root, transform_offset);
        semantics.project_scroll_bounds_in_place(
            |transform| {
                let (key, binding) = self.state.layout.scroll_bindings.iter().find(|(_, b)| b.transform_id == transform)?;
                let live = self.state.live_scroll_offset(*key)?;
                (live != binding.built_offset_y).then_some(live)
            },
            |tx| transform_offset(tx).or_else(|| self.components.last_transform_offset(tx)),
        );
        semantics
    }
    fn capture_layout_semantics(&mut self, transforms: &ctk_scene::TransformTree) {
        if !self.components.accessibility_active() { return; }
        let semantics = self.build_live_semantics(|tx| transforms.get(tx).map(|n| n.translation));
        let focus = self.components.focused_node().unwrap_or(a11y::DRAWING_CANVAS_NODE_ID);
        let menu_a11y = a11y::popups::POPUP_A11Y_IDS
            .menu_tree(&self.state.popups, focus, a11y::popups::popup_item_author_id)
            .map(Arc::new);
        let layout = Arc::make_mut(&mut self.state.layout);
        layout.semantics = Some(Arc::new(semantics));
        layout.menu_a11y = menu_a11y;
    }
    pub fn native_popup_a11y(&self) -> Option<TreeUpdate> {
        let focus = self.components.focused_node().unwrap_or(a11y::DRAWING_CANVAS_NODE_ID);
        a11y::popups::POPUP_A11Y_IDS.tooltip_tree(&self.state.popups, focus)
    }
    pub fn build_frame_a11y(&self, popup: Option<&TreeUpdate>) -> TreeUpdate {
        let (mut update, menu_a11y) = if let Some(layout) = self.presented_layout() && let Some(semantics) = &layout.semantics {
            let mut update = semantics.update.clone();
            if layout.sampled_scroll_offsets.is_some() || layout.sampled_transform_offsets.is_some() {
                let scroll_offsets = layout.sampled_scroll_offsets.as_deref();
                semantics.project_bounds(
                    &mut update,
                    |transform| {
                        let offsets = scroll_offsets?;
                        let key = layout.scroll_bindings.iter().find_map(|(key, binding)| (binding.transform_id == transform).then_some(key))?;
                        offsets.iter().find_map(|s| (s.key == *key).then_some(s.offset_y))
                    },
                    |transform| layout.hits.transform_offset(transform),
                );
            }
            if let Some(focus) = self.components.focused_node() && update.nodes.iter().any(|(id, _)| *id == focus) {
                update.focus = focus;
            }
            (update, layout.menu_a11y.clone())
        } else {
            let update = self.build_live_semantics(|tx| self.state.layout.hits.transform_offset(tx)).update;
            let focus = self.components.focused_node().unwrap_or(a11y::DRAWING_CANVAS_NODE_ID);
            let menu = a11y::popups::POPUP_A11Y_IDS.menu_tree(&self.state.popups, focus, a11y::popups::popup_item_author_id).map(Arc::new);
            (update, menu)
        };
        if self.is_gallery_settled() {
            ctk::a11y::hide_beneath(&mut update, layer_ui_kit::components::gallery::gallery_root_node_id());
        }
        if crate::overlays::shows_page(&self.state) { ctk::a11y::hide_beneath(&mut update, layer_ui_kit::components::header::ids::page_dialog_node(0)); }
        if let Some(menu) = menu_a11y.as_deref() { a11y::popups::POPUP_A11Y_IDS.attach(&mut update, menu); }
        if let Some(popup) = popup { a11y::popups::POPUP_A11Y_IDS.attach(&mut update, popup); }
        update
    }
    pub fn build_accessibility_tree(&self) -> TreeUpdate {
        self.build_frame_a11y(self.native_popup_a11y().as_ref())
    }
    pub fn apply_accessibility_action(&mut self, req: ActionRequest, now_ns: u64) -> UiEventOutcome {
        let opener_mount = self.state.popups.opener().map(|(m, _)| m);
        let focused = self.components.focused_node();
        let focus_hit = self.components.focus().hit_of(req.target_node).map(|hit| (req.target_node, hit));
        let presented = self.inputs.presented().is_some();
        let layout = self.presented_input_layout();
        let popup_owner = a11y::popups::POPUP_A11Y_IDS.contains_node(&self.state.popups, req.target_node).then_some(ComponentKey::Popups);
        let action_surface = if popup_owner.is_some() {
            self.state.popup_opener_surface
        } else {
            focus_hit.and_then(|(_, hit)| layout.hits.surface_of(&hit))
        };
        let ctx_layout = layout.clone();
        let win = dispatch_accessibility_action(
            &mut self.components, &mut self.state, &req, presented.then(|| layout.semantics.as_deref()).flatten(), popup_owner, &self.scroll_offsets,
            |s, offsets| CapyEventCtx { focus_hit, ..CapyEventCtx::with_layout(s, ctx_layout, offsets, focused, now_ns) },
        );
        self.record_popup_rename_invoker(opener_mount, &win);
        self.finish_outcome_from_surface(win, now_ns, action_surface)
    }
    pub fn scroll_event_for_scene(&mut self, scroll: ScrollInput, scene_seq: u64, captured: Option<&[ctk::PresentedScroll]>) -> UiEventOutcome {
        self.scroll_event_for_sample(scroll, (scene_seq, captured, None))
    }
    pub fn scroll_event_for_sample(&mut self, scroll: ScrollInput, (scene_seq, captured, transforms): PresentedScene<'_>) -> UiEventOutcome {
        let now_ns = scroll.now_ns;
        let revealed = self.state.shell.observe_wheel(now_ns);
        let seq = if scene_seq != 0 { scene_seq } else { self.inputs.presented_seq() };
        let Some(layout) = self.input_layout_at((seq, captured, transforms)) else {
            return self.finalize_batch(UiEventOutcome { needs_rebuild: revealed, ..UiEventOutcome::default() }, BatchEndCause::Other);
        };
        let focused = self.components.focused_node();
        let win = ctk::dispatch_wheel(&mut self.components, &mut self.state, &layout.hits, &scroll, &self.scroll_offsets,
            |s, offsets| CapyEventCtx::with_layout(s, layout.clone(), offsets, focused, now_ns));
        let mut out = self.finish_outcome(win, now_ns);
        out.needs_rebuild |= revealed;
        out
    }
    fn schedule_bar_reveal(&mut self, slot: layer_ui::CanvasBarSlot, next: &UiSnapshot, now_ns: u64) {
        let previous = self.state.snapshot.as_ref().and_then(|s| s.bar_presentation(slot));
        let current = next.bar_presentation(slot);
        if current == previous {
            return;
        }
        let timer_key = match slot {
            layer_ui::CanvasBarSlot::Command => ctk::hash_key("canvas-bar-reveal"),
            layer_ui::CanvasBarSlot::Settings => ctk::hash_key("settings-bar-reveal"),
        };
        self.components.schedule(
            timer_key,
            current
                .filter(|p| p.suppressed && p.hold.is_multiple_of(2))
                .map(|p| {
                    (
                        now_ns.saturating_add(u64::from(layer_ui::CANVAS_BAR_REAPPEAR_MS) * 1_000_000),
                        ctk::Update::intent(AppIntent::from(UiAction::RevealCanvasBar {
                            context: p.context,
                            hold: p.hold,
                        })),
                    )
                }),
        );
    }

    fn sync_brush_loading_notice(&mut self, snap: &UiSnapshot, due: bool, now_ns: u64) -> bool {
        sync_brush_loading_notice_in(&mut self.state, &mut self.components, snap, due, now_ns)
    }

    pub fn bind_command_dispatch_seq(&mut self, cmd: &SessionCommand, seq: u64) {
        if let Some(OpEditEvent::Down(id)) = classify_cmd_edit(cmd) {
            self.state.running_edits.bind_dispatch_seq(id, seq);
        }
        if let SessionCommand::Ui { action, .. } = cmd {
            self.bind_gallery_dispatch_seq(action, seq);
        }
    }

    pub fn update_snapshot(&mut self, next: Arc<UiSnapshot>, now_ns: u64) -> UiEventOutcome {
        self.state.running_job = next.progress.clone();
        self.state.running_save = next.save_progress.clone();
        let out = self.present_snapshot_raw(next, false, false, now_ns);
        self.finalize_batch(out, BatchEndCause::Other)
    }

    fn present_snapshot_raw(&mut self, mut next: Arc<UiSnapshot>, job_due: bool, save_due: bool, now_ns: u64) -> UiEventOutcome {
        let mut result = UiEventOutcome::default();
        self.canvas_text.sync(&next);
        let reading_scale = self.state.last_scale.max(0.5);
        match self.state.reading.sync(&next, reading_scale) {
            crate::reading_popover::ReadingSync::FocusField => {
                self.set_focused_a11y_node_keyboard(Some(a11y::reading_input_node_id()));
                let _ = self.ime_state();
            }
            crate::reading_popover::ReadingSync::Closed => {
                if self.components.focused_node().is_some_and(crate::reading_popover::is_reading_node) {
                    self.set_focused_a11y_node_keyboard(Some(a11y::DRAWING_CANVAS_NODE_ID));
                }
                let _ = self.ime_state();
            }
            crate::reading_popover::ReadingSync::Keep => {}
        }
        let pointer = self.state.retained_hover().map(|(at, ..)| at);
        match crate::set_list::sync(&mut self.state.set_list, &next, pointer) {
            Some(true) if self.components.focus().primary_input() == ctk::PrimaryInput::Mouse => self.move_focus(crate::set_list::search_node()),
            Some(false) => self.leave_set_list(),
            _ => {}
        }
        let asks = crate::dialogs::OpenDialog::of(&next).is_some() || pending_close_confirm(&next.host.requests).is_some();
        let running = self.state.running_job.clone();
        let wake = self.state.job_notice.step(0, running.clone(), |job| job, running.is_some() || !asks, job_due, now_ns);
        self.components.schedule(job_timer(), wake.map(|at| (at, ctk::Update::intent(AppIntent::JobNoticeDue))));
        let save = self.state.running_save.clone();
        let save_wake = self.state.save_notice.step(next.document.document_file.drawing, save.clone(), |job| job, save.is_some() || !asks, save_due, now_ns);
        self.components.schedule(save_timer(), save_wake.map(|at| (at, ctk::Update::intent(AppIntent::SaveNoticeDue))));
        let shown = self.state.job_notice.shown();
        if next.progress != shown { Arc::make_mut(&mut next).progress = shown; }
        ctk::style::text_measure::shared_resident_fonts().set_locale(next.settings.localization.language().tag());
        let session_notice = next.host.notice.as_ref().filter(|notice| notice.id != 0);
        let due = self.state.notice.show(
            session_notice.map(|notice| notice.id),
            session_notice.map_or(0, layer_ui::Notice::timeout_ns),
            layer_ui::NOTICE_TIMEOUT_NS,
            now_ns,
        );
        self.components.schedule(notice_timer(), due.map(|at| (at, ctk::Update::intent(AppIntent::NoticeDue))));
        if session_notice.is_none() {
            let loc = &next.settings.localization;
            let save_notice = next.progress.is_none().then(|| self.state.save_notice.shown()).flatten().map(|job| layer_ui::Notice {
                id: 0,
                name: loc.text(layer_ui::MessageId::OBJECTS_NOTICE_NAME).to_string(),
                text: job.title.to_string(),
                actions: job.cancellable.then(|| layer_ui::NoticeAction { id: layer_ui::NoticeActionId::Cancel, label: loc.text(layer_ui::MessageId::COMMON_CANCEL).to_string(), enabled: true, accent: false, reason: None }).into_iter().collect(),
            });
            if next.host.notice != save_notice { Arc::make_mut(&mut Arc::make_mut(&mut next).host).notice = save_notice; }
        }
        for slot in layer_ui::CanvasBarSlot::ALL {
            self.schedule_bar_reveal(slot, &next, now_ns);
        }
        let workspace_changed = self.state.snapshot.as_ref().is_some_and(|prev| prev.layout.workspace_id != next.layout.workspace_id);
        let toolbar_context_changed = self.state.snapshot.as_ref().is_some_and(|prev| prev.brush.toolbar_context != next.brush.toolbar_context);
        let modal_opened = (crate::overlays::modal_open(&next)
            && !self.state.snapshot.as_deref().is_some_and(crate::overlays::modal_open))
            || (next.command_search.is_some()
                && !self.state.snapshot.as_deref().is_some_and(|s| s.command_search.is_some()));
        let active_bar_ctx = |snap: &UiSnapshot, slot: layer_ui::CanvasBarSlot| {
            snap.bar_view(slot)
                .filter(|b| b.mode.is_keep_clear() || !snap.bar_presentation(slot).is_some_and(|p| p.suppressed))
                .map(|b| b.context)
        };
        let popover_slot = self.state.snapshot.as_deref()
            .map_or(layer_ui::CanvasBarSlot::Settings, |snap| self.state.panels.active_bar_drawer_slot(snap));
        let bar_tap_changed = self.state.snapshot.as_deref().is_some_and(|s| {
            s.controls.settings_bar_tap_owner != next.controls.settings_bar_tap_owner
                || active_bar_ctx(s, layer_ui::CanvasBarSlot::Settings).is_some() != active_bar_ctx(&next, layer_ui::CanvasBarSlot::Settings).is_some()
                || active_bar_ctx(s, layer_ui::CanvasBarSlot::Command) != active_bar_ctx(&next, layer_ui::CanvasBarSlot::Command)
        });
        let brush_preset_changed = self.state.snapshot.as_deref().is_some_and(|s| {
            s.brush_settings.as_ref().map(|v| (v.page, v.available, v.preset)) != next.brush_settings.as_ref().map(|v| (v.page, v.available, v.preset))
        });
        let doc_changed = self.state.snapshot.as_deref().is_some_and(|s| s.document.document_file.epoch != next.document.document_file.epoch);
        let settings_bar_ctx_changed = self.state.snapshot.as_deref().map(|s| active_bar_ctx(s, popover_slot)) != Some(active_bar_ctx(&next, popover_slot));
        let carries_tile = self.state.bubbles.interaction.is_pulling() || self.state.workspace.dragged_tile().is_some();
        self.components.clear_double_click_if(|owner| workspace_changed
            || (bar_tap_changed && matches!(owner, ComponentKey::Panel(slot, Panel::ToolSettings) if slot.is_settings_bar()))
            || (toolbar_context_changed && matches!(owner, ComponentKey::PhoneSliders | ComponentKey::BrushSettings))
            || (brush_preset_changed && matches!(owner, ComponentKey::BrushSettings))
            || (doc_changed && matches!(owner, ComponentKey::Panel(_, Panel::Layers | Panel::Color | Panel::Proof | Panel::Properties | Panel::Adjustments | Panel::Navigator | Panel::Palettes))));
        let mut toolbar_changed = false;
        let ended_presses: Vec<_> = self.state.running_edits.drain_where(|e| {
            e.started
                && e.dispatch_seq.is_some_and(|seq| next.controls.active_contacts_seq >= seq)
                && !next.controls.active_contacts.contains(&e.id)
        }).into_iter().map(|e| e.press).collect();
        if !ended_presses.is_empty() {
            toolbar_changed |= self.cancel_invalidated_presses(ended_presses, now_ns, &mut result);
        }
        if self.components.has_capture() {
            let has_mounted = self.components.has_mounted_contact();
            let cancel_workspace = workspace_changed && (has_mounted
                || !self.components.matching_captured_presses(|owner, mount| {
                    matches!(owner, ComponentKey::PhoneSliders | ComponentKey::Workspace | ComponentKey::Group(..) | ComponentKey::Drawer(..))
                        || mount.is_some_and(|m| self.state.panels.has_toolbar_contact(m))
                }).is_empty());
            if cancel_workspace {
                let mut canceled = WindowOutcome::default();
                let focused = self.components.focused_node();
                ctk::cancel_active_capture(&mut self.components, &mut self.state, now_ns, &mut canceled,
                    |state| CapyEventCtx::new(state, &[], focused, now_ns));
                toolbar_changed |= canceled.needs_rebuild;
                self.merge_outcome(canceled, now_ns, None, &mut result);
                self.inputs.release();
            } else {
                let mut canceled = WindowOutcome::default();
                let focused = self.components.focused_node();
                let cancelled_any = ctk::cancel_matching_captures(
                    &mut self.components, &mut self.state, now_ns,
                    |state, owner, mount| {
                        let cancel_toolbar = toolbar_context_changed && (
                            matches!(owner, ComponentKey::PhoneSliders)
                            || mount.is_some_and(|m| state.panels.has_toolbar_contact(m))
                            || (matches!(owner, ComponentKey::BrushSettings) && state.brush_settings.has_brush_contact())
                        );
                        let cancel_bar = settings_bar_ctx_changed
                            && matches!(owner, ComponentKey::Panel(slot, Panel::ToolSettings) if slot.is_settings_bar());
                        let cancel_revoked = !carries_tile && matches!(owner, ComponentKey::Panel(slot, panel)
                            if crate::panel_ctx::panel_control_surface(*slot, *panel, popover_slot)
                                .is_some_and(|surface| state.snapshot.as_deref().is_some_and(|s| s.controls.surface_revocation(surface) != next.controls.surface_revocation(surface))));
                        cancel_toolbar || cancel_bar || cancel_revoked
                    },
                    &mut canceled,
                    |state| CapyEventCtx::new(state, &[], focused, now_ns),
                );
                if cancelled_any {
                    toolbar_changed |= canceled.needs_rebuild;
                    self.merge_outcome(canceled, now_ns, None, &mut result);
                    self.inputs.retain_captures(|press| self.components.has_press_capture(press));
                }
            }
        }
        if workspace_changed || toolbar_context_changed {
            toolbar_changed |= self.state.panels.invalidate_brush_context();
        } else if modal_opened {
            toolbar_changed |= self.state.panels.dismiss_all_toolbar_previews();
        }
        if self.pending_layer_context.is_some()
            && self.state.snapshot.as_deref().and_then(crate::popup::active_document_id_str) != crate::popup::active_document_id_str(&next)
        { self.pending_layer_context = None; }
        let next_qm_spring = next
            .customization
            .quick_menu
            .as_ref()
            .and_then(|qm| {
                let menu = qm.quick_menu.as_ref()?.menu;
                let active = qm.columns.first().and_then(|c| c.first()).copied()?;
                let hovered = next.customization.quick_menu_drag.as_ref()?.hovered_tab?;
                (hovered != active).then_some((menu, hovered))
            });
        if self.state.quick_menu_spring_tab != next_qm_spring {
            self.state.quick_menu_spring_tab = next_qm_spring;
            let top_left = self.state.layout.quick_menu_top_left();
            self.components.schedule(
                quick_menu_spring_timer(),
                next_qm_spring.map(|(menu, panel)| {
                    (
                        now_ns.saturating_add(ctk::SPRING_LOAD_NS),
                        ctk::Update::intent(AppIntent::from(UiAction::QuickMenu {
                            action: layer_ui::QuickMenuAction::SelectTab { menu, panel, top_left },
                        }))
                        .with_rebuild(),
                    )
                }),
            );
        }
        let mut stale_menu_out = WindowOutcome::default();
        let mut changed = scene::update_snapshot(&mut self.state, &mut self.components, next.clone(), now_ns, &mut stale_menu_out) | toolbar_changed;
        if !stale_menu_out.ops.is_empty() || stale_menu_out.needs_rebuild || stale_menu_out.popup_changed || stale_menu_out.a11y_changed {
            self.inputs.retain_captures(|press| self.components.has_press_capture(press));
            self.merge_outcome(stale_menu_out, now_ns, None, &mut result);
        }
        changed |= self.sync_brush_loading_notice(&next, false, now_ns);
        let invalidated_presses = self.state.phone.take_invalidated_presses();
        changed |= self.cancel_invalidated_presses(invalidated_presses, now_ns, &mut result);
        sync_phone_timers(&mut self.components, &self.state);
        if let Some(pending) = self.pending_layer_context.as_ref() {
            let live = next.document.document_file.epoch == pending.target.document_epoch
                && self.components.mounts().is_live(pending.mount);
            if !live {
                self.pending_layer_context = None;
            } else {
                let receipt = crate::popup::layer_context_menu(&next, pending.request, pending.target);
                if receipt.is_some() || next.acked_action_seq >= pending.request {
                    let pending = self.pending_layer_context.take().unwrap();
                    if let Some(receipt) = receipt {
                        let mut model = receipt.clone();
                        if !pending.overflow.is_empty() { model.sections.insert(0, pending.overflow); }
                        let mut menu_out = WindowOutcome::default();
                        let menu = MenuSource::Frozen(AppPopupKey::LayerContext { request: pending.request, target: pending.target, button: pending.button }, model.into());
                        let opened = open_menu(
                            &mut self.components, &mut self.state, menu, pending.anchor, now_ns, Some((pending.mount, pending.opener)), &mut menu_out,
                        );
                        self.inputs.retain_captures(|press| self.components.has_press_capture(press));
                        self.merge_outcome(menu_out, now_ns, pending.surface, &mut result);
                        if opened {
                            self.state.popup_opener_surface = pending.surface;
                            result.popup_changed = true;
                        }
                        changed |= opened;
                    }
                }
            }
        }
        result.needs_rebuild |= changed;
        result.a11y_changed |= changed;
        if result.needs_rebuild {
            self.full_rebuild_dirty = true;
            self.repaint = None;
        }
        result
    }
    pub fn dispatch_pointer(&mut self, event: PointerEvent) -> UiEventOutcome {
        self.dispatch_pointer_for_sample(event, 0, None, None)
    }
    pub fn dispatch_pointer_for_scene(&mut self, event: PointerEvent, scene_seq: u64, captured: Option<&[ctk::PresentedScroll]>) -> UiEventOutcome {
        self.dispatch_pointer_for_sample(event, scene_seq, captured, None)
    }
    pub fn dispatch_pointer_for_sample(
        &mut self,
        event: PointerEvent,
        scene_seq: u64,
        captured: Option<&[ctk::PresentedScroll]>,
        captured_transforms: Option<&[(ctk_scene::TransformId, [f32; 2])]>,
    ) -> UiEventOutcome {
        self.dispatch_pointer_routed(event, (scene_seq, captured, captured_transforms), ctk_scene::PopupPressState::NONE)
    }
    pub fn dispatch_pointer_routed(
        &mut self,
        event: PointerEvent,
        presented: PresentedScene<'_>,
        popup_state: ctk_scene::PopupPressState,
    ) -> UiEventOutcome {
        let (out, cause) = self.dispatch_pointer_routed_raw(event, presented, popup_state);
        self.finalize_batch(out, cause)
    }
    fn dispatch_pointer_routed_raw(
        &mut self,
        event: PointerEvent,
        (scene_seq, captured, captured_transforms): PresentedScene<'_>,
        popup_state: ctk_scene::PopupPressState,
    ) -> (UiEventOutcome, BatchEndCause) {
        let down = event.phase == PointerPhase::Down;
        let mut reversed_press = false;
        let snapped = if down && self.state.screen_switch.has_layout_motion() {
            let saved = (self.state.screen_switch, self.state.gallery_flight, self.state.gallery_flight_thumb.clone(), self.state.consumed_gallery_flight_serial, self.state.gallery_screen_last, self.state.gallery_last_ack, self.state.gallery_highest_flight, self.state.closing_document.clone(), self.state.snapshot.clone());
            let snapped = self.snap_screen_switch_and_rebuild(event.now_ns);
            if self.is_same_target_pointer_reversal(saved.0, &self.state.layout, event.pos) {
                (self.state.screen_switch, self.state.gallery_flight, self.state.gallery_flight_thumb, self.state.consumed_gallery_flight_serial, self.state.gallery_screen_last, self.state.gallery_last_ack, self.state.gallery_highest_flight, self.state.closing_document, self.state.snapshot) = saved;
                self.state.pending_full_redraw = true;
                reversed_press = true;
                None
            } else {
                snapped
            }
        } else {
            None
        };
        let chrome = self.state.window_chrome.chrome();
        let lead_inset = if chrome.rtl { chrome.insets.safe_area.right } else { chrome.insets.safe_area.left };
        let edge_back_event = event.with_phase(event.phase).with_policy(self.components.gesture_policy());
        match self.edge_back.pointer(&edge_back_event, self.gallery_edge_back_enabled(), chrome.rtl, lead_inset) {
            ctk::EdgeBackStep::Claimed => {
                let mut win = WindowOutcome { consumed: true, ..Default::default() };
                let node = self.components.focused_node();
                ctk::cancel_active_capture(&mut self.components, &mut self.state, event.now_ns, &mut win, |s| CapyEventCtx::new(s, &[], node, event.now_ns));
                self.inputs.release();
                self.active_contacts.clear();
                self.snapped_pointer_capture = false;
                let out = merge_snapped_outcome(snapped, self.assemble_outcomes([(None, win)], event.now_ns));
                return (out, BatchEndCause::Other);
            }
            ctk::EdgeBackStep::Dragging | ctk::EdgeBackStep::Cancelled => {
                let out = merge_snapped_outcome(snapped, UiEventOutcome { consumed: true, ..Default::default() });
                return (out, BatchEndCause::Other);
            }
            ctk::EdgeBackStep::Committed => {
                let (back, cause) = self.handle_back_gesture_raw(BackGesture::Committed, event.now_ns);
                return (merge_snapped_outcome(snapped, back), cause);
            }
            ctk::EdgeBackStep::Ignored | ctk::EdgeBackStep::Tracking => {}
        }
        let event_viewport = event.viewport;
        let active_press_before = if down {
            None
        } else {
            event.press_id().or_else(|| self.components.active_press(event.source))
        };
        let event = event.with_press_id(active_press_before);
        let had_capture = active_press_before.is_some_and(|press| self.components.has_press_capture(press));
        let mut use_current_layout = snapped.is_some() || reversed_press;
        let geometry_seq = if use_current_layout || (!down && self.snapped_pointer_capture) {
            0
        } else if scene_seq != 0 {
            scene_seq
        } else {
            self.inputs.presented_seq()
        };
        let Some(mut layout) = self.input_layout_at((geometry_seq, captured, captured_transforms)) else {
            let mut out = UiEventOutcome::default();
            if event.phase.ends_contact() {
                let moved = active_press_before.is_some_and(|press| self.components.press_moved(press));
                let palm_rollback = event.is_palm_rollback();
                if let Some(press) = active_press_before {
                    for entry in self.state.running_edits.drain_where(|e| e.press == press) {
                        if !entry.started {
                            continue;
                        }
                        let lost = !palm_rollback && (event.lifts_contact() || moved);
                        out.ops.push(AppOutputOp::Action(SessionCommand::ui(if lost {
                            layer_ui::ControlInput::lost(entry.id)
                        } else {
                            layer_ui::ControlInput::cancel(entry.id)
                        })));
                    }
                    let mut win = WindowOutcome::default();
                    let focused = self.components.focused_node();
                    ctk::cancel_press_capture(&mut self.components, &mut self.state, press, event.now_ns, &mut win, |s| {
                        CapyEventCtx::new(s, &[], focused, event.now_ns)
                    });
                    self.merge_outcome(win, event.now_ns, None, &mut out);
                    self.inputs.retain_captures(|p| self.components.has_press_capture(p));
                    if !self.components.has_capture() {
                        self.snapped_pointer_capture = false;
                    }
                }
                self.components.end_pointer_admission(event.source);
                self.active_contacts.retain(|(s, _)| *s != event.source);
                if out.needs_rebuild {
                    self.full_rebuild_dirty = true;
                    self.repaint = None;
                }
            }
            return (merge_snapped_outcome(snapped, out), BatchEndCause::Other);
        };
        if down
            && !use_current_layout
            && geometry_seq != 0
            && !self.state.screen_switch.has_layout_motion()
            && layout
                .hits
                .iter()
                .any(|(_, target)| self.components.mounts().key_of(target.mount) == Some(&ComponentKey::TransitionBackdrop))
        {
            use_current_layout = true;
            let Some(current) = self.input_layout_at((0, None, None)) else {
                return (snapped.unwrap_or_default(), BatchEndCause::Other);
            };
            layout = current;
        }
        let background_touch = self.components.is_background_touch(&event) || self.components.is_exclusive_secondary_touch(&event);
        let event_source = event.source;
        let origin = if down {
            if !background_touch {
                self.sync_popup_viewport(layout.usable_viewport);
            }
            None
        } else {
            active_press_before
                .and_then(|press| self.inputs.captured_for(press))
                .cloned()
        };
        let ctx_layout = layout.clone();
        let (now_ns, focused) = (event.now_ns, self.components.focused_node());
        let (press, action_surface) = if down {
            self.active_contacts.retain(|(s, _)| *s != event_source);
            let press = layout.hits.resolve_press(event.pos, &self.scroll_offsets, Some(event.source));
            if self.stale_popup_surface(press.surface()) {
                self.active_contacts.push((event_source, ActiveContact::Rejected));
                let out = merge_snapped_outcome(snapped, UiEventOutcome { consumed: true, ..Default::default() });
                return (out, BatchEndCause::Other);
            }
            let surface = press.surface();
            self.active_contacts.push((event_source, ActiveContact::Accepted(surface)));
            (press, surface)
        } else {
            let entry = self.active_contacts.iter().position(|(s, _)| *s == event_source).map(|pos| {
                if event.phase.ends_contact() {
                    self.active_contacts.swap_remove(pos).1
                } else {
                    self.active_contacts[pos].1
                }
            });
            match entry {
                Some(ActiveContact::Rejected) => {
                    let out = merge_snapped_outcome(snapped, UiEventOutcome { consumed: true, ..Default::default() });
                    return (out, BatchEndCause::Other);
                }
                Some(ActiveContact::Accepted(surface)) => {
                    (layout.hits.resolve_press(event.pos, &self.scroll_offsets, Some(event.source)), surface)
                }
                None => {
                    (layout.hits.resolve_press(event.pos, &self.scroll_offsets, Some(event.source)), None)
                }
            }
        };
        let waiting_down = event.waits_for_slop();
        let contact = (down && !background_touch && !waiting_down)
            .then(|| self.chrome_contact(&layout, &press, event_viewport))
            .flatten();
        let live_adjustment = down
            && event_source.is_primary()
            && press.hit().is_some_and(|(h, rect)| layout.parts.is_enabled_adjustment(h.target, Some((rect, event.pos, layout.snapshot.as_deref()))));
        let marked_pair = live_adjustment && (waiting_down || self.components.has_other_live_adjustment(event_source));
        let allow_dismiss = self.allows_surface_dismiss(&layout, &press) && !marked_pair;
        let lifted = event.lifts_contact();
        let press_id = if down { Some(event.press_or_alloc()) } else { active_press_before };
        let event = event.with_press_id(press_id);
        let mut win = dispatch_pointer_event(
            &mut self.components,
            press.with_surfaces(&layout.surfaces, allow_dismiss).with_popup_state(popup_state).with_live_adjustment(live_adjustment),
            &mut self.state,
            event,
            |s, sc| CapyEventCtx::with_contact(s, ctx_layout.clone(), origin.clone(), sc, focused, now_ns),
        );
        let intentional_cancel = self.components.take_intentional_cancel();
        if win.suppressed {
            return (snapped.unwrap_or_default(), BatchEndCause::Other);
        }
        if down && !background_touch && !waiting_down {
            self.pending_layer_context = None;
        }
        let scrollbar_changed = if background_touch || waiting_down { false } else { self.state.shell.observe_input_device(event_source) };
        win.needs_rebuild |= scrollbar_changed;
        if win.has_intents() { win.needs_rebuild = true; }
        if let Some(SessionCommand::Chrome { facts, .. }) = &contact {
            self.state.reports.popup_open = facts.popup_open;
        }
        let was_full_dirty = self.full_rebuild_dirty;
        let dismissed = std::mem::take(&mut win.surfaces_dismissed);
        let mut out = self.assemble_outcomes([(action_surface, win)], now_ns);
        if down && !background_touch && !waiting_down && event_source.is_primary() && out.consumed && self.typing_on_canvas() && self.canvas_text.has_open_word() {
            let had_composing = self.canvas_text.is_composing();
            self.canvas_text.send(&layer_ui::TextAction::FinishMarked, self.peek_action_seq());
            out.ops.insert(0, AppOutputOp::Action(SessionCommand::ui(UiAction::Text {
                action: layer_ui::TextAction::FinishMarked,
            })));
            out.ime_changed |= had_composing;
        }
        self.prepend_dismissed(dismissed, now_ns, &mut out);
        if down
            && let Some(press) = press_id
            && self.components.has_press_capture(press)
        {
            if use_current_layout {
                self.snapped_pointer_capture = true;
                self.inputs.capture_for(press, 0, layout.clone());
            } else {
                self.inputs.capture_for(press, geometry_seq, layout.clone());
            }
        }
        if out.needs_rebuild && !was_full_dirty && !out.ime_changed {
            let single_owner = (!down
                && had_capture
                && !scrollbar_changed
                && out.surfaces_dismissed.is_empty()
                && !self.state.pending_full_redraw
                && self.state.popups.top_menu().is_none()
                && self.state.popups.tooltip().is_none())
                .then(|| active_press_before.and_then(|press| self.components.captured_owner_of(press)))
                .flatten()
                .and_then(|owner| self.state.panels.slider_repaint_owner(owner));
            if let Some(owner) = single_owner {
                self.full_rebuild_dirty = false;
                self.repaint = Some(scene::RepaintScope::Owner(owner));
            }
        }
        if let Some(contact) = contact {
            out.ops.insert(0, AppOutputOp::Action(contact));
        }
        let cause = if let Some(press) = intentional_cancel {
            BatchEndCause::IntentionalCancel(press)
        } else if lifted {
            press_id.map_or(BatchEndCause::Other, BatchEndCause::PhysicalUp)
        } else {
            BatchEndCause::Other
        };
        (merge_snapped_outcome(snapped, out), cause)
    }

    fn editing_title_bar(&self) -> bool {
        self.state.snapshot.as_deref().is_some_and(|s| s.customization.header_editing)
    }
    pub(crate) fn popup_open(&self) -> bool {
        self.live_surfaces().iter().any(|entry| entry.preset.shields_below())
    }

    fn allows_surface_dismiss(
        &self,
        layout: &LayoutTree,
        press: &ctk::ResolvedPress<'_, LocalHit, ComponentKey>,
    ) -> bool {
        let is_notice = press.hit().is_some_and(|(h, _)| {
            layout.parts.with_overlay(h.target, |part| {
                matches!(part, crate::overlays::OverlayPart::NoticeAction { .. })
            }) == Some(true)
        });
        !is_notice
            && !layout
                .snapshot
                .as_deref()
                .or(self.state.snapshot.as_deref())
                .is_some_and(|snap| self.state.front_modal_open(snap))
    }

    fn live_chrome_hit<'a>(
        &self,
        layout: &LayoutTree,
        press: &'a ctk::ResolvedPress<'a, LocalHit, ComponentKey>,
    ) -> Option<&'a RoutedHit<LocalHit, ComponentKey>> {
        let (hit, _) = press.hit()?;
        if !self.components.target_is_live(&hit.target) {
            return None;
        }
        if layout.parts.with_overlay(hit.target, |part| matches!(part, crate::overlays::OverlayPart::NoticeAction { .. })) == Some(true) {
            return None;
        }
        Some(hit)
    }

    fn chrome_contact(
        &self,
        layout: &LayoutTree,
        press: &ctk::ResolvedPress<'_, LocalHit, ComponentKey>,
        viewport: [f32; 2],
    ) -> Option<SessionCommand> {
        self.live_chrome_hit(layout, press)?;
        self.chrome_change(layout, layer_ui::ChromeEvent::Contact, viewport)
            .map(|(event, facts, viewport)| SessionCommand::Chrome { event, facts, viewport })
    }

    fn chrome_change(&self, layout: &LayoutTree, event: layer_ui::ChromeEvent, viewport: [f32; 2]) -> Option<ChromeChange> {
        let snapshot = self.state.snapshot.as_deref().filter(|snap| !self.state.front_modal_open(snap))?;
        let (quick_menu, quick_menu_tabs) = match snapshot.customization.quick_menu.as_ref() {
            Some(open) => {
                let bounds = layout
                    .drawers
                    .iter()
                    .find(|shown| shown.anchor == open.anchor)
                    .map(|shown| shown.outline().0);
                let tabs = open
                    .quick_menu
                    .as_ref()
                    .map(|qm| layout.quick_menu_tabs(qm.menu))
                    .unwrap_or_default();
                (bounds, tabs)
            }
            None => (None, Vec::new()),
        };
        let settings_bar_popover = layout.settings_bar_popover.map(layer_ui_kit::rect_to_bounds);
        let facts = layer_ui::ChromeFacts {
            popup_open: self.popup_open(),
            quick_menu,
            quick_menu_tabs,
            settings_bar_popover,
            ..Default::default()
        };
        Some((event, facts, viewport))
    }

    fn changed_session_facts(&mut self) -> Option<ChromeChange> {
        let popup_open = self.popup_open();
        let quick_menu_geometry = self.state.snapshot.as_deref()
            .and_then(|s| s.customization.quick_menu.as_ref())
            .and_then(|open| {
                let bounds = self.state.layout.drawers.iter().find(|shown| shown.anchor == open.anchor)?.outline().0;
                let qm = open.quick_menu.as_ref()?;
                let active = open.columns.first().and_then(|c| c.first()).copied()?;
                let tabs = self.state.layout.quick_menu_tabs(qm.menu);
                Some((qm.menu, active, bounds, tabs))
            });
        let settings_bar_popover = self.state.layout.settings_bar_popover.map(layer_ui_kit::rect_to_bounds);
        if self.state.reports.popup_open == popup_open
            && self.state.reports.quick_menu_geometry == quick_menu_geometry
            && self.state.reports.settings_bar_popover == settings_bar_popover
        {
            return None;
        }
        let change = self.chrome_change(&self.state.layout, layer_ui::ChromeEvent::Refresh, self.state.layout.viewport)?;
        self.state.reports.popup_open = popup_open;
        self.state.reports.quick_menu_geometry = quick_menu_geometry;
        self.state.reports.settings_bar_popover = settings_bar_popover;
        Some(change)
    }

    fn empty_batch(&mut self) -> UiEventOutcome { self.finalize_batch(UiEventOutcome::default(), BatchEndCause::Other) }
    fn finalize_batch(&mut self, mut out: UiEventOutcome, cause: BatchEndCause) -> UiEventOutcome {
        self.check_running_edits(&mut out.ops, cause);
        out
    }

    pub(crate) fn cancel_invalidated_presses(
        &mut self,
        presses: Vec<ctk::PressId>,
        now_ns: u64,
        result: &mut UiEventOutcome,
    ) -> bool {
        let mut changed = false;
        for press in presses {
            if self.components.has_press_capture(press) {
                let mut canceled = WindowOutcome::default();
                let focused = self.components.focused_node();
                ctk::cancel_press_capture(&mut self.components, &mut self.state, press, now_ns, &mut canceled, |s| CapyEventCtx::new(s, &[], focused, now_ns));
                changed |= canceled.needs_rebuild;
                self.merge_outcome(canceled, now_ns, None, result);
            }
        }
        self.inputs.retain_captures(|press| self.components.has_press_capture(press));
        changed
    }

    fn check_running_edits(&mut self, ops: &mut Vec<AppOutputOp>, cause: BatchEndCause) {
        let is_intentional = |press: ctk::PressId| matches!(cause, BatchEndCause::IntentionalCancel(p) if p == press);
        let mut i = 0;
        while i < ops.len() {
            match classify_op_edit(&ops[i]) {
                Some(OpEditEvent::Down(id)) => { self.state.running_edits.mark_started(id); i += 1; }
                Some(OpEditEvent::End(id)) => { self.state.running_edits.remove_id(id); i += 1; }
                Some(OpEditEvent::Cancel(id)) => {
                    if let Some(entry) = self.state.running_edits.get_by_id(id) {
                        if !entry.started {
                            self.state.running_edits.remove_id(id);
                            ops.remove(i);
                            continue;
                        }
                        let is_own_up = matches!(cause, BatchEndCause::PhysicalUp(p) if p == entry.press);
                        if cause != BatchEndCause::EscapeOrBack && !is_own_up && !is_intentional(entry.press) && !self.components.has_press_capture(entry.press) && self.components.press_moved(entry.press) {
                            ops.remove(i);
                            continue;
                        }
                        self.state.running_edits.remove_id(id);
                    }
                    i += 1;
                }
                Some(OpEditEvent::Move(_)) | None => { i += 1; }
            }
        }
        let mut front_insert = 0;
        for entry in self.state.running_edits.drain_where(|e| !self.components.has_press_capture(e.press) || is_intentional(e.press)) {
            if !entry.started { continue; }
            let is_own_up = matches!(cause, BatchEndCause::PhysicalUp(p) if p == entry.press);
            let lost = cause != BatchEndCause::EscapeOrBack && !is_intentional(entry.press) && (is_own_up || self.components.press_moved(entry.press));
            let end = AppOutputOp::Action(SessionCommand::ui(if lost { layer_ui::ControlInput::lost(entry.id) } else { layer_ui::ControlInput::cancel(entry.id) }));
            match ops.iter().rposition(|op| op_mentions_contact(op, entry.id)) {
                Some(pos) => ops.insert(pos + 1, end),
                None => { ops.insert(front_insert, end); front_insert += 1; }
            }
        }
        self.components.prune_press_motion();
    }

    fn finish_outcome(&mut self, win: WindowOutcome<AppIntent>, now_ns: u64) -> UiEventOutcome {
        self.finish_outcome_from_surface(win, now_ns, None)
    }

    fn finish_outcome_from_surface(&mut self, win: WindowOutcome<AppIntent>, now_ns: u64, surface: Option<ctk_scene::SurfaceId>) -> UiEventOutcome {
        self.finish_outcomes([(surface, win)], now_ns)
    }

    fn assemble_outcomes(
        &mut self,
        items: impl IntoIterator<Item = (Option<ctk_scene::SurfaceId>, WindowOutcome<AppIntent>)>,
        now_ns: u64,
    ) -> UiEventOutcome {
        let mut out = self.settle_outcomes(items, now_ns);
        if let Some((event, facts, viewport)) = self.changed_session_facts() {
            out.ops.push(AppOutputOp::Action(SessionCommand::Chrome { event, facts, viewport }));
        }
        out
    }

    fn finish_outcomes(
        &mut self,
        items: impl IntoIterator<Item = (Option<ctk_scene::SurfaceId>, WindowOutcome<AppIntent>)>,
        now_ns: u64,
    ) -> UiEventOutcome {
        let out = self.assemble_outcomes(items, now_ns);
        self.finalize_batch(out, BatchEndCause::Other)
    }

    fn settle_outcome(&mut self, win: WindowOutcome<AppIntent>, now_ns: u64, surface: Option<ctk_scene::SurfaceId>) -> UiEventOutcome {
        self.settle_outcomes([(surface, win)], now_ns)
    }

    fn settle_outcomes(
        &mut self,
        items: impl IntoIterator<Item = (Option<ctk_scene::SurfaceId>, WindowOutcome<AppIntent>)>,
        now_ns: u64,
    ) -> UiEventOutcome {
        let mut head = WindowOutcome::default();
        head.needs_rebuild |= self.state.shell.sync_scroll_hover(&self.state.layout.scroll_bindings, now_ns);
        let reduced = self.state.motion.reduced_motion();
        if let Some(h) = self.state.phone.menu_swipe_handoff() { crate::scene::handoff_phone_menu_swipe(&mut self.components, Some(h)); }
        head.needs_rebuild |= self.state.phone.sync_slider_keyboard_focus(self.components.focused_node(), now_ns, reduced);
        self.reconcile_closed_menu(&mut head);
        self.inputs.retain_captures(|press| self.components.has_press_capture(press));
        if !self.components.has_capture() {
            self.snapped_pointer_capture = false;
        }
        if self.state.popups.top_menu().is_none() {
            self.state.popup_opener_surface = None;
        }
        let mut out = UiEventOutcome::default();
        for (surface, win) in items {
            self.merge_outcome(win, now_ns, surface, &mut out);
        }
        self.merge_outcome(head, now_ns, None, &mut out);
        sync_phone_timers(&mut self.components, &self.state);
        if out.ime_changed {
            let text_active = self.text_input_active();
            if !text_active && self.components.focused_node() == Some(a11y::DRAWING_CANVAS_NODE_ID) {
                self.components.focus_mut().set_focused_takes_text(false);
            }
            self.sync_ime_composing();
        }
        if out.needs_rebuild {
            self.full_rebuild_dirty = true;
            self.repaint = None;
        }
        out
    }

    fn ack_floor(&self, out: &UiEventOutcome) -> u64 {
        let prior = out.ops.iter().filter(|op| matches!(op, AppOutputOp::Action(SessionCommand::Ui { .. } | SessionCommand::Proof(_)))).count() as u64;
        self.peek_action_seq() + prior
    }

    fn merge_outcome(&mut self, win: WindowOutcome<AppIntent>, now_ns: u64, surface: Option<ctk_scene::SurfaceId>, out: &mut UiEventOutcome) {
        let session_surface = surface.filter(|id| id.owner == ctk_scene::SurfaceOwner::Session);
        let ui = |action| AppOutputOp::Action(SessionCommand::Ui { action, surface: session_surface });
        out.merge_changes(&win);
        for op in win.ops {
            match op {
                UpdateOp::Effect(e) => out.ops.push(AppOutputOp::Effect(e)),
                UpdateOp::WindowCommand(c) => out.ops.push(AppOutputOp::WindowCommand(c)),
                UpdateOp::Focus(_) | UpdateOp::Blur(_) | UpdateOp::InitialTextFocus(_) => {}
                UpdateOp::Intent(intent) => match intent {
                    AppIntent::Session(crate::SessionCommand::Ui { action: UiAction::Phone { action: layer_ui::PhoneAction::Drawing { id, close } }, .. }) =>
                        out.ops.push(AppOutputOp::Action(if close { SessionCommand::CloseDrawingTab(id.to_string()) } else { SessionCommand::SelectDrawingTab(id.to_string()) })),
                    AppIntent::Session(crate::SessionCommand::Ui { action: UiAction::DrawingTabOrder { redo }, .. }) =>
                        out.ops.push(AppOutputOp::Action(SessionCommand::DrawingTabOrderHistory { redo })),
                    AppIntent::Session(crate::SessionCommand::Ui { action: a @ UiAction::Notice { id, .. }, .. }) => {
                        self.components.schedule(notice_timer(), self.state.notice.clear(id).map(|at| (at, ctk::Update::intent(AppIntent::NoticeDue))));
                        out.ops.push(ui(a));
                    }
                    AppIntent::Session(crate::SessionCommand::Ui { action: a @ UiAction::PaletteCommand { request, command: layer_ui::PaletteCommand::RenameColor { id } }, .. }) => {
                        if self.state.panels.arm_palette_name(request, id, self.ack_floor(out)) {
                            out.ops.push(ui(a));
                        }
                    }
                    AppIntent::Session(SessionCommand::Ui { action: UiAction::TextEdit { action }, .. }) => {
                        let edited = self.run_text_edit(action, now_ns);
                        out.merge_changes(&edited);
                        out.ops.extend(edited.ops);
                    }
                    AppIntent::Session(SessionCommand::Ui { action: UiAction::BrushSettings {
                        action: layer_ui::BrushSettingsAction::OpenPenDynamics { setting },
                    }, .. }) => {
                        if crate::brush_settings::open_pen_dynamics(&mut self.state, &setting) {
                            out.needs_rebuild = true;
                            out.a11y_changed = true;
                        }
                    }
                    AppIntent::Session(crate::SessionCommand::Ui { action: a, .. })
                        if matches!(a.unscoped(), UiAction::Layer { action: LayerAction::BeginRename { .. } | LayerAction::Rename { .. } | LayerAction::CancelRename }) =>
                    {
                        let target = if let UiAction::Layer { action: LayerAction::BeginRename { id } } = a.unscoped() { Some(*id) } else { None };
                        self.state.panels.arm_layer_rename(target, self.ack_floor(out));
                        out.ops.push(ui(a));
                    }
                    AppIntent::Session(SessionCommand::Ui { action: UiAction::Gallery {
                        action: action @ (layer_ui::gallery::GalleryAction::OpenDrawing { .. } | layer_ui::gallery::GalleryAction::OpenDrawingInNewTab { .. } | layer_ui::gallery::GalleryAction::ConfirmImportFile { .. }),
                    }, .. }) => {
                        let ack_floor = self.ack_floor(out);
                        if let layer_ui::gallery::GalleryAction::OpenDrawing { target } | layer_ui::gallery::GalleryAction::OpenDrawingInNewTab { target } | layer_ui::gallery::GalleryAction::ConfirmImportFile { target, .. } = &action {
                            let press_scale = self.state.snapshot.as_deref().and_then(|s| s.gallery.key_for(target).map(|k| {
                                self.components.press_scale_at(&crate::hit::ComponentKey::Gallery, ("gallery-item", layer_ui_kit::components::gallery::GalleryCardId::for_key(&s.gallery, k)), now_ns)
                            })).unwrap_or(1.0);
                            crate::gallery::begin_open(&mut self.state, target, ack_floor, now_ns, press_scale);
                        }
                        out.needs_rebuild = true;
                        out.ops.push(ui(UiAction::Gallery { action }));
                    }
                    AppIntent::ToggleBarDrawer { slot } => {
                        if let Some(snap) = self.state.snapshot.clone()
                            && let Some(bar) = snap.bar_view(slot).filter(|b| b.has_drawer())
                        {
                            if self.state.layout.resolved.as_ref().is_some_and(|r| r.phone.is_some()) {
                                let _ = self.state.panels.dismiss_transient(None);
                                out.ops.push(ui(UiAction::Phone {
                                    action: layer_ui::PhoneAction::SettingsBar {
                                        context: Some(bar.context),
                                        sheet: Some(snap.layout.phone.sheet_serial),
                                    },
                                }));
                                out.needs_rebuild = true;
                            } else if self.state.panels.toggle_bar_drawer(slot, &snap) {
                                out.needs_rebuild = true;
                            }
                        }
                    }
                    AppIntent::Session(crate::SessionCommand::Ui { action: UiAction::Control {
                        input: layer_ui::ControlInput::OpenEditor { source },
                    }, .. }) => {
                        if let Some((context, group)) = self.state.snapshot.as_deref().and_then(|s| s.controls.open_bar_editor(source))
                            && self.state.panels.open_command_bar_editor(context, group)
                        {
                            out.needs_rebuild = true;
                        }
                    }
                    AppIntent::Session(SessionCommand::Ui {
                        action: UiAction::Gallery { action: layer_ui::gallery::GalleryAction::OpenScreen },
                        ..
                    }) if self.state.snapshot.as_deref().is_some_and(|s| s.layout.gallery_available) => {
                        let ret = self.return_to_gallery_step(BackGesture::Committed, now_ns, self.ack_floor(out));
                        out.merge_changes(&ret);
                        out.ops.extend(ret.ops);
                    }
                    AppIntent::Session(SessionCommand::Ui { action, .. }) if matches!(action, UiAction::Invoke { .. }) => {
                        if let Some(edited) = self.try_dispatch_text_edit_command(&action, now_ns) {
                            out.merge_changes(&edited);
                            out.ops.extend(edited.ops);
                        } else {
                            out.ops.push(ui(action));
                        }
                    }
                    AppIntent::Session(mut command) => {
                        let dismiss_selection_list = matches!(
                            &command,
                            SessionCommand::Ui { action: UiAction::Control { input: layer_ui::ControlInput::Activate { source, action } }, .. }
                                if source.surface == layer_ui::ControlSurface::CanvasBar as u32
                                    && !matches!(action.unscoped(), UiAction::Customize { .. } | UiAction::Invoke { command: CommandId::SelectionOutline })
                        );
                        if matches!(command, SessionCommand::CancelRequest(_)) { self.state.job_notice.settle(); self.state.save_notice.settle(); }
                        if let SessionCommand::Ui { surface: target, .. } = &mut command && target.is_none() {
                            *target = session_surface;
                        }
                        out.ops.push(AppOutputOp::Action(command));
                        if dismiss_selection_list
                            && let Some(snap) = self.state.snapshot.clone()
                            && snap.bar_view(layer_ui::CanvasBarSlot::Command).is_some_and(|b| b.context.kind == layer_ui::CanvasBarKind::Selection)
                        {
                            if snap.active_phone_sheet == Some(layer_ui::PhoneSheetKind::Bar { slot: layer_ui::CanvasBarSlot::Command }) {
                                out.ops.push(ui(UiAction::Phone {
                                    action: layer_ui::PhoneAction::DismissSheet { sheet: Some(snap.layout.phone.sheet_serial) },
                                }));
                                out.needs_rebuild = true;
                            } else if let Some((generation, target)) = self.state.panels.bar_editor_target(&snap)
                                && target.slot() == layer_ui::CanvasBarSlot::Command
                            {
                                let dismissed = self.dismiss_transient_raw(Some(generation));
                                out.merge_changes(&dismissed);
                                out.ops.extend(dismissed.ops);
                            }
                        }
                    }
                    AppIntent::Copy { text, target } => {
                        out.ops.push(AppOutputOp::Effect(ctk::Effect::WriteClipboardText(text)));
                        self.state.copied = Some(target);
                        self.state.pending_full_redraw = true;
                        out.needs_rebuild = true;
                        out.a11y_changed = true;
                        self.components.schedule(copy_timer(), Some((now_ns.saturating_add(layer_ui::native_copy::COPY_CONFIRMATION_NS), ctk::Update::intent(AppIntent::CopyEnded))));
                    }
                    AppIntent::CopyEnded => {
                        self.state.copied = None;
                        self.state.pending_full_redraw = true;
                        out.needs_rebuild = true;
                        out.a11y_changed = true;
                    }
                    AppIntent::BrushLoadingDue => {
                        if let Some(snap) = self.state.snapshot.clone() && self.sync_brush_loading_notice(&snap, true, now_ns) {
                            out.needs_rebuild = true;
                            out.a11y_changed = true;
                        }
                    }
                    AppIntent::NoticeDue => {
                        match self.state.notice.due(self.state.retained_hover().map(|(at, ..)| at), now_ns) {
                            Some(ctk::TimedOutcome::Wait(until)) => {
                                self.components.schedule(notice_timer(), Some((until, ctk::Update::intent(AppIntent::NoticeDue))));
                            }
                            Some(ctk::TimedOutcome::Close(id)) => {
                                out.ops.push(ui(UiAction::Notice { id, accept: false, action: None }));
                            }
                            None => {}
                        }
                    }
                    due @ (AppIntent::JobNoticeDue | AppIntent::SaveNoticeDue) => {
                        let latest = self.state.closing_document.as_ref().map(|closing| closing.latest.clone()).or_else(|| self.state.snapshot.clone());
                        if let Some(snap) = latest {
                            let save_due = matches!(due, AppIntent::SaveNoticeDue);
                            let presented = self.present_snapshot_raw(snap, !save_due, save_due, now_ns);
                            out.merge_changes(&presented);
                            out.ops.extend(presented.ops);
                        }
                    }
                    AppIntent::OpenMenu { source, anchor, opener } => {
                        self.state.set_list.open_next_at(ctk::SearchListPlace { anchor, opener: opener.and_then(|(_, node)| node), surface });
                        let mut nested = WindowOutcome::default();
                        if self.open_menu_preserving_text_focus(source, anchor, now_ns, opener, &mut nested) {
                            self.state.popup_opener_surface = surface;
                            self.merge_outcome(nested, now_ns, surface, out);
                        }
                    }
                    AppIntent::OpenSetList { anchor, opener } => {
                        self.state.set_list.open_next_at(ctk::SearchListPlace { anchor, opener, surface });
                        out.ops.push(ui(UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::OpenSetList { purpose: layer_ui::SetListPurpose::ToolSet } }));
                    }
                    AppIntent::ShowTooltip { target, content, anchor } => {
                        let style = self.state.resolved_theme(None).tooltip_style(CapyClass, SurfaceTone::Opaque);
                        if self.state.shell.open_tooltip(target, content, anchor, &style, now_ns) {
                            out.popup_changed = true;
                            out.a11y_changed = true;
                        }
                    }
                    AppIntent::RequestLayerContextMenu { request, target, anchor, mount, opener, overflow, button } => {
                        self.pending_layer_context = Some(PendingLayerContext { request, target, anchor, mount, opener, overflow, button, surface });
                        out.ops.push(ui(UiAction::LayerContextMenu { request, target }));
                    }
                    AppIntent::MenuSwipeBack => {
                        let floor = self.ack_floor(out);
                        if let Some((route, menu)) = self.state.phone.send_menu_back(floor) {
                            out.ops.push(ui(UiAction::Phone { action: layer_ui::PhoneAction::MenuBack { route, menu: Some(menu) } }));
                        }
                    }
                },
            }
        }
    }

    pub fn build_scene(&mut self, vp: [f32; 2], sc: f32, dark: Option<bool>, now_ns: u64) -> BuiltScene {
        self.build_scene_with_theme(vp, sc, self.state.resolved_theme(dark), now_ns)
    }
    pub fn build_scene_with_theme(&mut self, vp: [f32; 2], sc: f32, theme: CapyTheme, now_ns: u64) -> BuiltScene {
        self.build_frame(vp, sc, theme, now_ns, None)
    }
    pub fn build_scene_with_inventory(
        &mut self, vp: [f32; 2], sc: f32, dark: Option<bool>, now_ns: u64,
    ) -> (BuiltScene, WorkspaceInventory) {
        let mut inventory = WorkspaceInventory::new(vp, sc, [0.0; 4]);
        let frame = self.build_frame(vp, sc, self.state.resolved_theme(dark), now_ns, Some(&mut inventory));
        (frame, inventory)
    }

    fn build_frame(&mut self, vp: [f32; 2], sc: f32, theme: CapyTheme, now_ns: u64, inventory: Option<&mut WorkspaceInventory>) -> BuiltScene {
        let insets = self.state.window_chrome.chrome().insets;
        let geometry_changed = self.state.layout.viewport != [0.0, 0.0]
            && (self.state.layout.viewport != vp || self.state.layout.insets != insets);
        let popup_visible = self.state.popups.root_menu().is_some() || self.state.popups.tooltip().is_some();
        if popup_visible || self.inputs.presented_seq() == 0 {
            self.sync_popup_viewport(usable_popup_rect(vp, insets));
        }
        let hovered = self.components.hovered().is_some();
        let repaint = if std::mem::take(&mut self.full_rebuild_dirty) { None } else { self.repaint.take() };
        let mut built = scene::build_scene_inner(&mut self.state, &mut self.components, &mut self.damage, vp, sc, theme, now_ns, inventory, repaint);
        if let Some(id) = self.state.notice.shown() {
            self.state.notice.set_frame(self.components.surface_bounds(("notice", id)).unwrap_or(Rect::ZERO));
        }
        if geometry_changed
            && self.components.focus().focused_entry().is_some_and(|e| e.takes_text)
            && let Some(upd) = self.reveal_focused_entry()
            && upd.rebuild
        {
            self.components.schedule(ctk::hash_key("reveal-focused-text"), Some((now_ns, upd)));
        }
        if hovered && self.components.hovered().is_none() && let Some(presented) = self.presented_layout() {
            let (pos, source, modifiers) = self.state.shell.retained_hover().map_or((None, None, KeyModifiers::default()), |(pos, source, modifiers)| (Some(pos), source, modifiers));
            let win = self.dispatch_hover(&presented, pos, source, modifiers, now_ns);
            let _ = self.settle_outcome(win, now_ns, None);
        }
        self.inputs.retain_captures(|press| self.components.has_press_capture(press));
        let mut ops: Vec<AppOutputOp> = built.actions.into_iter().map(|a| AppOutputOp::Action(SessionCommand::ui(a)))
            .chain(built.proof_actions.into_iter().map(|p| AppOutputOp::Action(SessionCommand::Proof(p))))
            .collect();
        self.check_running_edits(&mut ops, BatchEndCause::Other);
        let (mut actions, mut proof_actions) = (Vec::new(), Vec::new());
        for op in ops {
            match op {
                AppOutputOp::Action(SessionCommand::Ui { action, .. }) => actions.push(action),
                AppOutputOp::Action(SessionCommand::Proof(action)) => proof_actions.push(action),
                _ => {}
            }
        }
        built.actions = actions;
        built.proof_actions = proof_actions;
        self.sync_canvas_cursor();
        sync_phone_timers(&mut self.components, &self.state);
        self.capture_layout_semantics(&built.scene.transforms);
        built.chrome = self.changed_session_facts();
        built
    }

    #[cfg(test)] pub(crate) fn tab_look(&self, group: u32, panel: Panel) -> (bool, bool, bool) {
        let drag_pres = self.state.snapshot.as_deref().and_then(|snap| self.state.workspace.drag_presentation(snap));
        let pressed = self.components.pressed().is_some_and(|(_, hit)| matches!(self.state.layout.parts.workspace(*hit),
            Some(crate::workspace::WorkspacePart::PanelTab { group: g, panel: p, .. }) if g == group && p == panel));
        let active = self.state.snapshot.as_ref().is_some_and(|snap| snap.layout.workspace.layout.active_panel(panel) == Some(panel));
        (pressed, drag_pres.is_some() || self.state.workspace.tab_strip_dragging(group, drag_pres), active)
    }
    #[cfg(test)] pub(crate) fn dragged_tab(&self, group: u32) -> Option<Panel> {
        let drag_pres = self.state.snapshot.as_deref().and_then(|snap| self.state.workspace.drag_presentation(snap));
        self.state.workspace.dragged_tab(group, drag_pres).map(|(panel, _, _)| panel)
    }
    #[cfg(test)] pub(crate) fn popups_len(&self) -> usize {
        self.components.mounts().get(&ComponentKey::Popups).map_or(0, |mount| self.state.layout.parts.overlay_len(mount))
    }
    #[cfg(test)] pub(crate) fn mount_parts_ptr(&self, key: &ComponentKey) -> Option<usize> {
        self.components.mounts().get(key).and_then(|m| self.state.layout.parts.mount_parts_ptr(m))
    }
    #[cfg(test)] pub(crate) fn a11y_bindings_len(&self, key: &ComponentKey) -> usize {
        self.components.mounts().get(key).map_or(0, |m| self.state.layout.parts.a11y_len(m))
    }
    #[cfg(test)] pub(crate) fn submitted_inputs_len(&self) -> usize { self.inputs.submitted_count() }
    #[cfg(test)] pub(crate) fn surface_transform(&self, target: crate::property_nodes::PropertyTarget) -> ctk_scene::TransformId { self.state.allocator.id_for(target) }
    #[cfg(test)] pub(crate) fn focus_entries(&self) -> &[ctk::FocusEntry] { self.components.focus().entries() }
    #[cfg(test)] pub(crate) fn focus_visible(&self) -> bool { self.components.focus().focus_visible() }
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
    #[cfg(test)]
    pub(crate) fn screen_switch(&self) -> &ctk::ScreenSwitch {
        &self.state.screen_switch
    }
    #[cfg(test)]
    pub(crate) fn transition_hero_whole(&self) -> Option<u64> {
        self.state.gallery_flight.as_ref().and_then(|f| f.whole)
    }

    #[cfg(test)]
    pub(crate) fn gallery_key_cache_state(&self) -> Option<(usize, usize)> {
        match self.components.get(&ComponentKey::Gallery) {
            Some(crate::scene::CapyComponent::Gallery(g)) => g.key_cache_state(),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn gallery_item_rects_len(&self) -> usize {
        match self.components.get(&ComponentKey::Gallery) {
            Some(crate::scene::CapyComponent::Gallery(g)) => g.item_rects_len(),
            _ => 0,
        }
    }

}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BatchEndCause { Other, EscapeOrBack, PhysicalUp(ctk::PressId), IntentionalCancel(ctk::PressId) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpEditEvent { Down(layer_ui::ContactId), Move(layer_ui::ContactId), End(layer_ui::ContactId), Cancel(layer_ui::ContactId) }

fn phase_event(phase: ContactPhase, id: layer_ui::ContactId) -> OpEditEvent {
    match phase {
        ContactPhase::Down => OpEditEvent::Down(id),
        ContactPhase::Move => OpEditEvent::Move(id),
        ContactPhase::Up => OpEditEvent::End(id),
        ContactPhase::Cancel => OpEditEvent::Cancel(id),
    }
}

fn classify_op_edit(op: &AppOutputOp) -> Option<OpEditEvent> {
    let AppOutputOp::Action(cmd) = op else { return None };
    classify_cmd_edit(cmd)
}

fn classify_cmd_edit(cmd: &SessionCommand) -> Option<OpEditEvent> {
    match cmd {
        SessionCommand::Ui { action, .. } => match action {
            UiAction::Control { input } => match input {
                layer_ui::ControlInput::Down { id, .. } => Some(OpEditEvent::Down(*id)),
                layer_ui::ControlInput::Move { id, .. } => Some(OpEditEvent::Move(*id)),
                layer_ui::ControlInput::Up { id, .. } | layer_ui::ControlInput::Lost { id } => Some(OpEditEvent::End(*id)),
                layer_ui::ControlInput::Cancel { id } => Some(OpEditEvent::Cancel(*id)),
                layer_ui::ControlInput::DoubleTap { fallback: Some(fb), .. }
                | layer_ui::ControlInput::DoubleTapReset { fallback: Some(fb), .. } => match fb.as_ref() {
                    layer_ui::ControlInput::Up { id, .. } => Some(OpEditEvent::End(*id)),
                    layer_ui::ControlInput::Cancel { id } => Some(OpEditEvent::Cancel(*id)),
                    _ => None,
                },
                _ => None,
            },
            UiAction::ScopedColorContact { scope, phase, .. } => scope.contact().map(|id| phase_event(*phase, id)),
            UiAction::Bubble {
                action: layer_ui::BubbleAction::Ring { phase, contact: Some(id), .. }
                    | layer_ui::BubbleAction::Wheel { phase, contact: Some(id), .. }
                    | layer_ui::BubbleAction::Intensity { phase, contact: Some(id), .. },
            } => Some(phase_event(*phase, *id)),
            UiAction::Bubble { action: layer_ui::BubbleAction::AfterCancel { contact, .. } } => Some(OpEditEvent::Cancel(*contact)),
            UiAction::CurveEditor { target: layer_ui::CurveEditorTarget::Pressure { .. } | layer_ui::CurveEditorTarget::Tilt { .. }, action } => match action {
                layer_ui::CurveEditorAction::Contact { phase, contact: Some(id), .. } => Some(phase_event(*phase, *id)),
                layer_ui::CurveEditorAction::RemoveAt { contact: Some(id), .. } => Some(OpEditEvent::End(*id)),
                _ => None,
            },
            _ => None,
        },
        SessionCommand::Proof(ProofAction::Dial { phase, contact: Some(id), .. })
        | SessionCommand::Proof(ProofAction::Number { phase: Some(phase), contact: Some(id), .. }) => Some(phase_event(*phase, *id)),
        _ => None,
    }
}

fn op_mentions_contact(op: &AppOutputOp, target: layer_ui::ContactId) -> bool {
    matches!(classify_op_edit(op), Some(OpEditEvent::Down(id) | OpEditEvent::Move(id) | OpEditEvent::End(id) | OpEditEvent::Cancel(id)) if id == target)
}

fn popup_item_reaches_preferences(item: &ctk::PopupItemSpec<UiAction>) -> bool {
    item.action.as_ref().is_some_and(UiAction::opens_preferences)
        || item.submenu.iter().flatten().any(popup_item_reaches_preferences)
}

fn merge_snapped_outcome(snapped: Option<UiEventOutcome>, mut out: UiEventOutcome) -> UiEventOutcome {
    if let Some(mut snap_out) = snapped {
        snap_out.ops.extend(out.ops);
        out.ops = snap_out.ops;
        out.needs_rebuild = true;
        out.a11y_changed = true;
    }
    out
}

#[cfg(test)]
mod edge_back_tests {
    use super::*;
    use crate::tests::OutcomeActions;
    use layer_ui::gallery::{
        CloudState, FolderId, GalleryAction, GalleryDrawing, GalleryEntryId, GalleryItem,
        GalleryRef, GalleryRoute, GalleryView, ScreenMode,
    };

    const MS: u64 = 1_000_000;

    fn folder_host(route: GalleryRoute, select_mode: bool, rtl: bool) -> (WorkspaceHost, GalleryRef) {
        let mut session = crate::tests::test_session_with_preset(
            Platform::Ios,
            [390, 844],
            layer_ui::WorkspacePreset::Illustrator,
        );
        let drawing_id = GalleryRef {
            folder: FolderId::primary(),
            entry: GalleryEntryId::new("Sketches/Harbour.capy").unwrap(),
        };
        let mut snap = crate::tests::snap_from(&mut session, None, 1);
        Arc::make_mut(&mut snap).gallery = Arc::new(GalleryView {
            screen: ScreenMode::Gallery,
            route,
            select_mode,
            items: vec![GalleryItem::Drawing(GalleryDrawing {
                id: drawing_id.clone(),
                name: "Harbour".into(),
                stack: Some("Sketches".into()),
                canvas_size: Some([1200, 900]),
                modified_ms: 1_700_000_000_000,
                bytes: 4096,
                cloud: CloudState::Local,
                on_this_device: false,
                open_tab: None,
                deleted_ms: None,
                original_stack: None,
                has_import_report: false,
                has_import_notes: false,
                importing: false,
            })],
            ref_keys: Arc::new([(drawing_id.clone(), layer_ui::gallery::DrawingKey::new(1).unwrap())].into()),
            ..GalleryView::default()
        });
        let mut host = WorkspaceHost::with_platform(Platform::Ios);
        host.set_accessibility_active(true);
        host.set_window_chrome(ctk::WindowChromeState::default().with_rtl(rtl));
        host.update_snapshot(snap, 0);
        let _ = host.build_scene([390.0, 844.0], 1.0, Some(false), 1_000);
        (host, drawing_id)
    }

    fn touch(phase: PointerPhase, pos: [f32; 2], t: u64) -> PointerEvent {
        PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, pos, [390.0, 844.0], t)
            .with_device_ns(t)
    }

    fn has_leave(out: &UiEventOutcome) -> bool {
        out.ui_actions().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::LeaveStack }))
    }

    fn has_open(out: &UiEventOutcome, target: &GalleryRef) -> bool {
        out.ui_actions().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenDrawing { target: id } } if id == target))
    }

    #[test]
    fn phone_folder_edge_swipe_goes_up_in_ltr_and_rtl_without_breaking_taps_or_scroll() {
        let stack = GalleryRoute::Stack { name: "Sketches".into() };

        let (mut host, drawing_id) = folder_host(stack.clone(), false, false);
        let tree = host.build_accessibility_tree();
        let tile = tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("gallery-item-0"))
            .and_then(|(_, n)| n.bounds())
            .expect("tile bounds");
        let tile_y = (tile.y0 + tile.y1) as f32 * 0.5;

        let down = host.dispatch_pointer(touch(PointerPhase::Down, [16.0, tile_y], 10 * MS));
        assert!(!has_leave(&down));
        let mv1 = host.dispatch_pointer(touch(PointerPhase::Move, [36.0, tile_y + 2.0], 26 * MS));
        assert!(mv1.consumed && !has_leave(&mv1));
        let mv2 = host.dispatch_pointer(touch(PointerPhase::Move, [96.0, tile_y + 3.0], 42 * MS));
        assert!(mv2.consumed && !has_leave(&mv2));
        let up = host.dispatch_pointer(touch(PointerPhase::Up, [96.0, tile_y + 3.0], 58 * MS));
        assert!(has_leave(&up));
        assert!(!has_open(&up, &drawing_id));

        let (mut host, drawing_id) = folder_host(stack.clone(), false, false);
        let _ = host.dispatch_pointer(touch(PointerPhase::Down, [20.0, tile_y], 10 * MS));
        let tap_up = host.dispatch_pointer(touch(PointerPhase::Up, [20.0, tile_y], 30 * MS));
        assert!(!has_leave(&tap_up));
        assert!(has_open(&tap_up, &drawing_id));

        for (slop, opens) in [(8.0, false), (16.0, true)] {
            let (mut host, drawing_id) = folder_host(stack.clone(), false, false);
            host.set_gesture_policy(ctk::GesturePolicy { slop, ..ctk::GesturePolicy::logical(1.0) });
            let _ = host.dispatch_pointer(touch(PointerPhase::Down, [14.0, tile_y], 10 * MS));
            let _ = host.dispatch_pointer(touch(PointerPhase::Move, [21.0, tile_y], 26 * MS));
            let flick_up = host.dispatch_pointer(touch(PointerPhase::Up, [21.0, tile_y], 34 * MS));
            assert!(!has_leave(&flick_up) && has_open(&flick_up, &drawing_id) == opens, "7 pt inward under a {slop} pt slop");
        }

        let (mut host, _) = folder_host(stack.clone(), false, false);
        let _ = host.dispatch_pointer(touch(PointerPhase::Down, [14.0, tile_y], 10 * MS));
        let _ = host.dispatch_pointer(touch(PointerPhase::Move, [16.0, tile_y + 30.0], 26 * MS));
        let scroll_up = host.dispatch_pointer(touch(PointerPhase::Up, [90.0, tile_y + 30.0], 42 * MS));
        assert!(!has_leave(&scroll_up));

        let (mut host, _) = folder_host(stack.clone(), false, true);
        let _ = host.dispatch_pointer(touch(PointerPhase::Down, [12.0, tile_y], 10 * MS));
        let _ = host.dispatch_pointer(touch(PointerPhase::Move, [90.0, tile_y], 26 * MS));
        let wrong_side = host.dispatch_pointer(touch(PointerPhase::Up, [90.0, tile_y], 42 * MS));
        assert!(!has_leave(&wrong_side));

        let _ = host.dispatch_pointer(touch(PointerPhase::Down, [378.0, tile_y], 100 * MS));
        let _ = host.dispatch_pointer(touch(PointerPhase::Move, [356.0, tile_y], 116 * MS));
        let rtl_up = host.dispatch_pointer(touch(PointerPhase::Up, [296.0, tile_y], 132 * MS));
        assert!(has_leave(&rtl_up));

        let (mut host, _) = folder_host(GalleryRoute::Root, false, false);
        let _ = host.dispatch_pointer(touch(PointerPhase::Down, [12.0, tile_y], 10 * MS));
        let _ = host.dispatch_pointer(touch(PointerPhase::Move, [90.0, tile_y], 26 * MS));
        let root_up = host.dispatch_pointer(touch(PointerPhase::Up, [90.0, tile_y], 42 * MS));
        assert!(!has_leave(&root_up));

        let (mut host, _) = folder_host(stack.clone(), true, false);
        let _ = host.dispatch_pointer(touch(PointerPhase::Down, [12.0, tile_y], 10 * MS));
        let _ = host.dispatch_pointer(touch(PointerPhase::Move, [90.0, tile_y], 26 * MS));
        let select_up = host.dispatch_pointer(touch(PointerPhase::Up, [90.0, tile_y], 42 * MS));
        assert!(!has_leave(&select_up));

        let (mut host, _) = folder_host(stack, false, false);
        let mouse = |phase, pos, t| PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, [390.0, 844.0], t);
        let _ = host.dispatch_pointer(mouse(PointerPhase::Down, [12.0, tile_y], 10 * MS));
        let _ = host.dispatch_pointer(mouse(PointerPhase::Move, [90.0, tile_y], 26 * MS));
        let mouse_up = host.dispatch_pointer(mouse(PointerPhase::Up, [90.0, tile_y], 42 * MS));
        assert!(!has_leave(&mouse_up));
    }

    #[test]
    fn closing_popover_under_modal_dialog_reports_popup_closed_after_dialog_closes() {
        let viewport = [1440.0, 900.0];
        let mut session = crate::tests::test_session_with_preset(
            Platform::Gtk,
            [1440, 900],
            layer_ui::WorkspacePreset::Illustrator,
        );
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let mut rev = 1u64;
        let mut snap = crate::tests::snap_from(&mut session, None, rev);
        host.update_snapshot(snap.clone(), rev);
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);

        let opener = host.build_accessibility_tree().nodes.iter().find_map(|(_, node)| {
            node.author_id().is_some_and(|id| id.starts_with("tool-setting-inputs-")).then(|| {
                let b = node.bounds().expect("pen dynamics opener bounds");
                [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
            })
        }).expect("Paint pen dynamics opener");
        let _ = host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, opener, viewport, 100));
        let up = host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, opener, viewport, 120));
        assert!(host.popup_open());
        rev += 1;
        let opened = host.build_scene(viewport, 1.0, Some(true), rev);
        let (ev, facts, vp) = up.ops.into_iter().find_map(|op| match op {
            AppOutputOp::Action(SessionCommand::Chrome { event, facts, viewport }) => Some((event, facts, viewport)),
            _ => None,
        }).or(opened.chrome).expect("popover open reports popup_open = true");
        assert!(facts.popup_open);
        let _ = session.input(layer_ui::UiInput::Chrome { event: ev, facts: facts.clone(), viewport: vp }).unwrap();

        let open_modal = session.dispatch(UiAction::OpenSettings { page: layer_ui::SettingsPage::Appearance }).unwrap();
        rev += 1;
        snap = Arc::new(snap.publish_session(&mut session, open_modal, rev));
        host.update_snapshot(snap.clone(), rev);
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);

        let dismissed = host.dismiss_transient(None);
        assert!(dismissed.consumed && !host.popup_open());
        rev += 1;
        let while_modal = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(while_modal.chrome.is_none());

        let close_modal = session.dispatch(UiAction::CloseSettings).unwrap();
        rev += 1;
        snap = Arc::new(snap.publish_session(&mut session, close_modal, rev));
        host.update_snapshot(snap.clone(), rev);
        rev += 1;
        let after_modal = host.build_scene(viewport, 1.0, Some(true), rev);
        let (ev, facts, vp) = after_modal.chrome.expect("closing dialog reports popup_open = false");
        assert!(!facts.popup_open);
        let _ = session.input(layer_ui::UiInput::Chrome { event: ev, facts: facts.clone(), viewport: vp }).unwrap();

        let contact = session.input(layer_ui::UiInput::Chrome {
            event: layer_ui::ChromeEvent::Contact,
            facts,
            viewport: vp,
        }).unwrap();
        assert!(!contact.handled && !contact.dismiss_popups);
    }
}
