use crate::state::PopupGesture;
use crate::model::{Batch, Closing, Coalesce, Demand, Inbox, ModelApp, ModelLoop, ModelMsg, NextWake, Route};
use crate::lifecycle::PlatformEvent;
use crate::platform::{AccessibilityFactory, AccessibilityPlatform, LoopBody, LoopSlot, MaybeSend, MaybeSync, ShellHandle, ShellJoin};
use crate::router::BackGesturePhase;
use crate::services::{ClipboardSource, DataKinds, DataPayload, DropInput, PlatformServices};
use crate::state::{
    ActionSink, CompMsg, CompSender, Delivery, PopupOpenSpec,
    PopupSlot, SharedState, ShellCmd, TextureKey, UiMsg, UiSender,
};
use ctk::{
    CompositorMotionState, DesiredPlatformState, DirectScrollTarget, Effect,
    ImeCursorState, ImeEvent, KeyModifiers, PlatformReconciler, PointerPhase,
    PointerSource, PopupSurfaceSpec, PressGrant, ScrollAreaKey, WindowChromeState, WindowCommand,
};
use ctk::style::text_measure::BundledFontFamily;
use ctk_render::UiRenderer;
use ctk_scene::{CursorIcon, SceneTransaction, TransformId};
#[cfg(test)] use ctk_scene::Size;
#[cfg(test)] use crate::state::{DisplayRotation, SurfaceConfigure, SurfaceSize};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::{Arc, mpsc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppDirty {
    pub rebuild: bool,
    pub a11y: bool,
}

impl AppDirty {
    fn merge(&mut self, other: Self) {
        self.rebuild |= other.rebuild;
        self.a11y |= other.a11y;
    }
}

pub struct BuiltAppScene<A> {
    pub content_gesture: Option<Arc<dyn ctk::pointer::ContentGestureRegion>>,
    pub chrome_backdrop: Option<Arc<ctk_render::ChromeBackdrop>>,
    pub scene: SceneTransaction,
    pub motion: CompositorMotionState,
    pub actions: Vec<A>,
    pub effects: Vec<Effect>,
    pub direct_scroll_targets: Vec<DirectScrollTarget>,
    pub animating: bool,
    pub glass_still: Option<Arc<ctk_scene::GlassStill>>,
    pub hides_content: bool,
    pub covers_canvas: bool,
    pub ime_active: bool,
    pub a11y_changed: bool,
}


#[derive(Debug)]
pub enum AppInput {
    Pointer {
        phase: PointerPhase,
        source: PointerSource,
        pos: [f32; 2],
        viewport: [f32; 2],
        modifiers: KeyModifiers,
        press_grant: Option<PressGrant>,
        presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        popup_state: ctk_scene::PopupPressState,
        input_ns: u64,
        now_ns: u64,
        window_leave: bool,
        palm: ctk::PalmTouch,
    },
    PointerSecondary {
        source: PointerSource,
        pos: [f32; 2],
        modifiers: KeyModifiers,
        presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        popup_state: ctk_scene::PopupPressState,
        input_ns: u64,
        now_ns: u64,
    },
    PointerHover {
        pos: Option<[f32; 2]>,
        source: Option<PointerSource>,
        modifiers: KeyModifiers,
        input_ns: u64,
        now_ns: u64,
    },
    PenButton {
        button: content_input::PressButton,
        pos: [f32; 2],
        canceled: bool,
        input_ns: u64,
        now_ns: u64,
    },
    Scroll {
        presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        pos: [f32; 2],
        delta: [f32; 2],
        gesture: ctk::ScrollGesture,
        modifiers: KeyModifiers,
        input_ns: u64,
        now_ns: u64,
    },
    Key {
        key: ctk::KeyEvent,
        input_ns: u64,
        now_ns: u64,
    },
    BackGesture {
        phase: BackGesturePhase,
        input_ns: u64,
        now_ns: u64,
    },
    Ime {
        ime: ImeEvent,
        input_ns: u64,
        now_ns: u64,
    },
    PasteText {
        node: accesskit::NodeId,
        text: String,
        now_ns: u64,
    },
    Drop {
        input: DropInput,
        presentation: Option<Arc<crate::state::PresentedHitSnapshot>>,
        now_ns: u64,
    },
    MenuGesture { generation: u64, rows_id: u64, gesture: PopupGesture, input_ns: u64, now_ns: u64 },
    MenuMotion {
        generation: u64,
        pos: [f32; 2],
        now_ns: u64,
    },
    MenuClick {
        generation: u64,
        rows_id: u64,
        row: Option<usize>,
        source: PointerSource,
        pos: [f32; 2],
        now_ns: u64,
    },
    PopupDismissed {
        slot: PopupSlot,
        generation: u64,
    },
    SurfacesDismissed { ids: Arc<[ctk_scene::SurfaceId]>, now_ns: u64 },
    EdgeClaimBegin { claim: ctk::EdgeClaim, viewport: [f32; 2], presentation: Arc<crate::state::PresentedHitSnapshot>, now_ns: u64 },
    WindowFocus { focused: bool, now_ns: u64 },
    ContentFocus { now_ns: u64 },
    AccessibilityAction {
        request: accesskit::ActionRequest,
        now_ns: u64,
    },
    TimerTick {
        now_ns: u64,
    },
}

pub use ctk::OutcomeOp;

pub struct InputOutcome<A = ()> {
    pub ops: Vec<OutcomeOp<A>>,
    pub dirty: AppDirty,
    pub consumed: bool,
}

impl<A> Default for InputOutcome<A> {
    fn default() -> Self {
        Self {
            ops: Vec::new(),
            dirty: AppDirty::default(),
            consumed: false,
        }
    }
}

impl<A> InputOutcome<A> {
    pub fn push_action(&mut self, action: A) {
        self.ops.push(OutcomeOp::Action(action));
    }

    pub fn push_effect(&mut self, effect: Effect) {
        self.ops.push(OutcomeOp::Effect(effect));
    }

    pub fn push_window_command(&mut self, cmd: WindowCommand) {
        self.ops.push(OutcomeOp::WindowCommand(cmd));
    }
}

impl<A> From<AppDirty> for InputOutcome<A> {
    fn from(dirty: AppDirty) -> Self {
        Self {
            dirty,
            ..Default::default()
        }
    }
}

pub enum AppEvent<S = (), Q = ()> {
    Snapshot {
        snapshot: Arc<S>,
        now_ns: u64,
    },
    WindowChrome(WindowChromeState),
    TextureReleased { texture_id: u64 },
    TextureReady {
        key: TextureKey,
        texture_id: u64,
    },
    ScrollOffsetSync {
        key: ScrollAreaKey,
        offset_y: f32,
    },
    ScenePresented {
        scene_seq: u64,
        retain_from: u64,
        scroll_offsets: Arc<[ctk::PresentedScroll]>,
        transform_offsets: Arc<[(TransformId, [f32; 2])]>,
        pointer: Option<crate::state::PointerHoverSample>,
        now_ns: u64,
    },
    CompositorSettled {
        now_ns: u64,
    },
    AnimationTick,
    Platform(PlatformEvent),
    Custom {
        query: Q,
        viewport: [f32; 2],
        scale: f32,
        now_ns: u64,
    },
}

pub struct NotifyOutcome<A = ()> {
    pub repaint: bool,
    pub dirty: AppDirty,
    pub scroll_sync: Option<(ScrollAreaKey, f32)>,
    pub ops: Vec<OutcomeOp<A>>,
}

impl<A> Default for NotifyOutcome<A> {
    fn default() -> Self {
        Self {
            repaint: false,
            dirty: AppDirty::default(),
            scroll_sync: None,
            ops: Vec::new(),
        }
    }
}

impl<A> NotifyOutcome<A> {
    pub fn rebuild(rebuild: bool) -> Self {
        AppDirty {
            rebuild,
            ..Default::default()
        }
        .into()
    }
}

impl<A> From<AppDirty> for NotifyOutcome<A> {
    fn from(dirty: AppDirty) -> Self {
        Self {
            dirty,
            ..Default::default()
        }
    }
}

impl<A> From<InputOutcome<A>> for NotifyOutcome<A> {
    fn from(out: InputOutcome<A>) -> Self {
        Self {
            dirty: out.dirty,
            ops: out.ops,
            ..Default::default()
        }
    }
}

pub trait CtkApp: MaybeSend + 'static {
    type Snapshot: MaybeSend + MaybeSync + 'static;
    type Action: MaybeSend + 'static;
    type Query: MaybeSend + 'static;

    fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate;
    fn ui_font(&self) -> Option<&'static BundledFontFamily> {
        None
    }

    fn corner_curve() -> ctk_scene::CornerCurve {
        ctk_scene::CornerCurve::SQUIRCLE
    }

    fn palm_config(&self) -> crate::state::PresentedPalm {
        crate::state::PresentedPalm::default()
    }

    fn register_render_nodes(
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _renderer: &mut UiRenderer,
        _ui_tx: &UiSender<Self::Snapshot, Self::Query>,
    ) -> Vec<wgpu::Texture> {
        Vec::new()
    }

    fn handle_input(&mut self, input: AppInput) -> InputOutcome<Self::Action>;
    fn notify(
        &mut self,
        event: AppEvent<Self::Snapshot, Self::Query>,
    ) -> NotifyOutcome<Self::Action>;
    fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene<Self::Action>;
    fn geometry_ready(&self, _turned_at: u64) -> bool { true }
    fn prepare_repaint(&mut self) {}
    fn on_scene_submitted(&mut self, _scene_seq: u64) {}
    fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate;
    fn native_popup_a11y(&self) -> Option<accesskit::TreeUpdate> { None }
    fn build_frame_a11y(&mut self, _popup: Option<&accesskit::TreeUpdate>) -> accesskit::TreeUpdate {
        self.build_a11y_tree()
    }

    fn set_accessibility_active(&mut self, _active: bool) -> bool {
        false
    }

    fn active_popup(&self, _slot: PopupSlot, _scale: f32) -> Option<PopupSurfaceSpec> {
        None
    }

    fn live_surface_ids(&self) -> Option<Vec<ctk_scene::SurfaceId>> { None }

    fn drained_touch_ids(&self) -> Vec<u64> { Vec::new() }

    fn build_popup_scene(&mut self, _slot: PopupSlot, _scale: f32) -> Option<SceneTransaction> {
        None
    }

    fn ime_keyboard_request(&self) -> Option<u64> {
        None
    }

    fn ime_state(&mut self) -> ImeCursorState {
        ImeCursorState::default()
    }

    fn cursor_decision(&self) -> ctk::CursorDecision {
        ctk::CursorDecision::uniform(CursorIcon::Default)
    }

    fn next_timer_ns(&self) -> Option<u64> {
        None
    }

    fn back_navigable(&self) -> bool {
        true
    }

    fn system_gesture_exclusions(&self) -> Vec<ctk_scene::Rect> {
        Vec::new()
    }

    fn system_bars(&self) -> Option<crate::state::SystemBars> {
        None
    }

    fn editor_edge_back(&self) -> Option<crate::state::EditorEdgeBack> {
        None
    }
}

#[derive(Default)]
struct AccessibilityDeltaTracker {
    initialized: bool,
    last_nodes: HashMap<accesskit::NodeId, accesskit::Node>,
    last_tree: Option<accesskit::TreeInfo>,
    last_tree_id: Option<accesskit::TreeId>,
    last_focus: Option<accesskit::NodeId>,
}

impl AccessibilityDeltaTracker {
    fn reset(&mut self) {
        self.initialized = false;
        self.last_nodes.clear();
        self.last_tree = None;
        self.last_tree_id = None;
        self.last_focus = None;
    }

    fn diff(&mut self, full: accesskit::TreeUpdate) -> Option<accesskit::TreeUpdate> {
        if !self.initialized {
            self.last_nodes.clear();
            for (id, node) in &full.nodes {
                self.last_nodes.insert(*id, node.clone());
            }
            self.last_tree = full.tree.clone();
            self.last_tree_id = Some(full.tree_id);
            self.last_focus = Some(full.focus);
            self.initialized = true;
            return Some(full);
        }
        let mut next_nodes = HashMap::with_capacity(full.nodes.len());
        let mut changed = Vec::new();
        for (id, node) in full.nodes {
            if self.last_nodes.get(&id) != Some(&node) {
                changed.push((id, node.clone()));
            }
            next_nodes.insert(id, node);
        }
        let tree_changed = full.tree != self.last_tree || self.last_tree_id != Some(full.tree_id);
        let focus_changed = self.last_focus != Some(full.focus);
        self.last_nodes = next_nodes;
        if tree_changed {
            self.last_tree = full.tree.clone();
            self.last_tree_id = Some(full.tree_id);
        }
        self.last_focus = Some(full.focus);
        if changed.is_empty() && !tree_changed && !focus_changed {
            return None;
        }
        Some(accesskit::TreeUpdate {
            nodes: changed,
            tree: if tree_changed { full.tree } else { None },
            tree_id: full.tree_id,
            focus: full.focus,
        })
    }
}

fn sync_accessibility_if_active(
    a11y: &mut dyn AccessibilityPlatform,
    tracker: &mut AccessibilityDeltaTracker,
    build_tree: impl FnOnce() -> accesskit::TreeUpdate,
) {
    if !a11y.is_active() {
        tracker.reset();
        return;
    }
    if let Some(delta) = tracker.diff(build_tree()) {
        a11y.update_tree(delta);
    }
}

#[derive(PartialEq, Eq, Hash)]
pub enum UiCoalesceKey {
    Snapshot,
    Viewport,
    PointerHover(Option<PointerSource>),
    MenuMotion(u64),
    Scroll(usize, [u32; 2], bool, KeyModifiers),
    ScrollSync(ScrollAreaKey),
}

impl<S: MaybeSend + MaybeSync + 'static, Q: MaybeSend + 'static> ModelMsg for UiMsg<S, Q> {
    type Key = UiCoalesceKey;

    fn route(&self) -> Route {
        Route::Queued
    }

    fn coalesce(&self) -> Coalesce<UiCoalesceKey> {
        Coalesce::MergeAdjacent(match self {
            UiMsg::Snapshot(_) => UiCoalesceKey::Snapshot,
            UiMsg::Viewport(_) => UiCoalesceKey::Viewport,
            UiMsg::PointerHover { source, .. } => UiCoalesceKey::PointerHover(*source),
            UiMsg::MenuPointerMotion { generation, .. } => {
                UiCoalesceKey::MenuMotion(*generation)
            }
            UiMsg::Scroll { presentation, position_logical, gesture, modifiers, .. } => {
                let identity = presentation.as_ref().map_or(0, |receipt| Arc::as_ptr(receipt) as usize);
                UiCoalesceKey::Scroll(identity, position_logical.map(f32::to_bits), *gesture == ctk::ScrollGesture::Detent, *modifiers)
            }
            UiMsg::ScrollSync { key, .. } => UiCoalesceKey::ScrollSync(*key),
            _ => return Coalesce::Barrier,
        })
    }

    fn merge(&mut self, later: Self) {
        match (self, later) {
            (
                UiMsg::Scroll { pins, position_logical, delta_logical, gesture, modifiers, input_ns, input_seq, .. },
                UiMsg::Scroll {
                    position_logical: pos,
                    delta_logical: delta,
                    gesture: later_gesture,
                    pins: later_pins,
                    modifiers: mods,
                    input_ns: ns,
                    input_seq: seq,
                    ..
                },
            ) => {
                *position_logical = pos;
                *pins = pins.saturating_add(later_pins);
                delta_logical[0] += delta[0];
                delta_logical[1] += delta[1];
                *gesture = later_gesture;
                *modifiers = mods;
                *input_ns = (*input_ns).max(ns);
                *input_seq = (*input_seq).max(seq);
            }
            (
                UiMsg::PointerHover { position_logical, source, modifiers, input_ns },
                UiMsg::PointerHover {
                    position_logical: pos,
                    source: src,
                    modifiers: mods,
                    input_ns: ns,
                },
            ) => {
                *position_logical = pos;
                *source = src;
                *modifiers = mods;
                *input_ns = (*input_ns).max(ns);
            }
            (slot, later) => *slot = later,
        }
    }
}

enum DispatchedMsg<S, Q> {
    Input {
        input: AppInput,
        input_ns: u64,
        input_seq: u64,
        pinned_scene_seq: Option<(u64, u32)>,
    },
    Event {
        event: AppEvent<S, Q>,
        is_snapshot: bool,
    },
}

impl<S, Q> DispatchedMsg<S, Q> {
    fn input(input: AppInput, input_ns: u64) -> Self {
        Self::Input {
            input,
            input_ns,
            input_seq: 0,
            pinned_scene_seq: None,
        }
    }

    fn pinned_input(input: AppInput, input_ns: u64, scene_seq: u64) -> Self {
        Self::Input {
            input,
            input_ns,
            input_seq: 0,
            pinned_scene_seq: (scene_seq != 0).then_some((scene_seq, 1)),
        }
    }

