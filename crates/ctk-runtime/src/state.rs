pub use crate::pacing::{FrameTarget, PresentationClock, PresentedFrame, RefreshEstimate, UiLatchPacer};
use crate::lifecycle::{BackgroundFlush, Lifecycle, PlatformEvent};
use crate::pacing::NullPresentationClock;
use crate::platform::{BackdropSource, LoopWaker, MaybeSend, MaybeSync, PopupAck, RuntimeClock, StdMonotonicClock};
use crate::router::BackGesturePhase;
use crate::services::DropInput;
pub use ctk_loop::{ChannelSender, channel};
use arc_swap::ArcSwap;
use ctk::{
    CompositorMotionState, DirectScrollTarget, DoubleClickPolicy, ImeCursorState, ImeEvent,
    KeyModifiers, PointerPhase, PointerSource, PressGrant, ScrollAreaKey,
    ScrollFlingAnim, TiledEdges, WindowCapabilities, WindowChromeState, WindowConventions, WindowInsets, select_scrollable_index,
};
use ctk_scene::{CursorIcon, HitTestRegions, Rect, SceneTransaction, ScrollId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GesturePhase {
    Begin,
    Update,
    End,
}

pub use ctk::PopupSlot;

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

#[derive(Clone, Debug)]
pub struct PopupOpenSpec {
    pub input_region: Option<HitTestRegions>,
    pub slot: PopupSlot,
    pub generation: u64,
    pub anchor_rect: Rect,
    pub placed_origin: Option<[f32; 2]>,
    pub logical_size: [u32; 2],
    pub grab: bool,
    pub opened_input_ns: u64,
}

impl PopupOpenSpec {
    pub fn input_generation(&self) -> Option<u64> {
        self.input_region.as_ref().is_none_or(|region| !region.0.is_empty()).then_some(self.generation)
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceSize {
    Logical([u32; 2]),
    Physical([u32; 2]),
}

impl SurfaceSize {
    pub fn logical_size(self, scale: ctk::OutputScale) -> [u32; 2] {
        match self {
            Self::Logical(size) => size,
            Self::Physical(size) => scale.logical_extent(size).map(|n| n as u32),
        }
    }

    pub fn physical_extent(self, scale: ctk::OutputScale) -> [u32; 2] {
        match self {
            Self::Logical(size) => scale.physical_extent(size),
            Self::Physical(size) => size.map(|n| n.max(1)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayRotation {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

impl DisplayRotation {
    pub fn from_quarter_turns(clockwise_quarter_turns: u32) -> Self {
        [Self::R0, Self::R90, Self::R180, Self::R270][(clockwise_quarter_turns % 4) as usize]
    }

    pub fn quarter_turns(self) -> u32 {
        self as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenMetrics {
    pub extent: [u32; 2],
    pub ppi: Option<f32>,
}

impl ScreenMetrics {
    pub fn from_logical(size: [f64; 2], scale: f64) -> Option<Self> {
        let extent = size.map(|side| (side * scale).round());
        extent
            .iter()
            .all(|side| side.is_finite() && *side >= 1.0)
            .then(|| Self { extent: extent.map(|side| side as u32), ppi: None })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShellLayout {
    pub geometry_epoch: u64,
    pub size: SurfaceSize,
    pub scale: f64,
    pub refresh_hz: f64,
    pub maximized: bool,
    pub fullscreen: bool,
    pub tiled: TiledEdges,
    pub conventions: WindowConventions,
    pub capabilities: WindowCapabilities,
    pub double_click: DoubleClickPolicy,
    pub activated: bool,
    pub configured: bool,
    pub insets: WindowInsets,
    pub rotation: DisplayRotation,
    pub buffer_transform: DisplayRotation,
    pub screen: Option<ScreenMetrics>,
}

impl ShellLayout {
    pub fn logical_size(&self) -> [u32; 2] { self.size.logical_size(ctk::OutputScale::new(self.scale)) }

    pub fn physical_extent(&self) -> [u32; 2] { self.size.physical_extent(ctk::OutputScale::new(self.scale)) }

    pub fn window_chrome(&self) -> WindowChromeState {
        WindowChromeState::from_flags(
            self.maximized,
            self.fullscreen,
            self.tiled,
            self.capabilities,
        )
        .with_conventions(self.conventions)
        .with_double_click(self.double_click)
        .with_insets(self.insets)
    }

    pub fn outer_corner_radius(&self) -> f32 {
        self.window_chrome().outer_corner_radius
    }
}

impl Default for ShellLayout {
    fn default() -> Self {
        Self {
            geometry_epoch: 0,
            size: SurfaceSize::Logical([1200, 900]),
            scale: 1.0,
            refresh_hz: 60.0,
            maximized: false,
            fullscreen: false,
            tiled: TiledEdges::default(),
            conventions: WindowConventions::default(),
            capabilities: WindowCapabilities::default(),
            double_click: DoubleClickPolicy::default(),
            activated: false,
            configured: false,
            insets: WindowInsets::default(),
            rotation: DisplayRotation::R0,
            buffer_transform: DisplayRotation::R0,
            screen: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CanvasEpoch {
    pub geometry: u64,
    pub chrome: u64,
}

#[derive(Clone)]
pub(crate) struct CanvasPair {
    pub frame: Arc<Frame>,
    pub configure: SurfaceConfigure,
    pub input_ns: u64,
    pub ui_build_ns: u64,
}

impl PartialEq for CanvasPair {
    fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.frame, &other.frame) && self.configure == other.configure }
}

#[derive(Clone, Default, PartialEq)]
struct CanvasGeometryState {
    requested: CanvasEpoch,
    requested_extent: [u32; 2],
    owner: u64,
    active: bool,
    ready: Option<CanvasEpoch>,
    committed: Option<CanvasEpoch>,
    candidate: Option<Arc<CanvasPair>>,
    paired: Option<Arc<CanvasPair>>,
}

type CanvasCommitSink = Arc<dyn Fn(u64, CanvasEpoch) + Send + Sync>;
type CanvasOfferSink = Arc<dyn Fn(u64) + Send + Sync>;

#[derive(Default)]
pub struct CanvasGeometryGate {
    state: ArcSwap<CanvasGeometryState>,
    update: Mutex<()>,
    transaction: Mutex<()>,
    commit_sink: Mutex<Option<CanvasCommitSink>>,
    offer_sink: Mutex<Option<CanvasOfferSink>>,
    compositor: Mutex<Option<Arc<dyn LoopWaker>>>,
    signals: AtomicU8,
    content_frames: AtomicUsize,
}

const CANVAS_READY: u8 = 1;
const PARENT_COMMIT: u8 = 2;

pub(crate) struct ParentFrameCommit<'a> {
    gate: &'a CanvasGeometryGate,
    receipt: Option<CanvasEpoch>,
}

impl ParentFrameCommit<'_> {
    pub(crate) fn present(self, present: impl FnOnce()) {
        let _transaction = self.gate.transaction.lock().unwrap();
        present();
        if let Some(epoch) = self.receipt { self.gate.record_commit(epoch); }
    }
}

impl CanvasGeometryGate {
    fn update(&self, update: impl FnOnce(&mut CanvasGeometryState)) -> bool {
        let _lock = self.update.lock().unwrap();
        let old = self.state.load_full();
        let mut next = (*old).clone();
        update(&mut next);
        if next == *old { return false; }
        self.state.store(Arc::new(next));
        true
    }

    pub(crate) fn offer_frame(&self, pair: CanvasPair) {
        let current = self.state.load();
        let epoch = pair.frame.canvas_epoch;
        if current.requested != epoch || current.ready == current.committed && current.committed == Some(epoch)
            || current.candidate.as_ref().is_some_and(|p| p.frame.scene_seq == pair.frame.scene_seq && p.configure == pair.configure) { return; }
        drop(current);
        let mut wake_owner = 0;
        self.update(|state| {
            if state.requested == epoch && state.requested_extent == pair.configure.physical_extent()
                && state.candidate.as_ref().is_none_or(|p| p.frame.canvas_epoch == epoch)
                && pair.configure.generation == epoch.geometry && pair.frame.configure_generation == epoch.geometry
            {
                if state.active && state.candidate.is_none() {
                    wake_owner = state.owner;
                }
                state.candidate = Some(Arc::new(pair));
            }
        });
        if wake_owner != 0 && let Some(sink) = self.offer_sink.lock().unwrap().clone() { sink(wake_owner); }
    }

    pub(crate) fn pending_pair(&self) -> Option<Arc<CanvasPair>> {
        let state = self.state.load();
        (state.ready != state.committed).then(|| state.paired.clone()).flatten()
    }

    pub fn set_offer_sink(&self, sink: CanvasOfferSink) { *self.offer_sink.lock().unwrap() = Some(sink); }

    pub(crate) fn set_compositor_waker(&self, waker: Arc<dyn LoopWaker>) {
        *self.compositor.lock().unwrap() = Some(waker);
    }

    pub fn canvas_ready(&self) {
        self.signal(CANVAS_READY);
    }

    pub fn request_parent_commit(&self) {
        self.signal(PARENT_COMMIT);
    }

    pub fn content_frame_queued(&self) {
        self.content_frames.fetch_add(1, Ordering::AcqRel);
    }

    pub fn content_frames_submitted(&self, submitted: usize) {
        let before = self.content_frames.try_update(Ordering::AcqRel, Ordering::Acquire, |queued| Some(queued.saturating_sub(submitted)));
        if before.is_ok_and(|queued| queued != 0 && queued <= submitted) {
            self.signal(CANVAS_READY);
        }
    }

    pub(crate) fn content_frame_due(&self) -> bool {
        self.content_frames.load(Ordering::Acquire) != 0
    }

    fn signal(&self, signal: u8) {
        self.signals.fetch_or(signal, Ordering::AcqRel);
        if let Some(waker) = self.compositor.lock().unwrap().as_ref() {
            waker.wake();
        }
    }

    pub(crate) fn take_signals(&self) -> Option<bool> {
        let signals = self.signals.swap(0, Ordering::AcqRel);
        (signals != 0).then_some(signals & PARENT_COMMIT != 0)
    }

    pub fn request_geometry(&self, geometry: u64, extent: [u32; 2]) {
        self.update(|state| {
            if geometry > state.requested.geometry {
                state.requested.geometry = geometry;
                state.requested_extent = extent;
                state.candidate = None;
            }
        });
    }

    pub fn request_chrome(&self, chrome: u64) { self.update_chrome(chrome, false); }

    pub fn reposition_chrome(&self, chrome: u64) -> Option<u64> { self.update_chrome(chrome, true) }

    fn update_chrome(&self, chrome: u64, preserve_offer: bool) -> Option<u64> {
        let mut offered = None;
        self.update(|state| {
            if chrome <= state.requested.chrome { return; }
            state.requested.chrome = chrome;
            if preserve_offer && state.active {
                offered = state.candidate.as_ref().map(|pair| pair.frame.canvas_epoch.chrome);
            } else {
                state.candidate = None;
            }
        });
        offered
    }

    pub fn offered_chrome(&self) -> Option<u64> {
        self.state.load().candidate.as_ref().map(|pair| pair.frame.canvas_epoch.chrome)
    }

    pub fn canvas_chromes(&self) -> [Option<u64>; 2] {
        let state = self.state.load();
        [state.candidate.as_ref().map(|pair| pair.frame.canvas_epoch.chrome), state.ready.filter(|_| state.active).map(|epoch| epoch.chrome)]
    }

    pub fn requested(&self) -> CanvasEpoch { self.state.load().requested }

    pub fn register_owner(&self, owner: u64) {
        if self.state.load().owner == owner { return; }
        self.update(|state| {
            if state.owner != owner {
                state.owner = owner;
                state.active = false;
                state.candidate = None;
                state.ready = None;
                state.committed = None;
                state.paired = None;
            }
        });
    }

    pub fn set_active(&self, owner: u64, active: bool) -> bool {
        let current = self.state.load();
        if current.owner != owner || current.active == active { return false; }
        drop(current);
        self.update(|state| {
            if owner != 0 && state.owner == owner {
                if active && state.ready != state.committed && state.paired.is_none() { return; }
                state.active = active;
            }
        })
    }

    fn can_publish(state: &CanvasGeometryState, owner: u64, epoch: CanvasEpoch, extent: [u32; 2]) -> bool {
        owner != 0 && state.owner == owner
            && (!state.active || state.requested.geometry == epoch.geometry && state.ready == state.committed
                && state.committed != Some(epoch)
                && state.candidate.as_ref().is_some_and(|p| p.frame.canvas_epoch == epoch))
            && (state.requested.geometry != epoch.geometry || state.requested_extent == extent)
    }

    pub fn publish_canvas_epoch(&self, owner: u64, epoch: CanvasEpoch, extent: [u32; 2], present: impl FnOnce() -> Result<bool, String>) -> Result<bool, String> {
        let _transaction = self.transaction.lock().unwrap();
        let state = self.state.load_full();
        if !Self::can_publish(&state, owner, epoch, extent) { return Ok(false); }
        let pair = state.candidate.as_ref().filter(|p| p.frame.canvas_epoch == epoch).cloned();
        if !present()? { return Ok(false); }
        self.update(|state| {
            if state.owner == owner {
                state.ready = Some(epoch);
                state.paired = pair;
                if !state.active { state.committed = None; }
            }
        });
        Ok(true)
    }

    fn can_commit_state(state: &CanvasGeometryState, epoch: CanvasEpoch) -> bool {
        if state.ready != state.committed && state.paired.is_some() { state.ready == Some(epoch) }
        else { !state.active || state.requested == epoch && state.committed == Some(epoch) }
    }

    pub fn can_commit(&self, epoch: CanvasEpoch) -> bool {
        Self::can_commit_state(&self.state.load(), epoch)
    }

    pub fn requires_commit(&self, epoch: CanvasEpoch) -> bool {
        let state = self.state.load();
        state.ready == Some(epoch) && state.committed != Some(epoch)
    }

    pub fn can_parent_commit(&self) -> bool {
        let state = self.state.load();
        state.paired.is_none() && (!state.active || state.ready == state.committed && state.committed == Some(state.requested))
    }

    pub fn set_commit_sink(&self, sink: CanvasCommitSink) {
        *self.commit_sink.lock().unwrap() = Some(sink);
    }

    fn record_commit(&self, epoch: CanvasEpoch) {
        let mut owner = 0;
        self.update(|state| {
            if state.ready == Some(epoch) && state.committed != Some(epoch) {
                state.committed = Some(epoch);
                state.paired = None;
                state.candidate = None;
                owner = state.owner;
            }
        });
        if owner != 0 && let Some(sink) = self.commit_sink.lock().unwrap().clone() {
            sink(owner, epoch);
        }
    }

    pub fn commit_frame(&self, epoch: CanvasEpoch, present: impl FnOnce()) -> bool {
        self.commit_frame_for_pair(epoch, None, present)
    }

    pub(crate) fn commit_frame_for_pair(&self, epoch: CanvasEpoch, pair: Option<&Arc<CanvasPair>>, present: impl FnOnce()) -> bool {
        let Some((commit, ())) = self.acquire_frame_for_pair(epoch, pair, || ()) else { return false };
        commit.present(present);
        true
    }

    pub(crate) fn acquire_unpaired<T>(&self, acquire: impl FnOnce() -> T) -> (ParentFrameCommit<'_>, T) {
        (ParentFrameCommit { gate: self, receipt: None }, acquire())
    }

    pub(crate) fn acquire_frame_for_pair<T>(&self, epoch: CanvasEpoch, pair: Option<&Arc<CanvasPair>>, acquire: impl FnOnce() -> T) -> Option<(ParentFrameCommit<'_>, T)> {
        let receipt = {
            let _transaction = self.transaction.lock().unwrap();
            let state = self.state.load();
            if !Self::can_commit_state(&state, epoch) { return None; }
            if state.paired.as_ref().zip(pair).is_some_and(|(ready, pair)| !Arc::ptr_eq(ready, pair))
                || state.paired.is_some() != pair.is_some() { return None; }
            if state.active || pair.is_some() { Some(epoch) } else { state.ready }
        };
        Some((ParentFrameCommit { gate: self, receipt }, acquire()))
    }

    pub fn commit_parent_only(&self, present: impl FnOnce()) -> bool {
        let _transaction = self.transaction.lock().unwrap();
        self.commit_parent_locked(present)
    }

    pub fn try_commit_parent_only(&self, present: impl FnOnce()) -> bool {
        let Ok(_transaction) = self.transaction.try_lock() else { return false; };
        self.commit_parent_locked(present)
    }

    fn commit_parent_locked(&self, present: impl FnOnce()) -> bool {
        if !self.can_parent_commit() { return false; }
        let ready = self.state.load().ready;
        present();
        if let Some(epoch) = ready { self.record_commit(epoch); }
        true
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
    pub(crate) ui_presents: PresentCount,
    pub(crate) built_scene_seq: AtomicU64,
    pub(crate) settled_scene_seq: AtomicU64,
    pub(crate) host_textures: Mutex<Option<Arc<dyn crate::platform::HostTextureSource>>>,
    pub(crate) synced_host_textures: Mutex<HashMap<u64, u64>>,
    pub menu_popup_mapped: AtomicBool,
    pub tooltip_popup_mapped: AtomicBool,
    pub ui_parked: AtomicBool,
    pub closed: WindowClosed,
}

#[derive(Default)]
pub struct PresentCount {
    state: Mutex<Presents>,
    changed: Condvar,
}

#[derive(Default)]
struct Presents {
    count: u64,
    startup_failure: Option<String>,
}

impl PresentCount {
    pub(crate) fn record(&self) {
        self.state.lock().unwrap().count += 1;
        self.changed.notify_all();
    }

    pub(crate) fn fail_startup(&self, error: String) {
        self.state.lock().unwrap().startup_failure.get_or_insert(error);
        self.changed.notify_all();
    }

    pub fn get(&self) -> u64 {
        self.state.lock().unwrap().count
    }

    pub fn startup_failure(&self) -> Option<String> {
        self.state.lock().unwrap().startup_failure.clone()
    }

    pub fn wait_first(&self, timeout: std::time::Duration) -> bool {
        let state = self.changed.wait_timeout_while(self.state.lock().unwrap(), timeout, |state| state.count == 0 && state.startup_failure.is_none()).unwrap().0;
        state.count > 0
    }
}

#[derive(Default)]
pub struct WindowClosed {
    closed: Mutex<bool>,
    changed: Condvar,
}

impl WindowClosed {
    pub fn close(&self) {
        *self.closed.lock().unwrap() = true;
        self.changed.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.lock().unwrap()
    }

    pub fn wait(&self) {
        drop(self.changed.wait_while(self.closed.lock().unwrap(), |closed| !*closed).unwrap());
    }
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
            ui_presents: PresentCount::default(),
            built_scene_seq: AtomicU64::new(0),
            settled_scene_seq: AtomicU64::new(0),
            host_textures: Mutex::new(None),
            synced_host_textures: Mutex::new(HashMap::new()),
            menu_popup_mapped: AtomicBool::new(false),
            tooltip_popup_mapped: AtomicBool::new(false),
            ui_parked: AtomicBool::new(false),
            closed: WindowClosed::default(),
        }
    }
}

impl SharedTelemetry {
    fn take_presented_frame(&self, seq: u64) -> Option<PendingFrameMeta> {
        let mut pending = self.pending_feedback.lock().unwrap();
        let mut meta = pending.remove(&seq)?;
        pending.retain(|&queued, superseded| {
            if queued > seq {
                return true;
            }
            meta.newest_input_ns = meta.newest_input_ns.max(superseded.newest_input_ns);
            false
        });
        Some(meta)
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
        mut sync: impl FnMut(ScrollId, f32),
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
                target.offset_y = offset_y;
                sync(target.scroll_id, target.offset_y);
            }
        }
    }

    pub(crate) fn page_at(&self, scene_seq: u64, pos: [f32; 2]) -> Option<f32> {
        if self.scene_seq == 0 || self.scene_seq != scene_seq {
            return None;
        }
        let idx = select_scrollable_index(&self.targets, pos, |t| t.viewport_rect, |t| t.max_scroll_y)?;
        let target = &self.targets[idx];
        Some(target.axis.along([target.viewport_rect.width, target.viewport_rect.height]))
    }

    pub(crate) fn apply_axis(
        &mut self,
        scene_seq: u64,
        pos: [f32; 2],
        delta: [f32; 2],
        input_seq: u64,
        overscrolls: bool,
    ) -> Option<(u64, ScrollAreaKey, ScrollId, f32)> {
        if self.scene_seq == 0 || self.scene_seq != scene_seq {
            return None;
        }
        let idx = select_scrollable_index(
            &self.targets,
            pos,
            |t| t.viewport_rect,
            |t| t.max_scroll_y,
        )?;
        let target = &mut self.targets[idx];
        let range = 0.0..=target.max_scroll_y.max(0.0);
        let unclamped = target.offset_y + ctk::wheel_delta(target.axis, delta);
        if overscrolls && !(range.contains(&target.offset_y) && range.contains(&unclamped)) {
            if !range.contains(&unclamped) { target.offset_y = unclamped; }
            return None;
        }
        let next = unclamped.clamp(*range.start(), *range.end());
        if (next - target.offset_y).abs() <= 1e-4 {
            return None;
        }
        target.offset_y = next;
        if input_seq != 0 {
            let entry = self.last_input_seq.entry(target.key).or_insert(0);
            *entry = (*entry).max(input_seq);
        }
        Some((self.scene_seq, target.key, target.scroll_id, next))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerHoverSample {
    pub pos: [f32; 2],
    pub source: PointerSource,
    pub modifiers: KeyModifiers,
}

pub struct ShellOwned {
    hover: Mutex<Option<PointerHoverSample>>,
    next_input_seq: AtomicU64,
    lifecycle: AtomicU8,
    pub layout: ArcSwap<ShellLayout>,
    pub background: BackgroundFlush,
}

impl ShellOwned {
    pub fn lifecycle(&self) -> Lifecycle {
        Lifecycle::from_raw(self.lifecycle.load(Ordering::Acquire))
    }

    pub(crate) fn set_lifecycle(&self, state: Lifecycle) -> bool {
        self.lifecycle.swap(state as u8, Ordering::AcqRel) != state as u8
    }

    pub fn hover_sample(&self) -> Option<PointerHoverSample> { *self.hover.lock().unwrap() }

    pub(crate) fn remember_hover(&self, sample: Option<PointerHoverSample>) {
        *self.hover.lock().unwrap() = sample;
    }

    pub(crate) fn clear_hover_source(&self, source: PointerSource) {
        let mut hover = self.hover.lock().unwrap();
        if hover.is_some_and(|sample| sample.source == source
            || matches!((sample.source, source), (PointerSource::Mouse { .. }, PointerSource::Mouse { .. })))
        { *hover = None; }
    }

    pub(crate) fn alloc_input_seq(&self) -> u64 {
        self.next_input_seq.fetch_add(1, Ordering::Relaxed)
    }
}

#[derive(Clone, Debug, Default)]
pub struct PresentedHitSnapshot {
    pub scene_seq: u64,
    pub regions: Arc<HitTestRegions>,
    pub content_gesture: Option<Arc<dyn ctk::pointer::ContentGestureRegion>>,
    pub viewport: Option<ctk_scene::Size>,
    pub scroll_offsets: Arc<[(ScrollAreaKey, f32)]>,
    pub(crate) platform: Option<Arc<crate::ui::FramePlatform>>,
}

pub struct UiOwned {
    pub(crate) presented_hits: ArcSwap<PresentedHitSnapshot>,
    pub(crate) input_pins: Mutex<Vec<(u64, u32)>>,
    pub(crate) direct_scrolls: Mutex<DirectScrollState>,
    caption_band: Mutex<CaptionBandWatch>,
    menu_takes_input: AtomicBool,
}

#[derive(Default)]
struct CaptionBandWatch {
    band: Option<f32>,
    listener: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl UiOwned {
    pub(crate) fn publish_menu_input(&self, takes_input: bool) {
        self.menu_takes_input.store(takes_input, Ordering::Release);
    }

    pub(crate) fn menu_takes_input(&self) -> bool {
        self.menu_takes_input.load(Ordering::Acquire)
    }

    pub fn on_caption_band_change(&self, listener: Arc<dyn Fn() + Send + Sync>) {
        self.caption_band.lock().unwrap().listener = Some(listener);
    }

    fn notify_caption_band(&self, regions: &HitTestRegions) {
        let mut watch = self.caption_band.lock().unwrap();
        let Some(listener) = watch.listener.clone() else { return };
        let band = regions.caption_band();
        if std::mem::replace(&mut watch.band, band) == band {
            return;
        }
        drop(watch);
        listener();
    }

    pub fn set_hit_regions(&self, regions: HitTestRegions) {
        self.publish_presented_hits(0, regions);
    }

    pub fn publish_presented_hits(&self, scene_seq: u64, regions: HitTestRegions) {
        self.publish_presented_hits_arc(scene_seq, Arc::new(regions));
    }

    pub fn publish_presented_hits_arc(&self, scene_seq: u64, regions: Arc<HitTestRegions>) {
        let guard = self.input_pins.lock().unwrap();
        self.presented_hits
            .store(Arc::new(PresentedHitSnapshot { scene_seq, regions: Arc::clone(&regions), ..PresentedHitSnapshot::default() }));
        drop(guard);
        self.notify_caption_band(&regions);
    }

    pub fn present_frame(&self, frame: &Frame) {
        self.present_frame_sampled(frame, &frame.scene.scrolls);
    }

    pub(crate) fn present_frame_sampled(&self, frame: &Frame, scrolls: &ctk_scene::ScrollTree) -> bool {
        let sampled = || frame.direct_scroll_targets.iter().map(|target| {
            (target.key, scrolls.get(target.scroll_id).map_or(target.offset_y, |node| target.axis.along(node.offset.current())))
        });
        let unchanged = |prev: &PresentedHitSnapshot| prev.scene_seq > frame.scene_seq
            || (prev.scene_seq == frame.scene_seq && sampled().eq(prev.scroll_offsets.iter().copied()));
        if unchanged(&self.presented_hits.load()) { return false; }
        let pins = self.input_pins.lock().unwrap();
        let prev = self.presented_hits.load_full();
        if unchanged(&prev) { return false; }
        let offsets = sampled().collect::<Arc<[_]>>();
        if prev.scene_seq == frame.scene_seq {
            let mut next = (*prev).clone();
            next.scroll_offsets = offsets;
            self.presented_hits.store(Arc::new(next));
            return true;
        }
        let mut targets = frame.direct_scroll_targets.clone();
        for (target, (_, offset_y)) in targets.iter_mut().zip(offsets.iter()) { target.offset_y = *offset_y; }
        self.direct_scrolls.lock().unwrap().update(frame.scene_seq, targets);
        let regions = Arc::new(frame.scene.hit_regions.clone());
        self.presented_hits.store(Arc::new(PresentedHitSnapshot {
            scene_seq: frame.scene_seq,
            regions: Arc::clone(&regions),
            content_gesture: frame.content_gesture.clone(),
            viewport: Some(frame.scene.display_list.viewport),
            scroll_offsets: offsets,
            platform: Some(Arc::clone(&frame.platform)),
        }));
        drop(pins);
        self.notify_caption_band(&regions);
        true
    }

    pub fn pin_presented_scene_at(&self, pos: [f32; 2]) -> Option<Arc<PresentedHitSnapshot>> {
        self.route_presented_scene_at(pos, |_| ()).ok()
    }

    pub(crate) fn route_presented_scene_at<T>(&self, pos: [f32; 2], content: impl FnOnce(&PresentedHitSnapshot) -> T)
        -> Result<Arc<PresentedHitSnapshot>, T> {
        let mut pins = self.input_pins.lock().unwrap();
        let snap = self.presented_hits.load();
        if !snap.regions.opaque_at(pos) {
            return Err(content(&snap));
        }
        let seq = snap.scene_seq;
        if seq != 0 {
            if let Some((_, count)) = pins.iter_mut().find(|(s, _)| *s == seq) {
                *count = count.saturating_add(1);
            } else {
                pins.push((seq, 1));
            }
        }
        Ok(Arc::clone(&snap))
    }

    pub(crate) fn unpin_scene(&self, scene_seq: u64, count: u32) {
        if scene_seq == 0 {
            return;
        }
        let mut pins = self.input_pins.lock().unwrap();
        if let Some(pos) = pins.iter().position(|(s, _)| *s == scene_seq) {
            if pins[pos].1 <= count {
                pins.swap_remove(pos);
            } else {
                pins[pos].1 -= count;
            }
        }
    }

    pub(crate) fn presentation(&self) -> (Arc<PresentedHitSnapshot>, u64) {
        let pins = self.input_pins.lock().unwrap();
        let frame = self.presented_hits.load_full();
        let retain_from = pins.iter().map(|(seq, _)| *seq).min().unwrap_or(frame.scene_seq);
        (frame, retain_from)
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
    pub canvas_geometry: Arc<CanvasGeometryGate>,
    pub composed_chrome: Arc<ctk_render::ComposedChrome>,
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
                hover: Mutex::new(None),
                next_input_seq: AtomicU64::new(1),
                lifecycle: AtomicU8::new(Lifecycle::Active as u8),
                layout: ArcSwap::from_pointee(ShellLayout::default()),
                background: BackgroundFlush::default(),
            },
            ui: UiOwned {
                presented_hits: ArcSwap::from_pointee(PresentedHitSnapshot::default()),
                input_pins: Mutex::new(Vec::new()),
                direct_scrolls: Mutex::new(DirectScrollState::default()),
                caption_band: Mutex::default(),
                menu_takes_input: AtomicBool::new(true),
            },
            compositor: CompositorOwned {
                ui_clock,
                ui_latch: Mutex::new(UiLatchPacer::default()),
            },
            canvas_geometry: Arc::new(CanvasGeometryGate::default()),
            composed_chrome: Arc::default(),
            telemetry: Arc::new(SharedTelemetry::default()),
        }
    }

    fn with_clock(clock: Arc<dyn RuntimeClock>) -> Self {
        Self::with_clocks(clock, Arc::new(NullPresentationClock))
    }

    pub fn now_ns(&self) -> u64 {
        self.clock.now_ns()
    }

    pub fn record_vblank(&self, vblank_ns: u64, period_ns: u64) {
        self.compositor.ui_clock.observe(vblank_ns, period_ns);
    }

    pub fn record_frame_target(&self, target: FrameTarget) {
        self.compositor.ui_clock.observe_target(target);
    }

    pub fn main_frame_presented(&self, seq: u64, presented_ns: u64, refresh_ns: u64, monotonic: bool) {
        let meta = self.telemetry.take_presented_frame(seq);
        if monotonic {
            self.compositor.observe_ui_presentation(presented_ns, refresh_ns, meta.as_ref().map_or(0, |meta| meta.target_present_ns));
        }
        if let Some(meta) = meta {
            self.telemetry.window_frames.lock().unwrap().push(meta.into_sample(presented_ns));
        }
    }

    pub fn record_presented(
        &self,
        period_ns: u64,
        main: impl IntoIterator<Item = PresentedFrame>,
        popups: impl IntoIterator<Item = PresentedFrame>,
    ) {
        let mut pending = self.telemetry.pending_feedback.lock().unwrap();
        let samples: Vec<_> = main.into_iter().filter_map(|frame| pending.remove(&frame.seq).map(|meta| (frame, meta))).map(|(frame, meta)| {
            if meta.target_present_ns > 0 {
                self.compositor.ui_latch.lock().unwrap().observe_presentation(meta.target_present_ns, frame.presented_ns, period_ns);
            }
            meta.into_sample(frame.presented_ns)
        }).collect();
        drop(pending);
        if !samples.is_empty() {
            self.telemetry.window_frames.lock().unwrap().extend(samples);
        }
        let mut pending = self.telemetry.pending_popup_feedback.lock().unwrap();
        let samples: Vec<_> = popups.into_iter().filter_map(|frame| pending.remove(&frame.seq).map(|meta| PopupFrameSample {
            is_menu: meta.slot == PopupSlot::Menu,
            generation: meta.generation,
            opened_input_ns: meta.opened_input_ns,
            presented_ns: frame.presented_ns,
        })).collect();
        drop(pending);
        if !samples.is_empty() {
            self.telemetry.popup_frames.lock().unwrap().extend(samples);
        }
    }
}

impl Default for RuntimeCore {
    fn default() -> Self {
        Self::with_clock(Arc::new(StdMonotonicClock))
    }
}

pub struct SharedState<S: MaybeSend + MaybeSync + 'static> {
    pub(crate) core: Arc<RuntimeCore>,
    pub model: ModelOwned<S>,
}

impl<S: MaybeSend + MaybeSync + 'static> std::ops::Deref for SharedState<S> {
    type Target = RuntimeCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl<S: MaybeSend + MaybeSync + 'static> SharedState<S> {
    pub(crate) fn with_clocks(
        clock: Arc<dyn RuntimeClock>,
        ui_clock: Arc<dyn PresentationClock>,
    ) -> Self {
        Self {
            core: Arc::new(RuntimeCore::with_clocks(clock, ui_clock)),
            model: ModelOwned { snapshot: ArcSwap::from_pointee(None) },
        }
    }

    pub fn with_clock(clock: Arc<dyn RuntimeClock>) -> Self {
        Self::with_clocks(clock, Arc::new(NullPresentationClock))
    }

    pub fn runtime_core(&self) -> Arc<RuntimeCore> {
        Arc::clone(&self.core)
    }
}

impl<S: MaybeSend + MaybeSync + 'static> Default for SharedState<S> {
    fn default() -> Self {
        Self::with_clock(Arc::new(StdMonotonicClock))
    }
}

pub type CompSender = ChannelSender<CompMsg>;

pub type UiSender<S, Q> = ChannelSender<UiMsg<S, Q>>;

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceConfigure {
    pub generation: u64,
    pub serial: u32,
    pub size: SurfaceSize,
    pub scale: f64,
    pub resizing: bool,
    pub input_ns: u64,
    pub chrome: WindowChromeState,
}

impl SurfaceConfigure {
    pub fn logical_size(&self) -> [u32; 2] { self.size.logical_size(ctk::OutputScale::new(self.scale)) }

    pub fn physical_extent(&self) -> [u32; 2] { self.size.physical_extent(ctk::OutputScale::new(self.scale)) }

    pub fn from_layout(layout: &ShellLayout, serial: u32, resizing: bool, input_ns: u64) -> Self {
        Self { generation: layout.geometry_epoch, serial, size: layout.size,
            scale: layout.scale, resizing, input_ns, chrome: layout.window_chrome() }
    }
}

pub struct Frame {
    pub content_gesture: Option<Arc<dyn ctk::pointer::ContentGestureRegion>>,
    pub(crate) platform: Arc<crate::ui::FramePlatform>,
    pub scene_seq: u64,
    pub configure_generation: u64,
    pub canvas_epoch: CanvasEpoch,
    pub chrome_backdrop: Option<Arc<ctk_render::ChromeBackdrop>>,
    pub hides_content: bool,
    pub scene: SceneTransaction,
    pub direct_scroll_targets: Vec<DirectScrollTarget>,
}

pub enum CompMsg {
    SurfaceWorkingSpace { surface: Option<PopupSlot>, space: ctk_render::ChromeWorkingSpace, output: Option<crate::platform::PreferredOutput> },
    Configure(SurfaceConfigure),
    Scene {
        frame: Arc<Frame>,
        motion: Box<CompositorMotionState>,
        animating: bool,
        input_ns: u64,
        ui_build_ns: u64,
    },
    ScrollTo { scene_seq: u64, id: ScrollId, offset_y: f32, input_ns: u64, input_seq: u64 },
    ReleaseTexture { texture_id: u64 },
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
    Lifecycle(Lifecycle),
    SetBackdropSource(Arc<dyn BackdropSource>),
    SetHostTextures(Arc<dyn crate::platform::HostTextureSource>),
    HostTexturesChanged,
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
    PopupDetach {
        slot: PopupSlot,
        generation: u64,
    },
    Barrier(mpsc::Sender<()>),
    Shutdown,
}

pub trait ActionSink<A: MaybeSend + 'static>: MaybeSend + MaybeSync + 'static {
    fn send_action(&self, action: A);
    fn on_request_close(&self);
}

pub enum ShellUiMsg {
    Viewport(SurfaceConfigure),
    WindowChrome(WindowChromeState),
    Pointer {
        phase: PointerPhase,
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        press_grant: Option<PressGrant>,
        presentation: Option<Arc<PresentedHitSnapshot>>,
        input_ns: u64,
        input_seq: u64,
    },
    PointerSecondary {
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        presentation: Option<Arc<PresentedHitSnapshot>>,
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
        key: ctk::KeyEvent,
        input_ns: u64,
    },
    Back { input_ns: u64 },
    BackGesture { phase: BackGesturePhase, input_ns: u64 },
    Ime {
        ime: ImeEvent,
        input_ns: u64,
    },
    Drop {
        input: DropInput,
        presentation: Option<Arc<PresentedHitSnapshot>>,
    },
    WindowFocus(bool),
    Platform(PlatformEvent),
    Scroll {
        presentation: Option<Arc<PresentedHitSnapshot>>,
        position_logical: [f32; 2],
        delta_logical: [f32; 2],
        gesture: ctk::ScrollGesture,
        modifiers: KeyModifiers,
        input_ns: u64,
        input_seq: u64,
    },
}

#[cfg(not(target_arch = "wasm32"))]
type ShellUiSend = Arc<dyn Fn(ShellUiMsg) + Send + Sync>;
#[cfg(target_arch = "wasm32")]
type ShellUiSend = Arc<dyn Fn(ShellUiMsg)>;

#[derive(Clone)]
pub struct ShellUiSender {
    send_fn: ShellUiSend,
}

impl ShellUiSender {
    pub fn from_ui_tx<S: MaybeSend + MaybeSync + 'static, Q: MaybeSend + 'static>(
        tx: UiSender<S, Q>,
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

impl<S: MaybeSend + MaybeSync + 'static, Q: MaybeSend + 'static> From<ShellUiMsg> for UiMsg<S, Q>
{
    fn from(msg: ShellUiMsg) -> Self {
        match msg {
            ShellUiMsg::Viewport(configure) => UiMsg::Viewport(configure),
            ShellUiMsg::WindowChrome(c) => UiMsg::WindowChrome(c),
            ShellUiMsg::Pointer {
                phase,
                source,
                position_logical,
                modifiers,
                press_grant,
                presentation,
                input_ns,
                input_seq,
            } => UiMsg::Pointer {
                phase,
                source,
                position_logical,
                modifiers,
                press_grant,
                presentation,
                input_ns,
                input_seq,
            },
            ShellUiMsg::PointerSecondary {
                source,
                position_logical,
                modifiers,
                presentation,
                input_ns,
            } => UiMsg::PointerSecondary {
                source,
                position_logical,
                modifiers,
                presentation,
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
            ShellUiMsg::Back { input_ns } => UiMsg::Back { input_ns },
            ShellUiMsg::BackGesture { phase, input_ns } => UiMsg::BackGesture { phase, input_ns },
            ShellUiMsg::Ime { ime, input_ns } => UiMsg::Ime { ime, input_ns },
            ShellUiMsg::Drop { input, presentation } => UiMsg::Drop { input, presentation },
            ShellUiMsg::WindowFocus(focused) => UiMsg::WindowFocus(focused),
            ShellUiMsg::Platform(event) => UiMsg::Platform(event),
            ShellUiMsg::Scroll {
                presentation,
                position_logical,
                delta_logical,
                gesture,
                modifiers,
                input_ns,
                input_seq,
            } => UiMsg::Scroll {
                pins: u32::from(presentation.as_ref().is_some_and(|p| p.scene_seq != 0)),
                presentation,
                position_logical,
                delta_logical,
                gesture,
                modifiers,
                input_ns,
                input_seq,
            },
        }
    }
}

pub enum UiMsg<S: MaybeSend + MaybeSync + 'static, Q: MaybeSend + 'static> {
    Snapshot(Arc<S>),
    Viewport(SurfaceConfigure),
    WindowChrome(WindowChromeState),
    Pointer {
        phase: PointerPhase,
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        press_grant: Option<PressGrant>,
        presentation: Option<Arc<PresentedHitSnapshot>>,
        input_ns: u64,
        input_seq: u64,
    },
    PointerSecondary {
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        presentation: Option<Arc<PresentedHitSnapshot>>,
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
        key: ctk::KeyEvent,
        input_ns: u64,
    },
    Back { input_ns: u64 },
    BackGesture { phase: BackGesturePhase, input_ns: u64 },
    Ime {
        ime: ImeEvent,
        input_ns: u64,
    },
    PasteText {
        node: accesskit::NodeId,
        text: String,
    },
    Drop {
        input: DropInput,
        presentation: Option<Arc<PresentedHitSnapshot>>,
    },
    WindowFocus(bool),
    Platform(PlatformEvent),
    ContentFocus,
    AccessibilityActivated,
    AccessibilityAction(accesskit::ActionRequest),
    Scroll {
        presentation: Option<Arc<PresentedHitSnapshot>>,
        pins: u32,
        position_logical: [f32; 2],
        delta_logical: [f32; 2],
        gesture: ctk::ScrollGesture,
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
    TextureReleased { texture_id: u64 },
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
    SetCursor(ctk::CursorDecision),
    OpenPopup(PopupOpenSpec),
    ClosePopup { slot: PopupSlot, generation: u64 },
    SetImeState(ImeCursorState),
    BackUnhandled,
    SetBackNavigable(bool),
    RequestClose,
    CloseWindow,
    SetUnsavedWork(bool),
}

#[cfg(test)]
pub(crate) fn push_test_scroll(tree: &mut ctk_scene::ScrollTree, transform: ctk_scene::TransformId) -> ScrollId {
    tree.push(ctk_scene::ScrollNode { transform, offset: Default::default(),
        content_size: ctk_scene::Size::new(200., 400.), viewport_size: ctk_scene::Size::new(200., 200.) })
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::*;

    pub fn offer_scene(gate: &CanvasGeometryGate, cfg: SurfaceConfigure, epoch: CanvasEpoch, seq: u64, scene: SceneTransaction) -> Arc<Frame> {
        let frame = Arc::new(Frame { content_gesture: None, scene_seq: seq, configure_generation: cfg.generation, canvas_epoch: epoch, chrome_backdrop: None, hides_content: false,
            scene, platform: Arc::default(), direct_scroll_targets: Vec::new() });
        gate.offer_frame(CanvasPair { frame: frame.clone(), configure: cfg, input_ns: 0, ui_build_ns: 0 });
        frame
    }

    pub fn present_published(gate: &CanvasGeometryGate) -> Option<Arc<Frame>> {
        let pair = gate.pending_pair()?;
        gate.commit_frame_for_pair(pair.frame.canvas_epoch, Some(&pair), || {}).then(|| pair.frame.clone())
    }
}

#[cfg(test)]
pub(crate) fn offer_test_pair(gate: &CanvasGeometryGate, epoch: CanvasEpoch, cfg: SurfaceConfigure, scene_seq: u64) -> Arc<Frame> {
    let size = ctk_scene::Size::new(cfg.logical_size()[0] as f32, cfg.logical_size()[1] as f32);
    test_support::offer_scene(gate, cfg, epoch, scene_seq, SceneTransaction::empty(size, cfg.scale as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logical_screen_size_becomes_the_device_pixel_extent_the_new_drawing_fits() {
        assert_eq!(ScreenMetrics::from_logical([390.0, 844.0], 3.0), Some(ScreenMetrics { extent: [1170, 2532], ppi: None }));
        assert_eq!(ScreenMetrics::from_logical([1440.0, 900.0], 1.25), Some(ScreenMetrics { extent: [1800, 1125], ppi: None }));
        assert_eq!(ScreenMetrics::from_logical([0.0, 900.0], 2.0), None);
        assert_eq!(ScreenMetrics::from_logical([f64::NAN, 900.0], 2.0), None);
    }

    #[test]
    fn canvas_epoch_barrier_commits_only_the_matching_native_pair() {
        let gate = CanvasGeometryGate::default();
        let receipts = Arc::new(Mutex::new(Vec::new()));
        let result = receipts.clone();
        gate.set_commit_sink(Arc::new(move |owner, epoch| result.lock().unwrap().push((owner, epoch))));
        let offers = Arc::new(Mutex::new(Vec::new()));
        let offered = offers.clone();
        gate.set_offer_sink(Arc::new(move |owner| offered.lock().unwrap().push(owner)));
        let cfg = |generation, logical_size| SurfaceConfigure { generation, serial: generation as u32, size: SurfaceSize::Logical(logical_size), scale: 1., resizing: false, input_ns: 0, chrome: ctk::WindowChromeState::default() };
        let first = CanvasEpoch { geometry: 1, chrome: 1 };
        let second = CanvasEpoch { geometry: 2, chrome: 1 };
        let skipped = CanvasEpoch { geometry: 2, chrome: 2 };
        let third = CanvasEpoch { geometry: 3, chrome: 3 };
        gate.request_geometry(1, [640, 480]);
        gate.request_chrome(1);
        gate.register_owner(9);
        assert!(gate.commit_frame(first, || {}));
        assert!(receipts.lock().unwrap().is_empty());
        assert!(gate.publish_canvas_epoch(9, first, [640, 480], || Ok(true)).unwrap());
        assert!(gate.commit_frame(first, || {}));
        assert_eq!(&*receipts.lock().unwrap(), &[(9, first)]);
        gate.set_active(9, true);
        gate.request_geometry(2, [1280, 960]);
        assert!(!gate.commit_frame(first, || panic!("old frame admitted")));
        assert!(!gate.commit_frame(second, || panic!("child not ready")));
        assert!(!gate.commit_parent_only(|| panic!("pending child geometry exposed")));
        assert!(!gate.publish_canvas_epoch(9, second, [1280, 960], || panic!("missing parent frame")).unwrap());
        let frame = offer_test_pair(&gate, second, cfg(2, [1280, 960]), 2);
        assert!(!gate.publish_canvas_epoch(8, second, [1280, 960], || panic!("retired child admitted")).unwrap());
        assert!(gate.publish_canvas_epoch(9, second, [1280, 960], || {
            assert!(!gate.try_commit_parent_only(|| panic!("shell committed an in-flight child")));
            gate.request_chrome(2);
            Ok(true)
        }).unwrap());
        let paired = gate.pending_pair().unwrap();
        assert!(Arc::ptr_eq(&paired.frame, &frame));
        assert_eq!(paired.configure.generation, 2);
        offer_test_pair(&gate, skipped, cfg(2, [1280, 960]), 3);
        gate.request_geometry(3, [1400, 1000]);
        gate.request_chrome(3);
        offer_test_pair(&gate, third, cfg(3, [1400, 1000]), 4);
        assert!(Arc::ptr_eq(&gate.pending_pair().unwrap().frame, &frame));
        assert!(!gate.commit_frame(third, || panic!("unpublished successor admitted")));
        assert!(!gate.commit_parent_only(|| panic!("unpaired child exposed")));
        assert!(!gate.publish_canvas_epoch(9, third, [1400, 1000], || panic!("new target acquired while held")).unwrap());
        assert!(gate.commit_frame_for_pair(second, Some(&paired), || {}));
        assert!(gate.pending_pair().is_none());
        assert!(!gate.commit_frame_for_pair(second, Some(&paired), || panic!("retired pair admitted")));
        assert!(!gate.publish_canvas_epoch(9, skipped, [1280, 960], || panic!("never staged request replayed")).unwrap());
        assert!(!gate.publish_canvas_epoch(9, third, [1400, 1000], || panic!("an offer outlived its parent slot")).unwrap());
        let newest = offer_test_pair(&gate, third, cfg(3, [1400, 1000]), 4);
        assert!(!gate.publish_canvas_epoch(9, third, [640, 480], || panic!("wrong crop admitted")).unwrap());
        assert!(gate.publish_canvas_epoch(9, third, [1400, 1000], || Ok(true)).unwrap());
        let paired = gate.pending_pair().unwrap();
        assert!(Arc::ptr_eq(&paired.frame, &newest));
        assert!(gate.commit_frame_for_pair(third, Some(&paired), || {}));
        assert!(!gate.publish_canvas_epoch(9, third, [1400, 1000], || panic!("committed epoch staged twice")).unwrap());
        assert!(gate.state.load().candidate.is_none());
        assert_eq!(&*receipts.lock().unwrap(), &[(9, first), (9, second), (9, third)]);
        assert_eq!(&*offers.lock().unwrap(), &[9, 9, 9, 9]);
        gate.register_owner(0);
        assert!(gate.commit_parent_only(|| {}));
        assert!(gate.commit_frame(third, || {}));
    }

    #[test]
    fn content_frames_stay_due_until_the_last_queued_one_is_submitted_and_then_wake_the_ui() {
        let gate = CanvasGeometryGate::default();
        assert!(!gate.content_frame_due());
        gate.content_frame_queued();
        gate.content_frame_queued();
        assert!(gate.content_frame_due());
        gate.content_frames_submitted(1);
        assert!(gate.content_frame_due(), "a second queued stroke frame keeps the UI yielding");
        assert_eq!(gate.take_signals(), None);
        gate.content_frames_submitted(1);
        assert!(!gate.content_frame_due());
        assert_eq!(gate.take_signals(), Some(false), "the last submission wakes the UI frame that yielded");
        gate.content_frames_submitted(1);
        assert!(!gate.content_frame_due());
        assert_eq!(gate.take_signals(), None, "a report without a queued frame neither underflows nor wakes");
    }

    #[test]
    fn w2_a_slow_ui_acquire_does_not_delay_a_canvas_present() {
        let gate = Arc::new(CanvasGeometryGate::default());
        let epoch = |chrome| CanvasEpoch { geometry: 1, chrome };
        let extent = [640, 480];
        gate.request_geometry(1, extent);
        gate.register_owner(9);
        gate.request_chrome(1);
        assert!(gate.publish_canvas_epoch(9, epoch(1), extent, || Ok(true)).unwrap());
        assert!(gate.commit_frame(epoch(1), || {}));
        gate.request_chrome(2);
        let (admitted, published) = gate.acquire_frame_for_pair(epoch(1), None, || {
            let (tx, rx) = std::sync::mpsc::channel();
            let canvas = Arc::clone(&gate);
            std::thread::spawn(move || {
                let _ = tx.send(canvas.publish_canvas_epoch(9, epoch(2), extent, || Ok(true)));
            });
            rx.recv_timeout(std::time::Duration::from_secs(5))
        }).expect("the UI frame is admitted");
        admitted.present(|| {});
        assert!(matches!(published, Ok(Ok(true))), "the canvas present waited on the UI acquire: {published:?}");
        assert!(gate.requires_commit(epoch(2)));
    }

    #[test]
    fn superseded_divider_frames_leave_a_parent_image_for_the_released_edge() {
        use std::cell::Cell;
        let gate = CanvasGeometryGate::default();
        let epoch = |chrome| CanvasEpoch { geometry: 1, chrome };
        let images = Cell::new(2);
        let acquire = || {
            let available = images.get();
            assert!(available > 0, "parent swapchain exhausted");
            images.set(available - 1);
        };
        let present = || images.set(images.get() + 1);
        let cfg = SurfaceConfigure {
            generation: 1, serial: 1, size: SurfaceSize::Logical([640, 480]), scale: 1.0,
            resizing: false, input_ns: 0, chrome: ctk::WindowChromeState::default(),
        };
        gate.request_geometry(1, cfg.physical_extent());
        gate.register_owner(9);
        gate.request_chrome(1);
        assert!(gate.publish_canvas_epoch(9, epoch(1), cfg.physical_extent(), || Ok(true)).unwrap());
        assert!(gate.commit_frame(epoch(1), || {}));
        assert!(gate.set_active(9, true));

        for revision in 1..=4 {
            let (admitted, ()) = gate.acquire_frame_for_pair(epoch(revision), None, || {
                acquire();
                gate.request_chrome(revision + 1);
            }).expect("an acquired image must keep its admitted frame");
            admitted.present(present);
            assert!(gate.acquire_frame_for_pair(epoch(revision), None, acquire).is_none());
            assert_eq!(images.get(), 2, "a retired frame consumed an image");

            let next = epoch(revision + 1);
            offer_test_pair(&gate, next, cfg, revision + 1);
            assert!(gate.publish_canvas_epoch(9, next, cfg.physical_extent(), || Ok(true)).unwrap());
            let pair = gate.pending_pair().unwrap();
            let (admitted, ()) = gate.acquire_frame_for_pair(next, Some(&pair), acquire).unwrap();
            admitted.present(present);
        }
        assert_eq!(images.get(), 2);
        assert!(gate.pending_pair().is_none());
        assert!(gate.can_parent_commit());
    }

    #[test]
    fn a_new_geometry_or_appearance_cancels_an_unpublished_motion_offer() {
        let cfg = SurfaceConfigure { generation: 1, serial: 1, size: SurfaceSize::Logical([640, 480]), scale: 1.,
            resizing: false, input_ns: 0, chrome: Default::default() };
        let first = CanvasEpoch { geometry: 1, chrome: 1 };
        for resize in [false, true] {
            let gate = CanvasGeometryGate::default();
            gate.register_owner(7);
            gate.set_active(7, true);
            gate.request_geometry(1, cfg.physical_extent());
            gate.request_chrome(1);
            offer_test_pair(&gate, first, cfg, 1);
            assert_eq!(gate.reposition_chrome(2), Some(1));
            if resize { gate.request_geometry(2, [800, 600]); } else { gate.request_chrome(3); }
            assert!(gate.offered_chrome().is_none());
            assert!(!gate.publish_canvas_epoch(7, first, cfg.physical_extent(), || panic!("obsolete child")).unwrap());
            assert!(gate.pending_pair().is_none());
        }
    }

    #[test]
    fn superseded_divider_frames_publish_every_acquired_child_image() {
        use std::cell::Cell;

        let gate = CanvasGeometryGate::default();
        let epoch = |chrome| CanvasEpoch { geometry: 1, chrome };
        let cfg = SurfaceConfigure {
            generation: 1, serial: 1, size: SurfaceSize::Logical([640, 480]), scale: 1.0,
            resizing: false, input_ns: 0, chrome: ctk::WindowChromeState::default(),
        };
        gate.request_geometry(1, cfg.physical_extent());
        gate.register_owner(9);
        gate.set_active(9, true);
        gate.request_chrome(1);

        let available = Cell::new(2_u32);
        let mut committed = Vec::new();
        for revision in 1..=4 {
            offer_test_pair(&gate, epoch(revision), cfg, revision);
            let acquire = || {
                let acquired = available.get() > 0;
                if acquired { available.set(available.get() - 1); }
                if revision < 4 {
                    gate.request_chrome(revision + 1);
                    offer_test_pair(&gate, epoch(revision + 1), cfg, revision + 1);
                }
                acquired
            };
            gate.publish_canvas_epoch(9, epoch(revision), cfg.physical_extent(), || Ok(acquire())).unwrap();
            if let Some(pair) = gate.pending_pair() {
                assert_eq!(pair.frame.canvas_epoch, epoch(revision));
                assert!(gate.commit_frame_for_pair(epoch(revision), Some(&pair), || {
                    available.set(available.get() + 1);
                    committed.push(revision);
                }));
            }
        }
        assert_eq!(committed, [1, 2, 3, 4], "an acquired child image must reach its own parent frame");
        assert_eq!(available.get(), 2);
        assert!(gate.can_parent_commit());
        assert!(gate.pending_pair().is_none());
    }

    #[test]
    fn direct_scroll_state_accumulates_clamps_wheels_passes_overdrag_and_respects_input_seq() {
        let mut t = ctk_scene::ScrollTree::new();
        let tx14 = push_test_scroll(&mut t, ctk_scene::TransformId::ROOT);
        let tx15 = push_test_scroll(&mut t, ctk_scene::TransformId::ROOT);
        let mut scrolls = DirectScrollState::default();
        scrolls.update(
            9,
            vec![
                DirectScrollTarget {
                    key: ScrollAreaKey(1),
                    scroll_id: tx14,
                    viewport_rect: Rect::new(800.0, 100.0, 260.0, 400.0),
                    offset_y: 10.0,
                    max_scroll_y: 50.0, axis: ctk::GestureAxis::Vertical,
                },
                DirectScrollTarget {
                    key: ScrollAreaKey(2),
                    scroll_id: tx15,
                    viewport_rect: Rect::new(800.0, 100.0, 260.0, 400.0),
                    offset_y: 0.0,
                    max_scroll_y: 0.0, axis: ctk::GestureAxis::Vertical,
                },
            ],
        );
        assert!(scrolls.apply_axis(9, [100.0, 100.0], [0.0, 20.0], 1, false).is_none());
        let first = scrolls.apply_axis(9, [900.0, 200.0], [0.0, 25.0], 10, false).unwrap();
        assert_eq!(first, (9, ScrollAreaKey(1), tx14, 35.0));
        scrolls.sync_offset(9, ScrollAreaKey(1), 15.0, 8, |_, _| panic!("stale input"));
        let second = scrolls.apply_axis(9, [900.0, 200.0], [0.0, 5.0], 11, false).unwrap();
        assert_eq!(second, (9, ScrollAreaKey(1), tx14, 40.0));
        scrolls.sync_offset(9, ScrollAreaKey(1), 20.0, 12, |_, offset| assert_eq!(offset, 20.0));
        let third = scrolls.apply_axis(9, [900.0, 200.0], [0.0, 40.0], 13, false).unwrap();
        assert_eq!(third, (9, ScrollAreaKey(1), tx14, 50.0));
        assert!(scrolls.apply_axis(9, [900.0, 200.0], [0.0, 10.0], 14, false).is_none());
        let mut sent = Vec::new();
        scrolls.sync_offset(9, ScrollAreaKey(1), 68.0, 15, |_, offset| sent.push(offset));
        scrolls.sync_offset(9, ScrollAreaKey(1), -24.0, 16, |_, offset| sent.push(offset));
        assert_eq!(sent, [68.0, -24.0], "a scroll view's resisted overdrag reaches the compositor as the view shows it");
        assert!(scrolls.apply_axis(9, [900.0, 200.0], [0.0, 4.0], 17, true).is_none(), "a touchpad scroll from an overdrag stays with the scroll view");
        let wheel = scrolls.apply_axis(9, [900.0, 200.0], [0.0, 4.0], 17, false).unwrap();
        assert_eq!(wheel.3, 0.0, "a wheel scroll from an overdrag lands inside the range");
        assert_eq!(scrolls.apply_axis(9, [900.0, 200.0], [0.0, 30.0], 18, true).map(|applied| applied.3), Some(30.0));
        assert!(scrolls.apply_axis(9, [900.0, 200.0], [0.0, 30.0], 19, true).is_none(), "a touchpad scroll past the edge stays with the scroll view");
        assert!(scrolls.apply_axis(9, [900.0, 200.0], [0.0, 15.0], 20, true).is_none(), "and so does the rest of its stream, before the view reports back");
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

#[cfg(test)]
mod window_closed_tests {
    use super::WindowClosed;
    use std::sync::Arc;

    #[test]
    fn l10_a_wait_for_the_window_returns_once_any_thread_closes_it_and_stays_closed() {
        let closed = Arc::new(WindowClosed::default());
        assert!(!closed.is_closed());
        let waiter = std::thread::spawn({
            let closed = Arc::clone(&closed);
            move || { closed.wait(); closed.is_closed() }
        });
        closed.close();
        assert!(waiter.join().unwrap(), "the waiter wakes to a closed window");
        closed.wait();
        assert!(closed.is_closed(), "a closed window stays closed");
    }
}

#[cfg(test)]
mod present_count_tests {
    use super::PresentCount;
    use std::sync::Arc;

    #[test]
    fn p8_4_waiting_for_the_first_present_wakes_on_the_present_and_times_out_without_one() {
        let presents = Arc::new(PresentCount::default());
        assert!(!presents.wait_first(std::time::Duration::ZERO), "no present yet");
        let waiter = std::thread::spawn({
            let presents = Arc::clone(&presents);
            move || presents.wait_first(std::time::Duration::from_secs(30))
        });
        presents.record();
        assert!(waiter.join().unwrap(), "the first present wakes the waiter");
        assert_eq!(presents.get(), 1);
    }

    #[test]
    fn a_startup_failure_wakes_the_first_present_waiter_with_its_message() {
        let presents = Arc::new(PresentCount::default());
        let waiter = std::thread::spawn({
            let presents = Arc::clone(&presents);
            move || presents.wait_first(std::time::Duration::from_secs(30))
        });
        presents.fail_startup("No GPU".into());
        presents.fail_startup("Later failure".into());
        assert!(!waiter.join().unwrap(), "a failed startup never presents");
        assert_eq!(presents.startup_failure().as_deref(), Some("No GPU"), "the first failure is kept");
    }
}
