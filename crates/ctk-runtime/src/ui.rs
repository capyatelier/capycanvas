use crate::platform::{AccessibilityFactory, AccessibilityPlatform, ShellHandle};
use crate::state::{
    ActionSink, CompMsg, CompSender, DirectContact, DirectGestureState, PopupOpenSpec, PopupSlot,
    ScaledStillBackdrops, SharedState, ShellCmd, TextureKey, UiMsg,
};
use ctk::{
    CompositorMotionState, DirectGestureBinding, DirectScrollTarget, ImeCursorState, ImeEvent,
    KeyPress, MouseButton, NavigatorOverviewSpec, PointerPhase, ScrollFlingAnim, ScrollKey,
    StillBackdropRect, WindowChromeState, WindowCommand,
};
use ctk_render::UiRenderer;
use ctk_scene::{Rect, SceneTransaction, Size, TransformId};
use std::collections::HashMap;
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
    pub fn merge(&mut self, other: Self) {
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
    pub navigator_overviews: Vec<NavigatorOverviewSpec>,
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
    pub scroll_update: Option<(ScrollKey, f32)>,
    pub start_scroll_fling: Option<ScrollFlingAnim>,
    pub cancel_scroll_fling: Option<ScrollKey>,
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
        key: ScrollKey,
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
    pub scroll_sync: Option<(ScrollKey, f32)>,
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

    fn query_target(&self, _name: &str) -> Option<[f32; 4]> {
        None
    }
}

#[derive(Default)]
pub struct AccessibilityDeltaTracker {
    initialized: bool,
    last_nodes: HashMap<accesskit::NodeId, accesskit::Node>,
    last_tree: Option<accesskit::TreeInfo>,
    last_tree_id: Option<accesskit::TreeId>,
    last_focus: Option<accesskit::NodeId>,
}

impl AccessibilityDeltaTracker {
    pub fn reset(&mut self) {
        self.initialized = false;
        self.last_nodes.clear();
        self.last_tree = None;
        self.last_tree_id = None;
        self.last_focus = None;
    }