    fn event(event: AppEvent<S, Q>) -> Self {
        Self::Event {
            event,
            is_snapshot: false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn start_ui_loop<App: CtkApp>(
    slot: LoopSlot,
    app: App,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_self_tx: UiSender<App::Snapshot, App::Query>,
    rx: mpsc::Receiver<UiMsg<App::Snapshot, App::Query>>,
    comp_tx: CompSender,
    a11y_factory: AccessibilityFactory,
    action_sink: Arc<dyn ActionSink<App::Action>>,
    shell: Arc<dyn ShellHandle>,
    services: Arc<dyn PlatformServices>,
) -> Result<Box<dyn ShellJoin>, String> {
    let inbox_waker = slot.waker.clone();
    let font_waker = slot.waker.clone();
    slot.start(Box::new(move || {
        ctk::style::text_measure::set_font_change_callback(Some(Arc::new(move |_epoch| font_waker.wake())));
        let a11y_action_tx = ui_self_tx.clone();
        let paste_tx = ui_self_tx.clone();
        let a11y = a11y_factory(
            app.initial_accessibility_tree(),
            Box::new(move |req| {
                let _ = a11y_action_tx.send(UiMsg::AccessibilityAction(req));
            }),
            Box::new(move || {
                let _ = ui_self_tx.send(UiMsg::AccessibilityActivated);
            }),
        );
        let mut ui = UiLoop {
            app,
            shared,
            comp_tx,
            a11y,
            a11y_tracker: AccessibilityDeltaTracker::default(),
            action_sink,
            shell,
            services,
            paste_tx,
            logical_size: [1100, 760],
            scale: 1.0,
            configure_generation: 0,
            initialized: false,
            scene_seq: 0,
            last_presented_scene_seq: 0,
            last_presented_scrolls: Arc::from([]),
            last_presented_transforms: Arc::from([]),
            retained_from: 0,
            last_font_epoch: ctk::style::text_measure::font_epoch(),
            reconciler: PlatformReconciler::new(),
            last_platform: Arc::default(),
            parent_platform: None,
            last_back_navigable: None,
            last_gesture_exclusions: Vec::new(),
            last_system_bars: None,
            last_keyboard_request: None,
            last_cursor_rect: None,
            dirty: AppDirty::default(), repaint: false,
            a11y_activated: false,
            accessible_from: 0,
            latest_input_ns: 0,
            modifier_keys: ctk::ModifierKeys::default(),
            flow: ControlFlow::Continue(()),
            pending_queries: Vec::new(),
            pending_custom: Vec::new(),
            async_rewake: false,
        };
        let chrome = ui.shared.shell.layout.load().window_chrome();
        let _ = ui.call_app(0, |app| app.notify(AppEvent::WindowChrome(chrome)));
        Some(Box::new(ModelLoop::new(ui, Inbox::new(rx, inbox_waker))) as Box<dyn LoopBody>)
    }))
}

#[derive(Debug, Default)]
pub(crate) struct FramePlatform {
    popup_a11y: Option<Arc<accesskit::TreeUpdate>>,
    accessible: bool,
    desired: DesiredPlatformState,
    tooltip: Option<Arc<SceneTransaction>>,
}

impl FramePlatform {
    fn popup(&self, slot: PopupSlot) -> Option<&Arc<SceneTransaction>> {
        let PopupSlot::Tooltip = slot;
        self.tooltip.as_ref()
    }
}

struct UiLoop<App: CtkApp> {
    app: App,
    shared: Arc<SharedState<App::Snapshot>>,
    comp_tx: CompSender,
    a11y: Box<dyn AccessibilityPlatform>,
    a11y_tracker: AccessibilityDeltaTracker,
    action_sink: Arc<dyn ActionSink<App::Action>>,
    shell: Arc<dyn ShellHandle>,
    services: Arc<dyn PlatformServices>,
    paste_tx: UiSender<App::Snapshot, App::Query>,
    logical_size: [u32; 2],
    scale: f64,
    configure_generation: u64,
    initialized: bool,
    scene_seq: u64,
    last_presented_scene_seq: u64,
    last_presented_scrolls: Arc<[ctk::PresentedScroll]>,
    last_presented_transforms: Arc<[(TransformId, [f32; 2])]>,
    retained_from: u64,
    last_font_epoch: u64,
    reconciler: PlatformReconciler,
    last_platform: Arc<FramePlatform>,
    parent_platform: Option<(u64, Arc<FramePlatform>)>,
    last_back_navigable: Option<bool>,
    last_gesture_exclusions: Vec<ctk_scene::Rect>,
    last_system_bars: Option<crate::state::SystemBars>,
    last_keyboard_request: Option<u64>,
    last_cursor_rect: Option<ctk_scene::Rect>,
    dirty: AppDirty,
    repaint: bool,
    a11y_activated: bool,
    accessible_from: u64,
    latest_input_ns: u64,
    modifier_keys: ctk::ModifierKeys,
    flow: ControlFlow<()>,
    pending_queries: Vec<App::Query>,
    pending_custom: Vec<App::Query>,
    async_rewake: bool,
}

impl<App: CtkApp> UiLoop<App> {
    fn call_app<R>(&mut self, handled_dismiss_seq: u64, f: impl FnOnce(&mut App) -> R) -> R {
        let out = f(&mut self.app);
        self.shared.ui.set_palm(self.app.palm_config());
        self.shared.ui.publish_live_surfaces(self.app.live_surface_ids(), handled_dismiss_seq);
        self.shared.ui.set_drained_touches(self.app.drained_touch_ids());
        out
    }

    fn answer_queries(&mut self, now_ns: u64) {
        let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
        let sc = self.scale.max(0.5) as f32;
        for query in std::mem::take(&mut self.pending_queries) {
            let out = self.call_app(0, |app| app.notify(AppEvent::Custom {
                query,
                viewport: vp,
                scale: sc,
                now_ns,
            }));
            self.apply_notify_outcome(out);
        }
    }

    fn cached_popup_scene(&self, slot: PopupSlot, spec: PopupSurfaceSpec, extra: Option<&FramePlatform>) -> Option<Arc<SceneTransaction>> {
        let PopupSlot::Tooltip = slot;
        let frames = [extra, Some(&*self.last_platform), self.parent_platform.as_ref().map(|(_, p)| &**p)];
        for previous in frames.into_iter().flatten() {
            if previous.desired.tooltip_popup.is_some_and(|p| !spec.content_changed(&p)) {
                return previous.popup(slot).cloned();
            }
        }
        None
    }

    fn resolve_popup_scene(&mut self, slot: PopupSlot, next: Option<PopupSurfaceSpec>, sc: f32, extra: Option<&FramePlatform>) -> Option<Arc<SceneTransaction>> {
        let spec = next?;
        self.cached_popup_scene(slot, spec, extra).or_else(|| {
            self.app.build_popup_scene(slot, sc).map(|mut scene| {
                scene.hit_regions = scene.hit_regions.with_corner_curve(App::corner_curve());
                Arc::new(scene)
            })
        })
    }

    fn capture_platform(&mut self, sc: f32) -> Arc<FramePlatform> {
        let next_ime = self.app.ime_state();
        let desired = DesiredPlatformState {
            cursor: self.app.cursor_decision(),
            ime: next_ime.enabled.then_some(next_ime),
            tooltip_popup: self
                .app
                .active_popup(PopupSlot::Tooltip, sc),
            a11y_epoch: ctk::Epoch::ZERO,
        };
        let accessible = self.a11y.is_active();
        if self.last_platform.desired != desired || self.last_platform.accessible != accessible {
            let tooltip = self.resolve_popup_scene(PopupSlot::Tooltip, desired.tooltip_popup, sc, None);
            let popup_a11y = if accessible && desired.tooltip_popup.is_some() {
                self.app.native_popup_a11y().map(Arc::new)
            } else { None };
            self.last_platform = Arc::new(FramePlatform { desired, tooltip, popup_a11y, accessible });
        }
        Arc::clone(&self.last_platform)
    }

    fn capture_presented_pointer(&mut self, presented: Arc<FramePlatform>, sc: f32) -> Arc<FramePlatform> {
        let desired = DesiredPlatformState {
            cursor: self.app.cursor_decision(),
            tooltip_popup: self.app.active_popup(PopupSlot::Tooltip, sc),
            ..presented.desired.clone()
        };
        if desired == presented.desired { return presented; }
        if desired == self.last_platform.desired && presented.accessible == self.last_platform.accessible {
            return Arc::clone(&self.last_platform);
        }
        let tooltip = self.resolve_popup_scene(PopupSlot::Tooltip, desired.tooltip_popup, sc, Some(&presented));
        let popup_a11y = if presented.accessible && desired.tooltip_popup.is_some() {
            self.app.native_popup_a11y().map(Arc::new)
        } else { None };
        Arc::new(FramePlatform {
            desired, tooltip, popup_a11y, accessible: presented.accessible,
        })
    }

    fn popup_generation_live(&self, slot: PopupSlot, generation: u64) -> bool {
        let PopupSlot::Tooltip = slot;
        let applied = self.reconciler.applied().and_then(|s| s.tooltip_popup.map(|p| p.id));
        let desired = self.app.active_popup(slot, self.scale.max(0.5) as f32).map(|p| p.id);
        applied == Some(generation) && desired == Some(generation)
    }

    fn sync_presented_scene(&mut self, before_build: bool) {
        let (snap, retain_from) = self.shared.ui.presentation();
        self.shell.note_presented_snapshot(&snap);
        let scene_seq = snap.scene_seq;
        let viewport = snap.viewport;
        let scroll_changed = self.last_presented_scrolls != snap.scroll_offsets;
        let transform_changed = self.last_presented_transforms != snap.transform_offsets;
        if scene_seq != 0
            && (before_build
                || scene_seq != self.last_presented_scene_seq
                || retain_from != self.retained_from
                || scroll_changed
                || transform_changed)
        {
            let advanced = scene_seq != self.last_presented_scene_seq;
            self.last_presented_scrolls = snap.scroll_offsets.clone();
            self.last_presented_transforms = snap.transform_offsets.clone();
            self.dirty.a11y |= (advanced || scroll_changed || transform_changed) && self.a11y.is_active();
            self.last_presented_scene_seq = scene_seq;
            self.retained_from = retain_from;
            if advanced && let Some(size) = viewport {
                self.a11y.set_root_bounds(f64::from(size.width), f64::from(size.height));
            }
            let pointer = self.shared.window_hover();
            let now_ns = self.shared.now_ns();
            let out = self.call_app(0, |app| app.notify(AppEvent::ScenePresented {
                scene_seq,
                retain_from,
                scroll_offsets: snap.scroll_offsets.clone(),
                transform_offsets: snap.transform_offsets.clone(),
                pointer,
                now_ns,
            }));
            self.apply_notify_outcome(out);
        }
    }

    fn process(&mut self, m: UiMsg<App::Snapshot, App::Query>) {
        let now = self.shared.now_ns();
        let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
        let dispatched = match m {
            UiMsg::Viewport(configure) => {
                if configure.generation <= self.configure_generation { return; }
                self.configure_generation = configure.generation;
                self.logical_size = configure.logical_size();
                self.scale = configure.scale;
                self.latest_input_ns = self.latest_input_ns.max(configure.input_ns);
                self.dirty.rebuild = true;
                self.dirty.a11y = true;
                let out = self.call_app(0, |app| app.notify(AppEvent::WindowChrome(configure.chrome)));
                self.apply_notify_outcome(out);
                return;
            }
            UiMsg::AccessibilityActivated => {
                self.a11y_activated = true;
                self.dirty.a11y = true;
                return;
            }
            UiMsg::App(msg, Delivery::Inline) => DispatchedMsg::event(AppEvent::Custom {
                query: msg,
                viewport: vp,
                scale: self.scale.max(0.5) as f32,
                now_ns: now,
            }),
            UiMsg::App(msg, Delivery::BeforeRender) => {
                self.pending_custom.push(msg);
                return;
            }
            UiMsg::App(msg, Delivery::AfterRender) => {
                self.pending_queries.push(msg);
                return;
            }
            UiMsg::Shutdown => {
                self.flow = ControlFlow::Break(());
                return;
            }
            UiMsg::Snapshot(snapshot) => DispatchedMsg::Event {
                event: AppEvent::Snapshot { snapshot, now_ns: now },
                is_snapshot: true,
            },
            UiMsg::WindowChrome(c) => DispatchedMsg::event(AppEvent::WindowChrome(c)),
            UiMsg::ScrollSync { key, offset_y } => {
                DispatchedMsg::event(AppEvent::ScrollOffsetSync { key, offset_y })
            }
            UiMsg::ScenePresented { .. } => return,
            UiMsg::CompositorSettled { scene_seq } => {
                if scene_seq != 0 && (scene_seq != self.scene_seq || self.dirty.rebuild) {
                    return;
                }
                DispatchedMsg::event(AppEvent::CompositorSettled { now_ns: now })
            }
            UiMsg::AnimationTick { scene_seq } => {
                if !self.shared.shell.lifecycle().presents()
                    || (scene_seq != 0 && scene_seq != self.scene_seq)
                {
                    return;
                }
                DispatchedMsg::event(AppEvent::AnimationTick)
            }
            UiMsg::TextureReleased { texture_id } => DispatchedMsg::event(AppEvent::TextureReleased { texture_id }),
            UiMsg::TextureReady { key, texture_id } => {
                DispatchedMsg::event(AppEvent::TextureReady { key, texture_id })
            }
            UiMsg::Pointer {
                phase,
                source,
                position_logical: pos,
                modifiers,
                press_grant,
                presentation,
                popup_state,
                input_ns,
                input_seq,
                window_leave,
                palm,
            } => {
                let scene_seq = presentation.as_ref().map_or(0, |receipt| receipt.scene_seq);
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::Input {
                    input: AppInput::Pointer {
                        phase,
                        source,
                        pos,
                        viewport: vp,
                        modifiers,
                        press_grant,
                        presentation,
                        popup_state,
                        input_ns,
                        now_ns: now,
                        window_leave,
                        palm,
                    },
                    input_ns,
                    input_seq,
                    pinned_scene_seq: (phase == PointerPhase::Down && scene_seq != 0)
                        .then_some((scene_seq, 1)),
                }
            }
            UiMsg::PointerSecondary {
                source,
                position_logical: pos,
                modifiers,
                presentation,
                popup_state,
                input_ns,
            } => {
                let scene_seq = presentation.as_ref().map_or(0, |receipt| receipt.scene_seq);
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::pinned_input(
                    AppInput::PointerSecondary {
                        source,
                        pos,
                        modifiers,
                        presentation,
                        popup_state,
                        input_ns,
                        now_ns: now,
                    },
                    input_ns,
                    scene_seq,
                )
            }
            UiMsg::PointerHover { position_logical: pos, source, modifiers, input_ns } => {
                DispatchedMsg::input(
                    AppInput::PointerHover { pos, source, modifiers, input_ns, now_ns: now },
                    input_ns,
                )
            }
            UiMsg::MenuGesture { generation, rows_id, gesture, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::MenuGesture { generation, rows_id, gesture, input_ns, now_ns: now }, input_ns)
            }
            UiMsg::MenuPointerMotion { generation, position_logical: pos } => {
                DispatchedMsg::input(AppInput::MenuMotion { generation, pos, now_ns: now }, 0)
            }
            UiMsg::MenuPointerClick {
                generation,
                rows_id,
                row,
                source,
                position_logical: pos,
                input_ns,
            } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(
                    AppInput::MenuClick { generation, rows_id, row, source, pos, now_ns: now },
                    input_ns,
                )
            }
            UiMsg::PopupDismissed { slot, generation } => {
                if !self.popup_generation_live(slot, generation) {
                    return;
                }
                DispatchedMsg::input(AppInput::PopupDismissed { slot, generation }, 0)
            }
            UiMsg::SurfacesDismissed { ids, dismiss_seq, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                let out = self.call_app(dismiss_seq, |app| app.handle_input(AppInput::SurfacesDismissed { ids, now_ns: now }));
                self.dispatch_input_outcome(out, input_ns, 0);
                return;
            }
            UiMsg::EdgeClaimBegin { claim, presentation } => {
                let scene_seq = presentation.scene_seq;
                self.latest_input_ns = self.latest_input_ns.max(claim.input_ns);
                DispatchedMsg::pinned_input(
                    AppInput::EdgeClaimBegin { claim, viewport: vp, presentation, now_ns: now },
                    claim.input_ns,
                    scene_seq,
                )
            }
            UiMsg::Key { key, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                let mut keys = Vec::new();
                self.modifier_keys.route(key, |key| keys.push(key));
                let Some(last) = keys.pop() else { return };
                for key in keys {
                    let press = matches!(key, ctk::KeyEvent::Press { .. });
                    let out = self.call_app(0, |app| app.handle_input(AppInput::Key { key, input_ns, now_ns: now }));
                    if press && out.consumed {
                        self.shell.note_key_handled();
                    }
                    self.dispatch_input_outcome(out, input_ns, 0);
                }
                DispatchedMsg::input(AppInput::Key { key: last, input_ns, now_ns: now }, input_ns)
            }
            UiMsg::Back { input_ns } => {
                self.handle_back_gesture(BackGesturePhase::Committed, input_ns, now);
                return;
            }
            UiMsg::BackGesture { phase, input_ns } => {
                self.handle_back_gesture(phase, input_ns, now);
                return;
            }
            UiMsg::PenButton { button, position_logical: pos, canceled, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::PenButton { button, pos, canceled, input_ns, now_ns: now }, input_ns)
            }
            UiMsg::Ime { ime, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::Ime { ime, input_ns, now_ns: now }, input_ns)
            }
            UiMsg::PasteText { node, text } => DispatchedMsg::input(AppInput::PasteText { node, text, now_ns: now }, 0),
            UiMsg::Drop { input, presentation } => {
                let (input_ns, scene_seq) = (input.time_ns, presentation.as_ref().map_or(0, |receipt| receipt.scene_seq));
                DispatchedMsg::pinned_input(AppInput::Drop { input, presentation, now_ns: now }, input_ns, scene_seq)
            }
            UiMsg::WindowFocus(focused) => {
                if !focused { self.modifier_keys.release_all(); }
                self.a11y.set_focused(focused);
                DispatchedMsg::input(AppInput::WindowFocus { focused, now_ns: now }, 0)
            }
            UiMsg::Platform(event) => DispatchedMsg::event(AppEvent::Platform(event)),
            UiMsg::ContentFocus => DispatchedMsg::input(AppInput::ContentFocus { now_ns: now }, 0),
            UiMsg::AccessibilityAction(request) => {
                DispatchedMsg::input(AppInput::AccessibilityAction { request, now_ns: now }, now)
            }
            UiMsg::Scroll {
                presentation,
                pins,
                position_logical: pos,
                delta_logical: delta,
                gesture,
                modifiers,
                input_ns,
                input_seq,
            } => {
                let scene_seq = presentation.as_ref().map_or(0, |receipt| receipt.scene_seq);
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::Input {
                    input: AppInput::Scroll { presentation, pos, delta, gesture, modifiers, input_ns, now_ns: now },
                    input_ns,
                    input_seq,
                    pinned_scene_seq: (scene_seq != 0).then_some((scene_seq, pins)),
                }
            }
        };
        match dispatched {
            DispatchedMsg::Input { input, input_ns, input_seq, pinned_scene_seq } => {
                let key_press = matches!(&input, AppInput::Key { key: ctk::KeyEvent::Press { .. }, .. });
                let out = self.call_app(0, |app| app.handle_input(input));
                if key_press && out.consumed {
                    self.shell.note_key_handled();
                }
                if let Some((seq, count)) = pinned_scene_seq {
                    self.shared.ui.unpin_scene(seq, count);
                }
                self.dispatch_input_outcome(out, input_ns, input_seq);
            }
            DispatchedMsg::Event { event, is_snapshot } => {
                let out = self.call_app(0, |app| app.notify(event));
                if is_snapshot && (out.dirty.rebuild || !self.initialized) {
                    self.dirty.rebuild = true;
                    self.dirty.a11y = true;
                }
                self.apply_notify_outcome(out);
            }
        }
    }

    fn handle_back_gesture(&mut self, phase: BackGesturePhase, input_ns: u64, now_ns: u64) {
        self.latest_input_ns = self.latest_input_ns.max(input_ns);
        let outcome = self.call_app(0, |app| app.handle_input(AppInput::BackGesture { phase, input_ns, now_ns }));
        let consumed = outcome.consumed;
        self.dispatch_input_outcome(outcome, input_ns, 0);
        if matches!(phase, BackGesturePhase::CommittedImmediate) {
            self.last_back_navigable = None;
        }
        if matches!(phase, BackGesturePhase::Committed | BackGesturePhase::CommittedImmediate) && !consumed {
            self.shell.send(ShellCmd::BackUnhandled);
        }
    }

    fn apply_notify_outcome(&mut self, out: NotifyOutcome<App::Action>) {
        self.dispatch_ops(out.ops, 0, 0);
        self.dirty.merge(out.dirty);
        self.repaint |= out.repaint;
        if let Some((key, offset_y)) = out.scroll_sync {
            self.shared
                .ui
                .direct_scrolls
                .lock()
                .unwrap()
                .sync_offset(self.scene_seq, key, offset_y, 0, |_, _| {});
        }
    }

    fn send_effect(&mut self, effect: Effect, input_ns: u64, input_seq: u64) {
        let scene_seq = self.scene_seq;
        let effect_source = match effect {
            Effect::WritePrimaryText(_) | Effect::ReadPrimaryText(_) => ClipboardSource::Primary,
            _ => ClipboardSource::Clipboard,
        };
        let _ = match effect {
            Effect::ScrollTo(key, offset_y) => {
                self.shared.ui.direct_scrolls.lock().unwrap().sync_offset(scene_seq, key, offset_y, input_seq, |id, offset_y| {
                    let _ = self.comp_tx.send(CompMsg::ScrollTo { scene_seq, id, offset_y, input_ns, input_seq });
                });
                Ok(())
            }
            Effect::CancelFling(key) => self.comp_tx.send(CompMsg::CancelScrollFling(key)),
            Effect::StartFling(fling) => self.comp_tx.send(CompMsg::StartScrollFling(fling)),
            Effect::WriteClipboardText(text) | Effect::WritePrimaryText(text) => {
                self.services.write_clipboard(effect_source, DataPayload::text(text), Box::new(|_| {}));
                Ok(())
            }
            Effect::OpenUri(uri) => {
                self.services.open_uri(&uri, Box::new(|_| {}));
                Ok(())
            }
            Effect::ReadClipboardText(node) | Effect::ReadPrimaryText(node) => {
                let paste = self.paste_tx.clone();
                let _ = self.services.read_clipboard(effect_source, DataKinds::TEXT, Box::new(move |result| {
                    if let Ok(Some(DataPayload { text: Some(text), .. })) = result {
                        let _ = paste.send(UiMsg::PasteText { node, text });
                    }
                }));
                Ok(())
            }
        };
    }

    fn send_window_command(&mut self, cmd: WindowCommand) {
        match cmd {
            WindowCommand::Close => self.action_sink.on_request_close(),
            WindowCommand::Minimize => self.shell.send(ShellCmd::Minimize),
            WindowCommand::ToggleMaximize => self.shell.send(ShellCmd::ToggleMaximize),
            WindowCommand::StartMove(grant) => self.shell.send(ShellCmd::StartMove(grant)),
            WindowCommand::ShowWindowMenu { position } => {
                self.shell.send(ShellCmd::ShowWindowMenu(position));
            }
        }
    }

    fn send_effects(&mut self, effects: Vec<Effect>, input_ns: u64, input_seq: u64) {
        for effect in effects {
            self.send_effect(effect, input_ns, input_seq);
        }
    }

    fn dispatch_input_outcome(
        &mut self,
        out: InputOutcome<App::Action>,
        input_ns: u64,
        input_seq: u64,
    ) {
        self.dispatch_ops(out.ops, input_ns, input_seq);
        self.dirty.merge(out.dirty);
    }

    fn dispatch_ops(&mut self, ops: Vec<OutcomeOp<App::Action>>, input_ns: u64, input_seq: u64) {
        for op in ops {
            match op {
                OutcomeOp::Action(action) => self.action_sink.send_action(action),
                OutcomeOp::Effect(effect) => self.send_effect(effect, input_ns, input_seq),
                OutcomeOp::WindowCommand(cmd) => self.send_window_command(cmd),
            }
        }
    }
    fn dispatch_due_timer(&mut self, now_ns: u64) -> bool {
        if let Some(deadline_ns) = self.app.next_timer_ns()
            && now_ns >= deadline_ns
        {
            let out = self.call_app(0, |app| app.handle_input(AppInput::TimerTick { now_ns }));
            self.dispatch_input_outcome(out, now_ns, 0);
            true
        } else {
            false
        }
    }
}

