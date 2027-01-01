pub use crate::pacing::{FrameTarget, PresentationClock, PresentedFrame, RefreshEstimate, UiLatchPacer};
use crate::lifecycle::{BackgroundFlush, Lifecycle, PlatformEvent};
use crate::pacing::NullPresentationClock;
use crate::platform::{HostFrame, LoopWaker, MaybeSend, MaybeSync, PopupAck, RuntimeClock, StdMonotonicClock};
use crate::router::BackGesturePhase;
use crate::services::DropInput;
pub use ctk_loop::{ChannelSender, channel};
use arc_swap::ArcSwap;
use ctk::{
    CompositorMotionState, DirectScrollTarget, DisplayDensity, DoubleClickPolicy, ImeCursorState, ImeEvent,
    KeyModifiers, PointerPhase, PointerSource, PressGrant, ScrollAreaKey,
    ScrollFlingAnim, TiledEdges, WindowCapabilities, WindowChromeState, WindowConventions, WindowInsets, select_scrollable_index,
};
use ctk_scene::{CursorIcon, HitTestRegions, Rect, SceneTransaction, ScrollId, TransformId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GesturePhase {
    Begin,
    Update,
    End,
    Cancel,
}

pub use ctk::PopupSlot;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PopupGesture {
    Scroll { pos: [f32; 2], delta_y: f32 },
    Touch { source: PointerSource, phase: PointerPhase, row: Option<usize>, pos: [f32; 2], palm: ctk::PalmTouch },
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

    pub fn delta_to(self, next: Self) -> u32 {
        (next.quarter_turns() + 4 - self.quarter_turns()) % 4
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenMetrics {
    pub extent: [u32; 2],
    pub ppi: Option<f32>,
    pub physical_ppi: Option<f32>,
}

impl ScreenMetrics {
    pub fn from_logical(size: [f64; 2], scale: f64) -> Option<Self> {
        let extent = size.map(|side| (side * scale).round());
        extent
            .iter()
            .all(|side| side.is_finite() && *side >= 1.0)
            .then(|| Self { extent: extent.map(|side| side as u32), ppi: None, physical_ppi: None })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShellLayout {
    pub geometry_epoch: u64,
    pub turned_at: u64,
    pub size: SurfaceSize,
    pub scale: f64,
    pub refresh_hz: f64,
    pub maximized: bool,
    pub fullscreen: bool,
    pub browser_fullscreen: bool,
    pub tiled: TiledEdges,
    pub conventions: WindowConventions,
    pub capabilities: WindowCapabilities,
    pub double_click: DoubleClickPolicy,
    pub display_density: DisplayDensity,
    pub activated: bool,
    pub configured: bool,
    pub insets: WindowInsets,
    pub display_id: u64,
    pub rotation: Option<DisplayRotation>,
    pub screen: Option<ScreenMetrics>,
}

impl ShellLayout {
    pub fn logical_size(&self) -> [u32; 2] { self.size.logical_size(ctk::OutputScale::new(self.scale)) }

    pub fn physical_extent(&self) -> [u32; 2] { self.size.physical_extent(ctk::OutputScale::new(self.scale)) }

    pub fn quarter_turns_since(&self, prev: &Self) -> u32 {
        if self.display_id != prev.display_id {
            return 0;
        }
        match (prev.rotation, self.rotation) {
            (Some(from), Some(to)) => from.delta_to(to),
            _ => 0,
        }
    }

    pub fn next_turned_at(&self, prev: &Self) -> (bool, u64) {
        let initial = !prev.configured && prev.geometry_epoch == 0;
        let turned = !initial && (prev.display_id != self.display_id || prev.rotation != self.rotation);
        let scale_changed = !initial && ctk::OutputScale::new(prev.scale) != ctk::OutputScale::new(self.scale);
        let base = prev.turned_at.max(self.turned_at);
        let turned_at = if turned || scale_changed {
            base.max(self.geometry_epoch)
        } else {
            base
        };
        (turned, turned_at)
    }

    pub fn window_chrome(&self) -> WindowChromeState {
        WindowChromeState::from_flags(
            self.maximized,
            self.fullscreen || self.browser_fullscreen,
            self.tiled,
            self.capabilities,
        )
        .with_conventions(self.conventions)
        .with_double_click(self.double_click)
        .with_display_density(self.display_density)
        .with_insets(self.insets)
    }

    pub fn outer_corner_radius(&self) -> f32 {
        self.window_chrome().outer_corner_radius
    }

    pub fn palm_geometry(&self) -> ctk::PalmGeometry {
        let pt_per_mm = self.screen.and_then(|s| s.physical_ppi)
            .filter(|ppi| ppi.is_finite() && *ppi > 0.0 && self.scale.is_finite() && self.scale > 0.0)
            .map(|ppi| ppi / 25.4 / self.scale as f32);
        ctk::PalmGeometry::new(self.logical_size().map(|n| n as f32), pt_per_mm)
    }
}

impl Default for ShellLayout {
    fn default() -> Self {
        Self {
            geometry_epoch: 0,
            turned_at: 0,
            size: SurfaceSize::Logical([1200, 900]),
            scale: 1.0,
            refresh_hz: 60.0,
            maximized: false,
            fullscreen: false,
            browser_fullscreen: false,
            tiled: TiledEdges::default(),
            conventions: WindowConventions::default(),
            capabilities: WindowCapabilities::default(),
            double_click: DoubleClickPolicy::default(),
            display_density: DisplayDensity::DEFAULT,
            activated: false,
            configured: false,
            insets: WindowInsets::default(),
            display_id: 0,
            rotation: Some(DisplayRotation::R0),
            screen: None,
        }
    }
}

#[derive(Default)]
pub struct CanvasGeometryGate {
    compositor: Mutex<Option<Arc<dyn LoopWaker>>>,
    content_ready: AtomicBool,
    content_starting: AtomicBool,
    content_frames: AtomicUsize,
}

impl CanvasGeometryGate {
    pub(crate) fn set_compositor_waker(&self, waker: Arc<dyn LoopWaker>) {
        *self.compositor.lock().unwrap() = Some(waker);
    }

    fn wake_compositor(&self) {
        self.content_ready.store(true, Ordering::Release);
        if let Some(waker) = self.compositor.lock().unwrap().as_ref() { waker.wake(); }
    }

    pub fn set_content_starting(&self, starting: bool) {
        if !self.content_starting.swap(starting, Ordering::AcqRel) && starting && self.content_frames.load(Ordering::Acquire) != 0 {
            self.wake_compositor();
        }
    }

    pub fn content_frame_queued(&self) {
        self.content_frames.fetch_add(1, Ordering::AcqRel);
    }

    pub fn content_frames_submitted(&self, submitted: usize) {
        let before = self.content_frames.try_update(Ordering::AcqRel, Ordering::Acquire, |queued| Some(queued.saturating_sub(submitted)));
        if before.is_ok_and(|queued| queued != 0 && queued <= submitted) {
            self.wake_compositor();
        }
    }

    pub(crate) fn content_frame_due(&self) -> bool {
        !self.content_starting.load(Ordering::Acquire) && self.content_frames.load(Ordering::Acquire) != 0
    }

    pub(crate) fn take_content_ready(&self) -> bool {
        self.content_ready.swap(false, Ordering::AcqRel)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct MenuFrameVisual {
    pub generation: Option<u64>,
    pub rows_id: Option<u64>,
    pub revision: u64,
    pub visible: bool,
    pub exiting: bool,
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
    pub(crate) menu_visual: Option<MenuFrameVisual>,
}

impl PendingFrameMeta {
    pub fn into_sample(self, presented_ns: u64, presented_feedback: bool) -> WindowFrameSample {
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
            presented_feedback,
            menu_visual: self.menu_visual,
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
    pub presented_feedback: bool,
    pub menu_visual: Option<MenuFrameVisual>,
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
    pub tooltip_popup_mapped: AtomicBool,
    pub ui_parked: AtomicBool,
    pub closed: WindowClosed,
}

impl SharedTelemetry {
    pub fn host_textures_settled(&self) -> bool {
        let Some(source) = self.host_textures.lock().unwrap().clone() else {
            return true;
        };
        let current = source.revisions();
        let synced = self.synced_host_textures.lock().unwrap();
        synced.len() == current.len()
            && current.iter().all(|(id, revision)| synced.get(id) == Some(revision))
    }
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

#[derive(Clone, Debug, PartialEq)]
pub struct EditorEdgeBack {
    pub insets: [f32; 2],
    pub blocked: Vec<ctk_scene::Rect>,
    pub policy: ctk::GesturePolicy,
}

#[derive(Clone, Debug, Default)]
pub struct PresentedHitSnapshot {
    pub scene_seq: u64,
    pub sample_seq: u64,
    pub presentation_id: u64,
    pub regions: Arc<HitTestRegions>,
    pub content_gesture: Option<Arc<dyn ctk::pointer::ContentGestureRegion>>,
    pub editor_edge_back: Option<EditorEdgeBack>,
    pub viewport: Option<ctk_scene::Size>,
    pub geometry_generation: u64,
    pub scroll_offsets: Arc<[ctk::PresentedScroll]>,
    pub scroll_hits: Arc<[(ScrollId, ctk_scene::Rect, [f32; 2])]>,
    pub transform_offsets: Arc<[(TransformId, [f32; 2])]>,
    pub(crate) platform: Option<Arc<crate::ui::FramePlatform>>,
}

impl PresentedHitSnapshot {
    pub fn opaque_hit_at(&self, pos: [f32; 2], is_touch: bool) -> Option<&ctk_scene::HitRegion> {
        self.regions.opaque_hit_sampled(pos, is_touch, &self.scroll_hits, &self.transform_offsets)
    }

    pub fn opaque_hit_for(&self, pos: [f32; 2], kind: ctk_scene::HitPointerKind) -> Option<&ctk_scene::HitRegion> {
        self.regions.opaque_hit_sampled_for(pos, kind, &self.scroll_hits, &self.transform_offsets)
    }
}

pub(crate) struct SampledPresentation {
    pub(crate) snapshot: PresentedHitSnapshot,
    pub(crate) direct_scroll_targets: Vec<DirectScrollTarget>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresentedPalm {
    pub policy: ctk::PalmPolicy,
    pub pen_seen: bool,
}

#[derive(Default)]
struct SurfaceSyncState {
    live: Option<Arc<[ctk_scene::SurfaceId]>>,
    sent: Vec<(ctk_scene::SurfaceId, u64, bool)>,
    next_dismiss_seq: u64,
}

#[derive(Clone, Default)]
pub(crate) struct SurfaceSyncSnapshot {
    live: Option<Arc<[ctk_scene::SurfaceId]>>,
    sent: Vec<(ctk_scene::SurfaceId, bool)>,
}

impl SurfaceSyncSnapshot {
    pub(crate) fn is_live(&self, id: ctk_scene::SurfaceId) -> bool {
        self.live.as_deref().is_none_or(|ids| ids.contains(&id))
    }

    pub(crate) fn is_sent(&self, id: ctk_scene::SurfaceId) -> bool {
        self.sent.iter().any(|&(s, _)| s == id)
    }

    pub(crate) fn is_dismissed_blocking(&self, id: ctk_scene::SurfaceId) -> bool {
        self.sent.iter().any(|&(s, blocking)| s == id && blocking)
    }

    pub(crate) fn menu_active(&self, generation: u64) -> bool {
        let id = ctk_scene::SurfaceId::menu(generation);
        self.is_live(id) && !self.is_dismissed_blocking(id)
    }

    pub(crate) fn inactive_popups_in(&self, snap: &PresentedHitSnapshot) -> Vec<ctk_scene::SurfaceId> {
        snap.regions
            .surfaces()
            .iter()
            .filter_map(|e| {
                (e.preset.is_popup() && (!self.is_live(e.id) || self.is_dismissed_blocking(e.id)))
                    .then_some(e.id)
            })
            .collect()
    }
}

pub struct UiOwned {
    pub(crate) presented_hits: ArcSwap<PresentedHitSnapshot>,
    pub(crate) palm: ArcSwap<PresentedPalm>,
    pub(crate) drained_touches: ArcSwap<Vec<u64>>,
    pub(crate) input_pins: Mutex<Vec<(u64, u32)>>,
    pub(crate) direct_scrolls: Mutex<DirectScrollState>,
    caption_band: Mutex<CaptionBandWatch>,
    next_sample_seq: AtomicU64,
    next_presentation_id: AtomicU64,
    surface_sync: Mutex<SurfaceSyncState>,
}

#[derive(Default)]
struct CaptionBandWatch {
    band: Option<f32>,
    listener: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl UiOwned {
    pub fn menu_open(&self) -> bool {
        self.presented_hits.load().regions.menu().is_some()
    }

    pub(crate) fn surface_sync(&self) -> SurfaceSyncSnapshot {
        let st = self.surface_sync.lock().unwrap();
        SurfaceSyncSnapshot {
            live: st.live.clone(),
            sent: st.sent.iter().map(|&(id, _, blocking)| (id, blocking)).collect(),
        }
    }

    pub(crate) fn note_sent_dismiss(&self, entries: &[(ctk_scene::SurfaceId, bool)]) -> u64 {
        let mut st = self.surface_sync.lock().unwrap();
        st.next_dismiss_seq = st.next_dismiss_seq.wrapping_add(1).max(1);
        let seq = st.next_dismiss_seq;
        for &(id, blocking) in entries {
            st.sent.push((id, seq, blocking));
        }
        seq
    }

    pub(crate) fn publish_live_surfaces(&self, ids: Option<Vec<ctk_scene::SurfaceId>>, handled_dismiss_seq: u64) {
        let mut st = self.surface_sync.lock().unwrap();
        if let Some(live) = ids {
            st.sent.retain(|&(id, seq, _)| {
                (handled_dismiss_seq == 0 || seq > handled_dismiss_seq) && live.contains(&id)
            });
            if st.live.as_deref() != Some(live.as_slice()) {
                st.live = Some(Arc::from(live));
            }
        } else if handled_dismiss_seq != 0 {
            st.sent.retain(|&(_, seq, _)| seq > handled_dismiss_seq);
        }
    }

    pub fn set_live_surfaces(&self, ids: Vec<ctk_scene::SurfaceId>) {
        self.publish_live_surfaces(Some(ids), u64::MAX);
    }

    fn live_menu_contains(&self, pos: [f32; 2]) -> bool {
        let snap = self.presented_hits.load();
        let sync = self.surface_sync();
        snap.regions.menu().is_some_and(|menu| {
            sync.menu_active(menu.generation) && menu.contains(pos, snap.regions.corner_curve())
        })
    }

    pub fn set_palm(&self, palm: PresentedPalm) { if **self.palm.load() != palm { self.palm.store(Arc::new(palm)); } }
    pub fn palm(&self) -> Arc<PresentedPalm> { self.palm.load_full() }
    pub fn set_drained_touches(&self, ids: Vec<u64>) {
        if **self.drained_touches.load() != ids { self.drained_touches.store(Arc::new(ids)); }
    }
    pub fn drained_touches(&self) -> Arc<Vec<u64>> { self.drained_touches.load_full() }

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
        let presentation_id = self.next_presentation_id.fetch_add(1, Ordering::AcqRel) + 1;
        self.presented_hits.store(Arc::new(PresentedHitSnapshot { scene_seq, presentation_id, regions: Arc::clone(&regions), ..PresentedHitSnapshot::default() }));
        drop(guard);
        self.notify_caption_band(&regions);
    }

    pub fn present_frame(&self, frame: &Frame) {
        self.present_frame_sampled(frame, &frame.scene.scrolls, &frame.scene.transforms);
    }

    pub(crate) fn present_frame_sampled(
        &self,
        frame: &Frame,
        scrolls: &ctk_scene::ScrollTree,
        transforms: &ctk_scene::TransformTree,
    ) -> bool {
        self.present_frame_with_motion(frame, scrolls, transforms, |_| false)
    }

    pub(crate) fn sample_frame_with_motion(
        &self,
        frame: &Frame,
        scrolls: &ctk_scene::ScrollTree,
        transforms: &ctk_scene::TransformTree,
        coasting: impl Fn(ScrollAreaKey) -> bool,
        prev: Option<&PresentedHitSnapshot>,
    ) -> Option<SampledPresentation> {
        let geometry_generation = frame.configure_generation;
        let sampled = || frame.direct_scroll_targets.iter().map(|target| ctk::PresentedScroll {
            key: target.key,
            offset_y: scrolls.get(target.scroll_id).map_or(target.offset_y, |node| target.axis.along(node.offset.current())),
            coasting: coasting(target.key),
        });
        let scroll_hit = |&(id, vp, built): &(ctk_scene::ScrollId, ctk_scene::Rect, [f32; 2])| {
            let live = scrolls.get(id).map_or(built, |node| node.offset.current());
            (id, vp, [built[0] - live[0], built[1] - live[1]])
        };
        let transform_offsets = frame.scene.hit_regions.sample_transforms(transforms);
        let same_scene = prev.is_some_and(|p| {
            p.scene_seq == frame.scene_seq && p.geometry_generation == geometry_generation
        });
        if same_scene
            && let Some(p) = prev
            && p.sample_seq == self.next_sample_seq.load(Ordering::Acquire)
            && sampled().eq(p.scroll_offsets.iter().copied())
            && frame.scene.hit_regions.scroll_viewports().iter().map(scroll_hit).eq(p.scroll_hits.iter().copied())
            && p.transform_offsets == transform_offsets
        {
            return None;
        }
        let scroll_offsets: Arc<[_]> = sampled().collect();
        let scroll_hits: Arc<[_]> = frame.scene.hit_regions.scroll_viewports().iter().map(scroll_hit).collect();
        let (regions, direct_scroll_targets) = if same_scene && let Some(p) = prev {
            (Arc::clone(&p.regions), Vec::new())
        } else {
            let mut targets = frame.direct_scroll_targets.clone();
            for (target, scroll) in targets.iter_mut().zip(scroll_offsets.iter()) {
                target.offset_y = scroll.offset_y;
            }
            (Arc::new(frame.scene.hit_regions.clone()), targets)
        };
        let presentation_id = if same_scene && let Some(p) = prev {
            p.presentation_id
        } else {
            self.next_presentation_id.fetch_add(1, Ordering::AcqRel) + 1
        };
        Some(SampledPresentation {
            snapshot: PresentedHitSnapshot {
                scene_seq: frame.scene_seq,
                sample_seq: self.next_sample_seq.fetch_add(1, Ordering::AcqRel) + 1,
                presentation_id,
                regions,
                content_gesture: frame.content_gesture.clone(),
                editor_edge_back: frame.editor_edge_back.clone(),
                viewport: Some(frame.scene.display_list.viewport),
                geometry_generation,
                scroll_offsets,
                scroll_hits,
                transform_offsets,
                platform: Some(Arc::clone(&frame.platform)),
            },
            direct_scroll_targets,
        })
    }

    pub(crate) fn install_presented(&self, sampled: SampledPresentation) -> bool {
        let next = sampled.snapshot;
        let pins = self.input_pins.lock().unwrap();
        let prev = self.presented_hits.load_full();
        if (prev.scene_seq, prev.sample_seq) > (next.scene_seq, next.sample_seq) {
            return false;
        }
        let same_scene = prev.scene_seq == next.scene_seq
            && prev.geometry_generation == next.geometry_generation;
        if !same_scene {
            self.direct_scrolls.lock().unwrap().update(next.scene_seq, sampled.direct_scroll_targets);
        }
        let regions = (!same_scene).then(|| Arc::clone(&next.regions));
        self.presented_hits.store(Arc::new(next));
        drop(pins);
        if let Some(regions) = regions {
            self.notify_caption_band(&regions);
        }
        true
    }

    pub(crate) fn present_frame_with_motion(
        &self,
        frame: &Frame,
        scrolls: &ctk_scene::ScrollTree,
        transforms: &ctk_scene::TransformTree,
        coasting: impl Fn(ScrollAreaKey) -> bool,
    ) -> bool {
        let prev = self.presented_hits.load();
        self.sample_frame_with_motion(
            frame,
            scrolls,
            transforms,
            coasting,
            Some(&prev),
        )
        .is_some_and(|sampled| self.install_presented(sampled))
    }

    pub fn pin_presented_scene_at(&self, pos: [f32; 2]) -> Option<Arc<PresentedHitSnapshot>> {
        self.pin_presented_scene_at_for(pos, false)
    }

    pub fn pin_presented_scene_at_for(&self, pos: [f32; 2], is_touch: bool) -> Option<Arc<PresentedHitSnapshot>> {
        self.route_presented_scene_at(pos, is_touch, |_| ()).ok()
    }

    fn pin_seq_locked(pins: &mut Vec<(u64, u32)>, seq: u64) {
        if seq == 0 { return; }
        if let Some((_, count)) = pins.iter_mut().find(|(s, _)| *s == seq) { *count = count.saturating_add(1); }
        else { pins.push((seq, 1)); }
    }

    pub(crate) fn pin_presented_snapshot(&self) -> Arc<PresentedHitSnapshot> {
        let mut pins = self.input_pins.lock().unwrap();
        let snap = self.presented_hits.load_full();
        Self::pin_seq_locked(&mut pins, snap.scene_seq);
        snap
    }

    pub(crate) fn classify_presented_scene<T>(&self, classify: impl FnOnce(&Arc<PresentedHitSnapshot>) -> (T, bool)) -> T {
        self.classify_presented_scene_in(None, classify)
    }

    pub(crate) fn classify_presented_scene_in<T>(
        &self,
        snap: Option<&Arc<PresentedHitSnapshot>>,
        classify: impl FnOnce(&Arc<PresentedHitSnapshot>) -> (T, bool),
    ) -> T {
        let mut pins = self.input_pins.lock().unwrap();
        let loaded;
        let snap = match snap { Some(s) => s, None => { loaded = self.presented_hits.load_full(); &loaded } };
        let (result, pin) = classify(snap);
        if pin { Self::pin_seq_locked(&mut pins, snap.scene_seq); }
        result
    }

    pub(crate) fn route_presented_scene_at<T>(&self, pos: [f32; 2], is_touch: bool, content: impl FnOnce(&PresentedHitSnapshot) -> T)
        -> Result<Arc<PresentedHitSnapshot>, T> {
        self.classify_presented_scene(|snap| {
            if snap.opaque_hit_at(pos, is_touch).is_some() {
                (Ok(Arc::clone(snap)), true)
            } else {
                (Err(content(snap)), false)
            }
        })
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

    pub fn presentation(&self) -> (Arc<PresentedHitSnapshot>, u64) {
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

pub struct PinnedPresentation {
    core: Arc<RuntimeCore>,
    snapshot: Option<Arc<PresentedHitSnapshot>>,
}

impl PinnedPresentation {
    pub fn pin(core: &Arc<RuntimeCore>) -> Self {
        Self { core: Arc::clone(core), snapshot: Some(core.ui.pin_presented_snapshot()) }
    }
    pub(crate) fn from_pinned(core: &Arc<RuntimeCore>, snapshot: Arc<PresentedHitSnapshot>) -> Self {
        Self { core: Arc::clone(core), snapshot: Some(snapshot) }
    }
    pub fn snapshot(&self) -> &Arc<PresentedHitSnapshot> { self.snapshot.as_ref().expect("active pinned presentation") }
    pub(crate) fn into_snapshot_pinned(mut self) -> Arc<PresentedHitSnapshot> { self.snapshot.take().expect("active pinned presentation") }
}

impl std::fmt::Debug for PinnedPresentation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedPresentation").field("scene_seq", &self.snapshot.as_ref().map(|s| s.scene_seq)).finish()
    }
}

impl PartialEq for PinnedPresentation {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot.as_ref().zip(other.snapshot.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b))
            || (self.snapshot.is_none() && other.snapshot.is_none())
    }
}

impl Drop for PinnedPresentation {
    fn drop(&mut self) {
        if let Some(snapshot) = self.snapshot.take() { self.core.ui.unpin_scene(snapshot.scene_seq, 1); }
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
                palm: ArcSwap::from_pointee(PresentedPalm::default()),
                drained_touches: ArcSwap::from_pointee(Vec::new()),
                input_pins: Mutex::new(Vec::new()),
                direct_scrolls: Mutex::new(DirectScrollState::default()),
                caption_band: Mutex::default(),
                next_sample_seq: AtomicU64::new(0),
                next_presentation_id: AtomicU64::new(0),
                surface_sync: Mutex::default(),
            },
            compositor: CompositorOwned {
                ui_clock,
                ui_latch: Mutex::new(UiLatchPacer::default()),
            },
            canvas_geometry: Arc::new(CanvasGeometryGate::default()),
            composed_chrome: Arc::default(),
            #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "SharedTelemetry uses Arc across native threads while Wasm feedback callbacks are single-threaded"))]
            telemetry: Arc::new(SharedTelemetry::default()),
        }
    }

    fn with_clock(clock: Arc<dyn RuntimeClock>) -> Self {
        Self::with_clocks(clock, Arc::new(NullPresentationClock))
    }

    pub fn now_ns(&self) -> u64 {
        self.clock.now_ns()
    }

    pub(crate) fn window_hover(&self) -> Option<PointerHoverSample> {
        self.shell.hover_sample().filter(|sample| !self.ui.live_menu_contains(sample.pos))
    }

    pub fn host_frame(&self) -> Option<HostFrame> {
        self.clock.host_frame()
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
            self.telemetry.window_frames.lock().unwrap().push(meta.into_sample(presented_ns, true));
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
            meta.into_sample(frame.presented_ns, true)
        }).collect();
        drop(pending);
        if !samples.is_empty() {
            self.telemetry.window_frames.lock().unwrap().extend(samples);
        }
        let mut pending = self.telemetry.pending_popup_feedback.lock().unwrap();
        let samples: Vec<_> = popups.into_iter().filter_map(|frame| pending.remove(&frame.seq).map(|meta| PopupFrameSample {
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
            #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "RuntimeCore uses Arc across native threads while Wasm runtime handles are single-threaded"))]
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
    pub rotation: Option<DisplayRotation>,
}

impl SurfaceConfigure {
    pub fn logical_size(&self) -> [u32; 2] { self.size.logical_size(ctk::OutputScale::new(self.scale)) }

    pub fn physical_extent(&self) -> [u32; 2] { self.size.physical_extent(ctk::OutputScale::new(self.scale)) }

    pub fn from_layout(layout: &ShellLayout, serial: u32, resizing: bool, input_ns: u64) -> Self {
        Self { generation: layout.geometry_epoch, serial, size: layout.size,
            scale: layout.scale, resizing, input_ns, chrome: layout.window_chrome(),
            rotation: layout.rotation }
    }
}

pub struct Frame {
    pub content_gesture: Option<Arc<dyn ctk::pointer::ContentGestureRegion>>,
    pub editor_edge_back: Option<EditorEdgeBack>,
    pub(crate) platform: Arc<crate::ui::FramePlatform>,
    pub scene_seq: u64,
    pub configure_generation: u64,
    pub chrome_backdrop: Option<Arc<ctk_render::ChromeBackdrop>>,
    pub glass_still: Option<Arc<ctk_scene::GlassStill>>,
    pub hides_content: bool,
    pub covers_canvas: bool,
    pub scene: SceneTransaction,
    pub direct_scroll_targets: Vec<DirectScrollTarget>,
}

pub enum CompMsg {
    SurfaceWorkingSpace { surface: PopupSlot, space: ctk_render::ChromeWorkingSpace, output: Option<crate::platform::PreferredOutput> },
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
        popup_state: ctk_scene::PopupPressState,
        input_ns: u64,
        input_seq: u64,
        window_leave: bool,
        palm: ctk::PalmTouch,
    },
    PointerSecondary {
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        presentation: Option<Arc<PresentedHitSnapshot>>,
        popup_state: ctk_scene::PopupPressState,
        input_ns: u64,
    },
    PointerHover {
        position_logical: Option<[f32; 2]>,
        source: Option<PointerSource>,
        modifiers: KeyModifiers,
        input_ns: u64,
    },
    MenuGesture { generation: u64, rows_id: u64, gesture: PopupGesture, input_ns: u64 },
    MenuPointerMotion {
        generation: u64,
        position_logical: [f32; 2],
    },
    MenuPointerClick {
        generation: u64,
        rows_id: u64,
        row: Option<usize>,
        source: PointerSource,
        position_logical: [f32; 2],
        input_ns: u64,
    },
    PopupDismissed {
        slot: PopupSlot,
        generation: u64,
    },
    SurfacesDismissed { ids: Arc<[ctk_scene::SurfaceId]>, dismiss_seq: u64, input_ns: u64 },
    EdgeClaimBegin { claim: ctk::EdgeClaim, presentation: Arc<PresentedHitSnapshot> },
    Key {
        key: ctk::KeyEvent,
        input_ns: u64,
    },
    PenButton {
        button: content_input::PressButton,
        position_logical: [f32; 2],
        canceled: bool,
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
                popup_state,
                input_ns,
                input_seq,
                window_leave,
                palm,
            } => UiMsg::Pointer {
                phase,
                source,
                position_logical,
                modifiers,
                press_grant,
                presentation,
                popup_state,
                input_ns,
                input_seq,
                window_leave,
                palm,
            },
            ShellUiMsg::PointerSecondary {
                source,
                position_logical,
                modifiers,
                presentation,
                popup_state,
                input_ns,
            } => UiMsg::PointerSecondary {
                source,
                position_logical,
                modifiers,
                presentation,
                popup_state,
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
            ShellUiMsg::MenuGesture { generation, rows_id, gesture, input_ns } => {
                UiMsg::MenuGesture { generation, rows_id, gesture, input_ns }
            }
            ShellUiMsg::MenuPointerMotion {
                generation,
                position_logical,
            } => UiMsg::MenuPointerMotion {
                generation,
                position_logical,
            },
            ShellUiMsg::MenuPointerClick {
                generation,
                rows_id,
                row,
                source,
                position_logical,
                input_ns,
            } => UiMsg::MenuPointerClick {
                generation,
                rows_id,
                row,
                source,
                position_logical,
                input_ns,
            },
            ShellUiMsg::PopupDismissed { slot, generation } => {
                UiMsg::PopupDismissed { slot, generation }
            }
            ShellUiMsg::SurfacesDismissed { ids, dismiss_seq, input_ns } =>
                UiMsg::SurfacesDismissed { ids, dismiss_seq, input_ns },
            ShellUiMsg::EdgeClaimBegin { claim, presentation } =>
                UiMsg::EdgeClaimBegin { claim, presentation },
            ShellUiMsg::Key { key, input_ns } => UiMsg::Key { key, input_ns },
            ShellUiMsg::PenButton { button, position_logical, canceled, input_ns } => {
                UiMsg::PenButton { button, position_logical, canceled, input_ns }
            }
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
        popup_state: ctk_scene::PopupPressState,
        input_ns: u64,
        input_seq: u64,
        window_leave: bool,
        palm: ctk::PalmTouch,
    },
    PointerSecondary {
        source: PointerSource,
        position_logical: [f32; 2],
        modifiers: KeyModifiers,
        presentation: Option<Arc<PresentedHitSnapshot>>,
        popup_state: ctk_scene::PopupPressState,
        input_ns: u64,
    },
    PointerHover {
        position_logical: Option<[f32; 2]>,
        source: Option<PointerSource>,
        modifiers: KeyModifiers,
        input_ns: u64,
    },
    MenuGesture { generation: u64, rows_id: u64, gesture: PopupGesture, input_ns: u64 },
    MenuPointerMotion {
        generation: u64,
        position_logical: [f32; 2],
    },
    MenuPointerClick {
        generation: u64,
        rows_id: u64,
        row: Option<usize>,
        source: PointerSource,
        position_logical: [f32; 2],
        input_ns: u64,
    },
    PopupDismissed {
        slot: PopupSlot,
        generation: u64,
    },
    SurfacesDismissed { ids: Arc<[ctk_scene::SurfaceId]>, dismiss_seq: u64, input_ns: u64 },
    EdgeClaimBegin { claim: ctk::EdgeClaim, presentation: Arc<PresentedHitSnapshot> },
    Key {
        key: ctk::KeyEvent,
        input_ns: u64,
    },
    PenButton {
        button: content_input::PressButton,
        position_logical: [f32; 2],
        canceled: bool,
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
    AnimationTick {
        scene_seq: u64,
    },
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemBars {
    pub status_visible: bool,
    pub light_icons: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowTitle { pub text: String, pub edited: bool }

pub enum ShellCmd {
    Minimize,
    Maximize,
    Unmaximize,
    ToggleMaximize,
    SetFullscreen(bool),
    StartMove(PressGrant),
    ShowWindowMenu([f32; 2]),
    SetLogicalSize([u32; 2]),
    SetTitle(WindowTitle),
    SetCursor(ctk::CursorDecision),
    OpenPopup(PopupOpenSpec),
    ClosePopup { slot: PopupSlot, generation: u64 },
    SetImeState(ImeCursorState),
    BackUnhandled,
    SetBackNavigable(bool),
    SetSystemGestureExclusions(Vec<Rect>),
    SetSystemBars(SystemBars),
    RequestClose,
    CloseWindow,
    SetUnsavedWork(bool),
}

#[cfg(test)]
pub(crate) fn push_test_scroll(tree: &mut ctk_scene::ScrollTree, transform: ctk_scene::TransformId) -> ScrollId {
    tree.push(ctk_scene::ScrollNode { transform, offset: Default::default(),
        content_size: ctk_scene::Size::new(200., 400.), viewport_size: ctk_scene::Size::new(200., 200.) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logical_screen_size_becomes_the_device_pixel_extent_the_new_drawing_fits() {
        assert_eq!(ScreenMetrics::from_logical([390.0, 844.0], 3.0), Some(ScreenMetrics { extent: [1170, 2532], ppi: None, physical_ppi: None }));
        assert_eq!(ScreenMetrics::from_logical([1440.0, 900.0], 1.25), Some(ScreenMetrics { extent: [1800, 1125], ppi: None, physical_ppi: None }));
        assert_eq!(ScreenMetrics::from_logical([0.0, 900.0], 2.0), None);
        assert_eq!(ScreenMetrics::from_logical([f64::NAN, 900.0], 2.0), None);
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
        assert!(!gate.take_content_ready());
        gate.content_frames_submitted(1);
        assert!(!gate.content_frame_due());
        assert!(gate.take_content_ready(), "the last submission wakes the UI frame that yielded");
        gate.content_frames_submitted(1);
        assert!(!gate.content_frame_due());
        assert!(!gate.take_content_ready(), "a report without a queued frame neither underflows nor wakes");
    }

    #[test]
    fn content_starting_pauses_content_yield_until_first_frame_presents() {
        let gate = CanvasGeometryGate::default();
        gate.content_frame_queued();
        assert!(gate.content_frame_due());
        gate.set_content_starting(true);
        assert!(!gate.content_frame_due());
        assert!(gate.take_content_ready());
        gate.content_frame_queued();
        assert!(!gate.content_frame_due());
        gate.set_content_starting(false);
        assert!(gate.content_frame_due());
        gate.content_frames_submitted(2);
        assert!(!gate.content_frame_due());
        assert!(gate.take_content_ready());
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

        layout.browser_fullscreen = true;
        assert!(layout.window_chrome().fullscreen);
        assert_eq!(layout.outer_corner_radius(), 0.0);
    }

    #[test]
    fn display_rotation_delta_and_surface_configure_carry_quarter_turns() {
        use DisplayRotation::*;
        assert_eq!(R0.delta_to(R0), 0);
        assert_eq!(R0.delta_to(R90), 1);
        assert_eq!(R0.delta_to(R180), 2);
        assert_eq!(R0.delta_to(R270), 3);
        assert_eq!(R90.delta_to(R0), 3);
        assert_eq!(R90.delta_to(R270), 2);
        assert_eq!(R270.delta_to(R90), 2);
        assert_eq!(R270.delta_to(R0), 1);
        let layout = ShellLayout { display_id: 42, rotation: Some(R270), ..ShellLayout::default() };
        let cfg = SurfaceConfigure::from_layout(&layout, 7, false, 99);
        assert_eq!(cfg.rotation, Some(R270));
        let unknown = ShellLayout { display_id: 43, rotation: None, ..ShellLayout::default() };
        assert_eq!(SurfaceConfigure::from_layout(&unknown, 8, false, 100).rotation, None);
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

    #[test]
    fn quarter_turns_since_tracks_known_rotation_delta_on_same_display() {
        use super::{DisplayRotation::*, ShellLayout, SurfaceSize};
        let layout = |display_id, rotation, physical, scale, insets| ShellLayout {
            geometry_epoch: 1,
            display_id,
            rotation,
            size: SurfaceSize::Physical(physical),
            scale,
            configured: true,
            insets,
            ..ShellLayout::default()
        };
        let base_insets = ctk::WindowInsets::default();
        let diff_insets = ctk::WindowInsets { safe_area: ctk::EdgeInsets { top: 48.0, bottom: 24.0, left: 0.0, right: 0.0 }, ..Default::default() };

        let p0 = layout(1, Some(R0), [411, 674], 2.5, base_insets);
        let p90 = layout(1, Some(R90), [786, 275], 2.5, diff_insets);
        let p180 = layout(1, Some(R180), [411, 674], 2.5, base_insets);
        let p270 = layout(1, Some(R270), [786, 275], 2.5, base_insets);
        assert_eq!(p90.quarter_turns_since(&p0), 1, "90 deg turn with changed size and insets");
        assert_eq!(p180.quarter_turns_since(&p0), 2, "180 deg turn");
        assert_eq!(p270.quarter_turns_since(&p0), 3, "270 deg turn");
        assert_eq!(p0.quarter_turns_since(&p90), 3, "reverse 90->0 turn");
        assert_eq!(p270.quarter_turns_since(&p90), 2, "90->270 flip");
        assert_eq!(layout(1, Some(R0), [786, 275], 2.5, diff_insets).quarter_turns_since(&p0), 0, "same rotation");

        let with_scale = layout(1, Some(R90), [786, 275], 3.0, base_insets);
        assert_eq!(with_scale.quarter_turns_since(&p0), 1, "turn with scale change");
        let q_first = layout(1, Some(R90), [411, 674], 2.5, base_insets);
        assert_eq!(q_first.quarter_turns_since(&p0), 1, "rotation changed before bounds");

        let other_display = layout(2, Some(R90), [786, 275], 2.5, base_insets);
        assert_eq!(other_display.quarter_turns_since(&p0), 0, "another display");

        let unknown = layout(1, None, [411, 674], 2.5, base_insets);
        assert_eq!(unknown.quarter_turns_since(&p0), 0, "known->unknown");
        assert_eq!(p90.quarter_turns_since(&unknown), 0, "unknown->known");
        assert_eq!(unknown.quarter_turns_since(&unknown), 0, "unknown->unknown");
    }

    #[test]
    fn publish_live_surfaces_keeps_equal_list_and_retires_handled_requests() {
        let core = super::RuntimeCore::default();
        let ui = &core.ui;
        let a = ctk_scene::SurfaceId::popover(1);
        let b = ctk_scene::SurfaceId::popover(2);

        ui.publish_live_surfaces(Some(vec![a, b]), 0);
        let first = ui.surface_sync().live.expect("live surfaces published");
        assert_eq!(first.as_ref(), &[a, b]);

        let seq1 = ui.note_sent_dismiss(&[(a, true)]);
        let seq2 = ui.note_sent_dismiss(&[(b, true)]);

        ui.publish_live_surfaces(Some(vec![a, b]), seq1);
        let after_same = ui.surface_sync();
        let second = after_same.live.expect("live surfaces still present");
        assert!(Arc::ptr_eq(&first, &second), "equal live ids must reuse the existing list");
        assert_eq!(after_same.sent, vec![(b, true)]);

        ui.publish_live_surfaces(Some(vec![b]), seq2);
        let after_change = ui.surface_sync();
        let third = after_change.live.expect("changed live surfaces published");
        assert!(!Arc::ptr_eq(&first, &third));
        assert_eq!(third.as_ref(), &[b]);
        assert!(after_change.sent.is_empty());
    }
}
