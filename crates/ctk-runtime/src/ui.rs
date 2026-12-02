use crate::model::{self, Batch, Coalesce, Demand, Inbox, ModelApp, ModelMsg, NextWake, Route};
use crate::platform::{AccessibilityFactory, AccessibilityPlatform, ShellHandle};
use crate::state::{
    ActionSink, CompMsg, CompSender, DirectContact, DirectGestureState, PopupOpenSpec, PopupSlot,
    ScaledStillBackdrops, SharedState, ShellCmd, TextureKey, UiMsg,
};
use ctk::{
    CompositorMotionState, DirectGestureBinding, DirectScrollTarget, ImeCursorState, ImeEvent,
    KeyPress, MouseButton, PointerPhase, ScrollAreaKey, ScrollFlingAnim, StillBackdropRect,
    WindowChromeState, WindowCommand,
};
use ctk_render::UiRenderer;
use ctk_scene::{Rect, SceneTransaction, Size, TransformId};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppDirty {
    pub rebuild: bool,
    pub popup: bool,
    pub ime: bool,
    pub a11y: bool,
}

impl AppDirty {
    fn merge(&mut self, other: Self) {
        self.rebuild |= other.rebuild;
        self.popup |= other.popup;
        self.ime |= other.ime;
        self.a11y |= other.a11y;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppPopupDescriptor {
    pub id: u64,
    pub anchor_rect: Rect,
    pub logical_size: [u32; 2],
    pub grab: bool,
    pub opened_input_ns: u64,
    pub hovered_item: Option<usize>,
}

pub struct BuiltAppScene {
    pub scene: SceneTransaction,
    pub still_backdrops: Vec<StillBackdropRect>,
    pub need_full_cache: bool,
    pub need_subsurface_sync: bool,
    pub motion: CompositorMotionState,
    pub extra_requests: Vec<Box<dyn std::any::Any + Send>>,
    pub direct_scroll_targets: Vec<DirectScrollTarget>,
    pub animating_drawers: bool,
    pub ime_active: bool,
}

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
        button: MouseButton,
        pos: [f32; 2],
        viewport: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    },
    PointerSecondary {
        pos: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    },
    PointerHover {
        pos: Option<[f32; 2]>,
        input_ns: u64,
        now_ns: u64,
    },
    Touch {
        id: u64,
        phase: PointerPhase,
        pos: [f32; 2],
        viewport: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    },
    Scroll {
        pos: [f32; 2],
        delta: [f32; 2],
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
    PopupMotion {
        slot: PopupSlot,
        pos: [f32; 2],
    },
    PopupClick {
        slot: PopupSlot,
        pos: [f32; 2],
        now_ns: u64,
    },
    PopupDismissed {
        slot: PopupSlot,
    },
    WindowFocus(bool),
    AccessibilityAction {
        request: accesskit::ActionRequest,
        now_ns: u64,
    },
}

pub struct InputOutcome<A = ()> {
    pub actions: Vec<A>,
    pub compositor_override: Option<(TransformId, [f32; 2])>,
    pub clear_compositor_override: Option<TransformId>,
    pub scroll_update: Option<(ScrollAreaKey, f32)>,
    pub start_scroll_fling: Option<ScrollFlingAnim>,
    pub cancel_scroll_fling: Option<ScrollAreaKey>,
    pub window_command: Option<WindowCommand>,
    pub dirty: AppDirty,
    pub consumed: bool,
}

impl<A> Default for InputOutcome<A> {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            compositor_override: None,
            clear_compositor_override: None,
            scroll_update: None,
            start_scroll_fling: None,
            cancel_scroll_fling: None,
            window_command: None,
            dirty: AppDirty::default(),
            consumed: false,
        }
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
    ChromePresented(u64),
    ContentMoving(bool),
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
    pub chrome_hold: Option<bool>,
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
        _ui_tx: &mpsc::Sender<UiMsg<Self::Snapshot, Self::Action, Self::Query>>,
    ) -> Vec<wgpu::Texture> {
        Vec::new()
    }

    fn build_resize_fallback_scene(
        logical_size: [u32; 2],
        scale: f64,
        _chrome: WindowChromeState,
        _snapshot: Option<Arc<Self::Snapshot>>,
        _now_ns: u64,
    ) -> (SceneTransaction, Vec<StillBackdropRect>) {
        let vp = Size::new(
            logical_size[0].max(1) as f32,
            logical_size[1].max(1) as f32,
        );
        (SceneTransaction::empty(vp, scale.max(0.5) as f32), Vec::new())
    }

    fn handle_input(&mut self, input: AppInput) -> InputOutcome<Self::Action>;
    fn notify(&mut self, event: AppEvent<Self::Snapshot, Self::Query>) -> NotifyOutcome;
    fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene;
    fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate;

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
    PointerMove(MouseButton),
    PointerHover,
    PopupMotion(PopupSlot),
    TouchMove(u64),
    Scroll,
    ScrollSync(ScrollAreaKey),
    ChromePresented,
}