    pub fn diff(&mut self, full: accesskit::TreeUpdate) -> Option<accesskit::TreeUpdate> {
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

pub fn coalesce_ui_batch<S: Send + Sync + 'static, A: Send + 'static, Q: Send + 'static>(
    batch: Vec<UiMsg<S, A, Q>>,
) -> Vec<UiMsg<S, A, Q>> {
    if batch.len() <= 1 {
        return batch;
    }
    let mut out: Vec<UiMsg<S, A, Q>> = Vec::with_capacity(batch.len());
    for msg in batch {
        match (out.last_mut(), msg) {
            (Some(UiMsg::Snapshot(prev)), UiMsg::Snapshot(next)) => {
                *prev = next;
            }
            (
                Some(UiMsg::Viewport {
                    logical_size: prev_sz,
                    scale: prev_sc,
                }),
                UiMsg::Viewport {
                    logical_size,
                    scale,
                },
            ) => {
                *prev_sz = logical_size;
                *prev_sc = scale;
            }
            (
                Some(UiMsg::Pointer {
                    phase: PointerPhase::Move,
                    button: prev_btn,
                    position_logical: prev_pos,
                    input_ns: prev_ns,
                    input_seq: prev_seq,
                }),
                UiMsg::Pointer {
                    phase: PointerPhase::Move,
                    button,
                    position_logical,
                    input_ns,
                    input_seq,
                },
            ) if *prev_btn == button => {
                *prev_pos = position_logical;
                *prev_ns = (*prev_ns).max(input_ns);
                *prev_seq = (*prev_seq).max(input_seq);
            }
            (
                Some(UiMsg::PointerHover {
                    position_logical: prev_pos,
                    input_ns: prev_ns,
                }),
                UiMsg::PointerHover {
                    position_logical,
                    input_ns,
                },
            ) => {
                *prev_pos = position_logical;
                *prev_ns = (*prev_ns).max(input_ns);
            }
            (
                Some(UiMsg::PopupPointerMotion {
                    slot: prev_slot,
                    position_logical: prev_pos,
                }),
                UiMsg::PopupPointerMotion {
                    slot,
                    position_logical,
                },
            ) if *prev_slot == slot => {
                *prev_pos = position_logical;
            }
            (
                Some(UiMsg::Touch {
                    id: prev_id,
                    phase: PointerPhase::Move,
                    position_logical: prev_pos,
                    input_ns: prev_ns,
                    input_seq: prev_seq,
                }),
                UiMsg::Touch {
                    id,
                    phase: PointerPhase::Move,
                    position_logical,
                    input_ns,
                    input_seq,
                },
            ) if *prev_id == id => {
                *prev_pos = position_logical;
                *prev_ns = (*prev_ns).max(input_ns);
                *prev_seq = (*prev_seq).max(input_seq);
            }
            (
                Some(UiMsg::Scroll {
                    position_logical: prev_pos,
                    delta_logical: prev_delta,
                    input_ns: prev_ns,
                    input_seq: prev_seq,
                }),
                UiMsg::Scroll {
                    position_logical,
                    delta_logical,
                    input_ns,
                    input_seq,
                },
            ) => {
                *prev_pos = position_logical;
                prev_delta[0] += delta_logical[0];
                prev_delta[1] += delta_logical[1];
                *prev_ns = (*prev_ns).max(input_ns);
                *prev_seq = (*prev_seq).max(input_seq);
            }
            (
                Some(UiMsg::ScrollSync {
                    key: prev_key,
                    offset_y: prev_off,
                }),
                UiMsg::ScrollSync { key, offset_y },
            ) if *prev_key == key => {
                *prev_off = offset_y;
            }
            (Some(UiMsg::ChromePresented(prev_rev)), UiMsg::ChromePresented(rev)) => {
                *prev_rev = (*prev_rev).max(rev);
            }
            (_, next) => out.push(next),
        }
    }
    out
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

pub fn spawn_ui_thread<App: CtkApp>(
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
            let mut action_sink: Option<Arc<dyn ActionSink<App::Action>>> = None;
            let mut shell_cmd: Option<Arc<dyn ShellHandle>> = None;
            let mut pending_close_request = false;
            let mut logical_size = [1100u32, 760u32];
            let mut scale = 1.0f64;
            let mut initialized = false;
            let mut scene_seq = 0u64;
            let mut active_direct_contact: Option<DirectContact> = None;
            let mut last_direct_gesture: Option<DirectGestureState> = None;
            let mut last_backdrops = ScaledStillBackdrops::default();
            let mut last_overviews: Vec<NavigatorOverviewSpec> = Vec::new();
            let mut last_full_cache = false;
            let mut last_chrome_hold = false;
            let mut last_menu_id: Option<u64> = None;
            let mut last_menu_hover: Option<usize> = None;
            let mut last_tooltip_id: Option<u64> = None;
            let mut last_ime = ImeCursorState::default();
            let mut a11y_tracker = AccessibilityDeltaTracker::default();
            let a11y_action_tx = ui_self_tx.clone();
            let a11y_activate_tx = ui_self_tx;
            let mut a11y = a11y_factory(
                app.initial_accessibility_tree(),
                Box::new(move |req| {
                    let _ = a11y_action_tx.send(UiMsg::AccessibilityAction(req));
                }),
                Box::new(move || {
                    let _ = a11y_activate_tx.send(UiMsg::AccessibilityActivated);
                }),
            );

            while let Ok(msg) = rx.recv() {
                let mut dirty = AppDirty::default();
                let mut a11y_activated = false;
                let mut latest_input_ns = 0u64;
                let mut shutdown = false;
                let mut pending_queries: Vec<(String, mpsc::Sender<Option<[f32; 4]>>)> = Vec::new();
                let mut pending_custom: Vec<App::Query> = Vec::new();

                let mut process = |m: UiMsg<App::Snapshot, App::Action, App::Query>| {
                    let now = shared.now_ns();
                    let vp = [logical_size[0].max(1) as f32, logical_size[1].max(1) as f32];
                    let dispatched = match m {
                        UiMsg::BindActionSink(sink) => {
                            if std::mem::take(&mut pending_close_request) {
                                sink.on_request_close();
                            }
                            action_sink = Some(sink);
                            return;
                        }
                        UiMsg::BindShell(sender) => {
                            shell_cmd = Some(sender);
                            return;
                        }
                        UiMsg::Viewport {
                            logical_size: sz,
                            scale: sc,
                        } => {
                            if sz != logical_size || (sc - scale).abs() > 1e-4 || !initialized {
                                logical_size = sz;
                                scale = sc;
                                dirty.rebuild = true;
                                dirty.a11y = true;
                                a11y.set_root_bounds(f64::from(sz[0]), f64::from(sz[1]));
                            }
                            return;
                        }
                        UiMsg::AccessibilityActivated => {
                            a11y_activated = true;
                            dirty.a11y = true;
                            return;
                        }
                        UiMsg::QueryTarget(name, reply) => {
                            pending_queries.push((name, reply));
                            return;
                        }
                        UiMsg::Custom(query) => {
                            pending_custom.push(query);
                            return;
                        }
                        UiMsg::Shutdown => {
                            shutdown = true;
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
                        UiMsg::ChromePresented(r) => {
                            DispatchedMsg::event(AppEvent::ChromePresented(r))
                        }
                        UiMsg::ContentMoving(m) => DispatchedMsg::event(AppEvent::ContentMoving(m)),
                        UiMsg::CompositorSettled => {
                            DispatchedMsg::event(AppEvent::CompositorSettled { now_ns: now })
                        }
                        UiMsg::DrawerFrameTick => DispatchedMsg::event(AppEvent::AnimationTick),
                        UiMsg::TextureReady { key, texture_id } => {
                            DispatchedMsg::event(AppEvent::TextureReady { key, texture_id })
                        }
                        UiMsg::Pointer { phase, button, position_logical: pos, input_ns, input_seq } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            DispatchedMsg::Input {
                                input: AppInput::Pointer { phase, button, pos, viewport: vp, input_ns, now_ns: now },
                                input_ns,
                                input_seq,
                                contact: Some((DirectContact::Pointer, phase)),
                            }
                        }
                        UiMsg::PointerSecondary { position_logical: pos, input_ns } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            DispatchedMsg::input(AppInput::PointerSecondary { pos, input_ns, now_ns: now }, input_ns)
                        }
                        UiMsg::PointerHover { position_logical: pos, input_ns } => {
                            DispatchedMsg::input(AppInput::PointerHover { pos, input_ns, now_ns: now }, input_ns)
                        }
                        UiMsg::PopupPointerMotion { slot, position_logical: pos } => {
                            DispatchedMsg::input(AppInput::PopupMotion { slot, pos }, 0)
                        }
                        UiMsg::PopupPointerClick { slot, position_logical: pos, input_ns } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            DispatchedMsg::input(AppInput::PopupClick { slot, pos, now_ns: now }, input_ns)
                        }
                        UiMsg::PopupDismissed { slot } => {
                            DispatchedMsg::input(AppInput::PopupDismissed { slot }, 0)
                        }
                        UiMsg::Key { key, input_ns } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            DispatchedMsg::input(AppInput::Key { key, input_ns, now_ns: now }, input_ns)
                        }
                        UiMsg::Ime { ime, input_ns } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            DispatchedMsg::input(AppInput::Ime { ime, input_ns, now_ns: now }, input_ns)
                        }
                        UiMsg::WindowFocus(focused) => {
                            a11y.set_focused(focused);
                            DispatchedMsg::input(AppInput::WindowFocus(focused), 0)
                        }
                        UiMsg::AccessibilityAction(request) => {
                            DispatchedMsg::input(AppInput::AccessibilityAction { request, now_ns: now }, now)
                        }
                        UiMsg::Touch { id, phase, position_logical: pos, input_ns, input_seq } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            DispatchedMsg::Input {
                                input: AppInput::Touch { id, phase, pos, viewport: vp, input_ns, now_ns: now },
                                input_ns,
                                input_seq,
                                contact: Some((DirectContact::Touch(id), phase)),
                            }
                        }
                        UiMsg::Scroll { position_logical: pos, delta_logical: delta, input_ns, input_seq } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            DispatchedMsg::Input {
                                input: AppInput::Scroll { pos, delta, input_ns, now_ns: now },
                                input_ns,
                                input_seq,
                                contact: None,
                            }
                        }
                    };
                    match dispatched {
                        DispatchedMsg::Input {
                            input,
                            input_ns,
                            input_seq,
                            contact,
                        } => {
                            let out = app.handle_input(input);
                            if let Some((contact_id, phase)) = contact {
                                if phase == PointerPhase::Down && out.consumed {
                                    active_direct_contact = Some(contact_id);
                                } else if matches!(
                                    phase,
                                    PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave
                                ) && active_direct_contact == Some(contact_id)
                                {
                                    active_direct_contact = None;
                                }
                            }
                            dispatch_input_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                input_seq,
                                &mut dirty,
                                &mut pending_close_request,
                            );
                        }
                        DispatchedMsg::Event { event, is_snapshot } => {
                            let out = app.notify(event);
                            if is_snapshot {
                                if out.dirty.rebuild || !initialized {
                                    dirty.rebuild = true;
                                    dirty.a11y = true;
                                }
                                if out.dirty.ime {
                                    dirty.a11y = true;
                                }
                            }
                            apply_notify_outcome(
                                &shared,
                                action_sink.as_ref(),
                                scene_seq,
                                out,
                                &mut dirty,
                                &mut last_chrome_hold,
                            );
                        }
                    }
                };

                let mut batch = vec![msg];
                while let Ok(next) = rx.try_recv() {
                    batch.push(next);
                }
                for item in coalesce_ui_batch(batch) {
                    process(item);
                }
                if shutdown {
                    break;
                }

                for query in pending_custom {
                    let vp = [logical_size[0].max(1) as f32, logical_size[1].max(1) as f32];
                    let sc = scale.max(0.5) as f32;
                    let out = app.notify(AppEvent::Custom {
                        query,
                        viewport: vp,
                        scale: sc,
                        now_ns: shared.now_ns(),
                    });
                    apply_notify_outcome(
                        &shared,
                        action_sink.as_ref(),
                        scene_seq,
                        out,
                        &mut dirty,
                        &mut last_chrome_hold,
                    );
                }

                if dirty.rebuild {
                    let now = shared.now_ns();
                    let vp = [logical_size[0].max(1) as f32, logical_size[1].max(1) as f32];
                    let sc = scale.max(0.5) as f32;
                    let build_start = std::time::Instant::now();
                    let built = app.build_scene(vp, sc, now);
                    let ui_build_ns =
                        build_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                    shared
                        .hit_regions
                        .store(Arc::new(built.scene.hit_regions.clone()));
                    let backdrops = ScaledStillBackdrops {
                        scale: sc,
                        rects: built.still_backdrops,
                    };
                    let chrome_changed = backdrops != last_backdrops
                        || built.navigator_overviews != last_overviews
                        || built.need_full_cache != last_full_cache
                        || built.need_subsurface_sync != last_chrome_hold;
                    if chrome_changed {
                        last_backdrops = backdrops.clone();
                        last_overviews = built.navigator_overviews.clone();
                        last_full_cache = built.need_full_cache;
                        last_chrome_hold = built.need_subsurface_sync;
                        shared.still_backdrops.store(Arc::new(backdrops));
                        shared.overviews.store(Arc::new(built.navigator_overviews));
                        shared
                            .backdrop_full_cache
                            .store(built.need_full_cache, Ordering::Release);
                        shared
                            .chrome_hold
                            .store(built.need_subsurface_sync, Ordering::Release);
                        if let Some(sink) = &action_sink {
                            sink.on_chrome_changed();
                        }
                    }
                    if let Some(sink) = &action_sink {
                        for extra in built.extra_requests {
                            sink.on_extra_request(extra);
                        }
                    }
                    scene_seq = scene_seq.wrapping_add(1).max(1);
                    let _ = comp_tx.send(CompMsg::Scene {
                        scene_seq,
                        scene: Arc::new(built.scene),
                        motion: built.motion,
                        animating_drawers: built.animating_drawers,
                        input_ns: latest_input_ns,
                        ui_build_ns,
                    });
                    shared
                        .direct_scrolls
                        .lock()
                        .unwrap()
                        .update(scene_seq, built.direct_scroll_targets);
                    if !initialized {
                        initialized = true;
                        dirty.a11y = true;
                    }
                    if built.ime_active {
                        dirty.ime = true;
                    }
                }

                let next_direct_gesture = resolve_direct_gesture_state(
                    scene_seq,
                    &mut active_direct_contact,
                    app.drag_state(),
                );
                if next_direct_gesture != last_direct_gesture {
                    last_direct_gesture = next_direct_gesture.clone();
                    shared.direct_gesture.store(Arc::new(next_direct_gesture));
                }

                if dirty.popup {
                    let sc = scale.max(0.5) as f32;
                    match app.active_popup(PopupSlot::Menu) {
                        Some(popup) => {
                            let id_changed = last_menu_id != Some(popup.id);
                            let hover_changed = last_menu_hover != popup.hovered_item;
                            if id_changed {
                                if let Some(tx) = &shell_cmd {
                                    tx.send(ShellCmd::OpenPopup(PopupOpenSpec {
                                        slot: PopupSlot::Menu,
                                        generation: popup.id,
                                        anchor_rect: popup.anchor_rect,
                                        logical_size: popup.logical_size,
                                        grab: popup.grab,
                                        opened_input_ns: popup.opened_input_ns,
                                    }));
                                }
                                last_menu_id = Some(popup.id);
                                last_menu_hover = popup.hovered_item;
                            }
                            if id_changed || hover_changed {
                                if let Some(scene) = app.build_popup_scene(PopupSlot::Menu, sc) {
                                    let _ = comp_tx.send(CompMsg::PopupScene {
                                        slot: PopupSlot::Menu,
                                        generation: popup.id,
                                        scene: Arc::new(scene),
                                        opened_input_ns: popup.opened_input_ns,
                                    });
                                }
                                last_menu_hover = popup.hovered_item;
                            }
                        }
                        None => {
                            if last_menu_id.take().is_some() {
                                last_menu_hover = None;
                                if let Some(tx) = &shell_cmd {
                                    tx.send(ShellCmd::ClosePopup(PopupSlot::Menu));
                                }
                            }
                        }
                    }
                    match app.active_popup(PopupSlot::Tooltip) {
                        Some(tip) => {
                            if last_tooltip_id != Some(tip.id) {
                                if let Some(tx) = &shell_cmd {
                                    tx.send(ShellCmd::OpenPopup(PopupOpenSpec {
                                        slot: PopupSlot::Tooltip,
                                        generation: tip.id,
                                        anchor_rect: tip.anchor_rect,
                                        logical_size: tip.logical_size,
                                        grab: false,
                                        opened_input_ns: tip.opened_input_ns,
                                    }));
                                }
                                if let Some(scene) = app.build_popup_scene(PopupSlot::Tooltip, sc) {
                                    let _ = comp_tx.send(CompMsg::PopupScene {
                                        slot: PopupSlot::Tooltip,
                                        generation: tip.id,
                                        scene: Arc::new(scene),
                                        opened_input_ns: tip.opened_input_ns,
                                    });
                                }
                                last_tooltip_id = Some(tip.id);
                            }
                        }
                        None => {
                            if last_tooltip_id.take().is_some()
                                && let Some(tx) = &shell_cmd
                            {
                                tx.send(ShellCmd::ClosePopup(PopupSlot::Tooltip));
                            }
                        }
                    }
                }

                if dirty.ime {
                    let next_ime = app.ime_state();
                    if next_ime != last_ime {
                        last_ime = next_ime.clone();
                        if let Some(tx) = &shell_cmd {
                            tx.send(ShellCmd::SetImeState(next_ime));
                        }
                    }
                }

                if a11y_activated {
                    a11y_tracker.reset();
                }
                if dirty.a11y || !a11y.is_active() {
                    sync_accessibility_if_active(a11y.as_mut(), &mut a11y_tracker, || {
                        app.build_a11y_tree()
                    });
                }

                for (name, reply) in pending_queries {
                    let _ = reply.send(app.query_target(&name));
                }
            }
        })
        .expect("spawn ctk-ui thread")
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

