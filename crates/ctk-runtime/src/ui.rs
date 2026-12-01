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
use ctk_scene::{Rect, SceneTransaction, TransformId};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

#[derive(Clone, Copy, Debug, Default)]
pub struct AppDirty {
    pub rebuild: bool,
    pub popup: bool,
    pub ime: bool,
    pub a11y: bool,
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
    pub ime_active: bool,
}

pub struct AppEventOutcome<A> {
    pub actions: Vec<A>,
    pub compositor_override: Option<(TransformId, [f32; 2])>,
    pub clear_compositor_override: Option<TransformId>,
    pub scroll_update: Option<(ScrollKey, f32)>,
    pub start_scroll_fling: Option<ScrollFlingAnim>,
    pub cancel_scroll_fling: Option<ScrollKey>,
    pub window_command: Option<WindowCommand>,
    pub needs_rebuild: bool,
    pub popup_changed: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
    pub consumed: bool,
}

impl<A> Default for AppEventOutcome<A> {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            compositor_override: None,
            clear_compositor_override: None,
            scroll_update: None,
            start_scroll_fling: None,
            cancel_scroll_fling: None,
            window_command: None,
            needs_rebuild: false,
            popup_changed: false,
            ime_changed: false,
            a11y_changed: false,
            consumed: false,
        }
    }
}