impl<S: Send + Sync + 'static, A: Send + 'static, Q: Send + 'static> ModelMsg for UiMsg<S, A, Q> {
    type Key = UiCoalesceKey;

    fn route(&self) -> Route {
        Route::Queued
    }

    fn coalesce(&self) -> Coalesce<UiCoalesceKey> {
        Coalesce::MergeAdjacent(match self {
            UiMsg::Snapshot(_) => UiCoalesceKey::Snapshot,
            UiMsg::Viewport { .. } => UiCoalesceKey::Viewport,
            UiMsg::Pointer { phase: PointerPhase::Move, button, .. } => {
                UiCoalesceKey::PointerMove(*button)
            }
            UiMsg::PointerHover { .. } => UiCoalesceKey::PointerHover,
            UiMsg::PopupPointerMotion { slot, .. } => UiCoalesceKey::PopupMotion(*slot),
            UiMsg::Touch { id, phase: PointerPhase::Move, .. } => UiCoalesceKey::TouchMove(*id),
            UiMsg::Scroll { .. } => UiCoalesceKey::Scroll,
            UiMsg::ScrollSync { key, .. } => UiCoalesceKey::ScrollSync(*key),
            UiMsg::ChromePresented(_) => UiCoalesceKey::ChromePresented,
            _ => return Coalesce::Barrier,
        })
    }

    fn merge(&mut self, later: Self) {
        match (self, later) {
            (
                UiMsg::Pointer { position_logical, input_ns, input_seq, .. },
                UiMsg::Pointer { position_logical: pos, input_ns: ns, input_seq: seq, .. },
            )
            | (
                UiMsg::Touch { position_logical, input_ns, input_seq, .. },
                UiMsg::Touch { position_logical: pos, input_ns: ns, input_seq: seq, .. },
            ) => {
                *position_logical = pos;
                *input_ns = (*input_ns).max(ns);
                *input_seq = (*input_seq).max(seq);
            }
            (
                UiMsg::Scroll { position_logical, delta_logical, input_ns, input_seq },
                UiMsg::Scroll {
                    position_logical: pos,
                    delta_logical: delta,
                    input_ns: ns,
                    input_seq: seq,
                },
            ) => {
                *position_logical = pos;
                delta_logical[0] += delta[0];
                delta_logical[1] += delta[1];
                *input_ns = (*input_ns).max(ns);
                *input_seq = (*input_seq).max(seq);
            }
            (
                UiMsg::PointerHover { position_logical, input_ns },
                UiMsg::PointerHover { position_logical: pos, input_ns: ns },
            ) => {
                *position_logical = pos;
                *input_ns = (*input_ns).max(ns);
            }
            (UiMsg::ChromePresented(rev), UiMsg::ChromePresented(next)) => *rev = (*rev).max(next),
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
        }
    }

    fn event(event: AppEvent<S, Q>) -> Self {
        Self::Event {
            event,
            is_snapshot: false,
        }
    }
}