fn apply_notify_outcome<S: Send + Sync + 'static, A: Send + 'static>(
    shared: &SharedState<S>,
    action_sink: Option<&Arc<dyn ActionSink<A>>>,
    scene_seq: u64,
    out: NotifyOutcome,
    dirty: &mut AppDirty,
    last_chrome_hold: &mut bool,
) {
    dirty.merge(out.dirty);
    if let Some((key, offset_y)) = out.scroll_sync {
        shared
            .direct_scrolls
            .lock()
            .unwrap()
            .sync_offset(scene_seq, key, offset_y, 0);
    }
    if let Some(hold) = out.chrome_hold
        && hold != *last_chrome_hold
    {
        *last_chrome_hold = hold;
        shared.chrome_hold.store(hold, Ordering::Release);
        if let Some(sink) = action_sink {
            sink.on_chrome_changed();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_input_outcome<S: Send + Sync + 'static, A: Send + 'static>(
    shared: &SharedState<S>,
    action_sink: Option<&Arc<dyn ActionSink<A>>>,
    shell_cmd: Option<&Arc<dyn ShellHandle>>,
    comp_tx: &CompSender,
    scene_seq: u64,
    out: InputOutcome<A>,
    input_ns: u64,
    input_seq: u64,
    dirty: &mut AppDirty,
    pending_close_request: &mut bool,
) {
    if let Some(cmd) = out.window_command {
        match cmd {
            WindowCommand::Close => {
                if let Some(sink) = action_sink {
                    sink.on_request_close();
                } else {
                    *pending_close_request = true;
                }
            }
            WindowCommand::Minimize => {
                if let Some(shell) = shell_cmd {
                    shell.send(ShellCmd::Minimize);
                }
            }
            WindowCommand::ToggleMaximize => {
                if let Some(shell) = shell_cmd {
                    shell.send(ShellCmd::ToggleMaximize);
                }
            }
            WindowCommand::StartMove => {
                if let Some(shell) = shell_cmd {
                    shell.send(ShellCmd::StartMove);
                }
            }
            WindowCommand::ShowWindowMenu { position } => {
                if let Some(shell) = shell_cmd {
                    shell.send(ShellCmd::ShowWindowMenu(position));
                }
            }
        }
    }
    if let Some((key, offset_y)) = out.scroll_update {
        shared
            .direct_scrolls
            .lock()
            .unwrap()
            .sync_offset(scene_seq, key, offset_y, input_seq);
    }
    if let Some((id, offset)) = out.compositor_override {
        let _ = comp_tx.send(CompMsg::LocalTransform {
            scene_seq,
            id,
            offset,
            input_ns,
            input_seq,
        });
    }
    if let Some(id) = out.clear_compositor_override {
        let _ = comp_tx.send(CompMsg::ClearLocalTransform { scene_seq, id });
    }
    if let Some(key) = out.cancel_scroll_fling {
        let _ = comp_tx.send(CompMsg::CancelScrollFling(key));
    }
    if let Some(fling) = out.start_scroll_fling {
        let _ = comp_tx.send(CompMsg::StartScrollFling(fling));
    }
    if let Some(sink) = action_sink {
        for action in out.actions {
            sink.send_action(action);
        }
    }
    dirty.merge(out.dirty);
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_ROOT_NODE_ID: accesskit::NodeId = accesskit::NodeId(1);

    #[test]
    fn coalesce_ui_batch_collapses_continuous_moves_and_sums_scroll_across_barriers() {
        let batch: Vec<UiMsg<(), (), ()>> = vec![
            UiMsg::Pointer {
                phase: PointerPhase::Down,
                button: MouseButton::Primary,
                position_logical: [10.0, 20.0],
                input_ns: 100,
                input_seq: 1,
            },
            UiMsg::Pointer {
                phase: PointerPhase::Move,
                button: MouseButton::Primary,
                position_logical: [15.0, 20.0],
                input_ns: 200,
                input_seq: 2,
            },
            UiMsg::Pointer {
                phase: PointerPhase::Move,
                button: MouseButton::Primary,
                position_logical: [25.0, 20.0],
                input_ns: 300,
                input_seq: 3,
            },
            UiMsg::Pointer {
                phase: PointerPhase::Up,
                button: MouseButton::Primary,
                position_logical: [25.0, 20.0],
                input_ns: 400,
                input_seq: 4,
            },
            UiMsg::Scroll {
                position_logical: [50.0, 60.0],
                delta_logical: [0.0, 12.0],
                input_ns: 500,
                input_seq: 5,
            },
            UiMsg::Scroll {
                position_logical: [50.0, 60.0],
                delta_logical: [0.0, 18.0],
                input_ns: 600,
                input_seq: 6,
            },
        ];
        let out = coalesce_ui_batch(batch);
        assert_eq!(out.len(), 4);
        assert!(matches!(
            out[1],
            UiMsg::Pointer {
                phase: PointerPhase::Move,
                position_logical: [x, y],
                input_ns: 300,
                input_seq: 3,
                ..
            } if (x - 25.0).abs() < 1e-4 && (y - 20.0).abs() < 1e-4
        ));
        assert!(matches!(
            out[3],
            UiMsg::Scroll {
                delta_logical: [dx, dy],
                input_ns: 600,
                input_seq: 6,
                ..
            } if dx.abs() < 1e-4 && (dy - 30.0).abs() < 1e-4
        ));
    }

    #[test]
    fn direct_contact_survives_undecided_drag_and_activates_binding_on_transition() {
        let mut contact = Some(DirectContact::Pointer);
        let undecided = resolve_direct_gesture_state(3, &mut contact, DragState::Pending);
        assert!(undecided.is_none());
        assert_eq!(contact, Some(DirectContact::Pointer));

        let binding = DirectGestureBinding::Scroll {
            key: ScrollKey(1),
            transform_id: TransformId(7),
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

    struct ToyApp {
        inputs: Arc<std::sync::Mutex<Vec<&'static str>>>,
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        drag: DragState,
        popup_open: bool,
        popup_hover: Option<usize>,
        ime_enabled: bool,
        scroll_offset: f32,
        animating_drawers: bool,
        content_moving: bool,
    }

    impl CtkApp for ToyApp {
        type Snapshot = u32;
        type Action = &'static str;
        type Query = &'static str;

        fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate {
            make_tree(0.0)
        }

        fn handle_input(&mut self, input: AppInput) -> InputOutcome<&'static str> {
            let (tag, out) = match input {
                AppInput::Pointer { phase: PointerPhase::Down, .. } => {
                    self.drag = DragState::Bound(DirectGestureBinding::Scroll {
                        key: ScrollKey(5),
                        transform_id: TransformId(9),
                        origin_y: 10.0,
                        start_offset_y: 0.0,
                        max_scroll_y: 80.0,
                        slop_cleared: true,
                    });
                    (
                        "pointer",
                        InputOutcome {
                            actions: vec!["pointer_down"],
                            compositor_override: Some((TransformId(9), [3.0, 4.0])),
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
                            clear_compositor_override: Some(TransformId(9)),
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
                            scroll_update: Some((ScrollKey(5), self.scroll_offset)),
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

        fn notify(&mut self, event: AppEvent<u32, &'static str>) -> NotifyOutcome {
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
                AppEvent::Custom { .. } => ("custom", NotifyOutcome::rebuild(true)),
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
                navigator_overviews: Vec::new(),
                extra_requests: Vec::new(),
                direct_scroll_targets: vec![DirectScrollTarget {
                    key: ScrollKey(5),
                    transform_id: TransformId(9),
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

        fn query_target(&self, name: &str) -> Option<[f32; 4]> {
            (name == "box").then_some([1.0, 2.0, 3.0, 4.0])
        }
    }

    fn sync_ui_barrier(tx: &mpsc::Sender<UiMsg<u32, &'static str, &'static str>>) -> Option<[f32; 4]> {
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(UiMsg::QueryTarget("box".into(), reply_tx)).unwrap();
        reply_rx.recv().unwrap()
    }

    #[test]
    fn toy_ctk_app_handles_all_app_input_and_app_event_variants() {
        let shared = Arc::new(SharedState::<u32>::default());
        let (ui_tx, ui_rx) = mpsc::channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp_tx, Arc::new(NoopWaker));
        let sink = Arc::new(RecordingSink::default());
        let shell = Arc::new(RecordingShell::default());
        let inputs = Arc::new(std::sync::Mutex::new(Vec::new()));
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let app = ToyApp {
            inputs: Arc::clone(&inputs),
            events: Arc::clone(&events),
            drag: DragState::Idle,
            popup_open: false,
            popup_hover: None,
            ime_enabled: false,
            scroll_offset: 0.0,
            animating_drawers: false,
            content_moving: false,
        };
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
            UiMsg::ScrollSync { key: ScrollKey(5), offset_y: 999.0 },
            UiMsg::ChromePresented(3),
            UiMsg::ContentMoving(true),
            UiMsg::CompositorSettled,
            UiMsg::DrawerFrameTick,
            UiMsg::Custom("ping"),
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
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::LocalTransform { id: TransformId(9), .. })));
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::ClearLocalTransform { id: TransformId(9), .. })));
        assert!(comp_msgs.iter().any(|m| matches!(m, CompMsg::PopupScene { slot: PopupSlot::Menu, .. })));
    }
}