impl<App: CtkApp> ModelApp for UiLoop<App> {
    type Msg = UiMsg<App::Snapshot, App::Query>;

    fn handle(&mut self, batch: Batch<Self::Msg>, _: &mut Inbox<Self::Msg>) -> ControlFlow<()> {
        for msg in batch.before_input.into_iter().chain(batch.queued) {
            self.process(msg);
        }
        self.flow
    }

    fn after_messages(&mut self) {
        let font_epoch = ctk::style::with_shared_measurer(|measurer| { measurer.sync_fonts(); measurer.font_epoch() });
        if font_epoch != self.last_font_epoch {
            self.last_font_epoch = font_epoch;
            self.dirty.rebuild |= self.initialized;
        }
        self.sync_presented_scene(false);
        for query in std::mem::take(&mut self.pending_custom) {
            let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
            let sc = self.scale.max(0.5) as f32;
            let now_ns = self.shared.now_ns();
            let out = self.call_app(0, |app| app.notify(AppEvent::Custom {
                query,
                viewport: vp,
                scale: sc,
                now_ns,
            }));
            self.apply_notify_outcome(out);
        }
        let now_ns = self.shared.now_ns();
        let _ = self.dispatch_due_timer(now_ns);
        self.dirty.rebuild |= ctk::async_results::take_invalidation();
        if self.shared.shell.lifecycle().presents()
            && let Some(req) = self.app.ime_keyboard_request()
            && req != 0
            && self.last_keyboard_request != Some(req)
        {
            let mut ime = self.app.ime_state();
            if ime.enabled && ime.keyboard_request == req {
                self.last_keyboard_request = Some(req);
                if ime.cursor_rect.width > 0.0 && ime.cursor_rect.height > 0.0 {
                    self.last_cursor_rect = Some(ime.cursor_rect);
                } else if let Some(last) = self.last_cursor_rect {
                    ime.cursor_rect = last;
                }
                self.shell.send(ShellCmd::SetImeState(ime));
            }
        }
    }

    fn now_ns(&self) -> u64 {
        self.shared.now_ns()
    }

    fn period_ns(&self) -> u64 {
        0
    }

    fn demand(&mut self, now_ns: u64, _: u64) -> Demand {
        let mut demand = Demand::Wait;
        if let Some(deadline_ns) = self.app.next_timer_ns() {
            let timer = if now_ns >= deadline_ns {
                Demand::Work
            } else {
                Demand::WaitUntil(deadline_ns)
            };
            demand = demand.sooner(timer);
        }
        demand
    }

    fn render(&mut self, now_ns: u64, _: u64, _: Demand, _: &mut Inbox<Self::Msg>) {
        if !self.shared.shell.lifecycle().presents() {
            self.answer_queries(now_ns);
            return;
        }
        let _ = self.dispatch_due_timer(now_ns);
        let mut dirty = std::mem::take(&mut self.dirty);
        dirty.rebuild |= ctk::async_results::take_invalidation();
        let latest_input_ns = std::mem::take(&mut self.latest_input_ns);
        if self.app.set_accessibility_active(self.a11y.is_active()) {
            self.accessible_from = self.scene_seq.wrapping_add(1).max(1);
            dirty.rebuild = true;
            dirty.a11y = true;
        }
        let repaint = std::mem::take(&mut self.repaint);
        let turned_at = self.shared.shell.layout.load().turned_at;
        let ready = self.configure_generation >= turned_at && self.app.geometry_ready(turned_at);
        if (dirty.rebuild || repaint) && !ready {
            self.dirty.merge(dirty);
            self.repaint |= repaint;
            self.latest_input_ns = self.latest_input_ns.max(latest_input_ns);
        } else if dirty.rebuild || repaint {
            self.sync_presented_scene(true);
            dirty.merge(std::mem::take(&mut self.dirty));
            let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
            let sc = self.scale.max(0.5) as f32;
            let build_start = web_time::Instant::now();
            if repaint && !dirty.rebuild { self.app.prepare_repaint(); }
            let mut built = self.call_app(0, |app| app.build_scene(vp, sc, now_ns));
            built.scene.hit_regions = built.scene.hit_regions.with_corner_curve(App::corner_curve());
            let ui_build_ns = build_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            for action in built.actions {
                self.action_sink.send_action(action);
            }
            self.send_effects(built.effects, latest_input_ns, 0);
            self.scene_seq = self.scene_seq.wrapping_add(1).max(1);
            self.shared.telemetry.built_scene_seq.store(self.scene_seq, std::sync::atomic::Ordering::Release);
            self.app.on_scene_submitted(self.scene_seq);
            let platform = self.capture_platform(sc);
            let _ = self.comp_tx.send(CompMsg::Scene {
                #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Frame uses Arc across native threads while Wasm chrome handles are single-threaded"))]
                frame: Arc::new(crate::state::Frame {
                    content_gesture: built.content_gesture,
                    editor_edge_back: self.app.editor_edge_back(),
                    scene_seq: self.scene_seq,
                    configure_generation: self.configure_generation,
                    chrome_backdrop: built.chrome_backdrop,
                    glass_still: built.glass_still,
                    hides_content: built.hides_content,
                    covers_canvas: built.covers_canvas,
                    scene: built.scene,
                    platform,
                    direct_scroll_targets: built.direct_scroll_targets,
                }),
                motion: Box::new(built.motion),
                animating: built.animating,
                input_ns: latest_input_ns,
                ui_build_ns,
            });
            if !self.initialized {
                self.initialized = true;
                dirty.a11y = true;
            }
            if built.a11y_changed {
                dirty.a11y = true;
            }
            if ctk::async_results::take_invalidation() {
                self.dirty.rebuild = true;
                self.async_rewake = true;
            }
        }

        let sc = self.scale.max(0.5) as f32;
        let prev_tip = self.reconciler.applied().and_then(|s| s.tooltip_popup);
        let had_applied = self.reconciler.applied().is_some();
        let (parent_seq, submitted) = {
            let receipt = self.shared.ui.presented_hits();
            (receipt.scene_seq, receipt.platform.clone())
        };
        let platform = if self.scene_seq == parent_seq {
            Some(self.capture_platform(sc))
        } else {
            let presented = self.parent_platform.as_ref()
                .filter(|(seq, _)| *seq == parent_seq).map(|(_, platform)| Arc::clone(platform))
                .or(submitted);
            presented.map(|frame| self.capture_presented_pointer(frame, sc))
        };
        if let Some(platform) = platform {
            let previous_platform = self.parent_platform.replace((parent_seq, Arc::clone(&platform)));
            let diff = self.reconciler.reconcile(&platform.desired);

            if let Some(next) = diff.tooltip_popup {
                let slot = PopupSlot::Tooltip;
                match next {
                    Some(spec) => {
                        let scene = platform.popup(slot);
                        let old_scene = previous_platform.as_ref().and_then(|(_, p)| p.popup(slot));
                        let input_changed = old_scene.map(|s| &s.hit_regions) != scene.map(|s| &s.hit_regions);
                        let open_surface = input_changed || prev_tip.is_none_or(|p| spec.surface_changed(&p));
                        let rebuild_scene = open_surface || prev_tip.is_none_or(|p| spec.content_changed(&p));
                        if open_surface {
                            self.shell.send(ShellCmd::OpenPopup(PopupOpenSpec {
                                slot,
                                generation: spec.id,
                                input_region: scene.map(|s| s.hit_regions.clone()),
                                anchor_rect: spec.anchor_rect,
                                placed_origin: spec.placed_origin,
                                logical_size: spec.logical_size,
                                grab: spec.grab,
                                opened_input_ns: spec.opened_input_ns,
                            }));
                        }
                        if rebuild_scene
                            && let Some(scene) = scene
                        {
                            let _ = self.comp_tx.send(CompMsg::PopupScene {
                                slot,
                                generation: spec.id,
                                scene: scene.clone(),
                                opened_input_ns: spec.opened_input_ns,
                            });
                        }
                        dirty.a11y = true;
                    }
                    None => {
                        if let Some(prev_spec) = prev_tip {
                            self.shell.send(ShellCmd::ClosePopup {
                                slot,
                                generation: prev_spec.id,
                            });
                            dirty.a11y = true;
                        }
                    }
                }
            }

            if let Some(ime_opt) = diff.ime
                && (had_applied || ime_opt.is_some())
            {
                if let Some(ime) = &ime_opt {
                    self.last_keyboard_request = Some(ime.keyboard_request);
                    if ime.cursor_rect.width > 0.0 && ime.cursor_rect.height > 0.0 {
                        self.last_cursor_rect = Some(ime.cursor_rect);
                    }
                }
                self.shell.send(ShellCmd::SetImeState(ime_opt.unwrap_or_default()));
                dirty.a11y = true;
            }

            if let Some(next_cursor) = diff.cursor {
                self.shell.send(ShellCmd::SetCursor(next_cursor));
            }

        }

        let back_navigable = self.app.back_navigable();
        if self.last_back_navigable != Some(back_navigable) {
            self.last_back_navigable = Some(back_navigable);
            self.shell.send(ShellCmd::SetBackNavigable(back_navigable));
        }

        let gesture_exclusions = self.app.system_gesture_exclusions();
        if self.last_gesture_exclusions != gesture_exclusions {
            self.last_gesture_exclusions = gesture_exclusions.clone();
            self.shell.send(ShellCmd::SetSystemGestureExclusions(gesture_exclusions));
        }

        if let Some(system_bars) = self.app.system_bars()
            && self.last_system_bars != Some(system_bars)
        {
            self.last_system_bars = Some(system_bars);
            self.shell.send(ShellCmd::SetSystemBars(system_bars));
        }

        if std::mem::take(&mut self.a11y_activated) {
            self.a11y_tracker.reset();
        }
        let semantic_frame_ready = self.last_presented_scene_seq >= self.accessible_from
            && (self.scene_seq == 0 || self.last_presented_scene_seq != 0);
        if (dirty.a11y && semantic_frame_ready) || !self.a11y.is_active() {
            sync_accessibility_if_active(self.a11y.as_mut(), &mut self.a11y_tracker, || {
                let popup = self.parent_platform.as_ref().and_then(|(_, p)| p.popup_a11y.as_deref());
                self.app.build_frame_a11y(popup)
            });
        }

        self.answer_queries(now_ns);
    }

    fn next_wake(&mut self, _: u64) -> NextWake {
        let now_ns = self.shared.now_ns();
        let mut next = NextWake::after(now_ns);
        if let Some(deadline_ns) = self.app.next_timer_ns() {
            next.at(deadline_ns);
        }
        if std::mem::take(&mut self.async_rewake) {
            next.at(now_ns);
        }
        next
    }