pub(crate) fn spawn_ui_thread<App: CtkApp>(
    mut app: App,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_self_tx: mpsc::Sender<UiMsg<App::Snapshot, App::Action, App::Query>>,
    rx: mpsc::Receiver<UiMsg<App::Snapshot, App::Action, App::Query>>,
    comp_tx: CompSender,
    a11y_factory: AccessibilityFactory,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("ctk-ui".into())
        .spawn(move || {
            let _ = app.notify(AppEvent::WindowChrome(shared.layout.load().window_chrome()));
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
                action_sink: None,
                shell_cmd: None,
                pending_close_request: false,
                logical_size: [1100, 760],
                scale: 1.0,
                initialized: false,
                scene_seq: 0,
                active_direct_contact: None,
                last_direct_gesture: None,
                last_backdrops: ScaledStillBackdrops::default(),
                last_full_cache: false,
                last_chrome_hold: false,
                last_menu_id: None,
                last_menu_hover: None,
                last_tooltip_id: None,
                last_ime: ImeCursorState::default(),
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
    action_sink: Option<Arc<dyn ActionSink<App::Action>>>,
    shell_cmd: Option<Arc<dyn ShellHandle>>,
    pending_close_request: bool,
    logical_size: [u32; 2],
    scale: f64,
    initialized: bool,
    scene_seq: u64,
    active_direct_contact: Option<DirectContact>,
    last_direct_gesture: Option<DirectGestureState>,
    last_backdrops: ScaledStillBackdrops,
    last_full_cache: bool,
    last_chrome_hold: bool,
    last_menu_id: Option<u64>,
    last_menu_hover: Option<usize>,
    last_tooltip_id: Option<u64>,
    last_ime: ImeCursorState,
    dirty: AppDirty,
    a11y_activated: bool,
    latest_input_ns: u64,
    flow: ControlFlow<()>,
    pending_queries: Vec<App::Query>,
    pending_custom: Vec<App::Query>,
}

impl<App: CtkApp> UiLoop<App> {
    fn process(&mut self, m: UiMsg<App::Snapshot, App::Action, App::Query>) {
        let now = self.shared.now_ns();
        let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
        let dispatched = match m {
            UiMsg::BindActionSink(sink) => {
                if std::mem::take(&mut self.pending_close_request) {
                    sink.on_request_close();
                }
                self.action_sink = Some(sink);
                return;
            }
            UiMsg::BindShell(sender) => {
                self.shell_cmd = Some(sender);
                return;
            }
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
            UiMsg::Query(query) => {
                self.pending_queries.push(query);
                return;
            }
            UiMsg::Custom(query) => {
                self.pending_custom.push(query);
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
            UiMsg::ChromePresented(r) => DispatchedMsg::event(AppEvent::ChromePresented(r)),
            UiMsg::ContentMoving(m) => DispatchedMsg::event(AppEvent::ContentMoving(m)),
            UiMsg::CompositorSettled => {
                DispatchedMsg::event(AppEvent::CompositorSettled { now_ns: now })
            }
            UiMsg::DrawerFrameTick => DispatchedMsg::event(AppEvent::AnimationTick),
            UiMsg::TextureReady { key, texture_id } => {
                DispatchedMsg::event(AppEvent::TextureReady { key, texture_id })
            }
            UiMsg::Pointer { phase, button, position_logical: pos, input_ns, input_seq } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::Input {
                    input: AppInput::Pointer { phase, button, pos, viewport: vp, input_ns, now_ns: now },
                    input_ns,
                    input_seq,
                    contact: Some((DirectContact::Pointer, phase)),
                }
            }
            UiMsg::PointerSecondary { position_logical: pos, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::PointerSecondary { pos, input_ns, now_ns: now }, input_ns)
            }
            UiMsg::PointerHover { position_logical: pos, input_ns } => {
                DispatchedMsg::input(AppInput::PointerHover { pos, input_ns, now_ns: now }, input_ns)
            }
            UiMsg::PopupPointerMotion { slot, position_logical: pos } => {
                DispatchedMsg::input(AppInput::PopupMotion { slot, pos }, 0)
            }
            UiMsg::PopupPointerClick { slot, position_logical: pos, input_ns } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::input(AppInput::PopupClick { slot, pos, now_ns: now }, input_ns)
            }
            UiMsg::PopupDismissed { slot } => {
                DispatchedMsg::input(AppInput::PopupDismissed { slot }, 0)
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
            UiMsg::AccessibilityAction(request) => {
                DispatchedMsg::input(AppInput::AccessibilityAction { request, now_ns: now }, now)
            }
            UiMsg::Touch { id, phase, position_logical: pos, input_ns, input_seq } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::Input {
                    input: AppInput::Touch { id, phase, pos, viewport: vp, input_ns, now_ns: now },
                    input_ns,
                    input_seq,
                    contact: Some((DirectContact::Touch(id), phase)),
                }
            }
            UiMsg::Scroll { position_logical: pos, delta_logical: delta, input_ns, input_seq } => {
                self.latest_input_ns = self.latest_input_ns.max(input_ns);
                DispatchedMsg::Input {
                    input: AppInput::Scroll { pos, delta, input_ns, now_ns: now },
                    input_ns,
                    input_seq,
                    contact: None,
                }
            }
        };
        match dispatched {
            DispatchedMsg::Input { input, input_ns, input_seq, contact } => {
                let out = self.app.handle_input(input);
                if let Some((contact_id, phase)) = contact {
                    if phase == PointerPhase::Down && out.consumed {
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
                if is_snapshot {
                    if out.dirty.rebuild || !self.initialized {
                        self.dirty.rebuild = true;
                        self.dirty.a11y = true;
                    }
                    if out.dirty.ime {
                        self.dirty.a11y = true;
                    }
                }
                self.apply_notify_outcome(out);
            }
        }
    }

    fn apply_notify_outcome(&mut self, out: NotifyOutcome) {
        self.dirty.merge(out.dirty);
        if let Some((key, offset_y)) = out.scroll_sync {
            self.shared
                .direct_scrolls
                .lock()
                .unwrap()
                .sync_offset(self.scene_seq, key, offset_y, 0);
        }
        if let Some(hold) = out.chrome_hold
            && hold != self.last_chrome_hold
        {
            self.last_chrome_hold = hold;
            self.shared.chrome_hold.store(hold, Ordering::Release);
            if let Some(sink) = &self.action_sink {
                sink.on_chrome_changed();
            }
        }
    }

    fn dispatch_input_outcome(
        &mut self,
        out: InputOutcome<App::Action>,
        input_ns: u64,
        input_seq: u64,
    ) {
        if let Some(cmd) = out.window_command {
            match cmd {
                WindowCommand::Close => {
                    if let Some(sink) = &self.action_sink {
                        sink.on_request_close();
                    } else {
                        self.pending_close_request = true;
                    }
                }
                WindowCommand::Minimize => {
                    if let Some(shell) = &self.shell_cmd {
                        shell.send(ShellCmd::Minimize);
                    }
                }
                WindowCommand::ToggleMaximize => {
                    if let Some(shell) = &self.shell_cmd {
                        shell.send(ShellCmd::ToggleMaximize);
                    }
                }
                WindowCommand::StartMove => {
                    if let Some(shell) = &self.shell_cmd {
                        shell.send(ShellCmd::StartMove);
                    }
                }
                WindowCommand::ShowWindowMenu { position } => {
                    if let Some(shell) = &self.shell_cmd {
                        shell.send(ShellCmd::ShowWindowMenu(position));
                    }
                }
            }
        }
        if let Some((key, offset_y)) = out.scroll_update {
            self.shared
                .direct_scrolls
                .lock()
                .unwrap()
                .sync_offset(self.scene_seq, key, offset_y, input_seq);
        }
        if let Some((id, offset)) = out.compositor_override {
            let _ = self.comp_tx.send(CompMsg::LocalTransform {
                scene_seq: self.scene_seq,
                id,
                offset,
                input_ns,
                input_seq,
            });
        }
        if let Some(id) = out.clear_compositor_override {
            let scene_seq = self.scene_seq;
            let _ = self.comp_tx.send(CompMsg::ClearLocalTransform { scene_seq, id });
        }
        if let Some(key) = out.cancel_scroll_fling {
            let _ = self.comp_tx.send(CompMsg::CancelScrollFling(key));
        }
        if let Some(fling) = out.start_scroll_fling {
            let _ = self.comp_tx.send(CompMsg::StartScrollFling(fling));
        }
        if let Some(sink) = &self.action_sink {
            for action in out.actions {
                sink.send_action(action);
            }
        }
        self.dirty.merge(out.dirty);
    }
}

impl<App: CtkApp> ModelApp for UiLoop<App> {
    type Msg = UiMsg<App::Snapshot, App::Action, App::Query>;

    fn handle(&mut self, batch: Batch<Self::Msg>, _: &mut Inbox<Self::Msg>) -> ControlFlow<()> {
        for msg in batch.queued {
            self.process(msg);
        }
        self.flow
    }

    fn after_messages(&mut self) {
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
    }

    fn now_ns(&self) -> u64 {
        self.shared.now_ns()
    }

    fn period_ns(&self) -> u64 {
        0
    }

    fn demand(&mut self, _: u64, _: u64) -> Demand {
        Demand::Wait
    }

    fn render(&mut self, now_ns: u64, _: u64, _: Demand, _: &mut Inbox<Self::Msg>) {
        let mut dirty = std::mem::take(&mut self.dirty);
        let latest_input_ns = std::mem::take(&mut self.latest_input_ns);
        if dirty.rebuild {
            let vp = [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32];
            let sc = self.scale.max(0.5) as f32;
            let build_start = std::time::Instant::now();
            let built = self.app.build_scene(vp, sc, now_ns);
            let ui_build_ns = build_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            self.shared
                .hit_regions
                .store(Arc::new(built.scene.hit_regions.clone()));
            let backdrops = ScaledStillBackdrops {
                scale: sc,
                rects: built.still_backdrops,
            };
            let chrome_changed = backdrops != self.last_backdrops
                || built.need_full_cache != self.last_full_cache
                || built.need_subsurface_sync != self.last_chrome_hold;
            if chrome_changed {
                self.last_backdrops = backdrops.clone();
                self.last_full_cache = built.need_full_cache;
                self.last_chrome_hold = built.need_subsurface_sync;
                self.shared.still_backdrops.store(Arc::new(backdrops));
                self.shared
                    .backdrop_full_cache
                    .store(built.need_full_cache, Ordering::Release);
                self.shared
                    .chrome_hold
                    .store(built.need_subsurface_sync, Ordering::Release);
                if let Some(sink) = &self.action_sink {
                    sink.on_chrome_changed();
                }
            }
            if let Some(sink) = &self.action_sink {
                for extra in built.extra_requests {
                    sink.on_extra_request(extra);
                }
            }
            self.scene_seq = self.scene_seq.wrapping_add(1).max(1);
            let _ = self.comp_tx.send(CompMsg::Scene {
                scene_seq: self.scene_seq,
                scene: Arc::new(built.scene),
                motion: built.motion,
                animating_drawers: built.animating_drawers,
                input_ns: latest_input_ns,
                ui_build_ns,
            });
            self.shared
                .direct_scrolls
                .lock()
                .unwrap()
                .update(self.scene_seq, built.direct_scroll_targets);
            if !self.initialized {
                self.initialized = true;
                dirty.a11y = true;
            }
            if built.ime_active {
                dirty.ime = true;
            }
        }

        let next_direct_gesture = resolve_direct_gesture_state(
            self.scene_seq,
            &mut self.active_direct_contact,
            self.app.drag_state(),
        );
        if next_direct_gesture != self.last_direct_gesture {
            self.last_direct_gesture = next_direct_gesture.clone();
            self.shared.direct_gesture.store(Arc::new(next_direct_gesture));
        }

        if dirty.popup {
            let sc = self.scale.max(0.5) as f32;
            match self.app.active_popup(PopupSlot::Menu) {
                Some(popup) => {
                    let id_changed = self.last_menu_id != Some(popup.id);
                    let hover_changed = self.last_menu_hover != popup.hovered_item;
                    if id_changed {
                        if let Some(tx) = &self.shell_cmd {
                            tx.send(ShellCmd::OpenPopup(PopupOpenSpec {
                                slot: PopupSlot::Menu,
                                generation: popup.id,
                                anchor_rect: popup.anchor_rect,
                                logical_size: popup.logical_size,
                                grab: popup.grab,
                                opened_input_ns: popup.opened_input_ns,
                            }));
                        }
                        self.last_menu_id = Some(popup.id);
                        self.last_menu_hover = popup.hovered_item;
                    }
                    if id_changed || hover_changed {
                        if let Some(scene) = self.app.build_popup_scene(PopupSlot::Menu, sc) {
                            let _ = self.comp_tx.send(CompMsg::PopupScene {
                                slot: PopupSlot::Menu,
                                generation: popup.id,
                                scene: Arc::new(scene),
                                opened_input_ns: popup.opened_input_ns,
                            });
                        }
                        self.last_menu_hover = popup.hovered_item;
                    }
                }
                None => {
                    if self.last_menu_id.take().is_some() {
                        self.last_menu_hover = None;
                        if let Some(tx) = &self.shell_cmd {
                            tx.send(ShellCmd::ClosePopup(PopupSlot::Menu));
                        }
                    }
                }
            }
            match self.app.active_popup(PopupSlot::Tooltip) {
                Some(tip) => {
                    if self.last_tooltip_id != Some(tip.id) {
                        if let Some(tx) = &self.shell_cmd {
                            tx.send(ShellCmd::OpenPopup(PopupOpenSpec {
                                slot: PopupSlot::Tooltip,
                                generation: tip.id,
                                anchor_rect: tip.anchor_rect,
                                logical_size: tip.logical_size,
                                grab: false,
                                opened_input_ns: tip.opened_input_ns,
                            }));
                        }
                        if let Some(scene) = self.app.build_popup_scene(PopupSlot::Tooltip, sc) {
                            let _ = self.comp_tx.send(CompMsg::PopupScene {
                                slot: PopupSlot::Tooltip,
                                generation: tip.id,
                                scene: Arc::new(scene),
                                opened_input_ns: tip.opened_input_ns,
                            });
                        }
                        self.last_tooltip_id = Some(tip.id);
                    }
                }
                None => {
                    if self.last_tooltip_id.take().is_some()
                        && let Some(tx) = &self.shell_cmd
                    {
                        tx.send(ShellCmd::ClosePopup(PopupSlot::Tooltip));
                    }
                }
            }
        }

        if dirty.ime {
            let next_ime = self.app.ime_state();
            if next_ime != self.last_ime {
                self.last_ime = next_ime.clone();
                if let Some(tx) = &self.shell_cmd {
                    tx.send(ShellCmd::SetImeState(next_ime));
                }
            }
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
        NextWake::after(0)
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

    const TEST_ROOT_NODE_ID: accesskit::NodeId = accesskit::NodeId(1);

    fn describe(msg: &UiMsg<u32, (), ()>) -> String {
        match msg {
            UiMsg::Snapshot(snapshot) => format!("snapshot {snapshot}"),
            UiMsg::Viewport { logical_size, scale } => format!("viewport {logical_size:?} {scale}"),
            UiMsg::Pointer { phase, button, position_logical, input_ns, input_seq } => {
                format!("pointer {phase:?} {button:?} {position_logical:?} {input_ns} {input_seq}")
            }
            UiMsg::PointerHover { position_logical, input_ns } => {
                format!("hover {position_logical:?} {input_ns}")
            }
            UiMsg::PopupPointerMotion { slot, position_logical } => {
                format!("popup {slot:?} {position_logical:?}")
            }
            UiMsg::Touch { id, phase, position_logical, input_ns, input_seq } => {
                format!("touch {id} {phase:?} {position_logical:?} {input_ns} {input_seq}")
            }
            UiMsg::Scroll { position_logical, delta_logical, input_ns, input_seq } => {
                format!("scroll {position_logical:?} {delta_logical:?} {input_ns} {input_seq}")
            }
            UiMsg::ScrollSync { key, offset_y } => format!("sync {} {offset_y}", key.0),
            UiMsg::ChromePresented(revision) => format!("presented {revision}"),
            UiMsg::CompositorSettled => "settled".into(),
            _ => "other".into(),
        }
    }

    #[test]
    fn ui_coalescing_merges_only_adjacent_messages_with_the_same_key() {
        let pointer = |phase, button, x, ns| UiMsg::Pointer {
            phase,
            button,
            position_logical: [x, 0.0],
            input_ns: ns,
            input_seq: ns,
        };
        let touch_move = |id, x, ns| UiMsg::Touch {
            id,
            phase: PointerPhase::Move,
            position_logical: [x, 0.0],
            input_ns: ns,
            input_seq: ns,
        };
        let scroll = |dy, ns| UiMsg::Scroll {
            position_logical: [5.0, 6.0],
            delta_logical: [0.0, dy],
            input_ns: ns,
            input_seq: ns,
        };
        let out: Vec<String> = model::coalesce(vec![
            pointer(PointerPhase::Down, MouseButton::Primary, 1.0, 1),
            pointer(PointerPhase::Move, MouseButton::Primary, 2.0, 3),
            pointer(PointerPhase::Move, MouseButton::Primary, 3.0, 2),
            pointer(PointerPhase::Move, MouseButton::Secondary, 4.0, 4),
            pointer(PointerPhase::Up, MouseButton::Primary, 4.0, 5),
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
            UiMsg::PointerHover { position_logical: Some([1.0, 1.0]), input_ns: 20 },
            UiMsg::PointerHover { position_logical: None, input_ns: 19 },
            UiMsg::PopupPointerMotion { slot: PopupSlot::Menu, position_logical: [1.0, 1.0] },
            UiMsg::PopupPointerMotion { slot: PopupSlot::Tooltip, position_logical: [2.0, 2.0] },
            UiMsg::ScrollSync { key: ScrollAreaKey(1), offset_y: 1.0 },
            UiMsg::ScrollSync { key: ScrollAreaKey(1), offset_y: 2.0 },
            UiMsg::ScrollSync { key: ScrollAreaKey(2), offset_y: 3.0 },
            UiMsg::ChromePresented(5),
            UiMsg::ChromePresented(3),
            UiMsg::CompositorSettled,
            UiMsg::ChromePresented(4),
        ])
        .iter()
        .map(describe)
        .collect();
        assert_eq!(
            out,
            [
                "pointer Down Primary [1.0, 0.0] 1 1",
                "pointer Move Primary [3.0, 0.0] 3 3",
                "pointer Move Secondary [4.0, 0.0] 4 4",
                "pointer Up Primary [4.0, 0.0] 5 5",
                "scroll [5.0, 6.0] [0.0, 30.0] 7 7",
                "snapshot 2",
                "viewport [10, 20] 2",
                "snapshot 3",
                "touch 1 Move [1.0, 0.0] 10 10",
                "touch 2 Move [2.0, 0.0] 11 11",
                "touch 1 Move [4.0, 0.0] 12 12",
                "hover None 20",
                "popup Menu [1.0, 1.0]",
                "popup Tooltip [2.0, 2.0]",
                "sync 1 2",
                "sync 2 3",
                "presented 5",
                "settled",
                "presented 4",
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
        chrome_changes: std::sync::atomic::AtomicUsize,
    }

    impl ActionSink<&'static str> for RecordingSink {
        fn send_action(&self, action: &'static str) {
            self.actions.lock().unwrap().push(action);
        }
        fn on_chrome_changed(&self) {
            self.chrome_changes.fetch_add(1, Ordering::AcqRel);
        }
        fn on_extra_request(&self, _payload: Box<dyn std::any::Any + Send>) {}
        fn on_request_close(&self) {}
    }

    #[derive(Default)]
    struct RecordingShell {
        cmds: std::sync::Mutex<Vec<&'static str>>,
    }

    impl ShellHandle for RecordingShell {
        fn send(&self, cmd: ShellCmd) {
            let tag = match cmd {
                ShellCmd::Minimize => "minimize",
                ShellCmd::OpenPopup(s) if s.slot == PopupSlot::Menu => "open_menu",
                ShellCmd::ClosePopup(PopupSlot::Menu) => "close_menu",
                ShellCmd::SetImeState(_) => "ime",
                _ => "other",
            };
            self.cmds.lock().unwrap().push(tag);
        }
        fn stop(&self) {}
    }

    enum ToyQuery {
        Ping,
        BoxRect(mpsc::Sender<Option<[f32; 4]>>),
    }

    struct ToyApp {
        inputs: Arc<std::sync::Mutex<Vec<&'static str>>>,
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        scroll_tx: TransformId,
        drag: DragState,
        popup_open: bool,
        popup_hover: Option<usize>,
        ime_enabled: bool,
        scroll_offset: f32,
        animating_drawers: bool,
        content_moving: bool,
    }

    impl ToyApp {
        fn new(scroll_tx: TransformId) -> Self {
            Self {
                inputs: Default::default(),
                events: Default::default(),
                scroll_tx,
                drag: DragState::Idle,
                popup_open: false,
                popup_hover: None,
                ime_enabled: false,
                scroll_offset: 0.0,
                animating_drawers: false,
                content_moving: false,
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
                            actions: vec!["pointer_down"],
                            compositor_override: Some((self.scroll_tx, [3.0, 4.0])),
                            window_command: Some(WindowCommand::Minimize),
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
                            clear_compositor_override: Some(self.scroll_tx),
                            ..Default::default()
                        },
                    )
                }
                AppInput::PointerSecondary { .. } => {
                    self.popup_open = true;
                    ("secondary", AppDirty { popup: true, ..Default::default() }.into())
                }
                AppInput::PointerHover { .. } => ("hover", InputOutcome::default()),
                AppInput::Touch { .. } => ("touch", InputOutcome::default()),
                AppInput::Scroll { delta, .. } => {
                    self.scroll_offset = (self.scroll_offset + delta[1]).clamp(0.0, 80.0);
                    (
                        "scroll",
                        InputOutcome {
                            scroll_update: Some((ScrollAreaKey(5), self.scroll_offset)),
                            ..Default::default()
                        },
                    )
                }
                AppInput::Key { .. } => (
                    "key",
                    InputOutcome { actions: vec!["key"], ..Default::default() },
                ),
                AppInput::Ime { .. } => {
                    self.ime_enabled = true;
                    ("ime", AppDirty { ime: true, ..Default::default() }.into())
                }
                AppInput::PopupMotion { .. } => {
                    self.popup_hover = Some(1);
                    ("popup_motion", AppDirty { popup: true, ..Default::default() }.into())
                }
                AppInput::PopupClick { .. } => (
                    "popup_click",
                    InputOutcome { actions: vec!["popup_click"], ..Default::default() },
                ),
                AppInput::PopupDismissed { .. } => {
                    self.popup_open = false;
                    (
                        "popup_dismissed",
                        AppDirty { popup: true, a11y: true, ..Default::default() }.into(),
                    )
                }
                AppInput::WindowFocus(_) => ("window_focus", InputOutcome::default()),
                AppInput::AccessibilityAction { .. } => (
                    "a11y_action",
                    InputOutcome { actions: vec!["a11y"], ..Default::default() },
                ),
            };
            self.inputs.lock().unwrap().push(tag);
            out
        }

        fn notify(&mut self, event: AppEvent<u32, ToyQuery>) -> NotifyOutcome {
            let (tag, out) = match event {
                AppEvent::Snapshot { .. } => {
                    self.animating_drawers = true;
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
                            ..Default::default()
                        },
                    )
                }
                AppEvent::ChromePresented(_) => ("chrome_presented", NotifyOutcome::rebuild(true)),
                AppEvent::ContentMoving(moving) => {
                    self.content_moving = moving;
                    (
                        "content_moving",
                        NotifyOutcome { chrome_hold: Some(moving), ..Default::default() },
                    )
                }
                AppEvent::CompositorSettled { .. } => {
                    ("compositor_settled", NotifyOutcome::rebuild(true))
                }
                AppEvent::AnimationTick => {
                    ("animation_tick", NotifyOutcome::rebuild(self.animating_drawers))
                }
                AppEvent::Custom { query: ToyQuery::Ping, .. } => {
                    ("custom", NotifyOutcome::rebuild(true))
                }
                AppEvent::Custom { query: ToyQuery::BoxRect(reply), .. } => {
                    let _ = reply.send(Some([1.0, 2.0, 3.0, 4.0]));
                    return NotifyOutcome::default();
                }
            };
            self.events.lock().unwrap().push(tag);
            out
        }

        fn build_scene(&mut self, vp: [f32; 2], scale: f32, _now_ns: u64) -> BuiltAppScene {
            BuiltAppScene {
                scene: SceneTransaction::empty(Size::new(vp[0], vp[1]), scale),
                still_backdrops: Vec::new(),
                need_full_cache: false,
                need_subsurface_sync: self.content_moving,
                motion: CompositorMotionState::new(),
                extra_requests: Vec::new(),
                direct_scroll_targets: vec![DirectScrollTarget {
                    key: ScrollAreaKey(5),
                    transform_id: self.scroll_tx,
                    viewport_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
                    offset_y: self.scroll_offset,
                    max_scroll_y: 80.0,
                }],
                animating_drawers: self.animating_drawers,
                ime_active: self.ime_enabled,
            }
        }

        fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate {
            make_tree(1.0)
        }

        fn active_popup(&self, slot: PopupSlot) -> Option<AppPopupDescriptor> {
            (slot == PopupSlot::Menu && self.popup_open).then_some(AppPopupDescriptor {
                id: 1,
                anchor_rect: Rect::new(0.0, 0.0, 40.0, 20.0),
                logical_size: [100, 80],
                grab: true,
                opened_input_ns: 10,
                hovered_item: self.popup_hover,
            })
        }

        fn build_popup_scene(&mut self, slot: PopupSlot, scale: f32) -> Option<SceneTransaction> {
            (slot == PopupSlot::Menu && self.popup_open)
                .then(|| SceneTransaction::empty(Size::new(100.0, 80.0), scale))
        }

        fn ime_state(&mut self) -> ImeCursorState {
            ImeCursorState { enabled: self.ime_enabled, ..Default::default() }
        }

        fn drag_state(&self) -> DragState {
            self.drag.clone()
        }
    }

    fn sync_ui_barrier(tx: &mpsc::Sender<UiMsg<u32, &'static str, ToyQuery>>) -> Option<[f32; 4]> {
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(UiMsg::Query(ToyQuery::BoxRect(reply_tx))).unwrap();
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
        );

        ui_tx.send(UiMsg::BindActionSink(sink.clone())).unwrap();
        ui_tx.send(UiMsg::BindShell(shell.clone())).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        assert_eq!(sync_ui_barrier(&ui_tx), Some([1.0, 2.0, 3.0, 4.0]));

        ui_tx.send(UiMsg::Pointer {
            phase: PointerPhase::Down,
            button: MouseButton::Primary,
            position_logical: [10.0, 20.0],
            input_ns: 100,
            input_seq: 1,
        }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(shared.direct_gesture.load().is_some());

        ui_tx.send(UiMsg::Pointer {
            phase: PointerPhase::Up,
            button: MouseButton::Primary,
            position_logical: [10.0, 20.0],
            input_ns: 110,
            input_seq: 2,
        }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert!(shared.direct_gesture.load().is_none());

        for msg in [
            UiMsg::PointerSecondary { position_logical: [12.0, 14.0], input_ns: 120 },
            UiMsg::PopupPointerMotion { slot: PopupSlot::Menu, position_logical: [20.0, 30.0] },
        ] {
            ui_tx.send(msg).unwrap();
            let _ = sync_ui_barrier(&ui_tx);
        }
        for msg in [
            UiMsg::PopupPointerClick { slot: PopupSlot::Menu, position_logical: [20.0, 30.0], input_ns: 130 },
            UiMsg::PopupDismissed { slot: PopupSlot::Menu },
            UiMsg::PointerHover { position_logical: Some([5.0, 6.0]), input_ns: 140 },
            UiMsg::Touch { id: 7, phase: PointerPhase::Down, position_logical: [15.0, 25.0], input_ns: 150, input_seq: 3 },
            UiMsg::Scroll { position_logical: [15.0, 25.0], delta_logical: [0.0, 24.0], input_ns: 160, input_seq: 4 },
            UiMsg::Key { key: KeyPress { keysym: b'a' as u32, utf8: "a".into(), modifiers: ctk::KeyModifiers::default() }, input_ns: 170 },
            UiMsg::Ime { ime: ImeEvent { commit: Some("x".into()), ..Default::default() }, input_ns: 180 },
            UiMsg::WindowFocus(false),
            UiMsg::AccessibilityAction(accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: TEST_ROOT_NODE_ID,
                data: None,
            }),
            UiMsg::WindowChrome(WindowChromeState::default()),
            UiMsg::TextureReady { key: TextureKey { namespace: 1, id: 2, sub_id: 0, revision: 1 }, texture_id: 99 },
            UiMsg::ScrollSync { key: ScrollAreaKey(5), offset_y: 999.0 },
            UiMsg::ChromePresented(3),
            UiMsg::ContentMoving(true),
            UiMsg::CompositorSettled,
            UiMsg::DrawerFrameTick,
            UiMsg::Custom(ToyQuery::Ping),
        ] {
            ui_tx.send(msg).unwrap();
        }
        let _ = sync_ui_barrier(&ui_tx);

        assert!(shared.chrome_hold.load(Ordering::Acquire));
        assert!(sink.chrome_changes.load(Ordering::Acquire) >= 1);
        let scroll_targets = shared.direct_scrolls.lock().unwrap().targets.clone();
        assert_eq!(scroll_targets.len(), 1);
        assert!((scroll_targets[0].offset_y - 80.0).abs() < 1e-4);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join().unwrap();

        let recorded_inputs = inputs.lock().unwrap().clone();
        for tag in [
            "pointer", "secondary", "popup_motion", "popup_click", "popup_dismissed", "hover",
            "touch", "scroll", "key", "ime", "window_focus", "a11y_action",
        ] {
            assert!(recorded_inputs.contains(&tag), "missing {tag} in {recorded_inputs:?}");
        }
        let recorded_events = events.lock().unwrap().clone();
        for tag in [
            "window_chrome", "snapshot", "texture_ready", "scroll_sync", "chrome_presented",
            "content_moving", "compositor_settled", "animation_tick", "custom",
        ] {
            assert!(recorded_events.contains(&tag), "missing {tag} in {recorded_events:?}");
        }
        assert_eq!(*sink.actions.lock().unwrap(), vec!["pointer_down", "popup_click", "key", "a11y"]);
        let cmds = shell.cmds.lock().unwrap().clone();
        for cmd in ["minimize", "open_menu", "close_menu", "ime"] {
            assert!(cmds.contains(&cmd), "missing {cmd} in {cmds:?}");
        }
        let comp_msgs: Vec<CompMsg> = comp_rx.try_iter().collect();
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::Scene { animating_drawers: true, .. })));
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
            UiMsg::BindActionSink(sink.clone()),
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
        )
        .join()
        .unwrap();

        assert_eq!(*sink.actions.lock().unwrap(), vec!["key", "key"]);
        assert_eq!(*events.lock().unwrap(), vec!["window_chrome", "snapshot"]);
        assert_eq!(comp_rx.try_iter().count(), 0);
    }
}