pub trait CtkApp: Send + 'static {
    type Snapshot: Send + Sync + 'static;
    type Action: Send + 'static;
    type Query: Send + 'static;

    fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate;

    fn register_render_nodes(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut UiRenderer,
        ui_tx: &mpsc::Sender<UiMsg<Self::Snapshot, Self::Action, Self::Query>>,
    ) -> Vec<wgpu::Texture>;

    fn build_resize_fallback_scene(
        logical_size: [u32; 2],
        scale: f64,
        chrome: WindowChromeState,
        snapshot: Option<Arc<Self::Snapshot>>,
        now_ns: u64,
    ) -> (SceneTransaction, Vec<StillBackdropRect>);

    fn update_snapshot(&mut self, snap: Arc<Self::Snapshot>, now_ns: u64) -> AppDirty;
    fn set_window_chrome(&mut self, chrome: WindowChromeState) -> bool;
    fn handle_pointer(
        &mut self,
        phase: PointerPhase,
        button: MouseButton,
        pos: [f32; 2],
        vp: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn handle_pointer_secondary(
        &mut self,
        pos: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn handle_pointer_hover(
        &mut self,
        pos: Option<[f32; 2]>,
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn handle_touch(
        &mut self,
        id: u64,
        phase: PointerPhase,
        pos: [f32; 2],
        vp: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn handle_scroll(
        &mut self,
        pos: [f32; 2],
        delta: [f32; 2],
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn handle_key(
        &mut self,
        key: &KeyPress,
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn handle_ime(
        &mut self,
        ime: &ImeEvent,
        input_ns: u64,
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn handle_popup_motion(&mut self, slot: PopupSlot, pos: [f32; 2]) -> bool;
    fn handle_popup_click(
        &mut self,
        slot: PopupSlot,
        pos: [f32; 2],
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn handle_popup_dismissed(&mut self, slot: PopupSlot) -> bool;
    fn handle_window_focus(&mut self, focused: bool) -> bool;
    fn handle_a11y_action(
        &mut self,
        req: accesskit::ActionRequest,
        now_ns: u64,
    ) -> AppEventOutcome<Self::Action>;
    fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate;
    fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene;
    fn direct_scroll_targets(&self) -> Vec<DirectScrollTarget>;
    fn has_active_drag(&self) -> bool;
    fn active_direct_gesture(&self) -> Option<DirectGestureBinding>;
    fn active_popup(&self, slot: PopupSlot) -> Option<AppPopupDescriptor>;
    fn build_popup_scene(&mut self, slot: PopupSlot, scale: f32) -> Option<SceneTransaction>;
    fn ime_state(&mut self) -> ImeCursorState;
    fn on_texture_ready(&mut self, key: TextureKey, texture_id: u64) -> bool;
    fn sync_scroll_offset(&mut self, key: ScrollKey, offset_y: f32) -> (bool, f32);
    fn ack_chrome_presented(&mut self, rev: u64) -> bool;
    fn set_content_moving(&mut self, moving: bool) -> Option<bool>;
    fn on_compositor_settled(&mut self, now_ns: u64) -> bool;
    fn has_animating_drawers(&self) -> bool;
    fn query_target(&self, name: &str) -> Option<[f32; 4]>;
    fn handle_custom(
        &mut self,
        query: Self::Query,
        vp: [f32; 2],
        scale: f32,
        now_ns: u64,
    ) -> AppDirty;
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
            app.set_window_chrome(shared.layout.load().window_chrome());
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
                let mut need_rebuild = false;
                let mut popup_dirty = false;
                let mut ime_dirty = false;
                let mut a11y_dirty = false;
                let mut a11y_activated = false;
                let mut latest_input_ns = 0u64;
                let mut shutdown = false;
                let mut pending_queries: Vec<(String, mpsc::Sender<Option<[f32; 4]>>)> = Vec::new();
                let mut pending_custom: Vec<App::Query> = Vec::new();

                let mut process = |m: UiMsg<App::Snapshot, App::Action, App::Query>| {
                    let now = shared.now_ns();
                    let vp = [logical_size[0].max(1) as f32, logical_size[1].max(1) as f32];
                    match m {
                        UiMsg::BindActionSink(sink) => {
                            if std::mem::take(&mut pending_close_request) {
                                sink.on_request_close();
                            }
                            action_sink = Some(sink);
                        }
                        UiMsg::BindShell(sender) => {
                            shell_cmd = Some(sender);
                        }
                        UiMsg::Snapshot(snap) => {
                            let dirty = app.update_snapshot(snap, now);
                            if dirty.rebuild || !initialized {
                                need_rebuild = true;
                                a11y_dirty = true;
                            }
                            if dirty.popup {
                                popup_dirty = true;
                            }
                            if dirty.ime {
                                ime_dirty = true;
                                a11y_dirty = true;
                            }
                            if dirty.a11y {
                                a11y_dirty = true;
                            }
                        }
                        UiMsg::Viewport {
                            logical_size: sz,
                            scale: sc,
                        } => {
                            if sz != logical_size || (sc - scale).abs() > 1e-4 || !initialized {
                                logical_size = sz;
                                scale = sc;
                                need_rebuild = true;
                                a11y_dirty = true;
                                a11y.set_root_bounds(f64::from(sz[0]), f64::from(sz[1]));
                            }
                        }
                        UiMsg::WindowChrome(chrome) => {
                            if app.set_window_chrome(chrome) {
                                need_rebuild = true;
                                a11y_dirty = true;
                            }
                        }
                        UiMsg::Pointer {
                            phase,
                            button,
                            position_logical,
                            input_ns,
                            input_seq,
                        } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            let out = app.handle_pointer(
                                phase,
                                button,
                                position_logical,
                                vp,
                                input_ns,
                                now,
                            );
                            if phase == PointerPhase::Down && out.consumed {
                                active_direct_contact = Some(DirectContact::Pointer);
                            } else if matches!(
                                phase,
                                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave
                            ) && active_direct_contact == Some(DirectContact::Pointer)
                            {
                                active_direct_contact = None;
                            }
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                input_seq,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::PointerSecondary {
                            position_logical,
                            input_ns,
                        } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            let out = app.handle_pointer_secondary(position_logical, input_ns, now);
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                0,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::PointerHover {
                            position_logical,
                            input_ns,
                        } => {
                            let out = app.handle_pointer_hover(position_logical, input_ns, now);
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                0,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::PopupPointerMotion {
                            slot,
                            position_logical,
                        } => {
                            if app.handle_popup_motion(slot, position_logical) {
                                popup_dirty = true;
                            }
                        }
                        UiMsg::PopupPointerClick {
                            slot,
                            position_logical,
                            input_ns,
                        } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            let out = app.handle_popup_click(slot, position_logical, now);
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                0,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::PopupDismissed { slot } => {
                            if app.handle_popup_dismissed(slot) {
                                popup_dirty = true;
                                a11y_dirty = true;
                            }
                        }
                        UiMsg::Key { key, input_ns } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            let out = app.handle_key(&key, input_ns, now);
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                0,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::Ime { ime, input_ns } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            let out = app.handle_ime(&ime, input_ns, now);
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                0,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::WindowFocus(focused) => {
                            a11y.set_focused(focused);
                            if app.handle_window_focus(focused) {
                                popup_dirty = true;
                                a11y_dirty = true;
                            }
                        }
                        UiMsg::AccessibilityActivated => {
                            a11y_activated = true;
                            a11y_dirty = true;
                        }
                        UiMsg::AccessibilityAction(req) => {
                            let out = app.handle_a11y_action(req, now);
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                now,
                                0,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::Touch {
                            id,
                            phase,
                            position_logical,
                            input_ns,
                            input_seq,
                        } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            let out = app.handle_touch(
                                id,
                                phase,
                                position_logical,
                                vp,
                                input_ns,
                                now,
                            );
                            if phase == PointerPhase::Down && out.consumed {
                                active_direct_contact = Some(DirectContact::Touch(id));
                            } else if matches!(
                                phase,
                                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave
                            ) && active_direct_contact == Some(DirectContact::Touch(id))
                            {
                                active_direct_contact = None;
                            }
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                input_seq,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::Scroll {
                            position_logical,
                            delta_logical,
                            input_ns,
                            input_seq,
                        } => {
                            latest_input_ns = latest_input_ns.max(input_ns);
                            let out =
                                app.handle_scroll(position_logical, delta_logical, input_ns, now);
                            dispatch_event_outcome(
                                &shared,
                                action_sink.as_ref(),
                                shell_cmd.as_ref(),
                                &comp_tx,
                                scene_seq,
                                out,
                                input_ns,
                                input_seq,
                                &mut need_rebuild,
                                &mut popup_dirty,
                                &mut ime_dirty,
                                &mut a11y_dirty,
                                &mut pending_close_request,
                            );
                        }
                        UiMsg::ScrollSync { key, offset_y } => {
                            let (changed, clamped) = app.sync_scroll_offset(key, offset_y);
                            if changed {
                                need_rebuild = true;
                            }
                            shared
                                .direct_scrolls
                                .lock()
                                .unwrap()
                                .sync_offset(scene_seq, key, clamped, 0);
                        }
                        UiMsg::ChromePresented(rev) => {
                            if app.ack_chrome_presented(rev) {
                                need_rebuild = true;
                            }
                        }
                        UiMsg::ContentMoving(moving) => {
                            if let Some(hold) = app.set_content_moving(moving) {
                                if hold != last_chrome_hold {
                                    last_chrome_hold = hold;
                                    shared.chrome_hold.store(hold, Ordering::Release);
                                    if let Some(sink) = &action_sink {
                                        sink.on_chrome_changed();
                                    }
                                }
                            }
                        }
                        UiMsg::CompositorSettled => {
                            if app.on_compositor_settled(now) {
                                need_rebuild = true;
                            }
                        }
                        UiMsg::DrawerFrameTick => {
                            if app.has_animating_drawers() {
                                need_rebuild = true;
                            }
                        }
                        UiMsg::TextureReady { key, texture_id } => {
                            if app.on_texture_ready(key, texture_id) {
                                need_rebuild = true;
                            }
                        }
                        UiMsg::QueryTarget(name, reply) => {
                            pending_queries.push((name, reply));
                        }
                        UiMsg::Custom(query) => {
                            pending_custom.push(query);
                        }
                        UiMsg::Shutdown => {
                            shutdown = true;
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
                    let dirty = app.handle_custom(query, vp, sc, shared.now_ns());
                    if dirty.rebuild {
                        need_rebuild = true;
                    }
                    if dirty.popup {
                        popup_dirty = true;
                    }
                    if dirty.ime {
                        ime_dirty = true;
                    }
                    if dirty.a11y {
                        a11y_dirty = true;
                    }
                }

                if need_rebuild {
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
                        animating_drawers: app.has_animating_drawers(),
                        input_ns: latest_input_ns,
                        ui_build_ns,
                    });
                    shared
                        .direct_scrolls
                        .lock()
                        .unwrap()
                        .update(scene_seq, app.direct_scroll_targets());
                    if !initialized {
                        initialized = true;
                        a11y_dirty = true;
                    }
                    if built.ime_active {
                        ime_dirty = true;
                    }
                }

                let next_direct_gesture = resolve_direct_gesture_state(
                    scene_seq,
                    &mut active_direct_contact,
                    app.has_active_drag(),
                    app.active_direct_gesture(),
                );
                if next_direct_gesture != last_direct_gesture {
                    last_direct_gesture = next_direct_gesture.clone();
                    shared.direct_gesture.store(Arc::new(next_direct_gesture));
                }

                if popup_dirty {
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
                            if last_tooltip_id.take().is_some() {
                                if let Some(tx) = &shell_cmd {
                                    tx.send(ShellCmd::ClosePopup(PopupSlot::Tooltip));
                                }
                            }
                        }
                    }
                }

                if ime_dirty {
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
                if a11y_dirty || !a11y.is_active() {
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
    has_active_drag: bool,
    binding: Option<DirectGestureBinding>,
) -> Option<DirectGestureState> {
    if !has_active_drag {
        *active_direct_contact = None;
        return None;
    }
    if scene_seq == 0 {
        return None;
    }
    let contact = (*active_direct_contact)?;
    let binding = binding?;
    Some(DirectGestureState {
        scene_seq,
        contact,
        binding,
    })
}

#[allow(clippy::too_many_arguments)]
fn dispatch_event_outcome<S: Send + Sync + 'static, A: Send + 'static>(
    shared: &SharedState<S>,
    action_sink: Option<&Arc<dyn ActionSink<A>>>,
    shell_cmd: Option<&Arc<dyn ShellHandle>>,
    comp_tx: &CompSender,
    scene_seq: u64,
    out: AppEventOutcome<A>,
    input_ns: u64,
    input_seq: u64,
    need_rebuild: &mut bool,
    popup_dirty: &mut bool,
    ime_dirty: &mut bool,
    a11y_dirty: &mut bool,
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
    if out.needs_rebuild {
        *need_rebuild = true;
    }
    if out.popup_changed {
        *popup_dirty = true;
    }
    if out.ime_changed {
        *ime_dirty = true;
    }
    if out.a11y_changed {
        *a11y_dirty = true;
    }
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
        let undecided = resolve_direct_gesture_state(3, &mut contact, true, None);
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
        let active = resolve_direct_gesture_state(3, &mut contact, true, Some(binding.clone()));
        assert_eq!(
            active,
            Some(DirectGestureState {
                scene_seq: 3,
                contact: DirectContact::Pointer,
                binding,
            })
        );

        let cleared = resolve_direct_gesture_state(3, &mut contact, false, None);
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
}