    fn shutdown(&mut self, _: &mut Inbox<Self::Msg>) -> Closing {
        ControlFlow::Break(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ctk::MouseButton;
    use ctk_scene::{Rect, TransformId};

    const TEST_ROOT_NODE_ID: accesskit::NodeId = accesskit::NodeId(1);

    fn describe(msg: &UiMsg<u32, ()>) -> String {
        match msg {
            UiMsg::Snapshot(snapshot) => format!("snapshot {snapshot}"),
            UiMsg::Viewport(c) => format!("viewport {:?} {}", c.logical_size(), c.scale),
            UiMsg::Pointer { phase, source, position_logical, input_ns, input_seq, .. } => {
                format!("pointer {phase:?} {source:?} {position_logical:?} {input_ns} {input_seq}")
            }
            UiMsg::PointerHover { position_logical, input_ns, .. } => {
                format!("hover {position_logical:?} {input_ns}")
            }
            UiMsg::MenuPointerMotion { generation, position_logical } => {
                format!("menu {generation} {position_logical:?}")
            }
            UiMsg::Scroll { position_logical, delta_logical, input_ns, input_seq, .. } => {
                format!("scroll {position_logical:?} {delta_logical:?} {input_ns} {input_seq}")
            }
            UiMsg::ScrollSync { key, offset_y } => format!("sync {} {offset_y}", key.0),
            UiMsg::CompositorSettled { .. } => "settled".into(),
            _ => "other".into(),
        }
    }

    #[test]
    fn wheel_coalescing_keeps_the_presented_target_and_releases_every_pin() {
        let shared = SharedState::<u32>::default();
        let mut regions = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        regions.push(Rect::new(0.0, 0.0, 20.0, 20.0), true, None);
        let regions = regions.build();
        let mut messages = Vec::new();
        for (seq, x, publish) in [(1, 2.0, true), (1, 2.0, false), (1, 2.0, true), (1, 12.0, false), (2, 12.0, true)] {
            if publish { shared.ui.publish_presented_hits(seq, regions.clone()); }
            let pos = [x, 3.0];
            let presentation = shared.ui.pin_presented_scene_at(pos).unwrap();
            messages.push(UiMsg::<u32, ()>::from(crate::state::ShellUiMsg::Scroll {
                presentation: Some(presentation), position_logical: pos, delta_logical: [0., 1.], gesture: ctk::ScrollGesture::Detent,
                modifiers: KeyModifiers::default(), input_seq: 1, input_ns: 1,
            }));
        }
        let merged = crate::model::coalesce(messages);
        assert_eq!(merged.len(), 4);
        for (message, expected) in merged.into_iter().zip([2, 1, 1, 1]) {
            let UiMsg::Scroll { pins, presentation: Some(receipt), .. } = message else { unreachable!() };
            assert_eq!(pins, expected);
            shared.ui.unpin_scene(receipt.scene_seq, pins);
        }
        assert!(shared.ui.input_pins.lock().unwrap().is_empty());
    }

    #[test]
    fn ui_coalescing_merges_only_adjacent_messages_with_the_same_key() {
        let pointer = |phase, source, x, ns| UiMsg::Pointer {
            phase,
            source,
            position_logical: [x, 0.0],
            modifiers: KeyModifiers::default(),
            press_grant: None,
            presentation: None,
            input_ns: ns,
            input_seq: ns,
            window_leave: false,
            palm: ctk::PalmTouch::NONE,
            popup_state: ctk_scene::PopupPressState::NONE,
        };
        let touch_move = |id, x, ns| pointer(PointerPhase::Move, PointerSource::Touch { id }, x, ns);
        let scroll = |dy, ns| UiMsg::Scroll {
            presentation: None,
            pins: 0,
            position_logical: [5.0, 6.0],
            delta_logical: [0.0, dy],
            gesture: ctk::ScrollGesture::Detent,
            modifiers: KeyModifiers::default(),
            input_ns: ns,
            input_seq: ns,
        };
        let primary = PointerSource::Mouse { button: MouseButton::Primary };
        let secondary = PointerSource::Mouse { button: MouseButton::Secondary };
        let pen = PointerSource::Pen { tool_id: 4 };
        let out: Vec<String> = crate::model::coalesce(vec![
            pointer(PointerPhase::Down, primary, 1.0, 1),
            pointer(PointerPhase::Move, primary, 2.0, 3),
            pointer(PointerPhase::Move, primary, 3.0, 2),
            pointer(PointerPhase::Move, secondary, 4.0, 4),
            pointer(PointerPhase::Up, primary, 4.0, 5),
            pointer(PointerPhase::Move, pen, 5.0, 6),
            pointer(PointerPhase::Move, pen, 6.0, 7),
            scroll(12.0, 7),
            scroll(18.0, 6),
            UiMsg::Snapshot(Arc::new(1)),
            UiMsg::Snapshot(Arc::new(2)),
            UiMsg::Viewport(SurfaceConfigure { generation: 1, serial: 1, size: SurfaceSize::Logical([10, 20]), scale: 2.0, resizing: false, input_ns: 0, chrome: WindowChromeState::default(), rotation: Some(DisplayRotation::R0) }),
            UiMsg::Snapshot(Arc::new(3)),
            touch_move(1, 1.0, 10),
            touch_move(2, 2.0, 11),
            touch_move(1, 3.0, 12),
            touch_move(1, 4.0, 9),
            UiMsg::PointerHover {
                position_logical: Some([1.0, 1.0]),
                source: Some(primary),
                modifiers: KeyModifiers::default(),
                input_ns: 20,
            },
            UiMsg::PointerHover {
                position_logical: None,
                source: Some(primary),
                modifiers: KeyModifiers::default(),
                input_ns: 19,
            },
            UiMsg::PointerHover {
                position_logical: Some([2.0, 2.0]),
                source: Some(pen),
                modifiers: KeyModifiers::default(),
                input_ns: 21,
            },
            UiMsg::MenuPointerMotion { generation: 1, position_logical: [1.0, 1.0] },
            UiMsg::MenuPointerMotion { generation: 1, position_logical: [2.0, 2.0] },
            UiMsg::MenuPointerMotion { generation: 2, position_logical: [3.0, 3.0] },
            UiMsg::ScrollSync { key: ScrollAreaKey(1), offset_y: 1.0 },
            UiMsg::ScrollSync { key: ScrollAreaKey(1), offset_y: 2.0 },
            UiMsg::ScrollSync { key: ScrollAreaKey(2), offset_y: 3.0 },
            UiMsg::CompositorSettled { scene_seq: 0 },
            UiMsg::CompositorSettled { scene_seq: 0 },
        ])
        .iter()
        .map(describe)
        .collect();
        assert_eq!(
            out,
            [
                "pointer Down Mouse { button: Primary } [1.0, 0.0] 1 1",
                "pointer Move Mouse { button: Primary } [2.0, 0.0] 3 3",
                "pointer Move Mouse { button: Primary } [3.0, 0.0] 2 2",
                "pointer Move Mouse { button: Secondary } [4.0, 0.0] 4 4",
                "pointer Up Mouse { button: Primary } [4.0, 0.0] 5 5",
                "pointer Move Pen { tool_id: 4 } [5.0, 0.0] 6 6",
                "pointer Move Pen { tool_id: 4 } [6.0, 0.0] 7 7",
                "scroll [5.0, 6.0] [0.0, 30.0] 7 7",
                "snapshot 2",
                "viewport [10, 20] 2",
                "snapshot 3",
                "pointer Move Touch { id: 1 } [1.0, 0.0] 10 10",
                "pointer Move Touch { id: 2 } [2.0, 0.0] 11 11",
                "pointer Move Touch { id: 1 } [3.0, 0.0] 12 12",
                "pointer Move Touch { id: 1 } [4.0, 0.0] 9 9",
                "hover None 20",
                "hover Some([2.0, 2.0]) 21",
                "menu 1 [2.0, 2.0]",
                "menu 2 [3.0, 3.0]",
                "sync 1 2",
                "sync 2 3",
                "settled",
                "settled",
            ]
        );
    }

    struct MockA11y {
        active: bool,
        updates: Vec<accesskit::TreeUpdate>,
    }

    impl AccessibilityPlatform for MockA11y {
        fn is_active(&self) -> bool {
            self.active
        }
        fn update_tree(&mut self, update: accesskit::TreeUpdate) {
            self.updates.push(update);
        }
        fn set_root_bounds(&mut self, _width: f64, _height: f64) {}
        fn set_focused(&mut self, _focused: bool) {}
    }

    fn make_tree(slider_value: f64) -> accesskit::TreeUpdate {
        let mut root = accesskit::Node::new(accesskit::Role::Window);
        root.set_label("Test Window");
        let slider_id = accesskit::NodeId(2);
        let btn_id = accesskit::NodeId(3);
        root.set_children(vec![slider_id, btn_id]);

        let mut slider = accesskit::Node::new(accesskit::Role::Slider);
        slider.set_numeric_value(slider_value);

        let mut btn = accesskit::Node::new(accesskit::Role::Button);
        btn.set_label("Toggle");

        accesskit::TreeUpdate {
            nodes: vec![(TEST_ROOT_NODE_ID, root), (slider_id, slider), (btn_id, btn)],
            tree: Some(accesskit::TreeInfo::new(TEST_ROOT_NODE_ID)),
            tree_id: accesskit::TreeId::ROOT,
            focus: TEST_ROOT_NODE_ID,
        }
    }

    #[test]
    fn accessibility_builds_only_when_active_and_sends_changed_nodes_only() {
        let mut a11y = MockA11y {
            active: false,
            updates: Vec::new(),
        };
        let mut tracker = AccessibilityDeltaTracker::default();
        let mut builds = 0usize;

        sync_accessibility_if_active(&mut a11y, &mut tracker, || {
            builds += 1;
            make_tree(0.25)
        });
        assert_eq!(builds, 0);
        assert!(a11y.updates.is_empty());

        a11y.active = true;
        sync_accessibility_if_active(&mut a11y, &mut tracker, || {
            builds += 1;
            make_tree(0.25)
        });
        assert_eq!(builds, 1);
        assert_eq!(a11y.updates.len(), 1);
        assert!(a11y.updates[0].tree.is_some());
        assert_eq!(a11y.updates[0].nodes.len(), 3);

        sync_accessibility_if_active(&mut a11y, &mut tracker, || {
            builds += 1;
            make_tree(0.25)
        });
        assert_eq!(builds, 2);
        assert_eq!(a11y.updates.len(), 1);

        sync_accessibility_if_active(&mut a11y, &mut tracker, || {
            builds += 1;
            make_tree(0.75)
        });
        assert_eq!(builds, 3);
        assert_eq!(a11y.updates.len(), 2);
        assert!(a11y.updates[1].tree.is_none());
        assert_eq!(a11y.updates[1].nodes.len(), 1);
        assert_eq!(a11y.updates[1].nodes[0].0, accesskit::NodeId(2));

        a11y.active = false;
        sync_accessibility_if_active(&mut a11y, &mut tracker, || {
            builds += 1;
            make_tree(0.9)
        });
        assert_eq!(builds, 3);

        a11y.active = true;
        sync_accessibility_if_active(&mut a11y, &mut tracker, || {
            builds += 1;
            make_tree(0.9)
        });
        assert_eq!(builds, 4);
        assert_eq!(a11y.updates.len(), 3);
        assert!(a11y.updates[2].tree.is_some());
        assert_eq!(a11y.updates[2].nodes.len(), 3);
    }

    pub(crate) fn test_ui_channel<S: MaybeSend + MaybeSync + 'static, Q: MaybeSend + 'static>() -> (LoopSlot, UiSender<S, Q>, mpsc::Receiver<UiMsg<S, Q>>) {
        use crate::platform::LoopHost;
        ctk::style::text_measure::shared_resident_fonts().wait_until_ready();
        let slot = crate::platform::ThreadLoopHost::default().register(crate::platform::UI_STAGE, "ctk-ui").unwrap();
        let (tx, rx) = ctk_loop::channel(slot.waker.clone());
        (slot, tx, rx)
    }

    struct NoopWaker;
    impl crate::platform::LoopWaker for NoopWaker {
        fn wake(&self) {}
        fn wait_until(&self, _deadline_ns: Option<u64>) {}
    }

    #[derive(Default)]
    struct RecordingSink {
        actions: std::sync::Mutex<Vec<&'static str>>,
    }

    impl ActionSink<&'static str> for RecordingSink {
        fn send_action(&self, action: &'static str) {
            self.actions.lock().unwrap().push(action);
        }
        fn on_request_close(&self) {}
    }

    #[derive(Default)]
    struct RecordingShell {
        cmds: std::sync::Mutex<Vec<&'static str>>,
        cursors: std::sync::Mutex<Vec<CursorIcon>>,
        closed_popups: std::sync::Mutex<Vec<(PopupSlot, u64)>>,
        opened_popups: std::sync::Mutex<Vec<PopupOpenSpec>>,
        exclusions: std::sync::Mutex<Vec<Vec<Rect>>>,
        system_bars: std::sync::Mutex<Vec<crate::state::SystemBars>>,
        ime: std::sync::Mutex<Vec<ImeCursorState>>,
        presented_samples: std::sync::Mutex<Vec<(u64, u64, u64)>>,
    }

    impl ShellHandle for RecordingShell {
        fn send(&self, cmd: ShellCmd) {
            let tag = match cmd {
                ShellCmd::Minimize => "minimize",
                ShellCmd::OpenPopup(s) => {
                    let PopupSlot::Tooltip = s.slot;
                    self.opened_popups.lock().unwrap().push(s);
                    "open_tooltip"
                }
                ShellCmd::ClosePopup { slot, generation } => {
                    let PopupSlot::Tooltip = slot;
                    self.closed_popups.lock().unwrap().push((slot, generation));
                    "close_tooltip"
                }
                ShellCmd::SetImeState(state) => {
                    self.ime.lock().unwrap().push(state);
                    "ime"
                }
                ShellCmd::SetCursor(icon) => {
                    self.cursors.lock().unwrap().push(icon.idle);
                    "cursor"
                }
                ShellCmd::SetSystemGestureExclusions(rects) => {
                    self.exclusions.lock().unwrap().push(rects);
                    "exclusions"
                }
                ShellCmd::SetSystemBars(bars) => {
                    self.system_bars.lock().unwrap().push(bars);
                    "system_bars"
                }
                ShellCmd::RequestClose => "request_close",
                ShellCmd::BackUnhandled => "back_unhandled",
                _ => "other",
            };
            self.cmds.lock().unwrap().push(tag);
        }
        fn stop(&self) {}
        fn note_presented_snapshot(&self, snapshot: &Arc<crate::state::PresentedHitSnapshot>) {
            self.presented_samples.lock().unwrap().push((snapshot.geometry_generation, snapshot.scene_seq, snapshot.sample_seq));
        }
    }

    pub(crate) enum ToyQuery {
        Ping,
        Inline,
        SetCursor(CursorIcon),
        SetExclusions(Vec<Rect>),
        SetSystemBars(Option<crate::state::SystemBars>),
        ArmTimer(Option<u64>),
        BoxRect(mpsc::Sender<Option<[f32; 4]>>),
        RelayoutTooltip(Rect),
        ReplaceTooltip(u64),
        SetAnimating(bool),
    }

    pub(crate) struct ToyApp {
        inputs: Arc<std::sync::Mutex<Vec<&'static str>>>,
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        timer_ticks: Arc<std::sync::Mutex<Vec<u64>>>,
        presented_pointer: Arc<std::sync::Mutex<Option<[f32; 2]>>>,
        popup_id: Option<u64>,
        tooltip_id: Option<u64>,
        tooltip_anchor: Option<Rect>,
        popup_anchor: Rect,
        popup_content_rev: u64,
        close_tooltip_on_snapshot: Option<u32>,
        open_popup_on_snapshot: Option<u32>,
        ime_enabled: bool,
        ime_request: u64,
        ime_text: String,
        ime_rect: Rect,
        ime_calls: Arc<std::sync::atomic::AtomicUsize>,
        scroll_offset: f32,
        animating: bool,
        cursor: CursorIcon,
        exclusions: Vec<Rect>,
        system_bars: Option<crate::state::SystemBars>,
        timer_deadline_ns: Option<u64>,
        timer_notify: Option<mpsc::Sender<u64>>,
    }

    impl ToyApp {
        pub(crate) fn new() -> Self {
            Self {
                inputs: Default::default(),
                events: Default::default(),
                timer_ticks: Default::default(),
                presented_pointer: Default::default(),
                popup_id: None,
                tooltip_id: None,
                tooltip_anchor: None,
                popup_anchor: Rect::new(0.0, 0.0, 40.0, 20.0),
                popup_content_rev: 1,
                close_tooltip_on_snapshot: None,
                open_popup_on_snapshot: None,
                ime_enabled: false,
                ime_request: 0,
                ime_text: String::new(),
                ime_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
                ime_calls: Default::default(),
                scroll_offset: 0.0,
                animating: false,
                cursor: CursorIcon::Default,
                exclusions: Vec::new(),
                system_bars: None,
                timer_deadline_ns: None,
                timer_notify: None,
            }
        }
    }

    impl CtkApp for ToyApp {
        type Snapshot = u32;
        type Action = &'static str;
        type Query = ToyQuery;

        fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate {
            make_tree(0.0)
        }

        fn handle_input(&mut self, input: AppInput) -> InputOutcome<&'static str> {
            let (tag, out) = match input {
                AppInput::Pointer { phase: PointerPhase::Up, source: PointerSource::Touch { .. }, pos, .. } if pos[0] < 0.0 => {
                    self.ime_enabled = true;
                    self.ime_request += 1;
                    self.ime_rect = if pos[0] < -1.5 { Rect::new(0.0, 0.0, 0.0, 0.0) } else { Rect::new(120.0, 80.0, 2.0, 20.0) };
                    ("touch", InputOutcome { dirty: AppDirty { rebuild: true, ..Default::default() }, ..Default::default() })
                }
                AppInput::Pointer { source: PointerSource::Touch { .. }, .. } => ("touch", InputOutcome::default()),
                AppInput::Pointer { phase: PointerPhase::Down, .. } => {
                    (
                        "pointer",
                        InputOutcome {
                            ops: vec![
                                OutcomeOp::Effect(Effect::CancelFling(ScrollAreaKey(5))),
                                OutcomeOp::Action("pointer_down"),
                                OutcomeOp::WindowCommand(WindowCommand::Minimize),
                            ],
                            consumed: true,
                            ..Default::default()
                        },
                    )
                }
                AppInput::Pointer { .. } => {
                    (
                        "pointer",
                        InputOutcome {
                            ..Default::default()
                        },
                    )
                }
                AppInput::PointerSecondary { .. } => {
                    self.popup_id = Some(1);
                    self.popup_content_rev += 1;
                    ("secondary", InputOutcome::default())
                }
                AppInput::PointerHover { pos, .. } => {
                    self.cursor = if pos.is_some() { CursorIcon::Text } else { CursorIcon::Default };
                    self.tooltip_anchor = pos.map(|p| Rect::new(p[0], p[1], 40., 20.));
                    self.tooltip_id = pos.map(|_| 90);
                    ("hover", InputOutcome::default())
                },
                AppInput::PenButton { .. } => ("pen_button", InputOutcome::default()),
                AppInput::Scroll { delta, .. } => {
                    self.scroll_offset = (self.scroll_offset + delta[1]).clamp(0.0, 80.0);
                    (
                        "scroll",
                        InputOutcome {
                            ops: vec![OutcomeOp::Effect(Effect::ScrollTo(
                                ScrollAreaKey(5),
                                self.scroll_offset,
                            ))],
                            ..Default::default()
                        },
                    )
                }
                AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(0x61)), .. } => ("key_release", InputOutcome::default()),
                AppInput::Key { key: ctk::KeyEvent::Press { key, .. }, .. } if key.keysym == ctk::text_edit::KEYSYM_ESCAPE => {
                    let dismissed = self.popup_id.take().is_some();
                    ("escape", InputOutcome { consumed: dismissed, dirty: AppDirty { rebuild: dismissed, ..Default::default() }, ..Default::default() })
                }
                AppInput::Key { .. } => (
                    "key",
                    InputOutcome { ops: vec![OutcomeOp::Action("key")], ..Default::default() },
                ),
                AppInput::BackGesture { phase, .. } => {
                    let dismissed = matches!(phase, BackGesturePhase::Committed | BackGesturePhase::CommittedImmediate)
                        && self.popup_id.take().is_some();
                    ("back_gesture", InputOutcome { consumed: dismissed, ..Default::default() })
                }
                AppInput::Ime { ime, .. } => {
                    self.ime_enabled = true;
                    if let Some(text) = ime.commit {
                        self.ime_text.push_str(&text);
                    }
                    ("ime", InputOutcome::default())
                }
                AppInput::PasteText { .. } | AppInput::Drop { .. } => ("transfer", InputOutcome::default()),
                AppInput::MenuGesture { .. } => ("menu_gesture", InputOutcome::default()),
                AppInput::MenuMotion { .. } => {
                    self.popup_content_rev += 1;
                    ("menu_motion", InputOutcome::default())
                }
                AppInput::MenuClick { .. } => (
                    "menu_click",
                    InputOutcome {
                        ops: vec![OutcomeOp::Action("menu_click")],
                        ..Default::default()
                    },
                ),
                AppInput::PopupDismissed { .. } => {
                    self.tooltip_id = None;
                    self.tooltip_anchor = None;
                    ("popup_dismissed", AppDirty { a11y: true, ..Default::default() }.into())
                }
                AppInput::SurfacesDismissed { ids, .. } => {
                    if self.popup_id.is_some_and(|id| ids.contains(&ctk_scene::SurfaceId::menu(id))) {
                        self.popup_id = None;
                        ("menu_dismissed", AppDirty { rebuild: true, a11y: true }.into())
                    } else {
                        ("surfaces_dismissed", InputOutcome::default())
                    }
                }
                AppInput::EdgeClaimBegin { .. } => ("edge_claim_begin", InputOutcome::default()),
                AppInput::WindowFocus { .. } => ("window_focus", InputOutcome::default()),
                AppInput::ContentFocus { .. } => ("content_focus", InputOutcome::default()),
                AppInput::AccessibilityAction { .. } => (
                    "a11y_action",
                    InputOutcome { ops: vec![OutcomeOp::Action("a11y")], ..Default::default() },
                ),
                AppInput::TimerTick { now_ns } => {
                    self.timer_deadline_ns = None;
                    self.timer_ticks.lock().unwrap().push(now_ns);
                    if let Some(tx) = &self.timer_notify {
                        let _ = tx.send(now_ns);
                    }
                    ("timer_tick", InputOutcome::default())
                }
            };
            self.inputs.lock().unwrap().push(tag);
            out
        }

        fn notify(&mut self, event: AppEvent<u32, ToyQuery>) -> NotifyOutcome<&'static str> {
            let (tag, out) = match event {
                AppEvent::Snapshot { snapshot, .. } => {
                    self.animating = true;
                    if self.close_tooltip_on_snapshot == Some(*snapshot) {
                        self.tooltip_id = None;
                        self.tooltip_anchor = None;
                    }
                    if self.open_popup_on_snapshot == Some(*snapshot) {
                        self.popup_id = Some(u64::from(*snapshot));
                        self.popup_content_rev += 1;
                    }
                    ("snapshot", NotifyOutcome::rebuild(true))
                }
                AppEvent::WindowChrome(_) => ("window_chrome", NotifyOutcome::rebuild(true)),
                AppEvent::TextureReleased { .. } => ("texture_released", NotifyOutcome::rebuild(true)),
                AppEvent::TextureReady { .. } => ("texture_ready", NotifyOutcome::rebuild(true)),
                AppEvent::ScrollOffsetSync { key, offset_y } => {
                    self.scroll_offset = offset_y.clamp(0.0, 80.0);
                    (
                        "scroll_sync",
                        NotifyOutcome {
                            dirty: AppDirty { rebuild: true, ..Default::default() },
                            scroll_sync: Some((key, self.scroll_offset)),
                            ..Default::default()
                        },
                    )
                }
                AppEvent::ScenePresented { pointer, .. } => {
                    let pos = pointer.map(|sample| sample.pos);
                    let moved = std::mem::replace(&mut *self.presented_pointer.lock().unwrap(), pos) != pos;
                    (if moved { "scene_presented_hover" } else { "scene_presented" }, NotifyOutcome::rebuild(moved))
                }
                AppEvent::CompositorSettled { .. } => {
                    ("compositor_settled", NotifyOutcome::rebuild(true))
                }
                AppEvent::AnimationTick => {
                    ("animation_tick", NotifyOutcome::rebuild(self.animating))
                }
                AppEvent::Platform(_) => ("platform", NotifyOutcome::default()),
                AppEvent::Custom { query: ToyQuery::Ping, .. } => {
                    ("custom", NotifyOutcome::rebuild(true))
                }
                AppEvent::Custom { query: ToyQuery::Inline, .. } => {
                    ("inline", NotifyOutcome::rebuild(true))
                }
                AppEvent::Custom { query: ToyQuery::SetCursor(icon), .. } => {
                    self.cursor = icon;
                    ("set_cursor", NotifyOutcome::default())
                }
                AppEvent::Custom { query: ToyQuery::SetExclusions(rects), .. } => {
                    self.exclusions = rects;
                    ("set_exclusions", NotifyOutcome::default())
                }
                AppEvent::Custom { query: ToyQuery::SetSystemBars(bars), .. } => {
                    self.system_bars = bars;
                    ("set_system_bars", NotifyOutcome::default())
                }
                AppEvent::Custom { query: ToyQuery::ArmTimer(deadline), .. } => {
                    self.timer_deadline_ns = deadline;
                    ("arm_timer", NotifyOutcome::default())
                }
                AppEvent::Custom { query: ToyQuery::BoxRect(reply), .. } => {
                    let _ = reply.send(Some([1.0, 2.0, 3.0, 4.0]));
                    return NotifyOutcome::default();
                }
                AppEvent::Custom { query: ToyQuery::RelayoutTooltip(rect), .. } => {
                    self.tooltip_anchor = Some(rect);
                    ("relayout_tooltip", NotifyOutcome::default())
                }
                AppEvent::Custom { query: ToyQuery::ReplaceTooltip(id), .. } => {
                    self.tooltip_id = Some(id);
                    if self.tooltip_anchor.is_none() {
                        self.tooltip_anchor = Some(self.popup_anchor);
                    }
                    self.popup_content_rev += 1;
                    ("replace_tooltip", NotifyOutcome::default())
                }
                AppEvent::Custom { query: ToyQuery::SetAnimating(animating), .. } => {
                    self.animating = animating;
                    ("set_animating", NotifyOutcome::rebuild(true))
                }
            };
            self.events.lock().unwrap().push(tag);
            out
        }

        fn build_scene(&mut self, vp: [f32; 2], scale: f32, _now_ns: u64) -> BuiltAppScene<&'static str> {
            self.events.lock().unwrap().push("build");
            let mut scene = SceneTransaction::empty(Size::new(vp[0], vp[1]), scale);
            let tx = scene.transforms.push(Some(TransformId::ROOT), [0., 0.], [1., 1.]);
            let scroll_id = crate::state::push_test_scroll(&mut scene.scrolls, tx);
            scene.scrolls.get_mut(scroll_id).unwrap().offset.base = [0., self.scroll_offset];
            if let Some(id) = self.popup_id {
                scene.hit_regions.4 = Some(ctk_scene::PresentedMenu {
                    generation: id,
                    panes: Arc::from([ctk_scene::PresentedMenuPane {
                        id,
                        rows_id: 1,
                        outline: ctk_scene::PopupOutline::rectangular(self.popup_anchor),
                        rows: Arc::from([]),
                    }]),
                });
                scene.hit_regions = scene.hit_regions.with_surfaces(
                    Arc::from([ctk_scene::SurfaceEntry {
                        id: ctk_scene::SurfaceId::menu(id),
                        parent: None,
                        preset: ctk_scene::SurfacePreset::POPUP_MODAL,
                        steered_by: ctk_scene::SteerKeys::EMPTY,
                    }]),
                    8.0,
                );
            }
            BuiltAppScene {
                content_gesture: None,
                chrome_backdrop: None,
                scene,
                motion: CompositorMotionState::new(),
                actions: vec!["built"],
                effects: Vec::new(),
                direct_scroll_targets: vec![DirectScrollTarget {
                    key: ScrollAreaKey(5),
                    scroll_id,
                    viewport_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
                    offset_y: self.scroll_offset,
                    max_scroll_y: 80.0, axis: ctk::GestureAxis::Vertical,
                }],
                animating: self.animating,
                glass_still: None,
                hides_content: false,
                covers_canvas: false,
                ime_active: self.ime_enabled,
                a11y_changed: false,
            }
        }

        fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate {
            self.events.lock().unwrap().push("a11y_tree");
            make_tree(1.0)
        }

        fn active_popup(&self, slot: PopupSlot, scale: f32) -> Option<PopupSurfaceSpec> {
            let PopupSlot::Tooltip = slot;
            let id = self.tooltip_id?;
            let anchor_rect = self.tooltip_anchor?;
            Some(PopupSurfaceSpec {
                id,
                anchor_rect,
                placed_origin: None,
                logical_size: [40, 20],
                grab: false,
                opened_input_ns: 10,
                content_rev: self.popup_content_rev,
                scale_bits: scale.to_bits(),
            })
        }

        fn live_surface_ids(&self) -> Option<Vec<ctk_scene::SurfaceId>> {
            Some(self.popup_id.into_iter().map(ctk_scene::SurfaceId::menu).collect())
        }

        fn build_popup_scene(&mut self, slot: PopupSlot, scale: f32) -> Option<SceneTransaction> {
            self.active_popup(slot, scale).map(|p| {
                let mut scene = SceneTransaction::empty(Size::new(p.logical_size[0] as f32, p.logical_size[1] as f32), scale);
                Arc::make_mut(&mut scene.display_list).commands.push(ctk_scene::DrawCmd::QuadSdf {
                    rect: Rect::new(0.0, 0.0, p.logical_size[0] as f32, 28.0),
                    radii: ctk_scene::Radii::ZERO,
                    shape: ctk_scene::ShapeKind::default(),
                    fill: [p.content_rev as f32, 0.0, 0.0, 1.0],
                    border_color: [0.0; 4],
                    border_width: 0.0,
                    transform: TransformId::ROOT,
                    clip: None,
                    effect: ctk_scene::EffectId::ROOT,
                });
                scene
            })
        }

        fn ime_keyboard_request(&self) -> Option<u64> {
            self.ime_enabled.then_some(self.ime_request)
        }

        fn ime_state(&mut self) -> ImeCursorState {
            self.ime_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            ImeCursorState {
                enabled: self.ime_enabled,
                keyboard_request: self.ime_request,
                surrounding_text: self.ime_text.clone(),
                cursor_rect: self.ime_rect,
                ..Default::default()
            }
        }

        fn cursor_decision(&self) -> ctk::CursorDecision {
            ctk::CursorDecision::uniform(self.cursor)
        }

        fn next_timer_ns(&self) -> Option<u64> {
            self.timer_deadline_ns
        }

        fn system_gesture_exclusions(&self) -> Vec<Rect> {
            self.exclusions.clone()
        }

        fn system_bars(&self) -> Option<crate::state::SystemBars> {
            self.system_bars
        }
    }

    pub(crate) fn sync_ui_barrier(tx: &UiSender<u32, ToyQuery>) -> Option<[f32; 4]> {
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(UiMsg::App(ToyQuery::BoxRect(reply_tx), Delivery::AfterRender)).unwrap();
        reply_rx.recv().unwrap()
    }

    pub(crate) struct ToyUiHarness {
        pub(crate) ui_tx: UiSender<u32, ToyQuery>,
        pub(crate) comp_rx: mpsc::Receiver<CompMsg>,
        pub(crate) events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        pub(crate) handle: Box<dyn ShellJoin>,
    }

    pub(crate) fn spawn_toy_ui(shared: Arc<SharedState<u32>>) -> ToyUiHarness {
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let events = Arc::clone(&app.events);
        let handle = start_ui_loop(
            ui_slot, app, shared, ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        ).unwrap();
        ToyUiHarness { ui_tx, comp_rx, events, handle }
    }

    #[test]
    fn every_build_resolves_the_pointer_against_the_presented_scene_first_even_when_nothing_new_was_presented() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let events = Arc::clone(&app.events);
        let handle = start_ui_loop(
            ui_slot,
            app, shared.clone(), ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let first = comp_rx.try_iter().find_map(|msg| match msg { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).unwrap();
        shared.ui.present_frame(&first);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: first.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let order = || events.lock().unwrap().iter().copied().filter(|event| matches!(*event, "scene_presented" | "build")).collect::<Vec<_>>();
        let before = order().len();
        for snapshot in [2, 3] {
            ui_tx.send(UiMsg::Snapshot(Arc::new(snapshot))).unwrap();
            let _ = sync_ui_barrier(&ui_tx);
        }
        assert_eq!(order()[before..], ["scene_presented", "build", "scene_presented", "build"],
            "a popup closing or any other change under a still pointer is built with hover resolved from the current pointer");
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn compositor_scroll_sample_updates_accessibility_without_new_scene() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let events = Arc::clone(&app.events);
        let handle = start_ui_loop(
            ui_slot,
            app, shared.clone(), ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: true, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let first = comp_rx.try_iter().find_map(|msg| match msg { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).unwrap();
        shared.ui.present_frame(&first);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: first.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let count = |tag| events.lock().unwrap().iter().filter(|event| **event == tag).count();
        let (presentation_count, tree_count) = (count("scene_presented"), count("a11y_tree"));
        let mut working = first.scene.clone();
        let mut motion = CompositorMotionState::new();
        motion.set_scroll_offset(first.direct_scroll_targets[0].scroll_id, 40.);
        motion.apply_and_step(100, &mut working);
        assert!(shared.ui.present_frame_sampled(&first, &working.scrolls, &working.transforms));
        assert!(!shared.ui.present_frame_sampled(&first, &working.scrolls, &working.transforms));
        assert_eq!(shared.ui.presented_hits().scroll_offsets.as_ref(), &[ctk::PresentedScroll { key: ScrollAreaKey(5), offset_y: 40., coasting: false }]);
        assert!(shared.ui.present_frame_with_motion(&first, &working.scrolls, &working.transforms, |k| k == ScrollAreaKey(5)));
        assert!(!shared.ui.present_frame_with_motion(&first, &working.scrolls, &working.transforms, |k| k == ScrollAreaKey(5)));
        assert_eq!(shared.ui.presented_hits().scroll_offsets.as_ref(), &[ctk::PresentedScroll { key: ScrollAreaKey(5), offset_y: 40., coasting: true }]);
        assert!(shared.ui.present_frame_with_motion(&first, &working.scrolls, &working.transforms, |_| false));
        assert_eq!(shared.ui.presented_hits().scroll_offsets.as_ref(), &[ctk::PresentedScroll { key: ScrollAreaKey(5), offset_y: 40., coasting: false }]);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: first.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(count("scene_presented"), presentation_count + 1);
        assert_eq!(count("a11y_tree"), tree_count + 1);
        assert_eq!(shared.ui.presented_scene_seq(), first.scene_seq);
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn compositor_transform_sample_updates_hits_and_accessibility_without_new_scene() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let events = Arc::clone(&app.events);
        let handle = start_ui_loop(
            ui_slot,
            app, shared.clone(), ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: true, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let mut first = comp_rx.try_iter().find_map(|msg| match msg { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).unwrap();
        let frame_mut = Arc::get_mut(&mut first).unwrap();
        let tx = frame_mut.scene.transforms.push(Some(TransformId::ROOT), [395.0, 0.0], [1.0, 1.0]);
        frame_mut.scene.transforms.resolve();
        let mut regions = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        regions.push(ctk_scene::Rect::new(0.0, 0.0, 395.0, 44.0), true, None);
        frame_mut.scene.hit_regions = regions.build().with_transform_bands(vec![(
            ctk_scene::TransformClipBand::new(0, 1, tx, ctk_scene::Rect::new(0.0, 0.0, 395.0, 400.0)),
            [395.0, 0.0],
        )]);
        shared.ui.present_frame(&first);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: first.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(shared.ui.presented_hits().opaque_hit_at([205.0, 22.0], false).is_none());
        let count = |tag| events.lock().unwrap().iter().filter(|event| **event == tag).count();
        let (presentation_count, tree_count) = (count("scene_presented"), count("a11y_tree"));

        let mut working = first.scene.clone();
        let mut motion = CompositorMotionState::new();
        motion.push_declared_translation(ctk::DeclaredTranslation {
            key: 77,
            transform: tx,
            from: [395.0, 0.0],
            to: [0.0, 0.0],
            damage: ctk_scene::Rect::new(0.0, 0.0, 395.0, 400.0),
            transition: ctk::Transition::new(
                ctk::AnimProp::Translation,
                ctk::Curve::Smoothstep,
                std::time::Duration::from_millis(200),
            ),
            started_ns: 0,
        });
        let mut live = CompositorMotionState::new();
        live.sync_from(&motion);
        let _ = live.apply_and_step(100_000_000, &mut working);
        assert!(shared.ui.present_frame_sampled(&first, &working.scrolls, &working.transforms));
        assert!(!shared.ui.present_frame_sampled(&first, &working.scrolls, &working.transforms));
        assert!(shared.ui.presented_hits().opaque_hit_at([205.0, 22.0], false).is_some());
        assert!(shared.ui.presented_hits().opaque_hit_at([10.0, 22.0], false).is_none());
        ui_tx.send(UiMsg::ScenePresented { scene_seq: first.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(count("scene_presented"), presentation_count + 1);
        assert_eq!(count("a11y_tree"), tree_count + 1);
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn back_closes_the_open_popup_first_and_leaves_only_when_nothing_is_open() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let shell = Arc::new(RecordingShell::default());
        let app = ToyApp::new();
        let inputs = Arc::clone(&app.inputs);
        let handle = start_ui_loop(ui_slot, app, Arc::clone(&shared), ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: true, updates: Vec::new() })), Arc::new(RecordingSink::default()), shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default())).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx.send(UiMsg::PointerSecondary {
            source: PointerSource::Mouse { button: MouseButton::Secondary }, position_logical: [12.0, 14.0],
            modifiers: KeyModifiers::default(), presentation: None, input_ns: 120,
            popup_state: ctk_scene::PopupPressState::NONE,
        }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let unhandled_backs = || shell.cmds.lock().unwrap().iter().filter(|cmd| **cmd == "back_unhandled").count();
        ui_tx.send(UiMsg::Back { input_ns: 130 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(unhandled_backs(), 0, "Back with a popup open closes the popup and keeps the window");
        assert!(inputs.lock().unwrap().contains(&"back_gesture"), "Back routes through BackGesture::Committed");
        ui_tx.send(UiMsg::Back { input_ns: 140 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(unhandled_backs(), 1, "Back with nothing open reports unhandled back to the shell");
        ui_tx.send(UiMsg::PointerSecondary {
            source: PointerSource::Mouse { button: MouseButton::Secondary }, position_logical: [12.0, 14.0],
            modifiers: KeyModifiers::default(), presentation: None, input_ns: 145,
            popup_state: ctk_scene::PopupPressState::NONE,
        }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx.send(UiMsg::BackGesture { phase: BackGesturePhase::Committed, input_ns: 150 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(unhandled_backs(), 1, "Committed BackGesture with a popup open closes the popup");
        ui_tx.send(UiMsg::BackGesture { phase: BackGesturePhase::Committed, input_ns: 160 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(unhandled_backs(), 2, "Unhandled committed back gesture reports back_unhandled");
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn modifier_state_reaches_the_app_as_one_held_key_until_the_window_loses_focus() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let inputs = Arc::clone(&app.inputs);
        let handle = start_ui_loop(ui_slot, app, Arc::clone(&shared), ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: true, updates: Vec::new() })), Arc::new(RecordingSink::default()),
            Arc::new(RecordingShell::default()), Arc::new(crate::services::UnsupportedServices::default())).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let keys = || inputs.lock().unwrap().iter().filter(|tag| **tag == "key").count();
        let alt = ctk::KeyEvent::Modifiers(KeyModifiers { alt: true, ..KeyModifiers::default() });
        for (msg, expected) in [(UiMsg::Key { key: alt.clone(), input_ns: 10 }, 2), (UiMsg::Key { key: alt.clone(), input_ns: 20 }, 3),
            (UiMsg::WindowFocus(false), 3), (UiMsg::Key { key: alt, input_ns: 30 }, 5)] {
            ui_tx.send(msg).unwrap();
            let _ = sync_ui_barrier(&ui_tx);
            assert_eq!(keys(), expected);
        }
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn toy_ctk_app_handles_all_app_input_and_app_event_variants() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp_tx, Arc::new(NoopWaker));
        let sink = Arc::new(RecordingSink::default());
        let shell = Arc::new(RecordingShell::default());
        let app = ToyApp::new();
        let inputs = Arc::clone(&app.inputs);
        let events = Arc::clone(&app.events);
        let handle = start_ui_loop(
            ui_slot,
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            comp_tx,
            Box::new(|_, _, _| Box::new(MockA11y { active: true, updates: Vec::new() })),
            sink.clone(),
            shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();

        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        assert_eq!(sync_ui_barrier(&ui_tx), Some([1.0, 2.0, 3.0, 4.0]));
        let first = comp_rx.try_iter().find_map(|msg| match msg {
            CompMsg::Scene { frame, .. } => Some(frame),
            _ => None,
        }).expect("initial workspace frame");
        assert!(shared.ui.direct_scrolls.lock().unwrap().targets.is_empty());
        assert!(!events.lock().unwrap().contains(&"a11y_tree"));
        shared.ui.present_frame(&first);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: first.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);

        ui_tx.send(UiMsg::Pointer {
            phase: PointerPhase::Down,
            source: PointerSource::Mouse { button: MouseButton::Primary },
            position_logical: [10.0, 20.0],
            modifiers: KeyModifiers::default(),
            press_grant: None,
            presentation: None,
            input_ns: 100,
            input_seq: 1,
            window_leave: false,
            palm: ctk::PalmTouch::NONE,
            popup_state: ctk_scene::PopupPressState::NONE,
        }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx.send(UiMsg::Pointer {
            phase: PointerPhase::Up,
            source: PointerSource::Mouse { button: MouseButton::Primary },
            position_logical: [10.0, 20.0],
            modifiers: KeyModifiers::default(),
            press_grant: None,
            presentation: None,
            input_ns: 110,
            input_seq: 2,
            window_leave: false,
            palm: ctk::PalmTouch::NONE,
            popup_state: ctk_scene::PopupPressState::NONE,
        }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        for msg in [
            UiMsg::PointerSecondary {
                source: PointerSource::Mouse { button: MouseButton::Secondary },
                position_logical: [12.0, 14.0],
                modifiers: KeyModifiers::default(),
                presentation: None,
                input_ns: 120,
                popup_state: ctk_scene::PopupPressState::NONE,
            },
            UiMsg::MenuPointerMotion {
                generation: 1,
                position_logical: [20.0, 30.0],
            },
        ] {
            ui_tx.send(msg).unwrap();
            let _ = sync_ui_barrier(&ui_tx);
        }
        for msg in [
            UiMsg::MenuPointerClick {
                generation: 1,
                rows_id: 1,
                row: None,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                position_logical: [20.0, 30.0],
                input_ns: 130,
            },
            UiMsg::SurfacesDismissed { ids: Arc::from([ctk_scene::SurfaceId::menu(1)]), dismiss_seq: 0, input_ns: 0 },
            UiMsg::PointerHover {
                position_logical: Some([5.0, 6.0]),
                source: Some(PointerSource::Mouse { button: MouseButton::Primary }),
                modifiers: KeyModifiers::default(),
                input_ns: 140,
            },
            UiMsg::PointerHover {
                position_logical: None,
                source: Some(PointerSource::Mouse { button: MouseButton::Primary }),
                modifiers: KeyModifiers::default(),
                input_ns: 145,
            },
            UiMsg::Pointer {
                source: PointerSource::Touch { id: 7 },
                modifiers: KeyModifiers::default(),
                phase: PointerPhase::Down,
                position_logical: [15.0, 25.0],
                press_grant: None,
                presentation: None,
                input_ns: 150,
                input_seq: 3,
                window_leave: false,
                palm: ctk::PalmTouch::NONE,
                popup_state: ctk_scene::PopupPressState::NONE,
            },
            UiMsg::Scroll {
                presentation: None,
                pins: 0,
                position_logical: [15.0, 25.0],
                delta_logical: [0.0, 24.0],
                gesture: ctk::ScrollGesture::Detent,
                modifiers: KeyModifiers::default(),
                input_ns: 160,
                input_seq: 4,
            },
            UiMsg::Key { key: ctk::KeyPress { keysym: b'a' as u32, utf8: "a".into(), modifiers: ctk::KeyModifiers::default() }.into(), input_ns: 170 },
            UiMsg::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(b'a' as u32)), input_ns: 171 },
            UiMsg::Ime { ime: ImeEvent { commit: Some("x".into()), ..Default::default() }, input_ns: 180 },
            UiMsg::WindowFocus(false),
            UiMsg::ContentFocus,
            UiMsg::AccessibilityAction(accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: TEST_ROOT_NODE_ID,
                data: None,
            }),
            UiMsg::WindowChrome(WindowChromeState::default()),
            UiMsg::TextureReady { key: TextureKey { namespace: 1, id: 2, sub_id: 0, revision: 1 }, texture_id: 99 },
            UiMsg::ScrollSync { key: ScrollAreaKey(5), offset_y: 999.0 },
            UiMsg::App(ToyQuery::Inline, Delivery::Inline),
            UiMsg::CompositorSettled { scene_seq: 0 },
            UiMsg::AnimationTick { scene_seq: 0 },
            UiMsg::App(ToyQuery::Ping, Delivery::BeforeRender),
        ] {
            ui_tx.send(msg).unwrap();
        }
        let _ = sync_ui_barrier(&ui_tx);

        let mut comp_msgs: Vec<_> = comp_rx.try_iter().collect();
        let last = comp_msgs.iter().rev().find_map(|msg| match msg {
            CompMsg::Scene { frame, .. } => Some(frame),
            _ => None,
        }).expect("input submitted a new workspace frame");
        let prior_semantic_reads = events.lock().unwrap().iter().filter(|tag| **tag == "a11y_tree").count();
        shared.ui.present_frame(last);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: last.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(events.lock().unwrap().iter().filter(|tag| **tag == "a11y_tree").count() > prior_semantic_reads);
        let scroll_targets = shared.ui.direct_scrolls.lock().unwrap().targets.clone();
        assert_eq!(scroll_targets.len(), 1);
        assert!((scroll_targets[0].offset_y - 80.0).abs() < 1e-4);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();

        let recorded_inputs = inputs.lock().unwrap().clone();
        for tag in [
            "pointer", "secondary", "menu_motion", "menu_click", "menu_dismissed", "hover",
            "touch", "scroll", "key", "key_release", "ime", "window_focus", "content_focus", "a11y_action",
        ] {
            assert!(recorded_inputs.contains(&tag), "missing {tag} in {recorded_inputs:?}");
        }
        let recorded_events = events.lock().unwrap().clone();
        for tag in [
            "window_chrome", "snapshot", "texture_ready", "scroll_sync", "inline",
            "compositor_settled", "animation_tick", "custom",
        ] {
            assert!(recorded_events.contains(&tag), "missing {tag} in {recorded_events:?}");
        }
        let actions = sink.actions.lock().unwrap().clone();
        assert!(actions.contains(&"built"));
        let input_actions: Vec<_> = actions.into_iter().filter(|a| *a != "built").collect();
        assert_eq!(input_actions, vec!["pointer_down", "menu_click", "key", "a11y"]);
        let cmds = shell.cmds.lock().unwrap().clone();
        for cmd in ["minimize", "ime"] {
            assert!(cmds.contains(&cmd), "missing {cmd} in {cmds:?}");
        }
        comp_msgs.extend(comp_rx.try_iter());
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::Scene { animating: true, .. })));
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::CancelScrollFling(ScrollAreaKey(5)))));
    }

    #[test]
    fn ui_thread_handles_its_whole_shutdown_batch_without_building_a_scene() {
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let sink = Arc::new(RecordingSink::default());
        let app = ToyApp::new();
        let events = Arc::clone(&app.events);
        let key = |utf8: &str| UiMsg::Key {
            key: ctk::KeyPress {
                keysym: 0,
                utf8: utf8.into(),
                modifiers: ctk::KeyModifiers::default(),
            }.into(),
            input_ns: 10,
        };
        for msg in [
            UiMsg::Snapshot(Arc::new(1)),
            key("a"),
            UiMsg::Shutdown,
            key("b"),
        ] {
            ui_tx.send(msg).unwrap();
        }
        start_ui_loop(
            ui_slot,
            app,
            Arc::new(SharedState::<u32>::default()),
            ui_tx,
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: true, updates: Vec::new() })),
            sink.clone(),
            Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap()
        .join();

        assert_eq!(*sink.actions.lock().unwrap(), vec!["key", "key"]);
        assert_eq!(*events.lock().unwrap(), vec!["window_chrome", "snapshot"]);
        assert_eq!(comp_rx.try_iter().count(), 0);
    }

    #[test]
    fn hidden_lifecycle_defers_scene_builds_until_the_window_presents_again() {
        use crate::lifecycle::{Lifecycle, MemoryPressure, PlatformEvent};
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp_tx, Arc::new(NoopWaker));
        let shell_ui_tx = crate::state::ShellUiSender::from_ui_tx(ui_tx.clone());
        let app = ToyApp::new();
        let events = Arc::clone(&app.events);
        let handle = start_ui_loop(
            ui_slot,
            app, Arc::clone(&shared), ui_tx.clone(), ui_rx, comp_tx.clone(),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        let publish = |event: PlatformEvent| event.publish(&shared, &comp_tx, &shell_ui_tx);
        let drain = || comp_rx.try_iter().map(|msg| match msg {
            CompMsg::Scene { .. } => "scene",
            CompMsg::Lifecycle(Lifecycle::Hidden) => "hidden",
            CompMsg::Lifecycle(Lifecycle::Active) => "active",
            _ => "other",
        }).collect::<Vec<_>>();

        publish(PlatformEvent::Lifecycle(Lifecycle::Hidden));
        publish(PlatformEvent::Lifecycle(Lifecycle::Hidden));
        publish(PlatformEvent::MemoryPressure(MemoryPressure::Critical));
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(shared.shell.lifecycle(), Lifecycle::Hidden);
        assert_eq!(drain(), ["hidden"], "a hidden window builds no scene and repeats no transition");

        publish(PlatformEvent::Lifecycle(Lifecycle::Active));
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(drain(), ["active", "scene"], "the change made while hidden presents on return");
        assert_eq!(events.lock().unwrap().iter().filter(|tag| **tag == "platform").count(), 3);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn each_same_size_configure_requires_a_new_live_scene() {
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let handle = start_ui_loop(
            ui_slot,
            ToyApp::new(), Arc::new(SharedState::<u32>::default()),
            ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        let mut scenes = Vec::new();
        for generation in 1..=2 {
            ui_tx.send(UiMsg::Viewport(SurfaceConfigure { generation, serial: generation as u32,
                size: SurfaceSize::Logical([640, 480]), scale: 1.0, resizing: false, input_ns: 0,
                chrome: WindowChromeState::default(), rotation: Some(DisplayRotation::R0),
            })).unwrap();
            let _ = sync_ui_barrier(&ui_tx);
            scenes.extend(comp_rx.try_iter().filter_map(|msg| match msg {
                CompMsg::Scene { frame, .. } => Some((frame.configure_generation, frame.scene_seq, frame.scene.display_list.viewport)),
                _ => None,
            }));
        }
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
        assert_eq!(scenes.len(), 2, "each accepted configure, even unchanged size, needs its own live scene");
        assert_eq!([scenes[0].0, scenes[1].0], [1, 2]);
        assert_ne!(scenes[0].1, scenes[1].1);
        assert!(scenes.iter().all(|(_, _, size)| *size == Size::new(640.0, 480.0)));
    }

    #[test]
    fn stale_compositor_settled_is_ignored_until_matching_scene_seq() {
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let events = Arc::clone(&app.events);
        let handle = start_ui_loop(
            ui_slot,
            app,
            Arc::new(SharedState::<u32>::default()),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();

        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx.send(UiMsg::Snapshot(Arc::new(2))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);

        let latest_seq = comp_rx
            .try_iter()
            .filter_map(|m| match m {
                CompMsg::Scene { frame, .. } => Some(frame.scene_seq),
                _ => None,
            })
            .last()
            .expect("built scenes");
        assert!(latest_seq >= 2);

        ui_tx
            .send(UiMsg::CompositorSettled {
                scene_seq: latest_seq - 1,
            })
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(
            !events.lock().unwrap().contains(&"compositor_settled"),
            "stale CompositorSettled must be ignored"
        );

        ui_tx
            .send(UiMsg::CompositorSettled {
                scene_seq: latest_seq,
            })
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(
            events.lock().unwrap().contains(&"compositor_settled"),
            "matching CompositorSettled must be delivered"
        );

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn closing_a_menu_under_a_still_pointer_hovers_what_it_reveals() {
        use crate::router::{InputRouter, InputTimestamp, RouterInput};
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let mut app = ToyApp::new();
        app.open_popup_on_snapshot = Some(1);
        let (presented_pointer, events) = (Arc::clone(&app.presented_pointer), Arc::clone(&app.events));
        let handle = start_ui_loop(
            ui_slot,
            app, Arc::clone(&shared), ui_tx.clone(), ui_rx,
            CompSender::new(raw_comp_tx.clone(), Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        let present_latest = || {
            let _ = sync_ui_barrier(&ui_tx);
            let frame = comp_rx.try_iter().filter_map(|msg| match msg {
                CompMsg::Scene { frame, .. } => Some(frame), _ => None,
            }).last()?;
            shared.ui.present_frame(&frame);
            ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq }).unwrap();
            let _ = sync_ui_barrier(&ui_tx);
            Some(frame.scene_seq)
        };
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        present_latest().expect("the first frame");
        assert!(shared.ui.menu_open());
        let (router_ui_tx, _router_ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(Arc::clone(&shared.core), CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            crate::state::ShellUiSender::from_channel(router_ui_tx));
        let on_menu = [20.0, 10.0];
        router.handle(RouterInput::PointerMove {
            buttons: None, position_logical: on_menu, scale: 1.0, modifiers: KeyModifiers::default(), time: InputTimestamp::same(10),
        }, |_| {});
        ui_tx.send(UiMsg::Snapshot(Arc::new(2))).unwrap();
        present_latest();
        assert_eq!(*presented_pointer.lock().unwrap(), None, "a presented frame gives the window no hover under the open menu");

        let escape = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
        let before = events.lock().unwrap().len();
        ui_tx.send(UiMsg::Key { key: escape.into(), input_ns: 20 }).unwrap();
        present_latest().expect("closing the menu builds a frame");
        assert!(!shared.ui.menu_open());
        assert_eq!(*presented_pointer.lock().unwrap(), Some(on_menu), "the window hovers what lies under the still pointer once the menu closes");
        let after: Vec<_> = events.lock().unwrap()[before..].to_vec();
        let hovered = after.iter().position(|event| *event == "scene_presented_hover").expect("the revealed hover reaches the app");
        assert!(after[hovered..].contains(&"build"), "the revealed hover is built into a frame: {after:?}");
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn pending_frame_does_not_hide_pointer_changes_on_presented_layout_or_leak_future_menu() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let shell = Arc::new(RecordingShell::default());
        let mut app = ToyApp::new();
        app.open_popup_on_snapshot = Some(2);
        let handle = start_ui_loop(
            ui_slot,
            app, Arc::clone(&shared), ui_tx.clone(), ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let a = comp_rx.try_iter().filter_map(|msg| match msg {
            CompMsg::Scene { frame, .. } => Some(frame), _ => None,
        }).last().unwrap();
        shared.ui.present_frame(&a);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: a.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);

        ui_tx.send(UiMsg::Snapshot(Arc::new(2))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let b = comp_rx.try_iter().filter_map(|msg| match msg {
            CompMsg::Scene { frame, .. } => Some(frame), _ => None,
        }).last().unwrap();
        assert!(b.scene_seq > a.scene_seq);
        assert_eq!(shared.ui.presented_scene_seq(), a.scene_seq);
        shell.opened_popups.lock().unwrap().clear();
        let hover = |pos| UiMsg::PointerHover {
            position_logical: pos, source: Some(PointerSource::Mouse { button: MouseButton::Primary }),
            modifiers: KeyModifiers::default(), input_ns: 10,
        };
        ui_tx.send(hover(Some([25., 30.]))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(shell.cursors.lock().unwrap().last(), Some(&CursorIcon::Text));
        assert!(shell.opened_popups.lock().unwrap().iter().any(|p| p.slot == PopupSlot::Tooltip && p.anchor_rect == Rect::new(25., 30., 40., 20.)));
        assert!(!shared.ui.menu_open(), "future frame menu is not published until presented");
        ui_tx.send(hover(None)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(shell.closed_popups.lock().unwrap().contains(&(PopupSlot::Tooltip, 90)));
        shared.ui.present_frame(&b);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: b.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(shared.ui.menu_open());
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn cursor_reconciliation_sends_set_cursor_only_on_transitions() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let shell = Arc::new(RecordingShell::default());
        let app = ToyApp::new();
        let handle = start_ui_loop(
            ui_slot,
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();

        let _ = sync_ui_barrier(&ui_tx);
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(*shell.cursors.lock().unwrap(), vec![CursorIcon::Default]);
        assert_eq!(*shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);

        ui_tx
            .send(UiMsg::App(ToyQuery::SetCursor(CursorIcon::Grab), Delivery::Inline))
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx
            .send(UiMsg::App(ToyQuery::SetCursor(CursorIcon::Grab), Delivery::Inline))
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(
            *shell.cursors.lock().unwrap(),
            vec![CursorIcon::Default, CursorIcon::Grab]
        );
        assert_eq!(*shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);

        ui_tx
            .send(UiMsg::App(ToyQuery::SetCursor(CursorIcon::Hidden), Delivery::Inline))
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(
            *shell.cursors.lock().unwrap(),
            vec![CursorIcon::Default, CursorIcon::Grab, CursorIcon::Hidden]
        );
        assert_eq!(*shared.telemetry.current_cursor.lock().unwrap(), CursorIcon::Default);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn next_timer_ns_wakes_ui_thread_on_deadline_without_messages_and_respects_cancel() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let (tick_tx, tick_rx) = mpsc::channel();
        let mut app = ToyApp::new();
        app.timer_notify = Some(tick_tx);
        let timer_ticks = Arc::clone(&app.timer_ticks);
        let handle = start_ui_loop(
            ui_slot,
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();

        let now = shared.now_ns();
        let deadline = now + 30_000_000;
        ui_tx
            .send(UiMsg::App(ToyQuery::ArmTimer(Some(deadline)), Delivery::Inline))
            .unwrap();
        let fired_ns = tick_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("TimerTick must fire without incoming messages");
        assert!(fired_ns >= deadline);
        assert_eq!(timer_ticks.lock().unwrap().len(), 1);
        assert!(tick_rx.recv_timeout(std::time::Duration::from_millis(40)).is_err());

        let cancelled_deadline = shared.now_ns() + 60_000_000;
        ui_tx
            .send(UiMsg::App(
                ToyQuery::ArmTimer(Some(cancelled_deadline)),
                Delivery::Inline,
            ))
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx
            .send(UiMsg::App(ToyQuery::ArmTimer(None), Delivery::Inline))
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(tick_rx.recv_timeout(std::time::Duration::from_millis(90)).is_err());
        assert_eq!(timer_ticks.lock().unwrap().len(), 1);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn popup_reconciler_closes_on_snapshot_relayouts_same_gen_and_rejects_stale_callbacks() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let sink = Arc::new(RecordingSink::default());
        let shell = Arc::new(RecordingShell::default());
        let mut app = ToyApp::new();
        app.close_tooltip_on_snapshot = Some(99);
        let inputs = Arc::clone(&app.inputs);
        let handle = start_ui_loop(
            ui_slot,
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            sink.clone(),
            shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();

        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let first = comp_rx.try_iter().find_map(|msg| match msg {
            CompMsg::Scene { frame, .. } => Some(frame),
            _ => None,
        }).expect("parent frame");
        shared.ui.present_frame(&first);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: first.scene_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx.send(UiMsg::App(ToyQuery::ReplaceTooltip(10), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(shell.opened_popups.lock().unwrap().len(), 1);
        assert_eq!(shell.opened_popups.lock().unwrap()[0].generation, 10);

        ui_tx
            .send(UiMsg::App(
                ToyQuery::RelayoutTooltip(Rect::new(40.0, 60.0, 40.0, 20.0)),
                Delivery::Inline,
            ))
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(shell.opened_popups.lock().unwrap().len(), 2);
        assert_eq!(shell.opened_popups.lock().unwrap()[1].generation, 10);
        assert_eq!(
            shell.opened_popups.lock().unwrap()[1].anchor_rect,
            Rect::new(40.0, 60.0, 40.0, 20.0)
        );

        ui_tx.send(UiMsg::App(ToyQuery::ReplaceTooltip(11), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(shell.opened_popups.lock().unwrap().last().unwrap().generation, 11);

        ui_tx
            .send(UiMsg::PopupDismissed { slot: PopupSlot::Tooltip, generation: 10 })
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(!inputs.lock().unwrap().contains(&"popup_dismissed"));
        assert!(shell.closed_popups.lock().unwrap().is_empty());

        ui_tx.send(UiMsg::Snapshot(Arc::new(99))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let mut popup = false;
        for msg in comp_rx.try_iter() {
            if matches!(msg, CompMsg::PopupScene { slot: PopupSlot::Tooltip, generation: 11, .. }) {
                popup = true;
            }
        }
        assert!(popup);
        assert_eq!(*shell.closed_popups.lock().unwrap(), vec![(PopupSlot::Tooltip, 11)]);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn runtime_sink_drains_cancel_effect_before_new_owner_command_in_emission_order() {
        use std::sync::Mutex;

        let log: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));

        struct LogShell(Arc<Mutex<Vec<&'static str>>>);
        impl ShellHandle for LogShell {
            fn send(&self, cmd: ShellCmd) {
                let tag = match cmd {
                    ShellCmd::Minimize => "cmd:minimize",
                    ShellCmd::ToggleMaximize => "cmd:maximize",
                    ShellCmd::StartMove(_) => "cmd:start_move",
                    _ => "cmd:other",
                };
                self.0.lock().unwrap().push(tag);
            }
            fn stop(&self) {}
        }

        struct LogActions(Arc<Mutex<Vec<&'static str>>>);
        impl ActionSink<&'static str> for LogActions {
            fn send_action(&self, action: &'static str) {
                self.0.lock().unwrap().push(action);
            }
            fn on_request_close(&self) {
                self.0.lock().unwrap().push("cmd:close");
            }
        }

        struct LogWaker(Arc<Mutex<Vec<&'static str>>>);
        impl crate::platform::LoopWaker for LogWaker {
            fn wake(&self) {
                self.0.lock().unwrap().push("effect:comp_send");
            }
            fn wait_until(&self, _: Option<u64>) {}
        }

        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let handle = start_ui_loop(
            ui_slot,
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(LogWaker(Arc::clone(&log)))),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(LogActions(Arc::clone(&log))),
            Arc::new(LogShell(Arc::clone(&log))),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        log.lock().unwrap().clear();

        ui_tx
            .send(UiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                position_logical: [10.0, 10.0],
                modifiers: KeyModifiers::default(),
                press_grant: None,
                presentation: None,
                input_ns: 100,
                input_seq: 1,
                window_leave: false,
                palm: ctk::PalmTouch::NONE,
                popup_state: ctk_scene::PopupPressState::NONE,
            })
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(comp_rx.try_iter().any(|m| matches!(
            m,
            CompMsg::CancelScrollFling(ScrollAreaKey(5))
        )));
        let events = log.lock().unwrap().clone();
        let eff_idx = events.iter().position(|&e| e == "effect:comp_send").expect("effect");
        let act_idx = events.iter().position(|&e| e == "pointer_down").expect("action");
        let cmd_idx = events.iter().position(|&e| e == "cmd:minimize").expect("window command");
        assert!(eff_idx < act_idx && act_idx < cmd_idx, "expected effect -> action -> cmd, got {events:?}");

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn shell_notes_only_consumed_key_presses() {
        let handled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        struct KeyShell(Arc<std::sync::atomic::AtomicUsize>);
        impl ShellHandle for KeyShell {
            fn send(&self, _: ShellCmd) {}
            fn stop(&self) {}
            fn note_key_handled(&self) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        struct NoopSink;
        impl ActionSink<&'static str> for NoopSink {
            fn send_action(&self, _: &'static str) {}
            fn on_request_close(&self) {}
        }
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let mut app = ToyApp::new();
        app.popup_id = Some(1);
        let handle = start_ui_loop(
            ui_slot,
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(NoopSink),
            Arc::new(KeyShell(Arc::clone(&handled))),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let escape = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
        ui_tx.send(UiMsg::Key { key: escape.clone().into(), input_ns: 10 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);
        ui_tx.send(UiMsg::Key { key: escape.into(), input_ns: 20 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn a_press_after_escape_closed_the_menu_reaches_the_canvas_before_the_closed_menu_presents() {
        use crate::router::{InputRouter, InputTimestamp, RouterAction, RouterInput};
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let mut app = ToyApp::new();
        app.popup_id = Some(1);
        let shell = Arc::new(RecordingShell::default());
        let handle = start_ui_loop(ui_slot, app, Arc::clone(&shared), ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx.clone(), Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })), Arc::new(RecordingSink::default()), shell,
            Arc::new(crate::services::UnsupportedServices::default())).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let first = comp_rx.try_iter().find_map(|msg| match msg { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).unwrap();
        shared.ui.present_frame(&first);
        let (router_ui_tx, router_ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(Arc::clone(&shared.core), CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            crate::state::ShellUiSender::from_channel(router_ui_tx));
        let escape = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
        ui_tx.send(UiMsg::Key { key: escape.into(), input_ns: 10 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        for pt in [[20.0, 10.0], [400.0, 300.0]] {
            let mut actions = Vec::new();
            router.handle(RouterInput::PointerEnter { position_logical: pt, scale: 1.0, modifiers: KeyModifiers::default(), time: InputTimestamp::same(19) }, |action| actions.push(action));
            router.handle(RouterInput::PointerButton {
                button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: KeyModifiers::default(),
                press_grant: None, time: InputTimestamp::same(20),
            }, |action| actions.push(action));
            router.handle(RouterInput::PointerButton {
                button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: KeyModifiers::default(),
                press_grant: None, time: InputTimestamp::same(21),
            }, |action| actions.push(action));
            assert!(actions.iter().any(|action| matches!(action, RouterAction::ContentPointer { phase: PointerPhase::Down, .. })),
                "mouse press at {pt:?} starts a stroke instead of hitting the closed menu: {actions:?}");
        }
        let mut touch_actions = Vec::new();
        router.handle(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![crate::router::TouchInput {
                slot: 1, phase: PointerPhase::Down, position_logical: Some([20.0, 10.0]),
                press_grant: None, time: InputTimestamp::same(30),
            }],
        }, |action| touch_actions.push(action));
        assert!(touch_actions.iter().any(|action| matches!(action, RouterAction::ContentTouch(_))),
            "touch press inside the old menu bounds [20, 10] reaches the canvas: {touch_actions:?}");
        assert!(router_ui_rx.try_iter().all(|msg| !matches!(msg, crate::state::ShellUiMsg::SurfacesDismissed { .. })));
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn system_gesture_exclusions_send_only_on_change() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let shell = Arc::new(RecordingShell::default());
        let handle = start_ui_loop(
            ui_slot,
            ToyApp::new(),
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();

        let _ = sync_ui_barrier(&ui_tx);
        assert!(shell.exclusions.lock().unwrap().is_empty());

        let band = vec![Rect::new(0.0, 100.0, 48.0, 300.0)];
        ui_tx.send(UiMsg::App(ToyQuery::SetExclusions(band.clone()), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx.send(UiMsg::App(ToyQuery::SetExclusions(band.clone()), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(*shell.exclusions.lock().unwrap(), vec![band.clone()]);

        ui_tx.send(UiMsg::App(ToyQuery::SetExclusions(Vec::new()), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(*shell.exclusions.lock().unwrap(), vec![band, Vec::new()]);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn system_bars_send_only_on_change() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_slot, ui_tx, ui_rx) = test_ui_channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let shell = Arc::new(RecordingShell::default());
        let handle = start_ui_loop(
            ui_slot,
            ToyApp::new(),
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();

        let _ = sync_ui_barrier(&ui_tx);
        assert!(shell.system_bars.lock().unwrap().is_empty());

        let portrait_dark = crate::state::SystemBars { status_visible: true, light_icons: true };
        ui_tx.send(UiMsg::App(ToyQuery::SetSystemBars(Some(portrait_dark)), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx.send(UiMsg::App(ToyQuery::SetSystemBars(Some(portrait_dark)), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(*shell.system_bars.lock().unwrap(), vec![portrait_dark]);

        let portrait_light = crate::state::SystemBars { status_visible: true, light_icons: false };
        ui_tx.send(UiMsg::App(ToyQuery::SetSystemBars(Some(portrait_light)), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let hidden = crate::state::SystemBars { status_visible: false, light_icons: false };
        ui_tx.send(UiMsg::App(ToyQuery::SetSystemBars(Some(hidden)), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(*shell.system_bars.lock().unwrap(), vec![portrait_dark, portrait_light, hidden]);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn web_frame_scheduler_fires_ui_timer_on_first_frame_at_deadline_after_early_lead_wake() {
        use std::sync::atomic::{AtomicU64, Ordering};

        struct StepClock(Arc<AtomicU64>);
        impl crate::platform::RuntimeClock for StepClock {
            fn now_ns(&self) -> u64 {
                self.0.load(Ordering::Acquire)
            }
        }

        let period_ns = 16_666_667u64;
        let t0 = 11_000_000_000u64;
        let clock_ns = Arc::new(AtomicU64::new(t0));
        let shared = Arc::new(SharedState::<u32>::with_clock(Arc::new(StepClock(Arc::clone(&clock_ns)))));
        let scheduler = crate::platform::FrameScheduler::new(Arc::new(|| {}));
        let (id, waker) = scheduler.register(crate::platform::UI_STAGE);
        let (raw_ui_tx, ui_rx) = mpsc::channel();
        let ui_tx = UiSender::new(raw_ui_tx, waker.clone());
        let pending_start = Arc::new(std::sync::Mutex::new(None));
        let pending_start_slot = Arc::clone(&pending_start);
        let ui_slot = crate::platform::LoopSlot::new(waker, move |start| {
            *pending_start_slot.lock().unwrap() = Some(start);
            struct Detached;
            impl crate::platform::ShellJoin for Detached {
                fn join(self: Box<Self>) {}
            }
            Ok(Box::new(Detached) as Box<dyn crate::platform::ShellJoin>)
        });
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let timer_ticks = Arc::clone(&app.timer_ticks);
        let _handle = start_ui_loop(
            ui_slot,
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            Arc::new(RecordingShell::default()),
            Arc::new(crate::services::UnsupportedServices::default()),
        )
        .unwrap();
        scheduler.start(id, pending_start.lock().unwrap().take().unwrap());

        let mut requests = crate::platform::FrameRequests::default();
        let deadline = t0 + 500_000_000;
        ui_tx
            .send(UiMsg::App(ToyQuery::ArmTimer(Some(deadline)), Delivery::Inline))
            .unwrap();
        assert!(scheduler.deliver());

        clock_ns.store(t0 + period_ns, Ordering::Release);
        let due_by = requests.due_by(clock_ns.load(Ordering::Acquire), period_ns);
        let next = scheduler.frame(due_by);
        assert_eq!(next, Some(deadline));
        let triggers = requests.arm(next, due_by, period_ns);
        let wake_at = triggers
            .iter()
            .find_map(|t| match *t {
                crate::platform::Trigger::Timer(at) => Some(at),
                _ => None,
            })
            .expect("timer trigger armed");
        assert_eq!(wake_at, deadline - period_ns);

        let early_wake = wake_at + 1_000_000;
        clock_ns.store(early_wake, Ordering::Release);
        requests.timer_fired();
        let wake_due_by = requests.due_by(early_wake, period_ns);
        assert!(scheduler.handle_due(wake_due_by));
        assert!(timer_ticks.lock().unwrap().is_empty());

        clock_ns.store(deadline, Ordering::Release);
        let frame_due_by = requests.due_by(deadline, period_ns);
        let after = scheduler.frame(frame_due_by);
        assert_eq!(after, None);
        assert_eq!(timer_ticks.lock().unwrap().as_slice(), &[deadline]);
    }

    #[test]
    fn app_corner_curve_drives_local_dispatch_published_regions_and_standalone_menu() {
        use ctk::{
            BuildInputs, Component, ComponentInput, Components, DefaultClass, DefaultTheme, MenuCatalog, MenuPopup,
            MenuStyle, OwnedHits, PaintCtx, PodDamageTracker, PointerEvent, PointerPhase, PointerSource, PopupItemSpec,
            PopupStack, SceneAssembly, SurfaceTone, UpdateOp, WindowShell, dispatch_pointer_event,
        };
        use ctk_scene::{CornerCurve, CursorIcon, Radii, Rect, ShapeKind, TransformTree};

        struct Card { key: u8, rect: Rect, radii: Radii }
        impl Component for Card {
            type Key = u8;
            type Target = u8;
            type Msg = u8;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { self.key }
            fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
                out.hit_unconditional_shaped(self.rect, ShapeKind::Squircle, self.radii, CursorIcon::Default, self.key);
            }
            fn handle(
                &mut self,
                _: &mut (),
                hit: Option<&ctk::RoutedHit<u8, u8>>,
                _: Rect,
                input: ComponentInput<'_, u8, u8>,
            ) -> ctk::Update<u8> {
                if let (Some(h), ComponentInput::Pointer(ev, _)) = (hit, input)
                    && ev.phase == PointerPhase::Down
                {
                    return ctk::Update::intent(h.target);
                }
                ctk::Update::ignored()
            }
        }

        struct CurvedApp {
            components: Components<Card>,
            shell: WindowShell<(), (), u8, u8>,
            hits: OwnedHits<u8, u8>,
            damage: PodDamageTracker,
            pressed: Vec<u8>,
        }
        impl CurvedApp {
            fn new() -> Self {
                let curve = Self::corner_curve();
                let mut components = Components::new(curve);
                components.push(Card { key: 1, rect: Rect::new(0.0, 0.0, 120.0, 120.0), radii: Radii::ZERO });
                components.push(Card { key: 2, rect: Rect::new(0.0, 0.0, 80.0, 80.0), radii: Radii::uniform(18.0) });
                Self {
                    components,
                    shell: WindowShell::new(0, 0, [0; 3], curve),
                    hits: OwnedHits::new(curve),
                    damage: PodDamageTracker::default(),
                    pressed: Vec::new(),
                }
            }
        }
        impl CtkApp for CurvedApp {
            type Snapshot = ();
            type Action = ();
            type Query = ();
            fn corner_curve() -> CornerCurve { CornerCurve::new(2.75) }
            fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate { make_tree(0.0) }
            fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate { make_tree(0.0) }
            fn notify(&mut self, _: AppEvent) -> NotifyOutcome { NotifyOutcome::default() }
            fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene<()> {
                let mut assembly = SceneAssembly::new(TransformTree::new(), vp, scale, 0.0, Self::corner_curve());
                self.components.build_selected(&(), (vp, scale), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
                let mut motion = ctk::CompositorMotionState::new();
                let (scene, hits) = assembly.finalize(vp, 0, true, now_ns, &mut self.damage, &mut motion);
                self.hits = hits;
                BuiltAppScene {
                    scene, motion, actions: Vec::new(), effects: Vec::new(), direct_scroll_targets: Vec::new(),
                    animating: false, content_gesture: None, chrome_backdrop: None, glass_still: None,
                    hides_content: false, covers_canvas: false, ime_active: false, a11y_changed: false,
                }
            }
            fn handle_input(&mut self, input: AppInput) -> InputOutcome {
                if let AppInput::Pointer { phase, source, pos, viewport, now_ns, .. } = input {
                    let ev = PointerEvent::from_source(source, phase, pos, viewport, now_ns);
                    let press = self.hits.resolve_press(ev.pos, &[], Some(ev.source));
                    let outcome = dispatch_pointer_event(&mut self.components, press, &mut self.shell, ev, |_, _| ());
                    for op in outcome.ops {
                        if let UpdateOp::Intent(target) = op {
                            self.pressed.push(target);
                        }
                    }
                }
                InputOutcome::default()
            }
        }

        let corner = [3.5, 3.5];
        let interior = [10.0, 10.0];
        let top_rect = Rect::new(0.0, 0.0, 80.0, 80.0);
        assert!(ctk_scene::rect_contains_shape(top_rect, ShapeKind::Squircle, Radii::uniform(18.0), corner, CornerCurve::SQUIRCLE));
        assert!(!ctk_scene::rect_contains_shape(top_rect, ShapeKind::Squircle, Radii::uniform(18.0), corner, CurvedApp::corner_curve()));

        let mut app = CurvedApp::new();
        let built = app.build_scene([200.0, 200.0], 1.0, 1);
        assert_eq!(built.scene.hit_regions.corner_curve(), CurvedApp::corner_curve());
        let pub_corner = built.scene.hit_regions.hit_test(corner).expect("panel beneath corner");
        let pub_interior = built.scene.hit_regions.hit_test(interior).expect("top card interior");
        assert_eq!(pub_corner.rect, Rect::new(0.0, 0.0, 120.0, 120.0));
        assert_eq!(pub_interior.rect, top_rect);

        let press = |app: &mut CurvedApp, pos: [f32; 2], t: u64| {
            app.handle_input(AppInput::Pointer {
                phase: PointerPhase::Down, source: PointerSource::Mouse { button: ctk::MouseButton::Primary },
                pos, viewport: [200.0, 200.0], modifiers: Default::default(), press_grant: None,
                presentation: None, popup_state: Default::default(), input_ns: t, now_ns: t, window_leave: false, palm: ctk::PalmTouch::NONE,
            });
            app.handle_input(AppInput::Pointer {
                phase: PointerPhase::Up, source: PointerSource::Mouse { button: ctk::MouseButton::Primary },
                pos, viewport: [200.0, 200.0], modifiers: Default::default(), press_grant: None,
                presentation: None, popup_state: Default::default(), input_ns: t + 1, now_ns: t + 1, window_leave: false, palm: ctk::PalmTouch::NONE,
            });
        };
        press(&mut app, corner, 10);
        press(&mut app, interior, 20);
        assert_eq!(app.pressed, vec![1, 2], "local dispatch must reach panel beneath transparent 2.75 corner");

        struct BigCornerTheme(DefaultTheme);
        impl MenuCatalog for BigCornerTheme {
            type Class = DefaultClass;
            fn menu_style(&self, class: DefaultClass, tone: SurfaceTone, state: ctk::Interaction) -> MenuStyle {
                let mut style = self.0.menu_style(class, tone, state);
                style.surface.radius = 18.0;
                style.min_width = 80.0;
                style.max_width = 80.0;
                style
            }
        }
        impl ctk::ScrollbarCatalog for BigCornerTheme {
            type Class = DefaultClass;
            fn scrollbar_style(&self, class: DefaultClass, tone: SurfaceTone, state: ctk::Interaction) -> ctk::ScrollbarStyle {
                self.0.scrollbar_style(class, tone, state)
            }
        }
        let theme = BigCornerTheme(DefaultTheme::dark());
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, ctk::Interaction::NONE);
        let mut stack = PopupStack::new(CurvedApp::corner_curve());
        stack.set_viewport(Rect::new(0.0, 0.0, 200.0, 200.0));
        stack.open_menu("m", "M".into(), vec![vec![PopupItemSpec::command("A", Some(1u32)), PopupItemSpec::command("B", Some(2u32)), PopupItemSpec::command("C", Some(3u32))]], Rect::new(0.0, 0.0, 40.0, 20.0), &style, 0);
        let popup = stack.root_menu().unwrap();
        let menu_275 = MenuPopup { class: DefaultClass, popup, scale: 1.0 }.scene(&theme, CurvedApp::corner_curve());
        let menu_4 = MenuPopup { class: DefaultClass, popup, scale: 1.0 }.scene(&theme, CornerCurve::SQUIRCLE);
        assert!(!menu_275.hit_regions.opaque_at(corner), "standalone 2.75 menu must reject hit at transparent corner");
        assert!(menu_275.hit_regions.opaque_at(interior), "standalone 2.75 menu must accept interior hit");
        assert!(menu_4.hit_regions.opaque_at(corner), "standalone n=4 menu accepts same corner pixel");
        let in_window_menu = stack.menu_scene(DefaultClass, 1.0, &theme).unwrap();
        assert_eq!(in_window_menu.hit_regions.corner_curve(), CurvedApp::corner_curve());
    }

    #[test]
    fn keyboard_request_reaches_shell_before_render_while_typing_and_plain_taps_wait_for_scene() {
        let shared = Arc::new(SharedState::<u32>::default());
        let scheduler = crate::platform::FrameScheduler::new(Arc::new(|| {}));
        let (id, waker) = scheduler.register(crate::platform::UI_STAGE);
        let (raw_ui_tx, ui_rx) = mpsc::channel();
        let ui_tx = UiSender::new(raw_ui_tx, waker.clone());
        let pending = Arc::new(std::sync::Mutex::new(None));
        let slot_pending = Arc::clone(&pending);
        let ui_slot = crate::platform::LoopSlot::new(waker, move |start| {
            *slot_pending.lock().unwrap() = Some(start);
            struct Detached;
            impl crate::platform::ShellJoin for Detached { fn join(self: Box<Self>) {} }
            Ok(Box::new(Detached) as Box<dyn crate::platform::ShellJoin>)
        });
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let events = Arc::clone(&app.events);
        let ime_calls = Arc::clone(&app.ime_calls);
        let shell = Arc::new(RecordingShell::default());
        let _handle = start_ui_loop(
            ui_slot, app, Arc::clone(&shared), ui_tx.clone(), ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default()),
        ).unwrap();
        scheduler.start(id, pending.lock().unwrap().take().unwrap());

        let tap = |x: f32, seq: u64| UiMsg::Pointer {
            phase: PointerPhase::Up, source: PointerSource::Touch { id: 1 }, position_logical: [x, 10.0],
            modifiers: KeyModifiers::default(), press_grant: None, presentation: None,
            input_ns: seq * 1_000, input_seq: seq, window_leave: false, palm: ctk::PalmTouch::NONE,
            popup_state: ctk_scene::PopupPressState::NONE,
        };
        let builds = || events.lock().unwrap().iter().filter(|e| **e == "build").count();

        ui_tx.send(tap(10.0, 1)).unwrap();
        scheduler.deliver();
        assert_eq!(builds(), 0);
        assert_eq!(ime_calls.load(std::sync::atomic::Ordering::Relaxed), 0, "a tap without typing never builds ImeCursorState");
        assert!(shell.ime.lock().unwrap().is_empty(), "a tap without typing sends nothing");

        ui_tx.send(tap(-1.0, 2)).unwrap();
        scheduler.deliver();
        assert_eq!(builds(), 0);
        assert_eq!(ime_calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(
            shell.ime.lock().unwrap().iter().map(|s| (s.enabled, s.keyboard_request, s.cursor_rect)).collect::<Vec<_>>(),
            vec![(true, 1, Rect::new(120.0, 80.0, 2.0, 20.0))],
            "a tap that opens typing sends its keyboard request before any scene is built"
        );

        ui_tx.send(UiMsg::Ime { ime: ImeEvent { commit: Some("a".into()), ..Default::default() }, input_ns: 3_000 }).unwrap();
        scheduler.deliver();
        assert_eq!(builds(), 0);
        assert_eq!(ime_calls.load(std::sync::atomic::Ordering::Relaxed), 1, "typing a letter does not rebuild ImeCursorState before the scene");
        assert_eq!(shell.ime.lock().unwrap().len(), 1, "typing a letter sends nothing before the scene");

        scheduler.frame(10_000);
        let built = comp_rx.try_iter().find_map(|m| match m { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).unwrap();
        shared.ui.present_frame(&built);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: built.scene_seq }).unwrap();
        scheduler.frame(20_000);
        assert_eq!(
            shell.ime.lock().unwrap().last().map(|s| (s.enabled, s.keyboard_request, s.surrounding_text.as_str())),
            Some((true, 1, "a")),
        );

        ui_tx.send(tap(-2.0, 4)).unwrap();
        scheduler.deliver();
        assert_eq!(
            shell.ime.lock().unwrap().last().map(|s| (s.keyboard_request, s.cursor_rect)),
            Some((2, Rect::new(120.0, 80.0, 2.0, 20.0))),
            "an unlaid-out early request keeps the last known non-empty cursor rect until render lays it out"
        );
    }

    #[test]
    fn presented_snapshot_hook_runs_when_sample_seq_advances_at_equal_scene_seq() {
        let shared = Arc::new(SharedState::<u32>::default());
        let scheduler = crate::platform::FrameScheduler::new(Arc::new(|| {}));
        let (id, waker) = scheduler.register(crate::platform::UI_STAGE);
        let (raw_ui_tx, ui_rx) = mpsc::channel();
        let ui_tx = UiSender::new(raw_ui_tx, waker.clone());
        let pending = Arc::new(std::sync::Mutex::new(None));
        let slot_pending = Arc::clone(&pending);
        let ui_slot = crate::platform::LoopSlot::new(waker, move |start| {
            *slot_pending.lock().unwrap() = Some(start);
            struct Detached;
            impl crate::platform::ShellJoin for Detached { fn join(self: Box<Self>) {} }
            Ok(Box::new(Detached) as Box<dyn crate::platform::ShellJoin>)
        });
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new();
        let shell = Arc::new(RecordingShell::default());
        let _handle = start_ui_loop(
            ui_slot, app, Arc::clone(&shared), ui_tx.clone(), ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()), shell.clone(),
            Arc::new(crate::services::UnsupportedServices::default()),
        ).unwrap();
        scheduler.start(id, pending.lock().unwrap().take().unwrap());

        scheduler.frame(10_000);
        let _ = comp_rx.try_iter().count();
        let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(200.0, 200.0), 1.0);
        let scroll_tx = scene.transforms.push(Some(ctk_scene::TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let scroll_id = scene.scrolls.push(ctk_scene::ScrollNode {
            offset: ctk_scene::SyncedScrollOffset::new([0.0, 0.0]),
            content_size: ctk_scene::Size::new(200.0, 400.0),
            viewport_size: ctk_scene::Size::new(200.0, 200.0),
            transform: scroll_tx,
        });
        let mut hb = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hb.push(Rect::new(0.0, 0.0, 40.0, 40.0), true, Some(scroll_id));
        scene.hit_regions = hb.build().with_scroll_viewports(vec![(scroll_id, Rect::new(0.0, 0.0, 200.0, 200.0), [0.0, 0.0])]);
        let built = crate::state::Frame {
            content_gesture: None,
            editor_edge_back: None,
            platform: Arc::default(),
            scene_seq: 1,
            configure_generation: 4,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene,
            direct_scroll_targets: Vec::new(),
            chrome_backdrop: None,
        };

        let mut scrolls = built.scene.scrolls.clone();
        let mut transforms = built.scene.transforms.clone();
        assert!(shared.ui.present_frame_sampled(&built, &scrolls, &transforms));
        let first = shared.ui.presented_hits();
        ui_tx.send(UiMsg::ScenePresented { scene_seq: built.scene_seq }).unwrap();
        scheduler.deliver();
        assert_eq!(shell.presented_samples.lock().unwrap().last().copied(), Some((4, built.scene_seq, first.sample_seq)));

        scrolls.scroll_by(scroll_id, [0.0, 25.0], &mut transforms);
        assert!(shared.ui.present_frame_sampled(&built, &scrolls, &transforms));
        let second = shared.ui.presented_hits();
        assert_eq!(second.scene_seq, first.scene_seq);
        assert_eq!(second.presentation_id, first.presentation_id);
        assert!(second.sample_seq > first.sample_seq);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: built.scene_seq }).unwrap();
        scheduler.deliver();
        assert_eq!(shell.presented_samples.lock().unwrap().last().copied(), Some((4, built.scene_seq, second.sample_seq)));
    }
}
