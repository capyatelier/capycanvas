use crate::state::{PopupGesture, PopupSurface};
use crate::model::{self, Batch, Coalesce, Demand, Inbox, ModelApp, ModelMsg, NextWake, Route};
use crate::platform::{AccessibilityFactory, AccessibilityPlatform, ShellHandle};
use crate::state::{
    ActionSink, CompMsg, CompSender, Delivery, DirectContact, DirectGestureState, PopupOpenSpec,
    PopupSlot, SharedState, ShellCmd, TextureKey, UiMsg,
};
use ctk::{
    CompositorMotionState, DesiredPlatformState, DirectGestureBinding, DirectScrollTarget, Effect,
    ImeCursorState, ImeEvent, KeyModifiers, KeyPress, PlatformReconciler, PointerPhase,
    PointerSource, PopupSurfaceSpec, PressGrant, ScrollAreaKey, WindowChromeState, WindowCommand,
};
use ctk_render::UiRenderer;
use ctk_scene::{CursorIcon, Rect, SceneTransaction, Size};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppPopupDescriptor {
    pub id: u64,
    pub anchor_rect: Rect,
    pub placed_origin: Option<[f32; 2]>,
    pub logical_size: [u32; 2],
    pub grab: bool,
    pub opened_input_ns: u64,
    pub content_rev: u64,
}

impl AppPopupDescriptor {
    fn to_surface_spec(self, scale: f32) -> PopupSurfaceSpec {
        PopupSurfaceSpec {
            id: self.id,
            anchor_rect: self.anchor_rect,
            placed_origin: self.placed_origin,
            logical_size: self.logical_size,
            grab: self.grab,
            opened_input_ns: self.opened_input_ns,
            content_rev: self.content_rev,
            scale_bits: scale.to_bits(),
        }
    }
}

pub struct BuiltAppScene<A> {
    pub scene: SceneTransaction,
    pub motion: CompositorMotionState,
    pub actions: Vec<A>,
    pub effects: Vec<Effect>,
    pub direct_scroll_targets: Vec<DirectScrollTarget>,
    pub animating: bool,
    pub ime_active: bool,
    pub a11y_changed: bool,
}

pub type ResizeFallback<S> = Box<
    dyn FnMut([u32; 2], f64, WindowChromeState, Option<Arc<S>>, u64) -> SceneTransaction + Send,
>;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum DragState {
    #[default]
    Idle,
    Pending,
    Bound(DirectGestureBinding),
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
        scene_seq: u64,
        input_ns: u64,
        now_ns: u64,
    },
    PointerSecondary {
        source: PointerSource,
        pos: [f32; 2],
        modifiers: KeyModifiers,
        scene_seq: u64,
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
    Touch {
        id: u64,
        phase: PointerPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        press_grant: Option<PressGrant>,
        scene_seq: u64,
        input_ns: u64,
        now_ns: u64,
    },
    Scroll {
        pos: [f32; 2],
        delta: [f32; 2],
        modifiers: KeyModifiers,
        input_ns: u64,
        now_ns: u64,
    },
    Key {
        key: KeyPress,
        input_ns: u64,
        now_ns: u64,
    },
    Ime {
        ime: ImeEvent,
        input_ns: u64,
        now_ns: u64,
    },
    PopupGesture { surface: PopupSurface, gesture: PopupGesture, now_ns: u64 },
    PopupMotion {
        slot: PopupSlot,
        generation: u64,
        pos: [f32; 2],
    },
    PopupClick {
        slot: PopupSlot,
        generation: u64,
        source: PointerSource,
        pos: [f32; 2],
        now_ns: u64,
    },
    PopupDismissed {
        slot: PopupSlot,
        generation: u64,
    },
    TransientDismissed { generation: u64, now_ns: u64 },
    WindowFocus(bool),
    ContentFocus { now_ns: u64 },
    AccessibilityAction {
        request: accesskit::ActionRequest,
        now_ns: u64,
    },
    TimerTick {
        now_ns: u64,
    },
}

