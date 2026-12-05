pub use crate::pacing::{PresentationClock, UiLatchPacer};
use crate::pacing::NullPresentationClock;
use crate::platform::{BackdropSource, LoopWaker, PopupAck, RuntimeClock, StdMonotonicClock};
use arc_swap::ArcSwap;
use ctk::{
    CompositorMotionState, DirectGestureBinding, DirectScrollTarget, ImeCursorState, ImeEvent,
    KeyModifiers, KeyPress, PointerPhase, PointerSource, PressGrant, ScrollAreaKey,
    ScrollFlingAnim, TiledEdges, WindowCapabilities, WindowChromeState, select_scrollable_index,
};
use ctk_scene::{CursorIcon, HitTestRegions, Rect, SceneTransaction, TransformId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GesturePhase {
    Begin,
    Update,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PopupSlot {
    Menu,
    Tooltip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopupSurface {
    pub slot: PopupSlot,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PopupGesture {
    Scroll { pos: [f32; 2], delta_y: f32 },
    Touch { id: u64, phase: PointerPhase, pos: [f32; 2] },
}

#[derive(Clone, Copy, Debug)]
pub struct PopupOpenSpec {
    pub slot: PopupSlot,
    pub generation: u64,
    pub anchor_rect: Rect,
    pub placed_origin: Option<[f32; 2]>,
    pub logical_size: [u32; 2],
    pub grab: bool,
    pub opened_input_ns: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct PendingPopupFeedback {
    pub slot: PopupSlot,
    pub generation: u64,
    pub opened_input_ns: u64,
    pub presented_fallback_ns: u64,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct PopupFrameSample {
    pub is_menu: bool,
    pub generation: u64,
    pub opened_input_ns: u64,
    pub presented_ns: u64,
}

#[derive(Clone, Debug)]
pub struct ShellLayout {
    pub logical_size: [u32; 2],
    pub scale: f64,
    pub refresh_hz: f64,
    pub maximized: bool,
    pub fullscreen: bool,
    pub tiled: TiledEdges,
    pub capabilities: WindowCapabilities,
    pub activated: bool,
    pub configured: bool,
}

impl ShellLayout {
    pub fn window_chrome(&self) -> WindowChromeState {
        WindowChromeState::from_flags(
            self.maximized,
            self.fullscreen,
            self.tiled,
            self.capabilities,
        )
    }

    pub fn outer_corner_radius(&self) -> f32 {
        self.window_chrome().outer_corner_radius
    }
}

impl Default for ShellLayout {
    fn default() -> Self {
        Self {
            logical_size: [1200, 900],
            scale: 1.0,
            refresh_hz: 60.0,
            maximized: false,
            fullscreen: false,
            tiled: TiledEdges::default(),
            capabilities: WindowCapabilities::default(),
            activated: false,
            configured: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PendingFrameMeta {
    pub(crate) frame_start_ns: u64,
    pub frame_end_ns: u64,
    pub newest_input_ns: u64,
    pub(crate) ui_build_ns: u64,
    pub target_present_ns: u64,
    pub(crate) logical_size: [u32; 2],
    pub(crate) cpu_prepare_ns: u64,
    pub(crate) cpu_encode_ns: u64,
    pub(crate) cpu_submit_ns: u64,
    pub(crate) gpu_pass_ns: Option<u64>,
    pub(crate) alloc_count: u64,
    pub(crate) swapchain_reconfigured: bool,
    pub(crate) thread_cpu_ms: f64,
}

impl PendingFrameMeta {
    pub fn into_sample(self, presented_ns: u64) -> WindowFrameSample {
        WindowFrameSample {
            presented_ns,
            newest_input_ns: self.newest_input_ns,
            ui_build_ns: self.ui_build_ns,
            frame_start_ns: self.frame_start_ns,
            frame_end_ns: self.frame_end_ns,
            logical_size: self.logical_size,
            cpu_prepare_ns: self.cpu_prepare_ns,
            cpu_encode_ns: self.cpu_encode_ns,
            cpu_submit_ns: self.cpu_submit_ns,
            gpu_pass_ns: self.gpu_pass_ns,
            alloc_count: self.alloc_count,
            swapchain_reconfigured: self.swapchain_reconfigured,
            thread_cpu_ms: self.thread_cpu_ms,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct WindowFrameSample {
    pub presented_ns: u64,
    pub newest_input_ns: u64,
    pub ui_build_ns: u64,
    pub frame_start_ns: u64,
    pub frame_end_ns: u64,
    pub logical_size: [u32; 2],
    pub cpu_prepare_ns: u64,
    pub cpu_encode_ns: u64,
    pub cpu_submit_ns: u64,
    pub gpu_pass_ns: Option<u64>,
    pub alloc_count: u64,
    pub swapchain_reconfigured: bool,
    pub thread_cpu_ms: f64,
}

pub struct SharedTelemetry {
    pub pending_feedback: Mutex<HashMap<u64, PendingFrameMeta>>,
    pub pending_popup_feedback: Mutex<HashMap<u64, PendingPopupFeedback>>,
    pub window_frames: Mutex<Vec<WindowFrameSample>>,
    pub popup_frames: Mutex<Vec<PopupFrameSample>>,
    pub action_to_snapshot_ns: Mutex<Vec<u64>>,
    pub newest_ui_input_ns: AtomicU64,
    pub current_cursor: Mutex<CursorIcon>,
    pub(crate) observed_pointer: Mutex<Option<[f32; 2]>>,
    pub(crate) next_feedback_seq: AtomicU64,
    pub(crate) swapchain_reconfigures: AtomicU64,
    pub(crate) ui_presents: AtomicU64,
    pub menu_popup_mapped: AtomicBool,
    pub tooltip_popup_mapped: AtomicBool,
    pub closed: AtomicBool,
}

impl Default for SharedTelemetry {
    fn default() -> Self {
        Self {
            pending_feedback: Mutex::new(HashMap::new()),
            pending_popup_feedback: Mutex::new(HashMap::new()),
            window_frames: Mutex::new(Vec::new()),
            popup_frames: Mutex::new(Vec::new()),
            action_to_snapshot_ns: Mutex::new(Vec::new()),
            newest_ui_input_ns: AtomicU64::new(0),
            current_cursor: Mutex::new(CursorIcon::Default),
            observed_pointer: Mutex::new(None),
            next_feedback_seq: AtomicU64::new(1),
            swapchain_reconfigures: AtomicU64::new(0),
            ui_presents: AtomicU64::new(0),
            menu_popup_mapped: AtomicBool::new(false),
            tooltip_popup_mapped: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DirectContact {
    Pointer,
    Touch(u64),
    Pen(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DirectGestureState {
    pub(crate) scene_seq: u64,
    pub(crate) contact: DirectContact,
    pub(crate) binding: DirectGestureBinding,
}

impl DirectGestureState {
    pub(crate) fn evaluate(
        &self,
        contact: DirectContact,
        pos: [f32; 2],
    ) -> Option<(&[TransformId], [f32; 2])> {
        if self.contact != contact {
            return None;
        }
        self.binding.evaluate(pos)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DirectScrollState {
    scene_seq: u64,
    pub(crate) targets: Vec<DirectScrollTarget>,
    last_input_seq: HashMap<ScrollAreaKey, u64>,
}

impl DirectScrollState {
    pub(crate) fn update(&mut self, scene_seq: u64, targets: Vec<DirectScrollTarget>) {
        self.scene_seq = scene_seq;
        self.targets = targets;
        self.last_input_seq.clear();
    }

    pub(crate) fn sync_offset(
        &mut self,
        scene_seq: u64,
        key: ScrollAreaKey,
        offset_y: f32,
        input_seq: u64,
    ) {
        if self.scene_seq == 0 || (scene_seq != 0 && self.scene_seq != scene_seq) {
            return;
        }
        let last = self.last_input_seq.get(&key).copied().unwrap_or(0);
        if input_seq != 0 && input_seq < last {
            return;
        }
        if input_seq != 0 {
            self.last_input_seq.insert(key, input_seq);
        }
        for target in &mut self.targets {
            if target.key == key {
                target.offset_y = offset_y.clamp(0.0, target.max_scroll_y.max(0.0));
            }
        }
    }

    pub(crate) fn apply_axis(
        &mut self,
        pos: [f32; 2],
        delta_y: f32,
        input_seq: u64,
    ) -> Option<(u64, ScrollAreaKey, TransformId, [f32; 2])> {
        if self.scene_seq == 0 {
            return None;
        }
        let idx = select_scrollable_index(
            &self.targets,
            pos,
            |t| t.viewport_rect,
            |t| t.max_scroll_y,
        )?;
        let target = &mut self.targets[idx];
        let next = (target.offset_y + delta_y).clamp(0.0, target.max_scroll_y.max(0.0));
        if (next - target.offset_y).abs() <= 1e-4 {
            return None;
        }
        target.offset_y = next;
        if input_seq != 0 {
            let entry = self.last_input_seq.entry(target.key).or_insert(0);
            *entry = (*entry).max(input_seq);
        }
        Some((self.scene_seq, target.key, target.transform_id, [0.0, -next]))
    }
}

pub struct ShellOwned {
    next_input_seq: AtomicU64,
    pub layout: ArcSwap<ShellLayout>,
}

impl ShellOwned {
    pub(crate) fn alloc_input_seq(&self) -> u64 {
        self.next_input_seq.fetch_add(1, Ordering::Relaxed)
    }
}

#[derive(Clone, Debug, Default)]
pub struct PresentedHitSnapshot {
    pub scene_seq: u64,
    pub regions: Arc<HitTestRegions>,
}

pub struct UiOwned {
    pub(crate) presented_hits: ArcSwap<PresentedHitSnapshot>,
    pub(crate) input_pins: Mutex<Vec<(u64, u32)>>,
    pub(crate) direct_gesture: ArcSwap<Option<DirectGestureState>>,
    pub(crate) direct_scrolls: Mutex<DirectScrollState>,
}

impl UiOwned {
    pub fn set_hit_regions(&self, regions: HitTestRegions) {
        self.publish_presented_hits(0, regions);
    }

    pub fn publish_presented_hits(&self, scene_seq: u64, regions: HitTestRegions) {
        self.publish_presented_hits_arc(scene_seq, Arc::new(regions));
    }

    pub fn publish_presented_hits_arc(&self, scene_seq: u64, regions: Arc<HitTestRegions>) {
        let _guard = self.input_pins.lock().unwrap();
        self.presented_hits
            .store(Arc::new(PresentedHitSnapshot { scene_seq, regions }));
    }

    pub fn pin_presented_scene_at(&self, pos: [f32; 2]) -> Option<u64> {
        let mut pins = self.input_pins.lock().unwrap();
        let snap = self.presented_hits.load();
        if !snap.regions.opaque_at(pos) {
            return None;
        }
        let seq = snap.scene_seq;
        if seq != 0 {
            if let Some((_, count)) = pins.iter_mut().find(|(s, _)| *s == seq) {
                *count = count.saturating_add(1);
            } else {
                pins.push((seq, 1));
            }
        }
        Some(seq)
    }

    pub fn unpin_scene(&self, scene_seq: u64) {
        if scene_seq == 0 {
            return;
        }
        let mut pins = self.input_pins.lock().unwrap();
        if let Some(pos) = pins.iter().position(|(s, _)| *s == scene_seq) {
            if pins[pos].1 <= 1 {
                pins.swap_remove(pos);
            } else {
                pins[pos].1 -= 1;
            }
        }
    }

    pub fn safe_presented_seq(&self, candidate_seq: u64) -> u64 {
        let pins = self.input_pins.lock().unwrap();
        let presented = candidate_seq.max(self.presented_hits.load().scene_seq);
        match pins.iter().map(|(s, _)| *s).min() {
            Some(min_pin) => presented.min(min_pin),
            None => presented,
        }
    }

    pub fn presented_hits(&self) -> arc_swap::Guard<Arc<PresentedHitSnapshot>> {
        self.presented_hits.load()
    }

    pub fn presented_scene_seq(&self) -> u64 {
        self.presented_hits.load().scene_seq
    }
}

pub struct CompositorOwned {
    pub ui_clock: Arc<dyn PresentationClock>,
    pub ui_latch: Mutex<UiLatchPacer>,
}

impl CompositorOwned {
    pub fn observe_ui_presentation(
        &self,
        presented_ns: u64,
        refresh_ns: u64,
        target_present_ns: u64,
    ) {
        self.ui_clock.observe(presented_ns, refresh_ns);
        if refresh_ns > 0 && target_present_ns > 0 {
            self.ui_latch.lock().unwrap().observe_presentation(
                target_present_ns,
                presented_ns,
                refresh_ns,
            );
        }
    }
}

pub struct ModelOwned<S> {
    pub snapshot: ArcSwap<Option<Arc<S>>>,
}

pub struct RuntimeCore {
    clock: Arc<dyn RuntimeClock>,
    pub shell: ShellOwned,
    pub ui: UiOwned,
    pub compositor: CompositorOwned,
    pub telemetry: Arc<SharedTelemetry>,
}

impl RuntimeCore {
    fn with_clocks(
        clock: Arc<dyn RuntimeClock>,
        ui_clock: Arc<dyn PresentationClock>,
    ) -> Self {
        Self {
            clock,
            shell: ShellOwned {
                next_input_seq: AtomicU64::new(1),
                layout: ArcSwap::from_pointee(ShellLayout::default()),
            },
            ui: UiOwned {
                presented_hits: ArcSwap::from_pointee(PresentedHitSnapshot::default()),
                input_pins: Mutex::new(Vec::new()),
                direct_gesture: ArcSwap::from_pointee(None),
                direct_scrolls: Mutex::new(DirectScrollState::default()),
            },
            compositor: CompositorOwned {
                ui_clock,
                ui_latch: Mutex::new(UiLatchPacer::default()),
            },
            telemetry: Arc::new(SharedTelemetry::default()),
        }
    }

    fn with_clock(clock: Arc<dyn RuntimeClock>) -> Self {
        Self::with_clocks(clock, Arc::new(NullPresentationClock))
    }

    pub fn now_ns(&self) -> u64 {
        self.clock.now_ns()
    }

    pub(crate) fn on_wait_timeout(&self, deadline_ns: u64) {
        self.clock.on_wait_timeout(deadline_ns);
    }
}

impl Default for RuntimeCore {
    fn default() -> Self {
        Self::with_clock(Arc::new(StdMonotonicClock))
    }
}

pub struct SharedState<S: Send + Sync + 'static> {
    pub(crate) core: Arc<RuntimeCore>,
    pub model: ModelOwned<S>,
}

impl<S: Send + Sync + 'static> std::ops::Deref for SharedState<S> {
    type Target = RuntimeCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl<S: Send + Sync + 'static> SharedState<S> {
    pub(crate) fn with_clocks(
        clock: Arc<dyn RuntimeClock>,
        ui_clock: Arc<dyn PresentationClock>,
    ) -> Self {
        Self {
            core: Arc::new(RuntimeCore::with_clocks(clock, ui_clock)),
            model: ModelOwned { snapshot: ArcSwap::from_pointee(None) },
        }
    }

    fn with_clock(clock: Arc<dyn RuntimeClock>) -> Self {
        Self::with_clocks(clock, Arc::new(NullPresentationClock))
    }

    pub fn runtime_core(&self) -> Arc<RuntimeCore> {
        Arc::clone(&self.core)
    }
}

impl<S: Send + Sync + 'static> Default for SharedState<S> {
    fn default() -> Self {
        Self::with_clock(Arc::new(StdMonotonicClock))
    }
}

pub struct ChannelSender<T> {
    tx: mpsc::Sender<T>,
    waker: Arc<dyn LoopWaker>,
}

impl<T> Clone for ChannelSender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            waker: self.waker.clone(),
        }
    }
}

impl<T> ChannelSender<T> {
    pub fn new(tx: mpsc::Sender<T>, waker: Arc<dyn LoopWaker>) -> Self {
        Self { tx, waker }
    }

    pub fn send(&self, msg: T) -> Result<(), mpsc::SendError<T>> {
        self.tx.send(msg)?;
        self.waker.wake();
        Ok(())
    }
}

pub type CompSender = ChannelSender<CompMsg>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureKey {
    pub namespace: u32,
    pub id: u64,
    pub sub_id: u64,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TexturePoolSpec {
    Direct {
        texture_id: u64,
    },
    LruPool {
        pool_id: u32,
        base_texture_id: u64,
        capacity: usize,
    },
}

pub enum CompMsg {
    Configure {
        serial: u32,
        logical_size: [u32; 2],
        scale: f64,
        resizing: bool,
        input_ns: u64,
    },
    Scene {
        scene_seq: u64,
        scene: Arc<SceneTransaction>,
        hit_regions: Arc<HitTestRegions>,
        motion: Box<CompositorMotionState>,
        animating: bool,
        input_ns: u64,
        ui_build_ns: u64,
    },
    LocalTransform {
        scene_seq: u64,
        id: TransformId,
        offset: [f32; 2],
        input_ns: u64,
        input_seq: u64,
    },
    ClearLocalTransform {
        scene_seq: u64,
        id: TransformId,
    },
    UploadTexture {
        key: TextureKey,
        pool: TexturePoolSpec,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    StartScrollFling(ScrollFlingAnim),
    CancelScrollFling(ScrollAreaKey),
    FrameCallbackDone,
    ParentCommitOnly,
    SetBackdropSource(Arc<dyn BackdropSource>),
    PopupScene {
        slot: PopupSlot,
        generation: u64,
        scene: Arc<SceneTransaction>,
        opened_input_ns: u64,
    },
    PopupConfigure {
        slot: PopupSlot,
        generation: u64,
        serial: u32,
        ack: Box<dyn PopupAck>,
        logical_size: [u32; 2],
        scale: f64,
        opened_input_ns: u64,
    },
    PopupClose {
        slot: PopupSlot,
        generation: u64,
    },
    Shutdown,
}

pub trait ActionSink<A: Send + 'static>: Send + Sync + 'static {
    fn send_action(&self, action: A);
    fn on_request_close(&self);
}

pub enum ShellUiMsg {
    Viewport {
        logical_size: [u32; 2],
        scale: f64,
    },
    WindowChrome(WindowChromeState),
    Pointer {
        phase: PointerPhase,
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        press_grant: Option<PressGrant>,
        scene_seq: u64,
        input_ns: u64,
        input_seq: u64,
    },
    PointerSecondary {
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        scene_seq: u64,
        input_ns: u64,
    },
    PointerHover {
        position_logical: Option<[f32; 2]>,
        source: Option<PointerSource>,
        modifiers: KeyModifiers,
        input_ns: u64,
    },
    PopupGesture { surface: PopupSurface, gesture: PopupGesture, input_ns: u64 },
    PopupPointerMotion {
        slot: PopupSlot,
        generation: u64,
        position_logical: [f32; 2],
    },
    PopupPointerClick {
        slot: PopupSlot,
        generation: u64,
        source: PointerSource,
        position_logical: [f32; 2],
        input_ns: u64,
    },
    PopupDismissed {
        slot: PopupSlot,
        generation: u64,
    },
    TransientDismissed { generation: u64, input_ns: u64 },
    Key {
        key: KeyPress,
        input_ns: u64,
    },
    Ime {
        ime: ImeEvent,
        input_ns: u64,
    },
    WindowFocus(bool),
    Touch {
        id: u64,
        phase: PointerPhase,
        position_logical: [f32; 2],
        press_grant: Option<PressGrant>,
        scene_seq: u64,
        input_ns: u64,
        input_seq: u64,
    },
    Scroll {
        position_logical: [f32; 2],
        delta_logical: [f32; 2],
        modifiers: KeyModifiers,
        input_ns: u64,
        input_seq: u64,
    },
}

#[derive(Clone)]
pub struct ShellUiSender {
    send_fn: Arc<dyn Fn(ShellUiMsg) + Send + Sync>,
}

impl ShellUiSender {
    pub fn from_ui_tx<S: Send + Sync + 'static, Q: Send + 'static>(
        tx: mpsc::Sender<UiMsg<S, Q>>,
    ) -> Self {
        Self {
            send_fn: Arc::new(move |msg| {
                let _ = tx.send(UiMsg::from(msg));
            }),
        }
    }

    pub fn from_channel(tx: mpsc::Sender<ShellUiMsg>) -> Self {
        Self {
            send_fn: Arc::new(move |msg| {
                let _ = tx.send(msg);
            }),
        }
    }

    pub fn send(&self, msg: ShellUiMsg) {
        (self.send_fn)(msg);
    }
}

impl<S: Send + Sync + 'static, Q: Send + 'static> From<ShellUiMsg> for UiMsg<S, Q>
{
    fn from(msg: ShellUiMsg) -> Self {
        match msg {
            ShellUiMsg::Viewport { logical_size, scale } => {
                UiMsg::Viewport { logical_size, scale }
            }
            ShellUiMsg::WindowChrome(c) => UiMsg::WindowChrome(c),
            ShellUiMsg::Pointer {
                phase,
                source,
                position_logical,
                modifiers,
                press_grant,
                scene_seq,
                input_ns,
                input_seq,
            } => UiMsg::Pointer {
                phase,
                source,
                position_logical,
                modifiers,
                press_grant,
                scene_seq,
                input_ns,
                input_seq,
            },
            ShellUiMsg::PointerSecondary {
                source,
                position_logical,
                modifiers,
                scene_seq,
                input_ns,
            } => UiMsg::PointerSecondary {
                source,
                position_logical,
                modifiers,
                scene_seq,
                input_ns,
            },
            ShellUiMsg::PointerHover {
                position_logical,
                source,
                modifiers,
                input_ns,
            } => UiMsg::PointerHover {
                position_logical,
                source,
                modifiers,
                input_ns,
            },
            ShellUiMsg::PopupGesture { surface, gesture, input_ns } => UiMsg::PopupGesture { surface, gesture, input_ns },
            ShellUiMsg::PopupPointerMotion {
                slot,
                generation,
                position_logical,
            } => UiMsg::PopupPointerMotion {
                slot,
                generation,
                position_logical,
            },
            ShellUiMsg::PopupPointerClick {
                slot,
                generation,
                source,
                position_logical,
                input_ns,
            } => UiMsg::PopupPointerClick {
                slot,
                generation,
                source,
                position_logical,
                input_ns,
            },
            ShellUiMsg::PopupDismissed { slot, generation } => {
                UiMsg::PopupDismissed { slot, generation }
            }
            ShellUiMsg::TransientDismissed { generation, input_ns } =>
                UiMsg::TransientDismissed { generation, input_ns },
            ShellUiMsg::Key { key, input_ns } => UiMsg::Key { key, input_ns },
            ShellUiMsg::Ime { ime, input_ns } => UiMsg::Ime { ime, input_ns },
            ShellUiMsg::WindowFocus(focused) => UiMsg::WindowFocus(focused),
            ShellUiMsg::Touch {
                id,
                phase,
                position_logical,
                press_grant,
                scene_seq,
                input_ns,
                input_seq,
            } => UiMsg::Touch {
                id,
                phase,
                position_logical,
                press_grant,
                scene_seq,
                input_ns,
                input_seq,
            },
            ShellUiMsg::Scroll {
                position_logical,
                delta_logical,
                modifiers,
                input_ns,
                input_seq,
            } => UiMsg::Scroll {
                position_logical,
                delta_logical,
                modifiers,
                input_ns,
                input_seq,
            },
        }
    }
}

pub enum UiMsg<S: Send + Sync + 'static, Q: Send + 'static> {
    Snapshot(Arc<S>),
    Viewport {
        logical_size: [u32; 2],
        scale: f64,
    },
    WindowChrome(WindowChromeState),
    Pointer {
        phase: PointerPhase,
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        press_grant: Option<PressGrant>,
        scene_seq: u64,
        input_ns: u64,
        input_seq: u64,
    },
    PointerSecondary {
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        scene_seq: u64,
        input_ns: u64,
    },
    PointerHover {
        position_logical: Option<[f32; 2]>,
        source: Option<PointerSource>,
        modifiers: KeyModifiers,
        input_ns: u64,
    },
    PopupGesture { surface: PopupSurface, gesture: PopupGesture, input_ns: u64 },
    PopupPointerMotion {
        slot: PopupSlot,
        generation: u64,
        position_logical: [f32; 2],
    },
    PopupPointerClick {
        slot: PopupSlot,
        generation: u64,
        source: PointerSource,
        position_logical: [f32; 2],
        input_ns: u64,
    },
    PopupDismissed {
        slot: PopupSlot,
        generation: u64,
    },
    TransientDismissed { generation: u64, input_ns: u64 },
    Key {
        key: KeyPress,
        input_ns: u64,
    },
    Ime {
        ime: ImeEvent,
        input_ns: u64,
    },
    WindowFocus(bool),
    ContentFocus,
    AccessibilityActivated,
    AccessibilityAction(accesskit::ActionRequest),
    Touch {
        id: u64,
        phase: PointerPhase,
        position_logical: [f32; 2],
        press_grant: Option<PressGrant>,
        scene_seq: u64,
        input_ns: u64,
        input_seq: u64,
    },
    Scroll {
        position_logical: [f32; 2],
        delta_logical: [f32; 2],
        modifiers: KeyModifiers,
        input_ns: u64,
        input_seq: u64,
    },
    ScrollSync {
        key: ScrollAreaKey,
        offset_y: f32,
    },
    ScenePresented {
        scene_seq: u64,
    },
    CompositorSettled {
        scene_seq: u64,
    },
    AnimationTick,
    FontsLoaded,
    TextureReady {
        key: TextureKey,
        texture_id: u64,
    },
    App(Q, Delivery),
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Inline,
    BeforeRender,
    AfterRender,
}

pub enum ShellCmd {
    Minimize,
    Maximize,
    Unmaximize,
    ToggleMaximize,
    SetFullscreen(bool),
    StartMove(PressGrant),
    ShowWindowMenu([f32; 2]),
    SetLogicalSize([u32; 2]),
    SetTitle(String),
    SetCursor(CursorIcon),
    OpenPopup(PopupOpenSpec),
    ClosePopup { slot: PopupSlot, generation: u64 },
    SetImeState(ImeCursorState),
    RequestClose,
    CloseWindow,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_gesture_evaluates_panel_drag_resize_scroll_and_slider_thumbs() {
        let mut t = ctk_scene::TransformTree::new();
        let tx2 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx3 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx9 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx11 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx12 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);

        let drag = DirectGestureState {
            scene_seq: 4,
            contact: DirectContact::Pointer,
            binding: DirectGestureBinding::Translate {
                transforms: ctk::DirectTransforms::Many([tx2, tx3].into()),
                origin: [100.0, 200.0],
                base_offset: [0.0, 0.0],
                axis_mask: [1.0, 0.0],
                clamp_min: [-80.0, 0.0],
                clamp_max: [80.0, 0.0],
            },
        };
        assert!(drag.evaluate(DirectContact::Touch(1), [130.0, 240.0]).is_none());
        let (ids, offset) = drag.evaluate(DirectContact::Pointer, [130.0, 240.0]).unwrap();
        assert_eq!(ids, [tx2, tx3]);
        assert_eq!(offset, [30.0, 0.0]);
        let (next_ids, next_offset) = drag.evaluate(DirectContact::Pointer, [230.0, 240.0]).unwrap();
        assert!(std::ptr::eq(ids, next_ids));
        assert_eq!(next_offset, [80.0, 0.0]);

        let scroll = DirectGestureState {
            scene_seq: 5,
            contact: DirectContact::Touch(7),
            binding: DirectGestureBinding::Scroll {
                key: ScrollAreaKey(2),
                transform_id: tx9,
                origin_y: 300.0,
                start_offset_y: 20.0,
                max_scroll_y: 120.0,
                slop_cleared: false,
            },
        };
        assert!(scroll.evaluate(DirectContact::Touch(7), [50.0, 297.0]).is_none());
        let (ids, offset) = scroll.evaluate(DirectContact::Touch(7), [50.0, 260.0]).unwrap();
        assert_eq!((ids, offset), ([tx9].as_slice(), [0.0, -60.0]));

        let h_slider = DirectGestureState {
            scene_seq: 6,
            contact: DirectContact::Touch(8),
            binding: DirectGestureBinding::SliderThumb {
                transform_id: tx11,
                track: Rect::new(100.0, 40.0, 200.0, 6.0),
                vertical: false,
            },
        };
        let (ids, offset) = h_slider.evaluate(DirectContact::Touch(8), [250.0, 43.0]).unwrap();
        assert_eq!((ids, offset), ([tx11].as_slice(), [150.0, 0.0]));

        let v_slider = DirectGestureState {
            scene_seq: 7,
            contact: DirectContact::Touch(9),
            binding: DirectGestureBinding::SliderThumb {
                transform_id: tx12,
                track: Rect::new(20.0, 100.0, 6.0, 100.0),
                vertical: true,
            },
        };
        let (ids, offset) = v_slider.evaluate(DirectContact::Touch(9), [23.0, 125.0]).unwrap();
        assert_eq!((ids, offset), ([tx12].as_slice(), [0.0, -75.0]));
    }

    #[test]
    fn direct_scroll_state_accumulates_clamps_and_respects_input_seq() {
        let mut t = ctk_scene::TransformTree::new();
        let tx14 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx15 = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let mut scrolls = DirectScrollState::default();
        scrolls.update(
            9,
            vec![
                DirectScrollTarget {
                    key: ScrollAreaKey(1),
                    transform_id: tx14,
                    viewport_rect: Rect::new(800.0, 100.0, 260.0, 400.0),
                    offset_y: 10.0,
                    max_scroll_y: 50.0,
                },
                DirectScrollTarget {
                    key: ScrollAreaKey(2),
                    transform_id: tx15,
                    viewport_rect: Rect::new(800.0, 100.0, 260.0, 400.0),
                    offset_y: 0.0,
                    max_scroll_y: 0.0,
                },
            ],
        );
        assert!(scrolls.apply_axis([100.0, 100.0], 20.0, 1).is_none());
        let first = scrolls.apply_axis([900.0, 200.0], 25.0, 10).unwrap();
        assert_eq!(first, (9, ScrollAreaKey(1), tx14, [0.0, -35.0]));
        scrolls.sync_offset(9, ScrollAreaKey(1), 15.0, 8);
        let second = scrolls.apply_axis([900.0, 200.0], 5.0, 11).unwrap();
        assert_eq!(second, (9, ScrollAreaKey(1), tx14, [0.0, -40.0]));
        scrolls.sync_offset(9, ScrollAreaKey(1), 20.0, 12);
        let third = scrolls.apply_axis([900.0, 200.0], 40.0, 13).unwrap();
        assert_eq!(third, (9, ScrollAreaKey(1), tx14, [0.0, -50.0]));
        assert!(scrolls.apply_axis([900.0, 200.0], 10.0, 14).is_none());
    }

    #[test]
    fn shell_layout_corner_radius_tracks_floating_maximized_tiled_and_fullscreen() {
        let mut layout = ShellLayout::default();
        assert_eq!(
            layout.outer_corner_radius(),
            ctk::FLOATING_WINDOW_CORNER_RADIUS
        );
        assert_eq!(layout.window_chrome().outer_corner_radius, 15.0);

        layout.maximized = true;
        assert_eq!(layout.outer_corner_radius(), 0.0);
        assert!(layout.window_chrome().maximized);
        assert_eq!(layout.window_chrome().outer_corner_radius, 0.0);

        layout.maximized = false;
        layout.tiled.left = true;
        assert_eq!(layout.outer_corner_radius(), 0.0);
        assert_eq!(layout.window_chrome().outer_corner_radius, 0.0);

        layout.tiled = TiledEdges::default();
        layout.fullscreen = true;
        assert_eq!(layout.outer_corner_radius(), 0.0);
        assert!(layout.window_chrome().fullscreen);
        assert_eq!(layout.window_chrome().outer_corner_radius, 0.0);

        layout.fullscreen = false;
        assert_eq!(layout.outer_corner_radius(), 15.0);
    }
}