#[derive(Debug)]
pub enum OutcomeOp<A> {
    Action(A),
    Effect(Effect),
    WindowCommand(WindowCommand),
}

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
    },
    CompositorSettled {
        now_ns: u64,
    },
    AnimationTick,
    Custom {
        query: Q,
        viewport: [f32; 2],
        scale: f32,
        now_ns: u64,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NotifyOutcome {
    pub dirty: AppDirty,
    pub scroll_sync: Option<(ScrollAreaKey, f32)>,
}

impl NotifyOutcome {
    pub fn rebuild(rebuild: bool) -> Self {
        AppDirty {
            rebuild,
            ..Default::default()
        }
        .into()
    }
}

impl From<AppDirty> for NotifyOutcome {
    fn from(dirty: AppDirty) -> Self {
        Self {
            dirty,
            ..Default::default()
        }
    }
}

pub trait CtkApp: Send + 'static {
    type Snapshot: Send + Sync + 'static;
    type Action: Send + 'static;
    type Query: Send + 'static;

    fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate;

    fn register_render_nodes(
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _renderer: &mut UiRenderer,
        _ui_tx: &mpsc::Sender<UiMsg<Self::Snapshot, Self::Query>>,
    ) -> Vec<wgpu::Texture> {
        Vec::new()
    }

    fn resize_fallback(&self) -> ResizeFallback<Self::Snapshot> {
        Box::new(|logical_size, scale, _, _, _| {
            let vp = Size::new(logical_size[0].max(1) as f32, logical_size[1].max(1) as f32);
            SceneTransaction::empty(vp, scale.max(0.5) as f32)
        })
    }

    fn handle_input(&mut self, input: AppInput) -> InputOutcome<Self::Action>;
    fn notify(&mut self, event: AppEvent<Self::Snapshot, Self::Query>) -> NotifyOutcome;
    fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene<Self::Action>;
    fn on_scene_submitted(&mut self, _scene_seq: u64) {}
    fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate;

    fn set_accessibility_active(&mut self, _active: bool) -> bool {
        false
    }

    fn active_popup(&self, _slot: PopupSlot) -> Option<AppPopupDescriptor> {
        None
    }

    fn build_popup_scene(&mut self, _slot: PopupSlot, _scale: f32) -> Option<SceneTransaction> {
        None
    }

    fn ime_state(&mut self) -> ImeCursorState {
        ImeCursorState::default()
    }

    fn drag_state(&self) -> DragState {
        DragState::Idle
    }

    fn desired_cursor(&self) -> CursorIcon {
        CursorIcon::Default
    }

    fn next_timer_ns(&self) -> Option<u64> {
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

fn modifier_bits(m: KeyModifiers) -> u8 {
    u8::from(m.ctrl)
        | (u8::from(m.shift) << 1)
        | (u8::from(m.alt) << 2)
        | (u8::from(m.logo) << 3)
}

#[derive(PartialEq, Eq, Hash)]
pub enum UiCoalesceKey {
    Snapshot,
    Viewport,
    PointerMove(PointerSource),
    PointerHover,
    PopupMotion(PopupSlot, u64),
    TouchMove(u64),
    Scroll(u8),
    ScrollSync(ScrollAreaKey),
}

impl<S: Send + Sync + 'static, Q: Send + 'static> ModelMsg for UiMsg<S, Q> {
    type Key = UiCoalesceKey;

    fn route(&self) -> Route {
        Route::Queued
    }

    fn coalesce(&self) -> Coalesce<UiCoalesceKey> {
        Coalesce::MergeAdjacent(match self {
            UiMsg::Snapshot(_) => UiCoalesceKey::Snapshot,
            UiMsg::Viewport { .. } => UiCoalesceKey::Viewport,
            UiMsg::Pointer { phase: PointerPhase::Move, source, .. } => {
                UiCoalesceKey::PointerMove(*source)
            }
            UiMsg::PointerHover { .. } => UiCoalesceKey::PointerHover,
            UiMsg::PopupPointerMotion { slot, generation, .. } => {
                UiCoalesceKey::PopupMotion(*slot, *generation)
            }
            UiMsg::Touch { id, phase: PointerPhase::Move, .. } => UiCoalesceKey::TouchMove(*id),
            UiMsg::Scroll { modifiers, .. } => UiCoalesceKey::Scroll(modifier_bits(*modifiers)),
            UiMsg::ScrollSync { key, .. } => UiCoalesceKey::ScrollSync(*key),
            _ => return Coalesce::Barrier,
        })
    }

    fn merge(&mut self, later: Self) {
        match (self, later) {
            (
                UiMsg::Pointer { position_logical, modifiers, input_ns, input_seq, .. },
                UiMsg::Pointer {
                    position_logical: pos,
                    modifiers: mods,
                    input_ns: ns,
                    input_seq: seq,
                    ..
                },
            ) => {
                *position_logical = pos;
                *modifiers = mods;
                *input_ns = (*input_ns).max(ns);
                *input_seq = (*input_seq).max(seq);
            }
            (
                UiMsg::Touch { position_logical, input_ns, input_seq, .. },
                UiMsg::Touch { position_logical: pos, input_ns: ns, input_seq: seq, .. },
            ) => {
                *position_logical = pos;
                *input_ns = (*input_ns).max(ns);
                *input_seq = (*input_seq).max(seq);
            }
            (
                UiMsg::Scroll { position_logical, delta_logical, modifiers, input_ns, input_seq },
                UiMsg::Scroll {
                    position_logical: pos,
                    delta_logical: delta,
                    modifiers: mods,
                    input_ns: ns,
                    input_seq: seq,
                },
            ) => {
                *position_logical = pos;
                delta_logical[0] += delta[0];
                delta_logical[1] += delta[1];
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
        contact: Option<(DirectContact, PointerPhase)>,
        pinned_scene_seq: Option<u64>,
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
            contact: None,
            pinned_scene_seq: None,
        }
    }

    fn pinned_input(input: AppInput, input_ns: u64, scene_seq: u64) -> Self {
        Self::Input {
            input,
            input_ns,
            input_seq: 0,
            contact: None,
            pinned_scene_seq: (scene_seq != 0).then_some(scene_seq),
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
pub fn spawn_ui_thread<App: CtkApp>(
    mut app: App,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_self_tx: mpsc::Sender<UiMsg<App::Snapshot, App::Query>>,
    rx: mpsc::Receiver<UiMsg<App::Snapshot, App::Query>>,
    comp_tx: CompSender,
    a11y_factory: AccessibilityFactory,
    action_sink: Arc<dyn ActionSink<App::Action>>,
    shell: Arc<dyn ShellHandle>,
) -> JoinHandle<()> {
    ctk::style::text_measure::preload_resident_fonts();
    std::thread::Builder::new()
        .name("ctk-ui".into())
        .spawn(move || {
            let _ = app.notify(AppEvent::WindowChrome(shared.shell.layout.load().window_chrome()));
            let font_tx = ui_self_tx.clone();
            ctk::style::text_measure::set_font_change_callback(Some(Arc::new(move |_epoch| {
                let _ = font_tx.send(UiMsg::FontsLoaded);
            })));
            let a11y_action_tx = ui_self_tx.clone();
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
                logical_size: [1100, 760],
                scale: 1.0,
                initialized: false,
                scene_seq: 0,
                last_presented_scene_seq: 0,
                pending_presented_scene_seq: 0,
                last_font_epoch: ctk::style::text_measure::font_epoch(),
                active_direct_contact: None,
                last_direct_gesture: None,
                reconciler: PlatformReconciler::new(),
                dirty: AppDirty::default(),
                a11y_activated: false,
                latest_input_ns: 0,
                flow: ControlFlow::Continue(()),
                pending_queries: Vec::new(),
                pending_custom: Vec::new(),
            };
            model::run(&mut ui, Inbox::blocking(rx));
        })
        .expect("spawn ctk-ui thread")
}

struct UiLoop<App: CtkApp> {
    app: App,
    shared: Arc<SharedState<App::Snapshot>>,
    comp_tx: CompSender,
    a11y: Box<dyn AccessibilityPlatform>,
    a11y_tracker: AccessibilityDeltaTracker,
    action_sink: Arc<dyn ActionSink<App::Action>>,
    shell: Arc<dyn ShellHandle>,
    logical_size: [u32; 2],
    scale: f64,
    initialized: bool,
    scene_seq: u64,
    last_presented_scene_seq: u64,
    pending_presented_scene_seq: u64,
    last_font_epoch: u64,
    active_direct_contact: Option<DirectContact>,
    last_direct_gesture: Option<DirectGestureState>,
    reconciler: PlatformReconciler,
    dirty: AppDirty,
    a11y_activated: bool,
    latest_input_ns: u64,
    flow: ControlFlow<()>,
    pending_queries: Vec<App::Query>,
    pending_custom: Vec<App::Query>,
}

impl<App: CtkApp> UiLoop<App> {
    fn popup_generation_live(&self, slot: PopupSlot, generation: u64) -> bool {
        let applied = self.reconciler.applied().and_then(|s| match slot {
            PopupSlot::Menu => s.menu_popup.map(|p| p.id),
            PopupSlot::Tooltip => s.tooltip_popup.map(|p| p.id),
        });
        let desired = self.app.active_popup(slot).map(|p| p.id);
        applied == Some(generation) && desired == Some(generation)
    }

    fn sync_presented_scene(&mut self) {
        let seq = self.shared.ui.safe_presented_seq(self.pending_presented_scene_seq);
        if seq != 0 && seq != self.last_presented_scene_seq {
            self.last_presented_scene_seq = seq;
            let _ = self.app.notify(AppEvent::ScenePresented { scene_seq: seq });
        }
    }

    fn process(&mut self, m: UiMsg<App::Snapshot, App::Query>) {
        let now = self.shared.now_ns();
        let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
        let dispatched = match m {
            UiMsg::Viewport { logical_size: sz, scale: sc } => {
                if sz != self.logical_size || (sc - self.scale).abs() > 1e-4 || !self.initialized {
                    self.logical_size = sz;
                    self.scale = sc;
                    self.dirty.rebuild = true;
                    self.dirty.a11y = true;
                    self.a11y.set_root_bounds(f64::from(sz[0]), f64::from(sz[1]));
                }
                return;
            }
            UiMsg::AccessibilityActivated => {
                self.a11y_activated = true;
                self.dirty.a11y = true;
                return;
            }
            UiMsg::FontsLoaded => {
                let epoch = ctk::style::text_measure::font_epoch();
                if epoch != self.last_font_epoch {
                    self.last_font_epoch = epoch;
                    if self.initialized {
                        self.dirty.rebuild = true;
                    }
                }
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
            UiMsg::ScenePresented { scene_seq } => {
                self.pending_presented_scene_seq = self.pending_presented_scene_seq.max(scene_seq);
                return;
            }
            UiMsg::CompositorSettled { scene_seq } => {
                if scene_seq != 0 && (scene_seq != self.scene_seq || self.dirty.rebuild) {
                    return;
                }
                DispatchedMsg::event(AppEvent::CompositorSettled { now_ns: now })
            }
            UiMsg::AnimationTick => DispatchedMsg::event(AppEvent::AnimationTick),
            UiMsg::TextureReady { key, texture_id } => {
                DispatchedMsg::event(AppEvent::TextureReady { key, texture_id })
            }
            UiMsg::Pointer {
                phase,
                source,
                position_logical: pos,
                modifiers,
                press_grant,
                scene_seq,
                input_ns,
                input_seq,
            } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                let contact = match source {
                    PointerSource::Mouse { .. } => DirectContact::Pointer,
                    PointerSource::Touch { id } => DirectContact::Touch(id),
                    PointerSource::Pen { tool_id } => DirectContact::Pen(tool_id),
                };
                DispatchedMsg::Input {
                    input: AppInput::Pointer {
                        phase,
                        source,
                        pos,
                        viewport: vp,
                        modifiers,
                        press_grant,
                        scene_seq,
                        input_ns,
                        now_ns: now,
                    },
                    input_ns,
                    input_seq,
                    contact: Some((contact, phase)),
                    pinned_scene_seq: (phase == PointerPhase::Down && scene_seq != 0)
                        .then_some(scene_seq),
                }
            }
            UiMsg::PointerSecondary {
                source,
                position_logical: pos,
                modifiers,
                scene_seq,
                input_ns,
            } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::pinned_input(
                    AppInput::PointerSecondary {
                        source,
                        pos,
                        modifiers,
                        scene_seq,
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
            UiMsg::PopupGesture { surface, gesture, input_ns } => {
                if !self.popup_generation_live(surface.slot, surface.generation) { return; }
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::PopupGesture { surface, gesture, now_ns: now }, input_ns)
            }
            UiMsg::PopupPointerMotion { slot, generation, position_logical: pos } => {
                if !self.popup_generation_live(slot, generation) {
                    return;
                }
                DispatchedMsg::input(AppInput::PopupMotion { slot, generation, pos }, 0)
            }
            UiMsg::PopupPointerClick {
                slot,
                generation,
                source,
                position_logical: pos,
                input_ns,
            } => {
                if !self.popup_generation_live(slot, generation) {
                    return;
                }
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(
                    AppInput::PopupClick { slot, generation, source, pos, now_ns: now },
                    input_ns,
                )
            }
            UiMsg::PopupDismissed { slot, generation } => {
                if !self.popup_generation_live(slot, generation) {
                    return;
                }
                DispatchedMsg::input(AppInput::PopupDismissed { slot, generation }, 0)
            }
            UiMsg::TransientDismissed { generation, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::TransientDismissed { generation, now_ns: now }, input_ns)
            }
            UiMsg::Key { key, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::Key { key, input_ns, now_ns: now }, input_ns)
            }
            UiMsg::Ime { ime, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::Ime { ime, input_ns, now_ns: now }, input_ns)
            }
            UiMsg::WindowFocus(focused) => {
                self.a11y.set_focused(focused);
                DispatchedMsg::input(AppInput::WindowFocus(focused), 0)
            }
            UiMsg::ContentFocus => DispatchedMsg::input(AppInput::ContentFocus { now_ns: now }, 0),
            UiMsg::AccessibilityAction(request) => {
                DispatchedMsg::input(AppInput::AccessibilityAction { request, now_ns: now }, now)
            }
            UiMsg::Touch {
                id,
                phase,
                position_logical: pos,
                press_grant,
                scene_seq,
                input_ns,
                input_seq,
            } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::Input {
                    input: AppInput::Touch {
                        id,
                        phase,
                        pos,
                        viewport: vp,
                        press_grant,
                        scene_seq,
                        input_ns,
                        now_ns: now,
                    },
                    input_ns,
                    input_seq,
                    contact: Some((DirectContact::Touch(id), phase)),
                    pinned_scene_seq: (phase == PointerPhase::Down && scene_seq != 0)
                        .then_some(scene_seq),
                }
            }
            UiMsg::Scroll {
                position_logical: pos,
                delta_logical: delta,
                modifiers,
                input_ns,
                input_seq,
            } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::Input {
                    input: AppInput::Scroll { pos, delta, modifiers, input_ns, now_ns: now },
                    input_ns,
                    input_seq,
                    contact: None,
                    pinned_scene_seq: None,
                }
            }
        };
        match dispatched {
            DispatchedMsg::Input { input, input_ns, input_seq, contact, pinned_scene_seq } => {
                let out = self.app.handle_input(input);
                if let Some(seq) = pinned_scene_seq {
                    self.shared.ui.unpin_scene(seq);
                }
                if let Some((contact_id, phase)) = contact {
                    if phase == PointerPhase::Down
                        && out.consumed
                        && self.active_direct_contact.is_none()
                    {
                        self.active_direct_contact = Some(contact_id);
                    } else if matches!(
                        phase,
                        PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave
                    ) && self.active_direct_contact == Some(contact_id)
                    {
                        self.active_direct_contact = None;
                    }
                }
                self.dispatch_input_outcome(out, input_ns, input_seq);
            }
            DispatchedMsg::Event { event, is_snapshot } => {
                let out = self.app.notify(event);
                if is_snapshot && (out.dirty.rebuild || !self.initialized) {
                    self.dirty.rebuild = true;
                    self.dirty.a11y = true;
                }
                self.apply_notify_outcome(out);
            }
        }
    }

    fn apply_notify_outcome(&mut self, out: NotifyOutcome) {
        self.dirty.merge(out.dirty);
        if let Some((key, offset_y)) = out.scroll_sync {
            self.shared
                .ui
                .direct_scrolls
                .lock()
                .unwrap()
                .sync_offset(self.scene_seq, key, offset_y, 0);
        }
    }

    fn send_effect(&mut self, effect: Effect, input_ns: u64, input_seq: u64) {
        let scene_seq = self.scene_seq;
        let _ = match effect {
            Effect::ScrollTo(key, offset_y) => {
                self.shared.ui.direct_scrolls.lock().unwrap().sync_offset(
                    scene_seq, key, offset_y, input_seq,
                );
                Ok(())
            }
            Effect::OverrideTransform(id, offset) => self.comp_tx.send(
                CompMsg::LocalTransform { scene_seq, id, offset, input_ns, input_seq },
            ),
            Effect::ClearOverride(id) => {
                self.comp_tx.send(CompMsg::ClearLocalTransform { scene_seq, id })
            }
            Effect::CancelFling(key) => self.comp_tx.send(CompMsg::CancelScrollFling(key)),
            Effect::StartFling(fling) => self.comp_tx.send(CompMsg::StartScrollFling(fling)),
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
        for op in out.ops {
            match op {
                OutcomeOp::Action(action) => self.action_sink.send_action(action),
                OutcomeOp::Effect(effect) => self.send_effect(effect, input_ns, input_seq),
                OutcomeOp::WindowCommand(cmd) => self.send_window_command(cmd),
            }
        }
        self.dirty.merge(out.dirty);
    }
}

impl<App: CtkApp> ModelApp for UiLoop<App> {
    type Msg = UiMsg<App::Snapshot, App::Query>;

    fn handle(&mut self, batch: Batch<Self::Msg>, _: &mut Inbox<Self::Msg>) -> ControlFlow<()> {
        for msg in batch.queued {
            self.process(msg);
        }
        self.flow
    }

    fn after_messages(&mut self) {
        self.sync_presented_scene();
        for query in std::mem::take(&mut self.pending_custom) {
            let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
            let sc = self.scale.max(0.5) as f32;
            let out = self.app.notify(AppEvent::Custom {
                query,
                viewport: vp,
                scale: sc,
                now_ns: self.shared.now_ns(),
            });
            self.apply_notify_outcome(out);
        }
        let now_ns = self.shared.now_ns();
        if let Some(deadline_ns) = self.app.next_timer_ns()
            && now_ns >= deadline_ns
        {
            let out = self.app.handle_input(AppInput::TimerTick { now_ns });
            self.dispatch_input_outcome(out, now_ns, 0);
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
                Demand::WaitUntil(Instant::now() + Duration::from_nanos(deadline_ns - now_ns))
            };
            demand = demand.sooner(timer);
        }
        demand
    }

    fn render(&mut self, now_ns: u64, _: u64, _: Demand, _: &mut Inbox<Self::Msg>) {
        let mut dirty = std::mem::take(&mut self.dirty);
        let latest_input_ns = std::mem::take(&mut self.latest_input_ns);
        if self.app.set_accessibility_active(self.a11y.is_active()) {
            dirty.rebuild = true;
            dirty.a11y = true;
        }
        if dirty.rebuild {
            self.sync_presented_scene();
            let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
            let sc = self.scale.max(0.5) as f32;
            let build_start = std::time::Instant::now();
            let mut built = self.app.build_scene(vp, sc, now_ns);
            let ui_build_ns = build_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            for action in built.actions {
                self.action_sink.send_action(action);
            }
            self.send_effects(built.effects, latest_input_ns, 0);
            self.scene_seq = self.scene_seq.wrapping_add(1).max(1);
            self.app.on_scene_submitted(self.scene_seq);
            let hit_regions = Arc::new(std::mem::take(&mut built.scene.hit_regions));
            let _ = self.comp_tx.send(CompMsg::Scene {
                scene_seq: self.scene_seq,
                scene: Arc::new(built.scene),
                hit_regions,
                motion: Box::new(built.motion),
                animating: built.animating,
                input_ns: latest_input_ns,
                ui_build_ns,
            });
            self.shared
                .ui
                .direct_scrolls
                .lock()
                .unwrap()
                .update(self.scene_seq, built.direct_scroll_targets);
            if !self.initialized {
                self.initialized = true;
                dirty.a11y = true;
            }
            if built.a11y_changed {
                dirty.a11y = true;
            }
        }

        let next_direct_gesture = resolve_direct_gesture_state(
            self.scene_seq,
            &mut self.active_direct_contact,
            self.app.drag_state(),
        );
        if next_direct_gesture != self.last_direct_gesture {
            self.last_direct_gesture = next_direct_gesture.clone();
            self.shared.ui.direct_gesture.store(Arc::new(next_direct_gesture));
        }

        let sc = self.scale.max(0.5) as f32;
        let prev_menu = self.reconciler.applied().and_then(|s| s.menu_popup);
        let prev_tip = self.reconciler.applied().and_then(|s| s.tooltip_popup);
        let had_applied = self.reconciler.applied().is_some();
        let next_ime = self.app.ime_state();
        let desired_platform = DesiredPlatformState {
            cursor: self.app.desired_cursor(),
            ime: next_ime.enabled.then_some(next_ime),
            menu_popup: self.app.active_popup(PopupSlot::Menu).map(|p| p.to_surface_spec(sc)),
            tooltip_popup: self
                .app
                .active_popup(PopupSlot::Tooltip)
                .map(|p| p.to_surface_spec(sc)),
            a11y_epoch: ctk::Epoch::ZERO,
        };
        let diff = self.reconciler.reconcile(&desired_platform);

        for (slot, prev, changed) in [
            (PopupSlot::Menu, prev_menu, diff.menu_popup),
            (PopupSlot::Tooltip, prev_tip, diff.tooltip_popup),
        ] {
            let Some(next) = changed else { continue };
            match next {
                Some(spec) => {
                    let open_surface = prev.is_none_or(|p| spec.surface_changed(&p));
                    let rebuild_scene = open_surface || prev.is_none_or(|p| spec.content_changed(&p));
                    if open_surface {
                        self.shell.send(ShellCmd::OpenPopup(PopupOpenSpec {
                            slot,
                            generation: spec.id,
                            anchor_rect: spec.anchor_rect,
                            placed_origin: spec.placed_origin,
                            logical_size: spec.logical_size,
                            grab: spec.grab,
                            opened_input_ns: spec.opened_input_ns,
                        }));
                    }
                    if rebuild_scene
                        && let Some(scene) = self.app.build_popup_scene(slot, sc)
                    {
                        let _ = self.comp_tx.send(CompMsg::PopupScene {
                            slot,
                            generation: spec.id,
                            scene: Arc::new(scene),
                            opened_input_ns: spec.opened_input_ns,
                        });
                    }
                    dirty.a11y = true;
                }
                None => {
                    if let Some(prev_spec) = prev {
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
            self.shell.send(ShellCmd::SetImeState(ime_opt.unwrap_or_default()));
            dirty.a11y = true;
        }

        if let Some(next_cursor) = diff.cursor {
            self.shell.send(ShellCmd::SetCursor(next_cursor));
        }

        if std::mem::take(&mut self.a11y_activated) {
            self.a11y_tracker.reset();
        }
        if dirty.a11y || !self.a11y.is_active() {
            sync_accessibility_if_active(self.a11y.as_mut(), &mut self.a11y_tracker, || {
                self.app.build_a11y_tree()
            });
        }

        let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
        let sc = self.scale.max(0.5) as f32;
        for query in std::mem::take(&mut self.pending_queries) {
            let _ = self.app.notify(AppEvent::Custom {
                query,
                viewport: vp,
                scale: sc,
                now_ns,
            });
        }
    }

    fn next_wake(&mut self, _: u64) -> NextWake {
        let now_ns = self.shared.now_ns();
        let mut next = NextWake::after(now_ns);
        if let Some(deadline_ns) = self.app.next_timer_ns() {
            next.at(deadline_ns.max(now_ns.saturating_add(1)));
        }
        next
    }

    fn on_wait_timeout(&mut self, deadline_ns: u64) {
        self.shared.core.on_wait_timeout(deadline_ns);
    }

    fn shutdown(&mut self, _: &mut Inbox<Self::Msg>) {}
}

fn resolve_direct_gesture_state(
    scene_seq: u64,
    active_direct_contact: &mut Option<DirectContact>,
    drag: DragState,
) -> Option<DirectGestureState> {
    match drag {
        DragState::Idle => {
            *active_direct_contact = None;
            None
        }
        DragState::Pending => None,
        DragState::Bound(binding) => {
            if scene_seq == 0 {
                return None;
            }
            let contact = (*active_direct_contact)?;
            Some(DirectGestureState {
                scene_seq,
                contact,
                binding,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::MouseButton;
    use ctk_scene::TransformId;

    const TEST_ROOT_NODE_ID: accesskit::NodeId = accesskit::NodeId(1);

    fn describe(msg: &UiMsg<u32, ()>) -> String {
        match msg {
            UiMsg::Snapshot(snapshot) => format!("snapshot {snapshot}"),
            UiMsg::Viewport { logical_size, scale } => format!("viewport {logical_size:?} {scale}"),
            UiMsg::Pointer { phase, source, position_logical, input_ns, input_seq, .. } => {
                format!("pointer {phase:?} {source:?} {position_logical:?} {input_ns} {input_seq}")
            }
            UiMsg::PointerHover { position_logical, input_ns, .. } => {
                format!("hover {position_logical:?} {input_ns}")
            }
            UiMsg::PopupPointerMotion { slot, generation, position_logical } => {
                format!("popup {slot:?} {generation} {position_logical:?}")
            }
            UiMsg::Touch { id, phase, position_logical, input_ns, input_seq, .. } => {
                format!("touch {id} {phase:?} {position_logical:?} {input_ns} {input_seq}")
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
    fn ui_coalescing_merges_only_adjacent_messages_with_the_same_key() {
        let pointer = |phase, source, x, ns| UiMsg::Pointer {
            phase,
            source,
            position_logical: [x, 0.0],
            modifiers: KeyModifiers::default(),
            press_grant: None,
            scene_seq: 0,
            input_ns: ns,
            input_seq: ns,
        };
        let touch_move = |id, x, ns| UiMsg::Touch {
            id,
            phase: PointerPhase::Move,
            position_logical: [x, 0.0],
            press_grant: None,
            scene_seq: 0,
            input_ns: ns,
            input_seq: ns,
        };
        let scroll = |dy, ns| UiMsg::Scroll {
            position_logical: [5.0, 6.0],
            delta_logical: [0.0, dy],
            modifiers: KeyModifiers::default(),
            input_ns: ns,
            input_seq: ns,
        };
        let primary = PointerSource::Mouse { button: MouseButton::Primary };
        let secondary = PointerSource::Mouse { button: MouseButton::Secondary };
        let out: Vec<String> = model::coalesce(vec![
            pointer(PointerPhase::Down, primary, 1.0, 1),
            pointer(PointerPhase::Move, primary, 2.0, 3),
            pointer(PointerPhase::Move, primary, 3.0, 2),
            pointer(PointerPhase::Move, secondary, 4.0, 4),
            pointer(PointerPhase::Up, primary, 4.0, 5),
            scroll(12.0, 7),
            scroll(18.0, 6),
            UiMsg::Snapshot(Arc::new(1)),
            UiMsg::Snapshot(Arc::new(2)),
            UiMsg::Viewport { logical_size: [10, 20], scale: 2.0 },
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
                source: None,
                modifiers: KeyModifiers::default(),
                input_ns: 19,
            },
            UiMsg::PopupPointerMotion { slot: PopupSlot::Menu, generation: 1, position_logical: [1.0, 1.0] },
            UiMsg::PopupPointerMotion { slot: PopupSlot::Menu, generation: 2, position_logical: [3.0, 3.0] },
            UiMsg::PopupPointerMotion { slot: PopupSlot::Tooltip, generation: 1, position_logical: [2.0, 2.0] },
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
                "pointer Move Mouse { button: Primary } [3.0, 0.0] 3 3",
                "pointer Move Mouse { button: Secondary } [4.0, 0.0] 4 4",
                "pointer Up Mouse { button: Primary } [4.0, 0.0] 5 5",
                "scroll [5.0, 6.0] [0.0, 30.0] 7 7",
                "snapshot 2",
                "viewport [10, 20] 2",
                "snapshot 3",
                "touch 1 Move [1.0, 0.0] 10 10",
                "touch 2 Move [2.0, 0.0] 11 11",
                "touch 1 Move [4.0, 0.0] 12 12",
                "hover None 20",
                "popup Menu 1 [1.0, 1.0]",
                "popup Menu 2 [3.0, 3.0]",
                "popup Tooltip 1 [2.0, 2.0]",
                "sync 1 2",
                "sync 2 3",
                "settled",
                "settled",
            ]
        );
    }

    #[test]
    fn direct_contact_survives_undecided_drag_and_activates_binding_on_transition() {
        let mut contact = Some(DirectContact::Pointer);
        let undecided = resolve_direct_gesture_state(3, &mut contact, DragState::Pending);
        assert!(undecided.is_none());
        assert_eq!(contact, Some(DirectContact::Pointer));

        let mut t = ctk_scene::TransformTree::new();
        let tx = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let binding = DirectGestureBinding::Scroll {
            key: ScrollAreaKey(1),
            transform_id: tx,
            origin_y: 200.0,
            start_offset_y: 0.0,
            max_scroll_y: 120.0,
            slop_cleared: true,
        };
        let active =
            resolve_direct_gesture_state(3, &mut contact, DragState::Bound(binding.clone()));
        assert_eq!(
            active,
            Some(DirectGestureState {
                scene_seq: 3,
                contact: DirectContact::Pointer,
                binding,
            })
        );

        let cleared = resolve_direct_gesture_state(3, &mut contact, DragState::Idle);
        assert!(cleared.is_none());
        assert_eq!(contact, None);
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
    }

    impl ShellHandle for RecordingShell {
        fn send(&self, cmd: ShellCmd) {
            let tag = match cmd {
                ShellCmd::Minimize => "minimize",
                ShellCmd::OpenPopup(s) => {
                    let is_menu = s.slot == PopupSlot::Menu;
                    self.opened_popups.lock().unwrap().push(s);
                    if is_menu { "open_menu" } else { "open_tooltip" }
                }
                ShellCmd::ClosePopup { slot, generation } => {
                    self.closed_popups.lock().unwrap().push((slot, generation));
                    if slot == PopupSlot::Menu { "close_menu" } else { "close_tooltip" }
                }
                ShellCmd::SetImeState(_) => "ime",
                ShellCmd::SetCursor(icon) => {
                    self.cursors.lock().unwrap().push(icon);
                    "cursor"
                }
                _ => "other",
            };
            self.cmds.lock().unwrap().push(tag);
        }
        fn stop(&self) {}
    }

    enum ToyQuery {
        Ping,
        Inline,
        SetCursor(CursorIcon),
        ArmTimer(Option<u64>),
        BoxRect(mpsc::Sender<Option<[f32; 4]>>),
        RelayoutMenu(Rect),
        ReplaceMenu(u64),
    }

    struct ToyApp {
        inputs: Arc<std::sync::Mutex<Vec<&'static str>>>,
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        timer_ticks: Arc<std::sync::Mutex<Vec<u64>>>,
        scroll_tx: TransformId,
        drag: DragState,
        popup_id: Option<u64>,
        popup_anchor: Rect,
        popup_content_rev: u64,
        close_popup_on_snapshot: Option<u32>,
        ime_enabled: bool,
        scroll_offset: f32,
        animating: bool,
        cursor: CursorIcon,
        timer_deadline_ns: Option<u64>,
        timer_notify: Option<mpsc::Sender<u64>>,
    }

    impl ToyApp {
        fn new(scroll_tx: TransformId) -> Self {
            Self {
                inputs: Default::default(),
                events: Default::default(),
                timer_ticks: Default::default(),
                scroll_tx,
                drag: DragState::Idle,
                popup_id: None,
                popup_anchor: Rect::new(0.0, 0.0, 40.0, 20.0),
                popup_content_rev: 1,
                close_popup_on_snapshot: None,
                ime_enabled: false,
                scroll_offset: 0.0,
                animating: false,
                cursor: CursorIcon::Default,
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
                AppInput::Pointer { phase: PointerPhase::Down, .. } => {
                    self.drag = DragState::Bound(DirectGestureBinding::Scroll {
                        key: ScrollAreaKey(5),
                        transform_id: self.scroll_tx,
                        origin_y: 10.0,
                        start_offset_y: 0.0,
                        max_scroll_y: 80.0,
                        slop_cleared: true,
                    });
                    (
                        "pointer",
                        InputOutcome {
                            ops: vec![
                                OutcomeOp::Effect(Effect::OverrideTransform(
                                    self.scroll_tx,
                                    [3.0, 4.0],
                                )),
                                OutcomeOp::Action("pointer_down"),
                                OutcomeOp::WindowCommand(WindowCommand::Minimize),
                            ],
                            consumed: true,
                            ..Default::default()
                        },
                    )
                }
                AppInput::Pointer { .. } => {
                    self.drag = DragState::Idle;
                    (
                        "pointer",
                        InputOutcome {
                            ops: vec![OutcomeOp::Effect(Effect::ClearOverride(self.scroll_tx))],
                            ..Default::default()
                        },
                    )
                }
                AppInput::PointerSecondary { .. } => {
                    self.popup_id = Some(1);
                    self.popup_content_rev += 1;
                    ("secondary", InputOutcome::default())
                }
                AppInput::PointerHover { .. } => ("hover", InputOutcome::default()),
                AppInput::Touch { .. } => ("touch", InputOutcome::default()),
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
                AppInput::Key { .. } => (
                    "key",
                    InputOutcome { ops: vec![OutcomeOp::Action("key")], ..Default::default() },
                ),
                AppInput::Ime { .. } => {
                    self.ime_enabled = true;
                    ("ime", InputOutcome::default())
                }
                AppInput::PopupGesture { .. } => ("popup_gesture", InputOutcome::default()),
                AppInput::PopupMotion { .. } => {
                    self.popup_content_rev += 1;
                    ("popup_motion", InputOutcome::default())
                }
                AppInput::PopupClick { .. } => (
                    "popup_click",
                    InputOutcome {
                        ops: vec![OutcomeOp::Action("popup_click")],
                        ..Default::default()
                    },
                ),
                AppInput::PopupDismissed { .. } => {
                    self.popup_id = None;
                    ("popup_dismissed", AppDirty { a11y: true, ..Default::default() }.into())
                }
                AppInput::TransientDismissed { .. } => ("transient_dismissed", InputOutcome::default()),
                AppInput::WindowFocus(_) => ("window_focus", InputOutcome::default()),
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

        fn notify(&mut self, event: AppEvent<u32, ToyQuery>) -> NotifyOutcome {
            let (tag, out) = match event {
                AppEvent::Snapshot { snapshot, .. } => {
                    self.animating = true;
                    if self.close_popup_on_snapshot == Some(*snapshot) {
                        self.popup_id = None;
                    }
                    ("snapshot", NotifyOutcome::rebuild(true))
                }
                AppEvent::WindowChrome(_) => ("window_chrome", NotifyOutcome::rebuild(true)),
                AppEvent::TextureReady { .. } => ("texture_ready", NotifyOutcome::rebuild(true)),
                AppEvent::ScrollOffsetSync { key, offset_y } => {
                    self.scroll_offset = offset_y.clamp(0.0, 80.0);
                    (
                        "scroll_sync",
                        NotifyOutcome {
                            dirty: AppDirty { rebuild: true, ..Default::default() },
                            scroll_sync: Some((key, self.scroll_offset)),
                        },
                    )
                }
                AppEvent::ScenePresented { .. } => {
                    ("scene_presented", NotifyOutcome::default())
                }
                AppEvent::CompositorSettled { .. } => {
                    ("compositor_settled", NotifyOutcome::rebuild(true))
                }
                AppEvent::AnimationTick => {
                    ("animation_tick", NotifyOutcome::rebuild(self.animating))
                }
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
                AppEvent::Custom { query: ToyQuery::ArmTimer(deadline), .. } => {
                    self.timer_deadline_ns = deadline;
                    ("arm_timer", NotifyOutcome::default())
                }
                AppEvent::Custom { query: ToyQuery::BoxRect(reply), .. } => {
                    let _ = reply.send(Some([1.0, 2.0, 3.0, 4.0]));
                    return NotifyOutcome::default();
                }
                AppEvent::Custom { query: ToyQuery::RelayoutMenu(rect), .. } => {
                    self.popup_anchor = rect;
                    ("relayout_menu", NotifyOutcome::default())
                }
                AppEvent::Custom { query: ToyQuery::ReplaceMenu(id), .. } => {
                    self.popup_id = Some(id);
                    self.popup_content_rev += 1;
                    ("replace_menu", NotifyOutcome::default())
                }
            };
            self.events.lock().unwrap().push(tag);
            out
        }

        fn build_scene(&mut self, vp: [f32; 2], scale: f32, _now_ns: u64) -> BuiltAppScene<&'static str> {
            BuiltAppScene {
                scene: SceneTransaction::empty(Size::new(vp[0], vp[1]), scale),
                motion: CompositorMotionState::new(),
                actions: vec!["built"],
                effects: Vec::new(),
                direct_scroll_targets: vec![DirectScrollTarget {
                    key: ScrollAreaKey(5),
                    transform_id: self.scroll_tx,
                    viewport_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
                    offset_y: self.scroll_offset,
                    max_scroll_y: 80.0,
                }],
                animating: self.animating,
                ime_active: self.ime_enabled,
                a11y_changed: false,
            }
        }

        fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate {
            make_tree(1.0)
        }

        fn active_popup(&self, slot: PopupSlot) -> Option<AppPopupDescriptor> {
            (slot == PopupSlot::Menu)
                .then_some(self.popup_id)
                .flatten()
                .map(|id| AppPopupDescriptor {
                    id,
                    anchor_rect: self.popup_anchor,
                    placed_origin: None,
                    logical_size: [100, 80],
                    grab: true,
                    opened_input_ns: 10,
                    content_rev: self.popup_content_rev,
                })
        }

        fn build_popup_scene(&mut self, slot: PopupSlot, scale: f32) -> Option<SceneTransaction> {
            (slot == PopupSlot::Menu && self.popup_id.is_some())
                .then(|| SceneTransaction::empty(Size::new(100.0, 80.0), scale))
        }

        fn ime_state(&mut self) -> ImeCursorState {
            ImeCursorState { enabled: self.ime_enabled, ..Default::default() }
        }

        fn drag_state(&self) -> DragState {
            self.drag.clone()
        }

        fn desired_cursor(&self) -> CursorIcon {
            self.cursor
        }

        fn next_timer_ns(&self) -> Option<u64> {
            self.timer_deadline_ns
        }
    }

    fn sync_ui_barrier(tx: &mpsc::Sender<UiMsg<u32, ToyQuery>>) -> Option<[f32; 4]> {
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(UiMsg::App(ToyQuery::BoxRect(reply_tx), Delivery::AfterRender)).unwrap();
        reply_rx.recv().unwrap()
    }

    #[test]
    fn toy_ctk_app_handles_all_app_input_and_app_event_variants() {
        let mut transforms = ctk_scene::TransformTree::new();
        let scroll_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_tx, ui_rx) = mpsc::channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp_tx, Arc::new(NoopWaker));
        let sink = Arc::new(RecordingSink::default());
        let shell = Arc::new(RecordingShell::default());
        let app = ToyApp::new(scroll_tx);
        let inputs = Arc::clone(&app.inputs);
        let events = Arc::clone(&app.events);
        let handle = spawn_ui_thread(
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            comp_tx,
            Box::new(|_, _, _| Box::new(MockA11y { active: true, updates: Vec::new() })),
            sink.clone(),
            shell.clone(),
        );

        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        assert_eq!(sync_ui_barrier(&ui_tx), Some([1.0, 2.0, 3.0, 4.0]));

        ui_tx.send(UiMsg::Pointer {
            phase: PointerPhase::Down,
            source: PointerSource::Mouse { button: MouseButton::Primary },
            position_logical: [10.0, 20.0],
            modifiers: KeyModifiers::default(),
            press_grant: None,
            scene_seq: 0,
            input_ns: 100,
            input_seq: 1,
        }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(shared.ui.direct_gesture.load().is_some());

        ui_tx.send(UiMsg::Pointer {
            phase: PointerPhase::Up,
            source: PointerSource::Mouse { button: MouseButton::Primary },
            position_logical: [10.0, 20.0],
            modifiers: KeyModifiers::default(),
            press_grant: None,
            scene_seq: 0,
            input_ns: 110,
            input_seq: 2,
        }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(shared.ui.direct_gesture.load().is_none());

        for msg in [
            UiMsg::PointerSecondary {
                source: PointerSource::Mouse { button: MouseButton::Secondary },
                position_logical: [12.0, 14.0],
                modifiers: KeyModifiers::default(),
                scene_seq: 0,
                input_ns: 120,
            },
            UiMsg::PopupPointerMotion {
                slot: PopupSlot::Menu,
                generation: 1,
                position_logical: [20.0, 30.0],
            },
        ] {
            ui_tx.send(msg).unwrap();
            let _ = sync_ui_barrier(&ui_tx);
        }
        for msg in [
            UiMsg::PopupPointerClick {
                slot: PopupSlot::Menu,
                generation: 1,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                position_logical: [20.0, 30.0],
                input_ns: 130,
            },
            UiMsg::PopupDismissed { slot: PopupSlot::Menu, generation: 1 },
            UiMsg::PointerHover {
                position_logical: Some([5.0, 6.0]),
                source: Some(PointerSource::Mouse { button: MouseButton::Primary }),
                modifiers: KeyModifiers::default(),
                input_ns: 140,
            },
            UiMsg::Touch {
                id: 7,
                phase: PointerPhase::Down,
                position_logical: [15.0, 25.0],
                press_grant: None,
                scene_seq: 0,
                input_ns: 150,
                input_seq: 3,
            },
            UiMsg::Scroll {
                position_logical: [15.0, 25.0],
                delta_logical: [0.0, 24.0],
                modifiers: KeyModifiers::default(),
                input_ns: 160,
                input_seq: 4,
            },
            UiMsg::Key { key: KeyPress { keysym: b'a' as u32, utf8: "a".into(), modifiers: ctk::KeyModifiers::default() }, input_ns: 170 },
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
            UiMsg::AnimationTick,
            UiMsg::App(ToyQuery::Ping, Delivery::BeforeRender),
        ] {
            ui_tx.send(msg).unwrap();
        }
        let _ = sync_ui_barrier(&ui_tx);

        let scroll_targets = shared.ui.direct_scrolls.lock().unwrap().targets.clone();
        assert_eq!(scroll_targets.len(), 1);
        assert!((scroll_targets[0].offset_y - 80.0).abs() < 1e-4);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join().unwrap();

        let recorded_inputs = inputs.lock().unwrap().clone();
        for tag in [
            "pointer", "secondary", "popup_motion", "popup_click", "popup_dismissed", "hover",
            "touch", "scroll", "key", "ime", "window_focus", "content_focus", "a11y_action",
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
        assert_eq!(input_actions, vec!["pointer_down", "popup_click", "key", "a11y"]);
        let cmds = shell.cmds.lock().unwrap().clone();
        for cmd in ["minimize", "open_menu", "close_menu", "ime"] {
            assert!(cmds.contains(&cmd), "missing {cmd} in {cmds:?}");
        }
        let comp_msgs: Vec<CompMsg> = comp_rx.try_iter().collect();
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::Scene { animating: true, .. })));
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::LocalTransform { id, .. } if *id == scroll_tx)));
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::ClearLocalTransform { id, .. } if *id == scroll_tx)));
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::PopupScene { slot: PopupSlot::Menu, .. })));
    }

    #[test]
    fn ui_thread_handles_its_whole_shutdown_batch_without_building_a_scene() {
        let (ui_tx, ui_rx) = mpsc::channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let sink = Arc::new(RecordingSink::default());
        let app = ToyApp::new(TransformId::ROOT);
        let events = Arc::clone(&app.events);
        let key = |utf8: &str| UiMsg::Key {
            key: KeyPress {
                keysym: 0,
                utf8: utf8.into(),
                modifiers: ctk::KeyModifiers::default(),
            },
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
        spawn_ui_thread(
            app,
            Arc::new(SharedState::<u32>::default()),
            ui_tx,
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: true, updates: Vec::new() })),
            sink.clone(),
            Arc::new(RecordingShell::default()),
        )
        .join()
        .unwrap();

        assert_eq!(*sink.actions.lock().unwrap(), vec!["key", "key"]);
        assert_eq!(*events.lock().unwrap(), vec!["window_chrome", "snapshot"]);
        assert_eq!(comp_rx.try_iter().count(), 0);
    }

    #[test]
    fn stale_compositor_settled_is_ignored_until_matching_scene_seq() {
        let (ui_tx, ui_rx) = mpsc::channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new(TransformId::ROOT);
        let events = Arc::clone(&app.events);
        let handle = spawn_ui_thread(
            app,
            Arc::new(SharedState::<u32>::default()),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            Arc::new(RecordingShell::default()),
        );

        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        ui_tx.send(UiMsg::Snapshot(Arc::new(2))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);

        let latest_seq = comp_rx
            .try_iter()
            .filter_map(|m| match m {
                CompMsg::Scene { scene_seq, .. } => Some(scene_seq),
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
        handle.join().unwrap();
    }

    #[test]
    fn cursor_reconciliation_sends_set_cursor_only_on_transitions() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_tx, ui_rx) = mpsc::channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let shell = Arc::new(RecordingShell::default());
        let app = ToyApp::new(TransformId::ROOT);
        let handle = spawn_ui_thread(
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            shell.clone(),
        );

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
        handle.join().unwrap();
    }

    #[test]
    fn next_timer_ns_wakes_ui_thread_on_deadline_without_messages_and_respects_cancel() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_tx, ui_rx) = mpsc::channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let (tick_tx, tick_rx) = mpsc::channel();
        let mut app = ToyApp::new(TransformId::ROOT);
        app.timer_notify = Some(tick_tx);
        let timer_ticks = Arc::clone(&app.timer_ticks);
        let handle = spawn_ui_thread(
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(RecordingSink::default()),
            Arc::new(RecordingShell::default()),
        );

        let now = shared.now_ns();
        let deadline = now + 30_000_000;
        ui_tx
            .send(UiMsg::App(ToyQuery::ArmTimer(Some(deadline)), Delivery::Inline))
            .unwrap();
        let fired_ns = tick_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("TimerTick must fire without incoming messages");
        assert!(fired_ns >= deadline);
        assert_eq!(timer_ticks.lock().unwrap().len(), 1);
        assert!(tick_rx.recv_timeout(Duration::from_millis(40)).is_err());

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
        assert!(tick_rx.recv_timeout(Duration::from_millis(90)).is_err());
        assert_eq!(timer_ticks.lock().unwrap().len(), 1);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn popup_reconciler_closes_on_snapshot_relayouts_same_gen_and_rejects_stale_callbacks() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_tx, ui_rx) = mpsc::channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let sink = Arc::new(RecordingSink::default());
        let shell = Arc::new(RecordingShell::default());
        let mut app = ToyApp::new(TransformId::ROOT);
        app.close_popup_on_snapshot = Some(99);
        let inputs = Arc::clone(&app.inputs);
        let handle = spawn_ui_thread(
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            sink.clone(),
            shell.clone(),
        );

        ui_tx.send(UiMsg::App(ToyQuery::ReplaceMenu(10), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(shell.opened_popups.lock().unwrap().len(), 1);
        assert_eq!(shell.opened_popups.lock().unwrap()[0].generation, 10);

        ui_tx
            .send(UiMsg::App(
                ToyQuery::RelayoutMenu(Rect::new(40.0, 60.0, 40.0, 20.0)),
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

        ui_tx.send(UiMsg::App(ToyQuery::ReplaceMenu(11), Delivery::Inline)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(shell.opened_popups.lock().unwrap().last().unwrap().generation, 11);

        ui_tx
            .send(UiMsg::PopupPointerClick {
                slot: PopupSlot::Menu,
                generation: 10,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                position_logical: [10.0, 10.0],
                input_ns: 200,
            })
            .unwrap();
        ui_tx
            .send(UiMsg::PopupDismissed { slot: PopupSlot::Menu, generation: 10 })
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(!inputs.lock().unwrap().contains(&"popup_click"));
        assert!(!inputs.lock().unwrap().contains(&"popup_dismissed"));
        assert!(shell.closed_popups.lock().unwrap().is_empty());

        ui_tx.send(UiMsg::Snapshot(Arc::new(99))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(*shell.closed_popups.lock().unwrap(), vec![(PopupSlot::Menu, 11)]);
        assert!(comp_rx.try_iter().any(|m| matches!(
            m,
            CompMsg::PopupScene { slot: PopupSlot::Menu, generation: 11, .. }
        )));

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join().unwrap();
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
        let (ui_tx, ui_rx) = mpsc::channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let app = ToyApp::new(TransformId::ROOT);
        let tx_id = app.scroll_tx;
        let handle = spawn_ui_thread(
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(LogWaker(Arc::clone(&log)))),
            Box::new(|_, _, _| Box::new(MockA11y { active: false, updates: Vec::new() })),
            Arc::new(LogActions(Arc::clone(&log))),
            Arc::new(LogShell(Arc::clone(&log))),
        );
        let _ = sync_ui_barrier(&ui_tx);
        log.lock().unwrap().clear();

        ui_tx
            .send(UiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Mouse { button: MouseButton::Primary },
                position_logical: [10.0, 10.0],
                modifiers: KeyModifiers::default(),
                press_grant: None,
                scene_seq: 0,
                input_ns: 100,
                input_seq: 1,
            })
            .unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(comp_rx.try_iter().any(|m| matches!(
            m,
            CompMsg::LocalTransform { id, .. } if id == tx_id
        )));
        let events = log.lock().unwrap().clone();
        let eff_idx = events.iter().position(|&e| e == "effect:comp_send").expect("effect");
        let act_idx = events.iter().position(|&e| e == "pointer_down").expect("action");
        let cmd_idx = events.iter().position(|&e| e == "cmd:minimize").expect("window command");
        assert!(eff_idx < act_idx && act_idx < cmd_idx, "expected effect -> action -> cmd, got {events:?}");

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join().unwrap();
    }
}
