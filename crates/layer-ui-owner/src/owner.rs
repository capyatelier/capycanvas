mod gallery;
mod language;
mod recovery;
mod requests;
#[cfg(test)]
mod fixture;
#[cfg(test)]
mod key_input;
#[cfg(test)]
mod shortcut_actions;
pub use gallery::GalleryReply;
pub use recovery::RecoveryReply;
pub use requests::{HostCompletion, OpenedPath};
use requests::HostRequests;

use crate::capy_app::{
    CapyChrome, CapySharedState as SharedState, ComposedUi, CapyUiEvent, CapyUiMsg as UiMsg, CapyUiSender, HostServices,
    LaunchProbeInfo, SharedHostTextures, command_modifiers, key_press_to_ui_input, layer_thumb_key,
    layer_thumb_pool, undo_redo_shortcut,
};
#[cfg(test)]
use crate::capy_app::{brush_stamp_pool, brush_swatch_key};
use crate::brush_textures::{BrushPreviewUpload, BrushTextureUploads, PreviewSource};
use crate::filter_previews::FilterPreviewUpload;
use ctk_runtime::lifecycle::{Lifecycle, MemoryPressure, PlatformEvent};
use ctk_runtime::platform::JobLane;
use crate::owner_state::{
    GesturePhase, OwnerMsg, OwnerQuery, dark_theme_override_from_env,
};
use ctk_runtime::model::{
    Batch, Closing, Coalesce, Demand, Inbox, ModelApp, ModelLoop, ModelMsg, NextWake, Route, coalesce,
};
use ctk_runtime::platform::{CONTENT_STAGE, HostFrame, LoopBody, LoopHost, LoopSlot, LoopWaker, Outcome, ShellHandle, ShellJoin, StartGate, WorkerLane};
use ctk_runtime::state::{ChannelSender, CompMsg, CompSender, Delivery, DisplayRotation, ShellCmd, SurfaceSize, TextureKey};
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::frame_record::FrameRecorder;
use layer_canvas_host::pacing::{
    next_refresh, same_refresh, FrameAim, Lead, Scheduled,
};
use layer_canvas_host::render_thread::{CanvasSwitchIntent, CanvasTransition, RenderWorker, WakeHost};
use layer_canvas_host::surface::{CanvasParent, Geometry, OutputScale};
use layer_core::Point;
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
use layer_render::CanvasRenderer;
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    BubbleAction, CanvasCursor, ColorAction, ColorWheelPart, ContactPhase, DocumentLocation,
    EffectAction, Localizer, NumericOperation, PointerButton, PointerKind, ResizeEdge,
    TouchPolicy, UiAction, UiChange, UiInput, UiSession, UiSnapshot, WorkspacePreset, format_window_title,
};
use layer_workspace::{HostStore, WorkspaceController, WorkspaceInput};
use std::collections::{BTreeMap, HashMap};
use std::ops::ControlFlow;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use web_time::{SystemTime, UNIX_EPOCH};

const WORKSPACE_TICK_SPACING: Duration = Duration::from_millis(250);

pub(crate) fn wall_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

const CANVAS_RETIREMENT_LIMIT_NS: u64 = 10_000_000_000;
#[cfg(any(test, feature = "bench"))]
const BENCH_DRAIN_WAIT_NS: u64 = 2_000_000_000;
#[cfg(any(test, feature = "bench"))]
const BENCH_DOWNS: usize = 256;
#[cfg(any(test, feature = "bench"))]
const BENCH_DRAIN_POLL_NS: u64 = 4_000_000;
const CHROME_IGNORED_REGIONS: u32 = layer_ui::regions::COLOR_PREVIEW
    | layer_ui::regions::PRESSURE_CALIBRATION
    | layer_ui::regions::TILT_CALIBRATION
    | layer_ui::regions::CANVAS_BAR_GEOMETRY;


const STROKE_DEFERRED_REGIONS: u32 = CHROME_IGNORED_REGIONS
    | layer_ui::regions::CAMERA
    | layer_ui::regions::BRUSH
    | layer_ui::regions::DOCUMENT
    | layer_ui::regions::COMMANDS
    | layer_ui::regions::CANVAS_BAR
    | layer_ui::regions::SETTINGS_BAR
    | layer_ui::regions::HISTOGRAM;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SnapshotDelivery {
    SendNow,
    Defer,
    Skip,
}

#[derive(Clone, Copy)]
enum SnapshotSource {
    Action,
    Change,
    CanvasFrame { external_regions: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SwapPublish { Canvas, ShowOpened, Caller }

fn classify_snapshot_delivery(
    regions: u32,
    source: SnapshotSource,
    hdr_display_changed: bool,
    active_stroke: bool,
    same_slot_continuous: bool,
) -> SnapshotDelivery {
    let chrome_visible = (regions & !CHROME_IGNORED_REGIONS) != 0;
    let force_notify_ui = matches!(source, SnapshotSource::Action);
    let urgent = match source {
        SnapshotSource::CanvasFrame { external_regions } if active_stroke => external_regions,
        _ => regions,
    };
    let structural = (urgent & !STROKE_DEFERRED_REGIONS) != 0 || hdr_display_changed;
    let throttle = !structural && same_slot_continuous;
    if !throttle && (force_notify_ui || structural || (!active_stroke && chrome_visible)) {
        SnapshotDelivery::SendNow
    } else if force_notify_ui || chrome_visible {
        SnapshotDelivery::Defer
    } else {
        SnapshotDelivery::Skip
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ContinuousKey {
    LayerOpacity(Option<u64>),
    LayerDropPreview(u64, u64, u64),
    BrushSize,
    BrushOpacity,
    BrushStrength,
    ToolSetting(String),
    ToolSettingMove(String, u64),
    ControlMove(layer_ui::ContactId),
    BubbleRing(u32),
    Zoom,
    Rotation,
    ColorWheel(std::mem::Discriminant<ColorWheelPart>),
    HdrIntensity,
    ScopedColorMotion(layer_ui::ColorContactScope),
    DragDivider(u32),
    DragWorkspace,
    ResizeFloating(u32, std::mem::Discriminant<ResizeEdge>),
    BubbleDrag,
    Navigator,
    EffectSet(u64, String),
    EffectLayerOpacity(u64),
    EffectNumber(u64, String),
    GradientStopMove(layer_ui::GradientDestination, usize),
    ProofDial(Option<u64>),
}

#[derive(PartialEq, Eq, Hash)]
pub enum CoalesceKey {
    Continuous(ContinuousKey),
    Thumbnails,
    GalleryThumbs,
}

fn effect_action_continuous_key(action: &EffectAction) -> Option<ContinuousKey> {
    match action {
        EffectAction::Set { layer, key, .. } => {
            Some(ContinuousKey::EffectSet(*layer, key.clone()))
        }
        EffectAction::LayerOpacity { layer, .. } => {
            Some(ContinuousKey::EffectLayerOpacity(*layer))
        }
        EffectAction::Number {
            layer,
            key,
            operation: NumericOperation::Value { .. } | NumericOperation::Position { .. },
        } => Some(ContinuousKey::EffectNumber(*layer, key.clone())),
        EffectAction::Gradient {
            target,
            edit: layer_ui::GradientEdit::Stop { index: Some(index), remove: false, .. }
                | layer_ui::GradientEdit::Position { index, .. },
        } => Some(ContinuousKey::GradientStopMove(target.clone(), *index)),
        EffectAction::Gesture {
            phase: ContactPhase::Move,
            action,
        } => effect_action_continuous_key(action),
        _ => None,
    }
}

fn continuous_action_key(action: &UiAction) -> Option<ContinuousKey> {
    match action {
        UiAction::LayerDropPreview { probe } => Some(ContinuousKey::LayerDropPreview(probe.document_epoch, probe.source, probe.contact)),
        UiAction::SetLayerOpacity { id, .. } => Some(ContinuousKey::LayerOpacity(*id)),
        UiAction::SetBrushSize { .. } => Some(ContinuousKey::BrushSize),
        UiAction::SetBrushOpacity { .. } => Some(ContinuousKey::BrushOpacity),
        UiAction::SetBrushStrength { .. } => Some(ContinuousKey::BrushStrength),
        UiAction::SetToolSetting { id, .. } => Some(ContinuousKey::ToolSetting(id.clone())),
        UiAction::ToolSettingContact {
            id,
            phase: ContactPhase::Move,
            gesture_id,
            ..
        } => Some(ContinuousKey::ToolSettingMove(id.clone(), *gesture_id)),
        UiAction::Control {
            input: layer_ui::ControlInput::Move { id, action },
        } if !matches!(action.as_ref(), UiAction::CurveEditor { .. }) => Some(ContinuousKey::ControlMove(*id)),
        UiAction::SetZoom { .. } => Some(ContinuousKey::Zoom),
        UiAction::SetRotation { .. } | UiAction::SetRotationFromSlider { .. } => {
            Some(ContinuousKey::Rotation)
        }
        UiAction::Color {
            action: ColorAction::PickWheel { part, .. },
        } => Some(ContinuousKey::ColorWheel(std::mem::discriminant(part))),
        UiAction::Color {
            action: ColorAction::HdrIntensity { .. },
        } => Some(ContinuousKey::HdrIntensity),
        UiAction::ScopedColorContact { scope, phase: ContactPhase::Move,
            action: Some(ColorAction::PickWheel { .. } | ColorAction::HdrIntensity { .. }) } =>
            Some(ContinuousKey::ScopedColorMotion(*scope)),
        UiAction::DragDivider {
            id,
            phase: ContactPhase::Move,
            ..
        } => Some(ContinuousKey::DragDivider(*id)),
        UiAction::DragWorkspace {
            phase: ContactPhase::Move,
            ..
        } => Some(ContinuousKey::DragWorkspace),
        UiAction::ResizeFloating {
            group,
            edge,
            phase: ContactPhase::Move,
            ..
        } => Some(ContinuousKey::ResizeFloating(
            *group,
            std::mem::discriminant(edge),
        )),
        UiAction::Bubble {
            action:
                BubbleAction::Drag {
                    phase: ContactPhase::Move,
                    ..
                },
        } => Some(ContinuousKey::BubbleDrag),
        UiAction::Bubble {
            action:
                BubbleAction::Ring {
                    id,
                    phase: ContactPhase::Move,
                    ..
                },
        } => Some(ContinuousKey::BubbleRing(*id)),
        UiAction::Navigator {
            phase: ContactPhase::Move,
            ..
        } => Some(ContinuousKey::Navigator),
        UiAction::Effect { action } => effect_action_continuous_key(action),
        _ => None,
    }
}

fn is_continuous_document_edit(action: &UiAction) -> bool {
    match action {
        UiAction::SetLayerOpacity { .. } => true,
        UiAction::Effect { action } => matches!(
            action,
            EffectAction::Set { .. }
                | EffectAction::LayerOpacity { .. }
                | EffectAction::Number { .. }
                | EffectAction::CurvePoint { .. }
                | EffectAction::Gesture {
                    phase: ContactPhase::Down | ContactPhase::Move,
                    ..
                }
        ),
        UiAction::Control {
            input: layer_ui::ControlInput::Down { action, .. } | layer_ui::ControlInput::Move { action, .. },
        } => matches!(action.as_ref(), UiAction::Effect { action: EffectAction::Gradient { .. } }) || is_continuous_document_edit(action),
        _ => false,
    }
}

impl ModelMsg for OwnerMsg {
    type Key = CoalesceKey;

    fn route(&self) -> Route {
        match self {
            OwnerMsg::Contact { .. }
            | OwnerMsg::PenSurfaceContact { .. }
            | OwnerMsg::Touch(_)
            | OwnerMsg::Pointer { .. }
            | OwnerMsg::PointerHover(_)
            | OwnerMsg::StopScroll
            | OwnerMsg::CanvasGeometry { .. } => Route::Input,
            OwnerMsg::Shutdown => Route::Shutdown,
            _ => Route::Queued,
        }
    }

    fn splits_input_boundary(&self) -> bool {
        match self {
            OwnerMsg::Contact { batch, .. } | OwnerMsg::PenSurfaceContact { batch, .. } => {
                batch.kind() != content_input::BatchKind::Correction
                    && batch.samples().iter().any(|s| s.phase == layer_engine::PenPhase::Down)
            }
            OwnerMsg::Touch(touches) => touches.iter().any(|t| t.phase == ContactPhase::Down),
            OwnerMsg::Pointer { phase: ContactPhase::Down, .. }
            | OwnerMsg::StopScroll
            | OwnerMsg::CanvasGeometry { .. } => true,
            _ => false,
        }
    }

    fn coalesce(&self) -> Coalesce<CoalesceKey> {
        match self {
            OwnerMsg::DispatchAsync { action, .. } => continuous_action_key(action)
                .map_or(Coalesce::Ordered, |key| {
                    Coalesce::MergeUntilOrdered(CoalesceKey::Continuous(key))
                }),
            OwnerMsg::DispatchProofAsync {
                action: ProofAction::Dial { phase: ContactPhase::Move, document_epoch, .. },
                ..
            } => Coalesce::MergeUntilOrdered(CoalesceKey::Continuous(ContinuousKey::ProofDial(*document_epoch))),
            OwnerMsg::DispatchProofAsync { .. } => Coalesce::Ordered,
            OwnerMsg::RequestThumbnails { .. } => Coalesce::MergeUntilBarrier(CoalesceKey::Thumbnails),
            OwnerMsg::RequestGalleryThumbs(_) => Coalesce::MergeUntilBarrier(CoalesceKey::GalleryThumbs),
            _ => Coalesce::Barrier,
        }
    }

    fn merge(&mut self, later: Self) {
        match (self, later) {
            (
                OwnerMsg::DispatchAsync { action, seq, accepted_ns },
                OwnerMsg::DispatchAsync { action: next, seq: next_seq, accepted_ns: next_ns },
            ) => {
                *action = next;
                *seq = (*seq).max(next_seq);
                *accepted_ns = (*accepted_ns).max(next_ns);
            }
            (
                OwnerMsg::DispatchProofAsync { action, seq, accepted_ns },
                OwnerMsg::DispatchProofAsync { action: next, seq: next_seq, accepted_ns: next_ns },
            ) => {
                *action = next;
                *seq = (*seq).max(next_seq);
                *accepted_ns = (*accepted_ns).max(next_ns);
            }
            (OwnerMsg::RequestThumbnails { drawing, layers, released }, OwnerMsg::RequestThumbnails { drawing: later, layers: more, released: also }) => {
                if *drawing != later { layers.clear(); released.clear(); *drawing = later; }
                layers.extend(more);
                released.extend(also);
            }
            (slot, later) => *slot = later,
        }
    }
}

enum OwnerSignal {
    Local(Box<dyn FnOnce() + Send>),
}

struct OwnerSignals {
    waker: Arc<dyn LoopWaker>,
    queued: Mutex<Vec<OwnerSignal>>,
    workspace: AtomicBool,
}

impl OwnerSignals {
    fn push(&self, signal: OwnerSignal) {
        self.queued.lock().unwrap().push(signal);
        self.waker.wake();
    }

    fn workspace_due(&self) {
        if !self.workspace.swap(true, Ordering::AcqRel) {
            self.waker.wake();
        }
    }

    fn take(&self) -> Vec<OwnerMsg> {
        let mut msgs: Vec<_> = std::mem::take(&mut *self.queued.lock().unwrap()).into_iter().map(|signal| match signal {
            OwnerSignal::Local(work) => OwnerMsg::LocalWork(work),
        }).collect();
        if self.workspace.load(Ordering::Acquire) {
            msgs.push(OwnerMsg::WorkspaceTick);
        }
        msgs
    }
}

struct OwnerWakeHost {
    signals: Arc<OwnerSignals>,
    geometry_gate: Arc<ctk_runtime::state::CanvasGeometryGate>,
}

impl WakeHost for OwnerWakeHost {
    fn wake_canvas(&self) {
        self.signals.waker.wake();
    }

    fn chrome_ready(&self, _owner: u64) {
        self.signals.waker.wake();
    }

    fn brush_stamp(&self, _owner: u64) {
        self.signals.waker.wake();
    }

    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) {
        self.signals.push(OwnerSignal::Local(work));
    }

    fn canvas_frame_queued(&self) {
        self.geometry_gate.content_frame_queued();
    }

    fn canvas_frames_submitted(&self, frames: usize) {
        self.geometry_gate.content_frames_submitted(frames);
    }
}

pub struct OwnerInit {
    pub loop_host: Arc<dyn LoopHost>,
    pub parent: Arc<dyn CanvasParent>,
    pub surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    pub services: Arc<dyn HostServices>,
    pub platform: Arc<dyn ctk_runtime::services::PlatformServices>,
    pub shell: Arc<dyn ShellHandle>,
    pub initial_logical: [u32; 2],
    pub initial_scale: f64,
    pub form_factor: ctk_runtime::platform::FormFactor,
    pub screen: Option<layer_ui::ScreenInfo>,
    pub memory_budget: layer_core::MemoryBudget,
    pub non_canvas_focus: Arc<AtomicBool>,
    pub chrome: Arc<CapyChrome>,
    pub capture_language_key: bool,
}

#[derive(Clone)]
pub struct OwnerSender(ChannelSender<OwnerMsg>);

impl OwnerSender {
    pub fn send(&self, msg: OwnerMsg) {
        let _ = self.0.send(msg);
    }
}

fn drained_lane(lane: JobLane, work: &Arc<()>, owner: &OwnerSender) -> JobLane {
    let (work, owner) = (Arc::clone(work), owner.clone());
    ctk_runtime::platform::notify_when_drained(lane, move || owner.send(OwnerMsg::LocalWork(Box::new(move || drop(work)))))
}

fn device_class(form_factor: ctk_runtime::platform::FormFactor) -> layer_ui::DeviceClass {
    use ctk_runtime::platform::FormFactor;
    match form_factor {
        FormFactor::Desktop => layer_ui::DeviceClass::Desktop,
        FormFactor::Tablet => layer_ui::DeviceClass::Tablet,
        FormFactor::Phone => layer_ui::DeviceClass::Phone,
    }
}

pub fn owner_channel(waker: Arc<dyn LoopWaker>) -> (OwnerSender, mpsc::Receiver<OwnerMsg>) {
    let (tx, rx) = mpsc::channel();
    (OwnerSender(ChannelSender::new(tx, waker)), rx)
}

pub fn start_owner_loop(
    slot: LoopSlot,
    init: OwnerInit,
    owner: OwnerSender,
    rx: mpsc::Receiver<OwnerMsg>,
    shared: Arc<SharedState>,
    ui_tx: CapyUiSender,
    comp_tx: CompSender,
) -> Result<Box<dyn ShellJoin>, String> {
    let signals = Arc::new(OwnerSignals { waker: slot.waker.clone(), queued: Mutex::default(), workspace: AtomicBool::new(false) });
    let wake: Arc<dyn WakeHost> = Arc::new(OwnerWakeHost { signals: signals.clone(), geometry_gate: Arc::clone(&shared.canvas_geometry) });
    let inbox_waker = slot.waker.clone();
    slot.start(Box::new(move || {
        let inbox = Inbox::new(rx, inbox_waker);
        match OwnerRuntime::start(init, shared, owner, wake, signals, ui_tx, comp_tx) {
            Ok(rt) => Some(Box::new(ModelLoop::new(OwnerLoopState {
                rt,
                pace: Pace::Idle,
                urgency: Urgency::default(),
                down_expedited: false,
                ui_deadline_ns: None,
                last_workspace_tick: web_time::Instant::now(),
                next_stats_sample_ns: 0,
                closing_until: None,
            }, inbox)) as Box<dyn LoopBody>),
            Err(err) => {
                ctk_runtime::platform::report_error(format_args!("capy-owner error: {err}"));
                None
            }
        }
    }))
}

fn background_change(backgrounded: bool, state: Lifecycle) -> Option<bool> {
    let background = !state.presents();
    (background != backgrounded).then_some(background)
}

fn system_settings_actions(settings: &ctk_runtime::services::SystemSettings) -> [UiAction; 3] {
    [
        UiAction::SystemThemeChanged {
            theme: if settings.dark == Some(true) { layer_ui::Theme::Dark } else { layer_ui::Theme::Light },
            accent: settings.accent.map(layer_ui::HexColor),
        },
        UiAction::SystemContrastChanged { high_contrast: settings.high_contrast },
        UiAction::SystemMotionChanged { reduced: settings.reduced_motion },
    ]
}

fn resolved_gesture_policy(settings: &ctk_runtime::services::SystemSettings) -> ctk::GesturePolicy {
    ctk::GesturePolicy::resolve(
        settings.touch_slop_pt,
        settings.drag_threshold,
        settings.long_press_ms,
        settings.double_tap_ms,
        1.0,
    )
}

fn gesture_policy(settings: &ctk_runtime::services::SystemSettings) -> CapyUiEvent {
    CapyUiEvent::GesturePolicy(resolved_gesture_policy(settings))
}

fn session_touch_policy(settings: &ctk_runtime::services::SystemSettings, scale: f32) -> TouchPolicy {
    TouchPolicy::from(resolved_gesture_policy(settings).scaled(scale))
}

#[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "System settings subscriptions use Arc across native threads while Wasm channels are single-threaded"))]
fn follow_system_settings(platform: &Arc<dyn ctk_runtime::services::PlatformServices>, owner: OwnerSender) {
    let source = Arc::downgrade(platform);
    platform.system_settings().subscribe(Arc::new(move || {
        if let Some(platform) = source.upgrade() { owner.send(OwnerMsg::SystemSettings(platform.system_settings().current())); }
    }));
}

fn saved_launch_settings(services: &dyn HostServices, platform: &dyn ctk_runtime::services::PlatformServices) -> (Option<String>, Arc<Localizer>) {
    let saved = services.settings_store().ok().flatten().and_then(|store| store.read());
    let languages = platform.system_settings().current().languages.clone();
    let preferred: Vec<&str> = languages.iter().map(String::as_str).collect();
    (saved.clone(), layer_ui::launch_localization(saved.as_deref().unwrap_or_default(), &preferred))
}

const THUMBNAILS_IN_FLIGHT: usize = 8;

struct ThumbnailUploadQueue {
    owner: OwnerSender,
    next_req: u64,
    pending: HashMap<u64, (u64, bool, u64)>,
    deferred: BTreeMap<(u64, bool), u64>,
    uploaded: HashMap<(u64, bool), u64>,
    deferred_uploads: Vec<CompMsg>,
    last_submit_ns: u64,
}

impl ThumbnailUploadQueue {
    fn new(owner: OwnerSender) -> Self {
        Self {
            owner,
            next_req: 1,
            pending: HashMap::new(),
            deferred: BTreeMap::new(),
            uploaded: HashMap::new(),
            deferred_uploads: Vec::new(),
            last_submit_ns: 0,
        }
    }

    fn clear(&mut self) -> Vec<TextureKey> {
        self.pending.clear();
        self.deferred.clear();
        self.uploaded.clear();
        self.last_submit_ns = 0;
        self.deferred_uploads.drain(..).filter_map(|msg| match msg {
            CompMsg::UploadTexture { key, .. } => Some(key),
            _ => None,
        }).collect()
    }

    fn enqueue(&mut self, reqs: Vec<(u64, u64, bool)>) {
        for (layer_id, revision, mask) in reqs {
            if self.uploaded.get(&(layer_id, mask)) == Some(&revision)
                || self
                    .pending
                    .values()
                    .any(|entry| *entry == (layer_id, mask, revision))
            {
                self.deferred.remove(&(layer_id, mask));
                continue;
            }
            self.deferred.insert((layer_id, mask), revision);
        }
    }

    fn forget(&mut self, released: Vec<(u64, u64, bool)>) {
        for (layer_id, revision, mask) in released {
            if self.uploaded.get(&(layer_id, mask)) == Some(&revision) {
                self.uploaded.remove(&(layer_id, mask));
            }
        }
    }

    fn pop_next_deferred(&mut self) -> Option<(u64, bool, u64)> {
        while let Some(((layer_id, mask), revision)) = self.deferred.pop_first() {
            if self.uploaded.get(&(layer_id, mask)) == Some(&revision)
                || self
                    .pending
                    .values()
                    .any(|entry| *entry == (layer_id, mask, revision))
            {
                continue;
            }
            return Some((layer_id, mask, revision));
        }
        None
    }

    fn full(&self) -> bool {
        self.pending.len() >= THUMBNAILS_IN_FLIGHT
    }

    fn alloc_req_id(&mut self) -> u64 {
        let req_id = self.next_req;
        self.next_req = self.next_req.wrapping_add(1).max(1);
        req_id
    }

    fn mark_pending(&mut self, req_id: u64, layer_id: u64, mask: bool, revision: u64, now_ns: u64) {
        self.pending.insert(req_id, (layer_id, mask, revision));
        self.last_submit_ns = now_ns;
    }

    fn cancel_pending(&mut self, req_id: u64) {
        self.pending.remove(&req_id);
    }

    fn complete_pending(&mut self, req_id: u64) -> Option<(u64, bool, u64)> {
        let entry = self.pending.remove(&req_id)?;
        let key = (entry.0, entry.1);
        if self.deferred.contains_key(&key)
            || self.pending.iter().any(|(&later, other)| later > req_id && (other.0, other.1) == key)
        {
            return None;
        }
        self.uploaded.insert(key, entry.2);
        Some(entry)
    }

    fn prepare(&self, worker: &JobLane, image: layer_render::ReadbackImage, space: layer_core::color::RgbSpace) {
        let request = image.request_id;
        if self.pending.contains_key(&request) {
            let owner = self.owner.clone();
            worker.run(move || owner.send(OwnerMsg::LayerThumbnailReady {
                request, pixels: crate::pixel_work::thumbnail_pixels(image, space),
            }));
        }
    }

    fn finish(&mut self, comp_tx: &CompSender, request: u64, pixels: Option<([u32; 2], Vec<u8>)>, drawing: u64, stroke: bool) {
        let Some(([width, height], rgba)) = pixels else { self.cancel_pending(request); return; };
        if let Some((layer, mask, revision)) = self.complete_pending(request) {
            self.send_or_defer_upload(comp_tx, CompMsg::UploadTexture {
                key: layer_thumb_key(drawing, layer, mask, revision), pool: layer_thumb_pool(), width, height, rgba,
            }, stroke);
        }
    }

    fn send_or_defer_upload(&mut self, comp_tx: &CompSender, msg: CompMsg, active_stroke: bool) {
        if !active_stroke {
            self.flush_deferred_uploads(comp_tx, false);
            let _ = comp_tx.send(msg);
            return;
        }
        if let CompMsg::UploadTexture { key, .. } = &msg {
            let slot = (key.namespace, key.id, key.sub_id);
            self.deferred_uploads.retain(|queued| {
                !matches!(
                    queued,
                    CompMsg::UploadTexture { key: k, .. }
                        if (k.namespace, k.id, k.sub_id) == slot
                )
            });
        }
        self.deferred_uploads.push(msg);
    }

    fn flush_deferred_uploads(&mut self, comp_tx: &CompSender, active_stroke: bool) {
        if active_stroke || self.deferred_uploads.is_empty() {
            return;
        }
        for msg in self.deferred_uploads.drain(..) {
            let _ = comp_tx.send(msg);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowCloseState {
    Open,
    AwaitingSessionCapture,
    AwaitingRecoveryCheckpoint,
    AwaitingWorkspaceClose,
    AwaitingWorkspaceRecovery,
    Closed,
}

struct OwnerRuntime {
    loop_host: Arc<dyn LoopHost>,
    parent: Arc<dyn CanvasParent>,
    surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    services: Arc<dyn HostServices>,
    shell: Arc<dyn ShellHandle>,
    screen: Option<layer_ui::ScreenInfo>,
    memory_budget: layer_core::MemoryBudget,
    wake: Arc<dyn WakeHost>,
    localization: Arc<Localizer>,
    language: language::LanguageWork,
    comp_tx: CompSender,
    ui_tx: CapyUiSender,
    shared: Arc<SharedState>,
    chrome: Arc<CapyChrome>,
    status: crate::system_status::StatusSampler,
    pending_system_status: Option<layer_ui_kit::components::header::SystemStatus>,
    pending_window_control_order: Option<ctk::WindowControlOrder>,
    session: Box<UiSession<RenderWorker>>,
    workspaces: Option<WorkspaceController<HostStore>>,
    signals: Arc<OwnerSignals>,
    close_state: WindowCloseState,
    window_close_queued: bool,
    backgrounded: bool,
    queued_opens: std::collections::VecDeque<Vec<ctk_runtime::services::FileHandle>>,
    brush_assets_swept: bool,
    snapshot: UiSnapshot,
    shown_snapshot: Arc<UiSnapshot>,
    cursor: CanvasCursor,
    cursor_dirty: bool,
    configured_geometry: bool,
    geometry_epoch: u64,
    display_rotation: Option<(u64, DisplayRotation)>,
    size: SurfaceSize,
    scale: OutputScale,
    corner_radius: f32,
    needs_present: bool,
    pending_regions: u32,
    waiting_for_worker: bool,
    canvas_respawned: bool,
    navigation_input_ns: u64,
    view_ui_ns: u64,
    view_ui_deferred: bool,
    touch_points: HashMap<u64, [f32; 2]>,
    touch_seq: u64,
    pinch_anchor: Option<([f32; 2], f32)>,
    pan_momentum: crate::owner_state::CanvasPanMomentum,
    loupe: crate::owner_state::CanvasLoupe,
    action_seq: ctk::AckedSeq,
    last_camera_moving: bool,
    last_canvas_cursor: ctk_scene::CursorIcon,
    env_dark_override: Option<bool>,
    remembered_theme: Option<layer_ui::Theme>,
    deferred_ui_snapshot: bool,
    last_ui_notify_slot: u64,
    last_continuous_edit_ns: u64,
    active_effect_gesture: bool,
    batch_regions: u32,
    batch_force_notify: bool,
    batch_accepted_ns: u64,
    thumbnails: ThumbnailUploadQueue,
    pending_brush_swatches: Vec<(u32, Option<u64>)>,
    brush_preview: BrushPreviewUpload,
    brush_pad: BrushPreviewUpload,
    brush_textures: BrushTextureUploads,
    filter_previews: FilterPreviewUpload,
    tile_images: crate::tile_images::TileImages,
    requests: HostRequests,
    live_edit_dabs: LiveEditDabWorker,
    pixel_work: JobLane,
    proof: crate::proof_work::ProofWork,
    waveform: crate::waveform::WaveformUpload,
    navigator: NavigatorRequest,
    recording: crate::stroke_recording::RecordingWork,
    measurement_generation: u64,
    last_measure_style: Option<(OutputScale, bool)>,
    last_panel_batch: Option<layer_ui::PanelMeasurementBatch>,
    last_window_title: String,
    last_unsaved_work: bool,
    launch_probe_emitted: bool,
    launch_progress: f32,
    awaiting_document_frame: Option<u64>,
    withhold_document_snapshot: bool,
    non_canvas_focus: Arc<AtomicBool>,
    drawing_tabs: DrawingTabStore<RenderWorker>,
    recorder: Option<Arc<FrameRecorder>>,
    #[cfg(any(test, feature = "bench"))]
    bench_drain: Option<(mpsc::Sender<layer_canvas_host::frame_record::BenchDrain>, u64)>,
    #[cfg(any(test, feature = "bench"))]
    bench_downs: (u64, std::collections::VecDeque<crate::owner_state::BenchDown>),
    pen_sequence: u64,
    painting_pen: Option<u64>,
    recovery: Option<recovery::OwnerRecovery>,
    gallery: gallery::OwnerGallery,
    host_textures: Arc<SharedHostTextures>,
    pen_side_button: Option<layer_ui::PenButton>,
    system: Arc<ctk_runtime::services::SystemSettings>,
    capture_language_key: bool,
    capture_language: Option<layer_ui::UiLanguage>,
    #[cfg(any(test, feature = "test-support"))]
    all_stats: Arc<std::sync::Mutex<Vec<Arc<std::sync::Mutex<layer_canvas_host::timing::Stats>>>>>,
}

struct LiveEditDabWorker {
    worker: Option<WorkerLane>,
    owner: OwnerSender,
    epoch: u64,
    busy: bool,
    queued: Option<layer_engine::LiveEditDabJob>,
}

impl LiveEditDabWorker {
    fn new(worker: Option<WorkerLane>, owner: OwnerSender) -> Self {
        Self { worker, owner, epoch: 0, busy: false, queued: None }
    }

    fn reset_session(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.queued = None;
    }

    fn pump(&mut self, session: &mut UiSession<RenderWorker>, now_ns: u64) -> UiChange {
        let Some(worker) = self.worker.as_ref() else {
            let mut combined = UiChange::default();
            while let Some(job) = session.take_live_edit_dab_job() {
                let job_id = job.id;
                let output = job.run();
                combined = combined.merged(session.complete_live_edit_dab_job(job_id, output, now_ns));
            }
            return combined;
        };
        if let Some(job) = session.take_live_edit_dab_job() {
            self.queued = Some(job);
        }
        if self.busy {
            return UiChange::default();
        }
        let Some(job) = self.queued.take() else {
            return UiChange::default();
        };
        let epoch = self.epoch;
        let job_id = job.id;
        let Ok(request) = job.encode_request() else {
            let output = layer_engine::LiveEditDabJob::decode_reply(Err("Encode failed".into()));
            return session.complete_live_edit_dab_job(job_id, output, now_ns);
        };
        self.busy = true;
        let owner = self.owner.clone();
        worker.submit(
            layer_engine::live_edit_dabs_worker_job,
            request,
            Box::new(move |outcome| {
                owner.send(OwnerMsg::LiveEditDabsReady { epoch, job_id, outcome });
            }),
        );
        UiChange::default()
    }

    fn complete(
        &mut self,
        epoch: u64,
        job_id: u64,
        outcome: Outcome<Vec<u8>>,
        session: &mut UiSession<RenderWorker>,
        now_ns: u64,
    ) -> UiChange {
        self.busy = false;
        let change = if epoch == self.epoch {
            let reply = match outcome {
                Outcome::Done(bytes) => Ok(bytes),
                Outcome::Cancelled => Err("Cancelled".into()),
                Outcome::Failed(error) => Err(error),
            };
            let output = layer_engine::LiveEditDabJob::decode_reply(reply);
            session.complete_live_edit_dab_job(job_id, output, now_ns)
        } else {
            UiChange::default()
        };
        change.merged(self.pump(session, now_ns))
    }
}

struct OwnerTab<R: CanvasRenderer> {
    parked: Option<Box<UiSession<R>>>,
}

struct DrawingTabStore<R: CanvasRenderer> {
    tabs: layer_ui::DocumentTabs,
    entries: HashMap<u64, OwnerTab<R>>,
    startup_replaceable: bool,
}

impl<R: CanvasRenderer> DrawingTabStore<R> {
    fn new(session: &UiSession<R>) -> Self {
        let tabs = layer_ui::DocumentTabs::default();
        let mut entries = HashMap::new();
        if !session.state().tabs.is_empty() {
            entries.insert(tabs.selected(), OwnerTab { parked: None });
        }
        Self {
            tabs,
            entries,
            startup_replaceable: true,
        }
    }

    fn order(&self) -> &[u64] {
        self.tabs.order()
    }

    fn selected(&self) -> u64 {
        self.tabs.selected()
    }

    fn session_for<'a>(&'a self, active: &'a UiSession<R>, id: u64) -> Option<&'a UiSession<R>> {
        if id == self.selected() { Some(active) } else { self.entries.get(&id)?.parked.as_deref() }
    }

    fn sync_snapshot(&self, session: &UiSession<R>, snap: &mut UiSnapshot, previous: Option<&UiSnapshot>) {
        let selected = self.selected();
        let state = session.state();
        let same_tabs = previous.is_some_and(|previous| {
            self.order().len() == previous.document.tabs.len()
                && self.order().iter().zip(&previous.document.tabs).all(|(&id, prior)| {
                    self.session_for(session, id).is_some_and(|drawing| drawing.state().tabs.first().is_some_and(|tab| {
                        prior.id.parse::<u64>().ok() == Some(id) && prior.width == tab.width && prior.height == tab.height
                            && prior.active == (id == selected) && prior.modified == drawing.state().document_file.modified
                    }))
                })
        });
        let same_labels = previous.is_some_and(|previous| {
            let old = &previous.document.document_file;
            let file = &state.document_file;
            old.title() == file.title() && old.recovered == file.recovered
                && old.location == file.location && old.unsaved_name == file.unsaved_name
                && Arc::ptr_eq(&previous.settings.localization, &snap.settings.localization)
        });
        let same_new_command = previous.is_some_and(|previous| {
            let command = |snapshot: &UiSnapshot| snapshot.commands.iter().position(|c| c.id == layer_ui::CommandId::NewDocument);
            command(previous).and_then(|index| previous.commands.get(index))
                == command(snap).and_then(|index| snap.commands.get(index))
        });
        if same_tabs && same_labels && same_new_command && snap.drawing_selector_menu.is_some() {
            let previous = previous.unwrap();
            if snap.document.tabs != previous.document.tabs {
                Arc::make_mut(&mut snap.document).tabs.clone_from(&previous.document.tabs);
            }
            return;
        }
        let (tabs, labels): (Vec<_>, Vec<_>) = self.drawings(session).into_iter().unzip();
        if snap.document.tabs != tabs {
            Arc::make_mut(&mut snap.document).tabs = tabs;
        }
        let menu = self.selector(session, &labels).context_menu();
        if snap.drawing_selector_menu.as_deref() != Some(&menu) {
            snap.drawing_selector_menu = Some(Arc::new(menu));
        }
    }

    fn drawings(&self, session: &UiSession<R>) -> Vec<(layer_ui::DocumentTab, layer_ui::DocumentTabLabel)> {
        let selected = self.selected();
        self.order().iter().filter_map(|&id| {
            let drawing = self.session_for(session, id)?.state();
            let tab = drawing.tabs.first()?;
            let label = layer_ui::DocumentTabLabel::new(id, &drawing.document_file, session.localization());
            Some((layer_ui::DocumentTab {
                id: id.to_string(), active: id == selected,
                title: if self.order().len() == 1 { tab.title.clone() } else { label.title.clone() },
                location: label.location.clone(),
                modified: label.modified, width: tab.width, height: tab.height,
            }, label))
        }).collect()
    }

    fn selector(&self, session: &UiSession<R>, labels: &[layer_ui::DocumentTabLabel]) -> layer_ui::DrawingSelector {
        layer_ui::DrawingSelector::new(labels, self.selected(), &session.command(layer_ui::CommandId::NewDocument), session.localization())
            .with_order_history(self.tabs.can_undo(), self.tabs.can_redo(), session.localization())
    }

    fn phone_menu(&self, session: &UiSession<R>) -> Option<layer_ui::PhoneMenuView> {
        let menu = session.phone_menu().filter(|_| session.state().phone.menu)?;
        let labels: Vec<_> = self.drawings(session).into_iter().map(|(_, label)| label).collect();
        Some(menu.view(&self.selector(session, &labels), session.state().platform, session.localization()))
    }

    fn adopt_session(
        &mut self,
        active: &mut Box<UiSession<R>>,
        incoming: Box<UiSession<R>>,
        startup_drawing: bool,
        before: Option<u64>,
    ) {
        let replace_current = startup_drawing
            || (self.startup_replaceable
                && self.tabs.order().len() == 1
                && !active.state().document_file.modified);
        if replace_current {
            *active = incoming;
            let selected = self.tabs.selected();
            if let Some(tab) = self.entries.get_mut(&selected) {
                tab.parked = None;
            }
            self.startup_replaceable = startup_drawing;
        } else {
            let mut outgoing = std::mem::replace(active, incoming);
            outgoing.leave_window();
            let old_selected = self.tabs.selected();
            if let Some(tab) = self.entries.get_mut(&old_selected) {
                tab.parked = Some(outgoing);
            }
            let new_id = self.tabs.insert(before);
            self.entries.insert(
                new_id,
                OwnerTab { parked: None },
            );
            self.startup_replaceable = false;
        }
    }

    fn prepare_incoming(
        &mut self,
        active: &mut UiSession<R>,
        target: u64,
        make_renderer: impl FnOnce(&mut UiSession<R>, layer_core::color::DocumentColor) -> Result<R, String>,
        configure: impl FnOnce(&mut UiSession<R>, &UiSession<R>) -> Result<(), String>,
    ) -> Result<Option<Box<UiSession<R>>>, String> {
        let Some(slot) = self.entries.get_mut(&target) else { return Ok(None) };
        let Some(mut incoming) = slot.parked.take() else { return Ok(None) };
        let color = incoming.engine().document().composition().color;
        let prepared = (|| {
            let renderer = make_renderer(active, color)?;
            let (_, replaced) = incoming.replace_renderer(renderer)?;
            incoming.defer_publication(replaced);
            configure(&mut incoming, active)
        })();
        if let Err(error) = prepared {
            if !incoming.rendering_suspended() && let Ok(suspended) = incoming.suspend_renderer() { incoming.defer_publication(suspended); }
            slot.parked = Some(incoming);
            if !active.rendering_suspended() && let Ok(suspended) = active.suspend_renderer() { active.defer_publication(suspended); }
            active.set_host_error_copy(Some(layer_ui::DocumentHostErrorCopy::Document(layer_ui::DocumentHostError::CanvasStopped)));
            return Err(error);
        }
        Ok(Some(incoming))
    }

    fn select_tab(
        &mut self,
        active: &mut Box<UiSession<R>>,
        target_id: &str,
        make_renderer: impl FnOnce(&mut UiSession<R>, layer_core::color::DocumentColor) -> Result<R, String>,
        configure: impl FnOnce(&mut UiSession<R>, &UiSession<R>) -> Result<(), String>,
    ) -> Result<bool, String> {
        if active.state().document_file.busy {
            return Err(layer_ui::DocumentTransportRefusal::SwitchOperation.message(active.localization()).to_string());
        }
        let Some(target) = parse_tab_id(target_id) else {
            return Ok(false);
        };
        if !self.tabs.order().contains(&target) || target == self.tabs.selected() {
            return Ok(false);
        }
        let Some(incoming) = self.prepare_incoming(active, target, make_renderer, configure)? else {
            return Ok(false);
        };
        let mut outgoing = std::mem::replace(active, incoming);
        outgoing.leave_window();
        let old_selected = self.tabs.selected();
        if let Some(tab) = self.entries.get_mut(&old_selected) {
            tab.parked = Some(outgoing);
        }
        let _ = self.tabs.select(target);
        self.startup_replaceable = false;
        Ok(true)
    }

    fn close_active_tab(
        &mut self,
        active: &mut Box<UiSession<R>>,
        make_renderer: impl FnOnce(&mut UiSession<R>, layer_core::color::DocumentColor) -> Result<R, String>,
        configure: impl FnOnce(&mut UiSession<R>, &UiSession<R>) -> Result<(), String>,
    ) -> Result<bool, String> {
        if self.tabs.order().len() <= 1 {
            return Ok(false);
        }
        let old_id = self.tabs.selected();
        let Some(next_id) = self.tabs.after_close() else {
            return Ok(false);
        };
        let Some(incoming) = self.prepare_incoming(active, next_id, make_renderer, configure)? else {
            return Err("Next drawing tab is unavailable".into());
        };
        *active = incoming;
        self.tabs.close(old_id);
        self.entries.remove(&old_id);
        self.startup_replaceable = false;
        Ok(true)
    }

    fn reorder(&mut self, target_id: &str, before_id: Option<&str>) -> bool {
        let Some(id) = parse_tab_id(target_id) else {
            return false;
        };
        let before = match before_id {
            Some(b) => match parse_tab_id(b) {
                Some(parsed) => Some(parsed),
                None => return false,
            },
            None => None,
        };
        self.tabs.reorder(id, before)
    }

    fn order_history(&mut self, redo: bool) -> bool {
        let can = if redo {
            self.tabs.can_redo()
        } else {
            self.tabs.can_undo()
        };
        if !can {
            return false;
        }
        if redo {
            self.tabs.redo();
        } else {
            self.tabs.undo();
        }
        true
    }
}

fn enqueue_brush_swatches(
    pending: &mut Vec<(u32, Option<u64>)>,
    requests: Vec<(u32, Option<u64>)>,
) {
    for (id, known) in requests {
        if let Some(slot) = pending.iter_mut().find(|(existing, _)| *existing == id) {
            slot.1 = known;
        } else {
            pending.push((id, known));
        }
    }
}

fn poll_brush_swatches_for<R: CanvasRenderer>(
    session: &mut UiSession<R>,
    pending: &mut Vec<(u32, Option<u64>)>,
    uploads: &mut BrushTextureUploads,
) {
    if pending.is_empty() {
        return;
    }
    let active_stroke = session.engine().has_active_stroke();
    if active_stroke {
        return;
    }
    let requests = std::mem::take(pending);
    let (mut still_pending, mut drawing) = (Vec::new(), false);
    for (id, known) in requests {
        if id < layer_ui::OWN_BRUSH_FIRST {
            uploads.queue_bundled_swatch(id, known);
            continue;
        }
        if drawing || uploads.swatch_pending(id) {
            still_pending.push((id, known));
            continue;
        }
        match session.brush_swatch(id, known) {
            Ok(stamp) if stamp.as_ref().is_none_or(|stamp| stamp.pending) => {
                still_pending.push((id, known));
                drawing = true;
            }
            Ok(Some(stamp)) if !stamp.alpha.is_empty() && stamp.width > 0 && stamp.height > 0 => {
                uploads.queue_swatch(id, stamp);
            }
            _ => {}
        }
    }
    *pending = still_pending;
}

fn service_window_requests<R: CanvasRenderer>(
    session: &mut UiSession<R>, shell: &dyn ShellHandle, tabs: &layer_ui::DocumentTabs, owner: &OwnerSender,
) -> Result<u32, String> {
    use layer_ui::HostRequestKind as K;
    let mut regions = 0;
    while let Some((id, kind)) = session.state().requests.iter().find(|request| matches!(request.kind,
        K::SetFullscreen { .. } | K::AdjacentDrawing { .. } | K::SelectDrawing { .. } | K::Drawings | K::NewWindow | K::CloseWindow | K::SdrRendition | K::SoftProofSetup))
        .map(|request| (request.id, request.kind.clone()))
    {
        let mut error = None;
        match kind {
            K::SetFullscreen { fullscreen } => shell.send(ShellCmd::SetFullscreen(fullscreen)),
            K::AdjacentDrawing { forward } => if let Some(tab) = tabs.adjacent(forward) { owner.send(OwnerMsg::SelectDrawingTab(tab.to_string())) },
            K::SelectDrawing { id: tab, close: false } => owner.send(OwnerMsg::SelectDrawingTab(tab.to_string())),
            K::SelectDrawing { id: tab, close: true } => owner.send(OwnerMsg::CloseDrawingTab(tab.to_string())),
            K::Drawings => owner.send(OwnerMsg::ShowDrawings),
            K::NewWindow => error = Some(layer_ui::DocumentHostError::NewWindowUnavailable.message(session.localization())),
            K::CloseWindow => owner.send(OwnerMsg::RequestClose),
            _ => regions |= layer_ui::proof_panel::reveal(session)?.regions,
        }
        regions |= session.dispatch(UiAction::CompleteRequest { id, error })?.regions;
    }
    Ok(regions)
}

fn sync_shell_fullscreen<R: CanvasRenderer>(session: &mut UiSession<R>, layout: &ctk_runtime::state::ShellLayout) -> Result<UiChange, String> {
    let fullscreen = layout.fullscreen;
    if session.state().fullscreen == fullscreen { return Ok(UiChange::default()); }
    session.dispatch(UiAction::WindowFullscreen { fullscreen })
}

fn dispatch_session_key<R: CanvasRenderer>(
    session: &mut UiSession<R>, key: &ctk::KeyPress, pressed: bool, divider: Option<u32>,
) -> Option<(UiChange, bool)> {
    let input = key_press_to_ui_input(key, pressed, command_modifiers(key.modifiers), divider)?;
    let reply = session.input(input).ok()?;
    Some((reply.change, reply.handled))
}

fn has_pending_document_request_in<R: CanvasRenderer>(session: &UiSession<R>) -> bool {
    session
        .state()
        .requests
        .iter()
        .any(|req| matches!(req.kind, layer_ui::HostRequestKind::Document { .. }))
}

#[cfg(test)]
fn close_drawing_tab_with<R: CanvasRenderer>(
    tabs: &mut DrawingTabStore<R>,
    session: &mut Box<UiSession<R>>,
    target_id: &str,
    close_open: bool,
    select: impl FnOnce(&mut DrawingTabStore<R>, &mut Box<UiSession<R>>, &str) -> Result<bool, String>,
) -> Result<Option<(bool, UiChange)>, String> {
    let Some(id) = parse_tab_id(target_id) else {
        return Ok(None);
    };
    if !tabs.order().contains(&id) || has_pending_document_request_in(session) || !close_open {
        return Ok(None);
    }
    let was_selected = tabs.selected() == id;
    let switched = select(tabs, session, target_id)?;
    if !was_selected && !switched { return Ok(None); }
    let change = session.request_document_close()?;
    Ok(Some((switched, change)))
}

fn configure_incoming_session(
    incoming: &mut UiSession<RenderWorker>, previous: &UiSession<RenderWorker>, geometry: Geometry,
) -> Result<(), String> {
    let result = (|| {
        incoming.renderer_mut().finish_startup_catalog()?;
        let inherited = incoming.inherit_window_state(previous)?;
        incoming.defer_publication(inherited);
        incoming.renderer_mut().geometry = Some(geometry);
        incoming.renderer_mut().present_frames = true;
        Ok(())
    })();
    if result.is_err() { drop(incoming.renderer_mut().stop()); }
    result
}

fn retire_session_for_switch(
    session: &mut UiSession<RenderWorker>,
    intent: CanvasSwitchIntent,
) -> (Option<CanvasTransition>, StartGate) {
    let discarded = session.discard_trial();
    session.defer_publication(discarded);
    let reduced_motion = session.state().reduced_motion;
    let transition = session
        .engine()
        .backend()
        .switch_extent()
        .map(|extent| CanvasTransition::with_intent(extent, intent).with_reduced_motion(reduced_motion));
    let retirement = if let Some(transition) = &transition {
        session.renderer_mut().stop_for_switch(transition.clone())
    } else {
        session.renderer_mut().stop()
    };
    let start = StartGate::closed();
    let retired = start.clone();
    retirement.on_complete(move || retired.open());
    (transition, start)
}

struct WorkerSpawnEnv<'a> {
    loop_host: &'a Arc<dyn LoopHost>,
    services: &'a Arc<dyn HostServices>,
    parent: &'a Arc<dyn CanvasParent>,
    surface_lease: &'a Arc<dyn std::any::Any + Send + Sync>,
    wake: &'a Arc<dyn WakeHost>,
    chrome: &'a Arc<ctk_render::ComposedChrome>,
    localization: &'a Arc<Localizer>,
    recorder: &'a Option<Arc<FrameRecorder>>,
    comp_tx: &'a CompSender,
    ui_tx: &'a CapyUiSender,
    host_textures: &'a Arc<SharedHostTextures>,
    #[cfg(any(test, feature = "test-support"))]
    all_stats: &'a Arc<std::sync::Mutex<Vec<Arc<std::sync::Mutex<layer_canvas_host::timing::Stats>>>>>,
}

impl WorkerSpawnEnv<'_> {
    fn install_navigator(&self, renderer: &RenderWorker, retain_handoff: bool) {
        let (generation, retained) = self
            .host_textures
            .replace_navigator(renderer.navigator_handle(), retain_handoff);
        let _ = self.comp_tx.send(CompMsg::HostTexturesChanged);
        if !retained {
            let _ = self.ui_tx.send(UiMsg::App(
                CapyUiEvent::NavigatorReady { generation, ready: false },
                Delivery::BeforeRender,
            ));
        }
    }

    fn spawn(
        &self,
        color: layer_core::color::DocumentColor,
        (transition, start): (Option<CanvasTransition>, StartGate),
    ) -> Result<RenderWorker, String> {
        let retain_handoff = transition.as_ref().is_some_and(|t| t.intent().captures_held());
        #[cfg(test)]
        if let Some(pool) = self.surface_lease.downcast_ref::<fixture::DetachedWorkerPool>() {
            let renderer = pool.spawn(color, self.wake.clone(), transition);
            renderer.clock.set_dedicated_owner(true);
            renderer.set_recorder(self.recorder.clone());
            self.install_navigator(&renderer, retain_handoff);
            self.all_stats.lock().unwrap().push(renderer.stats.clone());
            return Ok(renderer);
        }
        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "ComposedUi uses Arc across native threads while Wasm chrome handles are single-threaded"))]
        let composed_ui = Arc::new(ComposedUi::new(Arc::clone(self.chrome)));
        let renderer = RenderWorker::new_with_host(
            start.host(self.loop_host.clone()).as_ref(),
            CONTENT_STAGE,
            self.services.canvas_platform(),
            self.parent.clone(),
            Some(Box::new(self.surface_lease.clone())),
            self.wake.clone(),
            color,
            self.localization.clone(),
            transition,
            Some(composed_ui),
        )?;
        renderer.clock.set_dedicated_owner(true);
        renderer.set_recorder(self.recorder.clone());
        self.install_navigator(&renderer, retain_handoff);
        #[cfg(any(test, feature = "test-support"))]
        self.all_stats.lock().unwrap().push(renderer.stats.clone());
        Ok(renderer)
    }
}

fn parse_tab_id(id: &str) -> Option<u64> {
    id.parse::<u64>().ok().filter(|&v| v > 0)
}

const NAVIGATOR_RESIZE_INTERVAL_NS: u64 = 150_000_000;
const NAVIGATION_VIEW_UI_INTERVAL_NS: u64 = 50_000_000;

#[derive(Default)]
struct NavigatorRequest {
    spec: Option<layer_ui_kit::components::charts::NavigatorOverviewSpec>,
    shown: Option<[u32; 2]>,
    resized_ns: u64,
    forwarded: (u64, u64),
    notified_ready_generation: u64,
    document_switched: bool,
}

impl NavigatorRequest {
    fn extent(&mut self, now_ns: u64) -> Option<[u32; 2]> {
        let Some(spec) = self.spec else {
            self.shown = None;
            return None;
        };
        let requested = spec.extent;
        if self.shown.is_none_or(|shown| shown != requested && now_ns >= self.resized_ns + NAVIGATOR_RESIZE_INTERVAL_NS) {
            (self.shown, self.resized_ns) = (Some(requested), now_ns);
        }
        self.shown
    }

    fn deadline(&self) -> Option<u64> {
        self.spec.filter(|spec| self.shown != Some(spec.extent)).map(|_| self.resized_ns + NAVIGATOR_RESIZE_INTERVAL_NS)
    }
}

impl OwnerRuntime {
    pub(super) fn reset_navigator_host(&mut self, clear_demand: bool) {
        let generation = self.host_textures.reset_navigator(clear_demand);
        self.navigator.shown = None;
        self.navigator.forwarded = (0, 0);
        self.navigator.notified_ready_generation = 0;
        let _ = self.comp_tx.send(CompMsg::HostTexturesChanged);
        let _ = self.ui_tx.send(UiMsg::App(
            CapyUiEvent::NavigatorReady { generation, ready: false },
            Delivery::BeforeRender,
        ));
    }

    fn sync_navigator(&mut self, now_ns: u64) -> Result<(), String> {
        if self.is_canvas_idle() || self.session.rendering_suspended() {
            return self.session.renderer_mut().set_navigator(None).map_err(|e| e.to_string());
        }
        let extent = self.navigator.extent(now_ns);
        let generation = self.host_textures.navigator_generation();
        let scale = self.scale.factor().max(0.5);
        let state = self.session.state();
        let document = state.tabs.iter().find(|t| t.active).or_else(|| state.tabs.first()).map(|t| [t.width, t.height]);
        let target = extent.zip(self.navigator.spec).zip(document).and_then(|((extent, spec), document)| {
            let [w, h] = extent.map(|side| side as f32);
            let work_area = layer_ui::NavigatorGeometry::fitted_work_area(&state.camera, document, extent)?;
            Some(layer_canvas_host::render_thread::NavigatorTarget {
                generation,
                extent,
                placement: layer_render_wgpu::OverviewPlacement {
                    bounds: [0.0, 0.0, w, h], clip: None, work_area,
                    outline_linear: spec.outline_linear, scale, opacity: 1.0,
                },
            })
        });
        self.session.renderer_mut().set_navigator(target).map_err(|e| e.to_string())
    }

    fn forward_navigator(&mut self, now_ns: u64) -> Option<u64> {
        if self.is_canvas_idle() || self.session.rendering_suspended() {
            if self.host_textures.has_navigator_image() || self.navigator.forwarded != (0, 0) {
                self.reset_navigator_host(true);
                let _ = self.session.renderer_mut().set_navigator(None);
            }
            return None;
        }
        if let Some(published) = self.host_textures.published_navigator_revision()
            && published != self.navigator.forwarded
        {
            self.navigator.forwarded = published;
            let _ = self.comp_tx.send(CompMsg::HostTexturesChanged);
            if self.navigator.notified_ready_generation != published.0 {
                self.navigator.notified_ready_generation = published.0;
                let _ = self.ui_tx.send(UiMsg::App(
                    CapyUiEvent::NavigatorReady { generation: published.0, ready: true },
                    Delivery::BeforeRender,
                ));
            }
        }
        let deadline = self.navigator.deadline()?;
        if now_ns >= deadline && let Err(error) = self.sync_navigator(now_ns) { self.surface_host_error(error); }
        self.navigator.deadline()
    }

    fn now_ns(&self) -> u64 {
        self.shared.now_ns()
    }

    fn host_frame(&self) -> Option<HostFrame> {
        self.shared.host_frame()
    }

    fn pace_period_ns(&self) -> u64 {
        self.host_frame()
            .map_or_else(|| self.session.engine().backend().clock.period(), |frame| frame.period_ns)
            .max(1_000_000)
    }

    fn logical_viewport(&self) -> [f32; 2] {
        self.size.logical_size(self.scale).map(|n| n.max(1) as f32)
    }
    fn physical_extent(&self) -> [u32; 2] { self.size.physical_extent(self.scale) }

    fn geometry(&self) -> Geometry {
        Geometry {
            epoch: self.geometry_epoch,
            position: [0, 0],
            scale: self.scale,
            corner_radius: self.corner_radius,
        }
    }

    fn prepare_startup(&mut self) -> Result<(), String> {
        let engine = self.session.engine();
        let transform = engine.transform_preview().is_some();
        if engine
            .backend()
            .startup_needs_update(engine.document(), engine.brush(), transform)
        {
            if self.deferred_ui_snapshot {
                self.deferred_ui_snapshot = false;
                self.view_ui_deferred = false;
                let now_ns = self.now_ns();
                self.last_ui_notify_slot = self.session.engine().backend().clock.presentation(now_ns);
                self.show_snapshot(Arc::new(self.snapshot.clone()));
            }
            let (document, brush) = (self.session.engine().document().clone(), self.session.engine().brush().clone());
            self.session
                .renderer_mut()
                .prepare_startup(document, brush, transform)?;
        }
        Ok(())
    }

    fn stroke_pacing(&self) -> bool {
        let engine = self.session.engine();
        engine.backend().startup.brush_ready
            && self.session.state().layer_tools.tool == layer_ui::LayerCanvasTool::Paint
            && (engine.has_active_stroke() || engine.has_pending_input())
            && !engine.has_pending_document_edits()
            && engine.transform_preview().is_none()
    }

    fn pace_context(&self, now_ns: u64, period_ns: u64, navigating: bool) -> PaceContext {
        PaceContext {
            now_ns,
            period_ns,
            navigating,
            stroke_pacing: self.stroke_pacing(),
            fresh_input: self.session.engine().has_pending_input(),
        }
    }

    fn view_only_frame(&self, now_ns: u64) -> bool {
        let engine = self.session.engine();
        self.navigating_now(now_ns) && !engine.has_active_stroke() && !engine.has_pending_input() && !engine.has_pending_document_edits()
    }

    fn worker_admits(&mut self, now_ns: u64, expedite: bool) -> bool {
        let view_only = self.view_only_frame(now_ns);
        let renderer = self.session.renderer_mut();
        for registered in [false, true] {
            if registered {
                renderer.park();
            }
            if renderer.ready_for(view_only).unwrap_or(false) && (expedite || renderer.submit_open()) {
                return true;
            }
        }
        false
    }

    fn navigating(&self, now_ns: u64, period_ns: u64) -> bool {
        self.pan_momentum.is_coasting()
            || (self.navigation_input_ns != 0
                && now_ns.saturating_sub(self.navigation_input_ns) < period_ns * 2)
    }

    fn navigating_now(&self, now_ns: u64) -> bool {
        self.navigating(now_ns, self.pace_period_ns())
    }

    fn view_ui_due_ns(&self, delivered_ns: u64) -> u64 {
        let period = self.pace_period_ns();
        delivered_ns.saturating_add(NAVIGATION_VIEW_UI_INTERVAL_NS)
            .min(self.navigation_input_ns.saturating_add(period * 2))
    }

    fn loop_demand(&self, navigating: bool, now_ns: u64) -> Demand {
        let has_fresh_input = self.needs_present
            || self.session.engine().has_pending_input()
            || self.session.input_ui_pending();
        owner_frame_demand(navigating, has_fresh_input, self.frame_demand(now_ns))
    }

    fn launch_readiness(&self) -> layer_ui::LaunchReadiness {
        let backend = self.session.engine().backend();
        layer_ui::LaunchReadiness {
            canvas: backend.startup.canvas_ready && !self.gallery.awaits_launch_drawing(),
            chrome: !self.session.uses_glass() || backend.glass_ready(),
            presenter_generation: backend.presenter_generation(),
            failed: self.session.rendering_suspended() || self.session.state().host_error.is_some(),
        }
    }

    fn startup_shaders(&self) -> f32 {
        self.session.engine().backend().startup.shaders.min(layer_ui::LAUNCH_PROGRESS_CAP)
    }

    fn launch_progress_due(&self) -> bool {
        !self.session.launch_state(self.launch_readiness()).finished && self.startup_shaders() > self.launch_progress
    }

    pub(super) fn active_document_id(&self) -> (u64, layer_core::PortableId) {
        let doc = self.session.engine().document();
        (doc.owner, doc.scene().artwork().id)
    }

    pub(super) fn matching_presented_receipt(&self) -> Option<layer_canvas_host::render_thread::PresentedReceipt> {
        self.session.engine().backend().presented_receipt().filter(|r| r.document == self.active_document_id())
    }

    fn startup_backdrop(&self) -> bool {
        let launch = self.session.launch_state(self.launch_readiness());
        !launch.finished && !launch.visible && self.matching_presented_receipt().is_none()
    }

    fn effective_brush_loading(&self) -> Option<layer_ui::BrushLoadingView> {
        let open_awaiting = self.gallery.flight.as_ref().is_some_and(|f| f.is_adopted_open_for(self.active_document_id().0) && !f.ready);
        self.session.brush_loading_when(self.awaiting_document_frame.is_none() && !open_awaiting)
    }

    fn brush_loading_due(&self) -> bool {
        self.effective_brush_loading() != self.snapshot.brush_loading
    }

    fn publish_launch_progress(&mut self) {
        let progress_due = self.launch_progress_due();
        let backdrop_changed = self.startup_backdrop() != self.snapshot.startup_backdrop;
        if progress_due || backdrop_changed {
            if progress_due {
                self.launch_progress = self.startup_shaders();
            }
            let change = UiChange { revision: self.session.state().revision, regions: layer_ui::regions::HOST, ..Default::default() };
            self.publish_snapshot(change, SnapshotSource::Change);
        }
        if self.brush_loading_due() {
            let change = UiChange { revision: self.session.state().revision, regions: layer_ui::regions::SETTINGS_BAR, ..Default::default() };
            self.publish_snapshot(change, SnapshotSource::Change);
        }
    }

    fn launch_request_due(&self) -> bool {
        let frame = self.session.launch_state(self.launch_readiness()).frame;
        self.session.engine().backend().launch_request_due(frame)
    }

    fn is_canvas_idle(&self) -> bool {
        self.gallery.is_canvas_idle()
            && (self.session.launch_state(self.launch_readiness()).finished
                || self.session.engine().backend().is_retired())
    }

    fn frame_demand(&self, now_ns: u64) -> Demand {
        let canvas_idle = self.is_canvas_idle();
        self.shared.composed_chrome.set_canvas_idle(canvas_idle || self.session.rendering_suspended());
        if canvas_idle {
            self.session.sync_shader_idle(layer_render::FrameDemand::Wait);
        }
        if self.waiting_for_worker || self.session.rendering_suspended() || canvas_idle {
            return Demand::Wait;
        }
        let demand = model_demand(self.session.frame_demand(), |deadline| self.session.clock_deadline_ns(deadline, now_ns));
        let view_ui_due = self.view_ui_due_ns(self.view_ui_ns);
        let demand = if self.view_ui_deferred && !self.session.engine().has_active_stroke() {
            demand.sooner(Demand::WaitUntil(view_ui_due))
        } else {
            demand
        };
        let demand = if self.pan_momentum.is_coasting() || self.loupe.is_moving() {
            demand.sooner(Demand::Animate)
        } else if let Some(due) = self.pan_momentum.next_deadline_ns() {
            demand.sooner(Demand::WaitUntil(due))
        } else {
            demand
        };
        if self.needs_present
            || self.launch_request_due()
            || self.session.holding_input()
            || self
                .awaiting_document_frame
                .is_some_and(|baseline| self.session.engine().metrics().frames <= baseline)
            || (self.close_state == WindowCloseState::AwaitingSessionCapture
                && self.session.capture_waiting())
        {
            demand.sooner(Demand::Work)
        } else {
            demand
        }
    }

    fn in_continuous_document_edit(&self, now_ns: u64) -> bool {
        if self.active_effect_gesture {
            return true;
        }
        if self.last_continuous_edit_ns == 0 {
            return false;
        }
        let period = self.pace_period_ns();
        now_ns.saturating_sub(self.last_continuous_edit_ns) < period * 2
    }

    fn note_action_continuity(&mut self, action: &UiAction, now_ns: u64) {
        if is_continuous_document_edit(action) {
            self.last_continuous_edit_ns = now_ns;
        }
        match action {
            UiAction::Effect {
                action: EffectAction::Gesture { phase, .. },
            } => match phase {
                ContactPhase::Down | ContactPhase::Move => {
                    self.active_effect_gesture = true;
                    self.last_continuous_edit_ns = now_ns;
                }
                ContactPhase::Up | ContactPhase::Cancel => {
                    self.active_effect_gesture = false;
                }
            },
            UiAction::Control { input } => match input {
                layer_ui::ControlInput::Down { action, .. } | layer_ui::ControlInput::Move { action, .. }
                    if is_continuous_document_edit(action) =>
                {
                    self.active_effect_gesture = true;
                    self.last_continuous_edit_ns = now_ns;
                }
                layer_ui::ControlInput::Up { .. } | layer_ui::ControlInput::Cancel { .. } => {
                    self.active_effect_gesture = false;
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn publish_recording(&mut self, result: Result<(), String>) {
        let mut regions = 0;
        if let Err(error) = result {
            self.session.notify_window(error);
            regions = layer_ui::regions::HOST;
        }
        self.snapshot.recording_button = self.recording.view();
        self.publish_snapshot(UiChange { revision: self.session.state().revision, regions, ..Default::default() }, SnapshotSource::Action);
    }

    fn poll_color_adoption(&mut self) {
        match self.requests.poll_colors(&mut self.drawing_tabs, &mut self.session) {
            Ok(Some(change)) => {
                self.publish_snapshot(change, SnapshotSource::Action);
            }
            Ok(None) => self.publish_progress(),
            Err(error) => self.surface_host_error(error),
        }
        self.drain_queued_requests();
    }

    fn publish_progress(&mut self) {
        if self.snapshot.progress != self.requests.progress(self.drawing_tabs.selected()) {
            self.publish_snapshot(UiChange { revision: self.session.state().revision, ..Default::default() }, SnapshotSource::Action);
        }
    }

    fn sync_tabs_snapshot(&mut self, snap: &mut UiSnapshot) {
        snap.progress = self.requests.progress(self.drawing_tabs.selected());
        self.drawing_tabs.sync_snapshot(&self.session, snap, Some(&self.snapshot));
        snap.phone_menu = self.drawing_tabs.phone_menu(&self.session).map(Arc::new);
        let menu = self.workspaces.as_ref().map(|workspace| &workspace.view.switcher_menu);
        if snap.workspace_switcher_menu.as_deref() != menu {
            snap.workspace_switcher_menu = menu.cloned().map(Arc::new);
        }
        let options = self.workspaces.as_ref().map(|workspace| &workspace.view.switcher_options);
        if snap.workspace_switcher_options.as_deref() != options {
            snap.workspace_switcher_options = options.cloned().map(Arc::new);
        }
        let manager = self.workspaces.as_ref().map(|workspace| &workspace.view).filter(|view| view.presented());
        if snap.workspace_manager.as_deref() != manager {
            snap.workspace_manager = manager.cloned().map(Arc::new);
        }
        snap.glass_prepared = self.session.engine().backend().glass_ready();
        let active_doc = self.session.engine().document();
        let active_canvas_size = active_doc.composition().size;
        (snap.navigator_generation, snap.navigator_handoff) = self.host_textures.navigator_snapshot_state();
        let active_paper_color = gallery::active_document_paper_color(active_doc);
        let gallery = self.gallery.view(
            self.drawing_tabs.order(),
            self.drawing_tabs.selected(),
            active_canvas_size,
            active_paper_color,
            |tab_id| {
                self.drawing_tabs
                    .session_for(&self.session, tab_id)
                    .map(|s| s.engine().document().composition().size)
            },
            &self.localization,
        );
        let gallery_shown = gallery.screen == layer_ui::gallery::ScreenMode::Gallery;
        self.session.set_gallery_shown(gallery_shown);
        self.shared.composed_chrome.set_canvas_hidden(gallery_shown);
        self.shared.composed_chrome.set_uses_glass(self.session.uses_glass());
        if *snap.gallery != gallery {
            snap.gallery = Arc::new(gallery);
        }
        snap.system_bars = layer_ui::SystemBars::for_phone(
            snap.settings.platform,
            self.session.device_class(),
            self.session.phone_layout().as_ref(),
            gallery_shown,
            snap.settings.theme,
        );
        snap.brush_loading = self.effective_brush_loading();
        snap.startup_backdrop = self.startup_backdrop();
    }

    pub(super) fn publish_gallery_transition_now(&mut self) {
        self.withhold_document_snapshot = false;
        let mut snap = self.snapshot.clone();
        snap.acked_action_seq = self.sync_acked_seq();
        self.sync_tabs_snapshot(&mut snap);
        self.snapshot = snap;
        self.sync_window_title();
        let arc = Arc::new(self.snapshot.clone());
        self.shared.model.snapshot.store(Arc::new(Some(arc.clone())));
        self.show_snapshot(arc);
    }

    fn show_snapshot(&mut self, snapshot: Arc<UiSnapshot>) {
        self.shown_snapshot = snapshot.clone();
        let _ = self.ui_tx.send(UiMsg::Snapshot(snapshot));
    }

    pub(super) fn publish_glass_prepared(&mut self) {
        let prepared = self.session.engine().backend().glass_ready();
        self.snapshot.glass_prepared = prepared;
        if self.shown_snapshot.glass_prepared == prepared {
            return;
        }
        let mut shown = (*self.shown_snapshot).clone();
        shown.glass_prepared = prepared;
        self.show_snapshot(Arc::new(shown));
    }

    fn workspace_presentation_stale(&self) -> bool {
        let Some(view) = self.workspaces.as_ref().map(|workspace| &workspace.view) else { return false };
        self.snapshot.workspace_manager.as_deref() != Some(view).filter(|view| view.presented())
            || self.snapshot.workspace_switcher_menu.as_deref() != Some(&view.switcher_menu)
            || self.snapshot.workspace_switcher_options.as_deref() != Some(&view.switcher_options)
    }

    fn show_next_language(&mut self) {
        self.capture_language = Some(crate::capy_app::next_shipped_language(self.localization.language()));
        self.request_language();
    }

    fn request_language(&mut self) {
        let preference = self.capture_language.map_or(self.session.state().settings.language, layer_ui::LanguagePreference::Explicit);
        self.language.request(preference, &self.system.languages);
    }

    fn publish_language(&mut self) {
        let Some(localization) = self.language.publish(self.session.localization_input_busy()) else { return };
        self.localization = localization.clone();
        self.session.set_localization(localization.clone());
        let relabeled = match self.workspaces.as_mut() {
            Some(workspaces) => if workspaces.set_localization(localization) { workspaces.tick(&mut self.session, wall_now_ms()) } else { UiChange::default() },
            None => UiChange::default(),
        };
        let change = UiChange { revision: self.session.state().revision, regions: layer_ui::regions::ALL, presentation_wake: true, ..Default::default() };
        self.apply_workspace_change(relabeled.merged(change));
    }

    fn sync_window_title(&mut self) {
        let state = self.session.state();
        let title = format_window_title(
            &state.tabs,
            state.document_file.modified,
            self.localization.language().app_name(),
        );
        if title != self.last_window_title {
            self.last_window_title = title.clone();
            self.shell.send(ShellCmd::SetTitle(title));
        }
    }

    fn session_paint_ready(&self) -> bool {
        let engine = self.session.engine();
        !self.session.workspace_read_only()
            && self.session.paint_ready()
            && engine.backend().paint_ready(
                engine.document(),
                engine.configured_brush(),
                engine.transform_preview().is_some(),
            )
    }

    fn launch_settled(&self) -> bool {
        let engine = self.session.engine();
        let backend = engine.backend();
        backend.startup.canvas_ready
            && self.session_paint_ready()
            && (self.is_canvas_idle() || engine.metrics().frames != 0 && backend.frames_idle())
    }

    fn maybe_emit_launch_probe(&mut self) {
        if self.launch_probe_emitted
            || !self.configured_geometry
            || !self.services.wants_launch_probe()
            || !self.launch_settled()
        {
            return;
        }
        let Some(surface) = self.session.engine().backend().surface_probe_info() else {
            return;
        };
        let probe = LaunchProbeInfo {
            process_id: std::process::id(),
            ready_qpc_ns: self.now_ns(),
            viewport: self.logical_viewport(),
            density: self.scale.factor().max(0.5),
            backend: surface.backend,
            adapter: surface.adapter,
            format: surface.format,
            present_mode: surface.present_mode,
            buffer_extent: surface.buffer_extent,
            maximum_frame_latency: surface.maximum_frame_latency,
            swap_chain_addresses: surface.swap_chain_addresses,
        };
        self.launch_probe_emitted = true;
        self.services.on_launch_probe(probe);
    }

    fn set_awaiting_document_frame(&mut self, baseline: Option<u64>) {
        self.awaiting_document_frame = baseline;
        self.withhold_document_snapshot = baseline.is_some();
        self.shared.canvas_geometry.set_content_starting(baseline.is_some());
    }

    fn maybe_complete_document_frame(&mut self) {
        self.canvas_respawned &= !self.matching_presented_receipt().is_some_and(|receipt| receipt.complete);
        let Some(baseline) = self.awaiting_document_frame else {
            return;
        };
        let engine = self.session.engine();
        let backend = engine.backend();
        let submitted = engine.metrics().frames.saturating_sub(baseline);
        if submitted <= backend.undrawn_frames()
            || !backend.startup.canvas_ready
            || self.matching_presented_receipt().is_none()
        {
            return;
        }
        self.set_awaiting_document_frame(None);
        self.sync_open_flight_release(false);
        let full_change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::ALL | std::mem::take(&mut self.pending_regions),
            ..Default::default()
        };
        self.publish_snapshot(full_change, SnapshotSource::Action);
        if self.gallery.is_enabled() {
            self.refresh_gallery_snapshot_gpu();
        }
    }

    fn focus_canvas_if_needed(&self) {
        if self.non_canvas_focus.swap(false, Ordering::AcqRel) {
            let _ = self.ui_tx.send(UiMsg::ContentFocus);
        }
    }

    fn dispatch_host_requests(&mut self, change: &mut UiChange) {
        if change.regions & layer_ui::regions::HOST == 0 { return; }
        let untitled = self.gallery.is_enabled().then(|| {
            let stack = self.gallery.pending_new.as_ref().and_then(|(s, _)| s.as_deref());
            self.gallery_untitled_number(stack, None)
        });
        let creating_order = self
            .gallery
            .is_enabled()
            .then(|| self.session.new_drawing_order().cloned())
            .flatten();
        match self.requests.dispatch(&self.drawing_tabs.tabs, &mut self.session, self.shell.as_ref(), self.screen, untitled) {
            Ok(regions) => {
                change.regions |= regions;
                change.revision = self.session.state().revision;
            }
            Err(error) => self.session.raise_request_failure(error),
        }
        if self.gallery.is_enabled() {
            let creating = self.gallery.pending_new.is_some()
                && self.session.new_drawing_view().is_none()
                && self.requests.busy();
            self.gallery.state.creating_new = creating;
            if creating {
                self.ensure_creating_gallery_tile(creating_order.as_ref());
            }
        }
        match self.service_gallery_requests() {
            Ok(regions) => {
                change.regions |= regions;
                change.revision = self.session.state().revision;
            }
            Err(error) => self.session.raise_request_failure(error),
        }
    }

    fn sync_acked_seq(&mut self) -> u64 {
        self.action_seq.reconcile(self.session.earliest_deferred_action_seq());
        self.action_seq.get()
    }

    fn publish_acked_session(&mut self, mut change: UiChange, include_proof: bool) -> UiSnapshot {
        change.regions |= if include_proof { std::mem::take(&mut self.batch_regions) } else { self.batch_regions };
        let ack = self.sync_acked_seq();
        if include_proof {
            let proof = self.proof.revision(self.session.engine().backend().proof_owner);
            self.snapshot.publish_session_with_proof(
                &mut self.session, change, ack, Some(proof), |session| self.proof.sync(session),
            )
        } else {
            self.snapshot.publish_session(&mut self.session, change, ack)
        }
    }

    fn publish_snapshot(&mut self, mut change: UiChange, source: SnapshotSource) {
        let batched = std::mem::take(&mut self.batch_force_notify);
        let ack_advanced = self.sync_acked_seq() != self.snapshot.acked_action_seq;
        let force_notify_ui = matches!(source, SnapshotSource::Action) || batched || ack_advanced;
        let effective_source = if force_notify_ui { SnapshotSource::Action } else { source };
        change.regions |= std::mem::take(&mut self.batch_regions);
        if force_notify_ui || change.regions != 0 || change.presentation_wake { self.update_cursor(); }
        if change.regions & layer_ui::regions::SETTINGS != 0 { self.request_language(); }
        self.dispatch_host_requests(&mut change);
        if self.withhold_document_snapshot {
            self.batch_regions |= change.regions;
            self.batch_force_notify |= batched;
            return;
        }
        let hdr_display = self.session.renderer_mut().hdr_display;
        let hdr_display_changed = hdr_display != self.session.state().hdr_display_available;
        let view = self.session.sync_hdr_view(hdr_display);
        change = change.merged(view.change);
        if let Err(error) = self.session.renderer_mut().set_hdr_view(view.rendition, view.preview_sdr) { eprintln!("HDR viewing: {error}"); }
        if change.regions == 0 && !force_notify_ui {
            return;
        }
        self.pending_regions &= !change.regions;
        if change.regions & (layer_ui::regions::BRUSH | layer_ui::regions::DOCUMENT) != 0 {
            self.tile_images.retry(&self.session);
        }
        if change.regions & (layer_ui::regions::BRUSH | layer_ui::regions::DOCUMENT | layer_ui::regions::CAMERA | layer_ui::regions::SETTINGS) != 0 {
            self.brush_preview.pending = self.brush_preview.enabled();
            self.brush_pad.pending = self.brush_pad.enabled();
        }
        let mut next = self.publish_acked_session(change, true);
        next.launch.progress = if next.launch.finished { 1.0 } else { self.launch_progress };
        self.sync_tabs_snapshot(&mut next);
        self.snapshot = next;
        self.remember_theme();
        self.sync_window_title();
        let arc = self.share_snapshot();
        let now_ns = self.now_ns();
        let active_stroke = self.session.engine().has_active_stroke();
        let same_slot_continuous = self.in_continuous_document_edit(now_ns)
            && self.last_ui_notify_slot != 0
            && self.session.engine().backend().clock.presentation(now_ns)
                == self.last_ui_notify_slot;
        let view_only = change.regions & layer_ui::regions::CAMERA != 0
            && change.regions & !(layer_ui::regions::CAMERA | CHROME_IGNORED_REGIONS) == 0;
        let delivery = if view_only && !hdr_display_changed && self.navigating_now(now_ns) {
            self.view_ui_deferred = true;
            SnapshotDelivery::Defer
        } else {
            classify_snapshot_delivery(change.regions, effective_source, hdr_display_changed, active_stroke, same_slot_continuous)
        };
        match delivery {
            SnapshotDelivery::SendNow => {
                self.deferred_ui_snapshot = false;
                self.last_ui_notify_slot =
                    self.session.engine().backend().clock.presentation(now_ns);
                self.show_snapshot(arc);
            }
            SnapshotDelivery::Defer => {
                self.deferred_ui_snapshot = true;
            }
            SnapshotDelivery::Skip => {}
        }
    }

    fn share_snapshot(&self) -> Arc<UiSnapshot> {
        let snapshot = Arc::new(self.snapshot.clone());
        self.shared.model.snapshot.store(Arc::new(Some(snapshot.clone())));
        snapshot
    }

    fn flush_batch_snapshot(&mut self) {
        if !self.batch_force_notify && self.batch_regions == 0 {
            return;
        }
        let regions = std::mem::take(&mut self.batch_regions);
        let force = std::mem::take(&mut self.batch_force_notify);
        let accepted_ns = std::mem::take(&mut self.batch_accepted_ns);
        let change = UiChange {
            revision: self.session.state().revision,
            regions,
            ..Default::default()
        };
        self.publish_snapshot(change, if force { SnapshotSource::Action } else { SnapshotSource::Change });
        if accepted_ns > 0 {
            let elapsed = self.now_ns().saturating_sub(accepted_ns);
            self.shared
                .telemetry
                .action_to_snapshot_ns
                .lock()
                .unwrap()
                .push(elapsed);
        }
    }

    fn flush_deferred_ui_snapshot(&mut self, view_due: bool) {
        if !self.deferred_ui_snapshot || self.session.engine().has_active_stroke() || self.view_ui_deferred && !view_due {
            return;
        }
        let now_ns = self.now_ns();
        let slot = self.session.engine().backend().clock.presentation(now_ns);
        if self.in_continuous_document_edit(now_ns)
            && self.last_ui_notify_slot != 0
            && slot == self.last_ui_notify_slot
        {
            return;
        }
        self.deferred_ui_snapshot = false;
        self.last_ui_notify_slot = slot;
        self.show_snapshot(Arc::new(self.snapshot.clone()));
    }

    fn sync_status_activity(&mut self) {
        let live = self.session.engine().has_active_stroke() || self.session.engine().has_pending_input();
        self.status.set_live_ink(live);
        if !live && let Some(status) = self.pending_system_status.take() {
            let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::SystemStatus(status), Delivery::BeforeRender));
        }
        if !live && let Some(order) = self.pending_window_control_order.take() {
            let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::WindowControlOrder(order), Delivery::BeforeRender));
        }
    }

    fn sync_canvas_cursor(&mut self) {
        use {ctk_scene::CursorIcon as Icon, layer_ui::CanvasSystemCursor as Canvas};
        let next_cursor = match self.session.canvas_system_cursor() {
            Canvas::Hidden => Icon::Hidden,
            Canvas::Grab => Icon::Grab,
            Canvas::ZoomIn => Icon::ZoomIn,
            Canvas::ZoomOut => Icon::ZoomOut,
            Canvas::Crosshair => Icon::Crosshair,
            Canvas::EwResize => Icon::EwResize,
        };
        if self.last_canvas_cursor != next_cursor {
            self.last_canvas_cursor = next_cursor;
            let _ = self.ui_tx.send(UiMsg::App(
                CapyUiEvent::CanvasCursorHint(next_cursor),
                ctk_runtime::state::Delivery::Inline,
            ));
        }
    }

    fn request_thumbnails(&mut self, drawing: u64, layers: Vec<(u64, u64, bool)>, released: Vec<(u64, u64, bool)>) {
        if drawing != self.session.state().document_file.drawing { return; }
        self.thumbnails.forget(released);
        self.thumbnails.enqueue(layers);
        let now_ns = self.now_ns();
        self.pump_deferred_thumbnails(now_ns);
    }

    fn pump_deferred_thumbnails(&mut self, now_ns: u64) {
        let period = self.pace_period_ns();
        if !thumbnail_pump_ready(
            !self.thumbnails.deferred.is_empty(),
            self.session.engine().has_pending_document_edits()
                || self.session.engine().has_scene_preview(),
            self.session.engine().has_active_stroke(),
            self.in_continuous_document_edit(now_ns),
            self.thumbnails.full(),
            self.thumbnails.last_submit_ns,
            now_ns,
            period,
        ) {
            return;
        }
        while !self.thumbnails.full() && let Some((layer_id, mask, revision)) = self.thumbnails.pop_next_deferred() {
            let Some(target) = layer_render::ThumbnailTarget::from_wire_id(layer_id) else {
                continue;
            };
            let req_id = self.thumbnails.alloc_req_id();
            if self
                .session
                .renderer_mut()
                .request_thumbnail(req_id, target)
                .is_ok()
            {
                self.thumbnails
                    .mark_pending(req_id, layer_id, mask, revision, now_ns);
            }
        }
    }

    fn request_brush_swatches(&mut self, requests: Vec<(u32, Option<u64>)>) {
        enqueue_brush_swatches(&mut self.pending_brush_swatches, requests);
        self.poll_brush_swatches();
    }

    fn poll_brush_swatches(&mut self) {
        poll_brush_swatches_for(
            &mut self.session,
            &mut self.pending_brush_swatches,
            &mut self.brush_textures,
        );
    }

    fn close_drawing_tab(&mut self, target_id: &str) -> Result<(), String> {
        let Some(id) = parse_tab_id(target_id) else { return Ok(()); };
        if self.close_state != WindowCloseState::Open
            || !self.drawing_tabs.order().contains(&id)
            || has_pending_document_request_in(&self.session)
        {
            return Ok(());
        }
        if self.drawing_tabs.selected() != id {
            self.select_drawing_tab_without_flush(target_id)?;
            if self.drawing_tabs.selected() != id { return Ok(()); }
        }
        let change = self.session.request_document_close()?;
        self.publish_snapshot(change, SnapshotSource::Action);
        self.service_document_close();
        Ok(())
    }

    fn reorder_drawing_tab(&mut self, target_id: &str, before_id: Option<&str>) -> bool {
        if !self.drawing_tabs.reorder(target_id, before_id) {
            return false;
        }
        let change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::DOCUMENT,
            ..Default::default()
        };
        self.publish_snapshot(change, SnapshotSource::Action);
        true
    }

    fn drawing_tab_order_history(&mut self, redo: bool) -> bool {
        if !self.drawing_tabs.order_history(redo) {
            return false;
        }
        let change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::DOCUMENT,
            ..Default::default()
        };
        self.publish_snapshot(change, SnapshotSource::Action);
        true
    }

    fn poll_layer_thumbnails(&mut self) {
        let active_stroke = self.session.engine().has_active_stroke();
        self.thumbnails
            .flush_deferred_uploads(&self.comp_tx, active_stroke);
        while let Some(cancelled) = self.session.renderer_mut().take_cancelled_thumbnail() {
            self.thumbnails.cancel_pending(cancelled);
        }
        let space = self.session.engine().backend().view_color.space();
        while let Some(result) = self.session.renderer_mut().take_thumbnail() {
            if let Ok(image) = result { self.thumbnails.prepare(&self.pixel_work, image, space); }
        }
    }

    fn handle_dispatch_proof_async(
        &mut self,
        action: layer_ui::proof_panel::ProofAction,
        seq: u64,
        accepted_ns: u64,
    ) {
        self.action_seq.acknowledge(seq, self.session.earliest_deferred_action_seq());
        match layer_ui::proof_panel::apply(&mut self.session, action) {
            Ok(change) => {
                self.pending_regions |= change.regions;
                if change.needs_present() {
                    self.needs_present = true;
                }
                self.batch_regions |= change.regions;
                self.batch_force_notify = true;
                self.batch_accepted_ns = self.batch_accepted_ns.max(accepted_ns);
            }
            Err(_) => {
                self.batch_force_notify = true;
            }
        }
    }

    fn remember_theme(&mut self) {
        let theme = if self.resolved_dark() { layer_ui::Theme::Dark } else { layer_ui::Theme::Light };
        if self.remembered_theme.replace(theme) != Some(theme) {
            self.services.remember_theme(theme);
        }
    }

    fn resolved_dark(&self) -> bool {
        self.env_dark_override
            .unwrap_or_else(|| !matches!(self.snapshot.settings.theme, layer_ui::Theme::Light))
    }

    fn sync_host_measurements(&mut self) -> u32 {
        let viewport = self.logical_viewport();
        let scale_f = self.scale.factor().clamp(0.5, 8.0);
        let dark = self.resolved_dark();
        if self.last_measure_style != Some((self.scale, dark)) {
            self.last_measure_style = Some((self.scale, dark));
            self.measurement_generation = self.measurement_generation.saturating_add(1).max(1);
        }
        let mut regions = 0u32;
        let layout = &self.snapshot.layout.workspace.layout;
        let height = layout.header.size.height();
        if layout.header_presentation.height != height
            && let Ok(change) = self.session.dispatch(layer_ui::UiAction::MeasureHeader {
                height, items: layout.header_presentation.items.clone(), menu: layout.header_presentation.menu,
            })
        {
            regions |= change.regions;
            self.snapshot = self.publish_acked_session(change, false);
        }
        let batch = layer_ui_app::measure_panel_batch(
            &self.snapshot,
            viewport,
            scale_f,
            dark,
            self.measurement_generation,
        );
        if self.last_panel_batch.as_ref() != Some(&batch)
            && let Ok(change) = self.session.dispatch(layer_ui::UiAction::MeasurePanels { measurements: batch.clone() })
        {
            self.last_panel_batch = Some(batch);
            regions |= self.publish_measurement(change);
        }
        let drawer_action = layer_ui_app::measure_column_drawers_action(&self.snapshot, viewport);
        if let Ok(change) = self.session.dispatch(drawer_action) {
            regions |= self.publish_measurement(change);
        }
        regions
    }

    fn publish_measurement(&mut self, change: UiChange) -> u32 {
        let regions = change.regions;
        if regions != 0 {
            self.snapshot = self.publish_acked_session(change, false);
        }
        regions
    }

    fn handle_dispatch_async(
        &mut self,
        action: layer_ui::UiAction,
        seq: u64,
        accepted_ns: u64,
    ) {
        if let UiAction::PrintProof { document_epoch, drawing, edit } = action {
            let owner = self.session.engine().backend().proof_owner;
            let active = self.drawing_tabs.selected().to_string();
            if document_epoch == self.session.state().document_file.epoch && drawing.as_deref() == Some(active.as_str()) {
                self.proof.edit(&self.session, owner, edit);
            }
            self.action_seq.acknowledge(seq, self.session.earliest_deferred_action_seq());
            self.batch_regions |= layer_ui::regions::DOCUMENT | layer_ui::regions::COMMANDS;
            self.batch_force_notify = true;
            self.batch_accepted_ns = self.batch_accepted_ns.max(accepted_ns);
            return;
        }
        if !self.workspace_admits(&action) {
            self.action_seq.acknowledge(seq, self.session.earliest_deferred_action_seq());
            self.batch_force_notify = true;
            self.batch_accepted_ns = self.batch_accepted_ns.max(accepted_ns);
            return;
        }
        self.stop_pan_momentum();
        let now_ns = self.now_ns();
        self.note_action_continuity(&action, now_ns);
        let moving = matches!(
            action,
            layer_ui::UiAction::DragDivider {
                phase: ContactPhase::Move,
                ..
            } | layer_ui::UiAction::DragWorkspace {
                phase: ContactPhase::Move,
                ..
            } | layer_ui::UiAction::ResizeFloating {
                phase: ContactPhase::Move,
                ..
            }
        );
        let restores_settings = matches!(action, UiAction::RestoreSettings { .. } | UiAction::RestoreSavedSettings { .. });
        let result = self.session.dispatch_user_action_with_seq(action, seq);
        self.action_seq.acknowledge(seq, self.session.earliest_deferred_action_seq());
        match result {
            Ok(mut change) => {
                if restores_settings {
                    self.requests.note_settings_restored(&self.session.state().settings);
                }
                self.dispatch_host_requests(&mut change);
                self.pending_regions |= change.regions;
                if change.needs_present() {
                    self.needs_present = true;
                }
                if !moving
                    && (change.regions
                        & (layer_ui::regions::LAYOUT | layer_ui::regions::CUSTOMIZATION))
                        != 0
                {
                    self.snapshot = self.publish_acked_session(change, false);
                    let measured = self.sync_host_measurements();
                    change.regions |= measured;
                    self.pending_regions |= measured;
                    if (measured & layer_ui::regions::CAMERA) != 0 {
                        self.needs_present = true;
                    }
                }
                self.batch_regions |= change.regions;
                self.batch_force_notify = true;
                self.batch_accepted_ns = self.batch_accepted_ns.max(accepted_ns);
                self.observe_workspace_regions(change.regions);
                if (change.regions & layer_ui::regions::HOST) != 0 {
                    self.tick_workspaces();
                }
                if self.session.state().document_file.close_ready || self.has_queued_requests() {
                    self.flush_batch_snapshot();
                    self.service_document_close();
                    self.drain_queued_requests();
                }
            }
            Err(error) => {
                self.surface_host_error(error);
            }
        }
    }

    fn observe_workspace_regions(&mut self, regions: u32) {
        if (regions & layer_workspace::OBSERVED_REGIONS) != 0 && let Some(controller) = self.workspaces.as_mut() {
            controller.observe_regions(&mut self.session, regions, wall_now_ms());
        }
    }

    fn service_workspace_exports_and_sweep(&mut self) {
        if let Some(pkg) = self.workspaces.as_mut().and_then(WorkspaceController::take_exported_package) {
            self.requests.deliver_exported_package(self.drawing_tabs.selected(), self.session.engine().document().owner, pkg, &self.localization);
        }
        if !self.brush_assets_swept && self.workspaces.as_ref().is_none_or(|c| c.accepts_input(wall_now_ms())) {
            self.brush_assets_swept = true;
            let referenced = self.session.editing_state().tools.collect_referenced_brush_assets();
            self.requests.sweep_brush_assets(referenced, self.workspaces.as_ref().map(|c| c.manager().store.clone()), self.localization.clone());
        }
    }

    fn apply_workspace_change(&mut self, mut change: UiChange) -> bool {
        self.service_workspace_exports_and_sweep();
        if self.workspace_presentation_stale() { change.regions |= layer_ui::regions::HOST; }
        if change.regions == 0 && !change.needs_present() {
            return false;
        }
        self.pending_regions |= change.regions;
        if change.needs_present() {
            self.needs_present = true;
        }
        if (change.regions & (layer_ui::regions::LAYOUT | layer_ui::regions::CUSTOMIZATION)) != 0 {
            self.last_panel_batch = None;
            self.snapshot = self.publish_acked_session(change, false);
            let measured = self.sync_host_measurements();
            change.regions |= measured;
            self.pending_regions |= measured;
            if (measured & layer_ui::regions::CAMERA) != 0 {
                self.needs_present = true;
            }
        }
        self.publish_snapshot(change, SnapshotSource::Action);
        change.needs_present() || (change.regions & layer_ui::regions::LAYOUT) != 0
    }

    fn tick_workspaces(&mut self) -> bool {
        self.signals.workspace.store(false, Ordering::Release);
        let Some(controller) = self.workspaces.as_mut() else {
            return false;
        };
        let change = controller.tick(&mut self.session, wall_now_ms());
        let changed = self.apply_workspace_change(change);
        self.advance_window_close();
        self.drain_queued_requests();
        changed
    }

    fn workspace_admits(&self, input: &impl layer_ui::WorkspaceAdmission) -> bool {
        self.workspaces.as_ref().is_none_or(|controller| controller.admits(input, wall_now_ms()))
    }

    fn surface_host_error(&mut self, error: String) {
        self.session.set_host_error(Some(error));
        let change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::HOST
                | layer_ui::regions::DOCUMENT
                | layer_ui::regions::COMMANDS,
            ..Default::default()
        };
        self.publish_snapshot(change, SnapshotSource::Action);
    }

    fn has_pending_document_request(&self) -> bool {
        has_pending_document_request_in(&self.session)
    }

    fn report_tab_switch_failure(&mut self, error: String) {
        ctk_runtime::platform::report_error(format_args!("capy-owner tab switch error: {error}"));
        if !self.session.rendering_suspended() && self.session.state().host_error.is_none() {
            self.surface_host_error(error);
            return;
        }
        self.needs_present = false;
        self.waiting_for_worker = false;
        self.set_awaiting_document_frame(None);
        let change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::HOST | layer_ui::regions::DOCUMENT | layer_ui::regions::COMMANDS | layer_ui::regions::BRUSH,
            ..Default::default()
        };
        self.publish_snapshot(change, SnapshotSource::Action);
    }

    fn request_window_close(&mut self) {
        if self.close_state != WindowCloseState::Open {
            return;
        }
        let discarded = self.session.discard_trial();
        if discarded.regions != 0 || discarded.needs_present() {
            self.publish_snapshot(discarded, SnapshotSource::Action);
        }
        self.flush_all_gallery_tabs(layer_ui::gallery::GallerySaveTrigger::Quit);
        if self.has_pending_document_request()
            || self.requests.busy()
            || self.gallery_has_pending_flush_writes()
        {
            self.window_close_queued = true;
            return;
        }
        match self.session.request_session_close() {
            Ok(change) => {
                self.publish_snapshot(change, SnapshotSource::Action);
                self.close_state = WindowCloseState::AwaitingSessionCapture;
                self.advance_window_close();
            }
            Err(error) => {
                self.surface_host_error(error);
            }
        }
    }

    fn drain_queued_requests(&mut self) {
        self.settle_background();
        if self.close_state != WindowCloseState::Open
            || self.has_pending_document_request()
            || self.requests.busy()
            || self.gallery_has_pending_flush_writes()
        {
            return;
        }
        let workspace_returning = self.session.workspace_read_only() && self.workspaces.as_ref().is_some_and(WorkspaceController::regaining_ownership);
        if std::mem::take(&mut self.window_close_queued) {
            self.queued_opens.clear();
            self.request_window_close();
        } else if !workspace_returning && let Some(files) = self.queued_opens.pop_front() {
            match self.session.request_file_drop(layer_ui::ImportIntent::Open) {
                Ok((request, change)) => {
                    self.requests.dropped(self.drawing_tabs.selected(), self.session.engine().document().owner, request, requests::Dropped::Files(files, None, None));
                    self.publish_snapshot(change, SnapshotSource::Action);
                }
                Err(error) => self.surface_host_error(error),
            }
        }
    }

    fn has_queued_requests(&self) -> bool { self.window_close_queued || !self.queued_opens.is_empty() }

    fn publish_document_close_reset(&mut self) {
        let reset = self.session.reset_document_close();
        self.publish_snapshot(reset, SnapshotSource::Action);
    }

    fn service_document_close(&mut self) {
        if self.close_state != WindowCloseState::Open
            || !self.session.state().document_file.close_ready
        {
            return;
        }
        if self.drawing_tabs.order().len() > 1 {
            if let Err(error) = self.close_active_tab() {
                self.publish_document_close_reset();
                self.report_tab_switch_failure(error);
            }
            return;
        }
        let closing = self.drawing_tabs.selected();
        if self.handle_closing_last_gallery_tab(closing) {
            return;
        }
        if self.services.platform() == layer_ui::Platform::Windows {
            self.take_recovered_tab(closing, true);
            self.request_window_close();
            return;
        }
        let blank = layer_ui::startup_drawing(self.screen, &self.localization, self.memory_budget.clone());
        match self.adopt_project(blank, None, true, SwapPublish::Canvas) {
            Ok(_) => self.take_recovered_tab(closing, false),
            Err(error) => {
                self.publish_document_close_reset();
                self.surface_host_error(error);
            }
        }
    }

    fn respond_document_close(
        &mut self,
        id: u32,
        decision: layer_ui::CloseDecision,
    ) -> Result<(), String> {
        let change = self.session.respond_document_close(id, decision)?;
        self.publish_snapshot(change, SnapshotSource::Action);
        self.service_document_close();
        self.drain_queued_requests();
        Ok(())
    }

    fn drop_files(&mut self, files: Vec<(ctk_runtime::services::FileHandle, layer_host::brush_files::PrefixClass, layer_ui::GalleryImportFileKind)>, target: layer_ui::FileDropTarget, center: layer_core::Point,
    ) -> Result<Option<UiChange>, String> {
        use layer_host::brush_files::PrefixClass;
        use layer_ui::DropFileKind;
        if self.close_state != WindowCloseState::Open || self.window_close_queued {
            return Err(layer_ui::DocumentTransportRefusal::CloseOperation.message(&self.localization).to_string());
        }
        let (center, destination) = match target {
            layer_ui::FileDropTarget::Gallery => {
                let classified = files
                    .into_iter()
                    .map(|(file, _, kind)| (file, Some(kind)))
                    .collect();
                self.import_gallery_files_classified(classified);
                return Ok(None);
            }
            layer_ui::FileDropTarget::Tabs => {
                let raw: Vec<_> = files.into_iter().map(|(file, _, _)| file).collect();
                self.queued_opens.push_back(raw);
                self.drain_queued_requests();
                return Ok(None);
            }
            layer_ui::FileDropTarget::Canvas => (Some(center), None),
            layer_ui::FileDropTarget::Layer { id, fraction } => match self.session.image_layer_drop_hint(id, fraction) {
                Some(position) => (None, Some(layer_ui::ImageLayerDestination { target: layer_ui::occurrence_handle(id)?, position })),
                None => return Ok(None),
            },
            layer_ui::FileDropTarget::BrushLibrary { .. } => {
                return Err(self.localization.text(layer_ui::MessageId::BRUSH_LIBRARY_IMPORT_UNREADABLE).to_string());
            }
        };
        let kinds: Vec<_> = files
            .iter()
            .map(|(file, class, _)| match class {
                PrefixClass::Drawing | PrefixClass::LayeredDrawing => DropFileKind::Drawing,
                PrefixClass::Image => DropFileKind::Image,
                PrefixClass::BrushArchive => DropFileKind::Brush,
                PrefixClass::WorkspacePackage(_) => DropFileKind::Workspace,
                PrefixClass::Other => DropFileKind::from_path(std::path::Path::new(file.name())),
            })
            .collect();
        let intent = target.intent_for_kinds(&kinds).map_err(|refusal| refusal.message(&self.localization).to_string())?;
        let raw_files: Vec<_> = files.into_iter().map(|(file, _, _)| file).collect();
        let (request, change) = self.session.request_file_drop(intent)?;
        self.requests.dropped(self.drawing_tabs.selected(), self.session.engine().document().owner, request, requests::Dropped::Files(raw_files, center, destination));
        Ok(Some(change))
    }

    fn drop_brush_files(&mut self, files: Vec<ctk_runtime::services::FileHandle>, mixed: bool) {
        match self.session.request_brush_drop() {
            Ok((request, change)) => {
                self.requests.dropped(self.drawing_tabs.selected(), self.session.engine().document().owner, request, requests::Dropped::Brushes(files, mixed));
                self.publish_snapshot(change, SnapshotSource::Action);
            }
            Err(error) => self.surface_host_error(error),
        }
    }

    fn open_workspace_close_recovery(&mut self) {
        if self.close_state == WindowCloseState::AwaitingWorkspaceRecovery {
            return;
        }
        self.close_state = WindowCloseState::AwaitingWorkspaceRecovery;
        let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::WorkspaceCloseRecovery(true), Delivery::BeforeRender));
    }

    fn respond_workspace_close_recovery(&mut self, discard: bool) {
        if self.close_state != WindowCloseState::AwaitingWorkspaceRecovery {
            return;
        }
        let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::WorkspaceCloseRecovery(false), Delivery::BeforeRender));
        let now = wall_now_ms();
        if discard {
            self.close_state = WindowCloseState::AwaitingWorkspaceClose;
            self.workspace_input(WorkspaceInput::DiscardClose, now);
            self.advance_window_close();
        } else {
            let reset = self.session.reset_document_close();
            self.close_state = WindowCloseState::Open;
            self.workspace_input(WorkspaceInput::Resume, now);
            self.publish_snapshot(reset, SnapshotSource::Action);
        }
    }

    fn advance_window_close(&mut self) {
        match self.close_state {
            WindowCloseState::Open
            | WindowCloseState::AwaitingRecoveryCheckpoint
            | WindowCloseState::AwaitingWorkspaceRecovery
            | WindowCloseState::Closed => {}
            WindowCloseState::AwaitingSessionCapture => {
                if self.session.capture_waiting() {
                    return;
                }
                if self.begin_clean_exit() {
                    self.close_state = WindowCloseState::AwaitingRecoveryCheckpoint;
                    return;
                }
                self.close_after_capture();
            }
            WindowCloseState::AwaitingWorkspaceClose => {
                let Some(controller) = self.workspaces.as_ref() else {
                    self.finish_window_close();
                    return;
                };
                if controller.view.closed {
                    self.finish_window_close();
                } else if controller.view.closing
                    && controller.view.error.is_some()
                    && !controller.view.busy
                {
                    self.open_workspace_close_recovery();
                }
            }
        }
    }

    fn close_after_capture(&mut self) {
        let Some(controller) = self.workspaces.as_ref() else {
            self.finish_window_close();
            return;
        };
        if !controller.view.closed && !controller.view.closing {
            self.workspace_input(WorkspaceInput::Close, wall_now_ms());
        }
        self.close_state = WindowCloseState::AwaitingWorkspaceClose;
        self.advance_window_close();
    }

    fn workspace_input(&mut self, input: WorkspaceInput, now: u64) {
        let Some(controller) = self.workspaces.as_mut() else { return };
        let input_change = controller.input(&mut self.session, input, now).ok();
        let tick_change = controller.tick(&mut self.session, now);
        if let Some(change) = input_change {
            self.apply_workspace_change(change);
        }
        self.apply_workspace_change(tick_change);
    }

    fn lifecycle(&mut self, state: Lifecycle) {
        self.session.renderer_mut().set_hidden(!state.presents());
        self.needs_present |= state.presents();
        if matches!(state, Lifecycle::Active) && self.close_state == WindowCloseState::Open {
            self.on_gallery_watched();
            self.requests.reload_saved_settings(&self.drawing_tabs, &self.session);
        }
        if let Some(background) = background_change(self.backgrounded, state) {
            self.backgrounded = background;
            if self.close_state == WindowCloseState::Open {
                if background {
                    self.flush_all_gallery_tabs(layer_ui::gallery::GallerySaveTrigger::Background);
                    self.checkpoint_recovery_soon();
                } else {
                    self.on_gallery_watched();
                    self.fill_gallery_thumbs();
                }
                self.workspace_input(if background { WorkspaceInput::Suspend } else { WorkspaceInput::Resume }, wall_now_ms());
            }
            if !background {
                self.shared.shell.background.release();
            }
        }
        self.settle_background();
    }

    fn settle_background(&self) {
        let settled = !self.requests.busy()
            && !self.gallery_has_pending_flush_writes()
            && self.workspaces.as_ref().is_none_or(WorkspaceController::suspend_settled)
            && self.recovery.as_ref().is_none_or(|recovery| recovery.checkpointed(web_time::Instant::now()));
        if self.backgrounded && settled {
            self.shared.shell.background.release();
        }
    }

    fn finish_window_close(&mut self) {
        if self.close_state == WindowCloseState::Closed {
            return;
        }
        self.close_state = WindowCloseState::Closed;
        self.shell.send(ShellCmd::CloseWindow);
    }

    fn switch_workspace(&mut self, id: String) -> Result<bool, String> {
        if let Some(controller) = self.workspaces.as_mut() {
            let now = wall_now_ms();
            let mut change = controller
                .input(&mut self.session, WorkspaceInput::Switch { id }, now)
                .map_err(|e| e.to_string())?;
            let tick = controller.tick(&mut self.session, now);
            change.regions |= tick.regions;
            change.canvas_wake |= tick.canvas_wake;
            change.presentation_wake |= tick.presentation_wake;
            change.revision = change.revision.max(tick.revision);
            return Ok(self.apply_workspace_change(change));
        }
        let preset = match id.as_str() {
            "builtin:workspace:photographer" | "photo" => WorkspacePreset::Photographer,
            "builtin:workspace:illustrator" | "illustrator" | "start" => {
                WorkspacePreset::Illustrator
            }
            "builtin:workspace:painter" | "painter" => WorkspacePreset::Painter,
            other => return Err(format!("Unknown workspace {other}")),
        };
        let mut change = adopt_workspace_preset(&mut self.session, self.services.platform(), preset)?;
        change.presentation_wake = true;
        Ok(self.apply_workspace_change(change))
    }

    fn paint_contact(&mut self, event: PenEvent) {
        self.session.pen(event);
        if event.phase == PenPhase::Down && !event.flags.contains(SampleFlags::PREDICTED) && !event.flags.contains(SampleFlags::CORRECTION) {
            self.note_gallery_open_interrupted();
        }
        self.cursor_dirty = true;
        self.needs_present = true;
    }

    fn update_cursor(&mut self) {
        self.cursor_dirty = false;
        self.session.update_canvas_cursor(&mut self.cursor);
        self.session.append_layer_overlay(&mut self.cursor.segments);
        let loupe = self.session.color_loupe();
        let renderer = self.session.renderer_mut();
        if renderer.cursor != self.cursor.segments || self.loupe.target != loupe {
            self.loupe.target = loupe;
            std::mem::swap(&mut renderer.cursor, &mut self.cursor.segments);
            self.needs_present = true;
        }
    }

    fn apply_canvas_chrome(&mut self) {
        let request = self.chrome.latest();
        let style = request.style;
        let surround = style.map_or(self.session.state().palette.surround_linear, |s| s.surround);
        let backdrop_hold = self.session.hold_canvas_backdrop();
        let blur = style.map_or(self.session.state().palette.glass.blur, |s| s.blur);
        let backdrop_style = layer_render_wgpu::BackdropBlurStyle { levels: blur.levels, offset: blur.offset };
        let renderer = self.session.renderer_mut();
        renderer.surround = surround;
        renderer.backdrop_hold = backdrop_hold;
        renderer.backdrop_style = backdrop_style;
        renderer.chrome = request.revision;
    }

    fn stop_canvas(&mut self, error: String) -> Result<(), String> {
        if self.session.rendering_suspended() {
            return Ok(());
        }
        self.release_canvas_gpu();
        self.reset_navigator_host(true);
        ctk_runtime::platform::report_error(format_args!("capy-owner canvas stopped: {error}"));
        let change = self.session.suspend_renderer()?;
        self.session.set_host_error_copy(Some(layer_ui::DocumentHostErrorCopy::Document(layer_ui::DocumentHostError::CanvasStopped)));
        self.session.raise_message_notice(layer_ui::MessageId::COMMON_CANVAS_STOPPED);
        if self.awaiting_document_frame.is_some() { self.set_awaiting_document_frame(None); }
        self.publish_snapshot(change, SnapshotSource::Action);
        if !std::mem::replace(&mut self.canvas_respawned, true)
            && let Err(respawn) = self.restart_canvas()
        {
            ctk_runtime::platform::report_error(format_args!("capy-owner canvas respawn failed: {respawn}"));
        }
        Ok(())
    }

    fn render_frame(&mut self, now_ns: u64, scheduled: Option<Scheduled>) -> Result<FrameOutcome, String> {
        #[cfg(any(test, feature = "bench"))]
        let started = web_time::Instant::now();
        if !self.configured_geometry || self.is_canvas_idle() {
            return Ok(FrameOutcome::Skipped);
        }
        let extent = self.physical_extent();
        self.prepare_startup()?;
        let geom = self.geometry();
        self.apply_canvas_chrome();
        let view_only = self.view_only_frame(now_ns);
        let renderer = self.session.renderer_mut();
        let ready = match renderer.ready_for(view_only) {
            Ok(false) => {
                renderer.park();
                renderer.ready_for(view_only)
            }
            ready => ready,
        };
        let ready = match ready {
            Ok(ready) => ready,
            Err(error) => return self.stop_canvas(error).map(|()| FrameOutcome::Skipped),
        };
        self.waiting_for_worker = !ready;
        self.publish_launch_progress();
        let renderer = self.session.renderer_mut();
        if self.waiting_for_worker {
            renderer.present_chrome().map_err(|e| e.to_string())?;
            return Ok(FrameOutcome::Blocked { engine_ran: false });
        }
        renderer.present_frames = true;
        if self.pan_momentum.is_coasting()
            && let Ok(step) = self.pan_momentum.step_coast(&mut self.session, self.scale.factor(), now_ns)
            && step.moved
        {
            self.pending_regions |= step.change.regions;
            self.navigation_input_ns = now_ns;
        }
        if self.session.animating_view() {
            self.navigation_input_ns = now_ns;
        }
        let view_due = !self.navigating_now(now_ns) || now_ns >= self.view_ui_due_ns(self.view_ui_ns);
        if view_due {
            self.sync_navigator(now_ns)?;
        }
        let renderer = self.session.renderer_mut();
        if renderer.geometry != Some(geom) {
            renderer.geometry = Some(geom);
        }
        let resized = self.session.set_viewport(
            self.logical_viewport(),
            extent,
        )?;
        let stroke = self.stroke_pacing() && !self.navigating_now(now_ns);
        let host_frame = self.host_frame();
        if scheduled.is_none() && host_frame.is_none() {
            self.session.engine().backend().clock.begin_run();
        }
        let presentation_ns = match host_frame {
            Some(frame) => {
                self.session.renderer_mut().aim_frame(now_ns, None, stroke);
                frame.timestamp_ns.saturating_add(frame.period_ns).max(now_ns)
            }
            None => self.session.renderer_mut().aim_frame(now_ns, scheduled, stroke),
        };
        if self.cursor_dirty {
            self.update_cursor();
        }
        let reduced_motion = self.session.state().reduced_motion;
        self.session.renderer_mut().picker = self.loupe.frame(presentation_ns, reduced_motion);
        let refresh = self.session.engine().backend().clock.refresh();
        self.session.set_display_period(refresh);
        self.session.observe_ink(self.recorder.as_ref().is_some_and(|recorder| recorder.observing()));
        let mut changed = self.session.frame(now_ns, presentation_ns)?;
        #[cfg(any(test, feature = "bench"))]
        self.record_frame(started, now_ns);
        if let Some(id) = changed.cancel_finger && self.touch_points.remove(&id).is_some() {
            self.cursor_dirty = true;
            self.needs_present = true;
        }
        self.session
            .renderer_mut()
            .present_chrome()
            .map_err(|e| e.to_string())?;
        let readiness = self.launch_readiness();
        let launch = self.session.launch_state(readiness);
        let mut launch_wake = self
            .session
            .renderer_mut()
            .invalidate_launch_frame(launch.frame)?;
        for frame in self.session.renderer_mut().take_launch_presented() {
            if self.session.launch_presented(frame, readiness) {
                self.pending_regions |= layer_ui::regions::HOST;
                launch_wake = true;
            }
        }
        let owner = self.session.engine().document().scene().owner();
        self.session
            .renderer_mut()
            .request_launch_frame(launch.frame, owner)?;
        let external_regions = resized.regions | std::mem::take(&mut self.pending_regions);
        changed.regions |= external_regions;
        self.needs_present =
            post_frame_needs_present(&changed, self.session.frame_demand(), launch_wake);
        self.poll_brush_swatches();
        self.poll_layer_thumbnails();
        let now_ns = self.now_ns();
        self.pump_deferred_thumbnails(now_ns);
        let regions = changed.regions;
        self.publish_snapshot(changed, SnapshotSource::CanvasFrame { external_regions });
        self.observe_workspace_regions(regions);
        if (regions & layer_ui::regions::HOST) != 0 {
            self.tick_workspaces();
        }
        self.flush_deferred_ui_snapshot(view_due);
        if view_due && self.navigating_now(now_ns) {
            self.view_ui_ns = now_ns;
        }
        self.view_ui_deferred = !view_due;
        Ok(self.frame_outcome())
    }

    fn frame_outcome(&mut self) -> FrameOutcome {
        let renderer = self.session.renderer_mut();
        let refused = renderer.take_refused();
        if let Some(aim) = renderer.take_sent() {
            return FrameOutcome::Sent(aim);
        }
        if refused {
            renderer.park();
            self.waiting_for_worker = !renderer.submit_open();
            return FrameOutcome::Blocked { engine_ran: true };
        }
        FrameOutcome::Drawn(renderer.aim())
    }

    fn sync_pen_side_button(&mut self, held: Option<layer_ui::PenButton>, origin: Option<[f32; 2]>) {
        if held == self.pen_side_button { return; }
        if let Some(button) = std::mem::replace(&mut self.pen_side_button, held) {
            self.apply_input(layer_ui::UiInput::PenButton { button, pressed: false });
        }
        if let Some(button) = held {
            self.session.set_quick_menu_canvas_pointer(origin);
            self.apply_input(layer_ui::UiInput::PenButton { button, pressed: true });
        }
    }

    pub(crate) fn has_live_content_touch(&self) -> bool {
        !self.touch_points.is_empty() || self.session.has_live_content_touch()
    }
    pub(super) fn stop_pan_momentum(&mut self) { self.pan_momentum.stop(); }

    pub(super) fn routed_blur(&mut self) {
        debug_assert!(!self.has_live_content_touch());
        self.pinch_anchor = None;
        self.stop_pan_momentum();
        self.apply_input(layer_ui::UiInput::Blur);
    }
    pub(super) fn release_canvas_input(&mut self) {
        self.abandon_content_touches();
        self.routed_blur();
    }
    fn abandon_content_touches(&mut self) {
        let mut live: Vec<(u64, [f32; 2])> = self.touch_points.iter().map(|(&id, &pos)| (id, pos)).collect();
        for (id, pos) in self.session.live_touch_contacts() {
            if !live.iter().any(|(existing, _)| *existing == id) {
                live.push((id, pos));
            }
        }
        let now_ns = self.now_ns();
        for (id, position_physical) in live {
            self.handle_touch(crate::owner_state::CanvasTouch {
                route: ctk_runtime::router::ContactRoute::Direct,
                id,
                phase: ContactPhase::Cancel,
                position_physical,
                time: ctk_runtime::router::InputTimestamp::same(now_ns),
                cancel_reason: layer_ui::TouchCancelReason::Rollback,
                navigation_only: false,
            });
        }
        self.touch_points.clear();
    }

    fn apply_input(&mut self, input: layer_ui::UiInput) {
        if matches!(input, layer_ui::UiInput::Blur) {
            self.painting_pen = None;
        }
        if let Ok(reply) = self.session.input(input) {
            if reply.cancel_paint {
                self.cursor_dirty = true;
                self.needs_present = true;
                if reply.paint_cancelled {
                    self.touch_points.clear();
                } else {
                    let now_ns = self.now_ns();
                    let points: Vec<_> = self.touch_points.drain().map(|(_, pos)| pos).collect();
                    for pos in points {
                        self.emit_pointer_pen(ContactPhase::Cancel, pos, now_ns, ToolKind::Finger);
                    }
                }
            }
            if reply.change.regions != 0 || reply.change.needs_present() {
                self.publish_snapshot(reply.change, SnapshotSource::Action);
            }
        }
    }

    fn handle_key(&mut self, key: &ctk::KeyPress, pressed: bool, divider: Option<u32>) -> bool {
        if self.capture_language_key && crate::capy_app::capture_language_shortcut(key) {
            if pressed {
                self.show_next_language();
                self.shell.note_key_handled();
            }
            return false;
        }
        let Some((mut change, handled)) = dispatch_session_key(&mut self.session, key, pressed, divider) else {
            return false;
        };
        if change.regions == 0 && !change.needs_present() {
            if pressed && let Some(redo) =
                undo_redo_shortcut(key, &self.session.state().settings, self.services.platform())
                && self.drawing_tab_order_history(redo)
            {
                self.shell.note_key_handled();
                return true;
            }
            if !handled {
                return false;
            }
        }
        if pressed && (handled || change.regions != 0 || change.needs_present()) {
            self.shell.note_key_handled();
        }
        self.pending_regions |= change.regions;
        if change.needs_present() || (change.regions & layer_ui::regions::CAMERA) != 0 {
            self.needs_present = true;
        }
        if (change.regions & (layer_ui::regions::LAYOUT | layer_ui::regions::CUSTOMIZATION)) != 0 {
            self.snapshot = self.publish_acked_session(change, false);
            let measured = self.sync_host_measurements();
            change.regions |= measured;
            self.pending_regions |= measured;
            if (measured & layer_ui::regions::CAMERA) != 0 {
                self.needs_present = true;
            }
        }
        self.observe_workspace_regions(change.regions);
        self.publish_snapshot(change, SnapshotSource::Action);
        if self.session.state().document_file.close_ready || self.has_queued_requests() {
            self.service_document_close();
            self.drain_queued_requests();
        }
        change.needs_present() || (change.regions & layer_ui::regions::CAMERA) != 0
    }

    fn canvas_switch_intent(&self) -> CanvasSwitchIntent {
        if self.gallery.is_gallery_screen() || self.is_canvas_idle() {
            CanvasSwitchIntent::SurfaceOnly
        } else {
            CanvasSwitchIntent::TabSwitch
        }
    }

    fn retire_for_switch(&mut self, intent: CanvasSwitchIntent) -> (Option<CanvasTransition>, StartGate) {
        retire_session_for_switch(&mut self.session, intent)
    }

    fn spawn_worker_for_color(
        &mut self,
        color: layer_core::color::DocumentColor,
        retired: (Option<CanvasTransition>, StartGate),
    ) -> Result<RenderWorker, String> {
        WorkerSpawnEnv {
            loop_host: &self.loop_host,
            services: &self.services,
            parent: &self.parent,
            surface_lease: &self.surface_lease,
            wake: &self.wake,
            chrome: &self.shared.composed_chrome,
            localization: &self.localization,
            recorder: &self.recorder,
            comp_tx: &self.comp_tx,
            ui_tx: &self.ui_tx,
            host_textures: &self.host_textures,
            #[cfg(any(test, feature = "test-support"))]
            all_stats: &self.all_stats,
        }
        .spawn(color, retired)
    }

    fn apply_live_edit_dab_change(&mut self, change: UiChange) {
        if change.needs_present() {
            self.needs_present = true;
        }
        if change.regions != 0 || change.needs_present() {
            self.publish_snapshot(change, SnapshotSource::Action);
        }
    }

    fn pump_live_edit_dabs(&mut self) {
        let now_ns = self.now_ns();
        let change = self.live_edit_dabs.pump(&mut self.session, now_ns);
        self.apply_live_edit_dab_change(change);
    }

    fn finish_active_session_swap(&mut self, publish: SwapPublish) -> Result<(), String> {
        self.live_edit_dabs.reset_session();
        self.navigator.shown = None;
        self.navigator.forwarded = (0, 0);
        self.navigator.notified_ready_generation = 0;
        self.navigator.document_switched = true;
        self.brush_preview.invalidate();
        self.brush_pad.invalidate();
        let mut cancelled = self.brush_textures.reset_renderer();
        cancelled.extend(self.thumbnails.clear());
        if !cancelled.is_empty() {
            let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::UploadsCancelled(cancelled), Delivery::Inline));
        }
        if let Ok(resized) = self.session.set_viewport(self.logical_viewport(), self.physical_extent()) {
            self.session.defer_publication(resized);
        }
        let _ = self.session.set_touch_policy(session_touch_policy(&self.system, self.scale.factor()));
        self.last_panel_batch = None;
        self.deferred_ui_snapshot = false;
        self.last_ui_notify_slot = 0;
        self.last_continuous_edit_ns = 0;
        self.active_effect_gesture = false;
        self.batch_regions = 0;
        self.batch_force_notify = false;
        self.batch_accepted_ns = 0;
        self.needs_present = true;
        self.waiting_for_worker = false;
        let startup = self.prepare_startup();
        let full_change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::ALL,
            ..Default::default()
        };
        let ack = self.sync_acked_seq();
        let mut snap = UiSnapshot::from_state(self.session.state(), full_change, 0).publish_session(
            &mut self.session,
            full_change,
            ack,
        );
        snap.recording_button = self.snapshot.recording_button;
        self.sync_tabs_snapshot(&mut snap);
        self.snapshot = snap;
        let _ = self.sync_host_measurements();
        let publish_now = (publish == SwapPublish::ShowOpened && self.gallery.is_enabled())
            || ((publish == SwapPublish::Canvas || startup.is_err()) && !self.gallery.is_gallery_screen() && !self.gallery.awaits_launch_drawing());
        if self.configured_geometry && (startup.is_ok() || publish_now) {
            self.set_awaiting_document_frame(Some(self.session.engine().metrics().frames));
        } else {
            self.set_awaiting_document_frame(None);
            if !self.configured_geometry {
                self.sync_window_title();
                let arc = Arc::new(self.snapshot.clone());
                self.shared.model.snapshot.store(Arc::new(Some(arc.clone())));
                self.show_snapshot(arc);
            }
        }
        if publish_now {
            if self.gallery.is_enabled() { self.show_opened_drawing(); }
            else if self.awaiting_document_frame.is_some() { self.publish_gallery_transition_now(); }
        }
        startup
    }

    fn adopt_project(
        &mut self,
        project: layer_core::Document,
        location: Option<DocumentLocation>,
        startup_drawing: bool,
        publish: SwapPublish,
    ) -> Result<[u32; 2], String> {
        let canvas_size = project.composition().size;
        let color = project.composition().color;
        self.release_canvas_input();
        let intent = self.canvas_switch_intent();
        let retired = self.retire_for_switch(intent);
        let renderer = self.spawn_worker_for_color(color, retired)?;

        let mut session = UiSession::from_project_localized_boxed(
            renderer,
            project,
            location,
            self.physical_extent(),
            self.services.platform(),
            self.localization.clone(),
        )?;
        if startup_drawing {
            session.mark_startup_drawing();
        }
        session.renderer_mut().finish_startup_catalog()?;
        let inherited = session.inherit_window_state(&self.session)?;
        session.defer_publication(inherited);
        session.renderer_mut().geometry = Some(self.geometry());
        session.renderer_mut().present_frames = true;

        let previous_selected = self.drawing_tabs.selected();
        let previous_identity = gallery::DocumentIdentity::of_session(&self.session);
        let incoming_identity = gallery::DocumentIdentity::of_session(&session);
        self.drawing_tabs
            .adopt_session(&mut self.session, session, startup_drawing, None);
        if self.drawing_tabs.selected() == previous_selected && previous_identity != incoming_identity {
            self.clear_gallery_tab_state(previous_selected);
            self.requests.forget_file(previous_selected);
        }
        self.finish_active_session_swap(publish)?;
        Ok(canvas_size)
    }

    fn select_drawing_tab(&mut self, target_id: &str) -> Result<(), String> { self.select_drawing_tab_inner(target_id, true, SwapPublish::Canvas) }
    pub(super) fn select_drawing_tab_without_flush(&mut self, target_id: &str) -> Result<(), String> { self.select_drawing_tab_inner(target_id, false, SwapPublish::Canvas) }
    pub(super) fn select_drawing_tab_inner(&mut self, target_id: &str, flush_outgoing: bool, publish: SwapPublish) -> Result<(), String> {
        let outgoing = self.drawing_tabs.selected();
        if parse_tab_id(target_id).is_some_and(|target| target != outgoing) {
            self.release_canvas_input();
        }
        let intent = self.canvas_switch_intent();
        let geom = self.geometry();
        let env = WorkerSpawnEnv {
            loop_host: &self.loop_host,
            services: &self.services,
            parent: &self.parent,
            surface_lease: &self.surface_lease,
            wake: &self.wake,
            chrome: &self.shared.composed_chrome,
            localization: &self.localization,
            recorder: &self.recorder,
            comp_tx: &self.comp_tx,
            ui_tx: &self.ui_tx,
            host_textures: &self.host_textures,
            #[cfg(any(test, feature = "test-support"))]
            all_stats: &self.all_stats,
        };
        let switched = self.drawing_tabs.select_tab(
            &mut self.session,
            target_id,
            |active, color| {
                let retired = retire_session_for_switch(active, intent);
                env.spawn(color, retired)
            },
            |incoming, prev| configure_incoming_session(incoming, prev, geom),
        )?;
        if switched {
            if flush_outgoing {
                self.flush_outgoing_gallery_tab(outgoing);
            }
            self.finish_active_session_swap(publish)?;
        }
        Ok(())
    }

    fn close_active_tab(&mut self) -> Result<(), String> {
        let intent = self.canvas_switch_intent();
        self.close_active_tab_inner(true, intent, SwapPublish::Canvas)
    }

    fn close_active_tab_inner(&mut self, flush_gallery: bool, intent: CanvasSwitchIntent, publish: SwapPublish) -> Result<(), String> {
        let discarded = self.session.discard_trial();
        if discarded.regions != 0 || discarded.needs_present() {
            self.publish_snapshot(discarded, SnapshotSource::Action);
        }
        let closing = self.drawing_tabs.selected();
        let keep_recovery = if flush_gallery {
            self.flush_closing_gallery_tab_before_drop(closing)
        } else {
            self.clear_gallery_tab_state(closing);
            false
        };
        let geom = self.geometry();
        let env = WorkerSpawnEnv {
            loop_host: &self.loop_host,
            services: &self.services,
            parent: &self.parent,
            surface_lease: &self.surface_lease,
            wake: &self.wake,
            chrome: &self.shared.composed_chrome,
            localization: &self.localization,
            recorder: &self.recorder,
            comp_tx: &self.comp_tx,
            ui_tx: &self.ui_tx,
            host_textures: &self.host_textures,
            #[cfg(any(test, feature = "test-support"))]
            all_stats: &self.all_stats,
        };
        let closed = self.drawing_tabs.close_active_tab(
            &mut self.session,
            |active, color| {
                let retired = retire_session_for_switch(active, intent);
                env.spawn(color, retired)
            },
            |incoming, prev| configure_incoming_session(incoming, prev, geom),
        )?;
        if closed {
            self.requests.forget_file(closing);
            self.finish_active_session_swap(publish)?;
            if keep_recovery {
                self.checkpoint_recovery_soon();
            } else {
                self.take_recovered_tab(closing, false);
            }
        }
        Ok(())
    }

    fn restart_canvas(&mut self) -> Result<(), String> {
        let color = self.session.engine().document().composition().color;
        let intent = if self.gallery.is_gallery_screen() || self.is_canvas_idle() {
            CanvasSwitchIntent::SurfaceOnly
        } else {
            CanvasSwitchIntent::SameDocument
        };
        let retired = self.retire_for_switch(intent);
        let mut renderer = self.spawn_worker_for_color(color, retired)?;
        renderer.finish_startup_catalog()?;
        renderer.geometry = Some(self.geometry());
        renderer.present_frames = true;
        let (_, replaced) = self.session.replace_renderer(renderer)?;
        self.session.defer_publication(replaced);
        self.session.set_host_error(None);
        let res = self.finish_active_session_swap(SwapPublish::Caller);
        if self.gallery.is_canvas_idle() {
            self.set_awaiting_document_frame(None);
        }
        res
    }

    fn query(&self) -> OwnerQuery {
        let engine = self.session.engine();
        let state = self.session.state();
        let active_canvas = state
            .tabs
            .iter()
            .find(|t| t.active)
            .map(|t| [t.width, t.height])
            .or_else(|| Some(engine.document().composition().size));
        let layer_labels = state
            .layers
            .iter()
            .map(|l| (l.id, l.label.to_string()))
            .collect();
        let brush_tool = serde_json::to_value(state.brush.tool)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let work_area_logical = logical_work_area(state.camera.work_area, f64::from(self.scale.factor()));
        let layout = &state.workspace.layout;
        let placement_json = serde_json::json!([
            &layout.bands,
            &layout.floating,
            &layout.collapsed,
            &layout.bubbles
        ]);
        let (workspace_id, workspace_ready, workspace_busy) = match self.workspaces.as_ref() {
            Some(ws) => (ws.view.id.clone(), ws.view.ready, ws.view.busy || ws.view.loading),
            None => (None, true, false),
        };
        let color_linear_srgb = state
            .colors
            .definition()
            .linear_in(layer_core::color::RgbSpace::Srgb)
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let clock = &engine.backend().clock;
        let now_ns = self.now_ns();
        let next_presentation_ns = clock.presentation(now_ns);
        let frame_period_ns = self.pace_period_ns();
        OwnerQuery {
            startup_complete: engine.backend().startup.complete,
            paint_ready: self.session_paint_ready(),
            frames_rendered: engine.metrics().frames,
            frames_idle: engine.backend().frames_idle() && !self.needs_present && !matches!(self.frame_demand(now_ns), Demand::Work | Demand::Animate),
            only_moving_effects: engine.only_moving_effects() && engine.backend().frames_drawn(),
            frames_drawn: engine.backend().frames_drawn(),
            region_cache_prepared: engine.backend().region_cache_prepared(),
            compiling_shaders: engine.backend().compiling_shaders(),
            navigator_resize_pending: self.navigator.deadline().is_some(),
            workspace_save_pending: self.workspaces.as_ref().is_some_and(WorkspaceController::save_pending),
            ui_snapshot_deferred: self.deferred_ui_snapshot,
            thumbnails_pending: !self.thumbnails.deferred.is_empty() || !self.thumbnails.pending.is_empty() || !self.thumbnails.deferred_uploads.is_empty()
                || !self.pending_brush_swatches.is_empty() || self.brush_textures.pending(),
            pending_document_edits: engine.has_pending_input() || engine.has_pending_document_edits(),
            document_revision: state.document_file.revision,
            camera_revision: state.camera.revision,
            active_canvas,
            active_brush_preset: state.brush.preset,
            active_brush_diameter: state.brush.diameter,
            camera_zoom: state.camera.zoom,
            camera_translation: state.camera.translation,
            editing_layer: state.layer_properties.layer,
            layer_labels,
            host_error: state.host_error.clone(),
            camera_json: serde_json::to_value(&state.camera).unwrap_or(serde_json::Value::Null),
            work_area_logical,
            brush_tool,
            zen_mode: state.workspace.zen_mode,
            placement_json,
            workspace_id,
            workspace_ready,
            workspace_busy,
            bubble_count: state.workspace.layout.bubbles.bubbles.len(),
            color_shape: state.colors.shape,
            color_slot: state.colors.slot,
            hdr_intensity: state.colors.hdr_intensity(),
            is_float_document: engine.document().composition().color.depth.is_float(),
            color_linear_srgb,
            overviews_count: usize::from(engine.backend().navigator_target().is_some()),
            next_presentation_ns,
            frame_period_ns,
            #[cfg(any(test, feature = "test-support"))]
            workspace_images_pending: !self.thumbnails.deferred.is_empty() || !self.thumbnails.pending.is_empty()
                || !self.thumbnails.deferred_uploads.is_empty() || !self.pending_brush_swatches.is_empty()
                || self.brush_preview.pending || self.brush_pad.pending || self.brush_textures.pending(),
            #[cfg(any(test, feature = "test-support"))]
            stats: engine.backend().stats.clone(),
            #[cfg(any(test, feature = "bench"))]
            bench: self.bench_facts(),
        }
    }

    #[cfg(any(test, feature = "bench"))]
    fn note_bench_down(&mut self, contact: u64) {
        let metrics = self.session.engine().metrics();
        let (count, downs) = &mut self.bench_downs;
        *count += 1;
        if downs.len() == BENCH_DOWNS {
            downs.pop_front();
        }
        downs.push_back(crate::owner_state::BenchDown {
            ordinal: *count, contact, refusal: Some("NotPainting".into()), memory_refusals: metrics.stroke_memory_refusals + metrics.saved_tile_refusals,
        });
    }

    #[cfg(any(test, feature = "bench"))]
    fn rule_bench_down(&mut self, refusal: Option<String>) {
        if let Some(down) = self.bench_downs.1.back_mut() {
            down.refusal = refusal;
        }
    }

    #[cfg(any(test, feature = "bench"))]
    fn bench_facts(&self) -> crate::owner_state::BenchFacts {
        let (engine, state) = (self.session.engine(), self.session.state());
        let metrics = engine.metrics();
        let pen_down = layer_engine::PenEvent {
            device_id: 0, sequence: 0, timestamp_ns: 0, view_revision: 0, surface_position: layer_core::Point { x: 0.0, y: 0.0 },
            pressure: 1.0, tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, phase: layer_engine::PenPhase::Down,
            tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::NONE,
        };
        let settings = &state.settings;
        crate::owner_state::BenchFacts {
            launch_decided: !self.gallery.is_enabled() || !self.gallery.launch_pending(),
            input_events: metrics.input_events,
            committed_strokes: metrics.committed_strokes,
            commits: engine.commit_log().iter().map(|commit| crate::owner_state::BenchCommit {
                ordinal: commit.ordinal, stroke: commit.stroke.0, input_events: commit.input_events,
            }).collect(),
            downs: self.bench_downs.1.iter().cloned().collect(),
            memory_refusals: metrics.stroke_memory_refusals + metrics.saved_tile_refusals,
            stroke_refusal: engine.stroke_refusal(&pen_down).map(|refusal| format!("{refusal:?}")),
            grid_epoch: engine.backend().clock.grid_epoch(),
            checkpoint: engine.checkpoint(),
            layers: state.layers.iter().map(|layer| crate::owner_state::BenchLayer {
                id: layer.id, opacity: layer.opacity, blend: layer.blend, paint_revision: layer.paint_revision,
                content: layer_ui::occurrence_handle(layer.id).ok().and_then(|handle| {
                    let scene = engine.document().scene();
                    scene.source_target(handle).and_then(|target| scene.raster(target)).map(|raster| raster.identity())
                }),
            }).collect(),
            document_to_surface: state.camera.document_to_surface(),
            work_area: state.camera.work_area,
            scale: self.scale.factor(),
            prediction: serde_json::json!({
                "feedback": settings.feedback, "platform_prediction": settings.platform_prediction, "prediction_ms": settings.prediction_ms,
            }),
            device: self.bench_device(),
        }
    }

    fn note_navigation(&mut self, change: UiChange) {
        self.pending_regions |= change.regions;
        self.navigation_input_ns = self.now_ns();
        self.needs_present = true;
    }

    fn apply_pointer_reply(&mut self, reply: &layer_ui::InputReply, time_ns: u64) -> bool {
        self.pending_regions |= reply.change.regions;
        if reply.change.regions != 0 {
            self.batch_regions |= reply.change.regions;
            if !reply.paint {
                self.batch_force_notify = true;
            }
        }
        if (reply.change.regions & layer_ui::regions::CAMERA) != 0 {
            self.navigation_input_ns = time_ns;
            self.needs_present = true;
        }
        if reply.change.needs_present() {
            self.needs_present = true;
        }
        reply.paint
    }

    fn emit_pointer_pen(
        &mut self,
        phase: ContactPhase,
        position: [f32; 2],
        time_ns: u64,
        tool: ToolKind,
    ) {
        let pen_phase = match phase {
            ContactPhase::Down => PenPhase::Down,
            ContactPhase::Move => PenPhase::Move,
            ContactPhase::Up => PenPhase::Up,
            ContactPhase::Cancel => PenPhase::Cancel,
        };
        self.touch_seq += 1;
        let event = PenEvent {
            device_id: 1,
            sequence: self.touch_seq,
            timestamp_ns: time_ns,
            view_revision: 0,
            surface_position: Point {
                x: position[0],
                y: position[1],
            },
            pressure: if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                0.0
            } else {
                1.0
            },
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase: pen_phase,
            tool,
            flags: SampleFlags::PRIMARY,
        };
        if tool == ToolKind::Mouse {
            self.session.cursor_input(Some(event));
        }
        self.paint_contact(event);
    }

    fn receive_canvas_replies(&mut self) {
        if !self.session.rendering_suspended() && !self.session.engine().backend().is_retired() {
            match self.session.renderer_mut().ready() {
                Ok(_) => self.publish_launch_progress(),
                Err(error) => {
                    if let Err(stop) = self.stop_canvas(error) {
                        ctk_runtime::platform::report_error(format_args!("capy-owner canvas stop failed: {stop}"));
                    }
                }
            }
        }
    }

    #[cfg(any(test, feature = "bench"))]
    fn record_frame(&mut self, started: web_time::Instant, now_ns: u64) {
        let owner_ms = started.elapsed().as_secs_f64() * 1e3;
        let unpainted = self.session.take_unpainted_ink();
        let engine = self.session.engine();
        if let Some(recorder) = &self.recorder {
            let draw = engine.backend().last_draw();
            recorder.frame_cpu(draw, owner_ms, engine.metrics().frame_ms);
            if let Some((from_ns, tail)) = unpainted {
                recorder.unpainted(from_ns, tail, (draw, now_ns));
            }
        }
    }

    #[cfg(any(test, feature = "bench"))]
    fn bench_device(&self) -> crate::owner_state::BenchDevice {
        let worker = self.session.engine().backend();
        let probe = worker.surface_probe_info().unwrap_or_default();
        crate::owner_state::BenchDevice {
            adapter: crate::owner_state::BenchAdapter {
                name: probe.adapter, vendor: probe.vendor, device: probe.device, driver: probe.driver, backend: probe.backend,
            },
            timestamp_queries: probe.timestamp_queries,
            gpu_phases: probe.gpu_phases,
            present_mode: probe.present_mode,
            refresh_hz: worker.clock.refresh().map(|period| 1e9 / period as f64),
            shown_source: worker.clock.shown_source().name().to_owned(),
        }
    }

    #[cfg(any(test, feature = "bench"))]
    fn reply_bench_drain(&mut self, now_ns: u64) -> Option<u64> {
        let (_, deadline) = self.bench_drain.as_ref()?;
        let recorder = self.recorder.as_ref();
        let shown = self.session.engine().backend().clock.shown_source();
        if now_ns < *deadline && recorder.is_some_and(|recorder| !recorder.complete(shown)) {
            return Some(now_ns.saturating_add(BENCH_DRAIN_POLL_NS).min(*deadline));
        }
        let (reply, _) = self.bench_drain.take()?;
        let _ = reply.send(recorder.map_or_else(Default::default, |recorder| recorder.drain(shown)));
        None
    }

    fn reply_query(&mut self, reply: mpsc::Sender<OwnerQuery>) {
        self.flush_batch_snapshot();
        let _ = self.session.renderer_mut().ready();
        let _ = reply.send(self.query());
    }

    fn chrome_input(&mut self, event: layer_ui::ChromeEvent, facts: layer_ui::ChromeFacts, viewport: [f32; 2]) -> bool {
        let Ok(reply) = self.session.input(UiInput::Chrome { event, facts, viewport }) else { return false };
        self.apply_pointer_reply(&reply, 0);
        reply.handled
    }

    fn handle_touch(&mut self, contact: crate::owner_state::CanvasTouch) {
        let crate::owner_state::CanvasTouch { id, phase, position_physical, time, .. } = contact;
        let (viewport, scale) = (self.logical_viewport(), self.scale.factor());
        let Ok(reply) = contact.apply(&mut self.session, viewport, scale) else { return };
        self.apply_pointer_reply(&reply, time.receipt_ns);
        if reply.cancel_paint {
            if reply.paint_cancelled {
                self.touch_points.clear();
            } else if let Some(pos) = self.touch_points.remove(&id) {
                self.emit_pointer_pen(ContactPhase::Cancel, pos, time.event_ns, ToolKind::Finger);
            }
        }
        if reply.paint {
            if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                self.touch_points.remove(&id);
            } else {
                self.touch_points.insert(id, position_physical);
            }
            self.emit_pointer_pen(phase, position_physical, time.event_ns, ToolKind::Finger);
        } else if !reply.edge_hold {
            self.touch_points.remove(&id);
        }
    }

    fn start(
        init: OwnerInit,
        shared: Arc<SharedState>,
        owner_tx: OwnerSender,
        wake: Arc<dyn WakeHost>,
        signals: Arc<OwnerSignals>,
        ui_tx: CapyUiSender,
        comp_tx: CompSender,
    ) -> Result<Box<Self>, String> {
        let (saved_settings, localization) = saved_launch_settings(init.services.as_ref(), init.platform.as_ref());
        let initial_settings = init.platform.system_settings().current();
        let initial_transparency = saved_settings
            .as_deref()
            .map(|saved| layer_ui::Settings::restore_for(init.services.platform(), saved, &localization).transparency)
            .unwrap_or_default();
        shared.composed_chrome.set_uses_glass(initial_transparency.uses_glass(initial_settings.high_contrast));
        let startup_doc = layer_ui::startup_drawing(init.screen, &localization, init.memory_budget.clone());
        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "ComposedUi uses Arc across native threads while Wasm chrome handles are single-threaded"))]
        let composed_ui = Arc::new(ComposedUi::new(Arc::clone(&shared.composed_chrome)));
        let renderer = RenderWorker::new_with_host(
            init.loop_host.as_ref(),
            CONTENT_STAGE,
            init.services.canvas_platform(),
            init.parent.clone(),
            Some(Box::new(init.surface_lease.clone())),
            wake.clone(),
            startup_doc.composition().color,
            localization.clone(),
            None,
            Some(composed_ui),
        )?;
        Self::with_renderer(init, shared, owner_tx, wake, signals, ui_tx, comp_tx, (renderer, startup_doc, localization, saved_settings))
    }

    #[allow(clippy::too_many_arguments)]
    fn with_renderer(
        init: OwnerInit,
        shared: Arc<SharedState>,
        owner_tx: OwnerSender,
        wake: Arc<dyn WakeHost>,
        signals: Arc<OwnerSignals>,
        ui_tx: CapyUiSender,
        comp_tx: CompSender,
        (renderer, startup_doc, localization, saved_settings): (RenderWorker, layer_core::Document, Arc<Localizer>, Option<String>),
    ) -> Result<Box<Self>, String> {
        let platform = init.services.platform();
        let recorder = init.services.wants_launch_probe().then(FrameRecorder::latency_trace);
        #[cfg(any(test, feature = "bench"))]
        let recorder = recorder.or_else(|| Some(FrameRecorder::idle()));
        let recorder = recorder.map(Arc::new);
        renderer.clock.set_dedicated_owner(true);
        renderer.set_recorder(recorder.clone());
        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "SharedHostTextures uses Arc across native threads while Wasm textures are single-threaded"))]
        let host_textures = Arc::new(SharedHostTextures::new(renderer.navigator_handle()));
        let _ = comp_tx.send(CompMsg::SetHostTextures(host_textures.clone()));
        #[cfg(any(test, feature = "test-support"))]
        let all_stats = Arc::new(std::sync::Mutex::new(vec![renderer.stats.clone()]));

        let scale = OutputScale::new(init.initial_scale);
        let physical = scale.physical_extent(init.initial_logical);
        let mut session = UiSession::from_project_localized_boxed(
            renderer, startup_doc, None, physical, platform, localization.clone(),
        )?;
        session.mark_startup_drawing();
        let classified = session.set_device_class(device_class(init.form_factor));
        session.defer_publication(classified);
        if let Some(saved) = saved_settings {
            let restored = layer_ui::Settings::restore_for(platform, &saved, &localization);
            if let Ok(restored) = session.dispatch(UiAction::RestoreSettings {
                settings: Box::new(restored),
            }) {
                session.defer_publication(restored);
            }
        }
        follow_system_settings(&init.platform, owner_tx.clone());
        let initial_settings = init.platform.system_settings().current();
        let _ = ui_tx.send(UiMsg::App(gesture_policy(&initial_settings), Delivery::BeforeRender));
        let _ = session.set_touch_policy(session_touch_policy(&initial_settings, scale.factor()));
        for action in system_settings_actions(&initial_settings) {
            if let Ok(applied) = session.dispatch(action) {
                session.defer_publication(applied);
            }
        }
        session.renderer_mut().finish_startup_catalog()?;
        let workspaces = init
            .services
            .workspace_store()
            .map(|store| {
                let due = signals.clone();
                let ws_wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || due.workspace_due());
                WorkspaceController::new_owned_localized(
                    store, platform, init.services.workspace_owner(), wall_now_ms(),
                    localization.clone(), ws_wake,
                )
            });
        if workspaces.is_none() {
            let started = finish_startup_without_workspaces(&mut session, platform)?;
            session.defer_publication(started);
        }
        let initial_corner_radius = shared.shell.layout.load().outer_corner_radius();
        session.renderer_mut().geometry = Some(Geometry {
            epoch: 0,
            position: [0, 0],
            scale,
            corner_radius: initial_corner_radius,
        });
        session.renderer_mut().present_frames = true;

        let initial_change = UiChange {
            revision: session.state().revision,
            regions: layer_ui::regions::ALL,
            ..Default::default()
        };
        let initial_snapshot = UiSnapshot::from_state(session.state(), initial_change, 0)
            .publish_session(&mut session, initial_change, 0);
        let drawing_tabs = DrawingTabStore::new(&session);
        let pixel_work = init.loop_host.job_lane("capy-pixels")?;
        let file_work = init.loop_host.job_lane("capy-file-requests")?;
        let status_lane = init.loop_host.job_lane("capy-status")?;
        let mut requests = HostRequests::new(init.loop_host.as_ref(), file_work.clone(), owner_tx.clone(), comp_tx.clone(), init.services.clone(),
            init.platform.clone(), init.memory_budget.clone())?;
        requests.note_settings_restored(&session.state().settings);
        let proof_worker = init.loop_host.worker_lane("capy-live-edit");
        let live_edit_worker = if cfg!(target_arch = "wasm32") {
            proof_worker.as_ref().ok().cloned()
        } else {
            None
        };
        let live_edit_dabs = LiveEditDabWorker::new(live_edit_worker, owner_tx.clone());
        let (order_services, order_owner) = (init.services.clone(), owner_tx.clone());
        status_lane.request(|| false, move || order_services.window_control_order(), move |order| {
            if let Outcome::Done(Some(order)) = order { order_owner.send(OwnerMsg::WindowControlOrder(order)); }
        });
        let mut rt = Box::new(Self {
            loop_host: init.loop_host.clone(),
            parent: init.parent,
            surface_lease: init.surface_lease,
            services: init.services.clone(),
            shell: init.shell,
            screen: init.screen,
            memory_budget: init.memory_budget,
            wake,
            language: language::LanguageWork::new(localization.clone(), init.loop_host.job_lane("capy-localization")?, owner_tx.clone()),
            localization,
            comp_tx,
            ui_tx,
            shared,
            session,
            workspaces,
            signals,
            close_state: WindowCloseState::Open,
            window_close_queued: false,
            backgrounded: false,
            queued_opens: std::collections::VecDeque::new(),
            brush_assets_swept: false,
            shown_snapshot: Arc::new(initial_snapshot.clone()),
            snapshot: initial_snapshot,
            cursor: CanvasCursor::default(),
            cursor_dirty: false,
            configured_geometry: false,
            geometry_epoch: 0,
            display_rotation: None,
            size: SurfaceSize::Logical(init.initial_logical),
            scale,
            corner_radius: initial_corner_radius,
            needs_present: true,
            pending_regions: 0,
            waiting_for_worker: false,
            canvas_respawned: false,
            navigation_input_ns: 0,
            view_ui_ns: 0,
            view_ui_deferred: false,
            touch_points: HashMap::new(),
            touch_seq: 0,
            pinch_anchor: None,
            pan_momentum: crate::owner_state::CanvasPanMomentum::default(),
            loupe: Default::default(),
            action_seq: ctk::AckedSeq::new(),
            last_camera_moving: false,
            last_canvas_cursor: ctk_scene::CursorIcon::Default,
            env_dark_override: dark_theme_override_from_env(),
            remembered_theme: None,
            deferred_ui_snapshot: false,
            last_ui_notify_slot: 0,
            last_continuous_edit_ns: 0,
            active_effect_gesture: false,
            batch_regions: 0,
            batch_force_notify: false,
            batch_accepted_ns: 0,
            thumbnails: ThumbnailUploadQueue::new(owner_tx.clone()),
            pending_brush_swatches: Vec::new(),
            brush_preview: BrushPreviewUpload::new(PreviewSource::Toolbar),
            brush_pad: BrushPreviewUpload::new(PreviewSource::Pad),
            brush_textures: BrushTextureUploads::new(pixel_work.clone(), owner_tx.clone()),
            filter_previews: FilterPreviewUpload::new(owner_tx.clone(), pixel_work.clone()),
            tile_images: crate::tile_images::TileImages::new(pixel_work.clone(), owner_tx.clone()),
            proof: crate::proof_work::ProofWork::new(proof_worker, owner_tx.clone(),
                init.services.storage_roots().ok().flatten().map(|roots| roots.color_profiles())),
            requests,
            live_edit_dabs,
            pixel_work,
            waveform: crate::waveform::WaveformUpload::new(owner_tx.clone()),
            navigator: NavigatorRequest::default(),
            system: init.platform.system_settings().current(),
            capture_language_key: init.capture_language_key,
            capture_language: None,
            recording: crate::stroke_recording::RecordingWork::new(owner_tx.clone(), init.platform.clone(), file_work),
            measurement_generation: 0,
            last_measure_style: None,
            last_panel_batch: None,
            last_window_title: String::new(),
            last_unsaved_work: false,
            launch_probe_emitted: false,
            launch_progress: 0.0,
            awaiting_document_frame: None,
            withhold_document_snapshot: false,
            non_canvas_focus: init.non_canvas_focus,
            chrome: init.chrome,
            status: crate::system_status::StatusSampler::new(status_lane, init.services.clone(), owner_tx.clone()),
            pending_system_status: None,
            pending_window_control_order: None,
            drawing_tabs,
            recorder,
            #[cfg(any(test, feature = "bench"))]
            bench_drain: None,
            #[cfg(any(test, feature = "bench"))]
            bench_downs: (0, std::collections::VecDeque::new()),
            pen_sequence: 0,
            painting_pen: None,
            recovery: None,
            gallery: gallery::OwnerGallery::new(None, None, None, init.platform, owner_tx.clone(), None),
            host_textures,
            pen_side_button: None,
            #[cfg(any(test, feature = "test-support"))]
            all_stats,
        });
        rt.start_recovery(owner_tx.clone());
        rt.start_gallery(owner_tx.clone());
        let _ = rt.tick_workspaces();
        let mut snap = rt.snapshot.clone();
        rt.sync_tabs_snapshot(&mut snap);
        rt.snapshot = snap;
        rt.sync_window_title();
        let snap_arc = Arc::new(rt.snapshot.clone());
        rt.shared.model.snapshot.store(Arc::new(Some(snap_arc.clone())));
        rt.show_snapshot(snap_arc);
        rt.prepare_startup()?;
        Ok(rt)
    }
}

struct OwnerLoopState {
    rt: Box<OwnerRuntime>,
    pace: Pace,
    urgency: Urgency,
    down_expedited: bool,
    ui_deadline_ns: Option<u64>,
    last_workspace_tick: web_time::Instant,
    next_stats_sample_ns: u64,
    closing_until: Option<u64>,
}

impl OwnerLoopState {
    fn workspace_due_ns(&self, now_ns: u64) -> Option<u64> {
        let due_ms = self.rt.workspaces.as_ref()?.next_tick_ms()?;
        let spacing = WORKSPACE_TICK_SPACING.saturating_sub(self.last_workspace_tick.elapsed());
        let wait = Duration::from_millis(due_ms.saturating_sub(wall_now_ms())).max(spacing);
        Some(now_ns.saturating_add(wait.as_nanos() as u64))
    }

    fn handle_contact(
        &mut self,
        batch: content_input::ContentBatch,
        info: &layer_ui::PenDeviceInfo,
        pen_down_arrived: &mut bool,
        immediate_expedite: &mut bool,
    ) {
        if batch.kind() == content_input::BatchKind::Real && batch.samples().iter().any(|s| s.phase == PenPhase::Down) {
            self.rt.stop_pan_momentum();
        }
        self.rt.session.register_pen_device(info);
        if batch.kind() == content_input::BatchKind::Real {
            let scale = self.rt.scale.factor().max(f32::EPSILON);
            let origin = batch.samples().first().map(|s| [s.position[0] / scale, s.position[1] / scale]);
            self.rt.sync_pen_side_button(crate::capy_app::press_button_to_pen(batch.button()), origin);
        }
        if batch.device().features.contains(content_input::DeviceFeatures::PREDICTION) {
            let predicted = self.rt.session.set_platform_prediction_available(true);
            self.rt.session.defer_publication(predicted);
        }
        let view_revision = self.rt.session.state().camera.revision;
        for sample in batch.samples() {
            self.rt.pen_sequence += 1;
            let event = PenEvent { view_revision, ..PenEvent::from_sample(&batch, sample, self.rt.pen_sequence) };
            #[cfg(any(test, feature = "bench"))]
            let bench_down = batch.kind() == content_input::BatchKind::Real && event.phase == PenPhase::Down;
            #[cfg(any(test, feature = "bench"))]
            if bench_down {
                self.rt.note_bench_down(batch.contact());
            }
            if !self.rt.workspace_admits(&event.phase) {
                #[cfg(any(test, feature = "bench"))]
                if bench_down {
                    self.rt.rule_bench_down(Some("WorkspaceRefused".into()));
                }
                continue;
            }
            match batch.kind() {
                content_input::BatchKind::Real => self.handle_pen_event(event, pen_down_arrived, immediate_expedite),
                content_input::BatchKind::Predicted => {
                    if self.rt.painting_pen == Some(event.device_id)
                        && let Some(contact) = self.rt.session.filter_pen_contact(event)
                    {
                        let event = self.rt.session.stroke_sample(contact);
                        self.rt.paint_contact(event);
                    }
                }
                content_input::BatchKind::Correction => {
                    if let Some(event) = self.rt.session.filter_pen(event) {
                        self.rt.paint_contact(event);
                    }
                }
            }
        }
    }

    fn handle_pen_event(&mut self, event: PenEvent, pen_down_arrived: &mut bool, immediate_expedite: &mut bool) {
        let Some(contact) = self.rt.session.filter_pen_contact(event) else {
            return;
        };
        let event = self.rt.session.stroke_sample(contact);
        self.rt.session.cursor_input(Some(contact));
        let contact = match event.phase {
            PenPhase::Hover => None,
            PenPhase::Down => Some(ContactPhase::Down),
            PenPhase::Move => Some(ContactPhase::Move),
            PenPhase::Up => Some(ContactPhase::Up),
            PenPhase::Cancel => Some(ContactPhase::Cancel),
        };
        if let Some(contact_phase) = contact {
            if event.phase == PenPhase::Down {
                *pen_down_arrived = true;
                self.rt.focus_canvas_if_needed();
            }
            if matches!(event.phase, PenPhase::Up | PenPhase::Cancel) {
                *immediate_expedite = true;
            }
            let pointer_kind = PointerKind::from(event.tool);
            let paint = self
                .rt
                .session
                .input(UiInput::Pointer {
                    id: event.device_id,
                    phase: contact_phase,
                    kind: pointer_kind,
                    button: PointerButton::Primary,
                    position: [event.surface_position.x, event.surface_position.y],
                    time_ns: event.timestamp_ns,
                })
                .map(|reply| {
                    if reply.cancel_paint && reply.paint_cancelled {
                        self.rt.touch_points.clear();
                    }
                    self.rt.apply_pointer_reply(&reply, event.timestamp_ns)
                })
                .unwrap_or(false);
            if paint {
                if let Some(trace) = self.rt.recorder.as_ref()
                    && event.tool == ToolKind::Pen
                {
                    let phase_code = match event.phase {
                        PenPhase::Down => Some(1),
                        PenPhase::Move => Some(2),
                        PenPhase::Up => Some(3),
                        _ => None,
                    };
                    if let Some(code) = phase_code {
                        trace.record_input(event.sequence, event.timestamp_ns, self.rt.now_ns(), code);
                    }
                }
                self.rt.painting_pen = matches!(event.phase, PenPhase::Down | PenPhase::Move).then_some(event.device_id);
                self.rt.paint_contact(event);
                #[cfg(any(test, feature = "bench"))]
                if event.phase == PenPhase::Down {
                    let refusal = self.rt.session.engine().stroke_refusal(&event).map(|refusal| format!("{refusal:?}"));
                    self.rt.rule_bench_down(refusal);
                }
                return;
            }
        }
        if self.rt.painting_pen == Some(event.device_id) && matches!(event.phase, PenPhase::Up | PenPhase::Cancel) {
            self.rt.painting_pen = None;
            self.rt.paint_contact(PenEvent { phase: PenPhase::Cancel, ..event });
        }
        self.rt.update_cursor();
    }

    fn handle_other_msg(&mut self, msg: OwnerMsg, immediate_expedite: &mut bool) {
        match msg {
            #[cfg(any(test, feature = "bench"))]
            OwnerMsg::BenchArm { run, repeat, capacity, detail, profile } => {
                let flags = layer_canvas_host::frame_record::BenchFlags { detail: detail || profile, profile };
                if let Some(recorder) = &self.rt.recorder { recorder.arm(run, repeat, capacity, flags); }
            }
            #[cfg(any(test, feature = "bench"))]
            OwnerMsg::BenchDrain(reply) => {
                self.rt.bench_drain = Some((reply, self.rt.now_ns().saturating_add(BENCH_DRAIN_WAIT_NS)));
            }
            #[cfg(any(test, feature = "bench"))]
            OwnerMsg::BenchQuit => self.rt.finish_window_close(),
            #[cfg(any(test, feature = "bench"))]
            OwnerMsg::BenchResetBrushes(reply) => {
                let reset = self.rt.session.reset_brushes().map(|change| {
                    let regions = change.regions;
                    self.rt.pending_regions |= regions;
                    self.rt.needs_present |= change.needs_present();
                    self.rt.publish_snapshot(change, SnapshotSource::Action);
                    self.rt.observe_workspace_regions(regions);
                });
                let _ = reply.send(reset);
            }
            #[cfg(any(test, feature = "test-support"))]
            OwnerMsg::CaptureCanvas(reply) => {
                let _ = reply.send(self.rt.session.engine().backend().request_capture(layer_canvas_host::display_color::ViewColor::Srgb));
            }
            OwnerMsg::PointerHover(event) => {
                self.rt.session.cursor_input(event);
                self.rt.update_cursor();
            }
            OwnerMsg::Pointer { phase, .. } if !self.rt.workspace_admits(&phase) => {}
            OwnerMsg::Chrome { event, facts, viewport } => { self.rt.chrome_input(event, facts, viewport); }
            OwnerMsg::Pointer { id, phase, button, position_physical, time_ns } => {
                if phase == ContactPhase::Down {
                    self.rt.stop_pan_momentum();
                    self.rt.focus_canvas_if_needed();
                }
                if let Ok(reply) = self.rt.session.input(UiInput::Pointer {
                    id,
                    phase,
                    kind: PointerKind::Mouse,
                    button,
                    position: position_physical,
                    time_ns,
                }) && self.rt.apply_pointer_reply(&reply, time_ns)
                {
                    self.rt.emit_pointer_pen(phase, position_physical, time_ns, ToolKind::Mouse);
                }
            }
            OwnerMsg::Pinch { phase, origin_physical, delta_physical, scale, rotation, time_ns, explicit_end } => match phase {
                GesturePhase::Begin => {
                    self.rt.stop_pan_momentum();
                    self.rt.pinch_anchor = Some((origin_physical, 1.0));
                    self.rt.session.begin_indirect_pinch(time_ns, explicit_end);
                }
                GesturePhase::Update => {
                    if let Some((from, prev_scale)) = self.rt.pinch_anchor {
                        let to = [from[0] + delta_physical[0], from[1] + delta_physical[1]];
                        if scale.is_finite() && scale > 0.0 && prev_scale > 0.0 {
                            if let Ok(change) = self.rt.session.update_indirect_pinch(
                                from, to, scale / prev_scale, scale, rotation, time_ns,
                            ) {
                                self.rt.note_navigation(change);
                            }
                            self.rt.pinch_anchor = Some((to, scale));
                        }
                    }
                }
                GesturePhase::End | GesturePhase::Cancel => {
                    self.rt.pinch_anchor = None;
                    let start_ns = self.rt.now_ns();
                    if let Some(change) = self.rt.session.finish_indirect_pinch(time_ns, start_ns, phase == GesturePhase::Cancel) {
                        self.rt.note_navigation(change);
                    }
                }
            },
            OwnerMsg::TrackpadTouch { id, phase, position_physical, time_ns } => {
                if phase == ContactPhase::Down { self.rt.stop_pan_momentum(); }
                if let Ok(reply) = self.rt.session.input(UiInput::TrackpadTouch { id, phase, position: position_physical, time_ns }) {
                    self.rt.apply_pointer_reply(&reply, time_ns);
                }
            }
            OwnerMsg::Scroll(scroll) => {
                let now_ns = self.rt.now_ns();
                if let Ok(change) = self.rt.pan_momentum.scroll(&mut self.rt.session, scroll, self.rt.scale.factor(), now_ns)
                    && (change.regions != 0 || change.needs_present())
                {
                    self.rt.note_navigation(change);
                }
            }
            OwnerMsg::StopScroll => self.rt.stop_pan_momentum(),
            OwnerMsg::CanvasGeometry { layout } => {
                self.rt.shared.composed_chrome.set_canvas_idle(self.rt.is_canvas_idle() || self.rt.session.rendering_suspended());
                self.rt.session.set_mouse_double_click_ns(layout.double_click.interval_ns);
                if !layout.configured || self.rt.configured_geometry && layout.geometry_epoch <= self.rt.geometry_epoch { return; }
                let scale = OutputScale::new(layout.scale);
                let epoch_changed = self.rt.geometry_epoch != layout.geometry_epoch;
                self.rt.geometry_epoch = layout.geometry_epoch;
                if let Some(screen) = layout.screen { self.rt.screen = Some(crate::capy_app::screen_info(screen)); }
                let corner_radius = layout.outer_corner_radius();
                let mut regions = sync_shell_fullscreen(&mut self.rt.session, &layout)
                    .map_or(0, |change| change.regions);
                self.rt.pending_regions |= regions;
                let size_or_scale_changed = !self.rt.configured_geometry
                    || self.rt.size != layout.size
                    || self.rt.scale != scale;
                let delta_turns = match (self.rt.display_rotation, layout.rotation) {
                    (Some((prev_display, prev_rot)), Some(next_rot)) if prev_display == layout.display_id => prev_rot.delta_to(next_rot),
                    _ => 0,
                };
                let rotation_changed = delta_turns != 0;
                let display_changed = self.rt.display_rotation.is_some_and(|(prev_display, _)| prev_display != layout.display_id);
                let radius_changed = (self.rt.corner_radius - corner_radius).abs() > 1e-3;
                if size_or_scale_changed || rotation_changed || radius_changed || epoch_changed {
                    let first_configure = !self.rt.configured_geometry;
                    let scale_changed = self.rt.scale != scale;
                    self.rt.configured_geometry = true;
                    self.rt.size = layout.size;
                    self.rt.scale = scale;
                    if scale_changed {
                        let _ = self.rt.session.set_touch_policy(session_touch_policy(&self.rt.system, scale.factor()));
                    }
                    self.rt.corner_radius = corner_radius;
                    if size_or_scale_changed || rotation_changed {
                        if let Ok(resized) = self.rt.session.set_viewport_rotated(
                            self.rt.logical_viewport(),
                            self.rt.physical_extent(),
                            delta_turns,
                        ) {
                            if let Some(rotation) = layout.rotation {
                                self.rt.display_rotation = Some((layout.display_id, rotation));
                            } else if display_changed {
                                self.rt.display_rotation = None;
                            }
                            self.rt.pending_regions |= resized.regions;
                            regions |= resized.regions;
                        }
                        if size_or_scale_changed {
                            let measured = self.rt.sync_host_measurements();
                            if measured != 0 {
                                self.rt.pending_regions |= measured;
                            }
                            regions |= measured;
                            if first_configure {
                                regions |= layer_ui::regions::LAYOUT | layer_ui::regions::CAMERA;
                            }
                        }
                    } else if let Some(rotation) = layout.rotation {
                        if display_changed || self.rt.display_rotation.is_none() {
                            self.rt.display_rotation = Some((layout.display_id, rotation));
                        }
                    } else if display_changed {
                        self.rt.display_rotation = None;
                    }
                    self.rt.needs_present = true;
                    *immediate_expedite = true;
                }
                if regions != 0 {
                    self.rt.publish_snapshot(UiChange {
                        revision: self.rt.session.state().revision,
                        regions,
                        ..Default::default()
                    }, SnapshotSource::Action);
                }
            }
            OwnerMsg::Dispatch(action, reply) if !self.rt.workspace_admits(&action) => {
                let _ = reply.send(Ok(()));
            }
            OwnerMsg::Dispatch(action, reply) => {
                self.rt.stop_pan_momentum();
                self.rt.flush_batch_snapshot();
                let now_ns = self.rt.now_ns();
                self.rt.note_action_continuity(&action, now_ns);
                let restores_settings = matches!(action, UiAction::RestoreSettings { .. } | UiAction::RestoreSavedSettings { .. });
                let res = match self.rt.session.dispatch_user_action(action) {
                    Ok(mut change) => {
                        if restores_settings {
                            self.rt.requests.note_settings_restored(&self.rt.session.state().settings);
                        }
                        self.rt.pending_regions |= change.regions;
                        if change.needs_present() {
                            self.rt.needs_present = true;
                        }
                        if (change.regions
                            & (layer_ui::regions::LAYOUT | layer_ui::regions::CUSTOMIZATION))
                            != 0
                        {
                            self.rt.snapshot = self.rt.publish_acked_session(change, false);
                            let measured = self.rt.sync_host_measurements();
                            change.regions |= measured;
                            self.rt.pending_regions |= measured;
                            if (measured & layer_ui::regions::CAMERA) != 0 {
                                self.rt.needs_present = true;
                            }
                        }
                        let regions = change.regions;
                        self.rt.publish_snapshot(change, SnapshotSource::Action);
                        self.rt.observe_workspace_regions(regions);
                        if (regions & layer_ui::regions::HOST) != 0 {
                            self.rt.tick_workspaces();
                        }
                        self.rt.service_document_close();
                        self.rt.drain_queued_requests();
                        Ok(())
                    }
                    Err(err) => {
                        self.rt.surface_host_error(err.clone());
                        Err(err)
                    }
                };
                let _ = reply.send(res);
            }
            OwnerMsg::DispatchAsync { action, seq, accepted_ns } => {
                self.rt.handle_dispatch_async(action, seq, accepted_ns);
            }
            OwnerMsg::DispatchProofAsync { action, seq, accepted_ns } => {
                self.rt.handle_dispatch_proof_async(action, seq, accepted_ns);
            }
            OwnerMsg::LiveEditDabsReady { epoch, job_id, outcome } => {
                let now_ns = self.rt.now_ns();
                let change = self.rt.live_edit_dabs.complete(
                    epoch,
                    job_id,
                    outcome,
                    &mut self.rt.session,
                    now_ns,
                );
                self.rt.apply_live_edit_dab_change(change);
            }
            OwnerMsg::HostCompleted(completion) => {
                match self.rt.requests.complete(&mut self.rt.drawing_tabs, &mut self.rt.session, completion) {
                    Ok(Some(change)) => {
                        let regions = change.regions;
                        self.rt.publish_snapshot(change, SnapshotSource::Action);
                        self.rt.observe_workspace_regions(regions);
                        if (regions & layer_ui::regions::HOST) != 0 { self.rt.tick_workspaces(); }
                        self.rt.service_document_close();
                    }
                    Ok(None) => self.rt.publish_progress(),
                    Err(error) => self.rt.surface_host_error(error),
                }
                self.rt.drain_queued_requests();
            }
            OwnerMsg::SystemStatusVisible(visible) => self.rt.status.set_visible(visible),
            OwnerMsg::SystemStatusSampled(sample) => {
                let now = self.rt.now_ns();
                if let Some(status) = self.rt.status.sampled(now, sample) {
                    self.rt.pending_system_status = Some(status);
                }
            }
            OwnerMsg::WindowControlOrder(order) => self.rt.pending_window_control_order = Some(order),
            OwnerMsg::SystemSettings(settings) => {
                let (seq, now_ns) = (self.rt.action_seq.get(), self.rt.now_ns());
                for action in system_settings_actions(&settings) { self.rt.handle_dispatch_async(action, seq, now_ns); }
                let _ = self.rt.ui_tx.send(UiMsg::App(gesture_policy(&settings), Delivery::BeforeRender));
                let _ = self.rt.session.set_touch_policy(session_touch_policy(&settings, self.rt.scale.factor()));
                self.rt.system = settings;
                self.rt.request_language();
            }
            OwnerMsg::LanguagePrepared(request, localization) => if self.rt.language.prepared(request, localization) { self.rt.publish_language(); },
            OwnerMsg::RequestThumbnails { drawing, layers, released } => self.rt.request_thumbnails(drawing, layers, released),
            OwnerMsg::RequestGalleryThumbs(reqs) => self.rt.request_gallery_thumbs(reqs),
            OwnerMsg::Gallery(reply) => {
                self.rt.on_gallery(reply);
                *immediate_expedite = true;
            }
            OwnerMsg::GalleryWatched => self.rt.on_gallery_watched(),
            OwnerMsg::WindowActivated => {
                self.rt.on_gallery_watched();
                if self.rt.close_state == WindowCloseState::Open {
                    self.rt.requests.reload_saved_settings(&self.rt.drawing_tabs, &self.rt.session);
                }
            }
            OwnerMsg::GalleryArtworkCaptured { flight_serial, key, tab_id, document_id, texture } => {
                self.rt.on_gallery_artwork_captured(flight_serial, key, tab_id, document_id, texture);
            }
            OwnerMsg::ReleaseGalleryTexturesBefore(before_gen) => {
                self.rt.reclaim_gallery_host_textures(before_gen);
            }
            OwnerMsg::LayerThumbnailReady { request, pixels } => self.rt.thumbnails.finish(
                &self.rt.comp_tx, request, pixels, self.rt.session.state().document_file.drawing, self.rt.session.engine().has_active_stroke(),
            ),
            OwnerMsg::RequestBrushSwatches(ids) => self.rt.request_brush_swatches(ids),
            OwnerMsg::SetFilterPreviewDemand(demand) => {
                let now = self.rt.now_ns();
                self.rt.filter_previews.set_demand(demand, now);
            }
            OwnerMsg::DecodedFilterPreviews { rows } => {
                let now = self.rt.now_ns();
                let active = self.rt.session.engine().has_active_stroke();
                for msg in self.rt.filter_previews.decoded(rows, now) {
                    self.rt.thumbnails.send_or_defer_upload(&self.rt.comp_tx, msg, active);
                }
            }
            OwnerMsg::SetBrushPreview(token) => {
                self.rt.brush_preview.set_token(token);
                self.rt.brush_textures.set_preview_token(PreviewSource::Toolbar, token);
            }
            OwnerMsg::SetBrushPad(token) => {
                self.rt.brush_pad.set_token(token);
                self.rt.brush_textures.set_preview_token(PreviewSource::Pad, token);
            }
            OwnerMsg::RequestTileImages(requests) => {
                self.rt.tile_images.request(&self.rt.session, requests);
            }
            OwnerMsg::TileImageReady(upload) => {
                let active = self.rt.session.engine().has_active_stroke();
                self.rt.thumbnails.send_or_defer_upload(&self.rt.comp_tx, upload, active);
            }
            OwnerMsg::BrushPixelsReady(ready) => {
                if let Some(msg) = self.rt.brush_textures.accept(ready) {
                    if let CompMsg::UploadTexture { key, .. } = &msg
                        && key.namespace == layer_ui_app::TextureNamespace::BrushSwatch.id()
                    {
                        for (id, known) in &mut self.rt.pending_brush_swatches {
                            if u64::from(*id) == key.id { *known = Some(key.revision); }
                        }
                    }
                    let active = self.rt.session.engine().has_active_stroke();
                    self.rt.thumbnails.send_or_defer_upload(&self.rt.comp_tx, msg, active);
                }
            }
            OwnerMsg::SetWaveform(request) => self.rt.waveform.set(request),
            OwnerMsg::SetNavigator(spec) => {
                self.rt.navigator.spec = spec;
                if spec.is_some() {
                    self.rt.host_textures.set_navigator_demand(true);
                    if std::mem::take(&mut self.rt.navigator.document_switched) {
                        self.rt.navigator.shown = None;
                    }
                } else {
                    self.rt.navigator.document_switched = false;
                    self.rt.reset_navigator_host(true);
                }
                let now_ns = self.rt.now_ns();
                if let Err(error) = self.rt.sync_navigator(now_ns) { self.rt.surface_host_error(error); }
            }
            OwnerMsg::WaveformPrepared { revision, pixels } => self.rt.waveform.prepared(revision, pixels),
            OwnerMsg::ProofPrepared(receipt) => {
                let owner = self.rt.session.engine().backend().proof_owner;
                match self.rt.proof.complete(&mut self.rt.session, owner, *receipt) {
                    Ok(change) => {
                        self.rt.pending_regions |= change.regions;
                        self.rt.batch_regions |= change.regions | layer_ui::regions::DOCUMENT | layer_ui::regions::COMMANDS;
                        self.rt.needs_present |= change.needs_present();
                        self.rt.observe_workspace_regions(change.regions);
                    }
                    Err(error) => self.rt.surface_host_error(error.proof_message(self.rt.session.localization())),
                }
                self.rt.batch_force_notify = true;
            }
            OwnerMsg::ProofUploaded { owner, serial, result } => {
                if self.rt.proof.uploaded(owner, serial, result) {
                    self.rt.batch_regions |= layer_ui::regions::DOCUMENT | layer_ui::regions::COMMANDS;
                    self.rt.batch_force_notify = true;
                    self.rt.needs_present = true;
                }
            }
            OwnerMsg::Recovery(reply) => {
                self.rt.on_recovery(reply);
                self.rt.settle_background();
                *immediate_expedite = true;
            }
            OwnerMsg::RespondSessionRecovery { serial, choice } => {
                self.rt.answer_recovery(serial, choice);
                *immediate_expedite = true;
            }
            OwnerMsg::WorkspaceTick => {
                if self.rt.tick_workspaces() {
                    *immediate_expedite = true;
                }
                self.last_workspace_tick = web_time::Instant::now();
            }
            OwnerMsg::SwitchWorkspace(id, reply) => {
                match self.rt.switch_workspace(id) {
                    Ok(expedite) => {
                        *immediate_expedite |= expedite;
                        let _ = reply.send(Ok(()));
                    }
                    Err(err) => {
                        let _ = reply.send(Err(err));
                    }
                }
                self.last_workspace_tick = web_time::Instant::now();
            }
            OwnerMsg::OpenPath(path, reply) => {
                if self.rt.close_state == WindowCloseState::Open && !self.rt.window_close_queued {
                    self.rt.requests.open_path(path, self.rt.session.state().settings.photo_open,
                        self.rt.localization.clone(), reply);
                } else {
                    let _ = reply.send(Err(layer_ui::DocumentTransportRefusal::CloseOperation.message(&self.rt.localization).to_string()));
                }
            }
            OwnerMsg::OpenFiles(files) => {
                if !files.is_empty() {
                    self.rt.requests.classify_files(files, None);
                    *immediate_expedite = true;
                }
            }
            OwnerMsg::FileDrop { files, target, position_logical: [x, y] } => {
                if self.rt.close_state != WindowCloseState::Open || self.rt.window_close_queued {
                    self.rt.surface_host_error(layer_ui::DocumentTransportRefusal::CloseOperation.message(&self.rt.localization).to_string());
                } else if !files.is_empty() {
                    let scale = self.rt.scale.factor();
                    self.rt.requests.classify_files(files, Some((target, layer_core::Point { x: x * scale, y: y * scale })));
                }
                *immediate_expedite = true;
            }
            OwnerMsg::ClassifiedFiles { files, drop } => {
                use layer_host::brush_files::{PrefixClass, WorkspaceFileKind};
                let (mut brushes, mut workspaces_in, mut others) = (Vec::new(), Vec::new(), Vec::new());
                for (file, class, gallery_kind) in files {
                    match class {
                        PrefixClass::BrushArchive => brushes.push(file),
                        PrefixClass::WorkspacePackage(kind) => workspaces_in.push((file, kind)),
                        PrefixClass::Drawing | PrefixClass::LayeredDrawing | PrefixClass::Image | PrefixClass::Other => {
                            others.push((file, class, gallery_kind));
                        }
                    }
                }
                if let Some((layer_ui::FileDropTarget::BrushLibrary { .. }, _)) = drop {
                    if brushes.is_empty() {
                        self.rt.surface_host_error(self.rt.localization.text(layer_ui::MessageId::BRUSH_LIBRARY_IMPORT_UNREADABLE).to_string());
                    } else {
                        self.rt.drop_brush_files(brushes, !workspaces_in.is_empty() || !others.is_empty());
                    }
                    *immediate_expedite = true;
                    return;
                }
                if !brushes.is_empty() {
                    self.rt.drop_brush_files(brushes, !workspaces_in.is_empty() || !others.is_empty());
                }
                for (file, kind) in workspaces_in {
                    let pkg_kind = match kind {
                        WorkspaceFileKind::WorkspaceBackup => layer_workspace::PackageKind::WorkspaceBackup,
                        WorkspaceFileKind::Toolbar => layer_workspace::PackageKind::Toolbar,
                    };
                    let payload = self.rt.services.workspace_import_payload(&file);
                    if let Some(controller) = self.rt.workspaces.as_mut() {
                        match controller.import_payload(&mut self.rt.session, payload, pkg_kind, wall_now_ms()) {
                            Ok(change) => { self.rt.apply_workspace_change(change); }
                            Err(e) => self.rt.surface_host_error(e.to_string()),
                        }
                    }
                }
                if !others.is_empty() {
                    match drop {
                        Some((target, center)) => match self.rt.drop_files(others, target, center) {
                            Ok(Some(change)) => { self.rt.publish_snapshot(change, SnapshotSource::Action); }
                            Ok(None) => {}
                            Err(error) => self.rt.surface_host_error(error),
                        },
                        None => {
                            let (pictures, drawings): (Vec<_>, Vec<_>) = others.into_iter()
                                .partition(|(_, _, kind)| self.rt.gallery.is_enabled() && *kind == layer_ui::GalleryImportFileKind::Image);
                            if !pictures.is_empty() {
                                self.rt.import_opened_pictures(pictures.into_iter().map(|(file, _, kind)| (file, Some(kind))).collect());
                            }
                            if !drawings.is_empty() {
                                self.rt.queued_opens.push_back(drawings.into_iter().map(|(file, _, _)| file).collect());
                                self.rt.drain_queued_requests();
                            }
                        }
                    }
                }
                *immediate_expedite = true;
            }
            OwnerMsg::OpenedPath(opened) => {
                let admitted = opened.admitted(self.rt.drawing_tabs.selected(), &self.rt.session);
                let OpenedPath { result, origin, file, display_name } = *opened;
                let cancelled = self.rt.requests.cancelled(&origin);
                let result = match result {
                    Ok(requests::Opened::Drawing(drawing)) => Ok(Some(*drawing)),
                    Ok(prompt) if !cancelled => {
                        match self.rt.requests.prompt(&mut self.rt.drawing_tabs, &mut self.rt.session, origin, prompt, display_name) {
                            Ok(Some(change)) => {
                                self.rt.publish_snapshot(change, SnapshotSource::Action);
                            }
                            Ok(None) => self.rt.publish_progress(),
                            Err(error) => self.rt.surface_host_error(error),
                        }
                        self.rt.drain_queued_requests();
                        *immediate_expedite = true;
                        return;
                    }
                    Ok(_) => Ok(None),
                    Err(error) => Err(error),
                };
                let mut psd_change = None;
                let result = result.and_then(|drawing| {
                    let Some(requests::OpenedDrawing { project, location, fingerprint, psd, source }) = drawing.filter(|_| !cancelled) else { return Ok([0, 0]) };
                    if !admitted {
                        return Err(layer_ui::DocumentTransportRefusal::SwitchOperation.message(&self.rt.localization).to_string());
                    }
                    let import = matches!(source, Some(layer_ui::ImportSource::Master | layer_ui::ImportSource::Photo))
                        && self.rt.gallery.is_enabled() && self.rt.requests.platform().capabilities().saves_download;
                    let (location, fingerprint) = if import { (None, None) } else { (location, fingerprint) };
                    let caller_publishes = self.rt.gallery.is_enabled() && (psd.is_some() || (origin.drawing_name().is_some() && location.is_none()) || import);
                    let size = self.rt.adopt_project(project, location.clone(), false, if caller_publishes { SwapPublish::Caller } else { SwapPublish::ShowOpened })?;
                    if let Some(psd) = psd {
                        let stem = psd.source_name.rsplit_once('.').map_or(psd.source_name.as_str(), |(stem, _)| stem);
                        self.rt.session.name_new_drawing(stem);
                        if self.rt.gallery.is_enabled() {
                            self.rt.on_pending_import_adopted_gallery(Some(psd.source_name.clone()));
                        }
                        psd_change = Some(self.rt.session.finish_psd_open(psd.source_name, psd.saved_composite));
                    } else {
                        if let Some(name) = origin.drawing_name() {
                            self.rt.session.name_new_drawing(name);
                            if location.is_none() {
                                self.rt.on_new_drawing_adopted_gallery();
                            }
                        } else {
                            if location.is_none()
                                && let Some(name) = display_name
                            {
                                let stem = layer_ui::ImportedDocument::drawing_stem(&name, &self.rt.localization);
                                self.rt.session.name_new_drawing(&stem);
                            }
                            if import {
                                self.rt.on_pending_import_adopted_gallery(None);
                            }
                        }
                        psd_change = self.rt.maybe_open_gallery_import_report(false);
                    }
                    if let (Some(location), Some(fingerprint)) = (location, fingerprint) {
                        self.rt.session.record_destination_fingerprint(&location, fingerprint)?;
                        if let Some(file) = file {
                            self.rt.requests.keep_file(self.rt.drawing_tabs.selected(), self.rt.session.engine().document().owner, &location, &file);
                        }
                    }
                    Ok(size)
                });
                match self.rt.requests.opened(&mut self.rt.drawing_tabs, &mut self.rt.session, origin, result) {
                    Ok(Some(change)) => {
                        let merged = match psd_change {
                            Some(extra) => change.merged(extra),
                            None => change,
                        };
                        self.rt.publish_snapshot(merged, SnapshotSource::Action);
                    }
                    Ok(None) => {
                        if let Some(extra) = psd_change {
                            self.rt.publish_snapshot(extra, SnapshotSource::Action);
                        } else {
                            self.rt.publish_progress();
                        }
                    }
                    Err(error) => self.rt.surface_host_error(error),
                }
                self.rt.drain_queued_requests();
                *immediate_expedite = true;
            }
            OwnerMsg::Query(reply) => self.rt.reply_query(reply),
            OwnerMsg::LocalWork(work) => work(),
            OwnerMsg::RequestClose => {
                self.rt.request_window_close();
                *immediate_expedite = true;
            }
            OwnerMsg::WindowCloseRequested => {
                self.rt.stop_pan_momentum();
                match self.rt.session.phone_layout().and_then(|_| layer_ui_app::page_dialog_dismissal(&self.rt.snapshot)) {
                    Some(dismiss) => {
                        let (seq, now_ns) = (self.rt.action_seq.get(), self.rt.now_ns());
                        self.rt.handle_dispatch_async(dismiss, seq, now_ns);
                    }
                    None => self.rt.request_window_close(),
                }
                *immediate_expedite = true;
            }
            OwnerMsg::RespondDocumentClose { id, decision, reply } => {
                let res = self.rt.respond_document_close(id, decision);
                if let Some(reply) = reply {
                    let _ = reply.send(res);
                }
                *immediate_expedite = true;
            }
            OwnerMsg::RespondWorkspaceCloseRecovery { discard } => {
                self.rt.respond_workspace_close_recovery(discard);
                *immediate_expedite = true;
            }
            OwnerMsg::CancelRequest(job) => {
                self.rt.requests.cancel(job);
            }
            OwnerMsg::Key { key, pressed, input_ns: _, divider } => {
                if pressed { self.rt.stop_pan_momentum(); }
                if self.rt.handle_key(&key, pressed, divider) { *immediate_expedite = true; }
            }
            OwnerMsg::ReleaseKeys => self.rt.apply_input(layer_ui::UiInput::ReleaseKeys),
            OwnerMsg::PenButton { held, origin } => self.rt.sync_pen_side_button(held, origin),
            OwnerMsg::StylusAction(action) => self.rt.apply_input(layer_ui::UiInput::StylusAction { action }),
            OwnerMsg::ShowDrawings => {
                self.rt.stop_pan_momentum();
                let _ = self.rt.ui_tx.send(UiMsg::App(CapyUiEvent::ShowDrawings, Delivery::BeforeRender));
            }
            OwnerMsg::Blur => self.rt.routed_blur(),
            OwnerMsg::SelectDrawingTab(tab_id) => {
                if let Err(err) = self.rt.select_drawing_tab(&tab_id) {
                    self.rt.report_tab_switch_failure(err);
                } else {
                    *immediate_expedite = true;
                }
            }
            OwnerMsg::CloseDrawingTab(tab_id) => {
                if let Err(err) = self.rt.close_drawing_tab(&tab_id) {
                    self.rt.report_tab_switch_failure(err);
                } else {
                    *immediate_expedite = true;
                }
            }
            OwnerMsg::ReorderDrawingTab { id, before_id } => {
                if self.rt.reorder_drawing_tab(&id, before_id.as_deref()) {
                    *immediate_expedite = true;
                }
            }
            OwnerMsg::DrawingTabOrderHistory { redo } => {
                let change = self.rt.session.discard_trial();
                if change.regions != 0 || change.needs_present() {
                    self.rt.publish_snapshot(change, SnapshotSource::Action);
                    *immediate_expedite = true;
                } else if self.rt.drawing_tab_order_history(redo) {
                    *immediate_expedite = true;
                }
            }
            OwnerMsg::StrokeRecording => {
                let now = self.rt.now_ns();
                let session = &self.rt.session;
                let picture = || {
                    let package = requests::PackageCapture::new(session, session.capture_artwork()?)?;
                    Ok(move || async move { package.encode(&AtomicBool::new(false)).await.map(|(bytes, _)| bytes) })
                };
                let result = self.rt.recording.click(session.engine().recording.clone(), picture, now, &self.rt.localization);
                self.rt.publish_recording(result);
            }
            OwnerMsg::StrokeRecordingStaged(staged) => {
                let result = self.rt.recording.staged(staged, &self.rt.localization);
                self.rt.publish_recording(result);
            }
            OwnerMsg::StrokeRecordingDelivered(result) => {
                let result = self.rt.recording.delivered(result);
                self.rt.publish_recording(result);
            }
            OwnerMsg::Platform(PlatformEvent::Lifecycle(state)) => self.rt.lifecycle(state),
            OwnerMsg::Platform(PlatformEvent::MemoryPressure(MemoryPressure::Critical)) => {
                self.rt.memory_budget.note_pressure();
                self.rt.release_hidden_gallery_thumbs();
            }
            OwnerMsg::Platform(PlatformEvent::MemoryPressure(MemoryPressure::Moderate)) => {}
            OwnerMsg::RestartCanvas => {
                self.rt.canvas_respawned = false;
                if let Err(err) = self.rt.restart_canvas() {
                    self.rt.surface_host_error(err);
                }
                *immediate_expedite = true;
            }
            #[cfg(any(test, feature = "test-support"))]
            OwnerMsg::InjectStallMs(ms) => {
                if ms > 0 {
                    std::thread::sleep(Duration::from_millis(ms));
                }
            }
            #[cfg(any(test, feature = "bench"))]
            OwnerMsg::OpenProject(project, reply) => {
                let _ = reply.send(self.rt.adopt_project(*project, None, false, SwapPublish::ShowOpened));
                *immediate_expedite = true;
            }
            OwnerMsg::Contact { .. } | OwnerMsg::PenSurfaceContact { .. } | OwnerMsg::Touch(_) | OwnerMsg::Shutdown => {}
        }
    }

    fn render_if_due(&mut self, now_ns: u64, period_ns: u64, demand: Demand) -> Option<Rendered> {
        self.ui_deadline_ns = wait_deadline(demand);
        if !self.rt.logical_viewport().into_iter().all(|n| n > 1.) {
            self.pace = Pace::Idle;
            self.ui_deadline_ns = None;
            return None;
        }
        let epoch = self.rt.session.engine().backend().clock.grid_epoch();
        let pace_ctx = self.rt.pace_context(now_ns, period_ns, self.rt.navigating(now_ns, period_ns));
        let urgent = self.urgency.urgent(self.rt.session.held_input_waits());
        let scheduled = self.pace.admit_for(self.rt.host_frame(), &self.rt.session.engine().backend().clock, demand, pace_ctx, urgent, self.rt.waiting_for_worker)?;
        let outcome = self.rt.render_frame(now_ns, scheduled).unwrap_or_else(|err| {
            ctk_runtime::platform::report_error(format_args!("capy-owner render_frame error: {err}"));
            FrameOutcome::Skipped
        });
        self.rt.pump_live_edit_dabs();
        self.rt.maybe_emit_launch_probe();
        self.rt.maybe_complete_document_frame();
        self.rt.sync_open_flight_release(true);
        self.rt.publish_glass_prepared();
        let aim = match outcome {
            FrameOutcome::Sent(aim) | FrameOutcome::Drawn(aim) => aim,
            FrameOutcome::Blocked { engine_ran } => {
                self.down_expedited |= engine_ran && self.urgency.down;
                if !self.rt.waiting_for_worker {
                    self.rt.signals.waker.wake();
                }
                return None;
            }
            FrameOutcome::Skipped => {
                self.pace = Pace::Idle;
                self.ui_deadline_ns = None;
                return None;
            }
        };
        let session = &self.rt.session;
        self.urgency.drawn(session.engine().awaits_contact() || session.holding_input());
        self.down_expedited = false;
        Some(Rendered { start_ns: scheduled.map_or(now_ns, |scheduled| scheduled.start_ns), aim, onset: scheduled.is_none(), epoch })
    }

    fn wake_ns(&self, now_ns: u64) -> Option<u64> {
        let clock = &self.rt.session.engine().backend().clock;
        let parked = self.rt.waiting_for_worker || clock.awaiting_update();
        let expiry = parked.then(|| clock.presentations_expire_at()).flatten();
        let ui = self.ui_deadline_ns.filter(|&deadline_ns| deadline_ns > now_ns || !parked && !self.pace.paced());
        let motion_end = self.rt.last_camera_moving.then(|| self.rt.navigation_input_ns.saturating_add(2 * self.period_ns()));
        self.pace.timer(clock, parked).into_iter().chain(ui).chain(expiry).chain(motion_end).min()
    }

    fn arm_after_frame(&mut self, rendered: Rendered) {
        let after = self.rt.now_ns();
        let post_period = self.period_ns();
        let post_navigating = self.rt.navigating(after, post_period);
        if !post_navigating {
            self.rt.navigation_input_ns = 0;
        }
        let post_demand = self.rt.loop_demand(post_navigating, after);
        self.ui_deadline_ns = wait_deadline(post_demand);
        let post_ctx = self.rt.pace_context(after, post_period, post_navigating);
        if self.pace.settle_for(self.rt.host_frame(), &self.rt.session.engine().backend().clock, post_demand, post_ctx, rendered) {
            self.rt.signals.waker.wake();
        }
    }

    fn drain_post_render_batch(&mut self, inbox: &mut Inbox<OwnerMsg>) {
        if inbox.has_carried() {
            inbox.wake();
            return;
        }
        let mut post_batch = Vec::new();
        while let Some(msg) = inbox.try_recv() {
            if !matches!(msg.route(), Route::Queued) {
                inbox.carry(msg);
                break;
            }
            match msg {
                OwnerMsg::DispatchAsync { .. }
                | OwnerMsg::DispatchProofAsync { .. }
                | OwnerMsg::Query(_)
                | OwnerMsg::LocalWork(_) => post_batch.push(msg),
                other => {
                    inbox.carry(other);
                    break;
                }
            }
        }
        for msg in coalesce(post_batch) {
            match msg {
                OwnerMsg::DispatchAsync { action, seq, accepted_ns } => {
                    self.rt.handle_dispatch_async(action, seq, accepted_ns);
                }
                OwnerMsg::DispatchProofAsync { action, seq, accepted_ns } => {
                    self.rt.handle_dispatch_proof_async(action, seq, accepted_ns);
                }
                OwnerMsg::Query(reply) => self.rt.reply_query(reply),
                OwnerMsg::LocalWork(work) => work(),
                _ => {}
            }
        }
        self.rt.flush_batch_snapshot();
        self.rt.pump_live_edit_dabs();
        if inbox.has_carried() {
            inbox.wake();
        }
    }
}

trait TurnHandler {
    fn input(&mut self, msg: OwnerMsg, next: Option<&OwnerMsg>);
    fn input_frame(&mut self, complete_until_ns: Option<u64>);
    fn other(&mut self, msg: OwnerMsg);
}

fn run_turn(handler: &mut impl TurnHandler, batch: Batch<OwnerMsg>, signals: &OwnerSignals) {
    for msg in batch.before_input {
        handler.other(msg);
    }
    let mut input = batch.input.into_iter().peekable();
    while let Some(msg) = input.next() {
        handler.input(msg, input.peek());
    }
    handler.input_frame(batch.complete_until_ns);
    for msg in batch.queued.into_iter().chain(signals.take()) {
        handler.other(msg);
    }
}

struct OwnerTurn<'a> {
    state: &'a mut OwnerLoopState,
    was_active_stroke: bool,
    immediate_expedite: bool,
    pen_down_arrived: bool,
}

impl TurnHandler for OwnerTurn<'_> {
    fn input(&mut self, msg: OwnerMsg, next: Option<&OwnerMsg>) {
        match msg {
            OwnerMsg::Contact { batch, info } => self.state.handle_contact(batch, &info, &mut self.pen_down_arrived, &mut self.immediate_expedite),
            OwnerMsg::PenSurfaceContact { batch, info } => {
                if batch.samples().iter().any(|s| s.phase == PenPhase::Down) {
                    self.state.rt.stop_pan_momentum();
                }
                pen_surface_contact(&mut self.state.rt.session, &mut self.state.rt.pen_sequence, &batch, &info);
            }
            OwnerMsg::Touch(contacts) => {
                for contact in contacts {
                    if !self.state.rt.workspace_admits(&contact.phase) { continue; }
                    if contact.phase == ContactPhase::Down {
                        self.state.rt.stop_pan_momentum();
                        self.state.rt.focus_canvas_if_needed();
                    }
                    self.state.rt.handle_touch(contact);
                }
            }
            OwnerMsg::StopScroll => self.state.rt.stop_pan_momentum(),
            OwnerMsg::PointerHover(_) if matches!(next, Some(OwnerMsg::PointerHover(_))) => {}
            msg => self.state.handle_other_msg(msg, &mut self.immediate_expedite),
        }
    }

    fn input_frame(&mut self, complete_until_ns: Option<u64>) {
        if let Some(until_ns) = complete_until_ns {
            self.state.rt.session.input_complete_until(until_ns);
        }
        if !self.state.rt.stroke_pacing() || self.state.rt.host_frame().is_some() {
            return;
        }
        self.state.urgency.expedite |= std::mem::take(&mut self.immediate_expedite);
        self.state.urgency.down |= std::mem::take(&mut self.pen_down_arrived) && !self.was_active_stroke;
        let (now_ns, period_ns) = (self.state.now_ns(), self.state.period_ns());
        let demand = self.state.demand(now_ns, period_ns);
        if let Some(started) = self.state.render_if_due(now_ns, period_ns, demand) {
            self.state.arm_after_frame(started);
        }
    }

    fn other(&mut self, msg: OwnerMsg) {
        self.state.handle_other_msg(msg, &mut self.immediate_expedite);
    }
}

impl ModelApp for OwnerLoopState {
    type Msg = OwnerMsg;

    fn handle(&mut self, batch: Batch<OwnerMsg>, _: &mut Inbox<OwnerMsg>) -> ControlFlow<()> {
        let was_active_stroke = self.rt.session.engine().has_active_stroke();
        let signals = self.rt.signals.clone();
        let mut turn = OwnerTurn { state: self, was_active_stroke, immediate_expedite: false, pen_down_arrived: false };
        run_turn(&mut turn, batch, &signals);
        let OwnerTurn { immediate_expedite, pen_down_arrived, .. } = turn;
        self.urgency.expedite |= immediate_expedite;
        self.urgency.down |= pen_down_arrived && !was_active_stroke;
        ControlFlow::Continue(())
    }

    fn after_messages(&mut self) {
        self.rt.flush_batch_snapshot();
        self.rt.pump_live_edit_dabs();
        self.rt.publish_language();
        self.rt.receive_canvas_replies();
        if self.rt.session.renderer_mut().hdr_display != self.rt.session.state().hdr_display_available
            || self.rt.sync_acked_seq() != self.rt.snapshot.acked_action_seq
        {
            let change = UiChange { revision: self.rt.session.state().revision, ..Default::default() };
            self.rt.publish_snapshot(change, SnapshotSource::Action);
        }
        self.rt.maybe_emit_launch_probe();
        self.rt.maybe_complete_document_frame();
        self.rt.sync_open_flight_release(true);
        self.rt.publish_glass_prepared();
        self.rt.sync_canvas_cursor();
        self.rt.sync_status_activity();
        self.rt.poll_brush_swatches();
        if let Some(upload) = self.rt.waveform.poll(!self.rt.session.engine().has_active_stroke(), &self.rt.pixel_work) {
            let _ = self.rt.comp_tx.send(upload);
        }
        self.rt.poll_layer_thumbnails();
        let pump_now = self.rt.now_ns();
        self.rt.pump_deferred_thumbnails(pump_now);
        self.rt.flush_deferred_ui_snapshot(false);
        if self.rt.session.renderer_mut().grant_ready_chrome().unwrap_or(false) {
            self.rt.needs_present = true;
            self.urgency.expedite = true;
        }
        self.rt.publish_launch_progress();
        self.rt.note_gallery_session_state();
    }

    fn now_ns(&self) -> u64 {
        self.rt.now_ns()
    }

    fn period_ns(&self) -> u64 {
        self.rt.pace_period_ns()
    }

    fn demand(&mut self, now_ns: u64, period_ns: u64) -> Demand {
        self.rt.receive_canvas_replies();
        self.rt.session.pause_effects(self.rt.backgrounded || self.rt.snapshot.progress.is_some());
        if self.rt.pan_momentum.poll_release(now_ns) { self.rt.navigation_input_ns = now_ns; }
        let expedite = self.urgency.down && !self.down_expedited;
        if self.rt.waiting_for_worker && self.rt.worker_admits(now_ns, expedite) {
            self.rt.waiting_for_worker = false;
            self.rt.needs_present = true;
        }
        let navigating = self.rt.navigating(now_ns, period_ns);
        self.rt.last_camera_moving = navigating;
        self.rt.loop_demand(navigating, now_ns)
    }

    fn render(&mut self, now_ns: u64, period_ns: u64, demand: Demand, inbox: &mut Inbox<OwnerMsg>) {
        if let Some(started) = self.render_if_due(now_ns, period_ns, demand) {
            self.drain_post_render_batch(inbox);
            self.arm_after_frame(started);
        }
    }

    fn next_wake(&mut self, period_ns: u64) -> NextWake {
        if self.rt.workspaces.as_ref().and_then(WorkspaceController::next_tick_ms).is_some_and(|due| due <= wall_now_ms())
            && self.last_workspace_tick.elapsed() >= WORKSPACE_TICK_SPACING
        {
            let _ = self.rt.tick_workspaces();
            self.last_workspace_tick = web_time::Instant::now();
        }
        if self.rt.close_state == WindowCloseState::AwaitingSessionCapture {
            self.rt.advance_window_close();
        }
        self.rt.brush_preview.poll(&mut self.rt.session, &mut self.rt.brush_textures);
        self.rt.brush_pad.poll(&mut self.rt.session, &mut self.rt.brush_textures);
        self.rt.poll_brush_swatches();
        if let Some(change) = self.rt.session.queued_request_change() { self.rt.publish_snapshot(change, SnapshotSource::Change); }
        self.rt.poll_layer_thumbnails();
        let now_wait = self.rt.now_ns();
        self.rt.pump_deferred_thumbnails(now_wait);
        self.rt.flush_deferred_ui_snapshot(false);
        self.rt.sync_status_activity();
        self.rt.filter_previews.poll(&self.rt.session, now_wait);
        if self.rt.requests.adopting_color() { self.rt.poll_color_adoption(); }
        let mut next = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: now_wait,
            period_ns,
            timer_armed: self.wake_ns(now_wait).is_some(),
            next_deadline_ns: self.wake_ns(now_wait).unwrap_or(0),
            workspace_due_ns: self.workspace_due_ns(now_wait),
            deferred_ui_snapshot: self.rt.deferred_ui_snapshot,
            active_stroke: self.rt.session.engine().has_active_stroke(),
            active_effect_gesture: self.rt.active_effect_gesture,
            last_continuous_edit_ns: self.rt.last_continuous_edit_ns,
            last_ui_notify_slot: self.rt.last_ui_notify_slot,
            current_slot: self.rt.session.engine().backend().clock.presentation(now_wait),
            has_deferred_thumbnails: !self.rt.thumbnails.deferred.is_empty(),
            thumbnail_queue_full: self.rt.thumbnails.full(),
            has_pending_document_edits: self.rt.session.engine().has_pending_document_edits(),
            last_thumbnail_submit_ns: self.rt.thumbnails.last_submit_ns,
            awaiting_launch_probe: self.rt.configured_geometry
                && !self.rt.launch_probe_emitted
                && self.rt.services.wants_launch_probe(),
        });
        if self.rt.session.engine().backend().telemetry_enabled() && self.rt.awaiting_document_frame.is_none()
        {
            if let Some(sample) = poll_renderer_stats(&self.rt.session, &mut self.rt.snapshot, now_wait, &mut self.next_stats_sample_ns) {
                let _ = self.rt.ui_tx.send(UiMsg::App(CapyUiEvent::RendererStats(sample), Delivery::BeforeRender));
            }
            next.at(self.next_stats_sample_ns);
        }
        if let Some(deadline) = self.rt.recording.deadline() {
            if now_wait >= deadline || self.rt.recording.stopped() {
                let result = self.rt.recording.check_limit(now_wait, &self.rt.localization);
                self.rt.publish_recording(result);
                if let Some(remaining) = self.rt.recording.deadline() { next.at(remaining); }
            } else {
                next.at(deadline);
            }
        }
        if let Some(deadline) = self.rt.filter_previews.deadline() { next.at(deadline); }
        #[cfg(any(test, feature = "bench"))]
        if let Some(poll) = self.rt.reply_bench_drain(now_wait) { next.at(poll); }
        if let Some(deadline) = self.rt.forward_navigator(now_wait) { next.at(deadline); }
        self.rt.sync_unsaved_work();
        if let Some(due) = self.rt.recovery.as_ref().and_then(|recovery| recovery.checkpoint_due()) {
            let remaining = due.saturating_duration_since(web_time::Instant::now());
            if remaining.is_zero() { self.rt.checkpoint_recovery(); } else { next.at(now_wait.saturating_add(remaining.as_nanos().min(u128::from(u64::MAX)) as u64)); }
        }
        if let Some(deadline) = self.rt.status.poll(now_wait) { next.at(deadline); }
        if !self.rt.session.state().workspace.layout.bubbles.bubbles.is_empty() && self.rt.session.bubbles_moving() {
            let before = self.rt.session.bubble_placements();
            let still_moving = self.rt.session.step_bubbles(now_wait);
            if self.rt.session.bubble_placements() != before {
                let change = UiChange {
                    revision: self.rt.session.state().revision,
                    regions: layer_ui::regions::BUBBLES,
                    ..Default::default()
                };
                self.rt.publish_snapshot(change, SnapshotSource::Action);
            }
            if still_moving {
                next.at(now_wait.saturating_add(period_ns));
            }
        }
        if let Some(deadline) = self.rt.poll_gallery(now_wait) { next.at(deadline); }
        next
    }

    fn shutdown(&mut self, inbox: &mut Inbox<OwnerMsg>) -> Closing {
        let now_ns = self.rt.now_ns();
        let deadline_ns = *self.closing_until.get_or_insert_with(|| {
            if let Some(ws) = self.rt.workspaces.as_mut() {
                ws.stop();
            }
            self.rt.gallery.retire_lanes();
            self.rt.requests.retire_lanes();
            now_ns.saturating_add(CANVAS_RETIREMENT_LIMIT_NS)
        });
        for msg in self.rt.signals.take().into_iter().chain(std::iter::from_fn(|| inbox.next_pending())) {
            if let OwnerMsg::LocalWork(work) = msg {
                work();
            }
        }
        if !self.rt.session.renderer_mut().stop().is_complete() && now_ns < deadline_ns {
            return ControlFlow::Continue(Some(deadline_ns));
        }
        if !(self.rt.gallery.lanes_drained() && self.rt.requests.lanes_drained()) {
            return ControlFlow::Continue(None);
        }
        if let Some(trace) = self.rt.recorder.as_ref().filter(|_| self.rt.services.wants_launch_probe()) {
            self.rt.services.on_latency_trace(trace);
        }
        ControlFlow::Break(())
    }
}

fn adopt_workspace_preset<R: CanvasRenderer>(
    session: &mut UiSession<R>,
    platform: layer_ui::Platform,
    preset: WorkspacePreset,
) -> Result<UiChange, String> {
    let layout = preset.layout(platform);
    let capture = layer_ui::WorkspaceCapture::from_template(&layout)?;
    let prepared = layer_ui::PreparedWorkspace::new(capture).map_err(|e| format!("{e:?}"))?;
    let mut change = session.adopt_workspace(prepared)?;
    change.regions |= session.finish_workspace_startup().regions;
    Ok(change)
}

fn finish_startup_without_workspaces<R: CanvasRenderer>(
    session: &mut UiSession<R>,
    platform: layer_ui::Platform,
) -> Result<UiChange, String> {
    adopt_workspace_preset(session, platform, WorkspacePreset::initial(platform, false))
}

#[allow(clippy::too_many_arguments)]
fn thumbnail_pump_ready(
    has_deferred: bool,
    has_pending_edits: bool,
    active_stroke: bool,
    in_continuous_edit: bool,
    queue_full: bool,
    last_thumbnail_submit_ns: u64,
    now_ns: u64,
    period_ns: u64,
) -> bool {
    if !has_deferred
        || has_pending_edits
        || active_stroke
        || in_continuous_edit
        || queue_full
    {
        return false;
    }
    let period = period_ns.max(1_000_000);
    last_thumbnail_submit_ns == 0 || now_ns.saturating_sub(last_thumbnail_submit_ns) >= period
}

fn poll_renderer_stats<R: CanvasRenderer>(session: &UiSession<R>, snapshot: &mut UiSnapshot, now: u64,
    next: &mut u64) -> Option<layer_ui::snapshot::RendererStatsUpdate> {
    if now < *next { return None; }
    *next = now.saturating_add(200_000_000);
    snapshot.refresh_renderer_stats(session).then(|| snapshot.renderer_stats_update())
}

struct OwnerWaitInput {
    now_ns: u64,
    period_ns: u64,
    timer_armed: bool,
    next_deadline_ns: u64,
    workspace_due_ns: Option<u64>,
    deferred_ui_snapshot: bool,
    active_stroke: bool,
    active_effect_gesture: bool,
    last_continuous_edit_ns: u64,
    last_ui_notify_slot: u64,
    current_slot: u64,
    has_deferred_thumbnails: bool,
    thumbnail_queue_full: bool,
    has_pending_document_edits: bool,
    last_thumbnail_submit_ns: u64,
    awaiting_launch_probe: bool,
}

fn compute_owner_wait_deadline(input: &OwnerWaitInput) -> NextWake {
    let period = input.period_ns.max(1_000_000);
    let mut next = NextWake::after(input.now_ns);
    if input.timer_armed {
        next.at(input.next_deadline_ns);
    }
    if let Some(due) = input.workspace_due_ns {
        next.at(due);
    }
    if input.awaiting_launch_probe {
        next.at(input.now_ns.saturating_add(period));
    }
    if input.deferred_ui_snapshot && !input.active_stroke {
        if input.last_ui_notify_slot > input.now_ns && input.current_slot == input.last_ui_notify_slot
        {
            next.at(input.last_ui_notify_slot);
        } else {
            next.at(input.now_ns.saturating_add(period));
        }
    }
    if input.has_deferred_thumbnails
        && !input.active_stroke
        && !input.active_effect_gesture
        && !input.has_pending_document_edits
        && !input.thumbnail_queue_full
    {
        let edit_settle = input
            .last_continuous_edit_ns
            .saturating_add(period * 2 + 500_000);
        if input.last_continuous_edit_ns != 0 && edit_settle > input.now_ns {
            next.at(edit_settle);
        } else {
            let thumb_due = input.last_thumbnail_submit_ns.saturating_add(period);
            if input.last_thumbnail_submit_ns != 0 && thumb_due > input.now_ns {
                next.at(thumb_due);
            } else {
                next.at(input.now_ns.saturating_add(period));
            }
        }
    }
    next
}

pub fn logical_work_area(camera_work_area: [f32; 4], scale: f64) -> [f64; 4] {
    let s = scale.max(1e-3);
    [
        camera_work_area[0] as f64 / s,
        camera_work_area[1] as f64 / s,
        camera_work_area[2] as f64 / s,
        camera_work_area[3] as f64 / s,
    ]
}

fn post_frame_needs_present(
    changed: &UiChange,
    session_demand: layer_render::FrameDemand,
    launch_wake: bool,
) -> bool {
    launch_wake
        || (changed.needs_present()
            && !matches!(
                session_demand,
                layer_render::FrameDemand::Animate | layer_render::FrameDemand::Work
            ))
}

fn model_demand(demand: layer_render::FrameDemand, deadline_ns: impl FnOnce(web_time::Instant) -> u64) -> Demand {
    match demand {
        layer_render::FrameDemand::Animate => Demand::Animate,
        layer_render::FrameDemand::Work => Demand::Work,
        layer_render::FrameDemand::WaitUntil(deadline) => Demand::WaitUntil(deadline_ns(deadline)),
        layer_render::FrameDemand::Wait => Demand::Wait,
    }
}

fn wait_deadline(demand: Demand) -> Option<u64> {
    match demand {
        Demand::WaitUntil(deadline_ns) => Some(deadline_ns),
        _ => None,
    }
}

fn owner_frame_demand(
    navigating: bool,
    has_fresh_input: bool,
    base: Demand,
) -> Demand {
    if navigating && has_fresh_input {
        Demand::Work
    } else if base == Demand::Work && !has_fresh_input {
        Demand::Animate
    } else {
        base
    }
}

#[derive(Clone, Copy)]
struct PaceContext {
    now_ns: u64,
    period_ns: u64,
    navigating: bool,
    stroke_pacing: bool,
    fresh_input: bool,
}

impl PaceContext {
    fn view_only(&self) -> bool {
        self.navigating && !self.stroke_pacing && !self.fresh_input
    }
}

#[derive(Clone, Copy, Debug)]
struct Rendered {
    start_ns: u64,
    aim: FrameAim,
    onset: bool,
    epoch: u64,
}

#[derive(Clone, Copy, Debug)]
enum FrameOutcome {
    Sent(FrameAim),
    Drawn(FrameAim),
    Blocked { engine_ran: bool },
    Skipped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Urgency {
    down: bool,
    expedite: bool,
}

impl Urgency {
    fn urgent(self, held: bool) -> bool {
        self.expedite || self.down && !held
    }

    fn drawn(&mut self, contact_waiting: bool) {
        self.expedite = false;
        self.down &= contact_waiting;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Onset {
    frame_id: u64,
    latch_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    refresh_ns: u64,
    epoch: u64,
    period_ns: u64,
    lead: Option<Lead>,
    onset: Option<Onset>,
    view: bool,
}

impl Plan {
    fn projected(self, clock: &FrameClock) -> Plan {
        let refresh_ns = if self.lead.is_some() { clock.nearest_refresh(self.refresh_ns) } else { self.refresh_ns };
        Plan { refresh_ns, ..self }
    }

    fn start(&self) -> u64 {
        self.refresh_ns.saturating_sub(self.lead.map_or(0, |lead| lead.ns))
    }
}

fn demand_due(demand: Demand, now_ns: u64) -> bool {
    match demand {
        Demand::Animate | Demand::Work => true,
        Demand::WaitUntil(deadline_ns) => now_ns >= deadline_ns,
        Demand::Wait => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct BrowserPace {
    last_serial: Option<u64>,
    next_ns: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Pace {
    #[default]
    Idle,
    Active(Plan),
    Gap(Plan),
    Browser(BrowserPace),
}

impl Pace {
    fn paced(&self) -> bool {
        matches!(self, Pace::Active(_) | Pace::Browser(BrowserPace { next_ns: Some(_), .. }))
    }

    fn timer(&self, clock: &FrameClock, parked: bool) -> Option<u64> {
        match self {
            Pace::Active(plan) if !parked => Some(plan.projected(clock).start()),
            Pace::Browser(browser) if !parked => browser.next_ns,
            _ => None,
        }
    }

    fn admit_for(&mut self, host_frame: Option<HostFrame>, clock: &FrameClock, demand: Demand, ctx: PaceContext, urgent: bool, parked: bool) -> Option<Option<Scheduled>> {
        let Some(frame) = host_frame else {
            return self.admit(clock, demand, ctx, urgent, parked);
        };
        let mut browser = match *self {
            Pace::Browser(browser) => browser,
            _ => BrowserPace { last_serial: None, next_ns: None },
        };
        if !demand_due(demand, ctx.now_ns) {
            if !parked {
                browser.next_ns = None;
                *self = Pace::Browser(browser);
            }
            return None;
        }
        if parked {
            return None;
        }
        if !frame.active || browser.last_serial == Some(frame.serial) {
            let keep = (!frame.visible).then(|| browser.next_ns.filter(|&due| due > ctx.now_ns)).flatten();
            browser.next_ns = Some(keep.unwrap_or_else(|| frame.next_wake_ns(ctx.now_ns)));
            *self = Pace::Browser(browser);
            return None;
        }
        *self = Pace::Browser(browser);
        if !frame.visible && !urgent && browser.next_ns.is_some_and(|due| ctx.now_ns < due) {
            return None;
        }
        Some(None)
    }

    fn settle_for(&mut self, host_frame: Option<HostFrame>, clock: &FrameClock, demand: Demand, ctx: PaceContext, rendered: Rendered) -> bool {
        let Some(frame) = host_frame else {
            return self.settle(clock, demand, ctx, rendered);
        };
        let next_ns = demand_due(demand, ctx.now_ns).then(|| frame.next_wake_ns(ctx.now_ns));
        *self = Pace::Browser(BrowserPace { last_serial: Some(frame.serial), next_ns });
        false
    }

    fn admit(&mut self, clock: &FrameClock, demand: Demand, ctx: PaceContext, urgent: bool, parked: bool) -> Option<Option<Scheduled>> {
        let now = ctx.now_ns;
        let visual = demand_due(demand, now);
        if let Pace::Active(plan) | Pace::Gap(plan) = *self
            && (plan.epoch != clock.grid_epoch() || !same_refresh(plan.period_ns, clock.period()))
        {
            *self = Pace::Idle;
        }
        if let Pace::Active(plan) | Pace::Gap(plan) = self {
            *plan = plan.projected(clock);
        }
        if !visual {
            if let Pace::Active(plan) = *self && !parked {
                *self = Pace::Gap(plan);
            }
            return None;
        }
        let resumed = matches!(*self, Pace::Gap(plan) if plan.view && ctx.view_only() && (plan.start()..plan.start() + ctx.period_ns).contains(&now));
        if resumed && let Pace::Gap(plan) = *self {
            *self = Pace::Active(plan);
        }
        if parked {
            return None;
        }
        if let Pace::Active(plan) | Pace::Gap(plan) = self
            && now >= plan.start()
            && let Some(onset) = plan.onset.take()
            && !clock.ready_for(onset.frame_id).is_some_and(|ready_ns| ready_ns + plan.period_ns + onset.latch_ns <= plan.refresh_ns)
        {
            plan.refresh_ns += plan.period_ns;
        }
        if urgent || (clock.immediate() && demand == Demand::Work) {
            return Some(None);
        }
        let on_arrival = match clock.input_frame(ctx.fresh_input) {
            Some(false) => return None,
            due => due.is_some(),
        };
        match *self {
            Pace::Idle | Pace::Browser(_) => Some(None),
            Pace::Gap(plan) if now >= plan.start() => Some(None),
            Pace::Gap(plan) => {
                *self = Pace::Active(plan);
                None
            }
            Pace::Active(plan) if now < plan.start() => on_arrival.then_some(None),
            Pace::Active(plan) => {
                let late = (now - plan.start()) / ctx.period_ns * ctx.period_ns;
                Some(plan.lead.map(|lead| Scheduled { start_ns: if resumed { now } else { plan.start() + late }, lead, refresh_ns: plan.refresh_ns + late }))
            }
        }
    }

    fn settle(&mut self, clock: &FrameClock, demand: Demand, ctx: PaceContext, rendered: Rendered) -> bool {
        let gap = !demand_due(demand, ctx.now_ns);
        if rendered.epoch != clock.grid_epoch() || clock.immediate() && (demand == Demand::Work || gap) {
            *self = Pace::Idle;
            return !gap;
        }
        let stroke = !ctx.navigating && ctx.stroke_pacing;
        let lead = (!clock.immediate()).then(|| Lead { stroke, ns: clock.lead(ctx.period_ns, stroke) });
        let refresh_ns = next_refresh(clock, rendered.start_ns, rendered.aim, lead);
        let latch = clock.latch();
        let aim = rendered.aim;
        let onset = (rendered.onset && latch > 0 && aim.period_ns != 0 && same_refresh(aim.period_ns, ctx.period_ns)
            && aim.target_ns.saturating_sub(aim.period_ns + latch) > rendered.start_ns)
            .then_some(Onset { frame_id: aim.id, latch_ns: latch });
        let plan = Plan {
            refresh_ns: if onset.is_some() { refresh_ns - aim.period_ns } else { refresh_ns },
            epoch: rendered.epoch,
            period_ns: ctx.period_ns,
            lead,
            onset,
            view: ctx.view_only(),
        };
        *self = if gap { Pace::Gap(plan) } else { Pace::Active(plan) };
        false
    }
}

fn pen_surface_contact<R: CanvasRenderer>(session: &mut UiSession<R>, sequence: &mut u64, batch: &content_input::ContentBatch, info: &layer_ui::PenDeviceInfo) {
    session.register_pen_device(info);
    let view_revision = session.state().camera.revision;
    for sample in batch.samples() {
        *sequence += 1;
        session.calibration_input(PenEvent { view_revision, ..PenEvent::from_sample(batch, sample, *sequence) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_canvas_host::clock::FRAME_NS;
    use layer_canvas_host::pacing::FrameFeedback;
    use layer_ui::UiLanguage;
    use std::time::Instant;
    use super::requests::{Opened, read_open};
    use ctk_runtime::services::FileHandle;
    use layer_ui::Platform;

    #[test]
    fn a_bench_drain_waits_for_gpu_done_times_until_its_deadline() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        let recorder = owner.runtime().recorder.clone().expect("bench builds record presents");
        let drain = |owner: &mut super::fixture::OwnerFixture, done: bool| {
            owner.send(OwnerMsg::BenchArm { run: 3, repeat: 2, capacity: 64, detail: false, profile: false });
            owner.turn();
            let id = recorder.begin((0, 0), Default::default()).unwrap().id;
            recorder.handed(id, true, 1);
            let (reply, replied) = mpsc::channel();
            owner.send(OwnerMsg::BenchDrain(reply));
            for _ in 0..3 { owner.turn(); }
            assert!(replied.try_recv().is_err(), "a present without its done time holds the drain");
            if done { recorder.done(id, 2); }
            let drained = (0..400).find_map(|_| { owner.turn(); replied.try_recv().ok() }).expect("the drain replies by its deadline");
            assert!(drained.frames_csv.lines().any(|row| row.starts_with(&format!("3,2,{id},0,presented,"))), "{}", drained.frames_csv);
            drained.complete
        };
        assert!(drain(&mut owner, true), "the drain replies once every present has its done time");
        assert!(!drain(&mut owner, false), "the deadline replies with what was recorded");
        assert!(recorder.begin((0, 0), Default::default()).is_none(), "a drained recorder waits for the next arm");
    }

    #[test]
    fn test_3_core_document_commands_schedule_one_owner_turn_apply_undo_and_redo_and_settle() {
        use layer_ui::CommandId;
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        let layers = |owner: &super::fixture::OwnerFixture| owner.session().state().layers.len();
        let initial = layers(&owner);
        for (command, expected) in [(CommandId::AddLayer, initial + 1), (CommandId::AddLayer, initial + 2), (CommandId::Undo, initial + 1),
            (CommandId::Undo, initial), (CommandId::Redo, initial + 1)] {
            owner.dispatch(UiAction::Invoke { command });
            owner.deliver();
            assert_eq!(owner.frame_demand(), Demand::Work, "{command:?} is pending work, so the owner wants a turn");
            owner.settle(64);
            assert_eq!(owner.frame_demand(), Demand::Wait, "{command:?} applied, so the owner wants no further turn");
            assert_eq!(layers(&owner), expected, "{command:?}");
            assert_eq!(owner.host_error(), None, "{command:?}");
        }
    }

    #[test]
    fn wf4_a_canvas_worker_that_exits_respawns_once_on_the_same_drawing_and_a_failing_replacement_stays_stopped_and_shown() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        assert!(!owner.canvas_stopped());
        let drawing = owner.session().engine().document().owner;
        let before = owner_spawns(&owner);
        owner.worker.fail("effect shader: Not enough memory to submit the raster edit");
        owner.turn();
        owner.turn();
        let stopped = Localizer::shared(UiLanguage::English).text(layer_ui::MessageId::COMMON_CANVAS_STOPPED).to_string();
        assert_eq!(owner.notice(), Some(stopped.clone()), "the painter sees that the canvas stopped");
        assert_eq!(owner_spawns(&owner), before + 1, "the owner respawns the canvas once");
        assert_eq!(owner.session().engine().document().owner, drawing, "the replacement shows the same drawing");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !owner.canvas_stopped() {
            assert!(std::time::Instant::now() < deadline, "the detached fixture's replacement fails");
            owner.turn();
            std::thread::yield_now();
        }
        owner.settle(64);
        assert_eq!(owner_spawns(&owner), before + 1, "a failing replacement is not respawned again");
        assert!(owner.canvas_stopped());
        assert_eq!(owner.host_error(), Some(stopped.clone()), "the stopped state stays visible with Restart canvas");
        assert_eq!(owner.notice(), Some(stopped), "the painter is told again");
    }

    fn on_browser_thread(scenario: impl FnOnce() + Send + 'static) {
        let (done, finished) = std::sync::mpsc::channel();
        let browser = std::thread::spawn(move || { scenario(); let _ = done.send(()); });
        match finished.recv_timeout(std::time::Duration::from_secs(60)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("a browser turn waited on work only a later turn can do"),
            _ => if let Err(panic) = browser.join() { std::panic::resume_unwind(panic) },
        }
    }

    #[test]
    fn t4_a_first_export_waits_for_the_canvas_context_while_a_heartbeat_and_input_run_on_the_browser_thread() {
        on_browser_thread(|| {
            let mut owner = super::fixture::OwnerFixture::browser([1200, 800]);
            owner.turn();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            owner.worker.show_drawing();
            owner.settle(64);
            owner.worker.hold_contexts();
            owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ExportDocument });
            owner.turn();
            assert!(owner.host_requests_busy() && owner.browser_tasks() == 1, "the export waits for the canvas context as a task");
            let beat = Arc::new(AtomicBool::new(false));
            let heard = beat.clone();
            owner.signal(Box::new(move || heard.store(true, Ordering::Release)));
            let handled = owner.action_seq();
            owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
            owner.turn();
            assert!(beat.load(Ordering::Acquire), "a heartbeat runs while the export waits");
            assert!(owner.action_seq() > handled, "input runs while the export waits");
            assert!(owner.session().export_dialog().is_none());
            assert_eq!(owner.worker.release_contexts(layer_core::EvaluationContext::default()), 1);
            for _ in 0..4 { owner.turn(); }
            assert_eq!(owner.browser_tasks(), 0);
            assert!(owner.session().export_dialog().is_some(), "the context reply alone completes the export source");
        });
    }

    #[test]
    fn t5_a_canvas_worker_that_fails_while_the_owner_waits_for_it_is_stopped_and_respawned_from_the_failure_wake_alone() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        let slots = owner.worker.frames_in_flight();
        slots.store(usize::MAX / 2, Ordering::Release);
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
        owner.settle(64);
        assert!(owner.runtime().waiting_for_worker, "full frame slots leave the owner waiting for its worker");
        assert_eq!(owner.frame_demand(), Demand::Wait, "a waiting owner asks for no render");
        let before = owner_spawns(&owner);
        owner.worker.fail("Canvas GPU stopped (Lost): test");
        owner.deliver();
        let stopped = Localizer::shared(UiLanguage::English).text(layer_ui::MessageId::COMMON_CANVAS_STOPPED).to_string();
        assert_eq!(owner.notice(), Some(stopped), "the failure wake alone tells the painter the canvas stopped");
        assert_eq!(owner_spawns(&owner), before + 1, "the failure wake alone respawns the canvas once");
    }

    #[test]
    fn owner_local_events_never_advance_acked_ui_action_seq() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        assert_eq!(owner.action_seq(), 0);
        assert_eq!(owner.runtime().snapshot.acked_action_seq, 0);

        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: layer_ui::ContactPhase::Down,
            button: layer_ui::PointerButton::Primary,
            position_physical: [600.0, 400.0],
            time_ns: 1_000_000,
        });
        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: layer_ui::ContactPhase::Up,
            button: layer_ui::PointerButton::Primary,
            position_physical: [600.0, 400.0],
            time_ns: 2_000_000,
        });
        owner.settle(64);
        assert_eq!(owner.action_seq(), 0);
        assert_eq!(owner.runtime().snapshot.acked_action_seq, 0);

        owner.send(OwnerMsg::DispatchAsync {
            action: UiAction::Invoke { command: layer_ui::CommandId::AddLayer },
            seq: 5,
            accepted_ns: 3_000_000,
        });
        owner.settle(64);
        assert_eq!(owner.action_seq(), 5);
        assert_eq!(owner.runtime().snapshot.acked_action_seq, 5);

        let layer_id = owner.runtime().snapshot.document.layers[0].id;
        owner.send(OwnerMsg::DispatchAsync {
            action: UiAction::Layer { action: layer_ui::LayerAction::BeginRename { id: layer_id } },
            seq: 6,
            accepted_ns: 4_000_000,
        });
        owner.settle(64);
        assert_eq!(owner.runtime().snapshot.document.layer_tools.rename_layer, Some(layer_id));
        while owner.ui.try_recv().is_ok() {}

        owner.send(OwnerMsg::Pointer {
            id: 2,
            phase: layer_ui::ContactPhase::Down,
            button: layer_ui::PointerButton::Primary,
            position_physical: [600.0, 400.0],
            time_ns: 6_000_000,
        });
        owner.turn();
        owner.send(OwnerMsg::DispatchAsync {
            action: UiAction::Layer { action: layer_ui::LayerAction::Rename { id: layer_id, name: "Renamed".into() } },
            seq: 7,
            accepted_ns: 6_500_000,
        });
        owner.turn();
        assert_eq!(owner.action_seq(), 6);
        assert_eq!(owner.runtime().snapshot.acked_action_seq, 6);
        owner.send(OwnerMsg::Pointer {
            id: 2,
            phase: layer_ui::ContactPhase::Up,
            button: layer_ui::PointerButton::Primary,
            position_physical: [600.0, 400.0],
            time_ns: 7_000_000,
        });
        owner.settle(64);
        assert_eq!(owner.action_seq(), 7);

        let mut saw_acked = false;
        for msg in owner.ui.try_iter() {
            if let UiMsg::Snapshot(snap) = msg && snap.acked_action_seq >= 7 {
                saw_acked = true;
                assert_eq!(snap.document.layer_tools.rename_layer, None, "acked snapshot must never carry stale rename_layer");
                assert_eq!(snap.document.layers[0].label, "Renamed", "acked snapshot must carry updated layer label");
            }
        }
        assert!(saw_acked);
    }

    #[test]
    fn a_held_picture_deadline_the_worker_publishes_brings_the_owner_frame_that_releases_it() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.take_frames();
        let due = web_time::Instant::now() + Duration::from_millis(40);
        owner.worker.hold_picture_until(due);
        owner.deliver();
        assert!(matches!(owner.frame_demand(), Demand::WaitUntil(_)), "the owner keeps the held picture's deadline: {:?}", owner.frame_demand());
        owner.turn();
        assert_eq!(owner.worker.take_frames(), 0, "no frame is sent before the deadline");
        let turns = (1..=16).find(|_| { owner.turn(); owner.worker.take_frames() != 0 });
        assert!(turns.is_some(), "the deadline alone brings the frame that releases the held picture");
    }

    #[test]
    fn a_transform_opened_and_applied_in_canvas_frames_shows_and_then_clears_its_box() {
        use layer_render::{SnapshotRequest, SnapshotResult};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.hold_snapshots();
        let handles = |owner: &super::fixture::OwnerFixture| owner.session().engine().backend().cursor.iter().filter(|segment| segment.marker == 2.).count();
        let answer = |owner: &mut super::fixture::OwnerFixture| {
            (0..64).map(|_| {
                owner.turn();
                owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
                owner.worker.answer_snapshots(|request| match request {
                    SnapshotRequest::Bounds(_) => Ok(SnapshotResult::Bounds(layer_core::Rect { min: Point { x: 100., y: 80. }, max: Point { x: 300., y: 240. } })),
                    SnapshotRequest::TransformPixels(plan) => Ok(SnapshotResult::TransformPixels(plan.output.clone())),
                    other => Err(format!("unexpected {other:?}")),
                })
            }).sum::<usize>()
        };
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ScaleRotate });
        answer(&mut owner);
        assert_eq!(owner.state().layer_tools.tool, layer_ui::LayerCanvasTool::Transform);
        assert_eq!(handles(&owner), 9, "the box shows its eight resize handles and its rotation handle");
        let set_width = {
            let change = layer_ui::UiChange { revision: owner.session().state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
            let snap = layer_ui::UiSnapshot::from_state(owner.session().state(), change, 0)
                .publish_session(&mut owner.app_mut().rt.session, change, 0);
            snap.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, UiAction::SetToolSetting { id: "transform_width".into(), value: 1.25 }).unwrap()
        };
        owner.dispatch(set_width);
        owner.settle(64);
        let revision = owner.session().engine().document().revision;
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ApplyTransform });
        owner.deliver();
        assert!(answer(&mut owner) > 0, "the transform applies in a canvas frame after Apply");
        owner.settle(64);
        assert_eq!(owner.notice(), None);
        assert_ne!(owner.session().engine().document().revision, revision, "the transform is applied");
        assert_ne!(owner.state().layer_tools.tool, layer_ui::LayerCanvasTool::Transform);
        assert_eq!(handles(&owner), 0, "the applied transform leaves no handles on the canvas");
    }

    fn owner_spawns(owner: &super::fixture::OwnerFixture) -> usize { owner.runtime().all_stats.lock().unwrap().len() }

    #[test]
    fn w20_a_window_moved_to_another_monitor_offers_that_monitor_for_new_drawings() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        assert_eq!(owner.screen(), None);
        let moved = |geometry_epoch, screen| OwnerMsg::CanvasGeometry { layout: Arc::new(ctk_runtime::state::ShellLayout {
            geometry_epoch, size: SurfaceSize::Logical([1200, 800]), scale: 1.0, configured: true, screen, ..Default::default() }) };
        owner.send(moved(2, Some(ctk_runtime::state::ScreenMetrics { extent: [3840, 2160], ppi: Some(162.6), physical_ppi: None })));
        owner.turn();
        assert_eq!(owner.screen(), Some(layer_ui::ScreenInfo { extent: [3840, 2160], ppi: Some(163) }));
        owner.send(moved(3, Some(ctk_runtime::state::ScreenMetrics { extent: [1920, 1080], ppi: None, physical_ppi: None })));
        owner.turn();
        assert_eq!(owner.screen(), Some(layer_ui::ScreenInfo { extent: [1920, 1080], ppi: None }));
    }

    #[test]
    fn launch_readiness_that_arrives_while_the_owner_is_idle_asks_for_the_frame_that_requests_the_launch() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.settle(64);
        assert_eq!(owner.worker.take_launch_requests().into_iter().flatten().count(), 0, "a canvas that shows no drawing has no launch frame");
        owner.worker.show_drawing();
        owner.deliver();
        assert_eq!(owner.frame_demand(), Demand::Work, "readiness that arrives while the owner is idle needs an owner frame");
        owner.turn();
        assert_eq!(owner.worker.take_launch_requests().into_iter().flatten().count(), 1, "that frame requests the launch frame");
        owner.settle(64);
    }

    #[test]
    fn launch_progress_follows_the_reported_shader_compiles_and_never_goes_back() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.show_drawing();
        owner.deliver();
        let _ = owner.take_frames();
        let mut seen = vec![owner.runtime().snapshot.launch.progress];
        for shaders in [0.25, 0.5, 0.4, 0.75, 1.0] {
            owner.worker.report_startup(layer_render_wgpu::StartupProgress { shaders, ..Default::default() });
            owner.settle(64);
            assert_eq!(owner.take_frames(), 0);
            seen.push(owner.runtime().snapshot.launch.progress);
        }
        assert_eq!(seen, [0.0, 0.25, 0.5, 0.5, 0.75, layer_ui::LAUNCH_PROGRESS_CAP]);
    }

    #[test]
    fn startup_backdrop_covers_suppressed_launch_clears_on_live_commit_and_finishes_after_dismissal() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.worker.set_drawing_presented(false);
        owner.turn();
        assert!(owner.runtime().snapshot.launch.visible);
        assert!(!owner.runtime().snapshot.startup_backdrop);

        let change = owner.app_mut().rt.session.set_workspace_attention(true);
        owner.app_mut().rt.publish_snapshot(change, SnapshotSource::Action);
        assert!(!owner.runtime().snapshot.launch.visible && !owner.runtime().snapshot.launch.finished);
        assert!(owner.runtime().snapshot.startup_backdrop, "suppressed launch without committed drawing projects startup_backdrop");
        assert!(owner.runtime().shown_snapshot.startup_backdrop);

        owner.worker.show_drawing();
        owner.worker.set_drawing_presented(true);
        owner.deliver();
        owner.turn();
        assert!(!owner.runtime().snapshot.launch.visible && !owner.runtime().snapshot.launch.finished);
        assert!(!owner.runtime().snapshot.startup_backdrop, "live drawing commit clears startup_backdrop while attention persists");
        assert!(!owner.runtime().shown_snapshot.startup_backdrop);

        let change = owner.app_mut().rt.session.set_workspace_attention(false);
        owner.app_mut().rt.publish_snapshot(change, SnapshotSource::Action);
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.present_launches();
        owner.settle(64);
        assert!(owner.runtime().snapshot.launch.finished);
        assert!(!owner.runtime().snapshot.startup_backdrop);
    }

    #[test]
    fn brush_loading_progress_publishes_through_existing_startup_report_and_clears_on_ready() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.show_drawing();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.settle(64);
        assert_eq!(owner.runtime().snapshot.brush_loading, None);
        let _ = owner.take_frames();

        owner.worker.report_startup(layer_render_wgpu::StartupProgress {
            canvas_ready: true,
            brush_ready: false,
            complete: false,
            brush_done: 2,
            brush_total: 6,
            ..layer_render_wgpu::StartupProgress::COMPLETE
        });
        owner.app_mut().rt.receive_canvas_replies();
        assert_eq!(
            owner.runtime().snapshot.brush_loading,
            Some(layer_ui::BrushLoadingView { label: layer_ui::MessageId::COMMON_LOADING_BRUSH, progress: Some(2.0 / 6.0) }),
        );
        assert_eq!(owner.frame_demand(), Demand::Wait);
        owner.settle(64);
        assert_eq!(owner.take_frames(), 0);

        owner.worker.report_startup(layer_render_wgpu::StartupProgress {
            canvas_ready: true,
            brush_ready: false,
            complete: false,
            brush_done: 5,
            brush_total: 6,
            ..layer_render_wgpu::StartupProgress::COMPLETE
        });
        owner.settle(64);
        assert_eq!(
            owner.runtime().snapshot.brush_loading,
            Some(layer_ui::BrushLoadingView { label: layer_ui::MessageId::COMMON_LOADING_BRUSH, progress: Some(5.0 / 6.0) }),
        );
        assert_eq!(owner.frame_demand(), Demand::Wait);
        assert_eq!(owner.take_frames(), 0);

        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.settle(64);
        assert_eq!(owner.runtime().snapshot.brush_loading, None);
        assert_eq!(owner.frame_demand(), Demand::Wait);
        assert_eq!(owner.take_frames(), 0);
    }

    #[test]
    fn owner_query_reports_frames_busy_while_navigator_fades_in_and_stays_idle_for_drawing_only() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.turn();
        owner.turn();
        assert_eq!(owner.frame_demand(), Demand::Wait, "presenter owns the drawing fade");
        assert!(owner.runtime().query().frames_idle, "drawing visibility alone does not animate the owner");
        owner.worker.show_navigator();
        owner.turn();
        assert_eq!(owner.frame_demand(), Demand::Animate, "the navigator fades in");
        assert!(!owner.runtime().query().frames_idle, "the owner is not idle while the navigator fades in");
        owner.settle(64);
        assert!(owner.runtime().query().frames_idle, "the finished fade leaves the owner idle");
    }

    #[test]
    fn input_already_queued_is_handled_before_canvas_and_workspace_signals_of_the_same_turn() {
        struct NoopWaker;
        impl LoopWaker for NoopWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        struct Recorder(Vec<&'static str>);
        impl TurnHandler for Recorder {
            fn input(&mut self, _msg: OwnerMsg, _next: Option<&OwnerMsg>) { self.0.push("input"); }
            fn input_frame(&mut self, _: Option<u64>) { self.0.push("frame"); }
            fn other(&mut self, msg: OwnerMsg) {
                self.0.push(match msg {
                    OwnerMsg::LocalWork(_) => "local",
                    OwnerMsg::WorkspaceTick => "workspace",
                    _ => "queued",
                });
            }
        }
        let signals = OwnerSignals { waker: Arc::new(NoopWaker), queued: Mutex::default(), workspace: AtomicBool::new(false) };
        signals.workspace_due();
        signals.push(OwnerSignal::Local(Box::new(|| {})));
        let mut recorder = Recorder(Vec::new());
        run_turn(&mut recorder, Batch { complete_until_ns: None, before_input: Vec::new(), input: vec![OwnerMsg::PointerHover(None), OwnerMsg::PointerHover(None)], queued: Vec::new() }, &signals);
        assert_eq!(recorder.0, ["input", "input", "frame", "local", "workspace"]);
    }

    #[test]
    fn fl1_a_due_stroke_frame_is_submitted_before_queued_ui_and_workspace_work_of_its_turn() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        let in_flight = owner.worker.frames_in_flight();
        use std::sync::atomic::AtomicUsize;
        let pointer = |phase, x: f32, time_ns| OwnerMsg::Pointer { id: 1, phase, button: PointerButton::Primary, position_physical: [x, 400.], time_ns };
        let now = owner.clock.now_ns();
        owner.send(pointer(ContactPhase::Down, 500., now));
        owner.turn();
        for step in 1..=4u8 {
            let queued = Arc::new(AtomicUsize::new(usize::MAX));
            let signalled = Arc::new(AtomicUsize::new(usize::MAX));
            let now = owner.clock.now_ns();
            owner.send(pointer(ContactPhase::Move, 500. + 20. * f32::from(step), now));
            owner.dispatch(UiAction::SetBrushSize { value: 20.0 });
            let (frames, seen) = (in_flight.clone(), queued.clone());
            owner.send(OwnerMsg::LocalWork(Box::new(move || seen.store(frames.load(Ordering::Acquire), Ordering::Release))));
            let (frames, seen) = (in_flight.clone(), signalled.clone());
            owner.signal(Box::new(move || seen.store(frames.load(Ordering::Acquire), Ordering::Release)));
            owner.workspace_due();
            owner.turn();
            assert_eq!(queued.load(Ordering::Acquire), 1, "move {step}: queued work ran before the due stroke frame was submitted");
            assert_eq!(signalled.load(Ordering::Acquire), 1, "move {step}: a signal ran before the due stroke frame was submitted");
        }
        owner.send(pointer(ContactPhase::Up, 600., owner.clock.now_ns()));
        owner.settle(64);
    }

    #[test]
    fn coalesce_owner_batch_keeps_latest_continuous_controls_and_preserves_barriers() {
        let batch = vec![
            OwnerMsg::DispatchAsync {
                action: UiAction::SetLayerOpacity {
                    id: None,
                    opacity: 0.2,
                },
                seq: 1,
                accepted_ns: 100,
            },
            OwnerMsg::DispatchAsync {
                action: UiAction::SetLayerOpacity {
                    id: None,
                    opacity: 0.4,
                },
                seq: 2,
                accepted_ns: 200,
            },
            OwnerMsg::DispatchAsync {
                action: UiAction::Effect {
                    action: EffectAction::Gesture {
                        phase: ContactPhase::Move,
                        action: Box::new(EffectAction::Set {
                            layer: 7,
                            key: "rgb".into(),
                            value: layer_core::EffectValue::Number(0.3),
                        }),
                    },
                },
                seq: 3,
                accepted_ns: 250,
            },
            OwnerMsg::DispatchAsync {
                action: UiAction::SetLayerOpacity {
                    id: None,
                    opacity: 0.8,
                },
                seq: 4,
                accepted_ns: 300,
            },
            OwnerMsg::DispatchAsync {
                action: UiAction::Effect {
                    action: EffectAction::Gesture {
                        phase: ContactPhase::Move,
                        action: Box::new(EffectAction::Set {
                            layer: 7,
                            key: "rgb".into(),
                            value: layer_core::EffectValue::Number(0.9),
                        }),
                    },
                },
                seq: 5,
                accepted_ns: 350,
            },
            OwnerMsg::DispatchAsync {
                action: UiAction::SelectLayer { id: 9 },
                seq: 6,
                accepted_ns: 400,
            },
            OwnerMsg::DispatchAsync {
                action: UiAction::SetLayerOpacity {
                    id: None,
                    opacity: 0.1,
                },
                seq: 7,
                accepted_ns: 500,
            },
        ];
        let out = coalesce(batch);
        assert_eq!(out.len(), 4);
        assert!(matches!(
            out[0],
            OwnerMsg::DispatchAsync {
                action: UiAction::SetLayerOpacity { opacity, .. },
                seq: 4,
                accepted_ns: 300,
                ..
            } if (opacity - 0.8).abs() < 1e-6
        ));
        assert!(matches!(
            &out[1],
            OwnerMsg::DispatchAsync {
                action: UiAction::Effect {
                    action: EffectAction::Gesture {
                        phase: ContactPhase::Move,
                        action,
                    }
                },
                seq: 5,
                accepted_ns: 350,
                ..
            } if matches!(
                action.as_ref(),
                EffectAction::Set {
                    layer: 7,
                    value: layer_core::EffectValue::Number(v),
                    ..
                } if (*v - 0.9).abs() < 1e-6
            )
        ));
        assert!(matches!(
            out[2],
            OwnerMsg::DispatchAsync {
                action: UiAction::SelectLayer { id: 9 },
                seq: 6,
                ..
            }
        ));
        assert!(matches!(
            out[3],
            OwnerMsg::DispatchAsync {
                action: UiAction::SetLayerOpacity { opacity, .. },
                seq: 7,
                ..
            } if (opacity - 0.1).abs() < 1e-6
        ));
    }

    #[test]
    fn print_proof_worker_validates_installs_and_supersedes_typed_panel_choices() {
        use layer_core::color::{RgbSpace, RenderingIntent};
        use layer_ui::proof_panel::{PrintProofEdit as E, ProofSimulation};
        struct NoopWaker;
        impl LoopWaker for NoopWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let (sender, rx) = owner_channel(Arc::new(NoopWaker));
        let mut work = crate::proof_work::ProofWork::new(ctk_runtime::platform::ThreadLoopHost::default().worker_lane("test-proof"), sender, None);
        let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk,
            Localizer::shared(UiLanguage::English)).unwrap();
        session.select_proof_mode(layer_ui::ProofMode::Print).unwrap();
        work.edit(&session, 10, E::Simulation { value: ProofSimulation::PaperAndInk });
        work.edit(&session, 10, E::Intent { value: RenderingIntent::Perceptual });
        work.edit(&session, 10, E::BlackPointCompensation { enabled: false });
        assert!(session.engine().document().output().proof.is_none());
        work.edit(&session, 10, E::Profile { space: RgbSpace::Srgb });
        let receive = || match rx.recv_timeout(std::time::Duration::from_secs(15)).unwrap() {
            OwnerMsg::ProofPrepared(receipt) => *receipt,
            _ => panic!("expected CPU proof preparation receipt"),
        };
        assert!(work.complete(&mut session, 10, receive()).unwrap().needs_present());
        let initial = session.engine().document().output().proof.clone().unwrap();
        assert_eq!(initial.conversion.intent, RenderingIntent::Perceptual);
        assert!(!initial.conversion.black_point_compensation);
        assert!(initial.simulate_paper && initial.simulate_black_ink);
        work.edit(&session, 10, E::Intent { value: RenderingIntent::AbsoluteColorimetric });
        work.edit(&session, 10, E::Simulation { value: ProofSimulation::Colors });
        work.complete(&mut session, 10, receive()).unwrap();
        assert_eq!(session.engine().document().output().proof.as_ref(), Some(&initial));
        work.complete(&mut session, 10, receive()).unwrap();
        let current = session.engine().document().output().proof.clone().unwrap();
        assert_eq!(current.conversion.intent, RenderingIntent::AbsoluteColorimetric);
        assert!(!current.conversion.black_point_compensation && !current.simulate_paper && !current.simulate_black_ink);
        work.edit(&session, 10, E::Intent { value: RenderingIntent::RelativeColorimetric });
        work.complete(&mut session, 11, receive()).unwrap();
        assert_eq!(session.engine().document().output().proof.as_ref(), Some(&current), "retired renderer cannot publish prepared recipe");
        work.edit(&session, 11, E::Intent { value: RenderingIntent::RelativeColorimetric });
        let mut replacement = current.clone();
        replacement.name = "Externally replaced".into();
        session.set_proof_recipe(Some(replacement.clone())).unwrap();
        work.complete(&mut session, 11, receive()).unwrap();
        assert_eq!(session.engine().document().output().proof.as_ref(), Some(&replacement), "stale preparation cannot replace a newer saved recipe");
    }

    fn dispatch_print_proof(owner: &mut super::fixture::OwnerFixture, edit: layer_ui::proof_panel::PrintProofEdit) {
        let document_epoch = owner.session().state().document_file.epoch;
        let drawing = Some(owner.runtime().drawing_tabs.selected().to_string());
        owner.dispatch(UiAction::PrintProof { document_epoch, drawing, edit });
    }

    fn ready_web_proof_fixture(mut owner: super::fixture::OwnerFixture) -> super::fixture::OwnerFixture {
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.send(OwnerMsg::DispatchProofAsync {
            action: ProofAction::Mode { mode: layer_ui::ProofMode::Print, document_epoch: Some(owner.session().state().document_file.epoch) },
            seq: 1,
            accepted_ns: owner.clock.now_ns(),
        });
        owner.settle(64);
        assert_eq!(owner.session().proof_panel_mode(), layer_ui::ProofMode::Print);
        owner
    }

    fn wait_proof_idle(owner: &mut super::fixture::OwnerFixture, mut on_turn: impl FnMut(&super::fixture::OwnerFixture)) {
        let (mut settled_turns, mut stalled_turns) = (0, 0);
        while settled_turns < 2 {
            let working = owner.worker_lane_working("capy-live-edit");
            owner.turn();
            on_turn(owner);
            settled_turns = if owner.runtime().snapshot.proof_print.busy { 0 } else { settled_turns + 1 };
            stalled_turns = if working { 0 } else { stalled_turns + 1 };
            assert!(stalled_turns < 64, "proof work never settled");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn web_proof_change_builds_lut_on_worker_matching_direct_build_without_page_lane_work() {
        use layer_core::color::RgbSpace;
        use layer_ui::proof_panel::PrintProofEdit as E;
        let mut owner = ready_web_proof_fixture(super::fixture::OwnerFixture::web([1200, 800]));
        let before_page = owner.browser_lane_jobs("capy-pixels");
        let before_worker = owner.worker_lane_jobs("capy-live-edit");
        dispatch_print_proof(&mut owner, E::Profile { space: RgbSpace::AdobeRgb });
        wait_proof_idle(&mut owner, |_| {});
        assert_eq!(owner.browser_lane_jobs("capy-pixels"), before_page);
        assert_eq!(owner.worker_lane_jobs("capy-live-edit"), before_worker + 1);
        let recipe = owner.session().engine().document().output().proof.clone().unwrap();
        assert_eq!(recipe.profile, layer_core::color::ColorProfile::Builtin(RgbSpace::AdobeRgb));
        let lut = owner.worker.proof_lut().unwrap();
        let expected = layer_color::ProofLut::build(owner.session().engine().document().composition().color.space, &recipe, || false).unwrap();
        assert_eq!(lut.space(), expected.space());
        assert_eq!(lut.edge(), expected.edge());
        assert_eq!(lut.dark_grid(), expected.dark_grid());
        assert!(lut.samples().iter().zip(expected.samples()).all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits)));
    }

    #[test]
    fn web_proof_supersede_drops_stale_worker_result_and_installs_latest_profile() {
        use layer_core::color::{ColorProfile, RenderingIntent, RgbSpace};
        use layer_ui::proof_panel::PrintProofEdit as E;
        let mut owner = ready_web_proof_fixture(super::fixture::OwnerFixture::web([1200, 800]));
        let before_page = owner.browser_lane_jobs("capy-pixels");
        let before_worker = owner.worker_lane_jobs("capy-live-edit");
        owner.hold_lane("capy-live-edit", true);
        dispatch_print_proof(&mut owner, E::Profile { space: RgbSpace::AdobeRgb });
        owner.turn();
        assert!(owner.runtime().snapshot.proof_print.busy);
        dispatch_print_proof(&mut owner, E::Profile { space: RgbSpace::ProPhoto });
        dispatch_print_proof(&mut owner, E::Intent { value: RenderingIntent::Perceptual });
        owner.turn();
        assert!(owner.session().engine().document().output().proof.is_none());
        owner.hold_lane("capy-live-edit", false);
        let mut saw_adobe = false;
        wait_proof_idle(&mut owner, |owner| {
            if owner.session().engine().document().output().proof.as_ref().is_some_and(|p| p.profile == ColorProfile::Builtin(RgbSpace::AdobeRgb)) {
                saw_adobe = true;
            }
        });
        assert!(!saw_adobe);
        assert_eq!(owner.browser_lane_jobs("capy-pixels"), before_page);
        assert_eq!(owner.worker_lane_jobs("capy-live-edit"), before_worker + 2);
        let recipe = owner.session().engine().document().output().proof.clone().unwrap();
        assert_eq!(recipe.profile, ColorProfile::Builtin(RgbSpace::ProPhoto));
        assert_eq!(recipe.conversion.intent, RenderingIntent::Perceptual);
        assert!(owner.runtime().snapshot.proof_print.error.is_none());
        let lut = owner.worker.proof_lut().unwrap();
        let expected = layer_color::ProofLut::build(owner.session().engine().document().composition().color.space, &recipe, || false).unwrap();
        assert!(lut.samples().iter().zip(expected.samples()).all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits)));
    }

    #[test]
    fn web_proof_reports_error_without_inline_fallback_when_worker_is_missing_or_fails() {
        use layer_core::color::{ColorProfile, ProofRecipe, RgbSpace};
        use layer_ui::proof_panel::PrintProofEdit as E;
        let mut owner = ready_web_proof_fixture(super::fixture::OwnerFixture::web_without_workers([1200, 800]));
        let before_page = owner.browser_lane_jobs("capy-pixels");
        dispatch_print_proof(&mut owner, E::Profile { space: RgbSpace::AdobeRgb });
        wait_proof_idle(&mut owner, |_| {});
        assert_eq!(owner.browser_lane_jobs("capy-pixels"), before_page);
        assert!(owner.session().engine().document().output().proof.is_none());
        assert!(owner.worker.proof_lut().is_none());
        assert_eq!(owner.runtime().snapshot.proof_print.error.as_deref(), Some("Simulated browser worker unavailable"));

        struct FailingWorker;
        impl ctk_runtime::platform::WorkerRunner for FailingWorker {
            fn submit(&self, _: ctk_runtime::platform::WorkerJob, _: Vec<u8>, done: Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>) {
                done(Outcome::Failed("worker crashed".into()));
            }
        }
        struct NoopWaker;
        impl LoopWaker for NoopWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let (sender, rx) = owner_channel(Arc::new(NoopWaker));
        let mut work = crate::proof_work::ProofWork::new(Ok(Arc::new(FailingWorker)), sender, None);
        let mut session = UiSession::blank_localized(DummyRenderer, [1200, 800], Platform::Web, Localizer::shared(UiLanguage::English)).unwrap();
        session.select_proof_mode(layer_ui::ProofMode::Print).unwrap();
        work.edit(&session, 1, E::Profile { space: RgbSpace::AdobeRgb });
        let OwnerMsg::ProofPrepared(receipt) = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() else { panic!("expected proof receipt") };
        work.complete(&mut session, 1, *receipt).unwrap();
        assert!(session.engine().document().output().proof.is_none());

        let mut sync_owner = super::fixture::OwnerFixture::web_without_workers([1200, 800]);
        sync_owner.app_mut().rt.session.set_proof_recipe(Some(ProofRecipe::new("Adobe RGB".into(), ColorProfile::Builtin(RgbSpace::AdobeRgb)))).unwrap();
        let before_sync_page = sync_owner.browser_lane_jobs("capy-pixels");
        let mut sync_owner = ready_web_proof_fixture(sync_owner);
        wait_proof_idle(&mut sync_owner, |_| {});
        assert_eq!(sync_owner.browser_lane_jobs("capy-pixels"), before_sync_page);
        assert!(sync_owner.worker.proof_lut().is_none());
        assert_eq!(sync_owner.runtime().snapshot.proof_print.error.as_deref(), Some("Simulated browser worker unavailable"));
    }

    #[test]
    fn scoped_color_motion_coalesces_only_with_the_same_contact_and_keeps_terminals() {
        use layer_ui::{ColorContactKind, ColorContactScope};
        let session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk,
            Localizer::shared(UiLanguage::English)).unwrap();
        let first = ColorContactScope::new(1, session.color_edit_context(), ColorContactKind::Wheel);
        let second = ColorContactScope::new(2, session.color_edit_context(), ColorContactKind::Wheel);
        let sample = |seq, scope, phase| OwnerMsg::DispatchAsync {
            action: UiAction::ScopedColorContact { scope, phase, action: matches!(phase, ContactPhase::Down | ContactPhase::Move)
                .then_some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [seq as f32, 42.], size: 160. }) },
            seq, accepted_ns: seq,
        };
        let out = coalesce(vec![
            sample(1, first, ContactPhase::Down), sample(2, first, ContactPhase::Move),
            sample(3, first, ContactPhase::Move), sample(4, second, ContactPhase::Move),
            sample(5, second, ContactPhase::Down), sample(6, second, ContactPhase::Move),
            sample(7, first, ContactPhase::Cancel), sample(8, second, ContactPhase::Move),
            sample(9, second, ContactPhase::Up),
        ]);
        let seqs: Vec<_> = out.iter().map(|msg| match msg {
            OwnerMsg::DispatchAsync { seq, .. } => *seq, _ => panic!("unexpected owner message"),
        }).collect();
        assert_eq!(seqs, [1, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn layer_drop_preview_coalesces_only_the_same_document_source_and_contact() {
        let sample = |seq, document_epoch, source, contact| OwnerMsg::DispatchAsync {
            action: UiAction::LayerDropPreview { probe: layer_ui::LayerDropProbe {
                request: seq, contact, document_epoch, document_revision: 3, workspace: None,
                source, target: seq, band: layer_ui::LayerDropBand::Top, surface: layer_ui::LayerDropSurface::Row,
            }},
            seq, accepted_ns: seq,
        };
        let messages = coalesce(vec![
            sample(1, 1, 2, 3), sample(2, 1, 2, 3), sample(3, 2, 2, 3),
            sample(4, 2, 7, 3), sample(5, 2, 7, 4), sample(6, 2, 7, 4),
        ]);
        let seqs: Vec<_> = messages.iter().map(|msg| match msg {
            OwnerMsg::DispatchAsync { seq, .. } => *seq, _ => panic!("unexpected owner message"),
        }).collect();
        assert_eq!(seqs, [2, 3, 4, 6]);
    }

    #[test]
    fn a_deferred_pinch_readout_is_delivered_when_the_owner_wakes_past_its_deadline() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        let pinch = |phase, scale| OwnerMsg::Pinch { phase, origin_physical: [600., 400.], delta_physical: [0.; 2], scale, rotation: 0., time_ns: 100, explicit_end: false };
        owner.send(pinch(GesturePhase::Begin, 1.));
        owner.send(pinch(GesturePhase::Update, 1.1));
        owner.turn();
        let shown = owner.runtime().shown_snapshot.clone();
        let _ = owner.ui_messages();
        owner.send(pinch(GesturePhase::Update, 1.2));
        owner.turn();
        assert!(owner.runtime().deferred_ui_snapshot);
        assert_ne!(owner.runtime().snapshot.camera, shown.camera);
        owner.set_hold_glass(true);
        owner.turn();
        assert!(owner.runtime().deferred_ui_snapshot);
        let sent: Vec<_> = owner.ui_messages().into_iter().filter_map(|msg| match msg { UiMsg::Snapshot(snap) => Some(snap), _ => None }).collect();
        let [glass_only] = sent.as_slice() else { panic!("one readiness-only snapshot while the pinch is deferred, got {}", sent.len()) };
        assert!(!glass_only.glass_prepared && shown.glass_prepared);
        assert_eq!(glass_only.camera, shown.camera, "a readiness change keeps the camera the painter last saw");
        assert!(Arc::ptr_eq(&glass_only.document, &shown.document) && glass_only.acked_action_seq == shown.acked_action_seq);
        owner.set_hold_glass(false);
        owner.turn();
        owner.send(pinch(GesturePhase::Update, 1.3));
        owner.turn();
        let _ = owner.ui_messages();
        assert_eq!((owner.runtime().shown_snapshot.glass_prepared, owner.runtime().deferred_ui_snapshot), (true, true));
        owner.set_hold_glass(true);
        let revision = owner.runtime().session.state().revision;
        owner.app_mut().rt.publish_snapshot(UiChange { regions: layer_ui::regions::CAMERA, revision, ..Default::default() }, SnapshotSource::Change);
        assert!(owner.runtime().deferred_ui_snapshot && !owner.runtime().snapshot.glass_prepared);
        owner.set_hold_glass(false);
        owner.turn();
        owner.send(pinch(GesturePhase::End, 1.2));
        owner.clock.advance_ms(100);
        owner.turn();
        assert!(!owner.runtime().deferred_ui_snapshot);
        assert_eq!(owner.frame_demand(), Demand::Wait);
        let delivered: Vec<_> = owner.ui_messages().into_iter().filter_map(|msg| match msg { UiMsg::Snapshot(snap) => Some(snap.glass_prepared), _ => None }).collect();
        assert!(!delivered.is_empty() && delivered.iter().all(|&prepared| prepared), "a readiness dip that ended before the deferred send is not delivered: {delivered:?}");
    }

    #[derive(Default)]
    pub(super) struct DummyRenderer;

    impl layer_render::CanvasRenderer for DummyRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus {
            Default::default()
        }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> {
            Ok(())
        }
        fn prepare_asset(
            &mut self,
            _: &layer_core::AssetId,
            _: layer_render::HostImage<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    #[test]
    fn workspace_controller_preserves_collapsed_right_column_across_switches() {
        let dir = std::env::temp_dir().join(format!("ws-ctrl-test-{}", layer_core::PortableId::random()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let localization = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(
            DummyRenderer,
            [1600, 1000],
            Platform::Gtk,
            localization.clone(),
        )
        .unwrap();
        let store = HostStore::shared(&dir).unwrap();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let mut controller = WorkspaceController::new_owned_localized(
            store,
            Platform::Gtk,
            layer_workspace::Owner::fresh(),
            wall_now_ms(),
            localization,
            wake,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !controller.view.ready && Instant::now() < deadline {
            let _ = controller.tick(&mut session, wall_now_ms());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(controller.view.ready);
        let start_id = controller.view.id.clone().expect("start workspace id");
        let _ = session
            .dispatch(layer_ui::UiAction::MeasureHeader {
                height: layer_ui::HEADER_HEIGHT,
                items: Vec::new(), menu: None,
            })
            .unwrap();
        let viewport = [1600.0_f32, 1000.0_f32];
        let divider = session
            .layout(viewport)
            .dividers
            .into_iter()
            .find(|d| d.band && !d.fixed && d.axis == layer_ui::Axis::Horizontal && d.bounds.x > 800.0)
            .unwrap();
        let div_center = [
            divider.bounds.x + divider.bounds.width * 0.5,
            divider.bounds.y + divider.bounds.height * 0.5,
        ];
        for (phase, pos) in [
            (ContactPhase::Down, div_center),
            (ContactPhase::Move, [div_center[0] - 40.0, div_center[1]]),
            (ContactPhase::Move, div_center),
            (ContactPhase::Up, div_center),
        ] {
            let ch = session
                .dispatch(layer_ui::UiAction::DragDivider {
                    id: divider.id,
                    phase,
                    position: pos,
                    viewport,
                })
                .unwrap();
            controller.observe_regions(&mut session, ch.regions, wall_now_ms());
        }
        let group = session
            .state()
            .workspace
            .layout
            .panel_group(layer_ui::Panel::Layers)
            .unwrap();
        let column = session
            .state()
            .workspace
            .layout
            .column_for_group(group)
            .or_else(|| {
                session
                    .state()
                    .workspace
                    .layout
                    .collapsed_column_for_group(group)
            })
            .unwrap();
        let ch = session
            .dispatch(layer_ui::UiAction::Customize {
                action: layer_ui::CustomizationAction::SetColumnDrawers {
                    column,
                    drawers: true,
                },
            })
            .unwrap();
        controller.observe_regions(&mut session, ch.regions, wall_now_ms());
        let ch = session
            .dispatch(layer_ui::UiAction::Customize {
                action: layer_ui::CustomizationAction::SetColumnDrawers {
                    column,
                    drawers: false,
                },
            })
            .unwrap();
        controller.observe_regions(&mut session, ch.regions, wall_now_ms());
        let collapsed_layout = session.layout(viewport);
        let strip = collapsed_layout
            .collapsed
            .iter()
            .find(|column| column.bounds.x > viewport[0] * 0.5)
            .expect("collapsed right column")
            .bounds;
        let collapsed_wa = collapsed_layout.work_area;
        let expected_width = strip.x - layer_ui::WORKSPACE_SPACING - collapsed_wa.x;
        assert!(
            (collapsed_wa.width - expected_width).abs() <= 1.0,
            "expected the collapsed work_area to reach the right column strip {strip:?}, got {collapsed_wa:?}"
        );

        for target in ["builtin:workspace:photographer".to_owned(), start_id.clone()] {
            let _ = controller
                .input(&mut session, WorkspaceInput::Switch { id: target.clone() }, wall_now_ms())
                .unwrap();
            let switch_deadline = Instant::now() + Duration::from_secs(10);
            while (controller.view.id.as_deref() != Some(target.as_str())
                || controller.view.busy
                || controller.view.loading)
                && Instant::now() < switch_deadline
            {
                let _ = controller.tick(&mut session, wall_now_ms());
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(controller.view.id.as_deref(), Some(target.as_str()));
        }
        let restored_wa = session.layout([1600.0, 1000.0]).work_area;
        assert!(
            (restored_wa.width - collapsed_wa.width).abs() <= 1.0,
            "switching photo -> start lost collapsed layout: expected {collapsed_wa:?}, got {restored_wa:?}"
        );
        controller.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn owner_wait_never_spins_when_idle_held_or_blocked_and_drains_thumbnails_without_canvas_frames() {
        let period = 8_333_333u64;
        let t0 = 10_000_000_000u64;

        let held_past = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: t0 + period * 10,
            period_ns: period,
            timer_armed: false,
            next_deadline_ns: 0,
            workspace_due_ns: None,
            deferred_ui_snapshot: false,
            active_stroke: false,
            active_effect_gesture: true,
            last_continuous_edit_ns: t0,
            last_ui_notify_slot: t0 + period,
            current_slot: t0 + period * 11,
            has_deferred_thumbnails: true,
            thumbnail_queue_full: false,
            has_pending_document_edits: false,
            last_thumbnail_submit_ns: 0,
            awaiting_launch_probe: false,
        });
        assert_eq!(held_past.deadline_ns(), None);

        let due_armed = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: t0 + period * 2,
            period_ns: period,
            timer_armed: true,
            next_deadline_ns: t0,
            workspace_due_ns: None,
            deferred_ui_snapshot: false,
            active_stroke: false,
            active_effect_gesture: false,
            last_continuous_edit_ns: 0,
            last_ui_notify_slot: 0,
            current_slot: t0 + period * 3,
            has_deferred_thumbnails: false,
            thumbnail_queue_full: false,
            has_pending_document_edits: false,
            last_thumbnail_submit_ns: 0,
            awaiting_launch_probe: false,
        });
        assert_eq!(due_armed.deadline_ns(), Some(t0 + period * 2 + 1));

        let mut collapsed = super::fixture::OwnerFixture::new([1, 1]);
        collapsed.deliver();
        assert_eq!(collapsed.render_now(), None);

        let mut now = t0;
        let mut deferred = 3usize;
        let mut pending = false;
        let mut last_submit = 0u64;
        let mut submitted = 0usize;
        for _ in 0..16 {
            if thumbnail_pump_ready(
                deferred > 0,
                false,
                false,
                false,
                pending,
                last_submit,
                now,
                period,
            ) {
                deferred -= 1;
                pending = true;
                last_submit = now;
                submitted += 1;
            }
            let deadline = compute_owner_wait_deadline(&OwnerWaitInput {
                now_ns: now,
                period_ns: period,
                timer_armed: false,
                next_deadline_ns: 0,
                workspace_due_ns: None,
                deferred_ui_snapshot: false,
                active_stroke: false,
                active_effect_gesture: false,
                last_continuous_edit_ns: 0,
                last_ui_notify_slot: 0,
                current_slot: now + period,
                has_deferred_thumbnails: deferred > 0,
                thumbnail_queue_full: pending,
                has_pending_document_edits: false,
                last_thumbnail_submit_ns: last_submit,
                awaiting_launch_probe: false,
            });
            if let Some(d) = deadline.deadline_ns() {
                assert!(d > now, "deadline {d} must be strictly after {now}");
                now = d;
            } else if pending {
                now += 2_000_000;
                pending = false;
            } else {
                break;
            }
        }
        assert_eq!(submitted, 3);
        assert_eq!(deferred, 0);
        assert!(!pending);
        let idle = compute_owner_wait_deadline(&idle_input(now, period, last_submit));
        assert_eq!(idle.deadline_ns(), None);
        let workspace_rest = compute_owner_wait_deadline(&OwnerWaitInput { workspace_due_ns: Some(now + 10_000_000_000), ..idle_input(now, period, last_submit) });
        assert_eq!(workspace_rest.deadline_ns(), Some(now + 10_000_000_000), "an idle owner sleeps until its workspaces next need a tick");
    }

    fn idle_input(now: u64, period: u64, last_submit: u64) -> OwnerWaitInput {
        OwnerWaitInput {
            now_ns: now,
            period_ns: period,
            timer_armed: false,
            next_deadline_ns: 0,
            workspace_due_ns: None,
            deferred_ui_snapshot: false,
            active_stroke: false,
            active_effect_gesture: false,
            last_continuous_edit_ns: 0,
            last_ui_notify_slot: 0,
            current_slot: now + period,
            has_deferred_thumbnails: false,
            thumbnail_queue_full: false,
            has_pending_document_edits: false,
            last_thumbnail_submit_ns: last_submit,
            awaiting_launch_probe: false,
        }
    }

    #[test]
    fn effect_coalescing_keeps_relative_steps_and_curve_points_unmerged() {
        let step1 = OwnerMsg::DispatchAsync {
            action: UiAction::Effect {
                action: EffectAction::Number {
                    layer: 1,
                    key: "radius".into(),
                    operation: NumericOperation::Step { steps: 1.0 },
                },
            },
            seq: 1,
            accepted_ns: 10,
        };
        let step2 = OwnerMsg::DispatchAsync {
            action: UiAction::Effect {
                action: EffectAction::Number {
                    layer: 1,
                    key: "radius".into(),
                    operation: NumericOperation::Step { steps: 1.0 },
                },
            },
            seq: 2,
            accepted_ns: 20,
        };
        let curve1 = OwnerMsg::DispatchAsync {
            action: UiAction::Effect {
                action: EffectAction::CurvePoint {
                    layer: 1,
                    key: "curve".into(),
                    index: Some(0),
                    point: [0.25, 0.3],
                    remove: false,
                },
            },
            seq: 3,
            accepted_ns: 30,
        };
        let curve2 = OwnerMsg::DispatchAsync {
            action: UiAction::Effect {
                action: EffectAction::CurvePoint {
                    layer: 1,
                    key: "curve".into(),
                    index: Some(1),
                    point: [0.75, 0.8],
                    remove: false,
                },
            },
            seq: 4,
            accepted_ns: 40,
        };
        let abs1 = OwnerMsg::DispatchAsync {
            action: UiAction::Effect {
                action: EffectAction::Number {
                    layer: 1,
                    key: "radius".into(),
                    operation: NumericOperation::Value { value: 4.0 },
                },
            },
            seq: 5,
            accepted_ns: 50,
        };
        let abs2 = OwnerMsg::DispatchAsync {
            action: UiAction::Effect {
                action: EffectAction::Number {
                    layer: 1,
                    key: "radius".into(),
                    operation: NumericOperation::Value { value: 9.0 },
                },
            },
            seq: 6,
            accepted_ns: 60,
        };
        let out = coalesce(vec![step1, step2, curve1, curve2, abs1, abs2]);
        assert_eq!(out.len(), 5);
    }

    #[test]
    fn act17_window_title_uses_gtk_s_format_for_clean_modified_and_empty_tabs() {
        let tab = layer_ui::DocumentTab {
            id: "1".into(),
            title: "heavy-4k".into(),
            width: 3840,
            height: 2160,
            active: true, modified: false, location: String::new(),
        };
        assert_eq!(
            format_window_title(std::slice::from_ref(&tab), false, "Capy Canvas"),
            "heavy-4k — Capy Canvas"
        );
        assert_eq!(
            format_window_title(&[tab], true, "Capy Canvas"),
            "• heavy-4k — Capy Canvas"
        );
        assert_eq!(format_window_title(&[], false, "Capy Canvas"), "Capy Canvas");
    }

    #[test]
    fn owner_wait_bounds_sleep_while_awaiting_launch_probe() {
        let period = 8_333_333u64;
        let now = 10_000_000_000u64;
        let waiting = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: now,
            period_ns: period,
            timer_armed: false,
            next_deadline_ns: 0,
            workspace_due_ns: None,
            deferred_ui_snapshot: false,
            active_stroke: false,
            active_effect_gesture: false,
            last_continuous_edit_ns: 0,
            last_ui_notify_slot: 0,
            current_slot: now + period,
            has_deferred_thumbnails: false,
            thumbnail_queue_full: false,
            has_pending_document_edits: false,
            last_thumbnail_submit_ns: 0,
            awaiting_launch_probe: true,
        });
        assert_eq!(waiting.deadline_ns(), Some(now + period));
    }

    #[test]
    fn fullscreen_key_delivers_shared_request_to_shell_and_waits_for_configure() {
        use ctk_runtime::ui::{AppEvent, AppInput, CtkApp, OutcomeOp};
        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }
        #[derive(Default)]
        struct RecordingShell(std::sync::Mutex<Vec<bool>>);
        impl ShellHandle for RecordingShell {
            fn send(&self, cmd: ShellCmd) {
                let ShellCmd::SetFullscreen(fullscreen) = cmd else { panic!("unexpected shell command") };
                self.0.lock().unwrap().push(fullscreen);
            }
            fn stop(&self) {}
        }
        for platform in [Platform::Gtk, Platform::Windows] {
            let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], platform,
                Localizer::shared(UiLanguage::English)).unwrap();
            let shell = RecordingShell::default();
            let key = ctk::KeyPress { keysym: 0xffc8, utf8: String::new(), modifiers: Default::default() };
            let selected = |session: &UiSession<DummyRenderer>| session.command(layer_ui::CommandId::Fullscreen).selected;
            let mut layout = ctk_runtime::state::ShellLayout::default();
            let (owner, inbox) = owner_channel(Arc::new(NoopWaker));
            let sink = crate::capy_app::CapyActionSink::new(owner.clone());
            let mut app = crate::capy_app::CapyCtkApp::new(
                Arc::new(AtomicBool::new(false)), owner.clone(), Arc::new(CapyChrome::default()));
            let tabs = layer_ui::DocumentTabs::default();
            let change = UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
            let snap = UiSnapshot::from_state(session.state(), change, 0).publish_session(&mut session, change, 0);
            let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
            let _ = app.build_scene([1200., 800.], 1., 0);
            while inbox.try_recv().is_ok() {}
            let mut press = |session: &mut UiSession<DummyRenderer>| {
                for event in [key.clone().into(), ctk::KeyEvent::End(ctk::KeyEnd::Released(key.keysym))] {
                    for op in app.handle_input(AppInput::Key { key: event, input_ns: 1, now_ns: 1 }).ops {
                        if let OutcomeOp::Action(action) = op {
                            ctk_runtime::state::ActionSink::send_action(&sink, action);
                        }
                    }
                }
                let forwarded: Vec<_> = inbox.try_iter().filter_map(|msg| match msg {
                    OwnerMsg::Key { key, pressed, .. } => Some((key, pressed)),
                    _ => None,
                }).collect();
                assert_eq!(forwarded.iter().map(|(_, pressed)| *pressed).collect::<Vec<_>>(), [true, false],
                    "F11 and its release are forwarded through the real app action sink");
                let (change, handled) = dispatch_session_key(session, &forwarded[0].0, true, None).unwrap();
                assert!(handled);
                assert_ne!(change.regions & layer_ui::regions::HOST, 0);
                dispatch_session_key(session, &forwarded[1].0, false, None).unwrap();
            };
            assert!(!selected(&session));
            press(&mut session);
            assert_ne!(service_window_requests(&mut session, &shell, &tabs, &owner).unwrap() & layer_ui::regions::HOST, 0);
            assert_eq!(&*shell.0.lock().unwrap(), &[true]);
            assert!(!session.state().requests.iter().any(|r| matches!(r.kind, layer_ui::HostRequestKind::SetFullscreen { .. })));
            assert!(!selected(&session), "request acceptance is not compositor state");
            assert_eq!(sync_shell_fullscreen(&mut session, &layout).unwrap().regions, 0);
            layout.fullscreen = true;
            assert_ne!(sync_shell_fullscreen(&mut session, &layout).unwrap().regions, 0);
            assert!(selected(&session));
            assert_eq!(sync_shell_fullscreen(&mut session, &layout).unwrap().regions, 0);
            press(&mut session);
            service_window_requests(&mut session, &shell, &tabs, &owner).unwrap();
            assert_eq!(&*shell.0.lock().unwrap(), &[true, false]);
            assert!(selected(&session));
            layout.fullscreen = false;
            assert_ne!(sync_shell_fullscreen(&mut session, &layout).unwrap().regions, 0);
            assert!(!selected(&session));
        }
    }

    #[test]
    fn act12_ctrl_shift_w_closes_the_window_through_the_shared_command() {
        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }
        struct NoShell;
        impl ShellHandle for NoShell {
            fn send(&self, _: ShellCmd) {}
            fn stop(&self) {}
        }
        let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        let (owner, inbox) = owner_channel(Arc::new(NoopWaker));
        let key = ctk::KeyPress { keysym: 'W' as u32, utf8: "W".into(), modifiers: ctk::KeyModifiers { ctrl: true, shift: true, ..Default::default() } };
        assert!(dispatch_session_key(&mut session, &key, true, None).unwrap().1);
        assert!(session.state().requests.iter().any(|r| matches!(r.kind, layer_ui::HostRequestKind::CloseWindow)));
        service_window_requests(&mut session, &NoShell, &layer_ui::DocumentTabs::default(), &owner).unwrap();
        assert!(session.state().requests.is_empty());
        assert!(inbox.try_iter().any(|msg| matches!(msg, OwnerMsg::RequestClose)), "the close goes through the window close path");
    }

    #[test]
    fn act1_drawing_tab_new_window_and_sdr_rendition_requests_are_answered_by_the_owner() {
        use layer_ui::CommandId;
        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }
        struct NoShell;
        impl ShellHandle for NoShell {
            fn send(&self, _: ShellCmd) {}
            fn stop(&self) {}
        }
        struct FloatRenderer(layer_core::color::DocumentColor);
        impl layer_render::CanvasRenderer for FloatRenderer {
            type Error = std::io::Error;
            fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
            fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
            fn set_display_rate(&mut self, _: u32) {}
            fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
            fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn release_asset(&mut self, _: &layer_core::AssetId) {}
            fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn document_color(&self) -> layer_core::color::DocumentColor { self.0 }
        }
        let (owner, inbox) = owner_channel(Arc::new(NoopWaker));
        let mut document = layer_core::Document::new(layer_core::PortableId::random(), 32, 32,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F32;
        let color = document.composition().color;
        let mut session = UiSession::from_project_localized(FloatRenderer(color), document, None, [1200, 800], Platform::Gtk,
            Localizer::shared(UiLanguage::English)).unwrap();
        let mut tabs = layer_ui::DocumentTabs::default();
        let first = tabs.selected();
        tabs.add();
        assert!(session.state().workspace.layout.active_panel(layer_ui::Panel::Proof).is_none());
        for command in [CommandId::NextDrawing, CommandId::SdrRendition] {
            session.dispatch(UiAction::Invoke { command }).unwrap();
        }
        service_window_requests(&mut session, &NoShell, &tabs, &owner).unwrap();
        assert!(session.state().requests.is_empty(), "{:?}", session.state().requests);
        assert!(matches!(inbox.try_recv(), Ok(OwnerMsg::SelectDrawingTab(id)) if id == first.to_string()), "the next drawing wraps to the first tab");
        assert_eq!(session.state().workspace.layout.active_panel(layer_ui::Panel::Proof), Some(layer_ui::Panel::Proof), "SDR rendition opens the proof panel");
        session.dispatch(UiAction::Invoke { command: CommandId::NewWindow }).unwrap();
        service_window_requests(&mut session, &NoShell, &tabs, &owner).unwrap();
        assert!(session.state().requests.is_empty());
        assert_eq!(session.state().host_error, None, "an unavailable new window is a notice, not a canvas failure");
    }

    #[test]
    fn tab_with_canvas_focus_reaches_the_shared_zen_shortcut() {
        use ctk_runtime::ui::{AppEvent, AppInput, CtkApp, OutcomeOp};
        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }
        for platform in [Platform::Gtk, Platform::Windows] {
            let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], platform,
                Localizer::shared(UiLanguage::English)).unwrap();
            let (owner, inbox) = owner_channel(Arc::new(NoopWaker));
            let sink = crate::capy_app::CapyActionSink::new(owner.clone());
            let mut app = crate::capy_app::CapyCtkApp::new(
                Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
            let change = UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
            let snap = UiSnapshot::from_state(session.state(), change, 0).publish_session(&mut session, change, 0);
            let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
            let _ = app.build_scene([1200., 800.], 1., 0);
            let _ = app.handle_input(AppInput::ContentFocus { now_ns: 1 });
            while inbox.try_recv().is_ok() {}
            let tab = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_TAB, utf8: String::new(), modifiers: Default::default() };
            let zen = |session: &UiSession<DummyRenderer>| session.command(layer_ui::CommandId::ZenMode).selected;
            assert!(!zen(&session));
            for (time, expected) in [(2, true), (3, false)] {
                let outcome = app.handle_input(AppInput::Key { key: tab.clone().into(), input_ns: time, now_ns: time });
                for op in outcome.ops {
                    if let OutcomeOp::Action(action) = op {
                        ctk_runtime::state::ActionSink::send_action(&sink, action);
                    }
                }
                let forwarded = inbox.try_iter().find_map(|msg| match msg {
                    OwnerMsg::Key { key, .. } => Some(key),
                    _ => None,
                }).expect("Tab with canvas focus is forwarded to the shared shortcut map");
                assert!(dispatch_session_key(&mut session, &forwarded, true, None).unwrap().1);
                dispatch_session_key(&mut session, &forwarded, false, None).unwrap();
                assert_eq!(zen(&session), expected, "{platform:?}");
            }
        }
    }

    #[test]
    fn browser_shortcuts_follow_the_keyboard_platform() {
        for (platform, primary_modifier) in [(Platform::Web, ctk::PrimaryModifier::Control), (Platform::WebApple, ctk::PrimaryModifier::Command)] {
            let primary = ctk::KeyModifiers::press_primary(primary_modifier);
            let other = ctk::KeyModifiers {
                ctrl: primary_modifier == ctk::PrimaryModifier::Command, logo: primary_modifier == ctk::PrimaryModifier::Control, primary_modifier, ..Default::default()
            };
            let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], platform, Localizer::shared(UiLanguage::English)).unwrap();
            let layers = |session: &UiSession<DummyRenderer>| session.state().layers.len();
            let initial = layers(&session);
            session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::AddLayer }).unwrap();
            assert_eq!(layers(&session), initial + 1, "{platform:?}");
            let press = |session: &mut UiSession<DummyRenderer>, key: char, modifiers| {
                let press = ctk::KeyPress { keysym: key as u32, utf8: String::new(), modifiers };
                let handled = dispatch_session_key(session, &press, true, None).unwrap().1;
                dispatch_session_key(session, &press, false, None).unwrap();
                handled
            };
            press(&mut session, 'z', other);
            assert_eq!(layers(&session), initial + 1, "{platform:?}");
            assert!(press(&mut session, 'z', primary), "{platform:?}");
            assert_eq!(layers(&session), initial, "{platform:?}");
            assert!(press(&mut session, 'y', primary), "{platform:?}");
            assert_eq!(layers(&session), initial + 1, "{platform:?}");
        }
    }

    #[test]
    fn windows_shortcuts_execute_through_shared_session_without_sticky_modifiers() {
        let localization = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(
            DummyRenderer,
            [1200, 800],
            Platform::Windows,
            localization,
        )
        .unwrap();

        let send_key = |session: &mut UiSession<DummyRenderer>, keysym: u32, mods: ctk::KeyModifiers| {
            let press = ctk::KeyPress {
                keysym,
                utf8: String::new(),
                modifiers: mods,
            };
            let ui_mods = command_modifiers(mods);
            let down = key_press_to_ui_input(&press, true, ui_mods, None).unwrap();
            let up = key_press_to_ui_input(&press, false, layer_ui::Modifiers::default(), None).unwrap();
            let _ = session.input(down).unwrap();
            let _ = session.input(up).unwrap();
        };

        let ctrl = ctk::KeyModifiers {
            ctrl: true,
            ..Default::default()
        };
        let ctrl_shift = ctk::KeyModifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        let none = ctk::KeyModifiers::default();

        let initial_layers = session.state().layers.len();
        send_key(&mut session, b'N' as u32, ctrl_shift);
        assert_eq!(session.state().layers.len(), initial_layers + 1);

        send_key(&mut session, b'z' as u32, ctrl);
        assert_eq!(session.state().layers.len(), initial_layers);

        send_key(&mut session, b'y' as u32, ctrl);
        assert_eq!(session.state().layers.len(), initial_layers + 1);

        let command_enabled = |session: &UiSession<DummyRenderer>, id: layer_ui::CommandId| {
            session
                .state()
                .commands
                .iter()
                .find(|c| c.id == id)
                .is_some_and(|c| c.enabled)
        };

        send_key(&mut session, b'a' as u32, ctrl);
        assert!(command_enabled(&session, layer_ui::CommandId::Deselect));

        send_key(&mut session, b'd' as u32, ctrl);
        assert!(!command_enabled(&session, layer_ui::CommandId::Deselect));

        send_key(&mut session, b'c' as u32, none);
        assert!(command_enabled(&session, layer_ui::CommandId::ApplyTransform));

        send_key(&mut session, 0xff1b, none);
        assert!(!command_enabled(&session, layer_ui::CommandId::ApplyTransform));

        send_key(&mut session, b'c' as u32, none);
        assert!(command_enabled(&session, layer_ui::CommandId::ApplyTransform));

        send_key(&mut session, 0xff0d, none);
        assert!(!command_enabled(&session, layer_ui::CommandId::ApplyTransform));

        send_key(&mut session, b'1' as u32, ctrl);
        assert!((session.state().camera.zoom - 1.0).abs() < 1e-4);

        send_key(&mut session, b'0' as u32, ctrl);
        assert!(session.state().camera.zoom < 1.0);

        send_key(&mut session, b'w' as u32, ctrl);
        assert!(
            session.state().document_file.close_ready
                || layer_ui::pending_close_confirm(&session.state().requests).is_some()
        );
    }

    #[test]
    fn cancelling_an_in_flight_save_reaches_its_writer_and_keeps_the_saved_checkpoint() {
        use std::sync::atomic::Ordering;
        let dir = std::env::var_os("TMPDIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
            .join(format!("capy-cancel-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cancel.capy");
        std::fs::write(&path, b"saved").unwrap();
        let localization = Localizer::shared(UiLanguage::English);
        let location = DocumentLocation { uri: format!("file://{}", path.display()), name: "cancel.capy".into() };
        let mut session = UiSession::from_project_localized(DummyRenderer, layer_ui::new_drawing(64, 64, &localization).unwrap(),
            Some(location), [800, 600], Platform::Gtk, localization).unwrap();
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer }).unwrap();
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SaveDocument }).unwrap();
        let is_save = |r: &layer_ui::HostRequest| matches!(r.kind, layer_ui::HostRequestKind::Document { request: layer_ui::DocumentRequest::Save { .. } });
        let id = session.state().requests.iter().find(|r| is_save(r)).unwrap().id;
        let destination = requests::SaveDestination::existing(session.save_destination_expectation().unwrap());
        let job = AtomicBool::new(false);
        let result = requests::CapturedSave::new(&mut session, id, destination)
            .and_then(|save| pollster::block_on(save.write_async(&job, async |_, cancelled| {
                cancelled.store(true, Ordering::Relaxed);
                Ok(None)
            })));
        assert!(result.is_err(), "the writer stops on the job's own token");
        requests::finish_save(&mut session, id, result, &job).unwrap();
        assert!(!session.state().requests.iter().any(is_save));
        assert!(session.state().document_file.modified, "a cancelled save never advances the saved checkpoint");
        assert!(session.state().host_error.is_none(), "cancellation is not a failure");
        assert_eq!(std::fs::read(&path).unwrap(), b"saved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_remote_media_key_binds_to_a_shortcut_and_runs_it() {
        use layer_ui::{CommandId, PreferenceAction};
        let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk,
            Localizer::shared(UiLanguage::English)).unwrap();
        let key = |keysym| ctk::KeyPress { keysym, utf8: String::new(), modifiers: Default::default() };
        session.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts }).unwrap();
        session.dispatch(UiAction::Preferences { action: PreferenceAction::BeginShortcut { id: CommandId::Undo.shortcut_id() } }).unwrap();
        dispatch_session_key(&mut session, &key(0x1008ff14), true, None).expect("the play key reaches the session");
        session.dispatch(UiAction::Preferences { action: PreferenceAction::ConfirmShortcut { replace: true } }).unwrap();
        session.dispatch(UiAction::CloseSettings).unwrap();
        assert!(session.state().settings.shortcuts[&CommandId::Undo.shortcut_id()].iter().any(|chord| chord.key == "mediaplaypause"));
        session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        assert!(session.command(CommandId::Undo).enabled && !session.command(CommandId::Redo).enabled);
        for keysym in [0x1008ff14, 0x1008ff31] {
            for pressed in [true, false] {
                dispatch_session_key(&mut session, &key(keysym), pressed, None).expect("play and pause reach the session");
            }
        }
        assert!(session.command(CommandId::Redo).enabled, "a remote's play key undoes");
        for keysym in [0x1008ff11, 0x1008ff12, 0x1008ff13, 0x1008ff16, 0x1008ff17] {
            let Some(layer_ui::UiInput::Key { key, .. }) = key_press_to_ui_input(&key(keysym), true, Default::default(), None) else { panic!("{keysym:#x} is dropped") };
            assert!(layer_ui::KeyChord::new(&key, Default::default()).validate().is_ok(), "{keysym:#x} -> {key}");
        }
    }

    #[test]
    fn mob_2_only_a_move_between_foreground_and_background_suspends_or_resumes_the_workspace() {
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden, Inactive, Suspended};
        let moves = [(false, Inactive), (false, Hidden), (true, Suspended), (true, Inactive), (true, Active), (false, Suspended)];
        assert_eq!(moves.map(|(backgrounded, state)| super::background_change(backgrounded, state)), [None, Some(true), None, Some(false), Some(false), Some(true)]);
    }

    fn turn_until(owner: &mut super::fixture::OwnerFixture, what: &str, done: &dyn Fn(&OwnerRuntime) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !done(owner.runtime()) {
            assert!(std::time::Instant::now() < deadline, "{what} never happened, error {:?}", owner.runtime().session.state().host_error);
            owner.turn();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn mob_2_a_backgrounded_window_checkpoints_its_drawings_and_suspends_its_workspace_until_it_returns() {
        use ctk_runtime::lifecycle::Lifecycle;
        let dir = std::env::temp_dir().join(format!("capy-owner-background-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut owner = super::fixture::OwnerFixture::released(Platform::Android, roots);
        let recovery_idle = |runtime: &OwnerRuntime| runtime.recovery.as_ref().and_then(|recovery| recovery.checkpoint_due());
        turn_until(&mut owner, "the workspace and recovery open", &|runtime| !runtime.session.workspace_read_only() && recovery_idle(runtime).is_some());
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Hidden)));
        owner.deliver();
        let runtime = owner.runtime();
        assert!(runtime.session.workspace_read_only(), "a backgrounded window suspends its workspace store");
        assert!(recovery_idle(runtime).is_none_or(|due| due <= web_time::Instant::now()), "a backgrounded window checkpoints its drawings now");
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Suspended)));
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Inactive)));
        turn_until(&mut owner, "the workspace resumes in the foreground", &|runtime| !runtime.session.workspace_read_only());
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drawing_opened_from_another_app_while_the_window_is_in_the_background_opens_when_it_returns() {
        use ctk_runtime::lifecycle::Lifecycle;
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let dir = std::env::temp_dir().join(format!("capy-owner-background-open-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = dir.join("Harbor.capy");
        std::fs::write(&shared, include_bytes!("../../layer-core/tests/compat/1.0.15/app-preview.capy")).unwrap();
        let mut owner = super::fixture::OwnerFixture::released_detached(Platform::Ios, roots);
        turn_until(&mut owner, "the workspace opens", &|runtime| !runtime.session.workspace_read_only());
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        for state in [Lifecycle::Inactive, Lifecycle::Hidden, Lifecycle::Suspended] {
            owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(state)));
        }
        turn_until(&mut owner, "the workspace suspends", &|runtime| runtime.session.workspace_read_only());
        owner.send(OwnerMsg::OpenFiles(vec![FileHandle::local(shared.clone())]));
        owner.deliver();
        for state in [Lifecycle::Inactive, Lifecycle::Active] {
            owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(state)));
        }
        turn_until(&mut owner, "the shared drawing opens", &|runtime| {
            runtime.session.state().document_file.location.as_ref().is_some_and(|location| location.name == "Harbor.capy")
        });
        assert_eq!(owner.runtime().session.state().host_error, None);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[derive(Default)]
    struct HeldChooser {
        inner: ctk_runtime::services::UnsupportedServices,
        held: Mutex<Vec<ctk_runtime::services::Completion<ctk_runtime::services::FileChoice>>>,
        clipboard: Mutex<Option<ctk_runtime::services::DataPayload>>,
    }

    impl ctk_runtime::services::PlatformServices for HeldChooser {
        fn choose_files(&self, _: ctk_runtime::services::FileChooserRequest, done: ctk_runtime::services::Completion<ctk_runtime::services::FileChoice>) -> ctk_runtime::services::Pending {
            self.held.lock().unwrap().push(done);
            ctk_runtime::services::Pending::done()
        }
        fn clipboard_kinds(&self, source: ctk_runtime::services::ClipboardSource) -> ctk_runtime::services::DataKinds {
            use ctk_runtime::services::DataKinds;
            match self.clipboard.lock().unwrap().as_ref() {
                Some(payload) => {
                    let mut kinds = DataKinds::default();
                    if !payload.files.is_empty() { kinds = kinds | DataKinds::FILES; }
                    if payload.png.is_some() { kinds = kinds | DataKinds::PNG; }
                    kinds
                }
                None => self.inner.clipboard_kinds(source),
            }
        }
        fn read_clipboard(&self, source: ctk_runtime::services::ClipboardSource, accept: ctk_runtime::services::DataKinds, done: ctk_runtime::services::Completion<Option<ctk_runtime::services::DataPayload>>) -> ctk_runtime::services::Pending {
            match self.clipboard.lock().unwrap().clone() {
                Some(payload) => {
                    done(Ok(Some(payload)));
                    ctk_runtime::services::Pending::done()
                }
                None => self.inner.read_clipboard(source, accept, done),
            }
        }
        fn write_clipboard(&self, source: ctk_runtime::services::ClipboardSource, payload: ctk_runtime::services::DataPayload, done: ctk_runtime::services::Completion<()>) {
            self.inner.write_clipboard(source, payload, done);
        }
        fn capabilities(&self) -> ctk_runtime::services::ServiceCapabilities {
            ctk_runtime::services::ServiceCapabilities { folder_picker: true, ..Default::default() }
        }
        fn system_settings(&self) -> &ctk_runtime::services::SystemSettingsSource { self.inner.system_settings() }
    }

    #[test]
    fn a_folder_added_while_the_window_is_hidden_is_written_to_the_settings_file_and_listed_after_relaunch() {
        use ctk_runtime::lifecycle::Lifecycle;
        use layer_ui::gallery::{FolderRole, GalleryAction};
        let dir = std::env::temp_dir().join(format!("capy-owner-added-folder-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        let chosen = dir.join("Projects").join("Comics");
        std::fs::create_dir_all(&chosen).unwrap();
        let chooser = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::released_with(Platform::Android, roots.clone(), chooser.clone());
        assert!(settle_until(&mut owner, |owner| !owner.runtime().session.workspace_read_only() && owner.runtime().gallery.state.listed),
            "the workspace and gallery open");
        owner.dispatch(UiAction::Gallery { action: GalleryAction::AddFolder });
        assert!(settle_until(&mut owner, |_| !chooser.held.lock().unwrap().is_empty()), "the folder picker is requested");
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Hidden)));
        assert!(settle_until(&mut owner, |owner| owner.runtime().workspaces.as_ref().is_some_and(WorkspaceController::suspend_settled)),
            "the hidden window releases its workspace while the picker covers it");
        let choose = chooser.held.lock().unwrap().remove(0);
        choose(Ok(ctk_runtime::services::FileChoice::Selected(vec![ctk_runtime::services::FileHandle::local(chosen.clone())])));
        let saved = || std::fs::read_to_string(roots.settings()).map(|text| layer_ui::Settings::restore(&text).gallery_added_folders).unwrap_or_default();
        assert!(settle_until(&mut owner, |_| saved().len() == 1), "the chosen folder reaches the settings file before the window returns");
        assert_eq!(saved()[0].label, "Comics");
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Active)));
        assert!(settle_until(&mut owner, |owner| !owner.runtime().session.workspace_read_only()), "the window returns");
        drop(owner);
        let mut relaunched = super::fixture::OwnerFixture::released_with(Platform::Android, roots.clone(), chooser.clone());
        assert!(settle_until(&mut relaunched, |owner| owner.runtime().gallery.state.folders.iter()
            .any(|folder| folder.role == FolderRole::Custom && folder.id == saved()[0].id)),
            "a relaunch lists the added folder");
        drop(relaunched);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn published_enabled(owner: &super::fixture::OwnerFixture, command: layer_ui::CommandId) -> Option<bool> {
        let snapshot = owner.runtime().shared.model.snapshot.load_full();
        snapshot.as_ref().as_ref()?.commands.iter().find(|state| state.id == command).map(|state| state.enabled)
    }

    #[test]
    fn a_chooser_cancelled_while_the_window_is_hidden_leaves_the_published_drawing_tools_enabled_on_return() {
        use ctk_runtime::lifecycle::Lifecycle;
        use layer_ui::CommandId;
        let dir = std::env::temp_dir().join(format!("capy-owner-chooser-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let chooser = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::released_with(Platform::Android, layer_host::StorageRoots::within(&dir), chooser.clone());
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert!(settle_until(&mut owner, |owner| !owner.runtime().session.workspace_read_only() && published_enabled(owner, CommandId::Pencil) == Some(true)),
            "the drawing tools start enabled");
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        assert!(settle_until(&mut owner, |_| !chooser.held.lock().unwrap().is_empty()), "the chooser is requested");
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Hidden)));
        owner.turn();
        let cancel = chooser.held.lock().unwrap().remove(0);
        cancel(Ok(ctk_runtime::services::FileChoice::Cancelled));
        owner.turn();
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Active)));
        assert!(settle_until(&mut owner, |owner| !owner.runtime().session.workspace_read_only() && owner.pending_requests() == 0),
            "the window returns with the chooser answered");
        for _ in 0..4 { owner.turn(); }
        assert_eq!(published_enabled(&owner, CommandId::Pencil), Some(true));
        let footer = &owner.runtime().snapshot.document.layer_tools.footer;
        assert!(footer.iter().any(|slot| slot.button == layer_ui::LayerFooterButton::NewLayer && slot.item.enabled), "New layer returns with the tools");
        assert_eq!(footer, &owner.runtime().session.state().layer_tools.footer);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_brush_pack_picker_returning_while_hidden_imports_once_after_resume() {
        use ctk_runtime::lifecycle::Lifecycle;
        use ctk_runtime::services::{FileChoice, FileHandle};
        use layer_core::DefaultBrushPreset;
        use layer_ui::brush_library::BrushLibraryAction;
        use layer_ui::brush_pack::{BrushArchiveKind, BrushArchiveManifest, PackBrush, PortableBrushRef};
        use layer_ui::ResolvedLibrary;

        let dir = std::env::temp_dir().join(format!("capy-owner-android-brush-import-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        manifest.name = Some("Android Picker Pack".into());
        manifest.brushes.push(PackBrush {
            uid: layer_core::PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::GPen),
            name: "Picker Ink".into(),
            set: None,
            settings: Default::default(),
            colors: Default::default(),
            curves: Default::default(),
            tip: None,
            second_tip: None,
            texture: None,
            brush_type: None,
            options: None,
            meta: None,
        });
        let mut pack_bytes = Vec::new();
        layer_host::brush_files::write_capybrushes(&mut pack_bytes, &manifest.into_pack().unwrap(), |_, _| Err(layer_ui::BrushImportRefusal::MissingAsset)).unwrap();
        let pack_path = dir.join("picker.capybrushes");
        std::fs::write(&pack_path, &pack_bytes).unwrap();

        let chooser = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::released_with(Platform::Android, layer_host::StorageRoots::within(&dir), chooser.clone());
        assert!(settle_until(&mut owner, |o| !o.runtime().session.workspace_read_only()));

        owner.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RequestImport });
        assert!(settle_until(&mut owner, |_| !chooser.held.lock().unwrap().is_empty()));

        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Hidden)));
        assert!(settle_until(&mut owner, |o| o.runtime().workspaces.as_ref().is_some_and(WorkspaceController::suspend_settled)));
        assert_eq!(owner.runtime().session.workspace_access(), layer_ui::WorkspaceAccess::Checking);

        let choose = chooser.held.lock().unwrap().remove(0);
        choose(Ok(FileChoice::Selected(vec![FileHandle::local(pack_path)])));
        assert!(settle_until(&mut owner, |o| o.runtime().session.has_queued_brush_input() && o.pending_requests() == 0));
        assert!(owner.runtime().session.state().notice.is_none());

        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Active)));
        let pack_count = |o: &super::fixture::OwnerFixture| {
            let tools = &o.runtime().session.editing_state().tools;
            let resolved = ResolvedLibrary::of(tools);
            resolved.all_sets().iter().filter(|&&s| s.is_own() && resolved.set_label(tools, s, o.runtime().session.localization()).as_ref() == "Android Picker Pack").count()
        };
        assert!(settle_until(&mut owner, |o| !o.runtime().session.workspace_read_only() && pack_count(o) == 1));
        assert_eq!(pack_count(&owner), 1);
        assert_eq!(owner.pending_requests(), 0);
        assert!(owner.runtime().session.state().notice.as_ref().is_none_or(|n| !n.text.contains("ownership")));

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelling_an_open_in_progress_closes_it_without_an_error() {
        use layer_ui::CommandId;
        let dir = std::env::temp_dir().join(format!("capy-owner-open-cancel-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Harbor.capy");
        std::fs::write(&file, include_bytes!("../../layer-core/tests/compat/1.0.15/app-preview.capy")).unwrap();
        let chooser = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::with_platform([1200, 800], None, chooser.clone());
        let drawing = owner.runtime().session.engine().document().artwork.id;
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        assert!(settle_until(&mut owner, |_| !chooser.held.lock().unwrap().is_empty()), "the chooser is requested");
        owner.hold_lane("capy-file-requests", true);
        let choose = chooser.held.lock().unwrap().remove(0);
        choose(Ok(ctk_runtime::services::FileChoice::Selected(vec![FileHandle::local(file)])));
        let progress = |owner: &super::fixture::OwnerFixture| owner.runtime().requests.progress(owner.runtime().drawing_tabs.selected());
        assert!(settle_until(&mut owner, |owner| progress(owner).is_some()), "the open shows its progress");
        owner.send(OwnerMsg::CancelRequest(progress(&owner).unwrap().job));
        owner.hold_lane("capy-file-requests", false);
        assert!(settle_until(&mut owner, |owner| owner.pending_requests() == 0 && progress(owner).is_none()), "the cancelled open settles");
        assert_eq!(owner.host_error(), None);
        assert_eq!(owner.runtime().session.engine().document().artwork.id, drawing, "the cancelled drawing is not opened");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn settings_fixture() -> (std::path::PathBuf, layer_host::StorageRoots, super::fixture::OwnerFixture) {
        let dir = std::env::temp_dir().join(format!("capy-owner-settings-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut owner = super::fixture::OwnerFixture::with_storage([1200, 800], Some(roots.clone()));
        owner.turn();
        (dir, roots, owner)
    }

    fn saved_theme(roots: &layer_host::StorageRoots) -> Option<layer_ui::Theme> {
        layer_ui::Settings::restore(&layer_host::storage::read_saved_settings(&roots.settings()).unwrap()).theme
    }

    #[test]
    fn two_windows_keep_each_others_settings_and_reload_when_activated() {
        use layer_ui::{KeyChord, Modifiers, PreferenceAction, Settings, SettingsPage, Theme};
        let dir = std::env::temp_dir().join(format!("capy-two-windows-settings-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut a = super::fixture::OwnerFixture::with_storage([1200, 800], Some(roots.clone()));
        let mut b = super::fixture::OwnerFixture::with_storage([1200, 800], Some(roots.clone()));
        a.turn();
        b.turn();

        let chord = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });
        a.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts });
        a.dispatch(UiAction::Preferences { action: PreferenceAction::BeginShortcut { id: "command.Brush".into() } });
        a.dispatch(UiAction::Preferences { action: PreferenceAction::RecordShortcut { chord: chord.clone() } });
        a.dispatch(UiAction::Preferences { action: PreferenceAction::ConfirmShortcut { replace: true } });
        a.finish_host_requests(|_| {});
        let after_a = Settings::restore(&layer_host::storage::read_saved_settings(&roots.settings()).unwrap());
        assert_eq!(after_a.shortcuts.get("command.Brush"), Some(&vec![chord.clone()]), "window A saved its key");

        b.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) });
        b.finish_host_requests(|_| {});

        let saved = Settings::restore(&layer_host::storage::read_saved_settings(&roots.settings()).unwrap());
        assert_eq!(saved.theme, Some(Theme::Dark), "window B's theme is saved");
        assert_eq!(saved.shortcuts.get("command.Brush"), Some(&vec![chord.clone()]), "window A's key survives window B's save");
        assert_eq!(b.state().settings.shortcuts.get("command.Brush"), Some(&vec![chord.clone()]), "window B adopts the merged shortcuts");

        let half_recorded = KeyChord::new("j", Modifiers { command: false, shift: true, alt: true });
        a.dispatch(UiAction::Preferences { action: PreferenceAction::BeginShortcut { id: "command.Eraser".into() } });
        a.dispatch(UiAction::Preferences { action: PreferenceAction::RecordShortcut { chord: half_recorded.clone() } });
        a.turn();
        let disk_before_reload = std::fs::read(roots.settings()).unwrap();

        a.hold_storage(true);
        a.send(OwnerMsg::WindowActivated);
        a.turn();
        assert_eq!(a.state().settings.theme, None, "window activation reloads on the worker lane, not the UI thread");
        assert!(a.host_requests_busy(), "reload waits on the file worker");
        a.hold_storage(false);
        a.finish_host_requests(|_| {});
        assert_eq!(a.state().settings.theme, Some(Theme::Dark), "window A picks up window B's theme when activated");
        assert_eq!(a.state().settings.shortcuts.get("command.Brush"), Some(&vec![chord.clone()]));
        assert_eq!(std::fs::read(roots.settings()).unwrap(), disk_before_reload, "reloading on activation never writes the file");
        assert!(a.state().settings_open && a.state().preferences.page == SettingsPage::Shortcuts, "reloading keeps Preferences open on its page");
        assert_eq!(a.state().preferences.capture.as_ref().and_then(|c| c.chord.as_ref()), Some(&half_recorded), "reloading keeps a half-recorded key");

        a.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) });
        a.finish_host_requests(|_| {});
        b.send(OwnerMsg::WindowActivated);
        b.finish_host_requests(|_| {});
        assert_eq!(b.state().settings.theme, Some(Theme::Light), "window B picks up window A's later theme change");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_settings_save_keeps_the_existing_file_and_reports_the_save_error() {
        use layer_ui::{KeyChord, Modifiers, PreferenceAction, Settings, SettingsPage, Theme};
        let dir = std::env::temp_dir().join(format!("capy-oversized-settings-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        std::fs::create_dir_all(roots.settings().parent().unwrap()).unwrap();

        let base = Settings { theme: Some(Theme::Dark), ..Default::default() };
        let mut raw = serde_json::to_value(&base).unwrap();
        let probe = serde_json::to_string_pretty(&raw).unwrap();
        let pad_len = Settings::MAX_FILE_BYTES - probe.len() - 32;
        raw["pad"] = serde_json::Value::String("x".repeat(pad_len));
        let original = serde_json::to_string_pretty(&raw).unwrap();
        assert!(original.len() <= Settings::MAX_FILE_BYTES && original.len() + 64 > Settings::MAX_FILE_BYTES);
        std::fs::write(roots.settings(), &original).unwrap();

        let mut owner = super::fixture::OwnerFixture::with_storage([1200, 800], Some(roots.clone()));
        owner.turn();
        assert_eq!(owner.state().settings.theme, Some(Theme::Dark));

        let chord = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });
        owner.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts });
        owner.dispatch(UiAction::Preferences { action: PreferenceAction::BeginShortcut { id: "command.Brush".into() } });
        owner.dispatch(UiAction::Preferences { action: PreferenceAction::RecordShortcut { chord } });
        owner.dispatch(UiAction::Preferences { action: PreferenceAction::ConfirmShortcut { replace: true } });
        owner.finish_host_requests(|_| {});

        assert_eq!((owner.pending_requests(), owner.host_error()), (0, None));
        let notice = owner.notice().expect("oversized save shows the save error notice");
        assert!(notice.contains("Cannot save preferences"), "unexpected notice: {notice}");
        assert_eq!(std::fs::read_to_string(roots.settings()).unwrap(), original, "existing settings file stays intact");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_change_reaches_the_snapshot_when_a_workspace_tick_follows() {
        let language_choice = |lang: layer_ui::UiLanguage| {
            layer_ui::UiLanguage::ALL.iter().position(|shipped| *shipped == lang).unwrap() as u32 + 1
        };
        let edit_language = |lang: layer_ui::UiLanguage| UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::Language,
                value: layer_ui::PreferenceValue::Choice(language_choice(lang)),
            },
        };
        for sync_dispatch in [false, true] {
            let dir = std::env::temp_dir().join(format!("capy-owner-lang-ws-{}", layer_core::PortableId::random()));
            let roots = layer_host::StorageRoots::within(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let mut owner = super::fixture::OwnerFixture::released(Platform::Gtk, roots);
            let deadline = Instant::now() + Duration::from_secs(10);
            while owner.runtime().workspaces.as_ref().is_some_and(WorkspaceController::regaining_ownership) {
                assert!(Instant::now() < deadline, "workspace startup never finished");
                owner.turn();
                std::thread::sleep(Duration::from_millis(2));
            }
            owner.settle(16);
            owner.finish_host_requests(|_| {});
            owner.hold_storage(true);
            owner.dispatch(edit_language(layer_ui::UiLanguage::German));
            while owner.runtime().snapshot.settings.localization.language() != layer_ui::UiLanguage::German {
                assert!(Instant::now() < deadline, "sync={sync_dispatch}: German localization never published");
                owner.deliver();
                std::thread::sleep(Duration::from_millis(2));
            }
            let _ = owner.ui_messages();
            let relabeled_without_a_tick = owner.app_mut().rt.workspaces.as_mut().unwrap().set_localization(Localizer::shared(layer_ui::UiLanguage::French));
            assert!(relabeled_without_a_tick, "sync={sync_dispatch}: the workspace controller must have work pending before the dispatch");

            let french = edit_language(layer_ui::UiLanguage::French);
            if sync_dispatch {
                let (tx, rx) = mpsc::channel();
                owner.send(OwnerMsg::Dispatch(french, tx));
                owner.turn();
                assert_eq!(rx.try_recv().unwrap(), Ok(()));
            } else {
                owner.dispatch(french);
                owner.turn();
            }

            let snapshots: Vec<_> = owner.ui_messages().into_iter().filter_map(|msg| match msg {
                UiMsg::Snapshot(snap) => Some(snap),
                _ => None,
            }).collect();
            assert!(!snapshots.is_empty(), "sync={sync_dispatch}: expected a published snapshot");
            for snap in &snapshots {
                assert_eq!(
                    snap.settings.settings.language,
                    layer_ui::LanguagePreference::Explicit(layer_ui::UiLanguage::French),
                    "sync={sync_dispatch}: published snapshot must not carry stale language",
                );
            }
            assert!(
                snapshots.iter().any(|snap| (snap.change.regions & layer_ui::regions::SETTINGS) != 0),
                "sync={sync_dispatch}: published snapshot must carry regions::SETTINGS",
            );
            assert!(
                snapshots.iter().any(|snap| (snap.change.regions & layer_ui::regions::COMMANDS) != 0),
                "sync={sync_dispatch}: workspace tick must have fired during dispatch",
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn panel_tabs_keep_their_names_when_the_theme_or_language_changes() {
        use layer_ui::{PreferenceAction, PreferenceId, PreferenceValue, Theme};
        let mut owner = super::fixture::OwnerFixture::new([1440, 900]);
        owner.settle(32);
        let named = |owner: &super::fixture::OwnerFixture| owner.runtime().snapshot.layout_input.resolve([1440., 900.]).groups.iter()
            .map(|group| (group.panels.clone(), group.tab_presentations.iter().map(|tab| tab.show_name).collect::<Vec<_>>())).collect::<Vec<_>>();
        let first = named(&owner);
        assert!(first.iter().any(|(_, names)| names.contains(&true)), "the desktop layout shows tab names: {first:?}");
        for action in [
            UiAction::SetTheme { theme: Some(Theme::Dark) },
            UiAction::SetTheme { theme: Some(Theme::Light) },
            UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::Language, value: PreferenceValue::Choice(2) } },
        ] {
            let change = format!("{action:?}");
            owner.dispatch(action);
            owner.settle(32);
            assert_eq!(named(&owner), first, "after {change}");
        }
    }

    #[test]
    fn a_failed_settings_save_raises_a_notice_and_leaves_the_canvas_live() {
        use layer_ui::Theme;
        let (dir, roots, mut owner) = settings_fixture();
        std::fs::write(&roots.config, b"a file where the settings folder belongs").unwrap();
        owner.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) });
        owner.finish_host_requests(|_| {});
        assert_eq!((owner.pending_requests(), owner.host_error()), (0, None), "a failed save is a notice, not a canvas failure");
        assert!(!owner.canvas_stopped());
        std::fs::remove_file(&roots.config).unwrap();
        owner.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) });
        owner.finish_host_requests(|_| {});
        assert_eq!(saved_theme(&roots), Some(Theme::Light));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_latest_of_several_pending_settings_saves_is_the_one_kept() {
        use layer_ui::Theme;
        let (dir, roots, mut owner) = settings_fixture();
        owner.hold_storage(true);
        for theme in [Theme::Dark, Theme::Light, Theme::Dark, Theme::Light, Theme::Dark] {
            owner.dispatch(UiAction::SetTheme { theme: Some(theme) });
            owner.turn();
        }
        owner.hold_storage(false);
        owner.finish_host_requests(|_| {});
        assert_eq!(saved_theme(&roots), Some(Theme::Dark));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn act2_help_links_open_through_the_platform_service() {
        use ctk_runtime::services::*;
        struct Browser { opened: Arc<Mutex<Vec<String>>>, unsupported: UnsupportedServices }
        impl PlatformServices for Browser {
            fn choose_files(&self, _: FileChooserRequest, _: Completion<FileChoice>) -> Pending { unreachable!() }
            fn clipboard_kinds(&self, _: ClipboardSource) -> DataKinds { unreachable!() }
            fn read_clipboard(&self, _: ClipboardSource, _: DataKinds, _: Completion<Option<DataPayload>>) -> Pending { unreachable!() }
            fn write_clipboard(&self, _: ClipboardSource, _: DataPayload, _: Completion<()>) { unreachable!() }
            fn open_uri(&self, uri: &str, done: Completion<()>) {
                self.opened.lock().unwrap().push(uri.to_owned());
                complete_on_worker(done, || Ok(()));
            }
            fn system_settings(&self) -> &SystemSettingsSource { self.unsupported.system_settings() }
        }
        let opened = Arc::new(Mutex::default());
        let platform = Browser { opened: opened.clone(), unsupported: UnsupportedServices::default() };
        let mut owner = super::fixture::OwnerFixture::with_platform([1200, 800], None, Arc::new(platform));
        owner.turn();
        for command in [layer_ui::CommandId::Website, layer_ui::CommandId::SourceCode] {
            owner.dispatch(UiAction::Invoke { command });
            owner.finish_host_requests(|_| {});
        }
        assert_eq!(*opened.lock().unwrap(), ["https://capycanvas.art/", "https://github.com/capyatelier/capycanvas"]);
        assert_eq!((owner.pending_requests(), owner.host_error()), (0, None));
    }

    #[test]
    fn act2_a_device_without_link_opening_reports_the_failure() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Website });
        owner.finish_host_requests(|_| {});
        assert_eq!(owner.pending_requests(), 0);
        assert_eq!(owner.host_error(), None, "a link that cannot open is a notice, not a canvas failure");
    }

    #[test]
    fn mob_2_a_backgrounded_process_ends_its_background_hold_only_after_the_last_settings_write() {
        let (dir, roots, mut owner) = settings_fixture();
        let ended = Arc::new(AtomicBool::new(false));
        let hold = |owner: &super::fixture::OwnerFixture| {
            let ended = Arc::clone(&ended);
            owner.background().hold(Box::new(move || ended.store(true, Ordering::SeqCst)));
        };
        let settle = |owner: &mut super::fixture::OwnerFixture, why: &str| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !ended.load(Ordering::SeqCst) {
                assert!(std::time::Instant::now() < deadline, "{why}");
                owner.turn();
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        owner.hold_storage(true);
        owner.dispatch(UiAction::SetTheme { theme: Some(layer_ui::Theme::Dark) });
        owner.turn();
        hold(&owner);
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Suspended)));
        for _ in 0..8 {
            owner.turn();
            assert!(!ended.load(Ordering::SeqCst), "the background hold stays while the settings write is held");
        }
        owner.hold_storage(false);
        settle(&mut owner, "the hold ends once the write and the recovery checkpoint are done");
        assert_eq!(saved_theme(&roots), Some(layer_ui::Theme::Dark));
        ended.store(false, Ordering::SeqCst);
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Active)));
        owner.turn();
        hold(&owner);
        owner.turn();
        assert!(!ended.load(Ordering::SeqCst), "a foreground process keeps a later hold until it goes to the background");
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Suspended)));
        settle(&mut owner, "the hold ends once the next background checkpoint is done");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn act15_a_window_close_dismisses_a_page_presented_dialog_before_it_closes_the_window() {
        for (viewport, page) in [([360, 640], true), ([1200, 800], false)] {
            let mut owner = super::fixture::OwnerFixture::new(viewport);
            assert_eq!(owner.session().phone_layout().is_some(), page);
            owner.dispatch(UiAction::OpenSettings { page: layer_ui::SettingsPage::Appearance });
            owner.turn();
            assert!(owner.state().settings_open);
            owner.send(OwnerMsg::WindowCloseRequested);
            for _ in 0..4 { owner.turn(); }
            assert_eq!(owner.state().settings_open, !page, "{viewport:?}");
            assert_eq!(owner.closing(), !page, "{viewport:?}");
            owner.send(OwnerMsg::WindowCloseRequested);
            assert!(settle_until(&mut owner, |owner| owner.closing()), "{viewport:?}: the next close closes the window");
        }
    }

    #[test]
    fn a_bench_brush_reset_returns_a_resized_brush_to_its_stock_size_without_asking() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        let preset = owner.session().state().brush.preset;
        let stock = layer_core::DefaultBrushPreset::ALL.iter().find(|p| **p as u32 == preset).map(|p| layer_core::default_brush(*p).diameter).unwrap();
        owner.dispatch(UiAction::SetBrushSize { value: stock + 40.0 });
        owner.settle(16);
        assert_eq!(owner.session().state().brush.diameter, stock + 40.0);
        let (reply, reset) = mpsc::channel();
        owner.send(OwnerMsg::BenchResetBrushes(reply));
        owner.settle(16);
        assert_eq!(reset.try_recv().unwrap(), Ok(()));
        assert_eq!(owner.session().state().brush.diameter, stock, "the reset applies without a confirmation");
    }

    #[test]
    fn a_bench_quit_closes_the_window_without_waiting_for_held_writes() {
        let (dir, _roots, mut owner) = settings_fixture();
        owner.hold_storage(true);
        owner.dispatch(UiAction::SetTheme { theme: Some(layer_ui::Theme::Dark) });
        owner.turn();
        owner.send(OwnerMsg::BenchQuit);
        owner.turn();
        assert!(owner.closing(), "the bench closes the window while a write is held");
        owner.hold_storage(false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_the_window_waits_for_the_last_settings_write() {
        use layer_ui::Theme;
        let (dir, roots, mut owner) = settings_fixture();
        owner.hold_storage(true);
        owner.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) });
        owner.turn();
        owner.send(OwnerMsg::RequestClose);
        for _ in 0..8 {
            owner.turn();
            assert!(!owner.closing(), "the window does not start closing while a settings write is held");
        }
        owner.hold_storage(false);
        owner.finish_host_requests(|owner| if owner.closing() {
            assert_eq!(saved_theme(&roots), Some(Theme::Dark), "the window starts closing only after the settings are written");
        });
        owner.turn();
        assert!(owner.closing(), "the queued close goes ahead once the write is done");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_follows_the_system_languages_unless_the_saved_settings_choose_one() {
        let explicit = br#"{"language":{"Explicit":"en"}}"#.to_vec();
        for (saved, languages, expected) in [
            (None, vec!["ja-JP", "en-US"], UiLanguage::Japanese),
            (None, vec!["xx-XX", "zh_TW.UTF-8"], UiLanguage::TraditionalChinese),
            (None, vec![], UiLanguage::English),
            (Some(explicit), vec!["ja-JP"], UiLanguage::English),
        ] {
            let dir = std::env::temp_dir().join(format!("capy-launch-language-{}", layer_core::PortableId::random()));
            let roots = layer_host::StorageRoots::within(&dir);
            if let Some(saved) = &saved {
                std::fs::create_dir_all(roots.settings().parent().unwrap()).unwrap();
                std::fs::write(roots.settings(), saved).unwrap();
            }
            let system = ctk_runtime::services::SystemSettings { languages: languages.iter().map(|tag| (*tag).to_owned()).collect(), ..Default::default() };
            let owner = super::fixture::OwnerFixture::launch([1200, 800], Some(roots), system);
            assert_eq!(owner.language(), expected, "{languages:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn choosing_a_language_republishes_every_label_in_that_language_without_relaunching() {
        use layer_ui::{LanguagePreference, PreferenceAction, PreferenceId, PreferenceValue, localization::SHIPPED_LANGUAGES};
        let labels = |commands: &[layer_ui::CommandState]| commands.iter().map(|command| (command.id, command.label.clone())).collect::<Vec<_>>();
        let expected = |language: UiLanguage| {
            let session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk, Localizer::shared(language)).unwrap();
            labels(&session.state().commands)
        };
        let mut owner = super::fixture::OwnerFixture::launch([1200, 800], None, Default::default());
        assert_eq!(owner.language(), UiLanguage::English);
        for (preference, language) in [
            (LanguagePreference::Explicit(UiLanguage::Japanese), UiLanguage::Japanese),
            (LanguagePreference::Explicit(UiLanguage::Thai), UiLanguage::Thai),
            (LanguagePreference::System, UiLanguage::Korean),
        ] {
            let action = match preference {
                LanguagePreference::Explicit(language) => {
                    let index = SHIPPED_LANGUAGES.iter().position(|shipped| *shipped == language).unwrap() as u32 + 1;
                    PreferenceAction::Edit { id: PreferenceId::Language, value: PreferenceValue::Choice(index) }
                }
                LanguagePreference::System => {
                    owner.publish_system_settings(ctk_runtime::services::SystemSettings { languages: vec!["ko-KR".into()], ..Default::default() });
                    PreferenceAction::Reset { id: PreferenceId::Language }
                }
            };
            owner.dispatch(UiAction::Preferences { action });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let published = loop {
                owner.turn();
                let snapshot = owner.ui.try_iter().filter_map(|message| match message { UiMsg::Snapshot(snapshot) => Some(snapshot), _ => None })
                    .filter(|snapshot| snapshot.settings.localization.language() == language).last();
                if let Some(snapshot) = snapshot { break snapshot; }
                assert!(std::time::Instant::now() < deadline, "{language:?} was never published");
                std::thread::sleep(std::time::Duration::from_millis(1));
            };
            assert_eq!(owner.language(), language);
            assert_eq!(labels(&published.commands), expected(language), "{language:?}");
        }
    }

    #[test]
    fn the_capture_language_key_shows_each_next_language_live_and_keeps_it_over_system_changes() {
        let mut owner = super::fixture::OwnerFixture::launch([1200, 800], None, Default::default());
        let published = |owner: &mut super::fixture::OwnerFixture, language: UiLanguage| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                owner.turn();
                let shown = owner.ui.try_iter().filter_map(|message| match message { UiMsg::Snapshot(snapshot) => Some(snapshot), _ => None })
                    .any(|snapshot| snapshot.settings.localization.language() == language);
                if shown { break; }
                assert!(std::time::Instant::now() < deadline, "{language:?} was never published");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(owner.language(), language);
        };
        let chord = ctk::KeyModifiers { ctrl: true, alt: true, shift: true, ..Default::default() };
        let mut language = UiLanguage::English;
        for _ in 0..3 {
            language = crate::capy_app::next_shipped_language(language);
            owner.key_with(0x6c, "l", true, chord);
            owner.key_with(0x6c, "l", false, chord);
            published(&mut owner, language);
        }
        owner.publish_system_settings(ctk_runtime::services::SystemSettings { languages: vec!["ko-KR".into()], ..Default::default() });
        for _ in 0..20 { owner.turn(); }
        assert_eq!(owner.language(), language);
    }

    #[test]
    fn a_live_language_change_relabels_the_workspace_switcher_in_the_snapshot_that_shows_it() {
        let dir = std::env::temp_dir().join(format!("capy-owner-switcher-language-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut owner = super::fixture::OwnerFixture::released_detached(Platform::Gtk, layer_host::StorageRoots::within(&dir));
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert!(settle_until(&mut owner, |o| o.runtime().workspaces.as_ref().is_some_and(|w| w.view.ready)
            && o.runtime().shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| !s.layout.workspace_switcher.is_empty())));
        let names = |snapshot: &layer_ui::UiSnapshot| snapshot.layout.workspace_switcher.iter().map(|choice| choice.name.clone()).collect::<Vec<_>>();
        let english = names(owner.runtime().shared.model.snapshot.load().as_ref().as_ref().unwrap());
        let _ = owner.ui.try_iter().count();
        let chord = ctk::KeyModifiers { ctrl: true, alt: true, shift: true, ..Default::default() };
        owner.key_with(0x6c, "l", true, chord);
        owner.key_with(0x6c, "l", false, chord);
        let language = crate::capy_app::next_shipped_language(UiLanguage::English);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let shown = loop {
            owner.turn();
            let shown = owner.ui.try_iter().filter_map(|message| match message { UiMsg::Snapshot(snapshot) => Some(snapshot), _ => None })
                .find(|snapshot| snapshot.settings.localization.language() == language);
            if let Some(snapshot) = shown { break snapshot; }
            assert!(std::time::Instant::now() < deadline, "{language:?} was never published");
            std::thread::sleep(Duration::from_millis(1));
        };
        let workspaces = owner.runtime().workspaces.as_ref().unwrap();
        let expected = shown.layout.workspace_switcher.iter()
            .map(|choice| workspaces.manager.items().into_iter().find(|item| item.id == choice.id).map(|item| workspaces.manager.summary_display_name(&item)).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names(&shown), expected);
        assert_ne!(names(&shown), english);
    }

    type OsAppearance = (layer_ui::Theme, layer_ui::HexColor, bool, bool);

    fn os_settings_at_launch_and_on_change(launch: ctk_runtime::services::SystemSettings, change: ctk_runtime::services::SystemSettings) -> [OsAppearance; 2] {
        let observe = |state: &layer_ui::UiState| (state.theme, state.palette.accent, state.high_contrast, state.reduced_motion);
        let mut owner = super::fixture::OwnerFixture::launch([1200, 800], None, launch);
        let launched = observe(owner.state());
        owner.publish_system_settings(change);
        owner.deliver();
        [launched, observe(owner.state())]
    }

    #[test]
    fn d8_os_dark_preference_reaches_the_session_at_launch_and_on_change() {
        use layer_ui::{DEFAULT_ACCENT, HexColor, Theme};
        let red = [224, 27, 36];
        let dark = ctk_runtime::services::SystemSettings { dark: Some(true), accent: Some(red), ..Default::default() };
        assert_eq!(os_settings_at_launch_and_on_change(dark, Default::default()),
            [(Theme::Dark, HexColor(red), false, false), (Theme::Light, DEFAULT_ACCENT, false, false)]);
    }

    #[test]
    fn phone_system_theme_follows_android_night_mode_at_launch_and_on_change() {
        use layer_ui::Theme;
        let dark = ctk_runtime::services::SystemSettings { dark: Some(true), ..Default::default() };
        let light = ctk_runtime::services::SystemSettings { dark: Some(false), ..Default::default() };
        let mut owner = super::fixture::OwnerFixture::phone_device([390, 844], dark.clone());
        assert_eq!(owner.state().settings.theme, None);
        assert_eq!(owner.state().theme, Theme::Dark);
        assert_eq!(owner.runtime().snapshot.settings.theme, Theme::Dark);

        owner.publish_system_settings(light);
        owner.turn();
        assert_eq!(owner.state().settings.theme, None);
        assert_eq!(owner.state().theme, Theme::Light);
        assert_eq!(owner.runtime().snapshot.settings.theme, Theme::Light);

        owner.publish_system_settings(dark);
        owner.turn();
        assert_eq!(owner.state().theme, Theme::Dark);
        assert_eq!(owner.runtime().snapshot.settings.theme, Theme::Dark);

        owner.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) });
        owner.turn();
        assert_eq!(owner.state().theme, Theme::Light);
        owner.dispatch(UiAction::SetTheme { theme: None });
        owner.turn();
        assert_eq!(owner.state().theme, Theme::Dark);
    }

    #[test]
    fn d5_os_high_contrast_reaches_the_session_at_launch_and_on_change() {
        let high = ctk_runtime::services::SystemSettings { high_contrast: true, ..Default::default() };
        assert_eq!(os_settings_at_launch_and_on_change(high, Default::default()).map(|appearance| appearance.2), [true, false]);
    }

    #[test]
    fn d3_display_headroom_enables_hdr_commands_and_reaches_the_canvas_view() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        assert!(!owner.state().hdr_display_available);
        owner.worker.report_hdr_display(true);
        owner.turn();
        owner.turn();
        assert!(owner.state().hdr_display_available, "an HDR display enables the HDR viewing commands");
        assert_eq!(owner.worker.take_hdr_views().last(), Some(&(None, false)), "the canvas view follows the shared SDR rendition");
    }

    #[test]
    fn d7_os_reduced_motion_reaches_the_session_at_launch_and_on_change() {
        let reduced = ctk_runtime::services::SystemSettings { reduced_motion: true, ..Default::default() };
        assert_eq!(os_settings_at_launch_and_on_change(reduced, Default::default()).map(|appearance| appearance.3), [true, false]);
    }

    #[test]
    fn launch_reads_released_absent_or_oversized_settings_without_writing_them() {
        let released = include_bytes!("../../layer-ui/tests/compat/1.0.15/settings-complete.json").to_vec();
        let mut oversized = released.clone();
        oversized.resize(layer_ui::Settings::MAX_FILE_BYTES + 1, b' ');
        for saved in [None, Some(released), Some(oversized)] {
            let dir = std::env::temp_dir().join(format!("capy-launch-settings-{}", layer_core::PortableId::random()));
            let roots = layer_host::StorageRoots::within(&dir);
            if let Some(saved) = &saved {
                std::fs::create_dir_all(roots.settings().parent().unwrap()).unwrap();
                std::fs::write(roots.settings(), saved).unwrap();
            }
            let mut owner = super::fixture::OwnerFixture::with_storage([1200, 800], Some(roots.clone()));
            owner.turn();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            owner.worker.show_drawing();
            owner.settle(64);
            assert!(!owner.host_requests_busy(), "launch asks the host to write nothing");
            assert_eq!(std::fs::read(roots.settings()).ok(), saved, "reading saved settings never writes them");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn rec_2_a_failed_save_keeps_the_drawing_modified_and_an_edit_made_while_saving_outlives_the_save() {
        let dir = std::env::temp_dir().join(format!("capy-save-states-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("drawing.capy");
        let localization = Localizer::shared(UiLanguage::English);
        let location = DocumentLocation { uri: format!("file://{}", path.display()), name: "drawing.capy".into() };
        let mut session = UiSession::from_project_localized(DummyRenderer, layer_ui::new_drawing(64, 64, &localization).unwrap(),
            Some(location), [800, 600], Platform::Gtk, localization).unwrap();
        let is_save = |r: &layer_ui::HostRequest| matches!(r.kind, layer_ui::HostRequestKind::Document { request: layer_ui::DocumentRequest::Save { .. } });
        let add_layer = |session: &mut UiSession<DummyRenderer>| { session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer }).unwrap(); };
        let start = |session: &mut UiSession<DummyRenderer>| {
            session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SaveDocument }).unwrap();
            let id = session.state().requests.iter().find(|r| is_save(r)).unwrap().id;
            let destination = requests::SaveDestination::existing(session.save_destination_expectation().unwrap());
            (id, requests::CapturedSave::new(session, id, destination).unwrap())
        };
        let job = AtomicBool::new(false);
        add_layer(&mut session);
        let (id, save) = start(&mut session);
        let failed = save.write(&job, async |_, _| Err("The disk is full".into()));
        requests::finish_save(&mut session, id, failed, &job).unwrap();
        assert!(session.state().document_file.modified, "a failed save keeps the drawing modified");
        assert!(session.state().host_error.is_some(), "a failed save is reported");
        assert!(!path.exists());
        let (id, save) = start(&mut session);
        add_layer(&mut session);
        let written = save.write(&job, async |_, _| Ok(None));
        assert!(written.is_ok(), "the retry writes the drawing");
        requests::finish_save(&mut session, id, written, &job).unwrap();
        assert!(path.exists());
        assert!(session.state().document_file.modified, "an edit made while saving is still unsaved");
        let (id, save) = start(&mut session);
        let written = save.write(&job, async |_, _| Ok(None));
        requests::finish_save(&mut session, id, written, &job).unwrap();
        assert!(!session.state().document_file.modified, "the next save covers it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preference_edits_save_through_the_settings_request_and_reload_with_released_keys() {
        use layer_ui::{HostRequestKind, PreferenceAction, PreferenceKind, PreferenceValue, Settings, SettingsPage};
        let dir = std::env::temp_dir().join(format!("capy-settings-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, include_bytes!("../../layer-ui/tests/compat/1.0.15/settings-complete.json")).unwrap();
        let localization = Localizer::shared(UiLanguage::English);
        let store = layer_host::SettingsStore::file(path.clone());
        let released = store.read().unwrap();
        let mut session = UiSession::from_project_localized(DummyRenderer, layer_ui::new_drawing(64, 64, &localization).unwrap(),
            None, [800, 600], Platform::Gtk, localization.clone()).unwrap();
        session.dispatch(UiAction::RestoreSettings { settings: Box::new(Settings::restore_localized(&released, &localization)) }).unwrap();
        session.dispatch(UiAction::OpenSettings { page: SettingsPage::Touch }).unwrap();
        let view = session.preferences().unwrap();
        let (id, active) = view.pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows)
            .find_map(|row| match row.kind { PreferenceKind::Switch { active } if row.enabled => Some((row.id, active)), _ => None }).unwrap();
        session.dispatch(UiAction::Preferences { action: PreferenceAction::Edit { id, value: PreferenceValue::Bool(!active) } }).unwrap();
        let saved = session.state().requests.iter().rev().find_map(|request| match &request.kind {
            HostRequestKind::SaveSettings { settings } => Some(settings.clone()), _ => None,
        }).expect("a preference edit asks the host to save settings");
        let base = Settings::restore_localized(&released, &localization);
        store.write_changes(&base, &saved).unwrap();
        let written = store.read().unwrap();
        assert_eq!(Settings::restore_localized(&written, &localization), *saved);
        assert_ne!(*saved, Settings::restore_localized(&released, &localization));
        let keys = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap().as_object().unwrap().keys().cloned().collect::<std::collections::BTreeSet<_>>();
        assert!(keys(&released).is_subset(&keys(&written)), "saving keeps every released settings key");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn capy_package_detection_and_open_loads_saved_drawing_and_fingerprint() {
        let base = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("capy-open-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _ = layer_core::temp_files::set_directory(dir.clone());

        let localization = Localizer::shared(UiLanguage::English);
        let doc = layer_ui::new_drawing(320, 240, &localization).unwrap();
        let capture = layer_core::Editor::new(doc)
            .capture(1, Default::default())
            .unwrap();
        let cancelled = AtomicBool::new(false);
        let prepared =
            layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancelled)
                .unwrap();

        let capy_path = dir.join("sample.capy");
        let mut out = std::fs::File::create(&capy_path).unwrap();
        prepared.write(&mut out, &cancelled).unwrap();
        drop(out);

        let png_path = dir.join("not-a-package.png");
        std::fs::write(&png_path, b"\x89PNG\r\n\x1a\n").unwrap();

        assert!(read_open(FileHandle::local(png_path), layer_host::photo_reader::local_layers, Default::default(), &localization, &AtomicBool::new(false), true).is_err());
        let Ok(Opened::Drawing(drawing)) =
            read_open(FileHandle::local(capy_path), layer_host::photo_reader::local_layers, Default::default(), &localization, &AtomicBool::new(false), true) else { panic!("an editable drawing") };
        let requests::OpenedDrawing { project: opened, location, fingerprint, .. } = *drawing;
        assert_eq!(opened.composition().size, [320, 240]);
        assert_eq!(location.as_ref().map(|l| l.name.as_str()), Some("sample.capy"));
        assert!(fingerprint.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn view_only_copies_download_without_a_picker_where_the_platform_downloads() {
        use ctk_runtime::services::*;
        use layer_ui::{ImportPromptAction, ImportPromptView, PackageAction};
        type Downloads = Arc<Mutex<Vec<(String, Vec<u8>)>>>;
        struct Download { name: String, downloads: Downloads }
        impl PlatformFile for Download {
            fn name(&self) -> &str { &self.name }
            fn uri(&self) -> &str { &self.name }
            fn local_path(&self) -> Option<&std::path::Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> { Err(std::io::ErrorKind::Unsupported.into()) }
            fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> { Err(std::io::ErrorKind::Unsupported.into()) }
            fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
                self.downloads.lock().unwrap().push((self.name.clone(), bytes));
                done(Ok(()));
            }
        }
        struct Browser { chooser: ctk_headless::HeadlessServices, downloads: Downloads }
        impl PlatformServices for Browser {
            fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending { self.chooser.choose_files(request, done) }
            fn download_target(&self, name: &str) -> Option<FileHandle> { Some(FileHandle::new(Download { name: name.into(), downloads: Arc::clone(&self.downloads) })) }
            fn clipboard_kinds(&self, _: ClipboardSource) -> DataKinds { unreachable!() }
            fn read_clipboard(&self, _: ClipboardSource, _: DataKinds, _: Completion<Option<DataPayload>>) -> Pending { unreachable!() }
            fn write_clipboard(&self, _: ClipboardSource, _: DataPayload, _: Completion<()>) { unreachable!() }
            fn system_settings(&self) -> &SystemSettingsSource { self.chooser.system_settings() }
        }
        let dir = std::env::temp_dir().join(format!("capy-view-only-download-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = layer_core::temp_files::set_directory(dir.clone());
        let (localization, cancelled) = (Localizer::shared(UiLanguage::English), AtomicBool::new(false));
        let capture = layer_core::Editor::new(layer_ui::new_drawing(8, 8, &localization).unwrap()).capture(1, Default::default()).unwrap();
        let context = capture.artwork.outputs.get(capture.artwork.default_output).unwrap().context.clone();
        let captured = layer_core::package::codec::CapturedPreview { checkpoint: capture.checkpoint, context,
            preview: layer_core::package::preview::Preview::from_rgba([1, 1], Arc::from([16, 32, 48, 255])).unwrap() };
        let mut drawing = Vec::new();
        layer_core::package::codec::PreparedPackage::prepare(&capture, Some(captured), &cancelled).unwrap().write(&mut drawing, &cancelled).unwrap();
        use layer_core::package::archive::{Directory, InputMember, crc32, write_archive};
        let directory = Directory::read(&mut std::io::Cursor::new(&drawing), 64, 1 << 20).unwrap();
        let mut members: Vec<_> = directory.members.iter().map(|member| (member.name.clone(),
            directory.read_member(&mut std::io::Cursor::new(&drawing), member, 1 << 26).unwrap())).collect();
        let manifest = &mut members.iter_mut().find(|(name, _)| name == "manifest.json").unwrap().1;
        let mut json: serde_json::Value = serde_json::from_slice(manifest).unwrap();
        json["objects"].as_array_mut().unwrap().iter_mut().find(|record| record["type"] == "capy.occurrence/3").unwrap()["data"]["example_future"] = true.into();
        *manifest = serde_json::to_vec(&json).unwrap();
        let mut inputs: Vec<_> = members.iter().map(|(name, data)| (name.as_str(), std::io::Cursor::new(data.as_slice()))).collect();
        let mut inputs: Vec<_> = inputs.iter_mut().map(|(name, input)| InputMember { name, length: input.get_ref().len() as u64, crc32: crc32(input.get_ref()), input }).collect();
        let mut original = Vec::new();
        write_archive(&mut original, &mut inputs, 1 << 26).unwrap();
        let path = dir.join("Harbour.capy");
        std::fs::write(&path, &original).unwrap();
        let Ok(Opened::Package(view, _)) = read_open(FileHandle::local(path.clone()), layer_host::photo_reader::local_layers, Default::default(),
            &localization, &cancelled, true) else { panic!("a view-only package") };
        let mut preview = Vec::new();
        view.export_preview(&mut preview, &cancelled).unwrap();
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(path)]));
        let downloads = Downloads::default();
        let platform = Browser { chooser: chooser.clone(), downloads: Arc::clone(&downloads) };
        let mut owner = super::fixture::OwnerFixture::with_platform([1200, 800], None, Arc::new(platform));
        owner.turn();
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::OpenDocument });
        let prompt = |owner: &super::fixture::OwnerFixture| owner.session().import_prompt().filter(|prompt| matches!(prompt, ImportPromptView::Package { .. })).map(|prompt| prompt.id());
        assert!(settle_until(&mut owner, |owner| prompt(owner).is_some()), "the view-only package opens");
        for (count, action) in [(1, PackageAction::CopyOriginal), (2, PackageAction::ExportPreview)] {
            owner.dispatch(UiAction::ImportPrompt { id: prompt(&owner).unwrap(), action: ImportPromptAction::Package { action } });
            assert!(settle_until(&mut owner, |owner| prompt(owner).is_some() && (downloads.lock().unwrap().len() == count || chooser.chooser_requests().len() > 1)), "{action:?} settles");
        }
        assert_eq!(chooser.chooser_requests().len(), 1, "only Open shows a picker");
        assert_eq!(*downloads.lock().unwrap(), [("Harbour.capy".to_owned(), original), ("Harbour.png".to_owned(), preview)]);
        assert_eq!(owner.host_error(), None);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pen_pointer_input_routes_navigation_and_region_tools() {
        let localization = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(
            DummyRenderer,
            [1200, 800],
            Platform::Windows,
            localization,
        )
        .unwrap();

        let _ = session
            .dispatch(UiAction::Invoke {
                command: layer_ui::CommandId::Hand,
            })
            .unwrap();
        let down = session
            .input(UiInput::Pointer {
                id: 7,
                phase: ContactPhase::Down,
                kind: PointerKind::Pen,
                button: PointerButton::Primary,
                position: [600.0, 400.0],
                time_ns: 1_000_000,
            })
            .unwrap();
        assert!(!down.paint);
        let mv = session
            .input(UiInput::Pointer {
                id: 7,
                phase: ContactPhase::Move,
                kind: PointerKind::Pen,
                button: PointerButton::Primary,
                position: [640.0, 420.0],
                time_ns: 2_000_000,
            })
            .unwrap();
        assert!(!mv.paint);
        assert_ne!(mv.change.regions & layer_ui::regions::CAMERA, 0);
        let _ = session
            .input(UiInput::Pointer {
                id: 7,
                phase: ContactPhase::Up,
                kind: PointerKind::Pen,
                button: PointerButton::Primary,
                position: [640.0, 420.0],
                time_ns: 3_000_000,
            })
            .unwrap();

        for command in [layer_ui::CommandId::Fill, layer_ui::CommandId::AutoSelect] {
            let _ = session.dispatch(UiAction::Invoke { command }).unwrap();
            let down = session
                .input(UiInput::Pointer {
                    id: 7,
                    phase: ContactPhase::Down,
                    kind: PointerKind::Pen,
                    button: PointerButton::Primary,
                    position: [600.0, 400.0],
                    time_ns: 4_000_000,
                })
                .unwrap();
            assert!(down.paint);
            let up = session
                .input(UiInput::Pointer {
                    id: 7,
                    phase: ContactPhase::Up,
                    kind: PointerKind::Pen,
                    button: PointerButton::Primary,
                    position: [600.0, 400.0],
                    time_ns: 5_000_000,
                })
                .unwrap();
            assert!(up.paint);
        }
    }

    fn next(pace: &Pace) -> u64 {
        match pace {
            Pace::Active(plan) | Pace::Gap(plan) => plan.refresh_ns - plan.lead.map_or(0, |lead| lead.ns),
            Pace::Idle | Pace::Browser(_) => 0,
        }
    }

    fn plan(clock: &FrameClock, start_ns: u64, lead: Option<Lead>) -> Plan {
        Plan { refresh_ns: start_ns + lead.map_or(0, |lead| lead.ns), epoch: clock.grid_epoch(), period_ns: clock.period(), lead, onset: None, view: false }
    }

    #[test]
    fn immediate_presentation_renders_work_and_fresh_input_at_once_and_paces_idle_animation() {
        assert_eq!(owner_frame_demand(true, true, Demand::Wait), Demand::Work);
        assert_eq!(owner_frame_demand(true, false, Demand::Wait), Demand::Wait);
        assert_eq!(owner_frame_demand(true, false, Demand::Work), Demand::Animate);
        assert_eq!(owner_frame_demand(false, false, Demand::Work), Demand::Animate);
        assert_eq!(owner_frame_demand(false, true, Demand::Work), Demand::Work);

        let (period, phase) = (8_000_000, 10_000_000_000);
        let ctx = |now_ns, stroke_pacing| PaceContext { now_ns, period_ns: period, navigating: false, stroke_pacing, fresh_input: false };
        let clock = FrameClock::default();
        clock.observe(phase, period);
        clock.set_present_timing(layer_canvas_host::frame_clock::PresentTiming::Immediate);

        let now = phase + 2_000_000;
        let after = now + 500_000;
        let mut pace = Pace::Idle;
        assert_eq!(pace.admit(&clock, Demand::Animate, ctx(now, true), false, false), Some(None));
        assert!(!pace.settle(&clock, Demand::Animate, ctx(after, true), plain(&clock, now)));
        assert_eq!(pace, Pace::Active(plan(&clock, now + period, None)));
        assert_eq!(pace.admit(&clock, Demand::Animate, ctx(now + period / 2, true), false, false), None);
        let pen_sample = PaceContext { fresh_input: true, ..ctx(now + period / 4, true) };
        assert_eq!(pace.admit(&clock, Demand::Animate, pen_sample, false, false), Some(None),
            "a pen sample during a stroke renders on arrival instead of waiting a refresh after the last frame");
        assert_eq!(pace.admit(&clock, Demand::Work, ctx(after + period / 2, false), false, false), Some(None));
        assert!(pace.settle(&clock, Demand::Work, ctx(after + period / 2 + 200_000, false), plain(&clock, after + period / 2)));
        assert_eq!(pace, Pace::Idle);

        pace = Pace::Active(plan(&clock, after + period, None));
        assert!(pace.admit(&clock, Demand::Animate, ctx(after + period, false), false, false).is_some());
        assert!(pace.admit(&clock, Demand::Animate, ctx(after + 100_000, false), true, false).is_some());
        assert_eq!(pace.admit(&clock, Demand::Wait, ctx(after + 100_000, false), true, false), None);
    }

    #[test]
    fn fresh_input_renders_on_arrival_or_at_the_next_display_update() {
        let (period, phase) = (11_111_111, 10_000_000_000);
        let ctx = |now_ns, fresh_input| PaceContext { now_ns, period_ns: period, navigating: false, stroke_pacing: true, fresh_input };
        let clock = FrameClock::default();
        clock.observe(phase, period);
        clock.set_present_timing(layer_canvas_host::frame_clock::PresentTiming::OnArrival);
        let now = phase + 2_000_000;
        let mut pace = Pace::Idle;
        assert!(pace.admit(&clock, Demand::Animate, ctx(now, true), false, false).is_some());
        assert!(!pace.settle(&clock, Demand::Animate, ctx(now + 500_000, false), plain(&clock, now)));
        assert_eq!(next(&pace), now + period);
        assert_eq!(pace.admit(&clock, Demand::Animate, ctx(now + 4_000_000, false), false, false), None);
        assert!(pace.admit(&clock, Demand::Animate, ctx(now + 4_000_000, true), false, false).is_some());
        clock.set_present_timing(layer_canvas_host::frame_clock::PresentTiming::VsyncOnArrival);
        let mut arrival = Pace::Idle;
        assert_eq!(arrival.admit(&clock, Demand::Work, ctx(now, true), false, false), None, "input waits for the update tick");
        clock.tick(phase + period, phase + period, period);
        assert!(arrival.admit(&clock, Demand::Work, ctx(now + 500_000, true), false, false).is_some());
        clock.frame_submitted();
        assert_eq!(arrival.admit(&clock, Demand::Work, ctx(now + 1_000_000, true), false, false), None,
            "a later batch of the same update waits for the next tick");
        clock.set_present_timing(layer_canvas_host::frame_clock::PresentTiming::Vsync);
        let mut paced = Pace::Idle;
        assert!(paced.admit(&clock, Demand::Animate, ctx(now, true), false, false).is_some(), "the first frame of a run starts at once");
        paced.settle(&clock, Demand::Animate, ctx(now + 100_000, true), plain(&clock, now));
        assert_eq!(paced.admit(&clock, Demand::Animate, ctx(now + 100_000, true), false, false), None);
    }

    #[test]
    fn an_ipad_update_lets_fresh_input_start_early_untimed_and_keeps_the_planned_start_once_due() {
        let (period, phase) = (8_333_333, 10_000_000_000);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: false, stroke_pacing: true, fresh_input: true };
        let clock = FrameClock::default();
        clock.observe(phase, period);
        clock.set_present_timing(layer_canvas_host::frame_clock::PresentTiming::VsyncOnArrival);
        let lead = Lead { stroke: true, ns: clock.lead(period, true) };
        let start = phase + period - lead.ns;
        for (now, expected) in [(start - 1, Some(None)), (start, Some(Some(Scheduled { start_ns: start, lead, refresh_ns: start + lead.ns })))] {
            let mut pace = Pace::Active(plan(&clock, start, Some(lead)));
            clock.tick(phase + period, phase + period, period);
            assert_eq!(pace.admit(&clock, Demand::Work, ctx(now), false, false), expected, "fresh input {} ns from the start", now.abs_diff(start));
        }
    }

    fn plain(clock: &FrameClock, start_ns: u64) -> Rendered {
        Rendered { start_ns, aim: FrameAim::default(), onset: false, epoch: clock.grid_epoch() }
    }

    fn rendered(clock: &FrameClock, now_ns: u64, scheduled: Option<Scheduled>, stroke: bool) -> Rendered {
        Rendered { start_ns: scheduled.map_or(now_ns, |scheduled| scheduled.start_ns), aim: clock.aim(now_ns, scheduled, stroke).0, onset: scheduled.is_none(), epoch: clock.grid_epoch() }
    }

    fn paced_run(clock: &FrameClock, period: u64, frames: usize, mut wake: impl FnMut(usize, u64) -> u64, mut before: impl FnMut(usize)) -> Vec<(u64, u64)> {
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: false };
        let mut pace = Pace::Idle;
        let mut starts = Vec::new();
        let mut now = 10_000_000_000 + period / 3;
        while starts.len() < frames {
            before(starts.len());
            let scheduled = pace.admit(clock, Demand::Work, ctx(now), false, false);
            assert!(scheduled.is_some(), "frame {} at {now}", starts.len());
            let frame = rendered(clock, now, scheduled.flatten(), false);
            starts.push((frame.start_ns, frame.aim.target_ns));
            pace.settle(clock, Demand::Work, ctx(now + 2_000_000), frame);
            now = wake(starts.len(), next(&pace));
        }
        starts
    }

    #[test]
    fn navigation_renders_hold_the_frame_target_phase_whatever_the_touch_phase() {
        let (period, phase) = (8_333_333, 10_000_000_000);
        let clock = FrameClock::default();
        clock.observe(phase, period);
        let lead = clock.lead(period, false);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: false };
        for touch_offset in [300_000, 2_100_000, 5_700_000] {
            let mut pace = Pace::Idle;
            let mut renders = Vec::new();
            let mut touches = (0..96).map(|n| phase + touch_offset + n * period / 2).peekable();
            let mut now = phase + touch_offset;
            let mut fresh = false;
            while let Some(&touch) = touches.peek() {
                if touch <= now {
                    touches.next();
                    fresh = true;
                }
                let demand = if fresh { Demand::Work } else { Demand::Animate };
                if let Some(scheduled) = pace.admit(&clock, demand, ctx(now), false, false) {
                    let frame = rendered(&clock, now, scheduled, false);
                    renders.push(frame.start_ns);
                    fresh = false;
                    pace.settle(&clock, Demand::Animate, ctx(now + 1_000_000), frame);
                }
                now = touches.peek().copied().unwrap_or(u64::MAX).min(next(&pace).max(now + 1));
            }
            assert!(renders.len() > 40, "{touch_offset}: {} renders", renders.len());
            assert_eq!(renders[0], phase + touch_offset, "the first frame of a gesture starts with its first touch");
            assert!((period * 15 / 16..period * 31 / 16).contains(&(renders[1] - renders[0])), "{touch_offset}: {renders:?}");
            assert!(renders[1..].iter().all(|render| (render + lead) % period == phase % period), "{touch_offset}: renders off the frame target phase");
            assert!(renders[1..].windows(2).all(|pair| pair[1] - pair[0] == period), "{touch_offset}: one render per refresh");
        }
    }

    #[test]
    fn a_navigation_move_just_after_a_frame_start_still_makes_that_refresh() {
        let (period, phase) = (8_333_333, 10_000_000_000);
        let clock = FrameClock::default();
        clock.observe(phase, period);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: false };
        let (moved, quiet) = (owner_frame_demand(true, true, Demand::Wait), owner_frame_demand(true, false, Demand::Wait));
        let refresh = |pace: &Pace| match pace {
            Pace::Gap(plan) | Pace::Active(plan) => plan.refresh_ns,
            Pace::Idle | Pace::Browser(_) => panic!("no plan"),
        };
        let mut pace = Pace::Idle;
        let first = phase + period / 3;
        let frame = rendered(&clock, first, pace.admit(&clock, moved, ctx(first), false, false).unwrap(), false);
        pace.settle(&clock, quiet, ctx(first + 1_000_000), frame);
        let (start, aimed) = (next(&pace), refresh(&pace));
        assert_eq!(pace.admit(&clock, quiet, ctx(start), false, false), None, "a refresh without a move spends no frame");

        let late = start + 700_000;
        let scheduled = pace.admit(&clock, moved, ctx(late), false, false).expect("a move just after the start renders at once");
        let frame = rendered(&clock, late, scheduled, false);
        assert_eq!((frame.start_ns, frame.aim.target_ns), (late, aimed), "the late move keeps its refresh and its own start");
        pace.settle(&clock, quiet, ctx(late + 1_000_000), frame);
        assert_eq!(refresh(&pace), aimed + period);

        let early = start + period - 800_000;
        assert_eq!(pace.admit(&clock, moved, ctx(early), false, false), None, "a move before the start waits for it");
        let scheduled = pace.admit(&clock, moved, ctx(start + period), false, false).expect("the start renders the waiting move");
        let frame = rendered(&clock, start + period, scheduled, false);
        assert_eq!(frame.aim.target_ns, aimed + period);
        pace.settle(&clock, quiet, ctx(start + period + 1_000_000), frame);

        let mut ink = pace;
        let stroke = PaceContext { stroke_pacing: true, ..ctx(start + period * 2 + 700_000) };
        assert_eq!(ink.admit(&clock, moved, stroke, false, false), Some(None), "ink after the start begins its own run");
        let stale = start + period * 3;
        assert_eq!(pace.admit(&clock, moved, ctx(stale), false, false), Some(None), "a move a whole refresh late begins a new run");
    }

    #[test]
    fn a_late_wake_or_a_changing_lead_never_costs_a_refresh() {
        let period = 16_666_667;
        let target = |frame: usize, latch: u64| {
            let present = 10_000_000_000 + (frame as u64 + 2) * period;
            (present, present - latch)
        };
        for (late, latches) in [(5_000_000, [8_333_333, 8_433_333]), (100_000, [11_333_333, 11_333_333]), (8_000_000, [1_000_000, 11_000_000])] {
            let clock = FrameClock::default();
            let shrink = std::cell::Cell::new(14_000_000);
            let starts = paced_run(&clock, period, 600, |_, deadline| deadline + late, |frame| {
                if frame == 300 { shrink.set(0); }
                let (present, deadline) = target(frame, latches[frame % 2] + shrink.get());
                clock.observe_target(present, deadline, period);
            });
            let skipped: Vec<_> = starts.windows(2).filter(|pair| pair[1].1 - pair[0].1 != period || pair[1].0 <= pair[0].0).collect();
            assert!(skipped.is_empty(), "waking {late} ns late with latches {latches:?} and a 14 ms shrink, each frame aims one refresh after the last: {skipped:?}");
        }
    }

    #[test]
    fn a_start_due_after_a_long_frame_keeps_the_next_refresh_and_never_repeats_one() {
        let period = 8_333_333;
        let clock = FrameClock::default();
        clock.observe(10_000_000_000, period);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: false };
        let lead = Lead { stroke: false, ns: clock.lead(period, false) };
        let start = 10_000_000_000 + period - lead.ns;
        let mut pace = Pace::Active(plan(&clock, start, Some(lead)));
        let late = start + period * 5 / 2;
        let scheduled = pace.admit(&clock, Demand::Work, ctx(late), false, false).flatten().unwrap();
        assert_eq!(scheduled.start_ns, start + 2 * period, "only whole elapsed refreshes expire");
        pace.settle(&clock, Demand::Work, ctx(late + period), rendered(&clock, late, Some(scheduled), false));
        assert_eq!(next(&pace), start + 3 * period, "a start already due is taken at once, not skipped");
    }

    #[test]
    fn an_idle_pen_down_starts_at_once_however_near_the_next_start_is() {
        let (period, phase) = (8_333_333, 10_000_000_000);
        let clock = FrameClock::default();
        clock.observe(phase, period);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: false, stroke_pacing: true, fresh_input: true };
        for wait in [5 * period, period / 8] {
            let now = phase + 1_000_000;
            let mut pace = Pace::Active(plan(&clock, now + wait, Some(Lead { stroke: true, ns: clock.lead(period, true) })));
            assert_eq!(pace.admit(&clock, Demand::Work, ctx(now), false, false), None);
            assert_eq!(pace.admit(&clock, Demand::Work, ctx(now), true, false), Some(None), "a pen-down {wait} ns before the next start starts untimed");
            let lead = clock.lead(period, true);
            pace.settle(&clock, Demand::Work, ctx(now + 1_000_000), rendered(&clock, now, None, true));
            assert_eq!(next(&pace) + lead, clock.next_presentation(now + lead - period / 16).unwrap() + period,
                "the frame after a pen-down aims at the refresh after the pen-down frame's");
        }
    }

    #[test]
    fn input_waits_for_the_next_start_and_a_late_one_starts_at_once_or_keeps_the_grid_after_a_busy_worker() {
        let (period, phase) = (8_333_333, 10_000_000_000);
        let clock = FrameClock::default();
        clock.observe(phase, period);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: true };
        for busy in [false, true] {
            let paused = || {
                let mut pace = Pace::Idle;
                let now = phase + 1_000_000;
                let first = rendered(&clock, now, pace.admit(&clock, Demand::Work, ctx(now), false, false).unwrap(), false);
                pace.settle(&clock, if busy { Demand::Work } else { Demand::Wait }, ctx(now + 500_000), first);
                assert_eq!(pace.admit(&clock, Demand::Work, ctx(next(&pace) - 1), false, true), None, "a parked owner never starts");
                pace.admit(&clock, Demand::Wait, ctx(now + 600_000), false, busy);
                let next = next(&pace);
                (pace, next)
            };
            let (mut pace, next) = paused();
            let early = next - period / 2;
            assert_eq!(pace.admit(&clock, Demand::Work, ctx(early), false, false), None, "input {} ns before the next start waits", next - early);
            assert_eq!(pace.admit(&clock, Demand::Work, ctx(next), false, false).flatten().map(|scheduled| scheduled.start_ns), Some(next));
            let (mut pace, next) = paused();
            let late = next + period + period / 3;
            assert_eq!(pace.admit(&clock, Demand::Work, ctx(late), false, false).flatten().map(|scheduled| scheduled.start_ns), busy.then_some(next + period),
                "busy {busy}: a worker release keeps the grid, input after a pause starts with its arrival");
        }
    }

    #[test]
    fn a_rate_or_present_mode_change_ends_the_run_and_a_phase_drift_keeps_its_next_start() {
        let (period, phase) = (8_333_333, 10_000_000_000);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: false };
        for change in ["drift", "rate", "mode"] {
            let clock = FrameClock::default();
            clock.observe(phase, period);
            let lead = Some(Lead { stroke: false, ns: clock.lead(period, false) });
            let mut pace = Pace::Gap(plan(&clock, phase + 5 * period, lead));
            match change {
                "drift" => clock.observe(phase + 10 * period + period / 4, period),
                "rate" => clock.observe(phase + 10 * period, period / 2),
                _ => clock.set_present_timing(layer_canvas_host::frame_clock::PresentTiming::OnArrival),
            }
            let admitted = pace.admit(&clock, Demand::Animate, ctx(phase + period), false, false);
            assert_eq!(admitted, (change != "drift").then_some(None), "{change}");
        }
        let clock = FrameClock::default();
        clock.observe(phase, period);
        let mut pace = Pace::Idle;
        let frame = rendered(&clock, phase + 1_000_000, None, false);
        clock.observe(phase + period, period / 2);
        assert!(pace.settle(&clock, Demand::Animate, ctx(phase + 2_000_000), frame), "a frame aimed before a rate change restarts the run at once");
        assert_eq!(pace, Pace::Idle);
    }

    #[test]
    fn a_run_follows_a_drifted_grid_to_the_next_refresh_and_the_one_after() {
        let (period, phase) = (16_666_667, 10_000_000_000);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: false };
        let clock = FrameClock::default();
        clock.observe(phase, period);
        let mut pace = Pace::Idle;
        let first = rendered(&clock, phase + 1_000_000, pace.admit(&clock, Demand::Animate, ctx(phase + 1_000_000), false, false).unwrap(), false);
        pace.settle(&clock, Demand::Animate, ctx(phase + 2_000_000), first);
        let Pace::Active(planned) = pace else { panic!("{pace:?}") };
        let planned_start = planned.projected(&clock).start();
        let drift = 1_200_000;
        clock.observe(phase - drift, period);
        let mut targets = vec![first.aim.target_ns];
        let mut now = planned_start;
        for _ in 0..2 {
            let scheduled = pace.admit(&clock, Demand::Animate, ctx(now), false, false).unwrap().expect("a scheduled start");
            if targets.len() == 1 {
                assert_eq!(scheduled.start_ns, planned_start - drift, "the start moves with the grid");
            }
            let frame = rendered(&clock, now, Some(scheduled), false);
            targets.push(frame.aim.target_ns);
            pace.settle(&clock, Demand::Animate, ctx(now + 1_000_000), frame);
            let Pace::Active(plan) = pace else { panic!("{pace:?}") };
            now = plan.projected(&clock).start();
        }
        assert_eq!(targets[1], targets[0] + period - drift);
        assert_eq!(targets[2], targets[1] + period);
    }

    #[test]
    fn a_grid_move_between_admission_and_aim_keeps_the_next_two_frames_on_consecutive_refreshes() {
        let (period, base) = (16_666_667, 10_000_000_000);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: false };
        for (observed, moved_period) in [(base + period, period), (base - 33 * period, 16_600_000)] {
        let clock = FrameClock::default();
        clock.observe_target(observed, observed - period, period);
        clock.begin_run();
        let mut pace = Pace::Idle;
        let first = rendered(&clock, base, pace.admit(&clock, Demand::Animate, ctx(base), false, false).unwrap(), false);
        assert_eq!(first.aim.target_ns, base + 2 * period);
        pace.settle(&clock, Demand::Animate, ctx(base + 1_000_000), first);
        let Pace::Active(plan) = pace else { panic!("{pace:?}") };
        let start = plan.projected(&clock).start();
        let scheduled = pace.admit(&clock, Demand::Animate, ctx(start), false, false).unwrap();
        let drift = 1_200_000;
        clock.observe_target(base + 3 * period - drift, base + 2 * period - drift, moved_period);
        let second = rendered(&clock, start, scheduled, false);
        assert_eq!(second.aim.target_ns, base + 3 * period - drift, "the refresh planned for, where the display now shows it");
        pace.settle(&clock, Demand::Animate, ctx(start + 1_000_000), second);
        let Pace::Active(plan) = pace else { panic!("{pace:?}") };
        let start = plan.projected(&clock).start();
        let third = rendered(&clock, start, pace.admit(&clock, Demand::Animate, ctx(start), false, false).unwrap(), false);
        assert_eq!(third.aim.target_ns, second.aim.target_ns + moved_period, "period {moved_period}");
        }
    }

    #[test]
    fn a_grid_move_before_or_after_settling_an_onset_moves_its_cutoff_with_its_starts() {
        let (period, base) = (16_666_667, 10_000_000_000);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: false };
        for (shift, before_settle) in [(2_000_000i64, true), (2_000_000, false), (-2_000_000, true), (-2_000_000, false)] {
            let clock = FrameClock::default();
            clock.observe_target(base + period, base, period);
            clock.begin_run();
            let mut pace = Pace::Idle;
            let start = base + 2_500_000;
            let onset = rendered(&clock, start, pace.admit(&clock, Demand::Animate, ctx(start), false, false).unwrap(), false);
            assert_eq!(onset.aim.target_ns, base + 3 * period);
            let moved = || clock.observe_target((base + 2 * period).saturating_add_signed(shift), (base + period).saturating_add_signed(shift), period);
            if before_settle {
                moved();
            }
            pace.settle(&clock, Demand::Animate, ctx(start + 1_000_000), onset);
            if !before_settle {
                moved();
            }
            let feedback = FrameFeedback::new(onset.aim);
            clock.frame_handed(&feedback, true);
            clock.frame_ready(&feedback, base + 12_500_000);
            let first_start = pace.timer(&clock, false).expect("an armed start");
            assert_eq!(first_start, (base + period).saturating_add_signed(shift), "shift {shift}, before settle: {before_settle}");
            let next = pace.admit(&clock, Demand::Animate, ctx(first_start), false, false).unwrap();
            assert_eq!(next.map(|next| next.start_ns), Some(first_start), "shift {shift}, before settle: {before_settle}");
            let next = rendered(&clock, first_start, next, false);
            assert_eq!(next.aim.target_ns, (base + 3 * period).saturating_add_signed(shift), "shift {shift}, before settle: {before_settle}");
        }
    }

    #[test]
    fn a_plan_made_with_a_period_from_before_a_rate_change_starts_a_new_run() {
        let (period, phase) = (16_666_667, 10_000_000_000);
        let ctx = |now_ns, period_ns| PaceContext { now_ns, period_ns, navigating: true, stroke_pacing: false, fresh_input: false };
        let clock = FrameClock::default();
        clock.observe(phase, period / 2);
        let mut pace = Pace::Idle;
        let frame = rendered(&clock, phase + 1_000_000, None, false);
        assert!(!pace.settle(&clock, Demand::Animate, ctx(phase + 2_000_000, period), frame));
        assert_eq!(pace.admit(&clock, Demand::Animate, ctx(phase + 2_500_000, period / 2), false, false), Some(None));
    }

    #[test]
    fn an_owner_waiting_for_an_ipad_update_arms_no_frame_timer() {
        let (period, phase) = (8_333_333, 10_000_000_000);
        let clock = FrameClock::default();
        clock.observe(phase, period);
        clock.set_present_timing(layer_canvas_host::frame_clock::PresentTiming::VsyncOnArrival);
        let lead = Lead { stroke: true, ns: clock.lead(period, true) };
        let start = phase + period - lead.ns;
        let mut pace = Pace::Active(plan(&clock, start, Some(lead)));
        let ctx = PaceContext { now_ns: phase + period, period_ns: period, navigating: false, stroke_pacing: true, fresh_input: true };
        assert_eq!(pace.admit(&clock, Demand::Work, ctx, false, false), None);
        assert_eq!(pace.timer(&clock, clock.awaiting_update()), None, "a due start waiting for its update sleeps until the tick");
        clock.tick(phase + 2 * period, phase + 2 * period, period);
        assert_eq!(pace.timer(&clock, clock.awaiting_update()), Some(start));
    }

    #[test]
    fn a_pen_down_stays_urgent_until_a_frame_carries_it_and_waits_while_the_ui_holds_it() {
        let down = Urgency { down: true, expedite: false };
        assert!(down.urgent(false));
        assert!(!down.urgent(true), "a down the UI still holds starts nothing");
        assert!(Urgency { down: true, expedite: true }.urgent(true));
        for (waiting, kept) in [(true, true), (false, false)] {
            let mut urgency = Urgency { down: true, expedite: true };
            urgency.drawn(waiting);
            assert_eq!(urgency, Urgency { down: kept, expedite: false }, "contact still waiting: {waiting}");
        }
    }

    #[test]
    fn the_frame_after_an_onset_takes_the_earlier_refresh_only_when_the_onset_frame_was_ready_for_the_refresh_before() {
        let (period, present) = (16_666_667, 10_000_000_000);
        let ctx = |now_ns| PaceContext { now_ns, period_ns: period, navigating: true, stroke_pacing: false, fresh_input: true };
        for (work, earlier) in [(6_000_000, true), (16_000_000, false)] {
            for (ready_first, twin_first) in [(false, true), (true, false)] {
                let clock = FrameClock::default();
                clock.observe_target(present, present - period, period);
                clock.begin_run();
                let mut pace = Pace::Idle;
                let start = present + 2_000_000;
                let twin = FrameFeedback::new(clock.aim(start - 500_000, None, false).0);
                let onset = rendered(&clock, start, pace.admit(&clock, Demand::Work, ctx(start), false, false).unwrap(), false);
                assert!(onset.onset);
                pace.settle(&clock, Demand::Animate, ctx(start + 1_000_000), onset);
                let frame = FrameFeedback::new(onset.aim);
                assert_eq!(twin.target_ns, frame.target_ns);
                let twin_done = || {
                    clock.frame_ready(&twin, start);
                    clock.frame_handed(&twin, true);
                };
                if twin_first {
                    twin_done();
                }
                if ready_first {
                    clock.frame_ready(&frame, start + work);
                    clock.frame_handed(&frame, true);
                } else {
                    clock.frame_handed(&frame, true);
                    clock.frame_ready(&frame, start + work);
                }
                if !twin_first {
                    twin_done();
                }
                let earlier_start = next(&pace);
                assert_eq!(earlier_start + clock.lead(period, false), onset.aim.target_ns, "the earlier start aims at the onset frame's own refresh");
                assert_eq!(pace.admit(&clock, Demand::Animate, ctx(earlier_start), false, false).is_some(), earlier, "onset frame ready after {work} ns");
                if !earlier {
                    assert_eq!(next(&pace), earlier_start + period);
                }
            }
        }
        let clock = FrameClock::default();
        clock.observe_target(present, present - period, period);
        clock.begin_run();
        let mut pace = Pace::Idle;
        let start = present + 2_000_000;
        let onset = rendered(&clock, start, pace.admit(&clock, Demand::Work, ctx(start), false, false).unwrap(), false);
        pace.settle(&clock, Demand::Animate, ctx(start + 1_000_000), onset);
        let frame = FrameFeedback::new(onset.aim);
        clock.frame_ready(&frame, start + 1_000_000);
        clock.frame_handed(&frame, false);
        let earlier_start = next(&pace);
        assert_eq!(pace.admit(&clock, Demand::Animate, ctx(earlier_start), false, false), None, "a refused handoff never takes the earlier refresh");
    }

    #[test]
    fn a_pen_down_refused_while_a_merge_settles_draws_on_the_turn_the_merge_finishes() {
        use content_input::{Axes, BatchMeta, ContactNormalizer, DeviceFeatures, InputDevice, PenPhase, Sample, SampleFlags, ToolKind};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.take_frames();
        owner.worker.settle_merge(true);
        let device = Arc::new(InputDevice::pen(1, Axes(Axes::PRESSURE.0), DeviceFeatures::default(), 0));
        let pen_info = crate::capy_app::headless_pen_device_info(&device);
        let mut normalizer = ContactNormalizer::new();
        let mut contact = |owner: &mut super::fixture::OwnerFixture, phase, x| {
            let now = owner.clock.now_ns();
            let batches = normalizer.normalize_real(
                BatchMeta::new(Arc::clone(&device), 1, ToolKind::Pen, SampleFlags::PRIMARY, now),
                &[Sample { position: [x, 400.0], pressure: 0.5, tilt: [0.0, 0.0], twist: 0.0, distance: 0.0, time_ns: now, phase, estimate: None }],
            );
            for batch in batches { owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&pen_info) }); }
            owner.turn();
        };
        contact(&mut owner, PenPhase::Down, 500.0);
        contact(&mut owner, PenPhase::Move, 510.0);
        assert_eq!(owner.take_frames(), 0, "no frame goes out while the merge settles");
        owner.worker.settle_merge(false);
        owner.render_now();
        owner.worker.handle_commands();
        assert_eq!(owner.take_frames(), 1, "the pen-down is drawn on the wake the merge finishes");
    }

    #[test]
    fn a_pen_down_blocked_before_the_engine_saw_it_gets_one_attempt_to_speed_up_the_merge() {
        use content_input::{Axes, BatchMeta, ContactNormalizer, DeviceFeatures, InputDevice, PenPhase, Sample, SampleFlags, ToolKind};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.take_frames();
        owner.worker.settle_merge(true);
        owner.worker.frames_in_flight().store(usize::MAX / 2, Ordering::Release);
        let device = Arc::new(InputDevice::pen(1, Axes(Axes::PRESSURE.0), DeviceFeatures::default(), 0));
        let pen_info = crate::capy_app::headless_pen_device_info(&device);
        let now = owner.clock.now_ns();
        let down = ContactNormalizer::new().normalize_real(
            BatchMeta::new(Arc::clone(&device), 1, ToolKind::Pen, SampleFlags::PRIMARY, now),
            &[Sample { position: [500.0, 400.0], pressure: 0.5, tilt: [0.0, 0.0], twist: 0.0, distance: 0.0, time_ns: now, phase: PenPhase::Down, estimate: None }],
        );
        for batch in down { owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&pen_info) }); }
        owner.turn();
        assert!(owner.runtime().waiting_for_worker && !owner.down_expedited(), "full slots stop the down before the engine sees it");
        owner.worker.frames_in_flight().store(0, Ordering::Release);
        owner.worker.release_wake();
        owner.render_now();
        assert!(owner.down_expedited(), "a freed slot lets the engine see the down once while the merge settles");
        assert!(owner.runtime().waiting_for_worker);
        owner.render_now();
        assert!(owner.runtime().waiting_for_worker, "after that one attempt the owner waits for the merge");
        assert_eq!(owner.take_frames(), 0);
    }

    #[test]
    fn each_bench_pen_down_records_whether_the_canvas_admitted_it() {
        use content_input::{Axes, BatchMeta, ContactNormalizer, DeviceFeatures, InputDevice, PenPhase, Sample, SampleFlags, ToolKind};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.worker.publish_backing();
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        let device = Arc::new(InputDevice::pen(1, Axes(Axes::PRESSURE.0), DeviceFeatures::default(), 0));
        let pen_info = crate::capy_app::headless_pen_device_info(&device);
        let mut normalizer = ContactNormalizer::new();
        let mut stroke = |owner: &mut super::fixture::OwnerFixture, contact, position| {
            for phase in [PenPhase::Down, PenPhase::Move, PenPhase::Up] {
                let now = owner.clock.now_ns();
                let batches = normalizer.normalize_real(
                    BatchMeta::new(Arc::clone(&device), contact, ToolKind::Pen, SampleFlags::PRIMARY, now),
                    &[Sample { position, pressure: 0.5, tilt: [0.0, 0.0], twist: 0.0, distance: 0.0, time_ns: now, phase, estimate: None }],
                );
                for batch in batches { owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&pen_info) }); }
                owner.clock.advance_ms(8);
                owner.turn();
            }
            owner.settle(16);
        };
        let editing = owner.runtime().session.state().layer_properties.layer;
        let content = |owner: &super::fixture::OwnerFixture| owner.runtime().bench_facts().layers.into_iter().find(|layer| Some(layer.id) == editing).and_then(|layer| layer.content);
        let blank = content(&owner);
        stroke(&mut owner, 1, [500.0, 400.0]);
        let painted = content(&owner);
        assert!(blank.is_some() && painted != blank, "a committed stroke gives the target layer new content");
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo });
        owner.settle(16);
        assert_eq!(content(&owner), blank, "undo restores the target layer's content");
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Redo });
        owner.settle(16);
        assert_eq!(content(&owner), painted);
        owner.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::CloneStamp as u32 });
        owner.settle(16);
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.settle(64);
        stroke(&mut owner, 2, [600.0, 400.0]);
        let downs: Vec<_> = owner.runtime().bench_facts().downs.into_iter().map(|down| (down.ordinal, down.contact, down.refusal)).collect();
        assert_eq!(downs, [(1, 1, None), (2, 2, Some("EmptySource(References)".to_owned()))]);
        assert_eq!(owner.runtime().session.engine().metrics().committed_strokes, 1, "the refused contact left no stroke");
    }

    #[test]
    fn a_held_pen_down_starts_a_frame_as_soon_as_the_brush_is_ready() {
        use content_input::{Axes, BatchMeta, ContactNormalizer, DeviceFeatures, InputDevice, PenPhase, Sample, SampleFlags, ToolKind};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress { brush_ready: false, complete: false, ..layer_render_wgpu::StartupProgress::COMPLETE });
        owner.worker.show_drawing();
        owner.settle(64);
        let device = Arc::new(InputDevice::pen(1, Axes(Axes::PRESSURE.0), DeviceFeatures::default(), 0));
        let pen_info = crate::capy_app::headless_pen_device_info(&device);
        let now = owner.clock.now_ns();
        let down = ContactNormalizer::new().normalize_real(
            BatchMeta::new(Arc::clone(&device), 1, ToolKind::Pen, SampleFlags::PRIMARY, now),
            &[Sample { position: [500.0, 400.0], pressure: 0.5, tilt: [0.0, 0.0], twist: 0.0, distance: 0.0, time_ns: now, phase: PenPhase::Down, estimate: None }],
        );
        for batch in down { owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&pen_info) }); }
        owner.turn();
        owner.turn();
        assert!(owner.runtime().session.held_input_waits(), "the down waits for the brush");
        owner.take_frames();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.render_now();
        assert!(!owner.runtime().session.holding_input(), "the brush-ready wake carries the down");
        owner.worker.handle_commands();
        assert_eq!(owner.take_frames(), 1);
    }

    #[test]
    fn a_blocked_owner_registers_again_after_each_wake_that_leaves_it_blocked() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.frames_in_flight().store(usize::MAX / 2, Ordering::Release);
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
        owner.settle(64);
        assert!(owner.runtime().waiting_for_worker);
        for wake in 0..3 {
            assert!(owner.worker.release_wake(), "wake {wake} finds the owner registered");
            owner.render_now();
            assert!(owner.runtime().waiting_for_worker);
        }
        owner.worker.frames_in_flight().store(0, Ordering::Release);
        assert!(owner.worker.release_wake());
        owner.render_now();
        assert!(!owner.runtime().waiting_for_worker, "the release that frees a slot resumes the owner");
    }

    type Packaged = std::future::Ready<Result<Vec<u8>, String>>;

    fn blank_picture() -> Result<fn() -> Packaged, String> { Ok(|| std::future::ready(Ok(Vec::new()))) }

    #[test]
    fn a_stroke_recording_starts_only_with_its_starting_picture() {
        use crate::stroke_recording::RecordingWork;
        use layer_engine::recording::{Recording, RecordingPhase};
        struct Waker;
        impl LoopWaker for Waker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let loc = Localizer::shared(UiLanguage::English);
        let (owner, _messages) = owner_channel(Arc::new(Waker));
        let mut button = RecordingWork::new(owner, Arc::new(ctk_headless::HeadlessServices::default()), crate::test_job_lane());
        let recording = Recording::default();
        let refused = button.click(recording.clone(), || Err::<fn() -> Packaged, _>("Finish the canvas operation first".to_string()), 0, &loc);
        assert_eq!(refused, Err("Finish the canvas operation first".to_string()));
        assert_eq!(recording.lock().unwrap().phase(), RecordingPhase::Idle, "nothing records without the picture it starts from");
        button.click(recording.clone(), blank_picture, 0, &loc).unwrap();
        assert_eq!(recording.lock().unwrap().phase(), RecordingPhase::Recording);
    }

    #[test]
    fn stroke_recording_save_is_single_flight_keeps_its_origin_and_retries_after_cancel_and_write_failure() {
        use crate::{owner_state::RecordingDelivery, stroke_recording::RecordingWork};
        use layer_engine::recording::{Record, Recording, RecordingPhase};
        use ctk_runtime::services::*;
        struct Chooser(mpsc::Sender<Completion<FileChoice>>);
        impl PlatformServices for Chooser {
            fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
                assert_eq!((&*request.title, &request.mode), ("Save stroke recording",
                    &FileChooserMode::Save { name: "stroke-recording.capystrokes".into() }));
                assert_eq!(request.filters[0].extensions, ["capystrokes"]);
                self.0.send(done).unwrap();
                Pending::done()
            }
            fn clipboard_kinds(&self, _: ClipboardSource) -> DataKinds { unreachable!() }
            fn read_clipboard(&self, _: ClipboardSource, _: DataKinds, _: Completion<Option<DataPayload>>) -> Pending { unreachable!() }
            fn write_clipboard(&self, _: ClipboardSource, _: DataPayload, _: Completion<()>) { unreachable!() }
            fn system_settings(&self) -> &SystemSettingsSource { unreachable!() }
        }
        struct Waker;
        impl LoopWaker for Waker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let (owner, messages) = owner_channel(Arc::new(Waker));
        let (requests, opened) = mpsc::channel();
        let mut button = RecordingWork::new(owner, Arc::new(Chooser(requests)), crate::test_job_lane());
        let loc = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk, loc.clone()).unwrap();
        session.set_viewport([1200., 800.], [1200, 800]).unwrap();
        session.frame(0, 0).unwrap();
        let origin = session.engine().recording.clone();
        let other = Recording::default();
        let trigger = |button: &mut RecordingWork, current: &Recording| button.click(current.clone(), blank_picture, 0, &loc).unwrap();
        trigger(&mut button, &origin);
        assert_eq!(button.view().phase, RecordingPhase::Recording);
        assert!(button.deadline().is_some());
        let [x, y, w, h] = session.state().camera.work_area;
        for (i, phase) in [PenPhase::Down, PenPhase::Move, PenPhase::Up].into_iter().enumerate() {
            let time = (1 + i as u64) * 16_000_000;
            session.pen(PenEvent { device_id: 1, sequence: i as u64 + 1, timestamp_ns: time,
                view_revision: session.state().camera.revision, surface_position: Point { x: x + w * 0.5 + i as f32 * 4., y: y + h * 0.5 },
                pressure: 1., tilt_radians: [0.; 2], twist_radians: 0., distance: 0., phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY });
            session.frame(time, time).unwrap();
        }
        let dir = std::env::temp_dir().join(format!("capy-recording-{}", layer_core::PortableId::random()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("Pen sample.capystrokes");
        std::fs::write(&file, b"old recording").unwrap();
        other.lock().unwrap().start("another-window").unwrap();
        other.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let wait = Duration::from_secs(5);
        for choice in [None, Some(dir.clone()), Some(file.clone())] {
            trigger(&mut button, &other);
            let chosen = opened.recv_timeout(wait).unwrap();
            assert_eq!(button.view().phase, RecordingPhase::Ready);
            assert!(button.view().saving);
            if choice.is_none() {
                std::thread::scope(|scope| {
                    let guard = origin.lock().unwrap();
                    let (published, view) = mpsc::channel();
                    let active = &button;
                    scope.spawn(move || published.send(active.view()).unwrap());
                    let result = view.recv_timeout(wait);
                    drop(guard);
                    assert!(result.expect("button should stay readable during the worker snapshot").saving);
                });
            }
            assert!(button.deadline().is_none());
            trigger(&mut button, &other);
            let canceled = choice.is_none();
            let success = choice.as_ref() == Some(&file);
            chosen(Ok(choice.map_or(FileChoice::Cancelled, |path| FileChoice::Selected(vec![FileHandle::local(path)]))));
            let OwnerMsg::StrokeRecordingDelivered(result) = messages.recv_timeout(wait).unwrap() else { panic!("unexpected owner event") };
            assert_eq!(result.is_ok(), canceled || success);
            if canceled { assert_eq!(result, Ok(RecordingDelivery::Cancelled)); }
            assert!(opened.try_recv().is_err());
            assert_eq!(button.delivered(result).is_ok(), canceled || success);
            assert!(!button.view().saving);
            assert!(other.lock().unwrap().status().ready);
            assert_eq!(origin.lock().unwrap().status().ready, !success);
        }
        let records = layer_engine::recording::read(std::fs::File::open(&file).unwrap()).unwrap();
        assert_eq!(records.iter().filter(|r| matches!(r, Record::Raw { .. })).count(), 3);
        assert!(records.iter().any(|r| matches!(r, Record::Begin { .. })));
        assert!(records.iter().any(|r| matches!(r, Record::Predictor(_))));
        assert_eq!(button.view().phase, RecordingPhase::Idle);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stroke_recordings_save_to_chosen_files_without_a_device_path() {
        use crate::{owner_state::RecordingDelivery, stroke_recording::RecordingWork};
        use ctk_runtime::services::*;
        use layer_engine::recording::{Record, Recording, RecordingPhase};
        struct Shared(Arc<Mutex<Vec<u8>>>);
        impl PlatformFile for Shared {
            fn name(&self) -> &str { "stroke-recording.capystrokes" }
            fn uri(&self) -> &str { "content://documents/stroke-recording.capystrokes" }
            fn local_path(&self) -> Option<&std::path::Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> { Err(std::io::ErrorKind::Unsupported.into()) }
            fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> { Err(std::io::ErrorKind::Unsupported.into()) }
            fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
                *self.0.lock().unwrap() = bytes;
                done(Ok(()));
            }
        }
        struct Waker;
        impl LoopWaker for Waker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let loc = Localizer::shared(UiLanguage::English);
        let wait = Duration::from_secs(5);
        for empties in [false, true] {
            let (owner, messages) = owner_channel(Arc::new(Waker));
            let chooser = ctk_headless::HeadlessServices::default();
            chooser.set_capabilities(ServiceCapabilities { save_picker_empties_file: empties, ..Default::default() });
            let written = Arc::new(Mutex::new(Vec::new()));
            chooser.answer(FileChoice::Selected(vec![FileHandle::new(Shared(written.clone()))]));
            let mut button = RecordingWork::new(owner, Arc::new(chooser.clone()), crate::test_job_lane());
            let recording = Recording::default();
            button.click(recording.clone(), blank_picture, 0, &loc).unwrap();
            button.click(recording.clone(), blank_picture, 0, &loc).unwrap();
            if empties {
                let OwnerMsg::StrokeRecordingStaged(staged) = messages.recv_timeout(wait).unwrap() else { panic!("unexpected owner event") };
                assert!(chooser.chooser_requests().is_empty(), "the recording is ready before the picker empties the file");
                button.staged(staged, &loc).unwrap();
            }
            let OwnerMsg::StrokeRecordingDelivered(result) = messages.recv_timeout(wait).unwrap() else { panic!("unexpected owner event") };
            assert_eq!(result, Ok(RecordingDelivery::Saved), "save picker empties the file: {empties}");
            button.delivered(result).unwrap();
            assert_eq!(chooser.chooser_requests().len(), 1);
            assert_eq!(button.view().phase, RecordingPhase::Idle);
            let records = layer_engine::recording::read(written.lock().unwrap().as_slice()).unwrap();
            assert!(matches!(records.as_slice(), [Record::Metadata(_), Record::Footer { .. }]));
        }
    }

    #[test]
    fn a_stroke_recording_saves_after_the_picture_it_started_with() {
        use crate::{owner_state::RecordingDelivery, stroke_recording::RecordingWork};
        use ctk_runtime::services::*;
        use layer_engine::recording::{Record, Recording, PICTURE_CHUNK_BYTES};
        struct Waker;
        impl LoopWaker for Waker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let loc = Localizer::shared(UiLanguage::English);
        let (owner, messages) = owner_channel(Arc::new(Waker));
        let chooser = ctk_headless::HeadlessServices::default();
        let dir = std::env::temp_dir().join(format!("capy-recording-{}", layer_core::PortableId::random()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("picture.capystrokes");
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(&file)]));
        let mut button = RecordingWork::new(owner, Arc::new(chooser), crate::test_job_lane());
        let recording = Recording::default();
        let package: Vec<u8> = (0..PICTURE_CHUNK_BYTES * 2 + 7).map(|i| (i % 251) as u8).collect();
        let (release, gate) = mpsc::channel::<()>();
        let painted = package.clone();
        button.click(recording.clone(), || Ok(move || async move { gate.recv().unwrap(); Ok(painted) }), 0, &loc).unwrap();
        button.click(recording.clone(), blank_picture, 0, &loc).unwrap();
        assert!(messages.recv_timeout(Duration::from_millis(200)).is_err(), "the save waits for the picture");
        release.send(()).unwrap();
        let OwnerMsg::StrokeRecordingDelivered(result) = messages.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!("unexpected owner event") };
        assert_eq!(result, Ok(RecordingDelivery::Saved));
        let records = layer_engine::recording::read(std::fs::File::open(&file).unwrap()).unwrap();
        let chunks: Vec<_> = records.iter().filter_map(|record| match record { Record::Picture(chunk) => Some(chunk.len()), _ => None }).collect();
        assert_eq!(chunks, [PICTURE_CHUNK_BYTES, PICTURE_CHUNK_BYTES, 7]);
        assert!(matches!(records[1], Record::Picture(_)), "the picture follows the metadata");
        let saved: Vec<u8> = records.iter().filter_map(|record| match record { Record::Picture(chunk) => Some(chunk.as_slice()), _ => None }).flatten().copied().collect();
        assert_eq!(saved, package);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stroke_recordings_wait_for_a_click_when_the_saved_bytes_outlast_the_gesture() {
        use crate::stroke_recording::RecordingWork;
        use ctk_runtime::services::*;
        use layer_engine::recording::{Recording, RecordingPhase};
        struct Waker;
        impl LoopWaker for Waker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let loc = Localizer::shared(UiLanguage::English);
        let (owner, messages) = owner_channel(Arc::new(Waker));
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.set_capabilities(ServiceCapabilities { save_picker_empties_file: true, ..Default::default() });
        let mut button = RecordingWork::new(owner, Arc::new(chooser.clone()), crate::test_job_lane());
        let recording = Recording::default();
        button.click(recording.clone(), blank_picture, 0, &loc).unwrap();
        button.click(recording.clone(), blank_picture, 0, &loc).unwrap();
        let OwnerMsg::StrokeRecordingStaged(staged) = messages.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!("unexpected owner event") };
        chooser.set_user_activation(false);
        button.staged(staged, &loc).unwrap();
        assert!(chooser.chooser_requests().is_empty());
        assert_eq!(button.view(), layer_ui::snapshot::RecordingButton { phase: RecordingPhase::Ready, saving: false });
        chooser.set_user_activation(true);
        button.click(recording.clone(), blank_picture, 0, &loc).unwrap();
        let OwnerMsg::StrokeRecordingStaged(staged) = messages.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!("unexpected owner event") };
        button.staged(staged, &loc).unwrap();
        assert_eq!(chooser.chooser_requests().len(), 1, "the Save button opens the picker with the gesture it brings");
    }

    #[test]
    fn held_and_released_two_finger_camera_is_painted_in_the_mounted_readout() {
        use layer_ui::{Platform, PreparedWorkspace, WorkspaceCapture};
        let viewport = [1440., 900.];
        let mut session = crate::blank_test_session(DummyRenderer, [1440, 900], Platform::Windows,
            Localizer::shared(UiLanguage::English)).unwrap();
        let layout = WorkspacePreset::Photographer.layout(Platform::Windows);
        assert!(layout.canvas_info.visible);
        session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        session.finish_workspace_startup();
        session.set_viewport(viewport, [1440, 900]).unwrap();
        session.dispatch(UiAction::SetZoom { zoom: 1. }).unwrap();
        let all = UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        let mut snap = UiSnapshot::from_state(session.state(), all, 0).publish_session(&mut session, all, 0);
        let mut host = layer_ui_app::WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snap.clone()), 0);
        let readout = |host: &mut layer_ui_app::WorkspaceHost, ns| {
            let frame = host.build_scene(viewport, 1., None, ns);
            let paint = frame.scene.display_list.commands.iter().find_map(|c| match c {
                ctk_scene::DrawCmd::TextRun(r) if r.text.contains("% · ") => Some(r.text.to_string()),
                _ => None,
            }).expect("mounted view-info text");
            let tree = host.build_accessibility_tree();
            let label = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("canvas-camera")).unwrap().1.label().unwrap();
            assert_eq!(paint, label);
            paint
        };
        assert_eq!(readout(&mut host, 0), "100% · 0°");
        let [x, y, width, height] = session.state().camera.work_area;
        let center = [x + width * 0.5, y + height * 0.5];
        let contact = |dx, dy| [center[0] + dx, center[1] + dy];
        let first = contact(-50., 0.);
        let second = contact(50., 0.);
        let moved = contact(92., 103.);
        let mut readings = Vec::new();
        for (step, (id, phase, position)) in [(1, ContactPhase::Down, first), (2, ContactPhase::Down, second),
            (2, ContactPhase::Move, moved), (2, ContactPhase::Up, moved), (1, ContactPhase::Up, first)].into_iter().enumerate() {
            let ns = (step as u64 + 1) * 16_000_000;
            let change = session.canvas_touch(id, phase, position, viewport, false, ns, layer_ui::TouchCancelReason::Rollback).unwrap().change;
            snap = snap.publish_session(&mut session, change, 0);
            if classify_snapshot_delivery(change.regions, SnapshotSource::CanvasFrame { external_regions: change.regions },
                false, session.engine().has_active_stroke(), false) == SnapshotDelivery::SendNow {
                host.update_snapshot(Arc::new(snap.clone()), ns);
            }
            if step >= 2 {
                let camera = &session.state().camera;
                let expected = format!("{}% · {}°", (camera.zoom * 100.).round(), camera.rotation.to_degrees().round());
                assert_eq!(expected, "175% · 36°", "two real contacts, step {step} {phase:?}");
                readings.push((readout(&mut host, ns), expected));
            }
        }
        assert!(readings.iter().all(|(display, camera)| display == camera), "held, first release, last release: {readings:?}");
    }

    #[test]
    fn brush_settings_tiles_upload_tip_masks_and_texture_previews_once() {
        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }
        let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditBrush }).unwrap();
        let view = session.state().brush_settings.clone().expect("Brush Settings is open");
        let tip = view.pictures(layer_ui::BrushPictureLibrary::Tip).and_then(|pictures| pictures.shown_tile(0)).map(|tile| (tile.id.clone(), tile.preview_side)).expect("the brush shows tips");
        let texture = view.pictures(layer_ui::BrushPictureLibrary::Texture).and_then(|pictures| pictures.shown_tile(1)).map(|tile| (tile.preview_key.clone(), tile.preview_side)).expect("the brush shows textures");
        let (owner, inbox) = owner_channel(Arc::new(NoopWaker));
        let mut images = crate::tile_images::TileImages::new(crate::test_job_lane(), owner);
        let requests = vec![
            layer_ui_app::TileImageRequest { kind: layer_ui_app::TileImage::BrushTip, id: tip.0.clone(), side: tip.1 },
            layer_ui_app::TileImageRequest { kind: layer_ui_app::TileImage::BrushTexture, id: texture.0.clone(), side: texture.1 },
            layer_ui_app::TileImageRequest { kind: layer_ui_app::TileImage::BrushModes, id: "second_mode".into(), side: layer_ui::BrushModePicture::SHEET_SIDE },
        ];
        images.request(&session, requests);
        let uploads: Vec<_> = (0..3).map(|_| {
            let OwnerMsg::TileImageReady(upload) = inbox.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!("a finished tile upload") };
            upload
        }).collect();
        let upload = |key: u64| uploads.iter().find_map(|msg| match msg {
            CompMsg::UploadTexture { key: texture, width, rgba, .. } if texture.id == key => Some((*width, rgba.clone())),
            _ => None,
        });
        let (side, mask) = upload(layer_ui_app::TileImage::BrushTip.key(&tip.0)).expect("the tip mask is uploaded");
        assert_eq!(side, tip.1);
        assert!(mask.chunks(4).all(|px| px.iter().all(|v| *v == px[3])), "tip masks are premultiplied white for the ink tint");
        let (side, gray) = upload(layer_ui_app::TileImage::BrushTexture.key(&texture.0)).expect("the texture preview is uploaded");
        assert_eq!(side, texture.1);
        assert!(gray.chunks(4).all(|px| px[3] == 255 && px[0] == px[1] && px[1] == px[2]));
        let (side, modes) = upload(layer_ui_app::TileImage::BrushModes.key("second_mode")).expect("the pictures of the modes are uploaded");
        assert_eq!(side, layer_ui::BrushModePicture::SHEET_SIDE);
        assert!(modes.chunks(4).all(|px| px.iter().all(|v| *v == px[3])));
        assert!(inbox.recv_timeout(Duration::from_millis(200)).is_err(), "only requested tiles upload");
    }

    #[test]
    fn a_tile_asked_for_before_its_library_loads_uploads_when_the_library_arrives() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        let side = layer_core::tip_masks::TIP_PREVIEW_SIZE;
        let id = format!("tip-{:060}", 7);
        let tip = layer_ui_app::TileImageRequest { kind: layer_ui_app::TileImage::BrushTip, id: id.as_str().into(), side };
        let key = crate::capy_app::tile_image_key(tip.key());
        let uploaded = |owner: &super::fixture::OwnerFixture| {
            owner.compositor_messages().iter().any(|msg| matches!(msg, CompMsg::UploadTexture { key: uploaded, .. } if *uploaded == key))
        };
        owner.send(OwnerMsg::RequestTileImages(vec![tip]));
        for _ in 0..5 { owner.turn(); }
        assert!(!uploaded(&owner), "the tip library has not loaded yet");
        let entry = layer_ui::paper_library::PaperEntry { id, name: "Tip".into(), bytes: 256, preview: vec![128; (side * side) as usize].into() };
        let rt = &mut owner.app_mut().rt;
        let change = rt.session.set_tip_library(vec![entry]).unwrap();
        rt.publish_snapshot(change, SnapshotSource::Action);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !uploaded(&owner) {
            assert!(std::time::Instant::now() < deadline, "the waiting tile uploads once its library arrives");
            owner.turn();
        }
    }

    #[test]
    fn act3_the_drawings_command_asks_the_ui_for_the_drawing_selector() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Drawings });
        owner.turn();
        owner.turn();
        assert!(owner.session().state().requests.is_empty());
        assert!(owner.asked_to_show_drawings());
    }

    #[test]
    fn act16_a_hidden_window_parks_the_canvas_worker_until_it_is_shown() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        for hidden in [true, false] {
            owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(if hidden { Lifecycle::Hidden } else { Lifecycle::Active })));
            owner.turn();
            assert_eq!(owner.worker.hidden(), hidden);
        }
    }

    #[test]
    fn a_playing_filter_rests_while_its_window_is_hidden_and_goes_on_from_there() {
        use layer_render::FrameDemand;
        let mut owner = super::fixture::OwnerFixture::new([1280, 800]);
        let play_ready = |owner: &mut super::fixture::OwnerFixture| {
            owner.turn();
            owner.worker.show_drawing();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            for _ in 0..8 { owner.turn(); }
        };
        play_ready(&mut owner);
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Histogram });
        owner.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "vhs".into() } });
        play_ready(&mut owner);
        assert!(owner.session().engine().animation_time() > 0.0);
        assert_eq!(owner.session().frame_demand(), FrameDemand::Animate);
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Hidden)));
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
        play_ready(&mut owner);
        assert!(!owner.runtime().waiting_for_worker && !owner.session().engine().has_pending_document_edits());
        assert_eq!(owner.session().frame_demand(), FrameDemand::Wait, "a hidden window draws the edit and asks for no more frames");
        let rested = owner.session().engine().animation_time();
        owner.settle(64);
        assert_eq!(owner.session().engine().animation_time(), rested);
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Active)));
        for _ in 0..8 { owner.turn(); }
        let resumed = owner.session().engine().animation_time() - rested;
        assert!((0.0..0.5).contains(&resumed) && resumed > 0.0, "the filter goes on where it rested: {resumed}");
        assert_eq!(owner.session().frame_demand(), FrameDemand::Animate);
    }

    #[test]
    fn act_t_a_phone_sheet_edge_press_resolves_at_its_origin_against_its_own_sheet() {
        use ctk::PointerPhase::{Cancel, Down, Move, Up};
        use layer_ui::Panel;
        use layer_ui_app::TargetQuery;

        let mut h = PhoneRouterHarness::new(false, [390, 844]);
        h.set_finger_drawing(3);

        for end in [Up, Cancel] {
            let a = h.open_panel(Panel::Color);
            let above = [a.x + 40.0, a.y - 12.0];
            h.send_touch(&[(1, Down, above)]);
            assert!(h.drawer_open(), "a press in the band waits before it dismisses");
            h.dismiss_sheet();
            let _ = h.open_panel(Panel::Color);
            h.send_touch(&[(1, end, above)]);
            assert!(h.drawer_open(), "{end:?} of a contact from the replaced sheet leaves the new sheet open");
            h.dismiss_sheet();
        }

        let s = h.open_panel(Panel::Color);
        h.send_touch(&[(2, Down, [s.x + 40.0, s.y - 2.0])]);
        h.send_touch(&[(2, Up, [s.x + 40.0, s.y + 2.0])]);
        assert!(!h.drawer_open(), "a press just outside that lifts inside dismisses like a press outside");

        let s = h.open_panel(Panel::Color);
        h.send_touch(&[(3, Down, [s.x + 40.0, s.y - 12.0])]);
        h.send_touch(&[(3, Cancel, [s.x + 40.0, s.y - 12.0])]);
        assert!(h.drawer_open(), "a cancelled press makes no outside press");
        h.dismiss_sheet();

        let s = h.open_panel(Panel::Color);
        let above = [s.x + 40.0, s.y - 12.0];
        h.send_touch(&[(5, Down, above)]);
        h.send_touch(&[(5, Move, [above[0], above[1] - 30.0])]);
        let grown = h.query(TargetQuery::Drawer).expect("Color stays open while dragged");
        assert!(h.drawer_open() && grown.height > s.height + 10.0, "the sheet moves on claim: {s:?} -> {grown:?}");
        h.owner.clock.advance_ms(16);
        let at = h.owner.clock.now_ns();
        h.route(ctk_runtime::router::RouterInput::Lifecycle {
            state: ctk_runtime::lifecycle::Lifecycle::Inactive,
            scale: 1.0,
            time: ctk_runtime::router::InputTimestamp::same(at),
        });
        h.settle();
        let settled_after_blur = h.query(TargetQuery::Drawer).expect("Color stays open after blur cancel");
        h.send_touch(&[(5, Move, [above[0], above[1] - 90.0])]);
        let after = h.query(TargetQuery::Drawer).expect("Color stays put after blur");
        assert!((after.height - settled_after_blur.height).abs() < 1.0, "a blur cancels the held sheet once and ends the contact: {settled_after_blur:?} vs {after:?}");
    }

    #[test]
    fn act_t_phone_sheet_edge_contacts_cross_the_router_owner_and_ui() {
        use ctk::PointerPhase::{Cancel, Down, Move, Up};
        use ctk_runtime::router::{InputTimestamp, RouterInput};
        use layer_ui::Panel;
        use layer_ui_app::TargetQuery;

        let mut h = PhoneRouterHarness::new(false, [390, 844]);
        h.set_finger_drawing(3);

        let sheet = h.open_panel(Panel::Color);
        let above = [sheet.x + 40.0, sheet.y - 12.0];
        h.send_touch(&[(1, Down, above)]);
        assert!(h.drawer_open(), "the outside press waits for the gesture to decide");
        h.send_touch(&[(1, Up, above)]);
        assert!(!h.drawer_open(), "a tap just outside closes the drawer");

        let sheet = h.open_panel(Panel::Color);
        let above = [sheet.x + 40.0, sheet.y - 12.0];
        h.send_touch(&[(2, Down, above)]);
        h.send_touch(&[(2, Cancel, above)]);
        assert!(h.drawer_open(), "a cancelled contact makes no outside press");

        let cam_before = h.owner.session().camera().clone();
        h.send_touch(&[(3, Down, above)]);
        h.send_touch(&[(4, Down, [195.0, 200.0])]);
        h.send_touch(&[(3, Move, [above[0], above[1] - 40.0]), (4, Move, [195.0, 240.0])]);
        assert!(h.drawer_open(), "a second finger within the chord window hands both to canvas navigation without dismissing (D3)");
        assert_ne!(h.owner.session().camera().zoom, cam_before.zoom, "the two fingers pinch-navigate the canvas");
        h.send_touch(&[(3, Up, [above[0], above[1] - 40.0]), (4, Up, [195.0, 240.0])]);

        let sheet = h.query(TargetQuery::Drawer).expect("Color still open");
        let above = [sheet.x + 40.0, sheet.y - 12.0];
        let modifiers = ctk::KeyModifiers::default();
        h.owner.clock.advance_ms(2_000);
        let time = InputTimestamp::same(h.owner.clock.now_ns());
        h.route(RouterInput::PointerMove { buttons: None, position_logical: above, scale: 1., modifiers, time });
        h.route(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: true, scale: 1., modifiers, press_grant: None, time });
        h.settle();
        assert!(!h.drawer_open(), "a mouse press just outside dismisses on its press, as before");
        h.route(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: false, scale: 1., modifiers, press_grant: None, time });
        h.settle();

        let sheet = h.open_panel(Panel::Color);
        let above = [sheet.x + 40.0, sheet.y - 12.0];
        h.send_touch(&[(5, Down, above)]);
        h.owner.clock.advance_ms(3_000);
        h.settle();
        assert!(h.owner.session().color_picker_overlay().is_none(), "a pending strip Down does not start canvas hold picker");
        h.send_touch(&[(5, Move, [above[0], above[1] - 40.0])]);
        assert!(h.drawer_open(), "the hold declines the sheet and waits for lift to close");
        h.send_touch(&[(5, Up, [above[0], above[1] - 40.0])]);
        assert!(!h.drawer_open(), "lifting after the hold closes the drawer like a press outside");

        let sheet = h.open_panel(Panel::Color);
        let above = [sheet.x + 40.0, sheet.y - 12.0];
        for (dy, phase) in [(0.0, Down), (-40.0, Move), (-80.0, Move), (-80.0, Up)] {
            h.send_touch(&[(0, phase, [above[0], above[1] + dy])]);
        }
        let grown = h.query(TargetQuery::Drawer).expect("Color stays open after the edge drag");
        assert!(h.drawer_open() && grown.height > sheet.height + 40.0, "a drag from just outside grows the sheet: {sheet:?} -> {grown:?}");
    }

    #[test]
    fn a_finger_drags_the_phone_sheet_right_after_the_pen_leaves_and_while_it_passes_over() {
        use ctk::PointerPhase::{Down, Move, Up};
        use layer_ui::Panel;
        use layer_ui_app::TargetQuery;

        for pen_passes_mid_drag in [false, true] {
            let mut h = PhoneRouterHarness::new(false, [390, 844]);
            h.set_finger_drawing(3);
            let sheet = h.open_panel(Panel::Color);
            let above = [sheet.x + 40.0, sheet.y - 12.0];
            h.owner.clock.advance_ms(1_000);
            if !pen_passes_mid_drag { h.send_pen_hover_leave([350.0, 100.0]); }
            for (phase, y) in [(Down, above[1]), (Move, above[1] - 40.0), (Move, above[1] - 200.0), (Up, above[1] - 200.0)] {
                h.owner.clock.advance_ms(16);
                let t = h.owner.clock.now_ns();
                h.send_touch_at(&[(3, phase, [above[0], y])], t, true);
                if pen_passes_mid_drag && y == above[1] - 40.0 { h.send_pen_hover_leave([350.0, 100.0]); }
            }
            let grown = h.query(TargetQuery::Drawer).expect("Color stays open after a sheet drag");
            assert!(h.drawer_open() && grown.height > sheet.height + 40.0, "pen passes mid drag {pen_passes_mid_drag}: {sheet:?} -> {grown:?}");
        }
    }

    #[test]
    fn act_t_a_touch_takes_the_desktop_drag_threshold() {
        use ctk_runtime::router::{ContactRoute, InputTimestamp};
        let system = ctk_runtime::services::SystemSettings { drag_threshold: Some(20), ..Default::default() };
        let mut owner = super::fixture::OwnerFixture::launch([1200, 800], None, system);
        owner.turn();
        assert_eq!(owner.session().touch_policy(), layer_ui::TouchPolicy { hold_ms: 400, double_tap_ms: 300, slop: 20. });
        let touch = crate::owner_state::CanvasTouch { id: 1, phase: ContactPhase::Down, position_physical: [600., 400.],
            time: InputTimestamp { event_ns: 1, receipt_ns: 1 }, route: ContactRoute::Direct, cancel_reason: layer_ui::TouchCancelReason::Rollback, navigation_only: false };
        owner.send(OwnerMsg::Touch(vec![touch]));
        owner.turn();
        assert_eq!(owner.session().touch_policy(), layer_ui::TouchPolicy { hold_ms: 400, double_tap_ms: 300, slop: 20. });

        let updated = ctk_runtime::services::SystemSettings {
            touch_slop_pt: Some(8.4),
            drag_threshold: Some(20),
            long_press_ms: Some(2500),
            double_tap_ms: Some(320),
            ..Default::default()
        };
        owner.send(OwnerMsg::SystemSettings(Arc::new(updated)));
        for (epoch, scale, expected_slop) in [(10, 1.0, 8.4), (11, 2.0, 16.8), (12, 2.5, 21.0), (13, 3.0, 25.2)] {
            owner.send(OwnerMsg::CanvasGeometry {
                layout: Arc::new(ctk_runtime::state::ShellLayout {
                    geometry_epoch: epoch,
                    size: SurfaceSize::Logical([1200, 800]),
                    scale,
                    configured: true,
                    ..Default::default()
                }),
            });
            owner.turn();
            let got = owner.session().touch_policy();
            assert_eq!((got.hold_ms, got.double_tap_ms), (2500, 320));
            assert!((got.slop - expected_slop).abs() < 1e-4, "8.4 pt * {scale} = {expected_slop}, got {}", got.slop);
        }
    }

    #[test]
    fn act_p_a_held_pen_side_button_runs_its_bound_hold_action_until_release() {
        use layer_ui::{CommandId, PreferenceAction};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        for action in [UiAction::Invoke { command: CommandId::KeyboardShortcuts },
            UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: "pen.button.primary".into() } },
            UiAction::Preferences { action: PreferenceAction::ChooseAction { id: "hold.eyedropper".into() } },
            UiAction::CloseSettings] {
            owner.dispatch(action);
            owner.turn();
        }
        let device = Arc::new(content_input::InputDevice {
            id: 4, class: content_input::DeviceClass::Pen,
            identity: content_input::DeviceIdentity { vendor: Some(1), product: Some(2), name: "Pen".into(), serial: 0, hardware_id: 0, os_key: None },
            axes: content_input::Axes::PRESSURE, features: content_input::DeviceFeatures::HOVER, buttons: 2, tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
        });
        let info = Arc::new(crate::capy_app::headless_pen_device_info(&device));
        let mut normalizer = content_input::ContactNormalizer::new();
        let mut hover = |button, time_ns| {
            let sample = content_input::Sample { position: [600., 400.], pressure: 0., tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase: PenPhase::Hover, estimate: None };
            let meta = content_input::BatchMeta::new(Arc::clone(&device), 4, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, time_ns).with_button(button);
            let batch = normalizer.normalize_real(meta, &[sample]).pop().unwrap();
            owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&info) });
            owner.turn();
            owner.session().command(CommandId::Eyedropper).selected
        };
        assert!(!hover(content_input::PressButton::Primary, 1_000_000));
        assert!(hover(content_input::PressButton::Middle, 2_000_000), "holding the lower side button samples colour");
        assert!(!hover(content_input::PressButton::Primary, 3_000_000), "releasing it returns to the brush");
    }

    #[test]
    fn a_pencil_double_tap_or_squeeze_switches_between_the_brush_and_the_eraser() {
        use content_input::PenSwitch;
        use ctk_runtime::router::{ContentEventSink, RoutedContentEvent};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        let sink = crate::capy_app::CapyContentSink::new(owner.sender(), Arc::new(crate::capy_app::wayland_pen_device_info));
        let mut erases_after = |switch| {
            sink.on_content_event(RoutedContentEvent::PenSwitch(switch));
            owner.turn();
            owner.session().command(layer_ui::CommandId::Eraser).selected
        };
        assert!(erases_after(PenSwitch::Eraser));
        assert!(!erases_after(PenSwitch::Eraser), "a second one returns to the brush");
        assert!(erases_after(PenSwitch::Previous), "the last used tool is the eraser");
        assert!(!erases_after(PenSwitch::Previous));
    }

    #[test]
    fn pen_samples_over_the_calibration_panel_move_its_meter_without_drawing() {
        let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        session.frame(0, 0).unwrap();
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::PenPressure }).unwrap();
        let device = Arc::new(content_input::InputDevice {
            id: 4, class: content_input::DeviceClass::Pen,
            identity: content_input::DeviceIdentity { vendor: Some(1), product: Some(2), name: "Pen".into(), serial: 0, hardware_id: 0, os_key: None },
            axes: content_input::Axes::PRESSURE, features: content_input::DeviceFeatures::HOVER, buttons: 1, tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
        });
        let info = crate::capy_app::headless_pen_device_info(&device);
        let sample = |phase, pressure, time_ns| content_input::Sample { position: [600., 400.], pressure, tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase, estimate: None };
        let mut sequence = 0;
        let revision = session.engine().document().revision;
        let mut normalizer = content_input::ContactNormalizer::new();
        for (phase, pressure, time_ns) in [(PenPhase::Down, 0.6, 1_000_000), (PenPhase::Move, 0.8, 2_000_000)] {
            let meta = content_input::BatchMeta::new(Arc::clone(&device), 4, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, 1);
            let batch = normalizer.normalize_real(meta, &[sample(phase, pressure, time_ns)]).pop().unwrap();
            pen_surface_contact(&mut session, &mut sequence, &batch, &info);
        }
        assert!(session.input_ui_pending());
        let change = session.frame(10_000_000, 18_000_000).unwrap();
        assert_ne!(change.regions & layer_ui::regions::PRESSURE_CALIBRATION, 0, "the next frame publishes the meter");
        let marker = session.state().pressure_calibration.as_ref().and_then(|view| view.editor.marker).expect("the panel shows the pen's pressure");
        assert!((marker[0] - 0.8).abs() < 1e-6);
        assert!(!session.engine().has_active_stroke() && session.engine().document().revision == revision, "samples over the panel never draw");
    }

    #[test]
    fn first_admitted_pen_defers_frame_metadata_until_release() {
        let mut session = crate::blank_test_session(DummyRenderer, [1200, 800], Platform::Gtk,
            Localizer::shared(UiLanguage::English)).unwrap();
        session.set_viewport([1200., 800.], [1200, 800]).unwrap();
        session.frame(0, 0).unwrap();
        let stats = layer_ui::Panel::Stats;
        session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetPanelVisible { panel: stats, visible: true } }).unwrap();
        let group = session.state().workspace.layout.panel_group(stats).unwrap();
        session.dispatch(UiAction::SelectPanelTab { group, panel: stats }).unwrap();
        let profile = layer_core::color::ColorProfile::Builtin(layer_core::color::RgbSpace::Srgb);
        let proof = layer_core::color::ProofRecipe::new("Print target ".repeat(64), profile);
        let change = session.set_proof_recipe(Some(proof)).unwrap();
        let revision = layer_ui::proof_panel::PrintProofRevision { renderer: 1, edits: 0 };
        let before = UiSnapshot::from_state(session.state(), change, 0).publish_session_with_proof(&mut session, change, 0, Some(revision),
            |session| layer_ui::proof_panel::PrintProofView::from_recipe(session.engine().document().output().proof.as_ref()));
        let [x, y, w, h] = session.state().camera.work_area;
        let pen = |phase, time_ns| PenEvent {
            device_id: 1, sequence: time_ns, timestamp_ns: time_ns, view_revision: 0,
            surface_position: Point { x: x + w * 0.5, y: y + h * 0.5 },
            pressure: if phase == PenPhase::Down { 1. } else { 0. }, tilt_radians: [0.; 2],
            twist_radians: 0., distance: 0., phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
        };
        let source = SnapshotSource::CanvasFrame { external_regions: 0 };
        session.pen(pen(PenPhase::Down, 1_000_000));
        let down = session.frame(10_000_000, 18_000_000).unwrap();
        assert!(session.engine().has_active_stroke() && session.state().settings.pen_seen);
        let mut reads = UiSnapshot::from_state(session.state(), down, 0);
        let mut next = 0;
        assert!(poll_renderer_stats(&session, &mut reads, 10_000_000, &mut next).is_some(), "captured contact projects fresh renderer telemetry");
        assert!(poll_renderer_stats(&session, &mut reads, 20_000_000, &mut next).is_none());
        assert!(poll_renderer_stats(&session, &mut reads, 210_000_000, &mut next).is_none(), "an unchanged stage does not schedule a frame");
        assert_ne!(down.regions & layer_ui::regions::SETTINGS, 0);
        let active = before.publish_session_with_proof(&mut session, down, 0, Some(revision),
            |_| panic!("pen frame entered the unchanged print-proof worker"));
        assert!(std::ptr::eq(before.proof_print.profile_name.as_deref().unwrap(), active.proof_print.profile_name.as_deref().unwrap()),
            "pen frame copied the unchanged print profile name");
        assert_eq!(classify_snapshot_delivery(down.regions, source, false, true, false), SnapshotDelivery::Defer);
        let configure = SnapshotSource::CanvasFrame { external_regions: layer_ui::regions::LAYOUT };
        assert_eq!(classify_snapshot_delivery(down.regions | layer_ui::regions::LAYOUT, configure, false, true, false), SnapshotDelivery::SendNow);
        session.pen(pen(PenPhase::Up, 20_000_000));
        let up = session.frame(30_000_000, 38_000_000).unwrap();
        assert!(!session.engine().has_active_stroke());
        assert_eq!(classify_snapshot_delivery(up.regions, source, false, false, false), SnapshotDelivery::SendNow);
    }

    #[test]
    fn snapshot_delivery_publishes_command_search_and_unlisted_regions_without_force() {
        let localization = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(
            DummyRenderer,
            [1200, 800],
            Platform::Windows,
            localization,
        )
        .unwrap();
        let search_change = session
            .dispatch(UiAction::Invoke {
                command: layer_ui::CommandId::SearchCommands,
            })
            .unwrap();
        assert_eq!(search_change.regions, layer_ui::regions::COMMAND_SEARCH);
        assert_eq!(
            classify_snapshot_delivery(search_change.regions, SnapshotSource::Change, false, false, false),
            SnapshotDelivery::SendNow
        );
        assert_eq!(
            classify_snapshot_delivery(search_change.regions, SnapshotSource::Change, false, true, true),
            SnapshotDelivery::SendNow
        );

        let future_region = 1u32 << 20;
        let table = [
            (layer_ui::regions::LAYOUT, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow),
            (layer_ui::regions::BRUSH, SnapshotDelivery::SendNow, SnapshotDelivery::Defer, SnapshotDelivery::Defer),
            (layer_ui::regions::DOCUMENT, SnapshotDelivery::SendNow, SnapshotDelivery::Defer, SnapshotDelivery::Defer),
            (layer_ui::regions::COMMANDS, SnapshotDelivery::SendNow, SnapshotDelivery::Defer, SnapshotDelivery::Defer),
            (layer_ui::regions::SETTINGS, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow),
            (layer_ui::regions::CAMERA, SnapshotDelivery::SendNow, SnapshotDelivery::Defer, SnapshotDelivery::Defer),
            (layer_ui::regions::HOST, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow),
            (layer_ui::regions::CUSTOMIZATION, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow),
            (layer_ui::regions::COLOR_PREVIEW, SnapshotDelivery::Skip, SnapshotDelivery::Skip, SnapshotDelivery::Skip),
            (layer_ui::regions::COMMAND_SEARCH, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow),
            (layer_ui::regions::CANVAS_BAR, SnapshotDelivery::SendNow, SnapshotDelivery::Defer, SnapshotDelivery::Defer),
            (layer_ui::regions::HISTOGRAM, SnapshotDelivery::SendNow, SnapshotDelivery::Defer, SnapshotDelivery::Defer),
            (layer_ui::regions::PRESSURE_CALIBRATION, SnapshotDelivery::Skip, SnapshotDelivery::Skip, SnapshotDelivery::Skip),
            (layer_ui::regions::BUBBLES, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow, SnapshotDelivery::SendNow),
            (layer_ui::regions::TILT_CALIBRATION, SnapshotDelivery::Skip, SnapshotDelivery::Skip, SnapshotDelivery::Skip),
            (layer_ui::regions::CANVAS_BAR_GEOMETRY, SnapshotDelivery::Skip, SnapshotDelivery::Skip, SnapshotDelivery::Skip),
            (layer_ui::regions::SETTINGS_BAR, SnapshotDelivery::SendNow, SnapshotDelivery::Defer, SnapshotDelivery::Defer),
        ];
        let covered = table.iter().fold(0u32, |acc, (region, ..)| acc | *region);
        assert_eq!(covered, layer_ui::regions::ALL);

        for (region, idle, stroke, same_slot) in table {
            assert_eq!(
                classify_snapshot_delivery(region, SnapshotSource::Change, false, false, false),
                idle,
                "idle delivery for region {region:#x}"
            );
            assert_eq!(
                classify_snapshot_delivery(region, SnapshotSource::Change, false, true, false),
                stroke,
                "stroke delivery for region {region:#x}"
            );
            assert_eq!(
                classify_snapshot_delivery(region, SnapshotSource::Change, false, false, true),
                same_slot,
                "same-slot delivery for region {region:#x}"
            );
            assert_eq!(
                classify_snapshot_delivery(region, SnapshotSource::Change, true, true, true),
                SnapshotDelivery::SendNow,
                "headroom change must publish region {region:#x}"
            );
        }

        assert_eq!(
            classify_snapshot_delivery(future_region, SnapshotSource::Change, false, false, false),
            SnapshotDelivery::SendNow
        );
        assert_eq!(
            classify_snapshot_delivery(future_region, SnapshotSource::Change, false, true, true),
            SnapshotDelivery::SendNow
        );
    }

    #[test]
    fn post_frame_needs_present_preserves_wakes_and_launch_invalidation_without_spinning_animations() {
        use layer_render::FrameDemand;

        let idle = UiChange::default();
        let canvas_wake = UiChange {
            canvas_wake: true,
            ..Default::default()
        };
        let presentation_wake = UiChange {
            presentation_wake: true,
            ..Default::default()
        };

        assert!(!post_frame_needs_present(&idle, FrameDemand::Wait, false));
        assert!(post_frame_needs_present(&canvas_wake, FrameDemand::Wait, false));
        assert!(post_frame_needs_present(&presentation_wake, FrameDemand::Wait, false));
        assert!(post_frame_needs_present(
            &canvas_wake,
            FrameDemand::WaitUntil(Instant::now() + Duration::from_millis(50)),
            false
        ));
        assert!(post_frame_needs_present(&idle, FrameDemand::Wait, true));

        assert!(!post_frame_needs_present(&canvas_wake, FrameDemand::Animate, false));
        assert!(!post_frame_needs_present(&canvas_wake, FrameDemand::Work, false));

        let (period, phase) = (8_000_000, 10_000_000_000);
        let clock = FrameClock::default();
        clock.observe(phase, period);
        clock.set_present_timing(layer_canvas_host::frame_clock::PresentTiming::Immediate);
        let now = phase + 2_000_000;
        let ctx = PaceContext {
            now_ns: now + 500_000,
            period_ns: period,
            navigating: false,
            stroke_pacing: false,
            fresh_input: false,
        };

        let follow_up = post_frame_needs_present(&canvas_wake, FrameDemand::Wait, false);
        let follow_up_base = if follow_up { Demand::Work } else { Demand::Wait };
        let follow_up_demand = owner_frame_demand(false, follow_up, follow_up_base);
        let mut pace = Pace::Idle;
        assert_eq!(follow_up_demand, Demand::Work);
        assert!(pace.settle(&clock, follow_up_demand, ctx, plain(&clock, now)));

        let anim_wake = post_frame_needs_present(&canvas_wake, FrameDemand::Animate, false);
        let anim_demand = owner_frame_demand(false, anim_wake, Demand::Animate);
        assert_eq!(anim_demand, Demand::Animate);
        assert!(!pace.settle(&clock, anim_demand, ctx, plain(&clock, now)));
        assert_eq!(pace.timer(&clock, false), Some(now + period));
    }

    #[test]
    fn clone_pen_contact_canvas_bar_geometry_does_not_wake_ui() {
        let localization = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(
            DummyRenderer,
            [1200, 800],
            Platform::Windows,
            localization,
        )
        .unwrap();
        session.set_viewport([1200.0, 800.0], [1200, 800]).unwrap();
        let _ = session
            .dispatch(UiAction::Invoke {
                command: layer_ui::CommandId::Clone,
            })
            .unwrap();
        let [wx, wy, ww, wh] = session.state().camera.work_area;
        let disc = [wx + ww * 0.5, wy + wh * 0.5];
        let _ = session
            .input(UiInput::Pointer {
                id: 1,
                phase: ContactPhase::Down,
                kind: PointerKind::Pen,
                button: PointerButton::Primary,
                position: disc,
                time_ns: 1_000_000,
            })
            .unwrap();
        let show_bar = session
            .input(UiInput::Pointer {
                id: 1,
                phase: ContactPhase::Up,
                kind: PointerKind::Pen,
                button: PointerButton::Primary,
                position: disc,
                time_ns: 2_000_000,
            })
            .unwrap();
        assert_ne!(show_bar.change.regions & layer_ui::regions::CANVAS_BAR, 0);
        assert!(session.state().canvas_bar.is_some());
        assert_eq!(
            classify_snapshot_delivery(layer_ui::regions::CANVAS_BAR, SnapshotSource::Change, false, false, false),
            SnapshotDelivery::SendNow
        );
        assert_eq!(
            classify_snapshot_delivery(layer_ui::regions::CANVAS_BAR, SnapshotSource::Change, false, true, false),
            SnapshotDelivery::Defer
        );

        let down = session
            .input(UiInput::Pointer {
                id: 1,
                phase: ContactPhase::Down,
                kind: PointerKind::Pen,
                button: PointerButton::Primary,
                position: [wx + 40.0, wy + 40.0],
                time_ns: 3_000_000,
            })
            .unwrap();
        assert!(down.paint);
        assert_eq!(down.change.regions, layer_ui::regions::CANVAS_BAR_GEOMETRY);
        assert_eq!(
            classify_snapshot_delivery(down.change.regions, SnapshotSource::Change, false, false, false),
            SnapshotDelivery::Skip
        );
        assert_eq!(
            classify_snapshot_delivery(down.change.regions, SnapshotSource::Change, false, true, false),
            SnapshotDelivery::Skip
        );

        let up = session
            .input(UiInput::Pointer {
                id: 1,
                phase: ContactPhase::Up,
                kind: PointerKind::Pen,
                button: PointerButton::Primary,
                position: [wx + 120.0, wy + 40.0],
                time_ns: 4_000_000,
            })
            .unwrap();
        assert!(up.paint);
        assert_eq!(up.change.regions, layer_ui::regions::CANVAS_BAR_GEOMETRY);
        assert_eq!(
            classify_snapshot_delivery(up.change.regions, SnapshotSource::Change, false, false, false),
            SnapshotDelivery::Skip
        );
    }

    #[test]
    fn startup_without_workspaces_adopts_initial_preset_so_layers_drag_returns_to_dock() {
        let localization = Localizer::shared(UiLanguage::English);
        let viewport = [1600.0_f32, 1000.0];
        let mut session = crate::blank_test_session(
            DummyRenderer,
            [1600, 1000],
            layer_ui::Platform::Gtk,
            localization,
        )
        .unwrap();
        session.set_viewport(viewport, [1600, 1000]).unwrap();
        finish_startup_without_workspaces(&mut session, layer_ui::Platform::Gtk).unwrap();

        let expected = WorkspacePreset::initial(layer_ui::Platform::Gtk, false)
            .layout(layer_ui::Platform::Gtk);
        assert!(session.state().workspace_ready);
        assert_eq!(session.state().workspace.layout.bands, expected.bands);

        let mut host = layer_ui_app::WorkspaceHost::new();
        let mut seq = 0u64;
        let init_change = UiChange {
            revision: session.state().revision,
            regions: layer_ui::regions::ALL,
            ..Default::default()
        };
        let mut snap = UiSnapshot::from_state(session.state(), init_change, seq)
            .publish_session(&mut session, init_change, seq);
        host.update_snapshot(Arc::new(snap.clone()), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);

        let before = serde_json::json!([
            &session.state().workspace.layout.bands,
            &session.state().workspace.layout.floating,
            &session.state().workspace.layout.collapsed
        ]);
        let grip = host
            .target_rect(layer_ui_app::TargetQuery::Grip(layer_ui::Panel::Layers))
            .expect("layers grip");
        let start = [grip.x + grip.width * 0.25, grip.y + grip.height * 0.5];
        let wa = session.layout(viewport).work_area;
        let float = [wa.x + wa.width * 0.5, wa.y + wa.height * 0.5];
        for (idx, (phase, pos)) in [
            (ctk::PointerPhase::Down, start),
            (ctk::PointerPhase::Move, [start[0] - 20.0, start[1]]),
            (ctk::PointerPhase::Move, float),
            (ctk::PointerPhase::Move, start),
            (ctk::PointerPhase::Up, start),
        ]
        .into_iter()
        .enumerate()
        {
            let t = (idx as u64 + 1) * 16_000_000;
            let out = host.dispatch_pointer(ctk::PointerEvent::touch(1, phase, pos, viewport, t));
            for op in out.ops {
                if let layer_ui_app::AppOutputOp::Action(layer_ui_app::SessionCommand::Ui(action)) = op
                    && let Ok(change) = session.dispatch(action)
                {
                    seq += 1;
                    snap = snap.publish_session(&mut session, change, seq);
                }
            }
            host.update_snapshot(Arc::new(snap.clone()), t);
            let _ = host.build_scene(viewport, 1.0, Some(true), t);
        }
        let after = serde_json::json!([
            &session.state().workspace.layout.bands,
            &session.state().workspace.layout.floating,
            &session.state().workspace.layout.collapsed
        ]);
        assert_eq!(after, before);
    }

    #[test]
    fn a_stroke_that_lands_while_its_layer_thumbnail_is_in_flight_asks_for_the_new_revision_at_once_and_shows_only_it() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        let requested = |owner: &super::fixture::OwnerFixture, revision: u64| owner.runtime().thumbnails.pending.iter()
            .find_map(|(&request, &entry)| (entry == (1, false, revision)).then_some(request));
        let drawing = owner.state().document_file.drawing;
        owner.send(OwnerMsg::RequestThumbnails { drawing: drawing + 1, layers: vec![(1, 10, false)], released: Vec::new() });
        owner.turn();
        assert!(requested(&owner, 10).is_none(), "a request made for another drawing is not rendered from this one");
        owner.send(OwnerMsg::RequestThumbnails { drawing, layers: vec![(1, 10, false)], released: Vec::new() });
        owner.turn();
        let before = requested(&owner, 10).expect("the layer thumbnail goes to the canvas worker");
        owner.send(OwnerMsg::RequestThumbnails { drawing, layers: vec![(1, 20, false)], released: Vec::new() });
        owner.turn();
        let after = requested(&owner, 20).expect("the stroke's revision goes to the canvas worker without waiting for the older one");
        let _ = owner.compositor_messages();
        for request in [before, after] {
            owner.send(OwnerMsg::LayerThumbnailReady { request, pixels: Some(([1, 1], vec![0, 0, 0, 255])) });
        }
        owner.turn();
        let shown: Vec<_> = owner.compositor_messages().into_iter().filter_map(|message| match message {
            CompMsg::UploadTexture { key, .. } if key.namespace == layer_ui_app::TextureNamespace::LayerThumb.id() => Some(key),
            _ => None,
        }).collect();
        assert_eq!(shown, vec![layer_thumb_key(drawing, 1, false, 20)], "only the stroke's revision reaches the layer row");
    }

    #[test]
    fn thumbnail_queue_deduplicates_requests_and_defers_uploads_during_active_stroke() {
        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        let (tx, rx) = mpsc::channel();
        let comp_tx = ChannelSender::new(tx, Arc::new(NoopWaker));
        let (owner, inbox) = owner_channel(Arc::new(NoopWaker));
        let mut queue = ThumbnailUploadQueue::new(owner);

        queue.enqueue(vec![(1, 500, false)]);
        let (id, mask, rev) = queue.pop_next_deferred().expect("initial thumbnail");
        assert_eq!((id, mask, rev), (1, false, 500));
        let req1 = queue.alloc_req_id();
        queue.mark_pending(req1, id, mask, rev, 100);

        queue.enqueue(vec![(1, 500, false)]);
        assert!(queue.deferred.is_empty());

        let space = layer_core::color::RgbSpace::DisplayP3;
        let worker = crate::test_job_lane();
        queue.prepare(&worker, layer_render::ReadbackImage {
            request_id: req1, width: 1, height: 2, stride: 8,
            bytes: vec![200, 150, 50, 87, 255, 0, 255, 255, 123, 66, 40, 0],
        }, space);
        let OwnerMsg::LayerThumbnailReady { request, pixels } = inbox.recv_timeout(Duration::from_secs(1)).unwrap() else { panic!("expected thumbnail"); };
        let expected = space.convert(layer_core::color::RgbSpace::Srgb, [200., 150., 50.].map(|v| v / 255.))
            .map(|v| ((v.clamp(0., 1.) * 255.).round() * 87. / 255.).round() as u8);
        assert_eq!(pixels.as_ref().unwrap(), &([1, 2], vec![expected[0], expected[1], expected[2], 87, 0, 0, 0, 0]));
        queue.finish(&comp_tx, request, pixels, 0, true);
        assert!(rx.try_recv().is_err());

        queue.enqueue(vec![(1, 500, false)]);
        assert!(queue.deferred.is_empty());
        queue.forget(vec![(1, 499, false)]);
        queue.enqueue(vec![(1, 500, false)]);
        assert!(queue.deferred.is_empty(), "the release of an older revision keeps the newer upload on record");
        queue.forget(vec![(1, 500, false)]);
        queue.enqueue(vec![(1, 500, false)]);
        assert_eq!(queue.deferred.get(&(1, false)), Some(&500), "a thumbnail the compositor handed back is rendered again when its row asks");
        queue.deferred.clear();

        queue.enqueue(vec![(1, 200, false)]);
        let (id2, mask2, rev2) = queue.pop_next_deferred().expect("undo revision");
        assert_eq!((id2, mask2, rev2), (1, false, 200));
        let req2 = queue.alloc_req_id();
        queue.mark_pending(req2, id2, mask2, rev2, 200);
        assert_eq!(queue.complete_pending(req2), Some((1, false, 200)));
        queue.send_or_defer_upload(
            &comp_tx,
            CompMsg::UploadTexture {
                key: layer_thumb_key(0, 1, false, 200),
                pool: layer_thumb_pool(),
                width: 2,
                height: 2,
                rgba: vec![1; 16],
            },
            true,
        );
        assert!(rx.try_recv().is_err());

        queue.flush_deferred_uploads(&comp_tx, true);
        assert!(rx.try_recv().is_err());

        queue.flush_deferred_uploads(&comp_tx, false);
        let msg = rx.try_recv().expect("flushed latest upload");
        assert!(matches!(
            msg,
            CompMsg::UploadTexture { key, .. } if key == layer_thumb_key(0, 1, false, 200)
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn compositor_settled_marks_a11y_dirty_for_drawer_fade() {
        use ctk_runtime::ui::{AppEvent, CtkApp};
        use layer_ui::{
            CustomizationAction, Localizer, Panel, Platform, PreparedWorkspace, UiAction, UiChange,
            UiLanguage, UiSnapshot, WorkspaceCapture, WorkspacePreset, regions,
        };

        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        let (owner, _rx) = owner_channel(Arc::new(NoopWaker));
        let mut app = crate::capy_app::CapyCtkApp::new(
            Arc::new(AtomicBool::new(false)),
            owner,
            Arc::new(CapyChrome::default()),
        );
        app.set_accessibility_active(true);

        let mut session = crate::blank_test_session(
            DummyRenderer,
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = PreparedWorkspace::new(capture).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();

        let layers_group = session
            .state()
            .workspace
            .layout
            .panel_group(Panel::Layers)
            .expect("layers group");
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnCollapsed {
                    group: layers_group,
                    collapsed: true,
                },
            })
            .unwrap();
        let col_id = session.state().workspace.layout.collapsed[0].root;
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnDrawers {
                    column: col_id,
                    drawers: true,
                },
            })
            .unwrap();
        let make_snap = |session: &mut UiSession<DummyRenderer>, prev: Option<&UiSnapshot>, seq| {
            let change = UiChange {
                revision: session.state().revision,
                regions: regions::ALL,
                ..Default::default()
            };
            let snap = match prev {
                Some(p) => p.publish_session(session, change, seq),
                None => UiSnapshot::from_state(session.state(), change, 0)
                    .publish_session(session, change, seq),
            };
            Arc::new(snap)
        };

        let snap0 = make_snap(&mut session, None, 1);
        let _ = app.notify(AppEvent::Snapshot { snapshot: snap0.clone(), now_ns: 0 });
        let _ = app.build_scene([1600.0, 1000.0], 1.0, 0);

        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::ToggleColumnDrawer {
                    group: layers_group,
                    panel: Panel::Layers,
                },
            })
            .unwrap();
        let snap1 = make_snap(&mut session, Some(&snap0), 2);
        let _ = app.notify(AppEvent::Snapshot { snapshot: snap1, now_ns: 10_000_000 });
        let _ = app.build_scene([1600.0, 1000.0], 1.0, 10_000_000);

        let settled = app.notify(AppEvent::CompositorSettled { now_ns: 400_000_000 });
        assert!(settled.dirty.rebuild);
        assert!(settled.dirty.a11y);

        let _ = app.build_scene([1600.0, 1000.0], 1.0, 400_000_000);
        let tree = app.build_a11y_tree();
        let find_author = |id: &str| {
            tree.nodes.iter().find(|(_, node)| node.author_id() == Some(id)).map(|(_, n)| n)
        };
        assert!(find_author("layer-list").and_then(|n| n.bounds()).is_some());
        for aid in ["layer-new", "layer-delete", "layer-opacity", "layer-opacity-slider"] {
            assert!(find_author(aid).is_some(), "missing {aid} after CompositorSettled");
        }
    }

    #[test]
    fn brush_swatch_async_completion_and_lru_eviction_revisit_deliver_fresh_alpha() {
        use ctk_runtime::ui::{AppEvent, CtkApp};
        use layer_render::{BrushStampRequest, ReadbackImage};
        use layer_ui::Platform;
        use std::collections::VecDeque;

        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        #[derive(Default)]
        struct RecordingStampRenderer {
            in_flight: VecDeque<(u64, [u32; 2])>,
            ready: VecDeque<ReadbackImage>,
            request_count: usize,
        }

        impl RecordingStampRenderer {
            fn complete_next(&mut self, alpha_value: u8) -> u64 {
                let (id, [w, h]) = self.in_flight.pop_front().expect("in-flight brush stamp");
                self.ready.push_back(ReadbackImage {
                    request_id: id,
                    width: w,
                    height: h,
                    stride: w,
                    bytes: vec![alpha_value; (w * h) as usize],
                });
                id
            }
        }

        impl CanvasRenderer for RecordingStampRenderer {
            type Error = std::io::Error;
            fn wet_status(&mut self) -> layer_render::WetStatus {
                Default::default()
            }
            fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
            fn set_display_rate(&mut self, _: u32) {}
            fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> {
                Ok(())
            }
            fn prepare_asset(
                &mut self,
                _: &layer_core::AssetId,
                _: layer_render::HostImage<'_>,
            ) -> Result<(), Self::Error> {
                Ok(())
            }
            fn release_asset(&mut self, _: &layer_core::AssetId) {}
            fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> {
                Ok(())
            }
            fn request_brush_stamp(
                &mut self,
                id: u64,
                request: &BrushStampRequest,
            ) -> Result<bool, Self::Error> {
                self.request_count += 1;
                self.in_flight.push_back((id, request.size));
                Ok(true)
            }
            fn take_brush_stamp(&mut self) -> Option<Result<ReadbackImage, Self::Error>> {
                self.ready.pop_front().map(Ok)
            }
        }

        let localization = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(
            RecordingStampRenderer::default(),
            [1200, 800],
            Platform::Gtk,
            localization,
        )
        .unwrap();
        let mut duplicate = || {
            session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Duplicate }).unwrap();
            session.state().brush.preset
        };
        let (b1, b2) = (duplicate(), duplicate());
        assert!(b1 >= layer_ui::OWN_BRUSH_FIRST && b1 != b2);

        let worker = crate::test_job_lane();
        let (pixel_owner, rx) = owner_channel(Arc::new(NoopWaker));
        let mut uploads = BrushTextureUploads::new(worker.clone(), pixel_owner);
        let next_upload = |uploads: &mut BrushTextureUploads| {
            let OwnerMsg::BrushPixelsReady(ready) = rx.recv_timeout(Duration::from_secs(1)).unwrap()
                else { panic!("pixel receipt") };
            uploads.accept(ready).expect("accepted upload")
        };
        let mut pending = Vec::new();

        enqueue_brush_swatches(&mut pending, vec![(b1, None), (b2, None)]);
        poll_brush_swatches_for(&mut session, &mut pending, &mut uploads);
        assert_eq!(session.renderer_mut().request_count, 1);
        assert_eq!(pending.len(), 2);
        assert!(rx.try_recv().is_err());

        let req1 = session.renderer_mut().complete_next(0x90);
        poll_brush_swatches_for(&mut session, &mut pending, &mut uploads);
        let upload1 = next_upload(&mut uploads);
        let (w1, h1, rev1) = match upload1 {
            CompMsg::UploadTexture { key, width, height, rgba, .. } => {
                assert_eq!(key.id, u64::from(b1));
                assert_eq!(key.revision, req1);
                assert!(!rgba.is_empty());
                assert!(rgba.iter().all(|&b| b == 0x90));
                (width, height, key.revision)
            }
            _ => panic!("unexpected compositor msg"),
        };
        assert_eq!(session.renderer_mut().request_count, 2);
        assert_eq!(pending, vec![(b2, None)]);

        let req2 = session.renderer_mut().complete_next(0xC0);
        poll_brush_swatches_for(&mut session, &mut pending, &mut uploads);
        let upload2 = next_upload(&mut uploads);
        let (w2, h2, rev2) = match upload2 {
            CompMsg::UploadTexture { key, width, height, rgba, .. } => {
                assert_eq!(key.id, u64::from(b2));
                assert_eq!(key.revision, req2);
                assert!(!rgba.is_empty());
                assert!(rgba.iter().all(|&b| b == 0xC0));
                (width, height, key.revision)
            }
            _ => panic!("unexpected compositor msg"),
        };
        assert!(pending.is_empty());

        let (owner, _owner_rx) = owner_channel(Arc::new(NoopWaker));
        let mut app = crate::capy_app::CapyCtkApp::new(
            Arc::new(AtomicBool::new(false)),
            owner,
            Arc::new(CapyChrome::default()),
        );
        let base_tex = layer_ui_app::TextureNamespace::BrushSwatch.texture_base();
        let _ = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(b1, w1, h1, rev1),
            texture_id: base_tex,
        });
        let _ = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(b2, w2, h2, rev2),
            texture_id: base_tex + 1,
        });
        assert_eq!(app.resident_brush_swatch_rev(b1), Some(rev1));
        assert_eq!(app.resident_brush_swatch_rev(b2), Some(rev2));

        enqueue_brush_swatches(&mut pending, vec![(b1, app.resident_brush_swatch_rev(b1))]);
        poll_brush_swatches_for(&mut session, &mut pending, &mut uploads);
        assert_eq!(session.renderer_mut().request_count, 2);
        assert!(pending.is_empty());

        let cap = crate::capy_app::BRUSH_SWATCH_POOL_CAPACITY as u64;
        for slot in 2..=cap {
            let synthetic_id = 10_000 + slot as u32;
            let tex_id = base_tex + (slot % cap);
            let _ = app.notify(AppEvent::TextureReady {
                key: brush_swatch_key(synthetic_id, w1, h1, 100 + slot),
                texture_id: tex_id,
            });
        }
        assert_eq!(app.resident_brush_swatch_rev(b1), None);

        enqueue_brush_swatches(&mut pending, vec![(b1, app.resident_brush_swatch_rev(b1))]);
        poll_brush_swatches_for(&mut session, &mut pending, &mut uploads);
        assert_eq!(session.renderer_mut().request_count, 3);
        assert_eq!(pending, vec![(b1, None)]);

        let req3 = session.renderer_mut().complete_next(0xE0);
        assert_ne!(req3, req1);
        poll_brush_swatches_for(&mut session, &mut pending, &mut uploads);
        let upload3 = next_upload(&mut uploads);
        match upload3 {
            CompMsg::UploadTexture { key, rgba, .. } => {
                assert_eq!(key.id, u64::from(b1));
                assert_eq!(key.revision, req3);
                assert!(!rgba.is_empty());
                assert!(rgba.iter().all(|&b| b == 0xE0));
            }
            _ => panic!("unexpected compositor msg"),
        }
        assert!(pending.is_empty());

        let monoline = layer_core::DefaultBrushPreset::Monoline as u32;
        let mut load_monoline = |app: &mut crate::capy_app::CapyCtkApp, uploads: &mut BrushTextureUploads| {
            for _ in 0..2 {
                enqueue_brush_swatches(&mut pending, vec![(monoline, app.resident_brush_swatch_rev(monoline))]);
                poll_brush_swatches_for(&mut session, &mut pending, uploads);
                assert!(pending.is_empty());
            }
            let CompMsg::UploadTexture { key, width, height, rgba, .. } = next_upload(uploads) else { panic!("Monoline upload") };
            assert_eq!([width, height], layer_ui_kit::components::controls::BrushSwatchTexture::BUNDLED_SIZE);
            assert!(rx.try_recv().is_err());
            app.notify(AppEvent::TextureReady { key, texture_id: base_tex });
            enqueue_brush_swatches(&mut pending, vec![(monoline, app.resident_brush_swatch_rev(monoline))]);
            poll_brush_swatches_for(&mut session, &mut pending, uploads);
            assert!(!uploads.swatch_pending(monoline));
            assert_eq!(session.renderer_mut().request_count, 3);
            rgba
        };
        let first_load = load_monoline(&mut app, &mut uploads);
        app.notify(AppEvent::TextureReady { key: brush_swatch_key(b1, w1, h1, req3), texture_id: base_tex });
        assert_eq!(app.resident_brush_swatch_rev(monoline), None);
        let reload = load_monoline(&mut app, &mut uploads);
        assert!(reload == first_load, "eviction changed the immutable preview");

        let mut preview = BrushPreviewUpload::new(PreviewSource::Toolbar);
        preview.poll(&mut session, &mut uploads);
        assert_eq!(session.renderer_mut().request_count, 3);
        preview.set_token(Some(17));
        uploads.set_preview_token(PreviewSource::Toolbar, Some(17));
        preview.poll(&mut session, &mut uploads);
        assert_eq!(session.renderer_mut().request_count, 4);
        let req = session.renderer_mut().complete_next(0x60);
        preview.poll(&mut session, &mut uploads);
        match next_upload(&mut uploads) {
            CompMsg::UploadTexture { key, pool, width, height, rgba } => {
                assert_eq!(key.id, 17);
                assert_eq!(key.namespace, layer_ui_app::TextureNamespace::BrushStamp.id());
                assert_eq!(pool, brush_stamp_pool(false));
                assert_eq!(key.revision, (u64::from(width) << 32) | u64::from(height));
                assert_eq!(rgba.len(), (width * height * 4) as usize);
                assert!(rgba.iter().all(|&b| b == 0x60));
            }
            _ => panic!("unexpected compositor msg"),
        }
        assert_eq!(preview.known, Some(req));
        assert!(!preview.pending);
        preview.poll(&mut session, &mut uploads);
        assert_eq!(session.renderer_mut().request_count, 4);
        preview.set_token(None);
        uploads.set_preview_token(PreviewSource::Toolbar, None);
        preview.poll(&mut session, &mut uploads);
        assert!(rx.try_recv().is_err());

        session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::EditBrush }).unwrap();
        session.dispatch(layer_ui::UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::PadSize { size: [400., 64.], scale: 1., text: Default::default() } }).unwrap();
        let mut pad = BrushPreviewUpload::new(PreviewSource::Pad);
        pad.set_token(Some(5));
        uploads.set_preview_token(PreviewSource::Pad, Some(5));
        pad.poll(&mut session, &mut uploads);
        assert_eq!(session.renderer_mut().request_count, 5, "an open Brush Settings asks for its pad stroke");
        session.renderer_mut().complete_next(0x70);
        pad.poll(&mut session, &mut uploads);
        match next_upload(&mut uploads) {
            CompMsg::UploadTexture { key, pool, .. } => {
                assert_eq!((key.namespace, key.id), (layer_ui_app::TextureNamespace::StrokePad.id(), 5));
                assert_eq!(pool, brush_stamp_pool(true));
            }
            _ => panic!("unexpected compositor msg"),
        }
        session.dispatch(layer_ui::UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();

        session.frame(1_000_000, 1_000_000).unwrap();
        assert!(session.filter_previews_idle());
        let (decode_owner, decoded_rx) = owner_channel(Arc::new(NoopWaker));
        let mut filters = FilterPreviewUpload::new(decode_owner, crate::test_job_lane());
        let id = session.state().adjustments.first().expect("default catalog includes filters").id.clone();
        let demand = crate::owner_state::FilterPreviewDemand { visible: vec![id.clone()], ..Default::default() };
        filters.set_demand(demand.clone(), 100);
        filters.poll(&session, 100);
        let OwnerMsg::DecodedFilterPreviews { rows } = decoded_rx.recv_timeout(Duration::from_secs(1)).unwrap() else { panic!("expected real bundled preview"); };
        let uploaded = filters.decoded(rows, 200);
        assert_eq!(uploaded.len(), 1);
        assert!(matches!(&uploaded[0], CompMsg::UploadTexture { key, width: 480, height: 80, rgba, .. }
            if *key == crate::capy_app::filter_preview_key(&id) && rgba.len() == 480*80*4));
        filters.set_demand(crate::owner_state::FilterPreviewDemand {
            cached: vec![id], ..demand
        }, 300);
        filters.poll(&session, 300);
        assert!(filters.deadline().is_none());
    }

    #[test]
    fn background_dirty_tab_close_decisions_last_tab_and_tab_order_history() {
        use ctk::{KeyModifiers, KeyPress};
        use ctk_runtime::ui::{AppEvent, AppInput, CtkApp, OutcomeOp};
        use layer_ui::{CloseDecision, Platform};

        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        let base = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("capy-bg-tab-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _ = layer_core::temp_files::set_directory(dir.clone());

        let localization = Localizer::shared(UiLanguage::English);
        let make_session = |path: Option<PathBuf>, title: &str| {
            let doc = layer_ui::new_drawing(200, 160, &localization).unwrap();
            let loc = path.map(|p| DocumentLocation {
                uri: format!("file://{}", p.display()),
                name: title.to_owned(),
            });
            UiSession::from_project_localized_boxed(
                DummyRenderer,
                doc,
                loc,
                [800, 600],
                Platform::Gtk,
                localization.clone(),
            )
            .unwrap()
        };

        let missing_path = dir.join("missing-subdir").join("tab1.capy");
        let valid_path = dir.join("tab1.capy");

        let mut active = make_session(Some(missing_path.clone()), "tab1.capy");
        let mut store = DrawingTabStore::new(&active);
        store.startup_replaceable = false;

        let _ = active
            .dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer })
            .unwrap();
        assert!(active.state().document_file.modified);

        let tab2_session = make_session(None, "tab2.capy");
        store.adopt_session(&mut active, tab2_session, false, None);
        assert_eq!(store.order(), &[1, 2]);
        assert_eq!(store.selected(), 2);
        let tab2_checkpoint = active.engine().checkpoint();
        let failure = store.select_tab(&mut active, "1", |_, _| Err("renderer creation failed".into()), |_, _| Ok(()));
        assert_eq!(failure.unwrap_err(), "renderer creation failed");
        assert!(active.rendering_suspended());
        assert!(active.state().host_error.is_some());
        assert_eq!(store.selected(), 2);
        assert_eq!(active.engine().checkpoint(), tab2_checkpoint);
        assert!(store.entries[&1].parked.is_some());
        active.replace_renderer(DummyRenderer).unwrap();
        assert!(!active.rendering_suspended());
        let parked = store.entries.get_mut(&1).unwrap().parked.take().unwrap();
        assert!(close_drawing_tab_with(&mut store, &mut active, "1", true, |tabs, session, id| {
            tabs.select_tab(session, id, |_, _| Ok(DummyRenderer), |_, _| Ok(()))
        }).unwrap().is_none());
        assert_eq!(store.selected(), 2);
        assert!(!active.state().document_file.close_ready);
        assert!(active.state().requests.is_empty());
        store.entries.get_mut(&1).unwrap().parked = Some(parked);

        assert!(store.reorder("2", Some("1")));
        assert_eq!(store.order(), &[2, 1]);
        assert!(store.order_history(false));
        assert_eq!(store.order(), &[1, 2]);
        assert!(store.order_history(true));
        assert_eq!(store.order(), &[2, 1]);

        let (owner, owner_rx) = owner_channel(Arc::new(NoopWaker));
        let mut app = crate::capy_app::CapyCtkApp::new(
            Arc::new(AtomicBool::new(false)),
            owner.clone(),
            Arc::new(CapyChrome::default()),
        );
        let init_change = UiChange {
            revision: active.state().revision,
            regions: layer_ui::regions::ALL,
            ..Default::default()
        };
        let mut snap = UiSnapshot::from_state(active.state(), init_change, 0)
            .publish_session(&mut active, init_change, 0);
        store.sync_snapshot(&active, &mut snap, None);
        let dirty = snap.document.tabs.iter().find(|tab| tab.id == "1").unwrap();
        assert!(!dirty.active && dirty.modified);
        assert_eq!(dirty.location, format!("file://{}", missing_path.display()));
        let dirty_caption = format!("• {}", dirty.title);
        let selector = snap.drawing_selector_menu.as_ref().unwrap();
        assert!(selector.sections.iter().flatten().any(|row| row.label == dirty_caption
            && matches!(&row.action, Some(UiAction::Phone { action: layer_ui::PhoneAction::Drawing { id: 1, close: false } }))));
        let history: Vec<_> = selector.sections.iter().flatten().filter(|row| matches!(row.action, Some(UiAction::DrawingTabOrder { .. }))).collect();
        assert_eq!(history.iter().map(|row| (&row.action, row.enabled)).collect::<Vec<_>>(),
            [(&Some(UiAction::DrawingTabOrder { redo: false }), true), (&Some(UiAction::DrawingTabOrder { redo: true }), false)]);
        let mut unchanged = snap.publish_session(&mut active, init_change, 1);
        store.sync_snapshot(&active, &mut unchanged, Some(&snap));
        assert_eq!(unchanged.document.tabs, snap.document.tabs);
        assert!(Arc::ptr_eq(unchanged.drawing_selector_menu.as_ref().unwrap(), selector));
        let mut previous_tabs = snap.clone();
        let tab_node = layer_ui_kit::components::header::ids::drawing_tab_node_id(&snap.document.tabs[0].id);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
        let visible = app.build_scene([1600.0, 800.0], 1.0, 0);
        let paints_caption = |built: &ctk_runtime::ui::BuiltAppScene<crate::capy_app::CapyAction>, caption: &str| {
            built.scene.display_list.commands.iter().any(|command| matches!(command,
                ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == caption))
        };
        assert!(paints_caption(&visible, &dirty_caption), "parked dirty tab paints its real marker");
        let _ = app.handle_input(AppInput::AccessibilityAction {
            request: accesskit::ActionRequest {
                action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT,
                target_node: tab_node, data: None,
            },
            now_ns: 0,
        });

        let ctrl = KeyModifiers { ctrl: true, ..Default::default() };
        let ctrl_shift = KeyModifiers { ctrl: true, shift: true, ..Default::default() };
        let undo_out = app.handle_input(AppInput::Key {
            key: KeyPress { keysym: b'z' as u32, utf8: String::new(), modifiers: ctrl }.into(),
            input_ns: 1,
            now_ns: 1,
        });
        assert!(undo_out.consumed);
        let redo_out = app.handle_input(AppInput::Key {
            key: KeyPress { keysym: b'z' as u32, utf8: String::new(), modifiers: ctrl_shift }.into(),
            input_ns: 2,
            now_ns: 2,
        });
        assert!(redo_out.consumed);
        while owner_rx.try_recv().is_ok() {}
        let sink = crate::capy_app::CapyActionSink::new(owner);
        for out in [undo_out, redo_out] {
            for op in out.ops {
                if let OutcomeOp::Action(action) = op {
                    ctk_runtime::state::ActionSink::send_action(&sink, action);
                }
            }
        }
        for (expected_redo, expected_order) in [(false, [1, 2]), (true, [2, 1])] {
            let OwnerMsg::DrawingTabOrderHistory { redo } = owner_rx.try_recv().unwrap() else {
                panic!("focused tab shortcut did not reach owner");
            };
            assert_eq!(redo, expected_redo);
            assert!(store.order_history(redo));
            assert_eq!(store.order(), &expected_order);
        }
        let mut snap = UiSnapshot::from_state(active.state(), init_change, 0).publish_session(&mut active, init_change, 0);
        store.sync_snapshot(&active, &mut snap, None);
        let menu = snap.drawing_selector_menu.unwrap();
        for close in [false, true] {
            assert!(menu.sections.iter().flatten().any(|item| matches!(
                &item.action, Some(UiAction::Phone { action: layer_ui::PhoneAction::Drawing { id: 1, close: c } }) if *c == close
            )));
        }
        assert_eq!(
            undo_redo_shortcut(
                &KeyPress { keysym: b'z' as u32, utf8: String::new(), modifiers: ctrl },
                &active.state().settings,
                Platform::Gtk,
            ),
            Some(false)
        );
        assert_eq!(
            undo_redo_shortcut(
                &KeyPress { keysym: b'y' as u32, utf8: String::new(), modifiers: ctrl },
                &active.state().settings,
                Platform::Gtk,
            ),
            Some(true)
        );

        let select_dummy = |tabs: &mut DrawingTabStore<DummyRenderer>,
                            session: &mut Box<UiSession<DummyRenderer>>,
                            tid: &str| {
            tabs.select_tab(
                session,
                tid,
                |_, _| Ok(DummyRenderer),
                |incoming, prev| {
                    let _ = incoming.inherit_window_state(prev)?;
                    Ok(())
                },
            )
        };

        let request_close = |tabs: &mut DrawingTabStore<DummyRenderer>,
                             session: &mut Box<UiSession<DummyRenderer>>,
                             tid: &str| {
            close_drawing_tab_with(tabs, session, tid, true, select_dummy).unwrap()
        };

        let save_requested = |session: &mut UiSession<DummyRenderer>| {
            let (id, location) = session.state().requests.iter().find_map(|req| match &req.kind {
                layer_ui::HostRequestKind::Document { request: layer_ui::DocumentRequest::Save { location, .. } } => Some((req.id, location.clone())),
                _ => None,
            }).unwrap();
            if let Some(location) = location {
                let expected = session.save_destination_expectation().unwrap();
                assert_eq!(expected.location, location);
                let destination = requests::SaveDestination::existing(expected);
                let job = AtomicBool::new(false);
                let result = requests::CapturedSave::new(session, id, destination)
                    .and_then(|save| save.write(&job, async |_, _| Ok(None)));
                requests::finish_save(session, id, result, &job).unwrap();
            } else {
                session.complete_document_request(id, Ok(false)).unwrap();
            }
        };
        let (switched, _) = request_close(&mut store, &mut active, "1").expect("close started");
        assert!(switched);
        assert_eq!(store.selected(), 1);
        assert!(!active.state().document_file.close_ready);
        let (confirm_id, _) = layer_ui::pending_close_confirm(&active.state().requests)
            .expect("dirty background tab requests close confirm");
        let _ = active.respond_document_close(confirm_id, CloseDecision::Cancel).unwrap();
        assert!(!active.state().document_file.close_ready);
        assert_eq!(store.order(), &[2, 1]);

        assert!(select_dummy(&mut store, &mut active, "2").unwrap());
        let (switched, _) = request_close(&mut store, &mut active, "1").expect("close started");
        assert!(switched);
        let (confirm_id, _) = layer_ui::pending_close_confirm(&active.state().requests).unwrap();
        let _ = active.respond_document_close(confirm_id, CloseDecision::Save).unwrap();
        save_requested(&mut active);
        assert!(!active.state().document_file.close_ready);
        assert_eq!(store.order(), &[2, 1]);

        let valid_tab1 = make_session(Some(valid_path.clone()), "tab1.capy");
        active = valid_tab1;
        let _ = active
            .dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer })
            .unwrap();
        assert!(select_dummy(&mut store, &mut active, "2").unwrap());
        let (switched, _) = request_close(&mut store, &mut active, "1").expect("close started");
        assert!(switched);
        let (confirm_id, _) = layer_ui::pending_close_confirm(&active.state().requests).unwrap();
        let _ = active.respond_document_close(confirm_id, CloseDecision::Save).unwrap();
        save_requested(&mut active);
        assert!(active.state().document_file.close_ready);
        assert!(valid_path.is_file());
        let saved_change = UiChange { revision: active.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        let mut saved = previous_tabs.publish_session(&mut active, saved_change, 2);
        store.sync_snapshot(&active, &mut saved, Some(&previous_tabs));
        let saved_tab = saved.document.tabs.iter().find(|tab| tab.id == "1").unwrap();
        assert!(!saved_tab.modified);
        assert_eq!(saved_tab.location, format!("file://{}", valid_path.display()));
        let saved_caption = saved_tab.title.clone();
        assert!(saved.drawing_selector_menu.as_ref().unwrap().sections.iter().flatten().any(|row|
            row.label == saved_caption && matches!(&row.action, Some(UiAction::Phone { action: layer_ui::PhoneAction::Drawing { id: 1, close: false } }))));
        previous_tabs = saved.clone();
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(saved), now_ns: 2_000 });
        let visible = app.build_scene([1600.0, 800.0], 1.0, 2_000);
        assert!(paints_caption(&visible, &saved_caption));
        assert!(!paints_caption(&visible, &dirty_caption));
        assert!(store
            .close_active_tab(
                &mut active,
                |_, _| Ok(DummyRenderer),
                |incoming, prev| {
                    let _ = incoming.inherit_window_state(prev)?;
                    Ok(())
                },
            )
            .unwrap());
        assert_eq!(store.order(), &[2]);
        let closed_change = UiChange { revision: active.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        let mut closed = previous_tabs.publish_session(&mut active, closed_change, 3);
        store.sync_snapshot(&active, &mut closed, Some(&previous_tabs));
        assert!(closed.document.tabs.iter().all(|tab| tab.id != "1"));
        assert!(!closed.drawing_selector_menu.as_ref().unwrap().sections.iter().flatten().any(|row| matches!(&row.action,
            Some(UiAction::Phone { action: layer_ui::PhoneAction::Drawing { id: 1, .. } }))));
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(closed), now_ns: 3_000 });
        assert!(!paints_caption(&app.build_scene([1600.0, 800.0], 1.0, 3_000), &saved_caption));
        assert_eq!(store.selected(), 2);
        assert_eq!(active.engine().checkpoint(), tab2_checkpoint);
        assert!(!store.order_history(false));

        let _ = active
            .dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer })
            .unwrap();
        let tab3 = make_session(None, "tab3.capy");
        store.adopt_session(&mut active, tab3, false, None);
        assert_eq!(store.order(), &[2, 3]);
        assert_eq!(store.selected(), 3);

        let (switched, _) = request_close(&mut store, &mut active, "2").expect("close started");
        assert!(switched);
        let (confirm_id, _) = layer_ui::pending_close_confirm(&active.state().requests).unwrap();
        let _ = active.respond_document_close(confirm_id, CloseDecision::Discard).unwrap();
        assert!(active.state().document_file.close_ready);
        assert!(store
            .close_active_tab(
                &mut active,
                |_, _| Ok(DummyRenderer),
                |incoming, prev| {
                    let _ = incoming.inherit_window_state(prev)?;
                    Ok(())
                },
            )
            .unwrap());
        assert_eq!(store.order(), &[3]);
        assert_eq!(store.selected(), 3);

        let _ = active
            .dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer })
            .unwrap();
        let (switched, _) = request_close(&mut store, &mut active, "3").expect("last tab close");
        assert!(!switched);
        let (confirm_id, _) = layer_ui::pending_close_confirm(&active.state().requests).unwrap();
        let _ = active.respond_document_close(confirm_id, CloseDecision::Cancel).unwrap();
        assert!(!active.state().document_file.close_ready);
        assert_eq!(store.order(), &[3]);

        let (_, _) = request_close(&mut store, &mut active, "3").expect("last tab close again");
        let (confirm_id, _) = layer_ui::pending_close_confirm(&active.state().requests).unwrap();
        let _ = active.respond_document_close(confirm_id, CloseDecision::Discard).unwrap();
        assert!(active.state().document_file.close_ready);
        let fresh_doc = layer_ui::startup_drawing(None, &localization, crate::test_memory_budget());
        let mut fresh_session = UiSession::from_project_localized_boxed(
            DummyRenderer,
            fresh_doc,
            None,
            [800, 600],
            Platform::Gtk,
            localization.clone(),
        )
        .unwrap();
        fresh_session.mark_startup_drawing();
        store.adopt_session(&mut active, fresh_session, true, None);
        assert_eq!(store.order(), &[3]);
        assert!(!active.state().document_file.modified);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn crash_leftovers(directory: &std::path::Path) -> std::path::PathBuf {
        use layer_ui::{SessionDrawing, SessionManifest};
        let packed = layer_host::StorageRoots::within(directory).sessions().join("packed");
        let crashed = SessionManifest::default()
            .reconcile(vec![SessionDrawing { id: 1, key: "first".into() }, SessionDrawing { id: 2, key: "second".into() }], 1, false)
            .unwrap();
        std::fs::create_dir_all(&packed).unwrap();
        std::fs::write(packed.join("crashed.json"), serde_json::to_vec(&crashed).unwrap()).unwrap();
        for key in ["first", "second"] {
            std::fs::create_dir_all(packed.join(key).join("generations")).unwrap();
            std::fs::write(packed.join(key).join("head.1"), b"not a head").unwrap();
        }
        packed.join("crashed.json")
    }

    type Shown = Option<Arc<layer_ui_kit::components::header::overlays::RecoveryPrompt>>;

    fn pump(owner: &mut super::fixture::OwnerFixture, prompts: &mut Vec<Shown>) {
        owner.turn();
        while let Ok(msg) = owner.ui.try_recv() {
            if let UiMsg::App(CapyUiEvent::SessionRecovery(prompt), _) = msg { prompts.push(prompt); }
        }
    }

    fn pump_for(owner: &mut super::fixture::OwnerFixture, prompts: &mut Vec<Shown>, time: std::time::Duration, done: impl Fn(&[Shown]) -> bool) -> bool {
        let deadline = std::time::Instant::now() + time;
        while std::time::Instant::now() < deadline {
            pump(owner, prompts);
            if done(prompts) { return true; }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        done(prompts)
    }

    #[test]
    fn a_drawing_left_for_later_stays_listed_in_every_owner_ordering() {
        use layer_ui::{RestoreChoice, SessionDrawing, SessionManifest};
        #[derive(Clone, Copy, Debug)]
        enum After { Nothing, Checkpoint, EarlyLater, StaleDiscard, Close }
        let respond = |owner: &mut super::fixture::OwnerFixture, serial, choice| owner.send(OwnerMsg::RespondSessionRecovery { serial, choice });
        let wait = std::time::Duration::from_secs(20);
        for after in [After::Nothing, After::Checkpoint, After::EarlyLater, After::StaleDiscard, After::Close] {
            let directory = std::env::temp_dir().join(format!("capy-owner-later-{}", layer_core::PortableId::random()));
            let list = crash_leftovers(&directory);
            let mut owner = super::fixture::OwnerFixture::with_storage([1200, 800], Some(layer_host::StorageRoots::within(&directory)));
            let mut prompts = Vec::new();
            assert!(pump_for(&mut owner, &mut prompts, wait, |prompts| prompts.len() == 1 && prompts[0].is_some()), "{after:?}: the first drawing is offered");
            let first = prompts[0].as_ref().unwrap().serial;
            respond(&mut owner, first, RestoreChoice::Discard);
            if matches!(after, After::EarlyLater) { respond(&mut owner, first, RestoreChoice::Later); }
            assert!(pump_for(&mut owner, &mut prompts, wait, |prompts| prompts.len() == 3 && prompts[2].is_some()), "{after:?}: the second drawing is offered: {prompts:?}");
            let second = prompts[2].as_ref().unwrap().serial;
            if matches!(after, After::StaleDiscard) {
                respond(&mut owner, first, RestoreChoice::Discard);
                pump_for(&mut owner, &mut prompts, std::time::Duration::from_millis(300), |_| false);
            }
            respond(&mut owner, second, RestoreChoice::Later);
            assert!(pump_for(&mut owner, &mut prompts, wait, |prompts| prompts.len() == 4), "{after:?}: Later closes the prompt: {prompts:?}");
            match after {
                After::Checkpoint => {
                    std::thread::sleep(std::time::Duration::from_millis(layer_host::session_stores::SessionStores::checkpoint_interval_ms() + 100));
                    pump_for(&mut owner, &mut prompts, std::time::Duration::from_secs(1), |_| false);
                }
                After::Close => {
                    owner.send(OwnerMsg::RequestClose);
                    pump_for(&mut owner, &mut prompts, std::time::Duration::from_secs(2), |_| false);
                }
                After::Nothing | After::EarlyLater | After::StaleDiscard => { pump_for(&mut owner, &mut prompts, std::time::Duration::from_millis(500), |_| false); }
            }
            let saved = SessionManifest::read(&list).unwrap().unwrap();
            assert_eq!(saved.drawings, [SessionDrawing { id: 2, key: "second".into() }], "{after:?}");
            assert_eq!(saved.clean_exit, matches!(after, After::Close), "{after:?}: only a closed window records a clean exit");
            assert_eq!(prompts.len(), 4, "{after:?}: no prompt reopens: {prompts:?}");
            drop(owner);
            let _ = std::fs::remove_dir_all(&directory);
        }
    }

    #[test]
    fn an_unreadable_list_offers_its_drawings_before_a_notice_whose_discard_keeps_them() {
        use layer_ui::{RestoreChoice, SessionManifest};
        use layer_ui_kit::components::header::overlays::RecoveryOffer;
        let directory = std::env::temp_dir().join(format!("capy-owner-unreadable-{}", layer_core::PortableId::random()));
        let list = crash_leftovers(&directory);
        std::fs::write(&list, b"{not json").unwrap();
        let packed = list.parent().unwrap().to_path_buf();
        let mut owner = super::fixture::OwnerFixture::with_storage([1200, 800], Some(layer_host::StorageRoots::within(&directory)));
        let respond = |owner: &mut super::fixture::OwnerFixture, serial, choice| owner.send(OwnerMsg::RespondSessionRecovery { serial, choice });
        let wait = std::time::Duration::from_secs(20);
        let mut prompts = Vec::new();
        for shown in [0, 2] {
            assert!(pump_for(&mut owner, &mut prompts, wait, |prompts| prompts.len() == shown + 1 && prompts[shown].is_some()), "drawing {shown} is offered: {prompts:?}");
            let prompt = prompts[shown].clone().unwrap();
            assert!(matches!(prompt.offer, RecoveryOffer::Drawing { .. }), "{prompt:?}");
            respond(&mut owner, prompt.serial, RestoreChoice::Later);
        }
        assert!(pump_for(&mut owner, &mut prompts, wait, |prompts| prompts.len() == 5 && prompts[4].is_some()), "the unreadable list is reported after its drawings: {prompts:?}");
        let notice = prompts[4].clone().unwrap();
        assert_eq!(notice.offer, RecoveryOffer::SetAside);
        respond(&mut owner, notice.serial, RestoreChoice::Discard);
        let set_aside = || std::fs::read_dir(&packed).unwrap().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("preserved-"));
        assert!(pump_for(&mut owner, &mut prompts, wait, |prompts| prompts.len() == 6 && !set_aside()), "Discard removes only the unreadable list: {prompts:?}");
        let mut listed = std::fs::read_dir(&packed).unwrap().flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|extension| extension == "json"))
            .flat_map(|path| SessionManifest::read(&path).unwrap().unwrap().drawings).map(|drawing| drawing.key).collect::<Vec<_>>();
        listed.sort();
        assert_eq!(listed, ["first", "second"], "the drawings stay listed for the next start");
        assert!(["first", "second"].iter().all(|key| packed.join(key).join("head.1").exists()));
        drop(owner);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn rec_3_the_owner_reads_each_shipped_apps_released_settings_workspaces_and_recovery_copies() {
        use layer_host::recovery::SessionLayout;
        use layer_ui_kit::components::header::overlays::RecoveryOffer;
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let drawing = crates.join("layer-ui/tests/compat/1.1.0");
        for release in ["1.0.15", "1.1.0"] {
            let saved = crates.join("layer-workspace/tests/compat").join(release);
            let settings = std::fs::read_to_string(saved.join("settings.json")).unwrap();
            let editing: serde_json::Value = serde_json::from_slice(&std::fs::read(
                crates.join("layer-workspace/tests/compat/expected").join(release).join("editing.json.expected.json")).unwrap()).unwrap();
            for platform in [Platform::Gtk, Platform::Windows, Platform::Mac, Platform::Ios, Platform::Android] {
                let directory = std::env::temp_dir().join(format!("capy-rec-3-{}", layer_core::PortableId::random()));
                let roots = layer_host::StorageRoots::within(&directory);
                for folder in [roots.config.clone(), roots.workspaces()] { std::fs::create_dir_all(folder).unwrap(); }
                std::fs::write(roots.settings(), &settings).unwrap();
                std::fs::copy(saved.join("workspaces.sqlite3"), roots.workspaces().join("workspaces.sqlite3")).unwrap();
                let layout = SessionLayout::released(platform).unwrap();
                let packed = roots.sessions().join("packed");
                std::fs::create_dir_all(layout.stores_path(&packed, "released")).unwrap();
                std::fs::copy(drawing.join("session.json"), layout.manifest_path(&packed, "released")).unwrap();
                let store = layout.stores_path(&packed, "released").join("drawing-a");
                for entry in walkdir(&drawing.join("drawing-a")) {
                    let target = store.join(entry.strip_prefix(drawing.join("drawing-a")).unwrap());
                    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                    std::fs::copy(&entry, target).unwrap();
                }
                let mut owner = super::fixture::OwnerFixture::released(platform, roots.clone());
                let mut prompts = Vec::new();
                let offered = |prompts: &[Shown]| prompts.iter().flatten().any(|prompt| matches!(prompt.offer, RecoveryOffer::Drawing { .. }));
                let ready = |owner: &super::fixture::OwnerFixture, prompts: &[Shown]| owner.runtime().workspaces.as_ref().is_some_and(|workspaces| workspaces.view.ready)
                    && (owner.runtime().recovery_live_keys() == ["drawing-a"] || offered(prompts));
                let deadline = std::time::Instant::now() + Duration::from_secs(30);
                while !ready(&owner, &prompts) && std::time::Instant::now() < deadline {
                    pump(&mut owner, &mut prompts);
                    std::thread::sleep(Duration::from_millis(2));
                }
                let context = format!("{release} {platform:?}");
                assert!(ready(&owner, &prompts), "{context}: the workspace opens and the released recovery copy is found");
                let runtime = owner.runtime();
                let workspaces = runtime.workspaces.as_ref().unwrap();
                assert!(workspaces.view.error.is_none() && !workspaces.manager.in_memory(), "{context}");
                assert_eq!(*workspaces.manager.editing().unwrap(), runtime.session.adopted_editing(serde_json::from_value(editing.clone()).unwrap()).unwrap(), "{context}: palettes, brushes and tools");
                assert_eq!(serde_json::to_value(&runtime.session.state().settings).unwrap(),
                    serde_json::to_value(layer_ui::Settings::restore_localized(&settings, runtime.session.localization())).unwrap(), "{context}: settings");
                drop(owner);
                let _ = std::fs::remove_dir_all(&directory);
            }
        }
    }

    fn walkdir(directory: &std::path::Path) -> Vec<PathBuf> {
        std::fs::read_dir(directory).unwrap().flatten().flat_map(|entry| {
            if entry.file_type().unwrap().is_dir() { walkdir(&entry.path()) } else { vec![entry.path()] }
        }).collect()
    }

    fn settle_until(owner: &mut super::fixture::OwnerFixture, done: impl Fn(&super::fixture::OwnerFixture) -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !done(owner) && std::time::Instant::now() < deadline {
            owner.turn();
            std::thread::sleep(Duration::from_millis(2));
        }
        done(owner)
    }

    #[test]
    fn rec_6_quitting_waits_for_a_save_in_flight_and_asks_nothing() {
        let directory = std::env::temp_dir().join(format!("capy-rec-6-quit-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&directory).unwrap();
        let _ = layer_core::temp_files::set_directory(directory.clone());
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(ctk_runtime::services::FileChoice::Selected(vec![ctk_runtime::services::FileHandle::local(directory.join("drawing.capy"))]));
        let mut owner = super::fixture::OwnerFixture::with_platform([1200, 800], None, Arc::new(chooser));
        owner.hold_lane("capy-file-requests", true);
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| owner.runtime().session.state().document_file.busy), "the save is in flight");
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
        owner.send(OwnerMsg::RequestClose);
        for _ in 0..20 { owner.turn(); }
        assert!(!owner.closing(), "quitting waits for the save");
        owner.hold_lane("capy-file-requests", false);
        assert!(settle_until(&mut owner, |owner| owner.closing()), "the window closes once the save settles");
        let state = owner.runtime().session.state();
        assert!(state.document_file.modified, "the edit made during the save is not marked saved");
        assert!(layer_ui::pending_close_confirm(&state.requests).is_none(), "quitting keeps the drawing without asking");
        drop(owner);
        let _ = std::fs::remove_dir_all(&directory);
    }

    fn settle_answering_contexts(owner: &mut super::fixture::OwnerFixture, done: impl Fn(&super::fixture::OwnerFixture) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(owner) && Instant::now() < deadline {
            owner.worker.release_contexts(layer_core::EvaluationContext::default());
            owner.worker.hold_contexts();
            owner.turn();
            std::thread::sleep(Duration::from_millis(2));
        }
        done(owner)
    }

    #[test]
    fn the_owner_stops_only_after_its_export_lanes_drain() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.worker.hold_contexts();
        owner.hold_lane("capy-export-previews", true);
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ExportDocument });
        assert!(settle_answering_contexts(&mut owner, |owner| owner.session().export_dialog().is_some_and(|dialog| dialog.view.show_comparison && !dialog.view.preview_ready)),
            "the export comparison waits on its held lane");
        owner.hold_lane("capy-file-requests", true);
        owner.shut_down_releasing(&["capy-export-previews", "capy-file-requests"]);
    }

    #[test]
    fn rec_6_edits_go_on_while_recovery_is_held_and_closing_waits_only_for_the_held_job() {
        use layer_ui::RestoreChoice;
        let directory = std::env::temp_dir().join(format!("capy-rec-6-held-{}", layer_core::PortableId::random()));
        crash_leftovers(&directory);
        let mut owner = super::fixture::OwnerFixture::with_storage([1200, 800], Some(layer_host::StorageRoots::within(&directory)));
        let mut prompts = Vec::new();
        assert!(pump_for(&mut owner, &mut prompts, Duration::from_secs(20), |prompts| prompts.len() == 1 && prompts[0].is_some()), "a drawing is offered");
        owner.hold_lane("capy-recovery", true);
        let serial = prompts[0].as_ref().unwrap().serial;
        owner.send(OwnerMsg::RespondSessionRecovery { serial, choice: RestoreChoice::Discard });
        let layers = |owner: &super::fixture::OwnerFixture| owner.runtime().session.engine().document().artwork.paint.iter().count();
        let before = layers(&owner);
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| layers(owner) == before + 1), "an edit applies while recovery is held");
        owner.send(OwnerMsg::RequestClose);
        for _ in 0..20 { owner.turn(); }
        assert!(owner.runtime().close_state != WindowCloseState::Closed, "the clean-exit checkpoint waits for the held recovery job");
        owner.hold_lane("capy-recovery", false);
        assert!(settle_until(&mut owner, |owner| owner.runtime().close_state == WindowCloseState::Closed), "closing finishes once the held recovery job ends");
        drop(owner);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn bubble_release_schedules_owner_wakes_until_desk_settles_without_extra_messages() {
        use layer_ui::{BubbleAction, BubbleGrab, ContactPhase, ToolVariant};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        let viewport = [1200.0, 800.0];
        let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } };
        for (phase, pos) in [(ContactPhase::Down, [700.0, 400.0]), (ContactPhase::Move, [700.0, 400.0]), (ContactPhase::Up, [700.0, 400.0])] {
            owner.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position: pos, viewport, velocity: None } });
        }
        owner.turn();
        let id = owner.runtime().session.state().workspace.layout.bubbles.bubbles[0].id;
        let bgrab = BubbleGrab::Bubble { id };
        owner.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: bgrab, phase: ContactPhase::Down, position: [700.0, 400.0], viewport, velocity: None } });
        owner.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: bgrab, phase: ContactPhase::Move, position: [620.0, 400.0], viewport, velocity: None } });
        owner.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: bgrab, phase: ContactPhase::Up, position: [620.0, 400.0], viewport, velocity: Some([-900.0, 0.0]) } });
        owner.deliver();
        while owner.ui.try_recv().is_ok() {}
        let mut published_xs = Vec::new();
        let mut wake_frames = 0usize;
        for _ in 0..120 {
            let wake = owner.render_wake();
            while let Ok(msg) = owner.ui.try_recv() {
                if let UiMsg::Snapshot(snap) = msg
                    && let Some(p) = snap.bubble_placements.iter().find(|p| p.id == id)
                {
                    published_xs.push(p.center[0]);
                }
            }
            if wake.is_some() { wake_frames += 1; }
            if !owner.runtime().session.bubbles_moving() { break; }
        }
        assert!(!owner.runtime().session.bubbles_moving(), "desk settled via scheduled owner wakes");
        assert!(wake_frames >= 10, "owner kept scheduling wakes without extra inbox messages: {wake_frames}");
        assert!(published_xs.len() >= 10, "owner published bubble placement snapshots while gliding: {published_xs:?}");
        assert!(published_xs.windows(2).all(|w| w[1] < w[0]), "published positions moved monotonically leftward: {published_xs:?}");
        assert!(*published_xs.last().unwrap() < 560.0, "bubble glided well past 620.0: {published_xs:?}");
        let final_center = owner.runtime().session.state().workspace.layout.bubbles.bubbles[0].center(viewport)[0];
        assert!((*published_xs.last().unwrap() - final_center).abs() < 0.05, "final landed frame was published");
    }

    #[test]
    fn watercolor_moving_lift_keeps_scheduling_frames_without_cursor_input() {
        struct WorkClock {
            now: std::sync::atomic::AtomicU64,
            step: std::sync::atomic::AtomicU64,
        }

        impl WorkClock {
            fn new(start: u64) -> Self {
                Self {
                    now: std::sync::atomic::AtomicU64::new(start),
                    step: std::sync::atomic::AtomicU64::new(0),
                }
            }

            fn set(&self, ns: u64) {
                self.now.store(ns, Ordering::Release);
            }

            fn set_step(&self, ns: u64) {
                self.step.store(ns, Ordering::Release);
            }

            fn current(&self) -> u64 {
                self.now.load(Ordering::Acquire)
            }
        }

        impl ctk_runtime::platform::RuntimeClock for WorkClock {
            fn now_ns(&self) -> u64 {
                let step = self.step.load(Ordering::Acquire);
                self.now.fetch_add(step, Ordering::AcqRel) + step
            }
        }

        let period = FRAME_NS;
        let clock = Arc::new(WorkClock::new(1_000_000_000));
        let mut owner = super::fixture::OwnerFixture::with_clock([1200, 800], clock.clone());
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();

        let mut raf = 1_000_000_000u64;
        for _ in 0..16 {
            raf += period;
            clock.set(raf);
            owner.deliver();
            let _ = owner.render_now();
            owner.worker.handle_commands();
        }
        owner.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::WatercolorWash as u32 });
        for _ in 0..8 {
            raf += period;
            clock.set(raf);
            owner.deliver();
            let _ = owner.render_now();
            owner.worker.handle_commands();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        }

        let input_lag = 4_000_000u64;
        let mut x = 400.0f32;
        raf += period;
        clock.set(raf);
        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: ContactPhase::Down,
            button: PointerButton::Primary,
            position_physical: [x, 400.0],
            time_ns: raf - input_lag,
        });
        owner.deliver();
        let _ = owner.render_now();
        owner.worker.handle_commands();

        for step in 1..=8 {
            raf += period;
            clock.set(raf);
            clock.set_step(1_000_000);
            x += 24.0;
            owner.send(OwnerMsg::Pointer {
                id: 1,
                phase: ContactPhase::Move,
                button: PointerButton::Primary,
                position_physical: [x, 400.0 + (step as f32 * 0.4).sin() * 12.0],
                time_ns: raf - input_lag,
            });
            owner.deliver();
            let _ = owner.render_now();
            owner.worker.handle_commands();
            clock.set_step(0);
        }

        raf += period;
        clock.set(raf);
        clock.set_step(500_000);
        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: ContactPhase::Up,
            button: PointerButton::Primary,
            position_physical: [x + 12.0, 400.0],
            time_ns: raf - input_lag,
        });
        owner.deliver();
        let first_wake = owner.render_now();
        owner.worker.handle_commands();
        clock.set_step(0);
        assert!(owner.session().engine().is_wet(), "the watercolor stroke started a live wet wash");
        assert!(first_wake.is_some(), "the lift frame schedules a follow-up wake while water flows");

        let mut scheduled = first_wake;
        let mut advanced_frames = 0usize;
        let mut last_frames = owner.session().engine().metrics().frames;

        for post_raf in 1..=20 {
            let now_after = clock.current();
            let due_by = raf.saturating_add(period).max(now_after);
            let deadline = scheduled.unwrap_or_else(|| {
                panic!(
                    "post-lift frame {post_raf}: owner returned None while wet wash is still flowing (raf={raf}, now={now_after})"
                )
            });
            assert!(
                deadline > now_after,
                "post-lift frame {post_raf}: scheduled deadline {deadline} must stay strictly after now {now_after}"
            );
            assert!(
                deadline <= due_by.saturating_add(period),
                "post-lift frame {post_raf}: flowing wash dropped to a long timer instead of the next rAF (deadline={deadline}, limit={}, raf={raf}, now={now_after})",
                due_by.saturating_add(period)
            );
            raf += period;
            clock.set(raf);
            clock.set_step(1_500_000);
            let next_due_by = raf.saturating_add(period);
            if deadline <= next_due_by {
                owner.deliver();
                scheduled = owner.render_now();
                owner.worker.handle_commands();
            }
            clock.set_step(0);
            let frames = owner.session().engine().metrics().frames;
            if frames > last_frames {
                advanced_frames += 1;
                last_frames = frames;
            }
        }
        assert!(
            advanced_frames >= 18,
            "flowing wash should advance on nearly every post-lift rAF without cursor input (advanced {advanced_frames}/20)"
        );
    }

    #[test]
    fn frame_pace_and_wait_never_drop_armed_deadlines_across_slow_skipped_or_wait_until_paths() {
        let period = FRAME_NS;
        let t0 = 1_000_000_000u64;
        let unphased = FrameClock::default();
        let mut pace = Pace::Idle;
        let ctx_at = |now_ns, stroke_pacing| PaceContext {
            now_ns,
            period_ns: period,
            navigating: false,
            stroke_pacing,
            fresh_input: false,
        };
        let wait = |clock: &FrameClock, pace: &Pace, now_ns| compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns,
            period_ns: period,
            timer_armed: pace.timer(clock, false).is_some(),
            next_deadline_ns: pace.timer(clock, false).unwrap_or(0),
            ..idle_input(now_ns, period, 0)
        });

        pace.settle(&unphased, Demand::Animate, ctx_at(t0 + 1_000_000, true), plain(&unphased, t0));
        pace.settle(&unphased, Demand::Animate, ctx_at(t0 + period + 1_000_000, false), plain(&unphased, t0 + period));
        pace.settle(&unphased, Demand::Animate, ctx_at(t0 + 3 * period + 5_000_000, false), plain(&unphased, t0 + 3 * period));
        assert!(wait(&unphased, &pace, t0 + 3 * period + 6_000_000).deadline_ns().is_some(), "unphased slow post-lift frame must keep its armed wake");

        let phased = FrameClock::default();
        phased.observe(t0 + period, period);
        let lead = Lead { stroke: false, ns: phased.lead(period, false) };
        let d0 = phased.next_presentation(t0 + lead.ns - period / 16).unwrap() - lead.ns;
        let mut phased_pace = Pace::Active(plan(&phased, d0, Some(lead)));
        let late_start = d0 + period - 2_000_000;
        let late_after = late_start + 5_000_000;
        phased_pace.settle(&phased, Demand::Animate, ctx_at(late_after, false), plain(&phased, late_start));
        assert!(wait(&phased, &phased_pace, late_after).deadline_ns().is_some(), "phased frame finishing past next_grid must keep its armed wake");

        let skip_deadline = t0 + 5_000_000;
        let mut skip_pace = Pace::Active(plan(&unphased, skip_deadline, None));
        assert_eq!(skip_pace.admit(&unphased, Demand::Animate, ctx_at(skip_deadline - 200_000, false), false, false), None);
        assert!(wait(&unphased, &skip_pace, skip_deadline + 100_000).deadline_ns().is_some(), "skipped render whose deadline crosses before next_wake must still wake");

        let until_deadline = t0 + 10_000_000;
        let mut until_pace = Pace::Idle;
        until_pace.settle(&unphased, Demand::WaitUntil(until_deadline), ctx_at(t0 + 9_500_000, false), plain(&unphased, t0));
        assert!(matches!(until_pace, Pace::Gap(_)));
        let until_wait = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: until_deadline + 100_000,
            period_ns: period,
            timer_armed: true,
            next_deadline_ns: until_deadline,
            ..idle_input(until_deadline + 100_000, period, 0)
        });
        assert!(until_wait.deadline_ns().is_some(), "WaitUntil deadline crossed before next_wake must still wake");

        let earlier_workspace = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: t0,
            period_ns: period,
            timer_armed: true,
            next_deadline_ns: t0 + 2_000_000_000,
            workspace_due_ns: Some(t0 + 50_000_000),
            ..idle_input(t0, period, 0)
        });
        assert_eq!(earlier_workspace.deadline_ns(), Some(t0 + 50_000_000), "workspace tick sooner than WaitUntil must not be masked");
    }

    #[test]
    fn workspace_import_never_reads_file_on_editor_thread() {
        use ctk_runtime::services::{FileHandle, PlatformFile, ReadSeek};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct OffThreadOnlyFile {
            editor_thread: std::thread::ThreadId,
            bytes: Arc<[u8]>,
            reads: Arc<AtomicUsize>,
            worker_seen: Arc<AtomicBool>,
        }
        impl PlatformFile for OffThreadOnlyFile {
            fn name(&self) -> &str { "portable.capyworkspace" }
            fn uri(&self) -> &str { "content://test/portable.capyworkspace" }
            fn local_path(&self) -> Option<&std::path::Path> { None }
            fn byte_len(&self) -> Option<u64> { Some(self.bytes.len() as u64) }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                assert_ne!(std::thread::current().id(), self.editor_thread, "workspace import must never read on editor thread");
                self.reads.fetch_add(1, Ordering::SeqCst);
                if std::thread::current().name() == Some("workspace-storage") {
                    self.worker_seen.store(true, Ordering::SeqCst);
                }
                Ok(Box::new(std::io::Cursor::new(self.bytes.clone())))
            }
            fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
                Err(std::io::Error::other("read-only"))
            }
        }

        let dir = std::env::temp_dir().join(format!("capy-owner-ws-import-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = layer_workspace::HostStore::shared(&dir).unwrap();
        let mgr = layer_workspace::WorkspaceManager::new(store, Platform::Gtk);
        let active = pollster::block_on(mgr.resume_startup("default", 1)).unwrap();
        let exported = pollster::block_on(mgr.export_item(&active.entity.id)).unwrap();

        let reads = Arc::new(AtomicUsize::new(0));
        let worker_seen = Arc::new(AtomicBool::new(false));
        let file = FileHandle::new(OffThreadOnlyFile {
            editor_thread: std::thread::current().id(),
            bytes: Arc::from(exported),
            reads: reads.clone(),
            worker_seen: worker_seen.clone(),
        });
        struct DefaultHost;
        impl HostServices for DefaultHost {
            fn canvas_platform(&self) -> layer_canvas_host::platform::CanvasPlatform {
                layer_canvas_host::platform::CanvasPlatform::test()
            }
            fn workspace_store(&self) -> Option<layer_workspace::HostStore> { None }
            fn system_status(&self) -> Option<crate::SystemStatus> { None }
        }
        let payload = DefaultHost.workspace_import_payload(&file);
        assert_eq!(reads.load(Ordering::SeqCst), 0, "constructing workspace import payload must not read file");

        let (imported, _) = pollster::block_on(mgr.import_workspace_payload_detailed(payload, 2)).unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert!(worker_seen.load(Ordering::SeqCst), "file read must run on workspace-storage worker");
        assert!(!imported.entity.id.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_export_brush_share_mixed_drop_and_startup_sweep() {
        use ctk_runtime::services::{
            ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest, FileHandle,
            Pending, PlatformServices, ServiceCapabilities, SystemSettingsSource,
        };
        use layer_ui::brush_library::BrushLibraryAction;
        use layer_ui::brush_pack::BrushExportTarget;
        use layer_ui::{
            BrushMenuAction, BrushSettingsAction, CommandId, ManagerAction, UiAction, WorkspaceCommand,
            WorkspaceInput,
        };

        struct RecordingShareServices {
            inner: ctk_runtime::services::UnsupportedServices,
            shared: Mutex<Vec<(String, Vec<u8>)>>,
        }
        impl PlatformServices for RecordingShareServices {
            fn capabilities(&self) -> ServiceCapabilities {
                ServiceCapabilities { share_files: true, ..self.inner.capabilities() }
            }
            fn open_uri(&self, uri: &str, done: Completion<()>) { self.inner.open_uri(uri, done); }
            fn choose_files(&self, req: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
                self.inner.choose_files(req, done)
            }
            fn share_files(&self, files: Vec<FileHandle>, done: Completion<()>) {
                use std::io::Read;
                let mut out = self.shared.lock().unwrap();
                for f in files {
                    let mut bytes = Vec::new();
                    f.read().unwrap().read_to_end(&mut bytes).unwrap();
                    out.push((f.name().to_owned(), bytes));
                }
                done(Ok(()));
            }
            fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds { self.inner.clipboard_kinds(source) }
            fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
                self.inner.read_clipboard(source, accept, done)
            }
            fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>) {
                self.inner.write_clipboard(source, payload, done);
            }
            fn system_settings(&self) -> &SystemSettingsSource { self.inner.system_settings() }
        }

        let dir = std::env::temp_dir().join(format!("capy-owner-p7c-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let roots = layer_host::StorageRoots::within(&dir);
        let orphan_pixels = vec![42u8; 64];
        let orphan_png = layer_core::tip_masks::encode_tip_png(8, 8, &orphan_pixels).unwrap();
        let orphan_id = layer_ui::paper_library::sha256_hex(&orphan_png);
        layer_host::papers::admit_brush_assets(&roots.papers(), &std::collections::BTreeMap::from([(orphan_id.clone(), orphan_png)])).unwrap();

        let recorder = Arc::new(RecordingShareServices { inner: Default::default(), shared: Mutex::default() });
        let mut owner = super::fixture::OwnerFixture::released_with(Platform::Android, roots.clone(), recorder.clone());
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert!(settle_until(&mut owner, |o| !o.runtime().session.workspace_read_only() && o.runtime().brush_assets_swept));

        let own_id = {
            owner.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary });
            assert!(settle_until(&mut owner, |o| o.runtime().session.state().brush_settings.is_some()));
            let base = owner.runtime().session.state().brush.preset;
            owner.dispatch(UiAction::BrushSettings {
                action: BrushSettingsAction::Menu { id: base, action: BrushMenuAction::Duplicate },
            });
            assert!(settle_until(&mut owner, |o| o.runtime().session.state().brush.preset >= layer_ui::OWN_BRUSH_FIRST));
            owner.runtime().session.state().brush.preset
        };

        owner.dispatch(UiAction::BrushLibrary {
            action: BrushLibraryAction::RequestExport { target: BrushExportTarget::Brush { id: own_id } },
        });
        assert!(settle_until(&mut owner, |_| recorder.shared.lock().unwrap().iter().any(|(n, _)| n.ends_with(".capybrushes"))));
        let (pack_name, pack_bytes) = recorder.shared.lock().unwrap().pop().unwrap();
        assert!(pack_name.ends_with(".capybrushes"));
        let decoded = layer_host::brush_files::read_capybrushes(
            &mut std::io::Cursor::new(&pack_bytes),
            &mut layer_host::brush_files::BrushJobBudget::for_process(),
            &std::sync::atomic::AtomicBool::new(false),
        ).unwrap();
        assert_eq!(decoded.pack.brushes.len(), 1);

        let ws_id = owner.runtime().workspaces.as_ref().unwrap().manager.active_id().unwrap().to_owned();
        owner.dispatch(UiAction::WorkspaceManager { command: WorkspaceCommand::Manage });
        assert!(settle_until(&mut owner, |o| o.runtime().workspaces.as_ref().unwrap().view.dialog_open()));
        owner.dispatch(UiAction::WorkspaceManager {
            command: WorkspaceCommand::Input {
                input: WorkspaceInput::Action { workspace: ws_id.clone(), action: ManagerAction::Export(ws_id) },
            },
        });
        assert!(settle_until(&mut owner, |_| recorder.shared.lock().unwrap().iter().any(|(n, _)| n.ends_with(".capyworkspace"))));
        let (ws_name, ws_bytes) = recorder.shared.lock().unwrap().pop().unwrap();
        assert!(ws_name.ends_with(".capyworkspace"));
        assert!(std::str::from_utf8(&ws_bytes).unwrap().contains("\"capycanvas-workspace\""));
        owner.dispatch(UiAction::WorkspaceManager {
            command: WorkspaceCommand::Input { input: WorkspaceInput::Dismiss },
        });
        assert!(settle_until(&mut owner, |o| !o.runtime().workspaces.as_ref().unwrap().view.dialog_open()));

        let pack_path = dir.join("dropped.capybrushes");
        let other_path = dir.join("note.png");
        std::fs::write(&pack_path, &pack_bytes).unwrap();
        std::fs::write(&other_path, b"\x89PNG\r\n\x1a\nnot-a-brush").unwrap();
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(pack_path), FileHandle::local(other_path)],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        let expected_set_name = decoded.pack.name.clone().unwrap_or_else(|| "dropped".into());
        assert!(settle_until(&mut owner, |o| {
            let tools = &o.runtime().session.editing_state().tools;
            let resolved = layer_ui::ResolvedLibrary::of(tools);
            resolved.all_sets().iter().any(|&s| s.is_own() && resolved.set_label(tools, s, o.runtime().session.localization()).as_ref() == expected_set_name.as_str())
        }));

        assert!(layer_host::papers::read_tip_png(&roots.papers(), &orphan_id).is_err(), "startup sweep must remove unreferenced orphan brush asset");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mixed_good_and_corrupt_brush_drop_imports_good_reports_bad_and_keeps_undo() {
        use ctk_runtime::services::FileHandle;
        use layer_core::DefaultBrushPreset;
        use layer_ui::brush_pack::{BrushArchiveKind, BrushArchiveManifest, PackBrush, PortableBrushRef};
        use layer_ui::{NoticeActionId, Platform, ResolvedLibrary, UiAction};

        let dir = std::env::temp_dir().join(format!("capy-owner-mixed-brush-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let roots = layer_host::StorageRoots::within(&dir);
        let mut owner = super::fixture::OwnerFixture::released_with(Platform::Gtk, roots.clone(), Arc::new(ctk_headless::HeadlessServices::default()));
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert!(settle_until(&mut owner, |o| !o.runtime().session.workspace_read_only()));
        owner.report_launch_presented();
        owner.turn();

        let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        manifest.name = Some("Good Pack".into());
        manifest.brushes.push(PackBrush {
            uid: layer_core::PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::GPen),
            name: "Clean Ink".into(),
            set: None,
            settings: Default::default(), colors: Default::default(), curves: Default::default(),
            tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
        });
        let mut good_bytes = Vec::new();
        layer_host::brush_files::write_capybrushes(&mut good_bytes, &manifest.into_pack().unwrap(), |_, _| Err(layer_ui::BrushImportRefusal::MissingAsset)).unwrap();
        let good_path = dir.join("good.capybrushes");
        let corrupt_path = dir.join("corrupt.capybrushes");
        std::fs::write(&good_path, &good_bytes).unwrap();
        std::fs::write(&corrupt_path, b"PK\x03\x04damaged-brush-archive").unwrap();

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(good_path), FileHandle::local(corrupt_path)],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        assert!(settle_until(&mut owner, |o| {
            let tools = &o.runtime().session.editing_state().tools;
            let resolved = ResolvedLibrary::of(tools);
            resolved.all_sets().iter().any(|&s| s.is_own() && resolved.set_label(tools, s, o.runtime().session.localization()).as_ref() == "Good Pack")
        }));
        let notice = owner.runtime().session.state().notice.clone().expect("mixed brush drop raises notice");
        assert!(notice.text.contains("corrupt.capybrushes"), "{}", notice.text);
        assert!(notice.actions.iter().any(|a| a.id == NoticeActionId::Undo));

        owner.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) });
        assert!(settle_until(&mut owner, |o| {
            ResolvedLibrary::of(&o.runtime().session.editing_state().tools).all_sets().iter().all(|s| !s.is_own())
        }));

        let assets_dir = roots.papers().join("brush-assets");
        let _ = std::fs::remove_dir_all(&assets_dir);
        std::fs::create_dir_all(roots.papers()).unwrap();
        std::fs::write(&assets_dir, b"block-dir-creation").unwrap();
        let tip_pixels = vec![180u8; 64];
        let tip_id = layer_core::tip_masks::tip_identity(8, 8, &tip_pixels);
        let tip_png = layer_core::tip_masks::encode_tip_png(8, 8, &tip_pixels).unwrap();
        let mut tip_manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        tip_manifest.name = Some("Blocked Tip Pack".into());
        tip_manifest.brushes.push(PackBrush {
            uid: layer_core::PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: "Blocked Tip".into(),
            set: None,
            settings: Default::default(), colors: Default::default(), curves: Default::default(),
            tip: Some(layer_ui::SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&tip_id) }),
            second_tip: None, texture: None, brush_type: None, options: None, meta: None,
        });
        let mut tip_pack_bytes = Vec::new();
        layer_host::brush_files::write_capybrushes(&mut tip_pack_bytes, &tip_manifest.into_pack().unwrap(), |_, _| Ok(tip_png.clone())).unwrap();
        let tip_pack_path = dir.join("blocked-tip.capybrushes");
        let bad_alongside_path = dir.join("corrupt-alongside-admission.capybrushes");
        std::fs::write(&tip_pack_path, &tip_pack_bytes).unwrap();
        std::fs::write(&bad_alongside_path, b"PK\x03\x04damaged-brush-archive").unwrap();

        let before_notice = owner.runtime().session.state().notice.as_ref().map(|n| n.id);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(tip_pack_path), FileHandle::local(bad_alongside_path)],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        assert!(settle_until(&mut owner, |o| o.runtime().session.state().notice.as_ref().map(|n| n.id) != before_notice));
        let err_text = owner.notice().unwrap_or_default();
        assert!(err_text.contains("corrupt-alongside-admission.capybrushes"), "{err_text}");
        assert_eq!(owner.host_error(), None);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_brush_set_in_open_drawer_remeasures_panel_height() {
        use layer_ui::{CommandId, Panel, ToolGroup, ToolbarControl, UiAction};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert!(settle_until(&mut owner, |o| o.runtime().session.state().workspace_ready));

        let tile = owner.runtime().session.state().workspace.layout.panels.iter()
            .find_map(|p| p.tiles().iter().find(|t| matches!(
                t.control,
                ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Paint }
                    | ToolbarControl::Command { command: CommandId::Brush }
            )).map(|t| (p.id, t.id)))
            .expect("Paint Brush tile");

        owner.dispatch(UiAction::SelectBrushSet { group: ToolGroup::Oil });
        assert!(settle_until(&mut owner, |o| o.runtime().session.state().brush.tool == layer_ui::Tool::Brush));
        let tile_action = {
            let change = layer_ui::UiChange { revision: owner.session().state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
            let snap = layer_ui::UiSnapshot::from_state(owner.session().state(), change, 0)
                .publish_session(&mut owner.app_mut().rt.session, change, 0);
            snap.controls.wrap_action(layer_ui::ControlSurface::WorkspaceTiles, UiAction::ActivateTile { panel: tile.0, tile: tile.1 }).unwrap()
        };
        owner.dispatch(tile_action);
        assert!(settle_until(&mut owner, |o| o.runtime().session.state().customization.drawer.is_some()));

        let measured_brushes = |o: &super::fixture::OwnerFixture| {
            o.runtime().session.state().workspace.layout.measurements.iter()
                .find(|m| m.panel == Panel::Brushes)
                .map(|m| m.content_height)
                .unwrap_or(0.0)
        };
        let oil_preset = owner.runtime().session.state().brush.preset;
        let oil_height = measured_brushes(&owner);
        assert!(oil_height > 0.0, "open drawer measured Oil set: {oil_height}");

        owner.dispatch(UiAction::SelectBrushSet { group: ToolGroup::Watercolor });
        assert!(settle_until(&mut owner, |o| o.runtime().session.state().brush.preset != oil_preset));
        owner.turn();
        let watercolor_height = measured_brushes(&owner);
        assert!(
            watercolor_height > oil_height + 40.0,
            "switching from Oil ({oil_height}) to Watercolor ({watercolor_height}) in open drawer must re-measure Panel::Brushes",
        );
    }

    #[test]
    fn sketch_pencil_stroke_with_resting_palm_switches_to_paint_without_canvas_busy_refusal() {
        use content_input::{Axes, BatchMeta, ContactNormalizer, DeviceFeatures, Estimate, InputDevice, PenPhase, Sample, SampleFlags, ToolKind};
        use ctk::{KeyModifiers, PointerPhase};
        use ctk_runtime::router::{ContactInput, InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput};
        use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};
        use layer_ui::WorkspaceCommand;
        use std::num::NonZeroU64;

        let dir = std::env::temp_dir().join(format!("capy-owner-taps-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let roots = layer_host::StorageRoots::within(&dir);
        let mut owner = super::fixture::OwnerFixture::released_detached(Platform::Ios, roots);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert!(settle_until(&mut owner, |o| !o.runtime().session.workspace_read_only()
            && o.runtime().workspaces.as_ref().is_some_and(|w| w.view.ready)));
        owner.dispatch(UiAction::Gallery { action: layer_ui::gallery::GalleryAction::CreateQuick { preset: None } });
        assert!(settle_until(&mut owner, |o| o.runtime().shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| s.gallery.screen == layer_ui::gallery::ScreenMode::Canvas)));

        let initial_ws = owner.runtime().workspaces.as_ref().unwrap().manager.active_id().unwrap().to_owned();
        let target_item = owner.runtime().workspaces.as_ref().unwrap().manager.items().into_iter()
            .find(|item| item.id != initial_ws)
            .expect("second workspace to switch to");
        let target_ws = target_item.id.clone();
        let target_name = target_item.metadata.name.clone();

        let viewport = [1194.0f32, 834.0];
        let scale = 2.0f32;
        owner.send(OwnerMsg::CanvasGeometry {
            layout: Arc::new(ctk_runtime::state::ShellLayout {
                geometry_epoch: 1,
                size: ctk_runtime::state::SurfaceSize::Logical([1194, 834]),
                scale: f64::from(scale),
                configured: true,
                activated: true,
                ..Default::default()
            }),
        });
        owner.turn();

        let mut host = layer_ui_app::WorkspaceHost::with_platform(Platform::Ios);
        host.set_gesture_policy(ctk::GesturePolicy::logical(1.0));
        host.set_reduced_motion(true);
        let mut snap = (**owner.runtime().shared.model.snapshot.load().as_ref().as_ref().expect("initial snapshot")).clone();
        snap.launch = layer_ui::LaunchView {
            visible: false,
            finished: true,
            revealing: false,
            frame: None,
            progress: 1.0,
        };
        let target_choice = snap.layout.workspace_switcher.iter()
            .find(|choice| choice.id != initial_ws)
            .cloned()
            .unwrap_or(layer_ui::WorkspaceChoice { id: target_ws.clone(), name: target_name.clone() });
        let target_ws = target_choice.id;
        let target_name = target_choice.name;
        host.update_snapshot(Arc::new(snap), 0);
        let (built, inventory) = host.build_scene_with_inventory(viewport, scale, Some(true), 2_000_000_000);
        let header_rect = inventory.header.rect;
        let paint_pos = inventory.text_runs.iter().find_map(|run| {
            let in_header = run.rect[1] >= header_rect[1] - 2.0 && run.rect[1] + run.rect[3] <= header_rect[1] + header_rect[3] + 2.0;
            (in_header && run.text == target_name)
                .then_some([run.rect[0] + run.rect[2] * 0.5, run.rect[1] + run.rect[3] * 0.5])
        }).expect("target workspace tab rect");

        let shared = Arc::new(RuntimeCore::default());
        shared.ui.set_hit_regions(built.scene.hit_regions);
        let (comp_tx, _comp_rx) = mpsc::channel();
        let (ui_tx, ui_rx) = mpsc::channel();
        struct TestWaker;
        impl ctk_runtime::platform::LoopWaker for TestWaker {
            fn wake(&self) {}
            fn wait_until(&self, _deadline_ns: Option<u64>) {}
        }
        let mut router = InputRouter::new(
            shared,
            CompSender::new(comp_tx, Arc::new(TestWaker)),
            ShellUiSender::from_channel(ui_tx),
        );

        let device = Arc::new(InputDevice::pen(
            1,
            Axes(Axes::PRESSURE.0 | Axes::TILT.0),
            DeviceFeatures(DeviceFeatures::HISTORY.0 | DeviceFeatures::ESTIMATES.0 | DeviceFeatures::HOVER.0),
            0,
        ));
        let pen_info = crate::capy_app::headless_pen_device_info(&device);
        let mut normalizer = ContactNormalizer::new();
        let make_sample = |phase, logical: [f32; 2], pressure, time_ns, est_token: Option<u64>| Sample {
            position: [logical[0] * scale, logical[1] * scale],
            pressure,
            tilt: [0.0, 0.0],
            twist: 0.0,
            distance: 0.0,
            time_ns,
            phase,
            estimate: est_token.map(|token| Estimate { token: NonZeroU64::new(token).unwrap(), more_expected: true }),
        };
        let route_owner = |owner: &mut super::fixture::OwnerFixture, router: &mut InputRouter, input: RouterInput| {
            let mut actions = Vec::new();
            router.handle(input, |action| actions.push(action));
            for action in actions {
                match action {
                    RouterAction::ContentContact { batch, .. } => {
                        owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&pen_info) });
                    }
                    RouterAction::ContentTouch(touches) => {
                        owner.send(OwnerMsg::Touch(touches.into_iter().map(|t| crate::owner_state::CanvasTouch {
                            route: t.route,
                            id: t.id,
                            phase: match t.phase {
                                PointerPhase::Down => ContactPhase::Down,
                                PointerPhase::Move => ContactPhase::Move,
                                PointerPhase::Up => ContactPhase::Up,
                                PointerPhase::Cancel | PointerPhase::Leave => ContactPhase::Cancel,
                            },
                            position_physical: t.position_physical,
                            time: t.time,
                            cancel_reason: match t.cancel_reason {
                                ctk_runtime::router::TouchCancelReason::Rollback => layer_ui::TouchCancelReason::Rollback,
                                ctk_runtime::router::TouchCancelReason::KeepView => layer_ui::TouchCancelReason::KeepView,
                            },
                            navigation_only: t.navigation_only,
                        }).collect()));
                    }
                    _ => {}
                }
            }
        };

        let t0 = owner.clock.now_ns();
        route_owner(&mut owner, &mut router, RouterInput::Touch {
            scale,
            contacts: vec![TouchInput {
                slot: 1,
                phase: PointerPhase::Down,
                position_logical: Some([600.0, 500.0]),
                press_grant: None,
                time: InputTimestamp::same(t0),
            }],
        });
        owner.turn();

        let t1 = owner.clock.now_ns();
        let stroke_samples = [
            make_sample(PenPhase::Down, [400.0, 350.0], 0.2, t1 + 2_000_000, Some(1)),
            make_sample(PenPhase::Move, [450.0, 360.0], 0.5, t1 + 18_000_000, Some(2)),
            make_sample(PenPhase::Move, [475.0, 365.0], 0.45, t1 + 34_000_000, Some(3)),
            make_sample(PenPhase::Up, [490.0, 370.0], 0.1, t1 + 50_000_000, Some(4)),
        ];
        for sample in stroke_samples {
            let flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
            let meta = BatchMeta::new(Arc::clone(&device), 1, ToolKind::Pen, flags, sample.time_ns);
            for batch in normalizer.normalize_real(meta, &[sample]) {
                route_owner(&mut owner, &mut router, RouterInput::Contact(ContactInput {
                    batch,
                    scale,
                    modifiers: KeyModifiers::default(),
                    press_grant: None,
                }));
            }
            owner.turn();
            if sample.phase != PenPhase::Up {
                assert_eq!(owner.runtime().session.stroke_lifecycle(), layer_ui::StrokeLifecycle::ContactHeld);
            }
        }
        assert_eq!(owner.runtime().session.stroke_lifecycle(), layer_ui::StrokeLifecycle::Committing);

        let t2 = owner.clock.now_ns();
        let tap_samples = [
            make_sample(PenPhase::Hover, [paint_pos[0] - 2.0, paint_pos[1] + 2.0], 0.0, t2 + 2_000_000, None),
            make_sample(PenPhase::Down, paint_pos, 0.05, t2 + 4_000_000, None),
            make_sample(PenPhase::Move, [paint_pos[0] + 3.0, paint_pos[1] + 2.0], 0.3, t2 + 8_000_000, None),
            make_sample(PenPhase::Up, [paint_pos[0] + 3.5, paint_pos[1] + 1.5], 0.02, t2 + 14_000_000, None),
        ];
        for sample in tap_samples {
            let meta = BatchMeta::new(Arc::clone(&device), 1, ToolKind::Pen, SampleFlags::PRIMARY, sample.time_ns);
            for batch in normalizer.normalize_real(meta, &[sample]) {
                route_owner(&mut owner, &mut router, RouterInput::Contact(ContactInput {
                    batch,
                    scale,
                    modifiers: KeyModifiers::default(),
                    press_grant: None,
                }));
            }
        }

        let mut switch_actions = Vec::new();
        for msg in ui_rx.try_iter() {
            match msg {
                ShellUiMsg::PointerHover { position_logical, source, modifiers, input_ns } => {
                    let _ = host.pointer_hover_with(position_logical, source, modifiers, input_ns);
                }
                ShellUiMsg::Pointer { phase, source, position_logical, modifiers, input_ns, .. } => {
                    let ev = ctk::PointerEvent::from_source(source, phase, position_logical, viewport, input_ns)
                        .with_modifiers(modifiers)
                        .with_device_ns(input_ns);
                    let out = host.dispatch_pointer(ev);
                    for op in out.ops {
                        if let layer_ui_app::AppOutputOp::Action(layer_ui_app::SessionCommand::Ui(
                            action @ UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { .. } },
                        )) = op
                        {
                            switch_actions.push(action);
                        }
                    }
                }
                _ => {}
            }
        }
        assert_eq!(
            switch_actions,
            vec![UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: target_ws.clone() } }]
        );

        for action in switch_actions {
            owner.dispatch(action);
        }
        for _ in 0..8 {
            owner.clock.advance_ms(20);
            owner.turn();
        }
        assert!(settle_until(&mut owner, |o| {
            o.runtime().workspaces.as_ref().and_then(|w| w.manager.active_id()).is_some_and(|id| id == target_ws)
        }));
        assert!(owner.runtime().session.state().notice.is_none());
        assert_eq!(owner.runtime().session.engine().metrics().committed_strokes, 1);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blur_during_pen_stroke_retires_contact_so_workspace_switch_succeeds() {
        use content_input::{Axes, BatchMeta, ContactNormalizer, DeviceFeatures, InputDevice, PenPhase, Sample, SampleFlags, ToolKind};
        use layer_ui::WorkspaceCommand;

        let dir = std::env::temp_dir().join(format!("capy-owner-blur-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let roots = layer_host::StorageRoots::within(&dir);
        let mut owner = super::fixture::OwnerFixture::released_detached(Platform::Ios, roots);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert!(settle_until(&mut owner, |o| !o.runtime().session.workspace_read_only()
            && o.runtime().workspaces.as_ref().is_some_and(|w| w.view.ready)));
        owner.dispatch(UiAction::Gallery { action: layer_ui::gallery::GalleryAction::CreateQuick { preset: None } });
        assert!(settle_until(&mut owner, |o| o.runtime().shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| s.gallery.screen == layer_ui::gallery::ScreenMode::Canvas)));

        let initial_ws = owner.runtime().workspaces.as_ref().unwrap().manager.active_id().unwrap().to_owned();
        let target_ws = owner.runtime().workspaces.as_ref().unwrap().manager.items().iter()
            .find(|item| item.id != initial_ws)
            .expect("second workspace")
            .id
            .clone();

        let device = Arc::new(InputDevice::pen(1, Axes(Axes::PRESSURE.0), DeviceFeatures::default(), 0));
        let pen_info = crate::capy_app::headless_pen_device_info(&device);
        let mut normalizer = ContactNormalizer::new();
        let down = normalizer.normalize_real(
            BatchMeta::new(Arc::clone(&device), 1, ToolKind::Pen, SampleFlags::PRIMARY, 10_000_000),
            &[Sample {
                position: [200.0, 200.0],
                pressure: 0.5,
                tilt: [0.0, 0.0],
                twist: 0.0,
                distance: 0.0,
                time_ns: 10_000_000,
                phase: PenPhase::Down,
                estimate: None,
            }],
        );
        for batch in down { owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&pen_info) }); }
        owner.turn();
        assert_eq!(owner.runtime().session.stroke_lifecycle(), layer_ui::StrokeLifecycle::ContactHeld);

        owner.send(OwnerMsg::Blur);
        owner.turn();

        let up = normalizer.normalize_real(
            BatchMeta::new(Arc::clone(&device), 1, ToolKind::Pen, SampleFlags::PRIMARY, 30_000_000),
            &[Sample {
                position: [220.0, 200.0],
                pressure: 0.0,
                tilt: [0.0, 0.0],
                twist: 0.0,
                distance: 0.0,
                time_ns: 30_000_000,
                phase: PenPhase::Up,
                estimate: None,
            }],
        );
        for batch in up { owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&pen_info) }); }
        owner.turn();
        assert_eq!(owner.runtime().session.stroke_lifecycle(), layer_ui::StrokeLifecycle::Idle);

        owner.dispatch(UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: target_ws.clone() } });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().workspaces.as_ref().and_then(|w| w.manager.active_id()).is_some_and(|id| id == target_ws)
        }));
        assert!(owner.runtime().session.state().notice.is_none());

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_native_image_import_route_uses_the_injected_photo_decoder() {
        use ctk_runtime::services::{DataPayload, FileChoice};
        use layer_ui::gallery::GalleryAction;
        use layer_ui::{
            CommandId, EffectAction, FileDropTarget, ImportPromptAction, PreferenceAction,
            PreferenceId, PreferenceValue,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        static DECODER_CALLS: AtomicUsize = AtomicUsize::new(0);
        static LAYERS_CALLS: AtomicUsize = AtomicUsize::new(0);
        fn recording_decoder(
            input: &mut dyn layer_host::photo_reader::Input,
            limits: layer_color::photo::DecodeLimits,
            cancelled: &AtomicBool,
        ) -> Result<layer_color::photo::DecodedPhoto, String> {
            DECODER_CALLS.fetch_add(1, Ordering::SeqCst);
            layer_host::photo_reader::local(input, limits, cancelled)
        }
        fn recording_layers_decoder(
            input: &mut dyn layer_host::photo_reader::Input,
            limits: layer_color::photo::DecodeLimits,
            cancelled: &AtomicBool,
        ) -> Result<layer_color::photo::DecodedLayeredPhoto, String> {
            LAYERS_CALLS.fetch_add(1, Ordering::SeqCst);
            layer_host::photo_reader::local_layers(input, limits, cancelled)
        }

        let tagged_bytes = layer_core::package::preview::Preview::from_rgba(
            [8, 8],
            [180, 90, 40, 255].repeat(64).into(),
        )
        .unwrap()
        .encoded()
        .to_vec();
        let srgb = tagged_bytes.windows(4).position(|kind| kind == b"sRGB").unwrap() - 4;
        let untagged_bytes = [&tagged_bytes[..srgb], &tagged_bytes[srgb + 13..]].concat();

        let dir = std::env::temp_dir().join(format!(
            "capy-owner-decoder-routes-{}",
            layer_core::PortableId::random()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let tagged_path = dir.join("tagged.png");
        let pasted_path = dir.join("pasted.png");
        let untagged_path = dir.join("untagged.png");
        let paper_path = dir.join("paper.png");
        std::fs::write(&tagged_path, &tagged_bytes).unwrap();
        std::fs::write(&pasted_path, &tagged_bytes).unwrap();
        std::fs::write(&untagged_path, &untagged_bytes).unwrap();
        std::fs::write(&paper_path, &tagged_bytes).unwrap();

        let platform = Arc::new(HeldChooser::default());
        DECODER_CALLS.store(0, Ordering::SeqCst);
        LAYERS_CALLS.store(0, Ordering::SeqCst);
        let mut owner = super::fixture::OwnerFixture::with_photo_decoders(
            Some(layer_host::StorageRoots::within(&dir)),
            platform.clone(),
            recording_decoder,
            recording_layers_decoder,
        );
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.listed), "gallery listed");

        let take_chooser = |owner: &mut super::fixture::OwnerFixture| {
            assert!(
                settle_until(owner, |_| !platform.held.lock().unwrap().is_empty()),
                "chooser requested"
            );
            platform.held.lock().unwrap().remove(0)
        };
        let layer_count = |owner: &super::fixture::OwnerFixture| owner.session().state().layers.len();
        let mut expected_calls = 0usize;
        let mut expected_layers = 0usize;

        let paper_layer = layer_ui::occurrence_token(
            layer_core::paper::paper_occurrence(owner.session().engine().document().scene(), None)
                .unwrap(),
        );
        owner.dispatch(UiAction::SelectLayer { id: paper_layer });
        assert!(
            settle_until(&mut owner, |o| {
                o.session()
                    .state()
                    .layer_properties
                    .controls
                    .iter()
                    .any(|c| c.paper.as_ref().is_some_and(|p| p.import.is_some()))
            }),
            "paper library ready"
        );
        owner.dispatch(UiAction::Effect { action: EffectAction::ImportPaper { layer: paper_layer } });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(paper_path)])));
        assert!(settle_until(&mut owner, |o| o.pending_requests() == 0), "paper settles");
        assert_eq!(owner.host_error(), None);
        expected_calls += 1;
        assert_eq!(DECODER_CALLS.load(Ordering::SeqCst), expected_calls, "paper");

        owner.dispatch(UiAction::Gallery { action: GalleryAction::Import });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(tagged_path.clone())])));
        assert!(
            settle_until(&mut owner, |o| {
                o.runtime().gallery.state.import_progress.is_none()
                    && o.runtime()
                        .gallery
                        .state
                        .drawings
                        .iter()
                        .any(|d| d.name == "tagged" && !d.importing)
            }),
            "gallery import settles"
        );
        expected_layers += 1;
        assert_eq!(LAYERS_CALLS.load(Ordering::SeqCst), expected_layers, "gallery");

        let drawing_before = owner.session().engine().document().artwork.id;
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(tagged_path.clone())])));
        assert!(
            settle_until(&mut owner, |o| {
                o.pending_requests() == 0 && o.session().engine().document().artwork.id != drawing_before
            }),
            "open settles"
        );
        assert_eq!(owner.host_error(), None);
        expected_layers += 1;
        assert_eq!(LAYERS_CALLS.load(Ordering::SeqCst), expected_layers, "open");

        let before = layer_count(&owner);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(tagged_path.clone())],
            target: FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        assert!(
            settle_until(&mut owner, |o| o.pending_requests() == 0 && layer_count(o) == before + 1),
            "drop settles"
        );
        assert_eq!(owner.host_error(), None);
        expected_calls += 1;
        assert_eq!(DECODER_CALLS.load(Ordering::SeqCst), expected_calls, "drop");

        let before = layer_count(&owner);
        *platform.clipboard.lock().unwrap() = Some(DataPayload {
            files: vec![FileHandle::local(pasted_path)],
            png: Some(tagged_bytes.into()),
            ..Default::default()
        });
        owner.dispatch(UiAction::Invoke { command: CommandId::PasteImage });
        assert!(
            settle_until(&mut owner, |o| o.pending_requests() == 0 && layer_count(o) == before + 2),
            "paste file and png bytes settle"
        );
        assert_eq!(owner.host_error(), None);
        let labels: Vec<&str> = owner.session().state().layers.iter().map(|l| l.label.as_str()).collect();
        assert!(labels.contains(&"pasted"), "missing pasted file layer: {labels:?}");
        assert!(labels.contains(&"Clipboard image"), "missing pasted png layer: {labels:?}");
        expected_calls += 2;
        assert_eq!(DECODER_CALLS.load(Ordering::SeqCst), expected_calls, "paste file and png bytes");

        owner.dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::MissingProfile,
                value: PreferenceValue::Choice(1),
            },
        });
        let before = layer_count(&owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::ImportImage });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![
            FileHandle::local(untagged_path),
            FileHandle::local(tagged_path),
        ])));
        assert!(
            settle_until(&mut owner, |o| o.session().import_prompt().is_some()),
            "untagged place image prompts"
        );
        expected_calls += 1;
        assert_eq!(DECODER_CALLS.load(Ordering::SeqCst), expected_calls, "place untagged");

        let prompt_id = owner.session().import_prompt().unwrap().id();
        owner.dispatch(UiAction::ImportPrompt {
            id: prompt_id,
            action: ImportPromptAction::Use,
        });
        assert!(
            settle_until(&mut owner, |o| o.pending_requests() == 0 && layer_count(o) == before + 2),
            "resumed place batch finishes"
        );
        assert_eq!(owner.host_error(), None);
        expected_calls += 1;
        assert_eq!(DECODER_CALLS.load(Ordering::SeqCst), expected_calls, "resumed tagged");

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dng_is_refused_in_plain_words_across_import_routes_and_thumbnails() {
        use ctk_runtime::services::{DataPayload, FileChoice};
        use layer_ui::{CommandId, FileDropTarget, GalleryAction, MessageId};

        let mut dng = b"II*\x00\x08\x00\x00\x00".to_vec();
        dng.extend_from_slice(&1u16.to_le_bytes());
        dng.extend_from_slice(&0xC612u16.to_le_bytes());
        dng.extend_from_slice(&1u16.to_le_bytes());
        dng.extend_from_slice(&4u32.to_le_bytes());
        dng.extend_from_slice(&[1, 4, 0, 0]);
        dng.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(
            layer_host::photo_reader::thumbnail(
                &mut std::io::Cursor::new(&dng),
                layer_host::photo_reader::local_preview,
                layer_ui::photo_decode_limits(),
                &AtomicBool::new(false),
            )
            .unwrap_err(),
            layer_color::photo::CAMERA_RAW_UNSUPPORTED
        );

        let dir = std::env::temp_dir().join(format!("capy-owner-dng-refusal-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let dng_path = dir.join("photo.dng");
        let renamed_path = dir.join("renamed.jpg");
        let renamed_abr = dir.join("renamed.abr");
        let raf_path = dir.join("photo.raf");
        std::fs::write(&dng_path, &dng).unwrap();
        std::fs::write(&renamed_path, &dng).unwrap();
        std::fs::write(&renamed_abr, &dng).unwrap();
        std::fs::write(&raf_path, b"FUJIFILMCCD-RAW 0201").unwrap();

        let platform = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::with_platform(
            [1200, 800],
            Some(layer_host::StorageRoots::within(&dir)),
            platform.clone(),
        );
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.listed), "gallery listed");
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.deliver();
        owner.turn();
        assert!(owner.worker.complete_launch_frame());
        owner.settle(16);
        let expected = owner.session().localization().text(MessageId::DOCUMENTS_IMPORT_ERROR_CAMERA_RAW).to_string();
        assert!(!expected.contains("capy:"));
        let drawing_id = owner.session().engine().document().artwork.id;
        let initial_layers = owner.session().state().layers.len();
        let mut last_notice = owner.session().last_notice_id();
        let mut expect_refusal = |owner: &mut super::fixture::OwnerFixture, label: &str| {
            assert!(
                settle_until(owner, |o| {
                    o.pending_requests() == 0
                        && o.runtime().gallery.state.import_progress.is_none()
                        && o.session().state().notice.as_ref().is_some_and(|n| n.id > last_notice)
                }),
                "{label}: pending={} host_error={:?} notice={:?}",
                owner.pending_requests(),
                owner.host_error(),
                owner.session().state().notice
            );
            let notice = owner.session().state().notice.as_ref().unwrap();
            assert_eq!(notice.text, expected, "{label}");
            last_notice = notice.id;
            assert_eq!(owner.session().engine().document().artwork.id, drawing_id, "{label}");
            assert_eq!(owner.session().state().layers.len(), initial_layers, "{label}");
        };
        let take_chooser = |owner: &mut super::fixture::OwnerFixture| {
            assert!(settle_until(owner, |_| !platform.held.lock().unwrap().is_empty()), "chooser");
            platform.held.lock().unwrap().remove(0)
        };

        owner.dispatch(UiAction::Gallery { action: GalleryAction::Import });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(dng_path.clone())])));
        expect_refusal(&mut owner, "gallery import dng");

        owner.dispatch(UiAction::Gallery { action: GalleryAction::Import });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(renamed_abr.clone())])));
        expect_refusal(&mut owner, "gallery import dng as abr");

        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(renamed_path.clone())])));
        expect_refusal(&mut owner, "open renamed");

        owner.dispatch(UiAction::Invoke { command: CommandId::ImportImage });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(dng_path.clone())])));
        expect_refusal(&mut owner, "place dng");

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(renamed_path)],
            target: FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        expect_refusal(&mut owner, "drop renamed");

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(renamed_abr)],
            target: FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        expect_refusal(&mut owner, "drop dng as abr");

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(raf_path)],
            target: FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        expect_refusal(&mut owner, "drop raf");

        *platform.clipboard.lock().unwrap() = Some(DataPayload {
            files: vec![FileHandle::local(dng_path)],
            ..Default::default()
        });
        owner.dispatch(UiAction::Invoke { command: CommandId::PasteImage });
        expect_refusal(&mut owner, "paste dng file");

        *platform.clipboard.lock().unwrap() = Some(DataPayload {
            png: Some(dng.into()),
            ..Default::default()
        });
        owner.dispatch(UiAction::Invoke { command: CommandId::PasteImage });
        expect_refusal(&mut owner, "paste dng bytes");

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_batch_carries_trusted_display_names_through_ask_parking_and_multi_dot_files() {
        use ctk_runtime::services::FileChoice;
        use layer_ui::{
            CommandId, ImportPromptAction, ImportPromptView, PreferenceAction, PreferenceId,
            PreferenceValue,
        };

        let mut untagged_gif = b"GIF89a\x01\x00\x01\x00\x91\x00\x00".to_vec();
        untagged_gif.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        untagged_gif.extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0, 0x3B]);
        let tagged_png = layer_core::package::preview::Preview::from_rgba(
            [8, 8],
            [180, 90, 40, 255].repeat(64).into(),
        )
        .unwrap()
        .encoded()
        .to_vec();

        let dir = std::env::temp_dir().join(format!(
            "capy-owner-open-names-{}",
            layer_core::PortableId::random()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = layer_core::temp_files::set_directory(dir.clone());
        let first_path = dir.join("first.v1.gif");
        let second_path = dir.join("second.v2.3.png");
        let master_path = dir.join("master.v1.capy");
        std::fs::write(&first_path, &untagged_gif).unwrap();
        std::fs::write(&second_path, &tagged_png).unwrap();
        {
            let loc = Localizer::shared(UiLanguage::English);
            let master_doc = layer_ui::new_drawing(32, 32, &loc).unwrap();
            let capture = layer_core::Editor::new(master_doc)
                .capture(1, Default::default())
                .unwrap();
            let prepared = layer_core::package::codec::PreparedPackage::prepare(
                &capture,
                None,
                &AtomicBool::new(false),
            )
            .unwrap();
            let mut out = std::fs::File::create(&master_path).unwrap();
            prepared.write(&mut out, &AtomicBool::new(false)).unwrap();
        }

        let platform = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::with_photo_decoder(
            Some(layer_host::StorageRoots::within(&dir)),
            platform.clone(),
            layer_host::photo_reader::local,
        );
        let take_chooser = |owner: &mut super::fixture::OwnerFixture| {
            assert!(
                settle_until(owner, |_| !platform.held.lock().unwrap().is_empty()),
                "chooser requested"
            );
            platform.held.lock().unwrap().remove(0)
        };

        owner.dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::MissingProfile,
                value: PreferenceValue::Choice(1),
            },
        });
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![
            FileHandle::local(first_path),
            FileHandle::local(second_path),
        ])));
        assert!(
            settle_until(&mut owner, |o| o.session().import_prompt().is_some()),
            "first untagged file prompts Ask"
        );
        let (prompt_id, p3_index) = match owner.session().import_prompt().unwrap() {
            ImportPromptView::Interpret { id, choices, .. } => {
                let p3 = choices
                    .iter()
                    .position(|c| c.contains("P3"))
                    .expect("Display P3 choice");
                (id, p3)
            }
            _ => panic!("expected interpretation prompt"),
        };
        owner.dispatch(UiAction::ImportPrompt {
            id: prompt_id,
            action: ImportPromptAction::Pick { index: p3_index },
        });
        owner.dispatch(UiAction::ImportPrompt {
            id: prompt_id,
            action: ImportPromptAction::Use,
        });
        assert!(
            settle_until(&mut owner, |o| {
                o.pending_requests() == 0 && o.runtime().drawing_tabs.order().len() == 2
            }),
            "two-file Open batch finishes both tabs"
        );
        assert_eq!(owner.host_error(), None);
        assert_eq!(
            owner.session().state().document_file.unsaved_name.as_deref(),
            Some("second.v2.3")
        );
        let tab_order = owner.runtime().drawing_tabs.order().to_vec();
        let first_tab = tab_order[0];
        let parked_first = owner
            .runtime()
            .drawing_tabs
            .entries
            .get(&first_tab)
            .and_then(|e| e.parked.as_deref())
            .expect("first tab parked");
        assert_eq!(
            parked_first.state().document_file.unsaved_name.as_deref(),
            Some("first.v1")
        );
        assert_eq!(
            parked_first.engine().document().composition().color.space,
            layer_core::color::RgbSpace::DisplayP3
        );

        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(master_path)])));
        assert!(
            settle_until(&mut owner, |o| {
                o.pending_requests() == 0 && o.runtime().drawing_tabs.order().len() == 3
            }),
            "master drawing opens"
        );
        assert_eq!(
            owner
                .session()
                .state()
                .document_file
                .location
                .as_ref()
                .map(|l| l.name.as_str()),
            Some("master.v1.capy")
        );
        assert_eq!(owner.session().state().document_file.unsaved_name, None);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn animated_gif_opens_as_layers_and_stages_with_visible_frame_report_while_place_drop_paste_stay_single() {
        use ctk_runtime::services::{DataPayload, FileChoice};
        use layer_core::color::RgbSpace;
        use layer_ui::gallery::{GalleryAction, GalleryImportGroupKind};
        use layer_ui::{
            CommandId, FileDropTarget, ImportPromptAction, ImportPromptView, PreferenceAction,
            PreferenceId, PreferenceValue,
        };

        let make_gif = |indices: &[u8]| -> Vec<u8> {
            let mut out = b"GIF89a\x02\x00\x02\x00\x91\x00\x00".to_vec();
            out.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
            for &idx in indices {
                out.extend_from_slice(&[0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00]);
                out.extend_from_slice(&[0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0, 3, 3]);
                out.extend_from_slice(&[8 | (idx << 4), idx | (idx << 4), idx | (9 << 4), 0]);
            }
            out.push(0x3B);
            out
        };

        let gif3 = make_gif(&[0, 1, 2]);
        let gif1 = make_gif(&[0]);
        let preview = layer_host::photo_reader::local_preview(
            &mut std::io::Cursor::new(&gif3),
            layer_ui::photo_decode_limits(),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(&preview.rgba[..4], &[255, 0, 0, 255], "preview stays frame 1 (red)");

        let dir = std::env::temp_dir().join(format!(
            "capy-owner-gif-m2d-{}",
            layer_core::PortableId::random()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = layer_core::temp_files::set_directory(dir.clone());
        let dance_path = dir.join("dance.gif");
        let still_path = dir.join("still.gif");
        std::fs::write(&dance_path, &gif3).unwrap();
        std::fs::write(&still_path, &gif1).unwrap();

        let platform = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::with_photo_decoder(
            Some(layer_host::StorageRoots::within(&dir)),
            platform.clone(),
            layer_host::photo_reader::local,
        );
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.listed), "gallery listed");
        let take_chooser = |owner: &mut super::fixture::OwnerFixture| {
            assert!(
                settle_until(owner, |_| !platform.held.lock().unwrap().is_empty()),
                "chooser requested"
            );
            platform.held.lock().unwrap().remove(0)
        };

        let before_id = owner.session().engine().document().artwork.id;
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(dance_path.clone())])));
        assert!(
            settle_until(&mut owner, |o| {
                o.pending_requests() == 0 && o.session().engine().document().artwork.id != before_id
            }),
            "animated GIF opens: {:?}",
            owner.host_error()
        );
        assert_eq!(owner.host_error(), None);
        assert_eq!(owner.notice(), None, "no PSD converted toast");
        let doc = owner.session().engine().document().clone();
        let order = doc.scene().order().to_vec();
        assert_eq!(order.len(), 3, "animated GIF opens with 3 frame layers");
        let names: Vec<&str> = order.iter().map(|h| doc.scene().occurrence(*h).unwrap().name.as_ref()).collect();
        assert_eq!(names, vec!["Frame 3", "Frame 2", "Frame 1"]);
        let vis: Vec<bool> = order.iter().map(|h| doc.scene().occurrence(*h).unwrap().visible).collect();
        assert_eq!(vis, vec![false, false, true]);
        assert_eq!(doc.working.occurrence, Some(order[2]));
        assert_eq!(doc.working.target, doc.scene().source_target(order[2]));
        assert_eq!(owner.session().state().document_file.unsaved_name.as_deref(), Some("dance"));
        let report_view = owner.session().import_report_view().expect("photo import report opens once");
        assert_eq!(report_view.title.as_ref(), "Import Report");
        assert_eq!(report_view.subtitle, "dance.gif");
        assert!(!report_view.saved_image_applicable);
        assert_eq!(report_view.sections[0].rows[0].title, "Animation timing");

        let saved_capy = dir.join("dance-saved.capy");
        {
            let capture = layer_core::Editor::new(doc.clone()).capture(1, Default::default()).unwrap();
            let prepared = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
            let mut out = std::fs::File::create(&saved_capy).unwrap();
            prepared.write(&mut out, &AtomicBool::new(false)).unwrap();
        }
        let tabs_before_reopen = owner.runtime().drawing_tabs.order().len();
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(saved_capy)])));
        assert!(
            settle_until(&mut owner, |o| {
                o.pending_requests() == 0 && o.runtime().drawing_tabs.order().len() == tabs_before_reopen + 1
            }),
            "saved animated GIF reopens"
        );
        let reopened = owner.session().engine().document();
        assert_eq!(reopened.scene().order().len(), 3);
        assert_eq!(reopened.working.occurrence, Some(reopened.scene().order()[2]));
        assert!(owner.session().import_report_view().is_none(), "reopen must not auto-show seen report again");

        let tabs_before_still = owner.runtime().drawing_tabs.order().len();
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(still_path.clone())])));
        assert!(
            settle_until(&mut owner, |o| {
                o.pending_requests() == 0 && o.runtime().drawing_tabs.order().len() == tabs_before_still + 1
            }),
            "single-frame GIF opens"
        );
        let still_doc = owner.session().engine().document();
        assert_eq!(still_doc.scene().order().len(), 1);
        assert_eq!(still_doc.scene().occurrence(still_doc.scene().order()[0]).unwrap().name.as_ref(), "still");
        assert!(still_doc.import_report().is_none());
        assert!(owner.session().import_report_view().is_none());
        assert_eq!(owner.notice(), None, "clean single-frame GIF has no PSD toast");

        let layers_before = owner.session().state().layers.len();
        owner.dispatch(UiAction::Invoke { command: CommandId::ImportImage });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(dance_path.clone())])));
        assert!(
            settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().state().layers.len() == layers_before + 1),
            "place animated GIF adds 1 layer only"
        );
        let placed_handle = owner.session().engine().document().working.occurrence.unwrap();
        let placed_img = &owner.session().engine().document().scene().object_layer(placed_handle).unwrap().image;
        let mut placed_row = vec![0u8; 8];
        placed_img.rows().read(0, &mut placed_row).unwrap();
        assert_eq!(&placed_row[..4], &[255, 0, 0, 255], "placed animated GIF is frame 1 (red)");

        let layers_before = owner.session().state().layers.len();
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(dance_path.clone())],
            target: FileDropTarget::Canvas,
            position_logical: [100.0, 100.0],
        });
        assert!(
            settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().state().layers.len() == layers_before + 1),
            "canvas drop animated GIF adds 1 layer only"
        );

        let layers_before = owner.session().state().layers.len();
        *platform.clipboard.lock().unwrap() = Some(DataPayload {
            files: vec![FileHandle::local(dance_path.clone())],
            ..Default::default()
        });
        owner.dispatch(UiAction::Invoke { command: CommandId::PasteImage });
        assert!(
            settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().state().layers.len() == layers_before + 1),
            "paste animated GIF adds 1 layer only"
        );

        owner.dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::MissingProfile,
                value: PreferenceValue::Choice(1),
            },
        });
        let tabs_before_cancel = owner.runtime().drawing_tabs.order().len();
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(dance_path.clone())])));
        assert!(settle_until(&mut owner, |o| o.session().import_prompt().is_some()), "untagged animated GIF prompts Ask");
        let cancel_id = owner.session().import_prompt().unwrap().id();
        owner.dispatch(UiAction::ImportPrompt { id: cancel_id, action: ImportPromptAction::Cancel });
        assert!(settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().import_prompt().is_none()), "Ask cancel settles");
        assert_eq!(owner.runtime().drawing_tabs.order().len(), tabs_before_cancel);
        assert_eq!(owner.host_error(), None);

        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(dance_path.clone())])));
        assert!(settle_until(&mut owner, |o| o.session().import_prompt().is_some()), "untagged animated GIF prompts Ask again");
        let (prompt_id, p3_index) = match owner.session().import_prompt().unwrap() {
            ImportPromptView::Interpret { id, choices, .. } => (id, choices.iter().position(|c| c.contains("P3")).unwrap()),
            _ => panic!("expected interpretation prompt"),
        };
        owner.dispatch(UiAction::ImportPrompt { id: prompt_id, action: ImportPromptAction::Pick { index: p3_index } });
        owner.dispatch(UiAction::ImportPrompt { id: prompt_id, action: ImportPromptAction::Use });
        assert!(
            settle_until(&mut owner, |o| {
                o.pending_requests() == 0 && o.runtime().drawing_tabs.order().len() == tabs_before_cancel + 1
            }),
            "Ask confirm adopts animated GIF"
        );
        let p3_doc = owner.session().engine().document();
        assert_eq!(p3_doc.composition().color.space, RgbSpace::DisplayP3);
        assert_eq!(p3_doc.scene().order().len(), 3);
        assert_eq!(p3_doc.working.occurrence, Some(p3_doc.scene().order()[2]));
        let report_id = owner.session().import_report_view().unwrap().id;
        owner.dispatch(UiAction::ImportReport { action: layer_ui::ImportReportAction::Close { id: report_id } });
        assert!(settle_until(&mut owner, |o| o.session().import_report_view().is_none()), "close Ask report");

        owner.dispatch(UiAction::Gallery { action: GalleryAction::Import });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![
            FileHandle::local(dance_path),
            FileHandle::local(still_path),
        ])));
        assert!(
            settle_until(&mut owner, |o| {
                o.runtime().gallery.state.import_progress.is_none()
                    && o.runtime().gallery.state.import_summary.is_some()
            }),
            "gallery batch finishes"
        );
        let summary_view = owner
            .runtime()
            .gallery
            .state
            .import_summary
            .as_ref()
            .unwrap()
            .view(owner.session().localization());
        let with_changes = summary_view
            .groups
            .iter()
            .find(|g| g.kind == GalleryImportGroupKind::WithChanges)
            .expect("animated GIF in Imported with changes");
        assert_eq!(with_changes.count, 1);
        assert_eq!(with_changes.items[0].label, "dance");
        assert_eq!(with_changes.items[0].detail, "Animation timing");
        let with_all = summary_view
            .groups
            .iter()
            .find(|g| g.kind == GalleryImportGroupKind::WithAllLayers)
            .expect("single-frame GIF in Imported");
        assert_eq!(with_all.count, 1);
        assert_eq!(with_all.items[0].label, "still");

        let dance_entry = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "dance")
            .expect("staged dance drawing")
            .clone();
        assert!(dance_entry.has_import_report);
        assert!(!dance_entry.has_import_notes);
        let still_entry = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "still")
            .expect("staged still drawing");
        assert!(!still_entry.has_import_report);

        let staged_path = layer_host::StorageRoots::within(&dir).fallback_gallery().join(dance_entry.id.entry.0.as_str());
        let staged_bytes = std::fs::read(&staged_path).unwrap();
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(staged_bytes))).unwrap();
        let layer_core::package::codec::OpenOutcome::Candidate { preview: Some(staged_preview), .. } =
            layer_core::package::codec::open(backing, Default::default(), &AtomicBool::new(false)).unwrap()
        else {
            panic!("staged animated GIF must include preview");
        };
        let thumb_rgba = layer_color::photo::read_photo_preview(
            std::io::Cursor::new(staged_preview.encoded()),
            layer_ui::photo_decode_limits(),
            512,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(thumb_rgba.rgba[0] > 200 && thumb_rgba.rgba[2] < 50, "staged thumbnail must come from visible Frame 1 (red), got {:?}", &thumb_rgba.rgba[..4]);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: dance_entry.id.clone() } });
        assert!(
            settle_until(&mut owner, |o| {
                o.runtime().snapshot.gallery.opening.is_none()
                    && o.runtime().snapshot.gallery.active_drawing.as_ref() == Some(&dance_entry.id)
            }),
            "gallery open completes"
        );
        assert!(owner.session().import_report_view().is_some(), "gallery open shows photo report once");
        let opened_gallery_doc = owner.session().engine().document();
        assert_eq!(opened_gallery_doc.scene().order().len(), 3);
        assert_eq!(opened_gallery_doc.working.occurrence, Some(opened_gallery_doc.scene().order()[2]));

        let gallery_tab = owner.runtime().drawing_tabs.selected();
        let report_id = owner.session().import_report_view().unwrap().id;
        owner.dispatch(UiAction::ImportReport { action: layer_ui::ImportReportAction::Close { id: report_id } });
        owner.send(OwnerMsg::CloseDrawingTab(gallery_tab.to_string()));
        assert!(
            settle_until(&mut owner, |o| !o.runtime().drawing_tabs.order().contains(&gallery_tab)),
            "close gallery tab"
        );
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: dance_entry.id.clone() } });
        assert!(
            settle_until(&mut owner, |o| {
                o.runtime().snapshot.gallery.opening.is_none()
                    && o.runtime().snapshot.gallery.active_drawing.as_ref() == Some(&dance_entry.id)
            }),
            "second gallery open completes"
        );
        let reopened_gallery_doc = owner.session().engine().document();
        assert_eq!(reopened_gallery_doc.scene().order().len(), 3);
        assert_eq!(reopened_gallery_doc.working.occurrence, Some(reopened_gallery_doc.scene().order()[2]));
        assert!(owner.session().import_report_view().is_none(), "second gallery open must not auto-show seen report again");

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn animated_webp_and_apng_open_as_layers_and_place_frame_one() {
        use ctk_runtime::services::FileChoice;
        use layer_ui::{CommandId, GalleryAction, GalleryImportGroupKind, UiAction};
        let mut webp_frames = Vec::new();
        for rgba in [[255u8, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]] {
            let mut s = Vec::new();
            let src = layer_core::color::source::rgba8_source([1, 1], |_, _| rgba);
            layer_color::photo::write_webp_rows(&mut s, [1, 1], &src.interpretation, &Default::default(), 1 << 20, |_, r| { r.copy_from_slice(&rgba); Ok(()) }).unwrap();
            webp_frames.push(s[12..].to_vec());
        }
        let mut anim_webp = b"RIFF\0\0\0\0WEBP".to_vec();
        let push_riff = |out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]| {
            out.extend_from_slice(tag);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(body);
            if body.len() & 1 != 0 { out.push(0); }
        };
        push_riff(&mut anim_webp, b"VP8X", &[0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        push_riff(&mut anim_webp, b"ANIM", &[0, 0, 0, 0, 0, 0]);
        for payload in &webp_frames {
            let mut anmf = vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 50, 0, 0, 2];
            anmf.extend_from_slice(payload);
            push_riff(&mut anim_webp, b"ANMF", &anmf);
        }
        let webp_len = (anim_webp.len() as u32 - 8).to_le_bytes();
        anim_webp[4..8].copy_from_slice(&webp_len);

        let png_chunk = |out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]| {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(body);
            let mut crc = 0xffff_ffffu32;
            for &b in tag.iter().chain(body) {
                crc ^= u32::from(b);
                for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 }; }
            }
            out.extend_from_slice(&(!crc).to_be_bytes());
        };
        let extract = |rgba: [u8; 4]| -> (Vec<u8>, Vec<u8>) {
            let src = layer_core::color::source::rgba8_source([1, 1], |_, _| rgba);
            let mut buf = Vec::new();
            layer_color::photo::write_png(&mut buf, &src).unwrap();
            let (mut ihdr, mut idat, mut at) = (Vec::new(), Vec::new(), 8);
            while at + 12 <= buf.len() {
                let len = u32::from_be_bytes(buf[at..at + 4].try_into().unwrap()) as usize;
                let tag = &buf[at + 4..at + 8];
                if tag == b"IHDR" { ihdr = buf[at + 8..at + 8 + len].to_vec(); }
                if tag == b"IDAT" { idat.extend_from_slice(&buf[at + 8..at + 8 + len]); }
                at += 12 + len;
            }
            (ihdr, idat)
        };
        let (ihdr, idat0) = extract([255, 0, 0, 255]);
        let (_, idat1) = extract([0, 255, 0, 255]);
        let (_, idat2) = extract([0, 0, 255, 255]);
        let mut apng = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(&mut apng, b"IHDR", &ihdr);
        png_chunk(&mut apng, b"acTL", &[0, 0, 0, 3, 0, 0, 0, 0]);
        let fctl = |seq: u32| -> [u8; 26] {
            let mut b = [0u8; 26];
            b[0..4].copy_from_slice(&seq.to_be_bytes());
            b[7] = 1; b[11] = 1; b[21] = 1; b[23] = 10;
            b
        };
        png_chunk(&mut apng, b"fcTL", &fctl(0));
        png_chunk(&mut apng, b"IDAT", &idat0);
        png_chunk(&mut apng, b"fcTL", &fctl(1));
        png_chunk(&mut apng, b"fdAT", &[&2u32.to_be_bytes()[..], &idat1].concat());
        png_chunk(&mut apng, b"fcTL", &fctl(3));
        png_chunk(&mut apng, b"fdAT", &[&4u32.to_be_bytes()[..], &idat2].concat());
        png_chunk(&mut apng, b"IEND", &[]);

        let dir = std::env::temp_dir().join(format!("capy-owner-f1-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = layer_core::temp_files::set_directory(dir.clone());
        let webp_path = dir.join("clip.webp");
        let apng_path = dir.join("anim.png");
        std::fs::write(&webp_path, &anim_webp).unwrap();
        std::fs::write(&apng_path, &apng).unwrap();

        let platform = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::with_photo_decoder(
            Some(layer_host::StorageRoots::within(&dir)),
            platform.clone(),
            layer_host::photo_reader::local,
        );
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.listed), "gallery listed");
        let take_chooser = |owner: &mut super::fixture::OwnerFixture| {
            assert!(settle_until(owner, |_| !platform.held.lock().unwrap().is_empty()), "chooser");
            platform.held.lock().unwrap().remove(0)
        };

        for (file_name, path) in [("clip.webp", &webp_path), ("anim.png", &apng_path)] {
            let before_id = owner.session().engine().document().artwork.id;
            owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
            take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(path.clone())])));
            assert!(
                settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().engine().document().artwork.id != before_id),
                "{file_name} opens: {:?}", owner.host_error()
            );
            let doc = owner.session().engine().document();
            let order = doc.scene().order().to_vec();
            let names: Vec<&str> = order.iter().map(|h| doc.scene().occurrence(*h).unwrap().name.as_ref()).collect();
            let vis: Vec<bool> = order.iter().map(|h| doc.scene().occurrence(*h).unwrap().visible).collect();
            assert_eq!(names, vec!["Frame 3", "Frame 2", "Frame 1"], "{file_name}");
            assert_eq!(vis, vec![false, false, true], "{file_name}");
            assert_eq!(doc.working.occurrence, Some(order[2]), "{file_name}");
            let report = owner.session().import_report_view().expect("import report");
            assert_eq!(report.subtitle, file_name);
            assert_eq!(report.sections[0].rows[0].title, "Animation timing");
            owner.dispatch(UiAction::ImportReport { action: layer_ui::ImportReportAction::Close { id: report.id } });

            let layers_before = owner.session().state().layers.len();
            owner.dispatch(UiAction::Invoke { command: CommandId::ImportImage });
            take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(path.clone())])));
            assert!(
                settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().state().layers.len() == layers_before + 1),
                "{file_name} places 1 layer"
            );
            let placed_h = owner.session().engine().document().working.occurrence.unwrap();
            let placed_img = &owner.session().engine().document().scene().object_layer(placed_h).unwrap().image;
            let mut row = vec![0u8; 4];
            placed_img.rows().read(0, &mut row).unwrap();
            assert_eq!(row, [255, 0, 0, 255], "{file_name} placed frame 1 is red");
        }

        owner.dispatch(UiAction::Gallery { action: GalleryAction::Import });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(webp_path), FileHandle::local(apng_path)])));
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.import_summary.is_some()), "gallery import settles");
        let summary = owner.runtime().gallery.state.import_summary.as_ref().unwrap().view(owner.session().localization());
        let with_changes = summary.groups.iter().find(|g| g.kind == GalleryImportGroupKind::WithChanges).unwrap();
        assert_eq!(with_changes.count, 2);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tga_opens_places_drops_pastes_and_imports_to_gallery() {
        use ctk_runtime::services::{DataPayload, FileChoice};
        use layer_ui::{CommandId, FileDropTarget, GalleryAction, UiAction};
        let mut tga = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 32, 0x28];
        tga.extend_from_slice(&[0, 0, 255, 255, 0, 255, 0, 128]);
        let dir = std::env::temp_dir().join(format!("capy-owner-tga-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = layer_core::temp_files::set_directory(dir.clone());
        let tga_path = dir.join("sprite.tga");
        std::fs::write(&tga_path, &tga).unwrap();

        let platform = Arc::new(HeldChooser::default());
        let mut owner = super::fixture::OwnerFixture::with_photo_decoder(
            Some(layer_host::StorageRoots::within(&dir)),
            platform.clone(),
            layer_host::photo_reader::local,
        );
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.listed), "gallery listed");
        let take_chooser = |owner: &mut super::fixture::OwnerFixture| {
            assert!(settle_until(owner, |_| !platform.held.lock().unwrap().is_empty()), "chooser");
            platform.held.lock().unwrap().remove(0)
        };

        let before_id = owner.session().engine().document().artwork.id;
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(tga_path.clone())])));
        assert!(
            settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().engine().document().artwork.id != before_id),
            "TGA opens: {:?}", owner.host_error()
        );
        assert_eq!(owner.session().engine().document().composition().size, [2, 1]);

        let layers_before = owner.session().state().layers.len();
        owner.dispatch(UiAction::Invoke { command: CommandId::ImportImage });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(tga_path.clone())])));
        assert!(settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().state().layers.len() == layers_before + 1), "TGA places");

        let layers_before = owner.session().state().layers.len();
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(tga_path.clone())],
            target: FileDropTarget::Canvas,
            position_logical: [50.0, 50.0],
        });
        assert!(settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().state().layers.len() == layers_before + 1), "TGA drops");

        let layers_before = owner.session().state().layers.len();
        *platform.clipboard.lock().unwrap() = Some(DataPayload { files: vec![FileHandle::local(tga_path.clone())], ..Default::default() });
        owner.dispatch(UiAction::Invoke { command: CommandId::PasteImage });
        assert!(settle_until(&mut owner, |o| o.pending_requests() == 0 && o.session().state().layers.len() == layers_before + 1), "TGA pastes");

        owner.dispatch(UiAction::Gallery { action: GalleryAction::Import });
        take_chooser(&mut owner)(Ok(FileChoice::Selected(vec![FileHandle::local(tga_path)])));
        assert!(
            settle_until(&mut owner, |o| o.runtime().gallery.state.drawings.iter().any(|d| d.name == "sprite")),
            "TGA gallery import: {:?}", owner.host_error()
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mixed_input_ordering_splits_at_pen_and_mouse_down_and_post_render_stops() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.dispatch(UiAction::SelectBrush {
            id: layer_core::DefaultBrushPreset::Paintbrush as u32,
        });
        owner.settle(16);
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        assert!(owner.session().paint_ready());

        let initial_size = owner.session().engine().configured_brush().diameter;
        let size_ref = |owner: &mut super::fixture::OwnerFixture| {
            let change = layer_ui::UiChange { revision: owner.session().state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
            let snap = layer_ui::UiSnapshot::from_state(owner.session().state(), change, 0)
                .publish_session(&mut owner.app_mut().rt.session, change, 0);
            snap.controls.find_action(layer_ui::ControlSurface::Toolbar, &UiAction::SetToolSetting { id: "size".into(), value: 0.0 }).unwrap()
        };
        let cid = |s: u64| layer_ui::ContactId::new(1, std::num::NonZeroU64::new(s).unwrap());
        let size_contact = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(value), gesture_id: 0 };

        let r1 = size_ref(&mut owner);
        owner.send(OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::activate(r1, UiAction::SetToolSetting { id: "size".into(), value: 40.0 }),
            seq: 1,
            accepted_ns: 1_000_000,
        });
        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: layer_ui::ContactPhase::Down,
            button: layer_ui::PointerButton::Primary,
            position_physical: [600.0, 400.0],
            time_ns: 2_000_000,
        });
        owner.send(OwnerMsg::DispatchAsync {
            action: UiAction::SetBrushSize { value: 90.0 },
            seq: 2,
            accepted_ns: 3_000_000,
        });

        owner.turn();
        assert_eq!(owner.session().engine().configured_brush().diameter, 90.0);
        assert_ne!(initial_size, 40.0);
        assert_eq!(owner.session().engine().brush().diameter, 40.0);

        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: layer_ui::ContactPhase::Up,
            button: layer_ui::PointerButton::Primary,
            position_physical: [600.0, 400.0],
            time_ns: 4_000_000,
        });
        owner.settle(32);

        let r2 = size_ref(&mut owner);
        owner.send(OwnerMsg::Pointer {
            id: 2,
            phase: layer_ui::ContactPhase::Down,
            button: layer_ui::PointerButton::Primary,
            position_physical: [620.0, 400.0],
            time_ns: 5_000_000,
        });
        owner.send(OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::activate(r2, UiAction::SetToolSetting { id: "size".into(), value: 25.0 }),
            seq: 3,
            accepted_ns: 6_000_000,
        });
        owner.turn();
        assert_eq!(owner.session().engine().brush().diameter, 90.0);
        assert_eq!(owner.session().engine().configured_brush().diameter, 25.0);

        owner.send(OwnerMsg::Pointer {
            id: 2,
            phase: layer_ui::ContactPhase::Up,
            button: layer_ui::PointerButton::Primary,
            position_physical: [620.0, 400.0],
            time_ns: 7_000_000,
        });
        owner.settle(32);

        let device = Arc::new(content_input::InputDevice {
            id: 7,
            class: content_input::DeviceClass::Pen,
            identity: content_input::DeviceIdentity {
                vendor: Some(1),
                product: Some(2),
                name: "Pen".into(),
                serial: 0,
                hardware_id: 0,
                os_key: None,
            },
            axes: content_input::Axes::PRESSURE,
            features: content_input::DeviceFeatures::HOVER,
            buttons: 1,
            tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
        });
        let info = crate::capy_app::headless_pen_device_info(&device);
        let mut normalizer = content_input::ContactNormalizer::new();
        let pen_down_sample = content_input::Sample {
            position: [640.0, 400.0],
            pressure: 0.7,
            tilt: [0.0; 2],
            twist: 0.0,
            distance: 0.0,
            time_ns: 9_000_000,
            phase: PenPhase::Down,
            estimate: None,
        };
        let pen_meta = content_input::BatchMeta::new(
            Arc::clone(&device),
            7,
            content_input::ToolKind::Pen,
            content_input::SampleFlags::PRIMARY,
            9_000_000,
        );
        let pen_down_batch = normalizer.normalize_real(pen_meta, &[pen_down_sample]).pop().unwrap();
        let r3 = size_ref(&mut owner);
        let turn = owner.session().state().phone.turn_generation;
        owner.send(OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::down(r3, cid(5), turn, size_contact(layer_ui::ContactPhase::Down, 33.0)),
            seq: 4,
            accepted_ns: 8_000_000,
        });
        owner.send(OwnerMsg::Contact { batch: pen_down_batch, info });
        owner.send(OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::moved(cid(5), size_contact(layer_ui::ContactPhase::Move, 77.0)),
            seq: 5,
            accepted_ns: 10_000_000,
        });
        owner.turn();
        assert_eq!(owner.session().engine().brush().diameter, 33.0);
        assert_eq!(owner.session().engine().configured_brush().diameter, 77.0);

        let moved_same_a = OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::moved(cid(9), size_contact(layer_ui::ContactPhase::Move, 12.0)),
            seq: 10,
            accepted_ns: 10,
        };
        let moved_same_b = OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::moved(cid(9), size_contact(layer_ui::ContactPhase::Move, 18.0)),
            seq: 11,
            accepted_ns: 11,
        };
        let moved_other_gesture = OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::moved(cid(10), size_contact(layer_ui::ContactPhase::Move, 24.0)),
            seq: 12,
            accepted_ns: 12,
        };
        let merged = ctk_runtime::model::coalesce(vec![moved_same_a, moved_same_b, moved_other_gesture]);
        assert_eq!(merged.len(), 2);

        let curve_a = OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::moved(
                cid(20),
                UiAction::CurveEditor {
                    target: layer_ui::CurveEditorTarget::BrushInput { key: layer_ui::PenInput::Pressure.into() },
                    action: layer_ui::CurveEditorAction::Contact {
                        epoch: 0,
                        phase: layer_ui::ContactPhase::Move,
                        point: [10.0, 10.0],
                        extent: [100.0, 100.0],
                        pick_radius: None,
                    },
                },
            ),
            seq: 20,
            accepted_ns: 20,
        };
        let curve_b = OwnerMsg::DispatchAsync {
            action: layer_ui::ControlInput::moved(
                cid(20),
                UiAction::CurveEditor {
                    target: layer_ui::CurveEditorTarget::BrushInput { key: layer_ui::PenInput::Pressure.into() },
                    action: layer_ui::CurveEditorAction::Contact {
                        epoch: 0,
                        phase: layer_ui::ContactPhase::Move,
                        point: [20.0, 20.0],
                        extent: [100.0, 100.0],
                        pick_radius: None,
                    },
                },
            ),
            seq: 21,
            accepted_ns: 21,
        };
        assert_eq!(ctk_runtime::model::coalesce(vec![curve_a, curve_b]).len(), 2);

        let size_before_post_render = owner.session().engine().configured_brush().diameter;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut test_inbox = ctk_runtime::model::Inbox::new(rx, Arc::new(super::fixture::ManualWaker));
        tx.send(OwnerMsg::DispatchAsync {
            action: UiAction::SetBrushSize { value: 64.0 },
            seq: 29,
            accepted_ns: 19_000_000,
        })
        .unwrap();
        tx.send(OwnerMsg::Pointer {
            id: 9,
            phase: layer_ui::ContactPhase::Down,
            button: layer_ui::PointerButton::Primary,
            position_physical: [610.0, 410.0],
            time_ns: 20_000_000,
        })
        .unwrap();
        tx.send(OwnerMsg::DispatchAsync {
            action: UiAction::SetBrushSize { value: 88.0 },
            seq: 30,
            accepted_ns: 21_000_000,
        })
        .unwrap();
        owner.drain_post_render_with(&mut test_inbox);
        assert_ne!(size_before_post_render, 64.0);
        assert_eq!(
            owner.session().engine().configured_brush().diameter,
            64.0,
            "drain_post_render_batch must apply queued edits before Pointer Down and stop before the edit after it"
        );
        assert!(test_inbox.has_carried());

        tx.send(OwnerMsg::DispatchAsync {
            action: UiAction::SetBrushSize { value: 96.0 },
            seq: 31,
            accepted_ns: 22_000_000,
        })
        .unwrap();
        owner.drain_post_render_with(&mut test_inbox);
        assert_eq!(
            owner.session().engine().configured_brush().diameter,
            64.0,
            "drain_post_render_batch must return immediately when inbox already has carried messages"
        );
    }

    fn editable_owner(preset: layer_core::DefaultBrushPreset, lane: Option<&ctk_runtime::platform::ThreadLoopHost>) -> super::fixture::OwnerFixture {
        stroke_owner(preset, lane, [200.0, 40.0, 800.0])
    }

    fn stroke_owner(preset: layer_core::DefaultBrushPreset, lane: Option<&ctk_runtime::platform::ThreadLoopHost>, [down, step, up]: [f32; 3]) -> super::fixture::OwnerFixture {
        use content_input::{Axes, BatchMeta, ContactNormalizer, DeviceFeatures, InputDevice, PenPhase, Sample, SampleFlags, ToolKind};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.worker.publish_backing();
        owner.turn();
        owner.dispatch(UiAction::SelectBrush { id: preset as u32 });
        owner.settle(16);
        owner.report_launch_presented();
        owner.settle(64);
        let device = Arc::new(InputDevice::pen(1, Axes(Axes::PRESSURE.0), DeviceFeatures::default(), 0));
        let pen_info = crate::capy_app::headless_pen_device_info(&device);
        let mut normalizer = ContactNormalizer::new();
        let moves = (0..16).map(|i| (PenPhase::Move, down + step * i as f32));
        for (phase, x) in std::iter::once((PenPhase::Down, down)).chain(moves).chain([(PenPhase::Up, up)]) {
            let now = owner.clock.now_ns();
            let batches = normalizer.normalize_real(
                BatchMeta::new(Arc::clone(&device), 1, ToolKind::Pen, SampleFlags::PRIMARY, now),
                &[Sample { position: [x, 400.0], pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, distance: 0.0, time_ns: now, phase, estimate: None }],
            );
            for batch in batches { owner.send(OwnerMsg::Contact { batch, info: Arc::clone(&pen_info) }); }
            owner.turn();
        }
        owner.settle(64);
        assert!(matches!(owner.session().engine().live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));
        owner.app_mut().rt.live_edit_dabs.worker = lane.map(|host| host.worker_lane("test-live-edit").unwrap());
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditLastStroke });
        owner
    }

    fn live_edit_size(owner: &mut super::fixture::OwnerFixture, value: f32, phase: layer_ui::ContactPhase, gesture_id: u64) {
        let cid = layer_ui::ContactId::new(1, std::num::NonZeroU64::new(gesture_id.max(1)).unwrap());
        let contact = UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(value), gesture_id: 0 };
        let action = match phase {
            layer_ui::ContactPhase::Down => {
                let change = layer_ui::UiChange { revision: owner.session().state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
                let snap = layer_ui::UiSnapshot::from_state(owner.session().state(), change, 0)
                    .publish_session(&mut owner.app_mut().rt.session, change, 0);
                let source = snap.controls.find_action(layer_ui::ControlSurface::Toolbar, &UiAction::SetToolSetting { id: "size".into(), value: 0.0 }).unwrap();
                let turn = owner.session().state().phone.turn_generation;
                layer_ui::ControlInput::down(source, cid, turn, contact)
            }
            layer_ui::ContactPhase::Move => layer_ui::ControlInput::moved(cid, contact),
            layer_ui::ContactPhase::Up => layer_ui::ControlInput::up(cid, contact),
            layer_ui::ContactPhase::Cancel => layer_ui::ControlInput::cancel(cid),
        };
        owner.dispatch(action);
    }

    fn live_edit_turn_trace(preset: layer_core::DefaultBrushPreset, stroke: [f32; 3], lag: usize) -> (String, Vec<(bool, bool)>) {
        use layer_ui::ContactPhase::{Down, Move, Up};
        let mut owner = stroke_owner(preset, None, stroke);
        owner.worker.record_live_frames();
        owner.turn();
        owner.worker.take_live_frames();
        let _ = owner.ui_messages();
        let mut candidates = Vec::new();
        let mut trace = String::new();
        let mut previews = Vec::new();
        let mut record = |owner: &mut super::fixture::OwnerFixture, trace: &mut String| {
            owner.worker.reply_live(lag);
            for packet in owner.worker.take_packets() {
                let index = packet.live.map(|live| candidates.iter().position(|c| *c == live.candidate).unwrap_or_else(|| { candidates.push(live.candidate); candidates.len() - 1 }));
                trace.push_str(&index.map_or("-".into(), |i| i.to_string()));
                trace.push_str(&"R".repeat(packet.restores));
                trace.push(',');
                if packet.live.is_some_and(|live| live.mode == layer_render::LiveEditFrameMode::Preview) {
                    previews.extend(packet.preview.map(|(stamp, _)| (stamp, packet.commit)));
                }
            }
            let snapshots = owner.ui_messages().iter().filter(|message| matches!(message, UiMsg::Snapshot(_))).count();
            trace.push_str(&format!("s{snapshots}{} ", if owner.frame_demand() == Demand::Wait { "" } else { "d" }));
        };
        for step in 0..30u16 {
            for m in 0..1 + u16::from(step % 4 == 1) {
                live_edit_size(&mut owner, 20.0 + f32::from(step * 2 + m), if step + m == 0 { Down } else { Move }, 9);
            }
            match (step % 5, step % 7) {
                (3, _) => { owner.deliver(); }
                (_, 5) => { owner.worker.hold_frames(true); owner.turn(); }
                (_, 6) => { owner.turn(); owner.worker.hold_frames(false); }
                _ => owner.turn(),
            }
            record(&mut owner, &mut trace);
        }
        live_edit_size(&mut owner, 80.0, Up, 9);
        for _ in 0..8 {
            owner.turn();
            record(&mut owner, &mut trace);
        }
        (trace, previews)
    }

    #[test]
    fn live_edit_slider_values_do_mains_work_per_turn_at_every_reply_lag() {
        use layer_core::DefaultBrushPreset::{GPen, Paintbrush, Pencil};
        let (long, short) = ([200.0, 40.0, 800.0], [600.0, 0.125, 602.0]);
        let mut traces = Vec::new();
        for (preset, stroke) in [(GPen, long), (Pencil, long), (Paintbrush, short)] {
            for lag in 0..3 {
                let (trace, previews) = live_edit_turn_trace(preset, stroke, lag);
                if preset == Paintbrush {
                    assert!(!previews.is_empty() && previews.iter().all(|&preview| preview == (true, true)), "the Paintbrush control draws each value as one final stamp step: {previews:?}");
                }
                traces.push(format!("{preset:?} lag {lag}: {trace}"));
            }
        }
        let main_traces = [
            "GPen lag 0: 0R,s2d 1,s2d 2,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
            "GPen lag 1: 0R,s2 1R,s2d 2,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
            "GPen lag 2: 0R,s2 1R,s2 2R,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
            "Pencil lag 0: 0R,s2d 1,s2d 2,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
            "Pencil lag 1: 0R,s2 1R,s2d 2,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
            "Pencil lag 2: 0R,s2 1R,s2 2R,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
            "Paintbrush lag 0: 0R,s2d 1,s2d 2,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
            "Paintbrush lag 1: 0R,s2 1R,s2d 2,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
            "Paintbrush lag 2: 0R,s2 1R,s2 2R,s2d s2d 3,s2d s2 4,5,s2d 6,s2d s2d 7,s2d 8,s2d 9,s2d s2 s2d s2 s2 s2 s2 s2 s2 10,11,s2 12,s2d 13,s2d s2d 14,s2d 15,s2d s2 16,17,s2d s2d 18,s2d 19R,s2d -,s1d -,s0 s0 s0 s0 s0 s0 ",
        ];
        assert_eq!(traces.len(), main_traces.len());
        for (trace, main) in traces.iter().zip(main_traces) {
            assert_eq!(trace, main, "frames (candidate, R = before restore), UI snapshots sent and demand per turn, against b7d6cef9b6");
        }
    }

    #[test]
    fn live_edit_work_made_while_drawing_finishes_without_new_input_with_and_without_a_lane() {
        use layer_ui::ContactPhase::{Down, Move, Up};
        use layer_core::DefaultBrushPreset::{GPen, HogFlat};
        let host = ctk_runtime::platform::ThreadLoopHost::default();
        type Steps = &'static [(f32, layer_ui::ContactPhase, u64)];
        let cases: [(&str, layer_core::DefaultBrushPreset, Steps); 2] = [
            ("second quick release", GPen, &[(30.0, Down, 7), (30.0, Up, 7), (44.0, Down, 8), (44.0, Up, 8)]),
            ("value made while a split preview draws", HogFlat, &[(400.0, Down, 7), (300.0, Move, 7)]),
        ];
        let turn = |owner: &mut super::fixture::OwnerFixture, frames: &mut Vec<(u64, u64)>| {
            let _ = owner.render_wake();
            owner.worker.handle_commands();
            owner.worker.reply_live(0);
            frames.extend(owner.worker.take_live_frames().into_iter().filter_map(|(live, _)| live));
            std::thread::sleep(Duration::from_millis(1));
            if owner.app_mut().rt.live_edit_dabs.busy { owner.deliver(); }
        };
        for (case, preset, steps) in cases {
            for lane in [None, Some(&host)] {
                let mut owner = editable_owner(preset, lane);
                owner.turn();
                owner.worker.record_live_frames();
                let mut frames = Vec::new();
                for &(value, phase, gesture) in steps {
                    live_edit_size(&mut owner, value, phase, gesture);
                    owner.deliver();
                    for _ in 0..200 {
                        if preset == GPen || phase != Down || !frames.is_empty() { break; }
                        turn(&mut owner, &mut frames);
                    }
                }
                for _ in 0..1200 {
                    let engine = owner.session().engine();
                    if !engine.live_edit_settle_pending() && !engine.live_edit_work_pending() && !owner.app_mut().rt.live_edit_dabs.busy { break; }
                    turn(&mut owner, &mut frames);
                }
                let engine = owner.session().engine();
                assert!(!engine.live_edit_settle_pending() && !engine.live_edit_work_pending(), "{case}, lane {}: finished", lane.is_some());
                if steps.last().is_some_and(|s| s.1 == Up) {
                    assert_eq!(engine.live_edit_accepted_brush().map(|b| b.diameter), Some(steps.last().unwrap().0), "{case}, lane {}", lane.is_some());
                } else {
                    let newest = frames.iter().map(|(_, candidate)| *candidate).max();
                    assert!(frames.first() != frames.last() && frames.last().map(|(_, candidate)| *candidate) == newest, "{case}, lane {}: the newer value is drawn last", lane.is_some());
                }
            }
        }
    }

    fn hold_last_slice(owner: &mut super::fixture::OwnerFixture) -> layer_render::LiveEditFrame {
        let mut last = None;
        for _ in 0..400 {
            owner.turn();
            let held = owner.worker.held();
            if let Some(i) = held.iter().position(|p| p.commit && p.live.is_some_and(|l| l.mode == layer_render::LiveEditFrameMode::Preview)) {
                owner.worker.release_held(i);
                last = held[i].live;
                break;
            }
            owner.worker.release_held(held.len());
        }
        last.expect("the preview reaches its last slice")
    }

    fn resize_canvas(owner: &mut super::fixture::OwnerFixture) {
        owner.send(OwnerMsg::CanvasGeometry {
            layout: Arc::new(ctk_runtime::state::ShellLayout {
                geometry_epoch: 2,
                size: ctk_runtime::state::SurfaceSize::Logical([1194, 834]),
                scale: 1.0,
                configured: true,
                activated: true,
                ..Default::default()
            }),
        });
        owner.turn();
    }

    #[test]
    fn live_edit_final_slice_in_flight_keeps_its_picture_through_a_resize() {
        use layer_render::LiveEditFrameMode::Restore;
        use layer_ui::ContactPhase::{Cancel, Down};
        for ending in ["success", "refusal", "escape"] {
            let mut owner = editable_owner(layer_core::DefaultBrushPreset::HogFlat, None);
            owner.turn();
            owner.worker.record_live_frames();
            owner.worker.hold_frames(true);
            live_edit_size(&mut owner, 400.0, Down, 7);
            let last = hold_last_slice(&mut owner);
            resize_canvas(&mut owner);
            owner.worker.hold_frames(false);
            match ending {
                "success" => owner.worker.reply_live(0),
                "refusal" => {
                    for reply in owner.worker.take_held_replies() {
                        owner.worker.send_live_outcome(layer_render::LiveEditOutcome { kind: layer_render::LiveEditOutcomeKind::Refused, ..reply });
                    }
                }
                _ => {
                    owner.worker.take_held_replies();
                    live_edit_size(&mut owner, 400.0, Cancel, 7);
                }
            }
            for _ in 0..8 {
                owner.turn();
                owner.worker.reply_live(0);
            }
            let packets = owner.worker.take_packets();
            let first = packets.iter().position(|p| p.live.is_some()).unwrap();
            let repair = packets.iter().position(|p| p.live.is_some_and(|l| l.mode == Restore)).unwrap_or(packets.len());
            assert!(packets[first..repair].iter().all(|p| !p.commit || p.live.is_some()), "{ending}: no unowned commit over before: {packets:?}");
            let final_slice = packets.iter().position(|p| p.commit && p.preview.is_some() && p.live.map(|l| l.receipt()) == Some(last.receipt())).unwrap();
            let resize = packets[final_slice + 1];
            assert!(resize.commit && resize.live.map(|l| l.receipt()) == Some(last.receipt()) && resize.preview.is_none() && resize.restores == 0, "{ending}: the resize repeats the last slice's tag: {resize:?}");
            assert_eq!(repair < packets.len(), ending != "success", "{ending}: {packets:?}");
        }
    }

    #[test]
    fn live_edit_last_slice_refused_for_memory_hands_over_without_new_input() {
        use layer_ui::ContactPhase::{Down, Move};
        for (waiting, resize) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut owner = editable_owner(layer_core::DefaultBrushPreset::HogFlat, None);
            owner.turn();
            owner.worker.record_live_frames();
            owner.worker.hold_frames(true);
            live_edit_size(&mut owner, 400.0, Down, 7);
            owner.turn();
            if waiting {
                live_edit_size(&mut owner, 300.0, Move, 7);
            }
            hold_last_slice(&mut owner);
            if resize {
                resize_canvas(&mut owner);
            }
            owner.worker.take_packets();
            assert_eq!(owner.worker.refuse_held_for_memory(), usize::from(resize), "waiting {waiting}: the repeat behind the refused slice never draws");
            owner.worker.hold_frames(false);
            for _ in 0..200 {
                owner.turn();
                owner.worker.reply_live(0);
            }
            let packets = owner.worker.take_packets();
            assert!(packets.iter().any(|p| p.live.is_some_and(|l| l.mode == layer_render::LiveEditFrameMode::Restore)), "waiting {waiting}: last good comes back: {packets:?}");
            let drawn: Vec<f32> = packets.iter().filter_map(|p| p.preview.map(|(_, diameter)| diameter)).collect();
            assert_eq!(drawn.is_empty(), !waiting, "waiting {waiting}: {packets:?}");
            assert!(drawn.iter().all(|&d| d == 300.0), "waiting {waiting}: {drawn:?}");
            assert!(!waiting || packets.iter().rev().find(|p| p.preview.is_some()).is_some_and(|p| p.commit), "the waiting value finishes");
        }
    }

    #[test]
    fn live_edit_failed_first_slice_with_a_waiting_value_shows_last_good_until_the_value_draws() {
        use layer_render::LiveEditFrameMode::{Preview, Restore};
        use layer_ui::ContactPhase::{Down, Move};
        for kind in [layer_render::LiveEditOutcomeKind::Deferred, layer_render::LiveEditOutcomeKind::Refused] {
            let mut owner = editable_owner(layer_core::DefaultBrushPreset::HogFlat, None);
            owner.turn();
            owner.worker.record_live_frames();
            live_edit_size(&mut owner, 400.0, Down, 7);
            owner.turn();
            let first = owner.worker.take_packets().into_iter().find_map(|p| p.live.filter(|l| l.mode == Preview && !p.commit)).expect("400 px splits");
            live_edit_size(&mut owner, 300.0, Move, 7);
            owner.worker.send_live_outcome(first.outcome(kind));
            for _ in 0..200 {
                owner.turn();
                owner.worker.reply_live(0);
            }
            let packets = owner.worker.take_packets();
            let repair = packets.iter().position(|p| p.live.is_some_and(|l| l.mode == Restore)).expect("last good comes back");
            assert!(packets[..repair].iter().all(|p| !p.commit || p.live.is_some()), "{kind:?}: {packets:?}");
            let drawn: Vec<f32> = packets[repair..].iter().filter_map(|p| p.preview.map(|(_, diameter)| diameter)).collect();
            assert!(!drawn.is_empty() && drawn.iter().all(|&d| d == 300.0), "{kind:?}: {drawn:?}");
            assert!(packets.iter().rev().find(|p| p.preview.is_some()).is_some_and(|p| p.commit), "{kind:?}: the newest value finishes");
        }
    }

    #[test]
    fn live_edit_lane_starts_a_slider_value_at_message_delivery_while_the_canvas_is_blocked() {
        let host = ctk_runtime::platform::ThreadLoopHost::default();
        let mut owner = editable_owner(layer_core::DefaultBrushPreset::GPen, Some(&host));
        live_edit_size(&mut owner, 18.0, layer_ui::ContactPhase::Down, 9);
        for _ in 0..200 {
            owner.turn();
            if !owner.app_mut().rt.live_edit_dabs.busy && !owner.session().engine().live_edit_work_pending() { break; }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!owner.app_mut().rt.live_edit_dabs.busy);
        owner.worker.frames_in_flight().store(usize::MAX / 2, Ordering::Release);
        owner.app_mut().rt.waiting_for_worker = true;
        for (value, phase) in [(33.0, "a new value"), (35.0, "the value after its reply")] {
            live_edit_size(&mut owner, value, layer_ui::ContactPhase::Move, 9);
            for _ in 0..2000 {
                owner.deliver();
                if owner.app_mut().rt.live_edit_dabs.busy && owner.app_mut().rt.live_edit_dabs.queued.is_none() { break; }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(owner.app_mut().rt.waiting_for_worker, "{phase}: the canvas is still blocked");
            assert!(owner.app_mut().rt.live_edit_dabs.busy, "{phase} starts building its dabs as its message is delivered");
            for _ in 0..2000 {
                if !owner.app_mut().rt.live_edit_dabs.busy { break; }
                owner.deliver();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        owner.worker.frames_in_flight().store(0, Ordering::Release);
    }

    #[test]
    fn live_edit_dab_worker_runs_off_thread_and_drops_stale_epoch_replies() {
        let host = ctk_runtime::platform::ThreadLoopHost::default();
        let lane = host.worker_lane("test-live-edit").unwrap();
        let main_thread = std::thread::current().id();
        let (tid_tx, tid_rx) = std::sync::mpsc::channel();
        lane.submit(
            layer_engine::live_edit_dabs_worker_job,
            Vec::new(),
            Box::new(move |outcome| {
                let _ = tid_tx.send((std::thread::current().id(), outcome));
            }),
        );
        let (worker_tid, outcome) = tid_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("worker reply");
        assert_ne!(worker_tid, main_thread);
        assert!(matches!(outcome, Outcome::Failed(_)));

        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.send(OwnerMsg::LiveEditDabsReady {
            epoch: u64::MAX,
            job_id: 1,
            outcome: Outcome::Failed("stale".into()),
        });
        owner.turn();
        assert_eq!(owner.host_error(), None);
    }

    #[test]
    fn continuous_action_key_coalesces_wrapped_canvas_bar_moves_by_context_and_gesture() {
        let cid1 = layer_ui::ContactId::new(1, std::num::NonZeroU64::new(5).unwrap());
        let cid2 = layer_ui::ContactId::new(2, std::num::NonZeroU64::new(5).unwrap());
        let cid3 = layer_ui::ContactId::new(1, std::num::NonZeroU64::new(6).unwrap());
        let source = layer_ui::ControlRef { revision: 1, surface: layer_ui::ControlSurface::SettingsBar as u32, slot: 0 };
        let setting = |phase, value| UiAction::ToolSettingContact { id: "tolerance".into(), phase, value: Some(value), gesture_id: 0 };
        let move_action = |cid, value| layer_ui::ControlInput::moved(cid, setting(layer_ui::ContactPhase::Move, value));
        assert_eq!(
            continuous_action_key(&move_action(cid1, 0.2)),
            continuous_action_key(&move_action(cid1, 0.7)),
        );
        assert_ne!(
            continuous_action_key(&move_action(cid1, 0.2)),
            continuous_action_key(&move_action(cid2, 0.7)),
        );
        assert_ne!(
            continuous_action_key(&move_action(cid1, 0.2)),
            continuous_action_key(&move_action(cid3, 0.7)),
        );
        for action in [
            layer_ui::ControlInput::down(source, cid1, 0, setting(layer_ui::ContactPhase::Down, 0.2)),
            layer_ui::ControlInput::up(cid1, setting(layer_ui::ContactPhase::Up, 0.2)),
            layer_ui::ControlInput::cancel(cid1),
            layer_ui::ControlInput::activate(source, UiAction::SetToolSetting { id: "tolerance".into(), value: 0.2 }),
        ] {
            assert_eq!(continuous_action_key(&action), None);
        }
        let grad_move = |cid, pos, index| layer_ui::ControlInput::moved(
            cid,
            layer_ui::GradientDestination::Tool { epoch: 1 }.edit_action(
                layer_ui::GradientEdit::Stop { index: Some(index), position: pos, color: None, remove: false },
                None,
            ),
        );
        assert_eq!(
            continuous_action_key(&grad_move(cid1, 0.25, 1)),
            continuous_action_key(&grad_move(cid1, 0.65, 1)),
        );
        assert_ne!(
            continuous_action_key(&grad_move(cid1, 0.25, 1)),
            continuous_action_key(&grad_move(cid3, 0.65, 2)),
        );
        assert!(is_continuous_document_edit(&grad_move(cid1, 0.25, 1)));
    }

    struct BrowserClock(Mutex<(u64, HostFrame)>);
    impl BrowserClock {
        fn new(now_ns: u64, period_ns: u64) -> Arc<Self> {
            Arc::new(Self(Mutex::new((now_ns, HostFrame { serial: 0, timestamp_ns: 0, period_ns, active: false, visible: true }))))
        }
        fn set_now(&self, now_ns: u64) { self.0.lock().unwrap().0 = now_ns; }
        fn begin(&self, now_ns: u64, period_ns: u64, visible: bool) {
            let mut g = self.0.lock().unwrap();
            g.0 = now_ns;
            g.1 = HostFrame { serial: g.1.serial + 1, timestamp_ns: now_ns, period_ns, active: true, visible };
        }
        fn end(&self) { self.0.lock().unwrap().1.active = false; }
    }
    impl ctk_runtime::platform::RuntimeClock for BrowserClock {
        fn now_ns(&self) -> u64 { self.0.lock().unwrap().0 }
        fn host_frame(&self) -> Option<HostFrame> { Some(self.0.lock().unwrap().1) }
    }

    struct BrowserOwner { owner: super::fixture::OwnerFixture, clock: Arc<BrowserClock>, now: u64, period_ns: u64 }
    impl BrowserOwner {
        fn start(period_ns: u64, settle: bool) -> Self {
            let clock = BrowserClock::new(1_000_000_000, period_ns);
            let owner = super::fixture::OwnerFixture::with_clock([1200, 800], clock.clone());
            let mut h = Self { owner, clock, now: 1_000_000_000, period_ns };
            for step in 0..if settle { 64 } else { 2 } {
                let _ = h.next_frame(true);
                if step == 0 || settle {
                    h.owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
                    h.owner.worker.show_drawing();
                    if !settle {
                        h.owner.worker.show_navigator();
                    }
                }
                if settle && h.owner.session().engine().backend().startup.complete
                    && h.owner.frame_demand() == Demand::Wait
                    && h.owner.worker.frames_in_flight().load(Ordering::Acquire) == 0
                {
                    break;
                }
            }
            let _ = h.owner.worker.take_frames();
            h
        }
        fn deliver_at(&mut self, at_ns: u64, msg: OwnerMsg) -> usize {
            self.clock.set_now(at_ns);
            self.owner.send(msg);
            self.owner.deliver();
            self.owner.worker.handle_commands();
            self.owner.worker.take_frames()
        }
        fn render_open(&mut self) -> (usize, Option<u64>) {
            self.owner.deliver();
            let wake = self.owner.render_now();
            self.owner.worker.handle_commands();
            (self.owner.worker.take_frames(), wake)
        }
        fn frame(&mut self, at_ns: u64, visible: bool) -> (usize, Option<u64>) {
            self.clock.begin(at_ns, self.period_ns, visible);
            let result = self.render_open();
            self.clock.end();
            result
        }
        fn next_frame(&mut self, visible: bool) -> (usize, Option<u64>) { self.now += self.period_ns; self.frame(self.now, visible) }
        fn step_input(&mut self, jitter_ns: i64, msg: impl FnOnce(u64) -> OwnerMsg) -> usize {
            self.now += self.period_ns;
            let frame_ns = self.now.saturating_add_signed(jitter_ns);
            assert_eq!(self.deliver_at(frame_ns - 500_000, msg(frame_ns - 500_000)), 0);
            self.frame(frame_ns, true).0
        }
    }

    use ctk::{GlideSource::App, ScrollGesture::{Detent, Held, Lift, Momentum}};
    use ctk_runtime::router::ScrollDelta::{self, Pixels, Value120};

    fn canvas_scroll(delta: ScrollDelta, gesture: ctk::ScrollGesture, time_ns: u64) -> OwnerMsg {
        OwnerMsg::Scroll(ctk_runtime::router::ContentScroll { position_physical: [600., 400.], delta, gesture, modifiers: ctk::KeyModifiers::default(), time_ns })
    }

    fn browser_pointer(phase: ContactPhase, x: f32, time_ns: u64) -> OwnerMsg {
        OwnerMsg::Pointer { id: 1, phase, button: PointerButton::Primary, position_physical: [x, 400.], time_ns }
    }

    #[test]
    fn browser_frames_admit_every_early_and_late_callback_for_pan_wheel_and_ink() {
        let jitter = |step: u64| if step.is_multiple_of(2) { -400_000 } else { 400_000 };
        let pinch = |phase, delta_physical, scale| OwnerMsg::Pinch { phase, origin_physical: [600., 400.], delta_physical, scale, rotation: 0., time_ns: 100, explicit_end: false };
        let wheel = |time_ns| canvas_scroll(Value120([0, 120]), Detent, time_ns);
        for period_ns in [8_333_333u64, 16_666_667] {
            let mut h = BrowserOwner::start(period_ns, true);
            assert_eq!(h.owner.session().engine().backend().clock.refresh(), None);
            h.owner.send(pinch(GesturePhase::Begin, [0., 0.], 1.));
            for step in 0..8u64 {
                assert_eq!(h.step_input(jitter(step), |_| pinch(GesturePhase::Update, [4., 2.], 1. + (step + 1) as f32 * 0.01)), 1, "period={period_ns} pan={step}");
            }
            h.owner.send(pinch(GesturePhase::End, [0., 0.], 1.08));
            let _ = h.next_frame(true);
            for step in 0..6u64 {
                assert_eq!(h.step_input(jitter(step), wheel), 1, "period={period_ns} wheel={step}");
            }
            h.now += period_ns * 3;
            let _ = h.next_frame(true);
            assert_eq!(h.step_input(0, |t| browser_pointer(ContactPhase::Down, 400., t)), 1, "period={period_ns} down");
            for step in 1..=8u64 {
                assert_eq!(h.step_input(jitter(step), |t| browser_pointer(ContactPhase::Move, 400. + step as f32 * 10., t)), 1, "period={period_ns} ink={step}");
            }
            assert_eq!(h.step_input(0, |t| browser_pointer(ContactPhase::Up, 490., t)), 1, "period={period_ns} up");
            assert_eq!(h.owner.session().engine().backend().clock.refresh(), None);
            assert_eq!(h.owner.runtime().query().frame_period_ns, period_ns);
            h.now += period_ns * 4;
            assert!((0..8).any(|_| h.next_frame(true).1.is_none()), "period={period_ns} idle must arm no wake");
            h.owner.worker.hold_picture_until(web_time::Instant::now() + Duration::from_millis(40));
            let timer_wake = h.next_frame(true).1;
            assert!(timer_wake.is_some_and(|d| d > h.now + 10_000_000), "period={period_ns} WaitUntil must stay on real time: {timer_wake:?}");
        }
    }

    #[test]
    fn two_input_batches_between_and_inside_a_browser_frame_produce_one_owner_render_and_one_submit() {
        let period_ns = 16_666_667u64;
        let mut h = BrowserOwner::start(period_ns, true);
        assert_eq!(h.step_input(0, |t| browser_pointer(ContactPhase::Down, 400., t)), 1);
        let frames_before = h.owner.session().engine().metrics().frames;
        let (move1_ns, move2_ns) = (h.now + 9_000_000, h.now + 13_000_000);
        for (at_ns, x) in [(move1_ns, 440.), (move2_ns, 480.)] {
            assert_eq!(h.deliver_at(at_ns, browser_pointer(ContactPhase::Move, x, at_ns)), 0);
            assert_eq!(h.owner.session().engine().metrics().frames, frames_before);
        }
        h.now += period_ns;
        h.clock.begin(h.now, period_ns, true);
        assert_eq!(h.render_open().0, 1);
        assert_eq!(h.owner.session().engine().metrics().frames, frames_before + 1);
        assert_eq!(h.owner.session().engine().metrics().last_consumed_paint_ns, move2_ns);
        assert!(!h.owner.session().engine().has_pending_input());
        let up_ns = h.now + 500_000;
        h.clock.set_now(up_ns);
        h.owner.send(browser_pointer(ContactPhase::Up, 520., up_ns));
        let (late_frames, deferred_wake) = h.render_open();
        h.clock.end();
        assert_eq!((late_frames, h.owner.session().engine().metrics().frames), (0, frames_before + 1));
        assert!(deferred_wake.is_some());
        assert_eq!(h.next_frame(true).0, 1);
        assert_eq!(h.owner.session().engine().metrics().frames, frames_before + 2);
        assert!(!h.owner.session().engine().has_pending_input());
        for _ in 0..8 { if !h.owner.session().engine().has_active_stroke() { break; } let _ = h.next_frame(true); }
        assert!(!h.owner.session().engine().has_active_stroke());
        assert!(h.owner.session().engine().metrics().committed_strokes >= 1);
    }

    #[test]
    fn hidden_browser_frames_coalesce_within_a_serial_and_pace_continuing_motion_by_period() {
        let period_ns = 16_666_667u64;
        let mut h = BrowserOwner::start(period_ns, false);
        assert_eq!(h.owner.frame_demand(), Demand::Animate);
        h.now += period_ns;
        h.clock.begin(h.now, period_ns, false);
        let (frames, wake) = h.render_open();
        assert_eq!(frames, 1);
        let due = wake.expect("continuing hidden motion keeps a timed wake");
        assert!(due >= h.now + period_ns, "hidden wake must be paced by period: due={due} now={}", h.now);
        assert_eq!(h.render_open(), (0, Some(due)));
        h.clock.end();
        assert_eq!(h.frame(h.now + 2_000_000, false), (0, Some(due)));
        let (next_frames, next_wake) = h.frame(due, false);
        assert_eq!(next_frames, 1);
        assert!(next_wake.is_none_or(|d| d >= due + period_ns), "next hidden wake must stay period-paced: {next_wake:?} vs {due}");
    }

    #[test]
    fn canvas_pan_glide_stops_before_pen_down_and_maps_first_stroke_point_with_still_camera() {
        let period_ns = 16_666_667u64;
        let ms = 1_000_000u64;
        let mut h = BrowserOwner::start(period_ns, true);
        let pen_device = Arc::new(content_input::InputDevice::pen(
            1,
            content_input::Axes(content_input::Axes::PRESSURE.0),
            content_input::DeviceFeatures::default(),
            2,
        ));
        let pen_info = crate::capy_app::headless_pen_device_info(&pen_device);
        let send_flick = |h: &mut BrowserOwner, delta: [f32; 2], tag: &str| {
            let start = h.now;
            for i in 0..8u64 {
                let t = start + i * 8 * ms;
                h.deliver_at(t, canvas_scroll(Pixels(delta), Held, t));
            }
            let lift = start + 64 * ms;
            h.deliver_at(lift, canvas_scroll(Pixels([0., 0.]), Lift(App), lift));
            h.now = lift;
            let _ = h.next_frame(true);
            assert_eq!(h.owner.frame_demand(), Demand::Animate, "{tag}");
        };

        send_flick(&mut h, [16., 12.], "pen");
        let _ = h.next_frame(true);
        let still_camera = h.owner.session().camera().clone();
        let still_rev = still_camera.revision;
        let mut normalizer = content_input::ContactNormalizer::new();
        let down_ns = h.now + 4 * ms;
        let down_sample = content_input::Sample {
            position: [600.0, 400.0], pressure: 0.7, tilt: [0.0; 2], twist: 0.0, distance: 0.0,
            time_ns: down_ns, phase: PenPhase::Down, estimate: None,
        };
        let down_meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 9, content_input::ToolKind::Pen, content_input::SampleFlags::PRIMARY, down_ns);
        let down_batch = normalizer.normalize_real(down_meta, &[down_sample]).pop().unwrap();
        let late_tail = canvas_scroll(Pixels([10., 10.]), Momentum, down_ns + ms);
        h.clock.set_now(down_ns + ms);
        h.owner.send(OwnerMsg::Contact { batch: down_batch, info: Arc::clone(&pen_info) });
        h.owner.send(late_tail);
        h.owner.deliver();
        assert_eq!(h.owner.session().camera().revision, still_rev);
        assert_eq!(h.owner.session().camera().translation, still_camera.translation);
        let _ = h.next_frame(true);
        assert_eq!(h.owner.session().camera().translation, still_camera.translation);
        assert!(h.owner.session().engine().has_active_stroke());

        let up_ns = h.now + 4 * ms;
        let up_sample = content_input::Sample {
            position: [605.0, 400.0], pressure: 0.0, tilt: [0.0; 2], twist: 0.0, distance: 0.0,
            time_ns: up_ns, phase: PenPhase::Up, estimate: None,
        };
        let up_meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 9, content_input::ToolKind::Pen, content_input::SampleFlags::PRIMARY, up_ns);
        let up_batch = normalizer.normalize_real(up_meta, &[up_sample]).pop().unwrap();
        h.deliver_at(up_ns, OwnerMsg::Contact { batch: up_batch, info: Arc::clone(&pen_info) });
        for _ in 0..6 { let _ = h.next_frame(true); }
        assert_eq!(h.owner.session().camera().translation, still_camera.translation);
        assert_eq!(h.owner.frame_demand(), Demand::Wait);

        for (idx, interrupt) in [
            OwnerMsg::StopScroll,
            OwnerMsg::Blur,
            OwnerMsg::ShowDrawings,
            OwnerMsg::Key {
                key: ctk::KeyPress { keysym: 0x20, utf8: " ".into(), modifiers: ctk::KeyModifiers::default() },
                pressed: true, input_ns: 0, divider: None,
            },
            OwnerMsg::Pinch { phase: GesturePhase::Begin, origin_physical: [600., 400.], delta_physical: [0.; 2], scale: 1.0, rotation: 0.0, time_ns: 0, explicit_end: false },
            OwnerMsg::Pointer { id: 1, phase: ContactPhase::Down, button: PointerButton::Primary, position_physical: [600., 400.], time_ns: 0 },
            OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                id: 1, phase: ContactPhase::Down, position_physical: [600., 400.],
                time: ctk_runtime::router::InputTimestamp::same(0),
                route: ctk_runtime::router::ContactRoute::Direct,
                cancel_reason: layer_ui::TouchCancelReason::Rollback,
                navigation_only: false,
            }]),
            OwnerMsg::DispatchAsync {
                action: UiAction::Invoke { command: layer_ui::CommandId::NewDocument },
                seq: 1, accepted_ns: 0,
            },
        ].into_iter().enumerate() {
            let mut h = BrowserOwner::start(period_ns, true);
            send_flick(&mut h, [14., 10.], &format!("interrupt-{idx}"));
            let before = h.owner.session().camera().translation;
            h.deliver_at(h.now + 2 * ms, interrupt);
            let _ = h.next_frame(true);
            assert_eq!(h.owner.session().camera().translation, before, "interrupt-{idx}");
        }
    }

    #[test]
    fn canvas_pan_glide_matches_across_frame_rates_and_slides_without_bounce_at_edges() {
        let ms = 1_000_000u64;
        let run_at_rate = |period_ns: u64, skip_frame: bool| -> [f32; 2] {
            let mut h = BrowserOwner::start(period_ns, true);
            let start_pos = h.owner.session().camera().translation;
            let t0 = h.now;
            for i in 0..6u64 {
                let t = t0 + i * 8 * ms;
                h.deliver_at(t, canvas_scroll(Pixels([6., 8.]), Held, t));
            }
            let lift = t0 + 48 * ms;
            h.deliver_at(lift, canvas_scroll(Pixels([0., 0.]), Lift(App), lift));
            h.now = lift;
            let mut idle_wakes = 0;
            for step in 0..160 {
                if skip_frame && step == 3 {
                    h.now += period_ns * 2;
                }
                let (_, wake) = h.next_frame(true);
                if h.owner.frame_demand() == Demand::Wait && wake.is_none() {
                    idle_wakes += 1;
                    break;
                }
            }
            assert_eq!(idle_wakes, 1, "period={period_ns}: glide must stop cleanly with no extra wake");
            let end_pos = h.owner.session().camera().translation;
            [end_pos[0] - start_pos[0], end_pos[1] - start_pos[1]]
        };

        let travel_60 = run_at_rate(16_666_667, false);
        let travel_90 = run_at_rate(11_111_111, false);
        let travel_120 = run_at_rate(8_333_333, true);
        assert!(travel_60[0].hypot(travel_60[1]) > 150.0);
        for (label, other) in [("90Hz", travel_90), ("120Hz+skip", travel_120)] {
            assert!((other[0] - travel_60[0]).abs() < 1.0 && (other[1] - travel_60[1]).abs() < 1.0, "{label}: {other:?} vs {travel_60:?}");
        }

        let mut h = BrowserOwner::start(16_666_667, true);
        for _ in 0..30 {
            let t = h.now + ms;
            h.now = t;
            h.deliver_at(t, canvas_scroll(Pixels([200., 0.]), Detent, t));
        }
        let edge_x = h.owner.session().camera().translation[0];
        let start_y = h.owner.session().camera().translation[1];
        let t0 = h.now + 50 * ms;
        for i in 0..8u64 {
            let t = t0 + i * 8 * ms;
            h.deliver_at(t, canvas_scroll(Pixels([12., 12.]), Held, t));
        }
        let lift = t0 + 64 * ms;
        h.deliver_at(lift, canvas_scroll(Pixels([0., 0.]), Lift(App), lift));
        h.now = lift;
        let mut xs = Vec::new();
        for _ in 0..120 {
            let _ = h.next_frame(true);
            xs.push(h.owner.session().camera().translation[0]);
            if h.owner.frame_demand() == Demand::Wait { break; }
        }
        assert!(xs.iter().all(|&x| (x - edge_x).abs() < 1e-2), "x must stay clamped at edge with no bounce: {xs:?}");
        assert!(h.owner.session().camera().translation[1] < start_y - 120.0, "y must keep gliding along the edge");
        let t_back = h.now + 50 * ms;
        h.deliver_at(t_back, canvas_scroll(Pixels([-1., 0.]), Detent, t_back));
        assert!(h.owner.session().camera().translation[0] > edge_x + 0.5, "reversing inward by 1 px must move immediately");

        let mut rotated = BrowserOwner::start(16_666_667, true);
        rotated.deliver_at(rotated.now + ms, OwnerMsg::Pinch {
            phase: GesturePhase::Begin, origin_physical: [600., 400.], delta_physical: [0.; 2], scale: 1.0, rotation: 0.0, time_ns: rotated.now + ms, explicit_end: false,
        });
        rotated.deliver_at(rotated.now + 2 * ms, OwnerMsg::Pinch {
            phase: GesturePhase::Update, origin_physical: [600., 400.], delta_physical: [0.; 2], scale: 1.0, rotation: std::f32::consts::FRAC_PI_4, time_ns: rotated.now + 2 * ms, explicit_end: false,
        });
        rotated.deliver_at(rotated.now + 3 * ms, OwnerMsg::Pinch {
            phase: GesturePhase::End, origin_physical: [600., 400.], delta_physical: [0.; 2], scale: 1.0, rotation: 0.0, time_ns: rotated.now + 3 * ms, explicit_end: false,
        });
        for _ in 0..30 {
            let t = rotated.now + ms;
            rotated.now = t;
            rotated.deliver_at(t, canvas_scroll(Pixels([200., 0.]), Detent, t));
        }
        let rot_start = rotated.owner.session().camera().translation;
        let t0 = rotated.now + 50 * ms;
        for i in 0..8u64 {
            let t = t0 + i * 8 * ms;
            rotated.deliver_at(t, canvas_scroll(Pixels([12., 12.]), Held, t));
        }
        let lift = t0 + 64 * ms;
        rotated.deliver_at(lift, canvas_scroll(Pixels([0., 0.]), Lift(App), lift));
        rotated.now = lift;
        let mut settled = false;
        for _ in 0..140 {
            let (_, wake) = rotated.next_frame(true);
            if rotated.owner.frame_demand() == Demand::Wait && wake.is_none() {
                settled = true;
                break;
            }
        }
        assert!(settled, "rotated edge glide must settle with no idle wakes");
        assert!(rotated.owner.session().camera().translation[1] < rot_start[1] - 60.0);
    }

    #[test]
    fn filter_trial_takes_priority_over_tab_history_and_holds_thumbnails_until_discard() {
        let mut owner = super::fixture::OwnerFixture::with_storage_detached([1200, 800], None);
        owner.report_launch_presented();
        owner.turn();
        owner.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::New { group: false, clipped: false },
        });
        owner.turn();
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::NewDocument });
        owner.turn();
        let nd_id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::Create });
        for _ in 0..8 {
            owner.turn();
            if owner.runtime().drawing_tabs.order().len() == 2 {
                break;
            }
        }
        let initial_order = owner.runtime().drawing_tabs.order().to_vec();
        assert_eq!(initial_order.len(), 2);
        let first_id = initial_order[0].to_string();
        let second_id = initial_order[1].to_string();
        owner.send(OwnerMsg::ReorderDrawingTab {
            id: second_id,
            before_id: Some(first_id),
        });
        owner.turn();
        let reordered = owner.runtime().drawing_tabs.order().to_vec();
        assert_ne!(reordered, initial_order);

        owner.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState {
                layout: layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk),
                ..layer_ui::WorkspaceState::default()
            }),
        });
        owner.dispatch(UiAction::Effect {
            action: EffectAction::TryFilter { effect: "gaussian_blur".into() },
        });
        owner.turn();
        assert!(owner.session().has_filter_trial());
        assert!(owner.session().engine().has_scene_preview());

        let layer_id = owner.state().layers[0].id;
        owner.send(OwnerMsg::RequestThumbnails { drawing: owner.state().document_file.drawing, layers: vec![(layer_id, 1, false)], released: Vec::new() });
        owner.turn();
        assert!(owner.runtime().thumbnails.pending.is_empty());
        assert!(!owner.runtime().thumbnails.deferred.is_empty());

        owner.send(OwnerMsg::DrawingTabOrderHistory { redo: false });
        owner.turn();
        assert!(!owner.session().has_filter_trial());
        assert!(!owner.session().engine().has_scene_preview());
        assert_eq!(owner.runtime().drawing_tabs.order(), reordered.as_slice());

        for _ in 0..8 {
            owner.turn();
            if !owner.runtime().thumbnails.pending.is_empty() {
                break;
            }
        }
        assert!(owner.runtime().thumbnails.deferred.is_empty());
        assert_eq!(owner.runtime().thumbnails.pending.len(), 1);

        owner.send(OwnerMsg::DrawingTabOrderHistory { redo: false });
        owner.turn();
        assert_eq!(owner.runtime().drawing_tabs.order(), initial_order.as_slice());
    }

    #[test]
    fn skipped_unconfigured_frame_does_not_rewake_owner() {
        struct CountingWaker(Arc<std::sync::atomic::AtomicUsize>);
        impl LoopWaker for CountingWaker {
            fn wake(&self) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            }
            fn wait_until(&self, _: Option<u64>) {}
        }
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = owner.app_mut();
        app.rt.signals = Arc::new(OwnerSignals {
            waker: Arc::new(CountingWaker(wakes.clone())),
            queued: Mutex::default(),
            workspace: AtomicBool::new(false),
        });
        app.rt.configured_geometry = false;
        app.rt.needs_present = true;
        app.rt.waiting_for_worker = false;
        let now_ns = app.now_ns();
        let period_ns = app.period_ns();
        assert!(app.render_if_due(now_ns, period_ns, Demand::Work).is_none());
        assert_eq!(wakes.load(std::sync::atomic::Ordering::Acquire), 0);
    }

    #[test]
    fn display_rotation_delivery_sequence_tracks_per_display_baseline_and_same_size_flips() {
        let size = [844u32, 390];
        let mut owner = super::fixture::OwnerFixture::unconfigured(size);
        let configure = |geometry_epoch, display_id, rotation, logical: [u32; 2], configured| {
            OwnerMsg::CanvasGeometry {
                layout: Arc::new(ctk_runtime::state::ShellLayout {
                    geometry_epoch,
                    display_id,
                    rotation,
                    size: SurfaceSize::Logical(logical),
                    scale: 1.0,
                    configured,
                    ..Default::default()
                }),
            }
        };
        let angle_matches = |actual: f32, expected: f32| {
            let delta = actual - expected;
            (delta.cos() - 1.0).abs() < 1e-4 && delta.sin().abs() < 1e-4
        };

        assert_eq!(owner.runtime().display_rotation, None);

        owner.send(configure(1, 1, None, size, true));
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        assert_eq!(owner.runtime().display_rotation, None);
        assert_eq!(owner.runtime().geometry_epoch, 1);
        let base_camera = owner.state().camera.clone();
        assert_eq!(base_camera.viewport, size);
        assert!(angle_matches(base_camera.rotation, 0.0));
        let _ = owner.take_frames();
        let _ = owner.ui_messages();

        owner.send(configure(2, 1, Some(DisplayRotation::R90), size, true));
        owner.settle(64);
        assert_eq!(owner.runtime().display_rotation, Some((1, DisplayRotation::R90)));
        assert_eq!(owner.runtime().geometry_epoch, 2);
        assert_eq!(owner.state().camera, base_camera);
        let _ = owner.take_frames();
        let _ = owner.ui_messages();

        owner.send(configure(3, 1, None, size, true));
        owner.settle(64);
        assert_eq!(owner.runtime().display_rotation, Some((1, DisplayRotation::R90)));
        assert_eq!(owner.runtime().geometry_epoch, 3);
        assert_eq!(owner.state().camera, base_camera);
        let _ = owner.take_frames();
        let _ = owner.ui_messages();

        owner.send(configure(4, 1, Some(DisplayRotation::R270), size, true));
        owner.deliver();
        assert_eq!(owner.runtime().display_rotation, Some((1, DisplayRotation::R270)));
        assert_eq!(owner.runtime().geometry_epoch, 4);
        assert!(owner.runtime().needs_present);
        assert!(owner.app_mut().urgency.expedite);
        let flipped_camera = owner.state().camera.clone();
        assert_eq!(flipped_camera.viewport, size);
        assert_eq!(flipped_camera.zoom, base_camera.zoom);
        assert_eq!(flipped_camera.revision, base_camera.revision + 1);
        assert!(angle_matches(flipped_camera.rotation, base_camera.rotation - std::f32::consts::PI));
        let flip_snapshots: Vec<_> = owner.ui_messages().into_iter().filter_map(|msg| match msg {
            UiMsg::Snapshot(snap) => Some(snap),
            _ => None,
        }).collect();
        assert!(flip_snapshots.iter().any(|snap| (snap.change.regions & layer_ui::regions::CAMERA) != 0));
        assert!(flip_snapshots.last().is_some_and(|snap| angle_matches(snap.camera.rotation, flipped_camera.rotation)));
        owner.turn();
        assert!(owner.take_frames() > 0);
        assert_eq!(owner.state().camera, flipped_camera);
        owner.settle(64);
        let _ = owner.take_frames();
        let _ = owner.ui_messages();

        owner.send(configure(5, 1, Some(DisplayRotation::R270), size, true));
        owner.settle(64);
        assert_eq!(owner.runtime().display_rotation, Some((1, DisplayRotation::R270)));
        assert_eq!(owner.runtime().geometry_epoch, 5);
        assert_eq!(owner.state().camera, flipped_camera);
        let _ = owner.take_frames();
        let _ = owner.ui_messages();

        owner.send(configure(2, 1, Some(DisplayRotation::R90), size, true));
        owner.send(configure(5, 1, Some(DisplayRotation::R90), size, true));
        owner.send(configure(99, 1, Some(DisplayRotation::R90), size, false));
        owner.deliver();
        assert_eq!(owner.runtime().display_rotation, Some((1, DisplayRotation::R270)));
        assert_eq!(owner.runtime().geometry_epoch, 5);
        assert_eq!(owner.state().camera, flipped_camera);
        assert!(!owner.runtime().needs_present);
        assert!(owner.ui_messages().is_empty());

        owner.send(configure(6, 1, Some(DisplayRotation::R90), size, true));
        owner.deliver();
        assert_eq!(owner.runtime().display_rotation, Some((1, DisplayRotation::R90)));
        assert_eq!(owner.runtime().geometry_epoch, 6);
        assert!(owner.runtime().needs_present);
        assert!(owner.app_mut().urgency.expedite);
        let returned_camera = owner.state().camera.clone();
        assert_eq!(returned_camera.viewport, size);
        assert_eq!(returned_camera.zoom, base_camera.zoom);
        assert_eq!(returned_camera.revision, flipped_camera.revision + 1);
        assert!(angle_matches(returned_camera.rotation, base_camera.rotation));
        assert!((returned_camera.translation[0] - base_camera.translation[0]).abs() < 1e-2);
        assert!((returned_camera.translation[1] - base_camera.translation[1]).abs() < 1e-2);
        owner.turn();
        assert!(owner.take_frames() > 0);
        assert_eq!(owner.state().camera, returned_camera);

        owner.send(configure(7, 2, None, size, true));
        owner.turn();
        assert_eq!(owner.runtime().display_rotation, None);
        assert_eq!(owner.runtime().geometry_epoch, 7);
        assert_eq!(owner.state().camera, returned_camera);

        owner.send(configure(8, 2, Some(DisplayRotation::R0), size, true));
        owner.turn();
        assert_eq!(owner.runtime().display_rotation, Some((2, DisplayRotation::R0)));
        assert_eq!(owner.runtime().geometry_epoch, 8);
        assert_eq!(owner.state().camera, returned_camera);

        let portrait = [390u32, 844];
        owner.send(configure(9, 2, Some(DisplayRotation::R90), portrait, true));
        owner.turn();
        assert_eq!(owner.runtime().display_rotation, Some((2, DisplayRotation::R90)));
        assert_eq!(owner.runtime().geometry_epoch, 9);
        assert_eq!(owner.state().camera.viewport, portrait);
        assert_eq!(owner.state().camera.zoom, base_camera.zoom);
        assert!(angle_matches(owner.state().camera.rotation, returned_camera.rotation - std::f32::consts::FRAC_PI_2));
    }

    #[test]
    fn canvas_geometry_forwards_shell_mouse_double_click_interval_to_session() {
        let size = [800u32, 600];
        let mut owner = super::fixture::OwnerFixture::unconfigured(size);
        assert_eq!(owner.session().mouse_double_click_ns(), None);
        let send_layout = |owner: &mut super::fixture::OwnerFixture, epoch: u64, configured: bool, interval_ns: u64| {
            owner.send(OwnerMsg::CanvasGeometry {
                layout: Arc::new(ctk_runtime::state::ShellLayout {
                    geometry_epoch: epoch,
                    size: SurfaceSize::Logical(size),
                    scale: 1.0,
                    configured,
                    double_click: ctk::DoubleClickPolicy { interval_ns, distance: 8.0 },
                    ..Default::default()
                }),
            });
            owner.deliver();
        };

        send_layout(&mut owner, 1, true, 420_000_000);
        assert_eq!(owner.session().mouse_double_click_ns(), Some(420_000_000));

        send_layout(&mut owner, 1, true, 600_000_000);
        assert_eq!(owner.session().mouse_double_click_ns(), Some(600_000_000));

        send_layout(&mut owner, 99, false, 510_000_000);
        assert_eq!(owner.session().mouse_double_click_ns(), Some(510_000_000));
    }

    #[test]
    fn canvas_geometry_keeps_its_place_among_pen_input_and_queued_commands_in_one_turn() {
        let size_a = [390u32, 844];
        let size_b = [844u32, 390];
        let configure = |geometry_epoch, rotation, logical: [u32; 2]| OwnerMsg::CanvasGeometry {
            layout: Arc::new(ctk_runtime::state::ShellLayout {
                geometry_epoch,
                display_id: 1,
                rotation: Some(rotation),
                size: SurfaceSize::Logical(logical),
                scale: 1.0,
                configured: true,
                ..Default::default()
            }),
        };
        let pen_device = Arc::new(content_input::InputDevice {
            id: 17,
            class: content_input::DeviceClass::Pen,
            identity: content_input::DeviceIdentity {
                vendor: Some(1),
                product: Some(2),
                name: "Pen".into(),
                serial: 0,
                hardware_id: 0,
                os_key: None,
            },
            axes: content_input::Axes::PRESSURE,
            features: content_input::DeviceFeatures::HOVER,
            buttons: 1,
            tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
        });
        let pen_info = Arc::new(crate::capy_app::headless_pen_device_info(&pen_device));
        let make_batch = |norm: &mut content_input::ContactNormalizer, phase, position, pressure, time_ns| {
            let sample = content_input::Sample {
                position,
                pressure,
                tilt: [0.0; 2],
                twist: 0.0,
                distance: 0.0,
                time_ns,
                phase,
                estimate: None,
            };
            let meta = content_input::BatchMeta::new(
                Arc::clone(&pen_device),
                17,
                content_input::ToolKind::Pen,
                content_input::SampleFlags::PRIMARY,
                time_ns,
            );
            norm.normalize_real(meta, &[sample]).pop().unwrap()
        };
        let setup_owner = |with_vector_layer: bool| {
            let mut owner = super::fixture::OwnerFixture::unconfigured(size_a);
            owner.worker.publish_backing();
            owner.send(configure(1, DisplayRotation::R0, size_a));
            owner.turn();
            owner.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
            if with_vector_layer {
                owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::NewVectorLayer });
            }
            owner.settle(16);
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            owner.worker.show_drawing();
            owner.settle(64);
            owner
        };

        let mut control = setup_owner(true);
        let cam_a = control.session().state().camera.clone();
        let [doc_w, doc_h] = control.session().engine().document().composition().size.map(|v| v as f32);
        let to_surface = |cam: &layer_ui::Camera, doc: [f32; 2]| {
            let p = layer_core::Affine(cam.document_to_surface()).map(layer_core::Point { x: doc[0], y: doc[1] });
            [p.x, p.y]
        };
        let d_down = [doc_w * 0.25, doc_h * 0.25];
        let d_move_a = [doc_w * 0.35, doc_h * 0.30];
        let d_move_b = [doc_w * 0.75, doc_h * 0.65];
        let d_up_b = [doc_w * 0.82, doc_h * 0.78];
        let s_down = to_surface(&cam_a, d_down);
        let s_move_a = to_surface(&cam_a, d_move_a);

        let mut norm = content_input::ContactNormalizer::new();
        let t0 = control.clock.now_ns() + 10_000_000;
        control.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Down, s_down, 0.7, t0), info: Arc::clone(&pen_info) });
        control.turn();
        control.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Move, s_move_a, 0.7, t0 + 8_000_000), info: Arc::clone(&pen_info) });
        control.turn();
        control.send(configure(2, DisplayRotation::R90, size_b));
        control.turn();
        let cam_b = control.session().state().camera.clone();
        assert_eq!(cam_b.viewport, size_b);
        let s_move_b_real = to_surface(&cam_b, d_move_b);
        let s_up_b_real = to_surface(&cam_b, d_up_b);
        let stale_up = cam_a.input_transform().map(layer_core::Point { x: s_up_b_real[0], y: s_up_b_real[1] });
        assert!((stale_up.x - d_up_b[0]).hypot(stale_up.y - d_up_b[1]) > 50.0, "precondition: camera A and camera B must disagree at Up B");
        control.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Move, s_move_b_real, 0.7, t0 + 16_000_000), info: Arc::clone(&pen_info) });
        control.turn();
        control.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Up, s_up_b_real, 0.0, t0 + 24_000_000), info: Arc::clone(&pen_info) });
        control.settle(32);
        let extract_anchors = |owner: &super::fixture::OwnerFixture| -> Vec<[f64; 2]> {
            let layer = owner.session().engine().document().working.occurrence.expect("vector layer active");
            let vlayer = owner.session().engine().document().scene().vector_layer(layer).expect("vector layer");
            assert_eq!(vlayer.path_count(), 1, "expected one committed vector stroke");
            let sub = &vlayer.paths().next().unwrap().1.geometry.subpaths()[0];
            sub.anchors().map(|a| a.point()).collect()
        };
        let control_pts = extract_anchors(&control);
        let control_last = *control_pts.last().expect("control stroke end");
        assert!((control_last[0] as f32 - d_up_b[0]).hypot(control_last[1] as f32 - d_up_b[1]) < 2.0);

        let mut batched = setup_owner(true);
        let mut norm = content_input::ContactNormalizer::new();
        let t1 = batched.clock.now_ns() + 10_000_000;
        batched.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Down, s_down, 0.7, t1), info: Arc::clone(&pen_info) });
        batched.turn();
        batched.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Move, s_move_a, 0.7, t1 + 8_000_000), info: Arc::clone(&pen_info) });
        batched.send(configure(2, DisplayRotation::R90, size_b));
        batched.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Move, s_move_b_real, 0.7, t1 + 16_000_000), info: Arc::clone(&pen_info) });
        batched.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Up, s_up_b_real, 0.0, t1 + 24_000_000), info: Arc::clone(&pen_info) });
        batched.deliver();
        batched.settle(32);
        let batched_pts = extract_anchors(&batched);
        let batched_last = *batched_pts.last().expect("batched stroke end");
        assert!(
            (batched_last[0] as f32 - d_up_b[0]).hypot(batched_last[1] as f32 - d_up_b[1]) < 2.0,
            "Move B and Up B must use camera B after CanvasGeometry B in the same turn: got {batched_last:?}, expected {d_up_b:?}, control {control_last:?}"
        );
        assert_eq!(batched_pts.len(), control_pts.len());
        for (a, b) in batched_pts.iter().zip(&control_pts) {
            assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1.0, "batched {a:?} diverged from control {b:?}");
        }

        let mut queued_before = setup_owner(true);
        let first_vector = queued_before.session().engine().document().working.occurrence.expect("initial vector layer");
        let mut norm = content_input::ContactNormalizer::new();
        let t2 = queued_before.clock.now_ns() + 10_000_000;
        queued_before.dispatch(UiAction::Invoke { command: layer_ui::CommandId::NewVectorLayer });
        queued_before.send(configure(2, DisplayRotation::R90, size_b));
        queued_before.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Down, s_move_b_real, 0.7, t2), info: Arc::clone(&pen_info) });
        queued_before.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Move, s_up_b_real, 0.7, t2 + 8_000_000), info: Arc::clone(&pen_info) });
        queued_before.send(OwnerMsg::Contact { batch: make_batch(&mut norm, PenPhase::Up, s_up_b_real, 0.0, t2 + 16_000_000), info: Arc::clone(&pen_info) });
        queued_before.deliver();
        queued_before.settle(32);
        let second_vector = queued_before.session().engine().document().working.occurrence.expect("new vector layer active");
        assert_ne!(second_vector, first_vector, "NewVectorLayer must create a distinct active layer");
        assert_eq!(queued_before.session().engine().document().scene().vector_layer(first_vector).unwrap().path_count(), 0, "stroke must not land on the old layer");
        let q_pts = extract_anchors(&queued_before);
        let q_first = *q_pts.first().expect("stroke on newly created vector layer");
        let q_last = *q_pts.last().expect("stroke end on newly created vector layer");
        assert!((q_first[0] as f32 - d_move_b[0]).hypot(q_first[1] as f32 - d_move_b[1]) < 2.0, "queued NewVectorLayer must precede CanvasGeometry B and Down B: {q_first:?}");
        assert!((q_last[0] as f32 - d_up_b[0]).hypot(q_last[1] as f32 - d_up_b[1]) < 2.0, "Up B must map under camera B: {q_last:?}");
    }

    #[test]
    fn web_stage_order_presents_new_selection_before_first_compile_and_paces_one_per_frame() {
        use ctk_runtime::platform::{
            COMPOSITOR_STAGE, CONTENT_STAGE, FrameScheduler, Handled, LoopBody, LoopStage, LoopWaker,
            MODEL_STAGE, RUN_AGAIN, RuntimeClock, UI_STAGE,
        };
        use ctk_runtime::ui::{AppEvent, CtkApp};
        use layer_core::DefaultBrushPreset;
        use layer_render_wgpu::{CompileFrameWake, web_pacer::{StartedCompile, WebCompileScheduler}};
        use std::cell::RefCell;
        use std::collections::VecDeque;

        struct TestWaker;
        impl LoopWaker for TestWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        #[derive(Clone, Debug, PartialEq, Eq)]
        enum Event {
            Present { serial: u64, preset: u32 },
            CompileStart { serial: u64, recipe: usize },
        }

        struct Harness {
            owner: super::fixture::OwnerFixture,
            app: crate::capy_app::CapyCtkApp,
            scheduler: WebCompileScheduler,
            in_flight: Vec<StartedCompile>,
            pending_snapshots: VecDeque<Arc<UiSnapshot>>,
            ui_preset: u32,
            pending_scene: Option<u32>,
            published_chrome: Option<(u64, u32)>,
            shown_chrome: u64,
            observed_chrome_rev: u64,
            presented_serial: Option<u64>,
            present_blocked_serial: u64,
            skip_present_serial: Option<u64>,
            defer_compositor_serial: Option<u64>,
            recipes_per_startup: usize,
            next_recipe: usize,
            log: Vec<Event>,
            model_waker: Option<Arc<dyn LoopWaker>>,
            content_waker: Option<Arc<dyn LoopWaker>>,
            ui_waker: Option<Arc<dyn LoopWaker>>,
            comp_waker: Option<Arc<dyn LoopWaker>>,
        }

        thread_local! {
            static HARNESS: RefCell<Option<Harness>> = const { RefCell::new(None) };
        }
        struct ClearHarness;
        impl Drop for ClearHarness {
            fn drop(&mut self) { HARNESS.with(|slot| *slot.borrow_mut() = None); }
        }
        fn with_harness<T>(f: impl FnOnce(&mut Harness) -> T) -> T {
            HARNESS.with(|slot| f(slot.borrow_mut().as_mut().unwrap()))
        }

        let period_ns = 16_666_667u64;
        let clock = BrowserClock::new(1_000_000_000, period_ns);
        let owner = super::fixture::OwnerFixture::with_clock([1200, 800], clock.clone());
        let (owner_tx, _owner_rx) = owner_channel(Arc::new(TestWaker));
        let app = crate::capy_app::CapyCtkApp::new(
            Arc::new(AtomicBool::new(false)),
            owner_tx,
            Arc::new(CapyChrome::default()),
        );

        let turn_scheduler = FrameScheduler::new(Arc::new(|| {}));
        let (model_id, model_waker) = turn_scheduler.register(MODEL_STAGE);
        let (content_id, content_waker) = turn_scheduler.register(CONTENT_STAGE);
        let (ui_id, ui_waker) = turn_scheduler.register(UI_STAGE);
        let (comp_id, comp_waker) = turn_scheduler.register(COMPOSITOR_STAGE);
        let (compile_id, compile_waker) = turn_scheduler.register(LoopStage(400));

        let wake_compile = compile_waker.clone();
        let pacer = WebCompileScheduler::new(Arc::new(move || wake_compile.wake()));

        HARNESS.with(|slot| {
            *slot.borrow_mut() = Some(Harness {
                owner,
                app,
                scheduler: pacer,
                in_flight: Vec::new(),
                pending_snapshots: VecDeque::new(),
                ui_preset: DefaultBrushPreset::GPen as u32,
                pending_scene: None,
                published_chrome: None,
                shown_chrome: 0,
                observed_chrome_rev: 0,
                presented_serial: None,
                present_blocked_serial: 0,
                skip_present_serial: None,
                defer_compositor_serial: None,
                recipes_per_startup: 3,
                next_recipe: 0,
                log: Vec::new(),
                model_waker: Some(model_waker.clone()),
                content_waker: Some(content_waker.clone()),
                ui_waker: Some(ui_waker.clone()),
                comp_waker: Some(comp_waker.clone()),
            });
        });
        let _clear = ClearHarness;

        fn drain_owner_snapshots(h: &mut Harness) {
            let snapshots: Vec<_> = h
                .owner
                .ui_messages()
                .into_iter()
                .filter_map(|msg| match msg {
                    UiMsg::Snapshot(snap) => Some(snap),
                    _ => None,
                })
                .collect();
            if !snapshots.is_empty() {
                h.pending_snapshots.extend(snapshots);
                if let Some(waker) = &h.ui_waker { waker.wake(); }
            }
        }

        struct ModelStage;
        impl LoopBody for ModelStage {
            fn handle(&mut self) -> Handled {
                with_harness(|h| {
                    h.owner.deliver();
                    drain_owner_snapshots(h);
                });
                Handled::Changed
            }
            fn render(&mut self) -> Option<u64> {
                with_harness(|h| {
                    let wake = h.owner.render_now();
                    drain_owner_snapshots(h);
                    if let Some(waker) = &h.content_waker { waker.wake(); }
                    wake
                })
            }
        }

        struct ContentStage(Arc<BrowserClock>);
        impl LoopBody for ContentStage {
            fn handle(&mut self) -> Handled { Handled::Changed }
            fn render(&mut self) -> Option<u64> {
                let frame = self.0.host_frame();
                with_harness(|h| {
                    let now = web_time::Instant::now();
                    if let Some(frame) = frame {
                        for job in h.scheduler.set_hidden(!frame.visible, now) {
                            h.log.push(Event::CompileStart { serial: frame.serial, recipe: job.recipe });
                            h.in_flight.push(job);
                        }
                    }
                    h.owner.worker.handle_commands();
                    let _ = h.owner.worker.take_frames();
                    for _ in h.owner.worker.take_startup_generations() {
                        for _ in 0..h.recipes_per_startup {
                            let recipe = h.next_recipe;
                            h.next_recipe += 1;
                            h.scheduler.declare_required(recipe, now);
                        }
                    }
                    if frame.is_some_and(|f| h.skip_present_serial == Some(f.serial)) {
                        return RUN_AGAIN;
                    }
                    if let Some((rev, _)) = h.published_chrome {
                        h.observed_chrome_rev = rev;
                    }
                    let spent = frame.is_some_and(|f| !f.active || h.presented_serial == Some(f.serial));
                    if let Some((rev, preset)) = h.published_chrome
                        && rev != h.shown_chrome
                    {
                        if spent {
                            if let Some(f) = frame.filter(|f| f.active) {
                                h.present_blocked_serial = f.serial;
                            }
                            return RUN_AGAIN;
                        }
                        let serial = frame.map_or(0, |f| f.serial);
                        h.shown_chrome = rev;
                        h.presented_serial = frame.map(|f| f.serial);
                        if h.present_blocked_serial == serial {
                            h.present_blocked_serial = 0;
                        }
                        h.scheduler.note_present(now);
                        h.log.push(Event::Present { serial, preset });
                    }
                    None
                })
            }
        }

        struct UiStage(Arc<BrowserClock>);
        impl LoopBody for UiStage {
            fn handle(&mut self) -> Handled {
                let now_ns = self.0.now_ns();
                let dirty = with_harness(|h| {
                    let mut dirty = false;
                    while let Some(snap) = h.pending_snapshots.pop_front() {
                        h.ui_preset = snap.brush.brush.preset;
                        let out = h.app.notify(AppEvent::Snapshot { snapshot: snap, now_ns });
                        dirty |= out.dirty.rebuild || out.repaint;
                    }
                    dirty
                });
                if dirty { Handled::Changed } else { Handled::Idle }
            }
            fn render(&mut self) -> Option<u64> {
                let now_ns = self.0.now_ns();
                with_harness(|h| {
                    let _ = h.app.build_scene([1200., 800.], 1., now_ns);
                    h.pending_scene = Some(h.ui_preset);
                    if let Some(waker) = &h.comp_waker { waker.wake(); }
                });
                None
            }
        }

        struct CompositorStage(Arc<BrowserClock>);
        impl LoopBody for CompositorStage {
            fn handle(&mut self) -> Handled { Handled::Changed }
            fn render(&mut self) -> Option<u64> {
                let frame = self.0.host_frame();
                with_harness(|h| {
                    if frame.is_some_and(|f| h.defer_compositor_serial == Some(f.serial)) {
                        return RUN_AGAIN;
                    }
                    let preset = h.pending_scene.take()?;
                    let rev = h.published_chrome.as_ref().map_or(1, |(r, _)| r + 1);
                    h.published_chrome = Some((rev, preset));
                    if let Some(waker) = &h.content_waker { waker.wake(); }
                    None
                })
            }
        }

        struct CompileStage(Arc<BrowserClock>);
        impl LoopBody for CompileStage {
            fn handle(&mut self) -> Handled { Handled::Changed }
            fn render(&mut self) -> Option<u64> {
                let frame = self.0.host_frame()?;
                let now_ns = self.0.now_ns();
                with_harness(|h| {
                    let now = web_time::Instant::now();
                    if !frame.visible {
                        for job in h.scheduler.set_hidden(true, now) {
                            h.log.push(Event::CompileStart { serial: frame.serial, recipe: job.recipe });
                            h.in_flight.push(job);
                        }
                        return None;
                    }
                    let _ = h.scheduler.set_hidden(false, now);
                    if !frame.active { return None; }
                    let unseen_chrome = h
                        .published_chrome
                        .is_some_and(|(rev, _)| rev != h.observed_chrome_rev);
                    let present_pending = h.present_blocked_serial == frame.serial || unseen_chrome;
                    let (started, wake) = h.scheduler.step_frame(frame.serial, now, now_ns, present_pending);
                    if let Some(job) = started {
                        h.log.push(Event::CompileStart { serial: frame.serial, recipe: job.recipe });
                        h.in_flight.push(job);
                    }
                    match wake {
                        CompileFrameWake::NextFrame => RUN_AGAIN,
                        CompileFrameWake::At(deadline_ns) => Some(deadline_ns),
                        CompileFrameWake::Idle => None,
                    }
                })
            }
        }

        turn_scheduler.start(model_id, Box::new(|| Some(Box::new(ModelStage))));
        let c = clock.clone();
        turn_scheduler.start(content_id, Box::new(move || Some(Box::new(ContentStage(c)))));
        let c = clock.clone();
        turn_scheduler.start(ui_id, Box::new(move || Some(Box::new(UiStage(c)))));
        let c = clock.clone();
        turn_scheduler.start(comp_id, Box::new(move || Some(Box::new(CompositorStage(c)))));
        let c = clock.clone();
        turn_scheduler.start(compile_id, Box::new(move || Some(Box::new(CompileStage(c)))));

        let mut now_ns = 1_000_000_000u64;
        let mut run_frame = |visible: bool| -> Option<u64> {
            now_ns += period_ns;
            clock.begin(now_ns, period_ns, visible);
            let next = turn_scheduler.frame(now_ns);
            clock.end();
            next
        };

        let mut launch_frames = 0usize;
        let mut launch_completed = 0usize;
        while launch_completed < 3 {
            let wake = run_frame(true);
            launch_frames += 1;
            assert!(launch_frames <= 10, "launch must complete all 3 recipes via quiet turns");
            let running = with_harness(|h| h.in_flight.len());
            assert!(running <= 1, "launch quiet turns must keep at most one compile in flight");
            if running == 1 {
                assert_eq!(wake, None, "pacer stays idle while quiet launch compile is in flight");
                assert_eq!(run_frame(true), None);
                assert_eq!(with_harness(|h| h.in_flight.len()), 1);
                with_harness(|h| {
                    let job = h.in_flight.remove(0);
                    assert!(h.scheduler.finish(job, web_time::Instant::now()).is_empty());
                });
                launch_completed += 1;
            } else {
                assert_eq!(wake, RUN_AGAIN, "launch compile queue keeps requesting frames while idle");
            }
        }
        with_harness(|h| {
            assert_eq!(h.scheduler.pending_required(), 0);
            h.owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            h.owner.worker.show_drawing();
            h.recipes_per_startup = 4;
            if let Some(waker) = &h.model_waker { waker.wake(); }
        });
        let _ = run_frame(true);

        let hog_preset = DefaultBrushPreset::HogFlat as u32;
        with_harness(|h| {
            h.log.clear();
            h.owner.dispatch(UiAction::SelectBrush { id: hog_preset });
            if let Some(waker) = &h.model_waker { waker.wake(); }
        });
        assert_eq!(run_frame(true), None);
        let select_serial = clock.host_frame().unwrap().serial;
        with_harness(|h| {
            let present_pos = h
                .log
                .iter()
                .position(|event| *event == Event::Present { serial: select_serial, preset: hog_preset })
                .unwrap_or_else(|| panic!("selection frame not presented on frame {select_serial}: {:?}", h.log));
            let first_compile_pos = h
                .log
                .iter()
                .position(|event| matches!(event, Event::CompileStart { .. }))
                .unwrap_or_else(|| panic!("first compile did not start after selection handoff: {:?}", h.log));
            assert!(
                present_pos < first_compile_pos,
                "first compile must start strictly after selection surface handoff: {:?}",
                h.log
            );
            let compiles_on_frame = h
                .log
                .iter()
                .filter(|event| matches!(event, Event::CompileStart { serial, .. } if *serial == select_serial))
                .count();
            assert_eq!(compiles_on_frame, 1, "at most one compile start per frame: {:?}", h.log);
        });

        for expected_step in 1..4usize {
            with_harness(|h| {
                let running = h.in_flight.remove(0);
                let before_len = h.log.len();
                assert!(h.scheduler.finish(running, web_time::Instant::now()).is_empty());
                assert_eq!(h.log.len(), before_len);
            });
            let first_idle_wake = run_frame(true);
            let first_idle_serial = clock.host_frame().unwrap().serial;
            with_harness(|h| {
                let started = h
                    .log
                    .iter()
                    .filter(|event| matches!(event, Event::CompileStart { serial: s, .. } if *s == first_idle_serial))
                    .count();
                assert_eq!(started, 0, "step {expected_step} unpresented turn 1 must admit nothing");
            });
            assert_eq!(first_idle_wake, RUN_AGAIN);
            let next_wake = run_frame(true);
            let serial = clock.host_frame().unwrap().serial;
            with_harness(|h| {
                let started = h
                    .log
                    .iter()
                    .filter(|event| matches!(event, Event::CompileStart { serial: s, .. } if *s == serial))
                    .count();
                assert_eq!(started, 1, "step {expected_step} quiet turn 2 makes progress without damage");
            });
            assert_eq!(next_wake, None);
        }

        let pencil_preset = DefaultBrushPreset::Pencil as u32;
        let next_serial = clock.host_frame().unwrap().serial + 1;
        with_harness(|h| {
            let now = web_time::Instant::now();
            for job in std::mem::take(&mut h.in_flight) {
                assert!(h.scheduler.finish(job, now).is_empty());
            }
            h.owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            h.log.clear();
            h.recipes_per_startup = 1;
            h.skip_present_serial = Some(next_serial);
            h.owner.dispatch(UiAction::SelectBrush { id: pencil_preset });
            if let Some(waker) = &h.model_waker { waker.wake(); }
        });
        assert_eq!(run_frame(true), RUN_AGAIN);
        with_harness(|h| {
            assert!(
                h.log.is_empty(),
                "unpresented upload turn with newly published chrome must admit nothing: {:?}",
                h.log
            );
            h.skip_present_serial = None;
        });
        let _ = run_frame(true);
        let present_serial = clock.host_frame().unwrap().serial;
        with_harness(|h| {
            let present_pos = h
                .log
                .iter()
                .position(|event| *event == Event::Present { serial: present_serial, preset: pencil_preset })
                .unwrap_or_else(|| panic!("selection did not present on frame {present_serial}: {:?}", h.log));
            let compile_pos = h
                .log
                .iter()
                .position(|event| matches!(event, Event::CompileStart { serial, .. } if *serial == present_serial))
                .unwrap_or_else(|| panic!("first compile did not start after real present: {:?}", h.log));
            assert!(present_pos < compile_pos, "{:?}", h.log);
        });

        let paintbrush_preset = DefaultBrushPreset::Paintbrush as u32;
        let defer_serial = clock.host_frame().unwrap().serial + 1;
        with_harness(|h| {
            let now = web_time::Instant::now();
            for job in std::mem::take(&mut h.in_flight) {
                assert!(h.scheduler.finish(job, now).is_empty());
            }
            h.owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            h.log.clear();
            h.recipes_per_startup = 1;
            h.defer_compositor_serial = Some(defer_serial);
            h.owner.dispatch(UiAction::SelectBrush { id: paintbrush_preset });
            if let Some(waker) = &h.model_waker { waker.wake(); }
        });
        assert_eq!(run_frame(true), RUN_AGAIN);
        with_harness(|h| {
            assert!(
                h.log.is_empty(),
                "unpresented upload turn before chrome publishes must admit nothing: {:?}",
                h.log
            );
            h.defer_compositor_serial = None;
        });
        let _ = run_frame(true);
        let present_serial = clock.host_frame().unwrap().serial;
        with_harness(|h| {
            let present_pos = h
                .log
                .iter()
                .position(|event| *event == Event::Present { serial: present_serial, preset: paintbrush_preset })
                .unwrap_or_else(|| panic!("deferred-compositor selection did not present on frame {present_serial}: {:?}", h.log));
            let compile_pos = h
                .log
                .iter()
                .position(|event| matches!(event, Event::CompileStart { serial, .. } if *serial == present_serial))
                .unwrap_or_else(|| panic!("first compile did not follow deferred-compositor present: {:?}", h.log));
            assert!(present_pos < compile_pos, "{:?}", h.log);
        });

        let watercolor_preset = DefaultBrushPreset::WatercolorWash as u32;
        with_harness(|h| {
            let now = web_time::Instant::now();
            for job in std::mem::take(&mut h.in_flight) {
                assert!(h.scheduler.finish(job, now).is_empty());
            }
            h.owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            h.log.clear();
            h.recipes_per_startup = 4;
            h.owner.dispatch(UiAction::SelectBrush { id: watercolor_preset });
            h.owner.deliver();
            let _ = h.owner.ui_messages();
            let nav_ns = clock.now_ns() + period_ns;
            h.owner.app_mut().rt.deferred_ui_snapshot = true;
            h.owner.app_mut().rt.view_ui_deferred = true;
            h.owner.app_mut().rt.navigation_input_ns = nav_ns;
            h.owner.app_mut().rt.view_ui_ns = nav_ns;
            if let Some(waker) = &h.model_waker { waker.wake(); }
        });
        let _ = run_frame(true);
        let deferred_serial = clock.host_frame().unwrap().serial;
        with_harness(|h| {
            let present_pos = h
                .log
                .iter()
                .position(|event| *event == Event::Present { serial: deferred_serial, preset: watercolor_preset })
                .unwrap_or_else(|| panic!("deferred snapshot was not flushed before startup compile: {:?}", h.log));
            let first_compile_pos = h
                .log
                .iter()
                .position(|event| matches!(event, Event::CompileStart { .. }))
                .unwrap_or_else(|| panic!("compile did not start after flushed deferred snapshot: {:?}", h.log));
            assert!(present_pos < first_compile_pos, "{:?}", h.log);
        });

        with_harness(|h| {
            if let Some(waker) = &h.content_waker { waker.wake(); }
        });
        let _ = run_frame(false);
        with_harness(|h| {
            assert_eq!(h.in_flight.len(), 4, "hidden tab must admit remaining compiles unpaced: {:?}", h.log);
            let now = web_time::Instant::now();
            for job in std::mem::take(&mut h.in_flight) {
                assert!(h.scheduler.finish(job, now).is_empty());
            }
            h.owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            h.log.clear();
            h.recipes_per_startup = 2;
            h.published_chrome = Some((h.shown_chrome + 1, DefaultBrushPreset::GPen as u32));
            h.owner.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Monoline as u32 });
            if let Some(waker) = &h.model_waker { waker.wake(); }
        });
        let monoline_preset = DefaultBrushPreset::Monoline as u32;
        assert_eq!(run_frame(true), RUN_AGAIN);
        with_harness(|h| {
            assert!(
                !h.log.iter().any(|event| matches!(event, Event::CompileStart { .. })),
                "spent present slot with unshown selection chrome must defer compile to next frame: {:?}",
                h.log
            );
        });
        let _ = run_frame(true);
        let next_serial = clock.host_frame().unwrap().serial;
        with_harness(|h| {
            let present_pos = h
                .log
                .iter()
                .position(|event| *event == Event::Present { serial: next_serial, preset: monoline_preset })
                .unwrap_or_else(|| panic!("deferred selection chrome did not present on frame {next_serial}: {:?}", h.log));
            let compile_pos = h
                .log
                .iter()
                .position(|event| matches!(event, Event::CompileStart { serial, .. } if *serial == next_serial))
                .unwrap_or_else(|| panic!("compile did not start after deferred selection present: {:?}", h.log));
            assert!(present_pos < compile_pos);
        });
    }

    #[test]
    fn queued_proof_actions_across_drawing_tab_switch_do_not_mutate_incoming_drawing() {
        use ctk::{MouseButton, PointerEvent, PointerPhase};
        use layer_core::color::{SampleDepth, hdr::SdrRendition};
        use layer_ui::parameter_pad::ParameterDialGeometry;
        use layer_ui::{CustomizationAction, NewDrawingAction, Panel, ProofMode};
        use layer_ui_app::{AppOutputOp, SessionCommand, WorkspaceHost};

        let viewport = [1200.0, 800.0];
        let mut owner = super::fixture::OwnerFixture::with_storage_detached([1200, 800], None);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.report_launch_presented();
        owner.settle(64);

        let create_float_tab = |owner: &mut super::fixture::OwnerFixture, expected_tabs: usize| {
            owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::NewDocument });
            owner.turn();
            let id = owner.session().new_drawing_view().unwrap().id;
            owner.dispatch(UiAction::NewDrawing { id, action: NewDrawingAction::Depth { depth: SampleDepth::F16 } });
            owner.dispatch(UiAction::NewDrawing { id, action: NewDrawingAction::Create });
            assert!(settle_until(owner, |owner| owner.runtime().drawing_tabs.order().len() >= expected_tabs
                && owner.session().engine().document().composition().color.depth == SampleDepth::F16));
        };

        create_float_tab(&mut owner, 1);
        let tab_a = owner.runtime().drawing_tabs.selected().to_string();
        owner.dispatch(UiAction::Customize {
            action: CustomizationAction::SetPanelVisible { panel: Panel::Proof, visible: true },
        });
        owner.turn();
        let group = owner.session().state().workspace.layout.panel_group(Panel::Proof).unwrap();
        owner.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Proof });
        owner.send(OwnerMsg::DispatchProofAsync {
            action: ProofAction::Mode { mode: ProofMode::Sdr, document_epoch: Some(owner.session().state().document_file.epoch) },
            seq: 1,
            accepted_ns: owner.clock.now_ns(),
        });
        owner.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::New { group: false, clipped: false },
        });
        owner.settle(32);

        create_float_tab(&mut owner, 2);
        let tab_b = owner.runtime().drawing_tabs.selected().to_string();
        assert_ne!(tab_a, tab_b);
        let tab_b_epoch = owner.session().state().document_file.epoch;
        owner.send(OwnerMsg::DispatchProofAsync {
            action: ProofAction::Mode { mode: ProofMode::Sdr, document_epoch: Some(tab_b_epoch) },
            seq: 2,
            accepted_ns: owner.clock.now_ns(),
        });
        owner.settle(32);
        let tab_b_sdr = SdrRendition { exposure: 0.6, highlight_color: 0.35, ..Default::default() };
        owner.send(OwnerMsg::DispatchProofAsync {
            action: ProofAction::Rendition { phase: ContactPhase::Down, recipe: tab_b_sdr, document_epoch: Some(tab_b_epoch) },
            seq: 3,
            accepted_ns: owner.clock.now_ns(),
        });
        owner.send(OwnerMsg::DispatchProofAsync {
            action: ProofAction::Rendition { phase: ContactPhase::Up, recipe: tab_b_sdr, document_epoch: Some(tab_b_epoch) },
            seq: 4,
            accepted_ns: owner.clock.now_ns(),
        });
        owner.settle(32);
        let tab_b_saved_sdr = owner.session().engine().document().output().sdr;
        let tab_b_checkpoint = owner.session().engine().checkpoint();

        owner.send(OwnerMsg::SelectDrawingTab(tab_a.clone()));
        owner.settle(32);
        owner.report_launch_presented();
        owner.settle(32);
        assert_eq!(owner.runtime().drawing_tabs.selected().to_string(), tab_a);

        let snap_a = Arc::new(owner.runtime().snapshot.clone());
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        host.set_proof_texture_ready();
        let mut now = 10_000_000u64;
        host.update_snapshot(snap_a, now);
        let _ = host.build_scene(viewport, 1.0, Some(true), now);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let dial_rect = host.target_rect(layer_ui_app::TargetQuery::ProofDial).expect("ProofDial target");
        let geom = ParameterDialGeometry::new(dial_rect.width).unwrap();
        let arc_start = geom.arcs[0].point(0.5);
        let arc_end = geom.arcs[0].point(0.15);
        let dial_start = [dial_rect.x + arc_start[0], dial_rect.y + arc_start[1]];
        let dial_end = [dial_rect.x + arc_end[0], dial_rect.y + arc_end[1]];
        let reset_center = [
            dial_rect.x + geom.reset[0] + geom.reset[2] * 0.5,
            dial_rect.y + geom.reset[1] + geom.reset[3] * 0.5,
        ];

        let collect_proof = |out: layer_ui_app::UiEventOutcome| -> Vec<ProofAction> {
            out.ops.into_iter().filter_map(|op| match op {
                AppOutputOp::Action(SessionCommand::Proof(action)) => Some(action),
                _ => None,
            }).collect()
        };
        let send_mouse = |host: &mut WorkspaceHost, now: &mut u64, phase: PointerPhase, pos: [f32; 2], scene_seq: u64| {
            *now += 16_000_000;
            let ev = PointerEvent::mouse(MouseButton::Primary, phase, pos, viewport, *now).with_device_ns(*now);
            host.dispatch_pointer_for_scene(ev, scene_seq, None)
        };

        let mut queued_from_a = Vec::new();
        queued_from_a.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Down, dial_start, 1)));
        queued_from_a.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Move, dial_end, 1)));
        queued_from_a.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Up, dial_end, 1)));
        queued_from_a.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Down, reset_center, 1)));
        queued_from_a.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Up, reset_center, 1)));
        assert!(queued_from_a.len() >= 4, "queued_from_a: {queued_from_a:?}");

        owner.send(OwnerMsg::SelectDrawingTab(tab_b.clone()));
        let mut seq = 100u64;
        for action in queued_from_a {
            seq += 1;
            owner.send(OwnerMsg::DispatchProofAsync { action, seq, accepted_ns: owner.clock.now_ns() });
        }
        owner.settle(32);
        owner.report_launch_presented();
        owner.settle(32);

        assert_eq!(owner.runtime().drawing_tabs.selected().to_string(), tab_b);
        assert_eq!(owner.session().proof_panel_mode(), ProofMode::Sdr);
        assert_eq!(owner.session().engine().document().output().sdr, tab_b_saved_sdr);
        assert_eq!(owner.session().engine().checkpoint(), tab_b_checkpoint);

        let snap_b = Arc::new(owner.runtime().snapshot.clone());
        now += 16_000_000;
        host.update_snapshot(snap_b, now);
        let _ = host.build_scene(viewport, 1.0, Some(true), now);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        let mut live_from_b = Vec::new();
        live_from_b.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Down, dial_start, 2)));
        live_from_b.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Move, dial_end, 2)));
        live_from_b.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Up, dial_end, 2)));
        assert!(live_from_b.len() >= 3);
        for action in live_from_b {
            seq += 1;
            owner.send(OwnerMsg::DispatchProofAsync { action, seq, accepted_ns: owner.clock.now_ns() });
        }
        owner.settle(32);
        assert_ne!(owner.session().engine().document().output().sdr, tab_b_saved_sdr);
        assert_ne!(owner.session().engine().checkpoint(), tab_b_checkpoint);

        let coalesced = coalesce(vec![
            OwnerMsg::DispatchProofAsync {
                action: ProofAction::Dial { phase: ContactPhase::Move, size: 200.0, origin: [10.0, 10.0], point: [20.0, 10.0], document_epoch: Some(1) },
                seq: 1,
                accepted_ns: 1,
            },
            OwnerMsg::DispatchProofAsync {
                action: ProofAction::Dial { phase: ContactPhase::Move, size: 200.0, origin: [10.0, 10.0], point: [30.0, 10.0], document_epoch: Some(2) },
                seq: 2,
                accepted_ns: 2,
            },
        ]);
        assert_eq!(coalesced.len(), 2);
    }

    #[test]
    fn router_owner_session_switch_journey_preserves_canvas_and_navigates_to_preferences() {
        use crate::capy_app::{CapyActionSink, CapyChrome, CapyContentSink, CapyCtkApp};
        use ctk_runtime::router::{dispatch_content_action, ContentEventSink, InputRouter, InputTimestamp, RouterInput, TouchInput};
        use ctk_runtime::state::{ShellLayout, ShellUiSender, SurfaceConfigure};
        use layer_ui_app::TargetQuery;

        struct RecordingA11y(Arc<Mutex<HashMap<accesskit::NodeId, accesskit::Node>>>);
        impl ctk_runtime::platform::AccessibilityPlatform for RecordingA11y {
            fn is_active(&self) -> bool { true }
            fn set_focused(&mut self, _: bool) {}
            fn set_root_bounds(&mut self, _: f64, _: f64) {}
            fn update_tree(&mut self, update: accesskit::TreeUpdate) {
                let mut map = self.0.lock().unwrap();
                for (id, node) in update.nodes { map.insert(id, node); }
            }
        }
        struct QuietShell;
        impl ctk_runtime::platform::LoopWaker for QuietShell { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        impl ctk_runtime::platform::ShellHandle for QuietShell { fn send(&self, _: ShellCmd) {} fn stop(&self) {} }

        let ms = 1_000_000u64;
        let mut owner = super::fixture::OwnerFixture::new([1440, 900]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        assert!(owner.worker.complete_launch_frame());
        owner.settle(64);
        assert!(!owner.runtime().snapshot.launch.visible, "launch cover must clear before journey starts");

        let pen_device = Arc::new(content_input::InputDevice {
            id: 7,
            class: content_input::DeviceClass::Pen,
            identity: content_input::DeviceIdentity {
                vendor: Some(1), product: Some(2), name: "Pen".into(), serial: 0, hardware_id: 0, os_key: None,
            },
            axes: content_input::Axes::PRESSURE,
            features: content_input::DeviceFeatures::HOVER,
            buttons: 1,
            tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
        });
        let info = crate::capy_app::headless_pen_device_info(&pen_device);
        let mut norm = content_input::ContactNormalizer::new();
        for (phase, p, t) in [(PenPhase::Down, 0.5, 10 * ms), (PenPhase::Up, 0.0, 20 * ms)] {
            let sample = content_input::Sample { position: [700.0, 450.0], pressure: p, tilt: [0.0; 2], twist: 0.0, distance: 0.0, time_ns: t, phase, estimate: None };
            let meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::PRIMARY, t);
            for batch in norm.normalize_real(meta, &[sample]) {
                owner.send(OwnerMsg::Contact { batch, info: info.clone() });
            }
        }
        owner.settle(32);
        assert!(owner.session().state().settings.pen_seen, "precondition: prior pen use must be saved on the session");

        owner.dispatch(UiAction::SystemMotionChanged { reduced: true });
        owner.dispatch(UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::IgnoreFingersOnControls,
                value: layer_ui::PreferenceValue::Bool(true),
            },
        });
        owner.dispatch(UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::FingerDrawing,
                value: layer_ui::PreferenceValue::Choice(2),
            },
        });
        owner.settle(64);

        let shared = Arc::new(ctk_runtime::state::SharedState::<layer_ui::UiSnapshot>::with_clock(owner.clock.clone()));
        shared.shell.layout.store(Arc::new(ShellLayout {
            geometry_epoch: 1,
            size: SurfaceSize::Logical([1440, 900]),
            scale: 1.0,
            configured: true,
            ..Default::default()
        }));
        let a11y_nodes = Arc::new(Mutex::new(HashMap::new()));
        let a11y_clone = Arc::clone(&a11y_nodes);
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (comp_tx, comp_rx) = mpsc::channel();
        let _ui = ctk_runtime::ui::start_ui_loop(
            ui_slot,
            CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner.sender(), Arc::new(CapyChrome::default())),
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(comp_tx, Arc::new(QuietShell)),
            Box::new(move |_, _, _| Box::new(RecordingA11y(Arc::clone(&a11y_clone)))),
            Arc::new(CapyActionSink::new(owner.sender())),
            Arc::new(QuietShell),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();
        let mut router = InputRouter::new(
            shared.runtime_core(),
            CompSender::new(mpsc::channel().0, Arc::new(QuietShell)),
            ShellUiSender::from_ui_tx(ui_tx.clone()),
        );
        let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(
            owner.sender(),
            Arc::new(crate::capy_app::wayland_pen_device_info),
        ));

        let mut last_seq = 0u64;
        let mut settle = |owner: &mut super::fixture::OwnerFixture| {
            for _ in 0..4 {
                owner.turn();
                for message in owner.ui.try_iter() { let _ = ui_tx.send(message); }
                let (tx, rx) = mpsc::channel();
                ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
                rx.recv_timeout(Duration::from_secs(5)).expect("ui sync");
                let frame = comp_rx.try_iter().filter_map(|m| match m { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).last();
                if let Some(frame) = frame {
                    last_seq = frame.scene_seq;
                    shared.ui.present_frame(&frame);
                    let _ = ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq });
                }
            }
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(5)).expect("post-present sync");
            assert_eq!(shared.ui.presentation().1, last_seq, "no presentation pin may leak at seq {last_seq}");
        };
        let query = |target| {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(target, tx), Delivery::Inline)).unwrap();
            rx.recv_timeout(Duration::from_secs(5)).expect("query")
        };
        let a11y_center = |pred: &dyn Fn(&accesskit::Node) -> bool, msg: &str| {
            let map = a11y_nodes.lock().unwrap();
            let b = map.values().find_map(|n| pred(n).then(|| n.bounds()).flatten()).expect(msg);
            [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32]
        };
        settle(&mut owner);
        assert!(shared.ui.palm().pen_seen && shared.ui.palm().policy.ignore_fingers_on_controls,
            "normal publication must publish saved pen_seen and switch to router");

        owner.clock.advance_ms(2_000);
        let mut send_contacts = |owner: &mut super::fixture::OwnerFixture, router: &mut InputRouter, contacts: &[(i32, ctk::PointerPhase, [f32; 2])]| {
            owner.clock.advance_ms(16);
            let t = owner.clock.now_ns();
            let batch = contacts.iter().map(|&(slot, phase, p)| TouchInput {
                slot, phase, position_logical: Some(p), press_grant: None, time: InputTimestamp::same(t),
            }).collect();
            router.handle(RouterInput::Touch { scale: 1.0, contacts: batch }, |action| dispatch_content_action(Some(&sink), action));
            settle(owner);
        };
        macro_rules! tap {
            ($slot:expr, $pt:expr) => {
                for phase in [ctk::PointerPhase::Down, ctk::PointerPhase::Up] {
                    send_contacts(&mut owner, &mut router, &[($slot, phase, $pt)]);
                }
            };
        }

        let blend_r = query(TargetQuery::LayerBlend).expect("layer blend button");
        let blend_pt = [blend_r.x + blend_r.width * 0.5, blend_r.y + blend_r.height * 0.5];
        tap!(1, blend_pt);
        assert!(!router.has_active_menu(), "Blend button must stay blocked while ignore_fingers_on_controls is on");

        let cam0 = owner.session().camera().clone();
        assert_eq!(owner.session().state().settings.finger_drawing, layer_ui::FingerDrawing::MoveCanvas);
        assert!(shared.ui.presented_hits().opaque_hit_at([600.0, 450.0], true).is_none(),
            "canvas center must not be covered by opaque UI: {:?}", shared.ui.presented_hits().opaque_hit_at([600.0, 450.0], true));
        for (phase, pos) in [
            (ctk::PointerPhase::Down, [600.0, 450.0]),
            (ctk::PointerPhase::Move, [740.0, 490.0]),
            (ctk::PointerPhase::Up, [740.0, 490.0]),
        ] {
            send_contacts(&mut owner, &mut router, &[(2, phase, pos)]);
        }
        let cam1 = owner.session().camera().clone();
        assert!((cam1.translation[0] - cam0.translation[0]).hypot(cam1.translation[1] - cam0.translation[1]) > 10.0,
            "routed one-finger canvas pan must move camera position: before={:?} after={:?} ro={} active_stroke={}",
            cam0.translation, cam1.translation, owner.session().workspace_read_only(), owner.session().engine().has_active_stroke());
        assert!((cam1.zoom - cam0.zoom).abs() < 1e-4,
            "routed one-finger pan must preserve camera scale: before={} after={}", cam0.zoom, cam1.zoom);

        for pair in [
            [(3, ctk::PointerPhase::Down, [560.0, 450.0]), (4, ctk::PointerPhase::Down, [760.0, 450.0])],
            [(3, ctk::PointerPhase::Move, [460.0, 450.0]), (4, ctk::PointerPhase::Move, [860.0, 450.0])],
            [(3, ctk::PointerPhase::Up, [460.0, 450.0]), (4, ctk::PointerPhase::Up, [860.0, 450.0])],
        ] {
            send_contacts(&mut owner, &mut router, &pair);
        }
        let cam2 = owner.session().camera().clone();
        assert!((cam2.zoom - cam1.zoom).abs() > 0.05,
            "routed two-finger canvas zoom must change camera scale: before={} after={}", cam1.zoom, cam2.zoom);

        let edit_r = query(TargetQuery::Menu(layer_ui::ApplicationMenu::Edit)).expect("Edit menu button");
        let edit_pt = [edit_r.x + edit_r.width * 0.5, edit_r.y + edit_r.height * 0.5];
        tap!(5, edit_pt);
        assert!(router.has_active_menu(), "finger tap on Edit button must open Edit menu while switch is on");

        let pref_pt = a11y_center(
            &|n| n.role() == accesskit::Role::MenuItem && n.label().is_some_and(|l| l.contains("Preferences") || l.contains("Settings")),
            "Preferences menu item in Edit menu",
        );
        tap!(6, pref_pt);
        assert!(!router.has_active_menu(), "tapping Preferences must close Edit menu");
        assert!(owner.session().state().settings_open, "tapping Preferences in Edit menu must open Preferences");
        assert!(shared.ui.presented_hits().regions.preferences_open(), "presented hit scene must publish preferences_open");

        let touch_tab = a11y_center(&|n| n.label().is_some_and(|l| l.eq_ignore_ascii_case("Touch")), "Touch tab in Preferences");
        tap!(7, touch_tab);

        let hand_pt = a11y_center(
            &|n| n.role() == accesskit::Role::ComboBox && n.label().is_some_and(|l| l.contains("Drawing hand")),
            "Drawing hand picker in Preferences",
        );
        tap!(8, hand_pt);
        assert!(router.has_active_menu(), "Drawing hand picker must open by finger inside Preferences");
        let left_r = shared.ui.presented_hits().regions.menu().expect("presented Drawing hand menu").panes[0].rows[1].1;
        tap!(9, [left_r.x + left_r.width * 0.5, left_r.y + left_r.height * 0.5]);
        assert_eq!(owner.session().state().settings.drawing_hand, layer_ui::DrawingHand::Left,
            "finger selection inside Preferences must update Drawing hand to Left");

        let switch_pt = a11y_center(&|n| n.label().is_some_and(|l| l.contains("Ignore fingers")), "Ignore fingers switch in Preferences");
        tap!(10, switch_pt);
        assert!(!owner.session().state().settings.ignore_fingers_on_controls,
            "finger toggle inside Preferences must switch ignore_fingers_on_controls off");

        let close_pt = a11y_center(&|n| n.role() == accesskit::Role::Button && n.label() == Some("Close"), "Preferences Close button");
        tap!(11, close_pt);
        assert!(!owner.session().state().settings_open, "Close button must dismiss Preferences");

        tap!(12, blend_pt);
        assert!(router.has_active_menu(), "after turning ignore_fingers_on_controls off, the exact same Blend tap must open its menu");
    }

    #[test]
    fn cancelled_finger_point_preserves_open_polygon_and_vector_path_draft_through_owner() {
        use ctk_runtime::router::{ContactRoute, InputTimestamp};
        use layer_ui::{
            CommandId, FigurePaint, FigureShape, FingerDrawing, LayerAction, LayerCanvasTool,
            PreferenceAction, PreferenceId, PreferenceValue, SelectionTool, UiAction,
        };

        for vector in [false, true] {
            let mut owner = super::fixture::OwnerFixture::launch([1200, 800], None, Default::default());
            owner.turn();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            owner.worker.show_drawing();
            owner.settle(64);
            assert!(owner.worker.complete_launch_frame());
            owner.settle(64);
            assert!(!owner.runtime().snapshot.launch.visible);

            let mut seq = 0u64;
            let mut dispatch = |owner: &mut super::fixture::OwnerFixture, action: UiAction| {
                seq += 1;
                owner.send(OwnerMsg::DispatchAsync { action, seq, accepted_ns: owner.clock.now_ns() });
                owner.turn();
            };
            dispatch(&mut owner, UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::FingerDrawing,
                    value: PreferenceValue::Choice(FingerDrawing::ALL.iter().position(|m| *m == FingerDrawing::On).unwrap() as u32),
                },
            });
            if vector {
                dispatch(&mut owner, UiAction::Invoke { command: CommandId::NewVectorLayer });
                dispatch(&mut owner, UiAction::Layer {
                    action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } },
                });
                owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            } else {
                dispatch(&mut owner, UiAction::Layer {
                    action: LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Polygon } },
                });
            }
            owner.settle(64);
            let touch = |owner: &mut super::fixture::OwnerFixture, id: u64, phase: ContactPhase, pos: [f32; 2]| {
                owner.clock.advance_ms(20);
                let ns = owner.clock.now_ns();
                owner.send(OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                    id,
                    phase,
                    position_physical: pos,
                    time: InputTimestamp { event_ns: ns, receipt_ns: ns },
                    route: ContactRoute::Direct,
                    cancel_reason: layer_ui::TouchCancelReason::Rollback,
                    navigation_only: false,
                }]));
                owner.turn();
            };
            let pts = [[400.0, 300.0], [560.0, 300.0], [560.0, 460.0]];
            for (i, pos) in pts.into_iter().enumerate() {
                touch(&mut owner, 10 + i as u64, ContactPhase::Down, pos);
                touch(&mut owner, 10 + i as u64, ContactPhase::Up, pos);
            }
            let draft_cmd = if vector { CommandId::FinishPath } else { CommandId::CompleteSelection };
            assert!(owner.session().command(draft_cmd).enabled, "precondition: 3-point draft must be open (vector={vector})");
            let checkpoint = owner.session().engine().checkpoint();
            assert!(owner.session().engine().document().working.selection.is_none());

            touch(&mut owner, 20, ContactPhase::Down, [400.0, 460.0]);
            touch(&mut owner, 20, ContactPhase::Cancel, [400.0, 460.0]);
            assert!(owner.session().command(draft_cmd).enabled,
                "cancelling sole finger point through owner must preserve open draft (vector={vector})");

            touch(&mut owner, 25, ContactPhase::Down, [400.0, 460.0]);
            touch(&mut owner, 26, ContactPhase::Down, [640.0, 460.0]);
            touch(&mut owner, 25, ContactPhase::Cancel, [400.0, 460.0]);
            touch(&mut owner, 26, ContactPhase::Up, [640.0, 460.0]);
            assert!(owner.session().command(draft_cmd).enabled,
                "withdrawing finger point via second contact through owner must preserve open draft (vector={vector})");

            touch(&mut owner, 30, ContactPhase::Down, pts[0]);
            touch(&mut owner, 30, ContactPhase::Up, pts[0]);
            if vector {
                assert_ne!(owner.session().engine().checkpoint(), checkpoint,
                    "cancelling sole finger point through owner must preserve open vector path draft so closing on point 0 commits");
            } else {
                assert!(owner.session().engine().document().working.selection.is_some(),
                    "cancelling sole finger point through owner must preserve open polygon draft so closing on point 0 selects");
            }
        }
    }

    #[test]
    fn finger_off_mode_vector_anchor_and_move_cancel_restores_through_owner() {
        use ctk_runtime::router::{ContactRoute, InputTimestamp};
        use layer_ui::{
            CommandId, FigurePaint, FigureShape, FingerDrawing, LayerAction, LayerCanvasTool,
            PreferenceAction, PreferenceId, PreferenceValue, UiAction,
        };

        let mut owner = super::fixture::OwnerFixture::launch([1200, 800], None, Default::default());
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        assert!(owner.worker.complete_launch_frame());
        owner.settle(64);

        let mut seq = 0u64;
        let mut dispatch = |owner: &mut super::fixture::OwnerFixture, action: UiAction| {
            seq += 1;
            owner.send(OwnerMsg::DispatchAsync { action, seq, accepted_ns: owner.clock.now_ns() });
            owner.turn();
        };
        let touch = |owner: &mut super::fixture::OwnerFixture, id: u64, phase: ContactPhase, pos: [f32; 2]| {
            owner.clock.advance_ms(60);
            let ns = owner.clock.now_ns();
            owner.send(OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                id,
                phase,
                position_physical: pos,
                time: InputTimestamp { event_ns: ns, receipt_ns: ns },
                route: ContactRoute::Direct,
                cancel_reason: layer_ui::TouchCancelReason::Rollback,
                navigation_only: false,
            }]));
            owner.turn();
        };
        let pen_device = Arc::new(content_input::InputDevice {
            id: 7,
            class: content_input::DeviceClass::Pen,
            identity: content_input::DeviceIdentity {
                vendor: Some(1), product: Some(2), name: "Pen".into(), serial: 0, hardware_id: 0, os_key: None,
            },
            axes: content_input::Axes::PRESSURE,
            features: content_input::DeviceFeatures::HOVER,
            buttons: 1,
            tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
        });
        let pen_info = crate::capy_app::headless_pen_device_info(&pen_device);
        let mut norm = content_input::ContactNormalizer::new();
        let mut pen_tap = |owner: &mut super::fixture::OwnerFixture, pos: [f32; 2]| {
            for (phase, pressure) in [(PenPhase::Down, 0.5), (PenPhase::Up, 0.0)] {
                owner.clock.advance_ms(20);
                let t = owner.clock.now_ns();
                let sample = content_input::Sample { position: pos, pressure, tilt: [0.0; 2], twist: 0.0, distance: 0.0, time_ns: t, phase, estimate: None };
                let meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::PRIMARY, t);
                for batch in norm.normalize_real(meta, &[sample]) {
                    owner.send(OwnerMsg::Contact { batch, info: pen_info.clone() });
                }
                owner.turn();
            }
        };

        dispatch(&mut owner, UiAction::Invoke { command: CommandId::NewVectorLayer });
        dispatch(&mut owner, UiAction::Layer {
            action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } },
        });
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.settle(64);

        let a0 = [400.0, 300.0];
        let a1 = [560.0, 300.0];
        let a2 = [560.0, 460.0];
        for pos in [a0, a1, a2, a0] {
            pen_tap(&mut owner, pos);
        }
        let b0 = [700.0, 300.0];
        let b1 = [860.0, 300.0];
        let b2 = [860.0, 460.0];
        for pos in [b0, b1, b2, b0] {
            pen_tap(&mut owner, pos);
        }
        assert!(owner.session().state().settings.pen_seen);
        dispatch(&mut owner, UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::FingerDrawing,
                value: PreferenceValue::Choice(FingerDrawing::ALL.iter().position(|m| *m == FingerDrawing::Off).unwrap() as u32),
            },
        });
        owner.settle(32);
        let layer = owner.session().engine().document().working.occurrence.expect("vector layer active");
        let path_id = owner.session().engine().document().working.vector_items.as_ref().expect("path selected").items.iter().copied().next().unwrap();
        let anchor_kind = |owner: &super::fixture::OwnerFixture| {
            owner.session().engine().document().scene().vector_layer(layer).unwrap()
                .paths().find(|(_, p)| p.id == path_id).unwrap().1.geometry.subpaths()[0].anchor(0).kind
        };

        let doc_to_surface = |owner: &super::fixture::OwnerFixture, doc_pt: [f64; 2]| -> [f32; 2] {
            let p = layer_core::Affine(owner.session().state().camera.document_to_surface())
                .map(Point { x: doc_pt[0] as f32, y: doc_pt[1] as f32 });
            [p.x, p.y]
        };

        dispatch(&mut owner, UiAction::Invoke { command: CommandId::EditPoints });
        let anchor0_doc = owner.session().engine().document().scene().vector_layer(layer).unwrap()
            .paths().find(|(_, p)| p.id == path_id).unwrap().1.geometry.subpaths()[0].anchor(0).point();
        let b0_s = doc_to_surface(&owner, anchor0_doc);
        let kind_before = anchor_kind(&owner);
        let undo_before = owner.session().engine().undo_len();
        let checkpoint_before = owner.session().engine().checkpoint();

        touch(&mut owner, 1, ContactPhase::Down, b0_s);
        touch(&mut owner, 1, ContactPhase::Up, b0_s);
        touch(&mut owner, 2, ContactPhase::Down, b0_s);
        assert_ne!(anchor_kind(&owner), kind_before, "Off-mode EditPoints Down2 must show anchor kind switch feedback");
        assert_eq!(owner.session().engine().undo_len(), undo_before, "Off-mode EditPoints Down2 must not write history before Up");
        touch(&mut owner, 2, ContactPhase::Cancel, b0_s);
        assert_eq!(anchor_kind(&owner), kind_before, "Cancelling Off-mode EditPoints Down2 through owner must restore anchor kind");
        assert_eq!(owner.session().engine().undo_len(), undo_before);
        assert_eq!(owner.session().engine().checkpoint(), checkpoint_before);

        owner.clock.advance_ms(600);
        touch(&mut owner, 3, ContactPhase::Down, b0_s);
        touch(&mut owner, 3, ContactPhase::Up, b0_s);
        touch(&mut owner, 4, ContactPhase::Down, b0_s);
        touch(&mut owner, 4, ContactPhase::Up, b0_s);
        assert_ne!(anchor_kind(&owner), kind_before, "real Up must commit Off-mode EditPoints anchor switch");
        assert_eq!(owner.session().engine().undo_len(), undo_before + 1);

        dispatch(&mut owner, UiAction::Invoke { command: CommandId::Move });
        let (a_mid_doc, b_mid_doc) = {
            let obj = owner.session().engine().document().scene().vector_layer(layer).unwrap();
            let mid = |p: &layer_core::authored::vector::PathItem| {
                let p1 = p.geometry.subpaths()[0].anchor(1).point();
                let p2 = p.geometry.subpaths()[0].anchor(2).point();
                [p1[0] * 0.75 + p2[0] * 0.25, p1[1] * 0.75 + p2[1] * 0.25]
            };
            let other = obj.paths().find(|(_, p)| p.id != path_id).unwrap().1;
            let cur = obj.paths().find(|(_, p)| p.id == path_id).unwrap().1;
            (mid(other), mid(cur))
        };
        let a_mid = doc_to_surface(&owner, a_mid_doc);
        let b_mid = doc_to_surface(&owner, b_mid_doc);
        let selected_before = owner.session().engine().document().working.vector_items.clone();
        touch(&mut owner, 5, ContactPhase::Down, a_mid);
        assert_ne!(owner.session().engine().document().working.vector_items, selected_before,
            "Off-mode Move Down on other path must show selection feedback");
        touch(&mut owner, 5, ContactPhase::Cancel, a_mid);
        assert_eq!(owner.session().engine().document().working.vector_items, selected_before,
            "Off-mode Move Cancel through owner must restore previous selection");

        owner.clock.advance_ms(600);
        touch(&mut owner, 6, ContactPhase::Down, b_mid);
        touch(&mut owner, 6, ContactPhase::Up, b_mid);
        touch(&mut owner, 7, ContactPhase::Down, b_mid);
        assert_eq!(owner.session().state().layer_tools.tool, LayerCanvasTool::EditPoints,
            "Off-mode Move double-tap Down must show EditPoints feedback");
        touch(&mut owner, 7, ContactPhase::Cancel, b_mid);
        assert_eq!(owner.session().state().layer_tools.tool, LayerCanvasTool::Move,
            "Off-mode Move double-tap Cancel through owner must restore Move tool");

        owner.clock.advance_ms(600);
        touch(&mut owner, 8, ContactPhase::Down, b_mid);
        touch(&mut owner, 8, ContactPhase::Up, b_mid);
        touch(&mut owner, 9, ContactPhase::Down, b_mid);
        touch(&mut owner, 9, ContactPhase::Up, b_mid);
        assert_eq!(owner.session().state().layer_tools.tool, LayerCanvasTool::EditPoints,
            "Off-mode Move double-tap real Up must enter EditPoints");

        dispatch(&mut owner, UiAction::Invoke { command: CommandId::AddLayer });
        dispatch(&mut owner, UiAction::Invoke { command: CommandId::Pen });
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.settle(32);
        let paint_cp = owner.session().engine().checkpoint();
        let strokes_before = owner.session().engine().metrics().committed_strokes;
        touch(&mut owner, 10, ContactPhase::Down, [500.0, 400.0]);
        touch(&mut owner, 10, ContactPhase::Move, [620.0, 400.0]);
        touch(&mut owner, 10, ContactPhase::Up, [620.0, 400.0]);
        owner.settle(32);
        assert_eq!(owner.session().engine().metrics().committed_strokes, strokes_before);
        assert_eq!(owner.session().engine().checkpoint(), paint_cp);
    }

    #[test]
    fn pen_arrival_rolls_back_palm_pan_and_pinch_before_first_dab_through_router() {
        use ctk_runtime::router::{
            ContactInput, InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput,
        };
        use ctk_runtime::state::{CompMsg, CompSender, ShellLayout, ShellUiSender, SurfaceSize};
        use layer_ui::{FingerDrawing, PreferenceAction, PreferenceId, PreferenceValue, UiAction};

        struct QuietShell;
        impl ctk_runtime::platform::LoopWaker for QuietShell { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        impl ctk_runtime::platform::ShellHandle for QuietShell { fn send(&self, _: ShellCmd) {} fn stop(&self) {} }

        let ms = 1_000_000u64;
        let run_case = |mode: FingerDrawing, two_finger: bool, hover_only: bool, scale: f32| {
            let logical = [1200u32, 800u32];
            let mut owner = super::fixture::OwnerFixture::launch(logical, None, Default::default());
            owner.turn();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            owner.worker.show_drawing();
            owner.settle(64);
            assert!(owner.worker.complete_launch_frame());
            owner.settle(64);
            if (scale - 1.0).abs() > 1e-3 {
                owner.send(OwnerMsg::CanvasGeometry {
                    layout: Arc::new(ShellLayout {
                        geometry_epoch: 2,
                        size: SurfaceSize::Logical(logical),
                        scale: scale.into(),
                        configured: true,
                        ..Default::default()
                    }),
                });
                owner.settle(32);
            }
            owner.dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::FingerDrawing,
                    value: PreferenceValue::Choice(FingerDrawing::ALL.iter().position(|m| *m == mode).unwrap() as u32),
                },
            });
            owner.dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::DrawingHand,
                    value: PreferenceValue::Choice(layer_ui::DrawingHand::ALL.iter().position(|h| *h == layer_ui::DrawingHand::Right).unwrap() as u32),
                },
            });
            owner.settle(32);

            let shared = Arc::new(ctk_runtime::state::SharedState::<layer_ui::UiSnapshot>::with_clock(owner.clock.clone()));
            shared.shell.layout.store(Arc::new(ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical(logical),
                scale: scale.into(),
                configured: true,
                ..Default::default()
            }));
            shared.ui.set_palm(ctk_runtime::state::PresentedPalm {
                policy: ctk::PalmPolicy { drawing_hand: ctk::DrawingHand::Right, ignore_fingers_on_controls: false },
                pen_seen: true,
            });
            let (ui_tx, _ui_rx) = mpsc::channel::<ctk_runtime::state::UiMsg<(), ()>>();
            let (comp_tx, _comp_rx) = mpsc::channel::<CompMsg>();
            let mut router = InputRouter::new(
                shared.runtime_core(),
                CompSender::new(comp_tx, Arc::new(QuietShell)),
                ShellUiSender::from_ui_tx(ctk_runtime::state::ChannelSender::new(ui_tx, Arc::new(QuietShell))),
            );
            let pen_device = Arc::new(content_input::InputDevice {
                id: 7,
                class: content_input::DeviceClass::Pen,
                identity: content_input::DeviceIdentity {
                    vendor: Some(1), product: Some(2), name: "Pen".into(), serial: 0, hardware_id: 0, os_key: None,
                },
                axes: content_input::Axes::PRESSURE,
                features: content_input::DeviceFeatures::HOVER,
                buttons: 1,
                tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
            });
            let pen_info = crate::capy_app::headless_pen_device_info(&pen_device);
            let mut norm = content_input::ContactNormalizer::new();
            let sink = crate::capy_app::CapyContentSink::new(
                owner.sender(),
                Arc::new(crate::capy_app::headless_pen_device_info),
            );
            let route = |owner: &mut super::fixture::OwnerFixture, router: &mut InputRouter, input: RouterInput| {
                router.handle(input, |action| match action {
                    RouterAction::ContentTouch(contacts) => {
                        ctk_runtime::router::ContentEventSink::on_content_event(&sink, ctk_runtime::router::RoutedContentEvent::Touch(contacts));
                    }
                    RouterAction::ContentContact { batch, route } => {
                        ctk_runtime::router::ContentEventSink::on_content_event(&sink, ctk_runtime::router::RoutedContentEvent::Contact { batch, route });
                    }
                    RouterAction::ContentPointerHover(h) => {
                        ctk_runtime::router::ContentEventSink::on_content_event(&sink, ctk_runtime::router::RoutedContentEvent::PointerHover(h));
                    }
                    _ => {}
                });
                owner.turn();
            };

            let cam0 = owner.session().state().camera.clone();
            let cp0 = owner.session().engine().checkpoint();
            let strokes0 = owner.session().engine().metrics().committed_strokes;
            let t0 = owner.clock.now_ns();
            if two_finger {
                route(&mut owner, &mut router, RouterInput::Touch {
                    scale,
                    contacts: vec![
                        TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([660.0, 480.0]), press_grant: None, time: InputTimestamp::same(t0 + 10 * ms) },
                        TouchInput { slot: 2, phase: ctk::PointerPhase::Down, position_logical: Some([760.0, 520.0]), press_grant: None, time: InputTimestamp::same(t0 + 12 * ms) },
                    ],
                });
                route(&mut owner, &mut router, RouterInput::Touch {
                    scale,
                    contacts: vec![
                        TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([640.0, 460.0]), press_grant: None, time: InputTimestamp::same(t0 + 30 * ms) },
                        TouchInput { slot: 2, phase: ctk::PointerPhase::Move, position_logical: Some([800.0, 560.0]), press_grant: None, time: InputTimestamp::same(t0 + 32 * ms) },
                    ],
                });
            } else {
                route(&mut owner, &mut router, RouterInput::Touch {
                    scale,
                    contacts: vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([680.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 10 * ms) }],
                });
                route(&mut owner, &mut router, RouterInput::Touch {
                    scale,
                    contacts: vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([720.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 30 * ms) }],
                });
            }
            assert_ne!(owner.session().state().camera.view(), cam0.view(), "precondition: palm gesture moved camera");

            let pen_pos_phys = [600.0 * scale, 450.0 * scale];
            let send_pen = |owner: &mut super::fixture::OwnerFixture, norm: &mut content_input::ContactNormalizer, router: &mut InputRouter, phase: PenPhase, pressure: f32, pos: [f32; 2], t: u64| {
                let sample = content_input::Sample { position: pos, pressure, tilt: [0.35, 0.0], twist: 0.0, distance: 0.0, time_ns: t, phase, estimate: None };
                let meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::PRIMARY, t);
                for batch in norm.normalize_real(meta, &[sample]) {
                    router.handle(RouterInput::Contact(ContactInput { batch, scale, modifiers: ctk::KeyModifiers::default(), press_grant: None }), |action| {
                        match action {
                            RouterAction::ContentTouch(contacts) => {
                                ctk_runtime::router::ContentEventSink::on_content_event(&sink, ctk_runtime::router::RoutedContentEvent::Touch(contacts));
                            }
                            RouterAction::ContentContact { batch, route } => {
                                ctk_runtime::router::ContentEventSink::on_content_event(&sink, ctk_runtime::router::RoutedContentEvent::Contact { batch, route });
                            }
                            _ => {}
                        }
                    });
                }
                owner.turn();
            };

            if hover_only {
                send_pen(&mut owner, &mut norm, &mut router, PenPhase::Hover, 0.0, pen_pos_phys, t0 + 50 * ms);
                assert_eq!(owner.session().state().camera.view(), cam0.view(),
                    "hover arrival must restore camera (mode={mode:?}, two_finger={two_finger}, scale={scale})");
                assert_eq!(owner.session().engine().checkpoint(), cp0);
                assert_eq!(owner.session().engine().metrics().committed_strokes, strokes0);
            } else {
                send_pen(&mut owner, &mut norm, &mut router, PenPhase::Down, 0.5, pen_pos_phys, t0 + 50 * ms);
                assert_eq!(owner.session().state().camera.view(), cam0.view(),
                    "pen Down without hover must restore camera before first pen dab (mode={mode:?}, two_finger={two_finger}, scale={scale})");
                send_pen(&mut owner, &mut norm, &mut router, PenPhase::Move, 0.5, [pen_pos_phys[0] + 40.0 * scale, pen_pos_phys[1]], t0 + 70 * ms);
                send_pen(&mut owner, &mut norm, &mut router, PenPhase::Up, 0.0, [pen_pos_phys[0] + 40.0 * scale, pen_pos_phys[1]], t0 + 90 * ms);
                owner.settle(32);
                assert_eq!(owner.session().engine().metrics().committed_strokes, strokes0 + 1, "pen must produce one stroke");
            }
            let _ = pen_info;
            let cam_after = owner.session().state().camera.clone();
            let cp_after = owner.session().engine().checkpoint();
            route(&mut owner, &mut router, RouterInput::Touch {
                scale,
                contacts: vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([720.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 120 * ms) }],
            });
            assert_eq!(owner.session().state().camera.view(), cam_after.view(), "late Up must have no effect");
            assert_eq!(owner.session().engine().checkpoint(), cp_after, "late Up must not touch history");
        };

        run_case(FingerDrawing::MoveCanvas, false, true, 1.0);
        run_case(FingerDrawing::MoveCanvas, false, false, 1.0);
        run_case(FingerDrawing::Off, true, true, 1.0);
        run_case(FingerDrawing::Off, true, false, 2.0);
    }

    #[test]
    fn pen_arrival_owner_matrix_covers_mapping_ui_down_hands_pose_change_and_controls() {
        use ctk_runtime::router::{
            ContactInput, InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput,
        };
        use ctk_runtime::state::{CompMsg, CompSender, ShellLayout, ShellUiSender, SurfaceSize};
        use layer_ui::{
            CommandId, DrawingHand, FingerDrawing, LayerAction, PreferenceAction, PreferenceId,
            PreferenceValue, UiAction,
        };

        struct QuietShell;
        impl ctk_runtime::platform::LoopWaker for QuietShell { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        impl ctk_runtime::platform::ShellHandle for QuietShell { fn send(&self, _: ShellCmd) {} fn stop(&self) {} }

        let ms = 1_000_000u64;
        let setup = |mode: FingerDrawing, hand: DrawingHand, scale: f32, vector: bool| {
            let logical = [1200u32, 800u32];
            let mut owner = super::fixture::OwnerFixture::launch(logical, None, Default::default());
            owner.turn();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            owner.worker.show_drawing();
            owner.settle(64);
            assert!(owner.worker.complete_launch_frame());
            owner.settle(64);
            if (scale - 1.0).abs() > 1e-3 {
                owner.send(OwnerMsg::CanvasGeometry {
                    layout: Arc::new(ShellLayout {
                        geometry_epoch: 2, size: SurfaceSize::Logical(logical), scale: scale.into(), configured: true, ..Default::default()
                    }),
                });
                owner.settle(32);
            }
            owner.dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::FingerDrawing,
                    value: PreferenceValue::Choice(FingerDrawing::ALL.iter().position(|m| *m == mode).unwrap() as u32),
                },
            });
            owner.dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::DrawingHand,
                    value: PreferenceValue::Choice(DrawingHand::ALL.iter().position(|h| *h == hand).unwrap() as u32),
                },
            });
            if vector {
                owner.dispatch(UiAction::Layer { action: LayerAction::NewVector });
                owner.turn();
                owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
                owner.settle(32);
                owner.dispatch(UiAction::Invoke { command: CommandId::Pen });
                owner.turn();
                owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            }
            owner.settle(32);

            let shared = Arc::new(ctk_runtime::state::SharedState::<layer_ui::UiSnapshot>::with_clock(owner.clock.clone()));
            shared.shell.layout.store(Arc::new(ShellLayout {
                geometry_epoch: 1, size: SurfaceSize::Logical(logical), scale: scale.into(), configured: true, ..Default::default()
            }));
            let mut hit_builder = ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
            hit_builder.push(ctk_scene::Rect::new(0.0, 0.0, 200.0, 800.0), true, None);
            shared.ui.set_hit_regions(hit_builder.build());
            let ctk_hand = match hand {
                DrawingHand::Auto => ctk::DrawingHand::Auto,
                DrawingHand::Left => ctk::DrawingHand::Left,
                DrawingHand::Right => ctk::DrawingHand::Right,
            };
            shared.ui.set_palm(ctk_runtime::state::PresentedPalm {
                policy: ctk::PalmPolicy { drawing_hand: ctk_hand, ignore_fingers_on_controls: false },
                pen_seen: true,
            });
            let (ui_tx, _ui_rx) = mpsc::channel::<ctk_runtime::state::UiMsg<(), ()>>();
            let (comp_tx, _comp_rx) = mpsc::channel::<CompMsg>();
            let router = InputRouter::new(
                shared.runtime_core(),
                CompSender::new(comp_tx, Arc::new(QuietShell)),
                ShellUiSender::from_ui_tx(ctk_runtime::state::ChannelSender::new(ui_tx, Arc::new(QuietShell))),
            );
            let sink = crate::capy_app::CapyContentSink::new(
                owner.sender(),
                Arc::new(crate::capy_app::headless_pen_device_info),
            );
            let pen_device = Arc::new(content_input::InputDevice {
                id: 7, class: content_input::DeviceClass::Pen,
                identity: content_input::DeviceIdentity {
                    vendor: Some(1), product: Some(2), name: "Pen".into(), serial: 0, hardware_id: 0, os_key: None,
                },
                axes: content_input::Axes::PRESSURE, features: content_input::DeviceFeatures::HOVER,
                buttons: 1, tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
            });
            (owner, router, sink, pen_device, content_input::ContactNormalizer::new())
        };
        let route_touch = |owner: &mut super::fixture::OwnerFixture, router: &mut InputRouter, sink: &crate::capy_app::CapyContentSink, scale: f32, contacts: Vec<TouchInput>| {
            router.handle(RouterInput::Touch { scale, contacts }, |action| {
                if let RouterAction::ContentTouch(touches) = action {
                    ctk_runtime::router::ContentEventSink::on_content_event(sink, ctk_runtime::router::RoutedContentEvent::Touch(touches));
                }
            });
            owner.turn();
        };
        let route_pen = |owner: &mut super::fixture::OwnerFixture, router: &mut InputRouter, sink: &crate::capy_app::CapyContentSink, pen_device: &Arc<content_input::InputDevice>, norm: &mut content_input::ContactNormalizer, scale: f32, phase: PenPhase, pos_logical: [f32; 2], tilt: [f32; 2], t: u64| {
            let sample = content_input::Sample {
                position: [pos_logical[0] * scale, pos_logical[1] * scale],
                pressure: if phase == PenPhase::Hover { 0.0 } else { 0.5 },
                tilt, twist: 0.0, distance: 0.0, time_ns: t, phase, estimate: None,
            };
            let meta = content_input::BatchMeta::new(Arc::clone(pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::PRIMARY, t);
            for batch in norm.normalize_real(meta, &[sample]) {
                router.handle(RouterInput::Contact(ContactInput { batch, scale, modifiers: ctk::KeyModifiers::default(), press_grant: None }), |action| {
                    match action {
                        RouterAction::ContentTouch(touches) => {
                            ctk_runtime::router::ContentEventSink::on_content_event(sink, ctk_runtime::router::RoutedContentEvent::Touch(touches));
                        }
                        RouterAction::ContentContact { batch, route } => {
                            ctk_runtime::router::ContentEventSink::on_content_event(sink, ctk_runtime::router::RoutedContentEvent::Contact { batch, route });
                        }
                        _ => {}
                    }
                });
            }
            owner.turn();
        };

        {
            let scale = 2.0;
            let (mut owner, mut router, sink, pen_device, mut norm) = setup(FingerDrawing::MoveCanvas, DrawingHand::Right, scale, true);
            let cam0 = owner.session().state().camera.clone();
            let t0 = owner.clock.now_ns();
            route_touch(&mut owner, &mut router, &sink, scale, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([680.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 10 * ms) }]);
            route_touch(&mut owner, &mut router, &sink, scale, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([760.0, 540.0]), press_grant: None, time: InputTimestamp::same(t0 + 30 * ms) }]);
            let moved_cam = owner.session().state().camera.clone();
            assert_ne!(moved_cam.view(), cam0.view());
            let pen_logical = [600.0, 450.0];
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, scale, PenPhase::Down, pen_logical, [0.35, 0.0], t0 + 50 * ms);
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, scale, PenPhase::Move, [640.0, 450.0], [0.35, 0.0], t0 + 70 * ms);
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, scale, PenPhase::Up, [640.0, 450.0], [0.35, 0.0], t0 + 90 * ms);
            owner.settle(32);
            assert_eq!(owner.session().state().camera.view(), cam0.view());
            let layer = owner.session().engine().document().working.occurrence.unwrap();
            let vlayer = owner.session().engine().document().scene().vector_layer(layer).unwrap();
            assert_eq!(vlayer.path_count(), 1, "exactly one vector stroke");
            let first_pt = vlayer.paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).point();
            let expected = cam0.input_transform().map(layer_core::Point { x: pen_logical[0] * scale, y: pen_logical[1] * scale });
            let stale = moved_cam.input_transform().map(layer_core::Point { x: pen_logical[0] * scale, y: pen_logical[1] * scale });
            assert!((first_pt[0] as f32 - expected.x).hypot(first_pt[1] as f32 - expected.y) < 1.0,
                "first pen dab must map under restored view: got {first_pt:?}, expected {expected:?}, stale {stale:?}");
            assert!((first_pt[0] as f32 - stale.x).hypot(first_pt[1] as f32 - stale.y) > 40.0);
        }

        {
            let (mut owner, mut router, sink, pen_device, mut norm) = setup(FingerDrawing::MoveCanvas, DrawingHand::Right, 1.0, false);
            let cam0 = owner.session().state().camera.clone();
            let cp0 = owner.session().engine().checkpoint();
            let strokes0 = owner.session().engine().metrics().committed_strokes;
            let t0 = owner.clock.now_ns();
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([260.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 10 * ms) }]);
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([300.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 30 * ms) }]);
            assert_ne!(owner.session().state().camera.view(), cam0.view());
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Down, [120.0, 450.0], [0.35, 0.0], t0 + 50 * ms);
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Up, [120.0, 450.0], [0.35, 0.0], t0 + 70 * ms);
            owner.settle(32);
            assert_eq!(owner.session().state().camera.view(), cam0.view(), "UI-bound pen Down must still restore palm canvas pan");
            assert_eq!(owner.session().engine().checkpoint(), cp0, "UI-bound pen Down must not write history");
            assert_eq!(owner.session().engine().metrics().committed_strokes, strokes0, "UI-bound pen Down must emit no ink");
        }

        for (hand, tilt, finger_pos, pen_down_in, pen_down_out) in [
            (DrawingHand::Left, [-0.35, 0.0], [520.0, 500.0], [600.0, 450.0], [320.0, 450.0]),
            (DrawingHand::Auto, [0.0, 0.0], [600.0, 540.0], [600.0, 450.0], [600.0, 680.0]),
        ] {
            for into_zone_at_down in [true, false] {
                let (mut owner, mut router, sink, pen_device, mut norm) = setup(FingerDrawing::MoveCanvas, hand, 1.0, false);
                let cam0 = owner.session().state().camera.clone();
                let t0 = owner.clock.now_ns();
                route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some(finger_pos), press_grant: None, time: InputTimestamp::same(t0 + 10 * ms) }]);
                route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([finger_pos[0] + 40.0, finger_pos[1]]), press_grant: None, time: InputTimestamp::same(t0 + 30 * ms) }]);
                let moved = owner.session().state().camera.clone();
                assert_ne!(moved.view(), cam0.view());
                route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Hover, pen_down_out, tilt, t0 + 40 * ms);
                assert_eq!(owner.session().state().camera.view(), moved.view(), "{hand:?}: outside finger must not cancel on hover");
                let down_pos = if into_zone_at_down { pen_down_in } else { pen_down_out };
                route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Down, down_pos, tilt, t0 + 60 * ms);
                if into_zone_at_down {
                    assert_eq!(owner.session().state().camera.view(), cam0.view(), "{hand:?}: changed pose moving finger into zone at Down must roll back");
                } else {
                    assert_eq!(owner.session().state().camera.view(), moved.view(), "{hand:?}: finger staying outside at Down must keep view");
                }
            }
        }

        {
            let (mut owner, mut router, sink, pen_device, mut norm) = setup(FingerDrawing::Off, DrawingHand::Right, 1.0, false);
            let cam0 = owner.session().state().camera.clone();
            let t0 = owner.clock.now_ns();
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([680.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 10 * ms) }]);
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([740.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 30 * ms) }]);
            assert_eq!(owner.session().state().camera.view(), cam0.view(), "Off mode single finger does not pan");
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([740.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 40 * ms) }]);

            route_touch(&mut owner, &mut router, &sink, 1.0, vec![
                TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([300.0, 350.0]), press_grant: None, time: InputTimestamp::same(t0 + 60 * ms) },
                TouchInput { slot: 2, phase: ctk::PointerPhase::Down, position_logical: Some([420.0, 350.0]), press_grant: None, time: InputTimestamp::same(t0 + 62 * ms) },
            ]);
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![
                TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([260.0, 300.0]), press_grant: None, time: InputTimestamp::same(t0 + 80 * ms) },
                TouchInput { slot: 2, phase: ctk::PointerPhase::Move, position_logical: Some([470.0, 420.0]), press_grant: None, time: InputTimestamp::same(t0 + 82 * ms) },
            ]);
            let pinched = owner.session().state().camera.clone();
            assert_ne!(pinched.view(), cam0.view());
            assert!(pinched.rotation.abs() > 0.05, "rotating pinch actually rotated camera");
            let cp_before_stroke = owner.session().engine().checkpoint();
            let art_before_stroke = owner.session().engine().document().artwork.clone();
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Down, [900.0, 500.0], [0.35, 0.0], t0 + 100 * ms);
            assert_eq!(owner.session().state().camera.view(), pinched.view(), "outside pinch keeps view on pen Down");
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Move, [940.0, 500.0], [0.35, 0.0], t0 + 120 * ms);
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Up, [940.0, 500.0], [0.35, 0.0], t0 + 140 * ms);
            owner.settle(32);
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![
                TouchInput { slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([260.0, 300.0]), press_grant: None, time: InputTimestamp::same(t0 + 150 * ms) },
                TouchInput { slot: 2, phase: ctk::PointerPhase::Up, position_logical: Some([470.0, 420.0]), press_grant: None, time: InputTimestamp::same(t0 + 152 * ms) },
            ]);
            assert_eq!(owner.session().state().camera.view(), pinched.view(), "retained pinch must survive suppressed touch lifts");
            let cp_after_stroke = owner.session().engine().checkpoint();
            assert_ne!(cp_after_stroke, cp_before_stroke, "pen stroke must advance checkpoint");
            assert_ne!(owner.session().engine().document().artwork, art_before_stroke, "pen stroke must alter artwork");
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Hover, [900.0, 500.0], [0.35, 0.0], t0 + 200 * ms);
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![
                TouchInput { slot: 3, phase: ctk::PointerPhase::Down, position_logical: Some([300.0, 350.0]), press_grant: None, time: InputTimestamp::same(t0 + 220 * ms) },
                TouchInput { slot: 4, phase: ctk::PointerPhase::Down, position_logical: Some([400.0, 350.0]), press_grant: None, time: InputTimestamp::same(t0 + 224 * ms) },
            ]);
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![
                TouchInput { slot: 3, phase: ctk::PointerPhase::Up, position_logical: Some([300.0, 350.0]), press_grant: None, time: InputTimestamp::same(t0 + 260 * ms) },
                TouchInput { slot: 4, phase: ctk::PointerPhase::Up, position_logical: Some([400.0, 350.0]), press_grant: None, time: InputTimestamp::same(t0 + 264 * ms) },
            ]);
            assert_eq!(owner.session().engine().checkpoint(), cp_before_stroke, "outside two-finger Undo tap must return to exact pre-stroke checkpoint");
            assert_eq!(owner.session().engine().document().artwork, art_before_stroke, "outside two-finger Undo tap must return to exact pre-stroke artwork");
            assert!(owner.session().command(CommandId::Redo).enabled, "outside two-finger Undo must leave Redo available");
        }

        for case in [0u8, 1, 2] {
            let (mut owner, mut router, sink, pen_device, mut norm) = setup(FingerDrawing::On, DrawingHand::Right, 1.0, false);
            let cp0 = owner.session().engine().checkpoint();
            let art0 = owner.session().engine().document().artwork.clone();
            let strokes0 = owner.session().engine().metrics().committed_strokes;
            let t0 = owner.clock.now_ns();
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([680.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 10 * ms) }]);
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([740.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 30 * ms) }]);
            owner.turn();
            assert!(owner.session().engine().has_active_stroke(), "case={case}: precondition finger stroke must be visibly active");
            match case {
                0 => {
                    route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Hover, [600.0, 450.0], [0.35, 0.0], t0 + 50 * ms);
                    owner.settle(16);
                    assert!(!owner.session().engine().has_active_stroke(), "in-zone hover must withdraw active finger stroke");
                    assert_eq!(owner.session().engine().checkpoint(), cp0);
                    assert_eq!(owner.session().engine().document().artwork, art0);
                    assert_eq!(owner.session().engine().metrics().committed_strokes, strokes0);
                    route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([740.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 90 * ms) }]);
                    owner.settle(16);
                    assert_eq!(owner.session().engine().checkpoint(), cp0);
                    assert_eq!(owner.session().engine().document().artwork, art0);
                }
                1 => {
                    route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Down, [120.0, 450.0], [0.35, 0.0], t0 + 50 * ms);
                    route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Up, [120.0, 450.0], [0.35, 0.0], t0 + 70 * ms);
                    owner.settle(16);
                    assert!(!owner.session().engine().has_active_stroke(), "out-of-zone UI-bound pen Down must still withdraw active finger stroke");
                    assert_eq!(owner.session().engine().checkpoint(), cp0);
                    assert_eq!(owner.session().engine().document().artwork, art0);
                    assert_eq!(owner.session().engine().metrics().committed_strokes, strokes0);
                    route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([740.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 90 * ms) }]);
                    owner.settle(16);
                    assert_eq!(owner.session().engine().checkpoint(), cp0);
                    assert_eq!(owner.session().engine().document().artwork, art0);
                }
                _ => {
                    route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([740.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 50 * ms) }]);
                    owner.settle(32);
                    assert_eq!(owner.session().engine().metrics().committed_strokes, strokes0 + 1, "control: normal finger Up must commit once");
                    assert_ne!(owner.session().engine().checkpoint(), cp0);
                    assert_ne!(owner.session().engine().document().artwork, art0);
                }
            }
        }

        {
            let (mut owner, mut router, sink, pen_device, mut norm) = setup(FingerDrawing::MoveCanvas, DrawingHand::Right, 1.0, false);
            let top = owner.session().state().layers[0].id;
            let source = owner.runtime().shared.model.snapshot.load_full().as_ref().as_ref().unwrap().controls
                .find_action(layer_ui::ControlSurface::LayerProperties, &UiAction::Effect {
                    action: layer_ui::EffectAction::LayerOpacity { layer: top, opacity: 0.0 },
                })
                .expect("LayerOpacity control offer");
            let cid = layer_ui::ContactId::new(1, std::num::NonZeroU64::new(9).unwrap());
            let turn = owner.session().state().phone.turn_generation;
            let cam0 = owner.session().state().camera.clone();
            let t0 = owner.clock.now_ns();
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([680.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 10 * ms) }]);
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([720.0, 500.0]), press_grant: None, time: InputTimestamp::same(t0 + 30 * ms) }]);
            let panned = owner.session().state().camera.clone();
            assert_ne!(panned.view(), cam0.view());
            owner.dispatch(layer_ui::ControlInput::down(source, cid, turn, UiAction::Effect {
                action: layer_ui::EffectAction::Gesture {
                    phase: ContactPhase::Down,
                    action: Box::new(layer_ui::EffectAction::LayerOpacity { layer: top, opacity: 0.4 }),
                },
            }));
            owner.turn();
            route_touch(&mut owner, &mut router, &sink, 1.0, vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Move, position_logical: Some([735.0, 505.0]), press_grant: None, time: InputTimestamp::same(t0 + 50 * ms) }]);
            assert_eq!(owner.session().state().camera.view(), panned.view());
            route_pen(&mut owner, &mut router, &sink, &pen_device, &mut norm, 1.0, PenPhase::Hover, [600.0, 450.0], [0.35, 0.0], t0 + 70 * ms);
            assert_eq!(owner.session().state().camera.view(), cam0.view(), "in-zone hover while other-hand opacity slider is down must restore pan");
            owner.dispatch(layer_ui::ControlInput::moved(cid, UiAction::Effect {
                action: layer_ui::EffectAction::Gesture {
                    phase: ContactPhase::Move,
                    action: Box::new(layer_ui::EffectAction::LayerOpacity { layer: top, opacity: 0.65 }),
                },
            }));
            owner.dispatch(layer_ui::ControlInput::up(cid, UiAction::Effect {
                action: layer_ui::EffectAction::Gesture {
                    phase: ContactPhase::Up,
                    action: Box::new(layer_ui::EffectAction::LayerOpacity { layer: top, opacity: 0.65 }),
                },
            }));
            owner.turn();
            assert!((owner.session().state().layers[0].opacity - 0.65).abs() < 0.01, "other-hand opacity slider must stay live and commit");
        }

        {
            const ACTION_DOWN: i32 = 0;
            const ACTION_UP: i32 = 1;
            const ACTION_MOVE: i32 = 2;
            const ACTION_CANCEL: i32 = 3;
            const ACTION_POINTER_DOWN: i32 = 5;
            const ACTION_POINTER_UP: i32 = 6;
            const ACTION_POINTER_INDEX_SHIFT: i32 = 8;
            const FLAG_CANCELED: i32 = 0x20;
            const TOOL_TYPE_FINGER: i32 = 1;
            const TOOL_TYPE_PALM: i32 = 5;

            let (mut owner, mut router, sink, _pen_device, _norm) = setup(FingerDrawing::MoveCanvas, DrawingHand::Right, 1.0, false);
            let t0 = owner.clock.now_ns();
            let c0 = owner.session().state().camera.clone();
            let android = |owner: &mut super::fixture::OwnerFixture, router: &mut ctk_runtime::router::InputRouter, action, flags, pointers: &[(i32, i32, [f32; 2], u64)]| {
                route_touch(owner, router, &sink, 1.0, ctk_android::finger_touch_inputs(action, flags, pointers));
            };

            android(&mut owner, &mut router, ACTION_DOWN, 0, &[(7, TOOL_TYPE_FINGER, [400.0, 350.0], t0 + 10 * ms)]);
            android(&mut owner, &mut router, ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT), 0, &[
                (7, TOOL_TYPE_FINGER, [400.0, 350.0], t0 + 12 * ms),
                (8, TOOL_TYPE_FINGER, [600.0, 350.0], t0 + 12 * ms),
            ]);
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[
                (7, TOOL_TYPE_FINGER, [360.0, 320.0], t0 + 30 * ms),
                (8, TOOL_TYPE_FINGER, [650.0, 400.0], t0 + 30 * ms),
            ]);
            let moved_pair = owner.session().state().camera.clone();
            assert_ne!(moved_pair.view(), c0.view(), "motion before palm reclassification must move camera");
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[
                (7, TOOL_TYPE_FINGER, [330.0, 305.0], t0 + 40 * ms),
                (8, TOOL_TYPE_PALM, [650.0, 400.0], t0 + 40 * ms),
            ]);
            let survivor_moved = owner.session().state().camera.clone();
            assert_ne!(survivor_moved.view(), c0.view(), "Android TOOL_TYPE_PALM cancel on slot 8 must keep survivor slot 7 active");
            assert_ne!(survivor_moved.view(), moved_pair.view(), "survivor slot 7 must continue panning after slot 8 palm reclassification");
            android(&mut owner, &mut router, ACTION_UP, FLAG_CANCELED, &[
                (7, TOOL_TYPE_FINGER, [330.0, 305.0], t0 + 50 * ms),
            ]);
            assert_eq!(owner.session().state().camera.view(), c0.view(), "Android flagged final ACTION_UP (FLAG_CANCELED) must restore original view");

            android(&mut owner, &mut router, ACTION_DOWN, 0, &[(12, TOOL_TYPE_FINGER, [400.0, 350.0], t0 + 60 * ms)]);
            android(&mut owner, &mut router, ACTION_POINTER_DOWN | (1 << ACTION_POINTER_INDEX_SHIFT), 0, &[
                (12, TOOL_TYPE_FINGER, [400.0, 350.0], t0 + 62 * ms),
                (13, TOOL_TYPE_FINGER, [600.0, 350.0], t0 + 62 * ms),
            ]);
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[
                (12, TOOL_TYPE_FINGER, [370.0, 330.0], t0 + 75 * ms),
                (13, TOOL_TYPE_FINGER, [640.0, 390.0], t0 + 75 * ms),
            ]);
            let before_idx1_cancel = owner.session().state().camera.clone();
            assert_ne!(before_idx1_cancel.view(), c0.view());
            android(&mut owner, &mut router, ACTION_POINTER_UP | (1 << ACTION_POINTER_INDEX_SHIFT), FLAG_CANCELED, &[
                (12, TOOL_TYPE_FINGER, [370.0, 330.0], t0 + 82 * ms),
                (13, TOOL_TYPE_FINGER, [640.0, 390.0], t0 + 82 * ms),
            ]);
            assert_eq!(owner.session().state().camera.view(), before_idx1_cancel.view(), "flagged nonzero pointer index cancel must leave survivor slot 12 alive");
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[
                (12, TOOL_TYPE_FINGER, [335.0, 310.0], t0 + 90 * ms),
            ]);
            assert_ne!(owner.session().state().camera.view(), before_idx1_cancel.view(), "survivor slot 12 must keep panning after nonzero index cancel");
            assert_ne!(owner.session().state().camera.view(), c0.view());
            android(&mut owner, &mut router, ACTION_UP, FLAG_CANCELED, &[
                (12, TOOL_TYPE_FINGER, [335.0, 310.0], t0 + 98 * ms),
            ]);
            assert_eq!(owner.session().state().camera.view(), c0.view(), "flagged final ACTION_UP on survivor slot 12 must restore original view");

            android(&mut owner, &mut router, ACTION_DOWN, 0, &[(9, TOOL_TYPE_FINGER, [450.0, 400.0], t0 + 110 * ms)]);
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[(9, TOOL_TYPE_FINGER, [510.0, 420.0], t0 + 130 * ms)]);
            assert_ne!(owner.session().state().camera.view(), c0.view());
            android(&mut owner, &mut router, ACTION_CANCEL, 0, &[(9, TOOL_TYPE_FINGER, [510.0, 420.0], t0 + 140 * ms)]);
            assert_eq!(owner.session().state().camera.view(), c0.view(), "Android full ACTION_CANCEL must restore original view");

            android(&mut owner, &mut router, ACTION_DOWN, 0, &[(10, TOOL_TYPE_FINGER, [450.0, 400.0], t0 + 160 * ms)]);
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[(10, TOOL_TYPE_FINGER, [510.0, 420.0], t0 + 180 * ms)]);
            let kept = owner.session().state().camera.clone();
            assert_ne!(kept.view(), c0.view());
            android(&mut owner, &mut router, ACTION_UP, 0, &[(10, TOOL_TYPE_FINGER, [510.0, 420.0], t0 + 190 * ms)]);
            assert_eq!(owner.session().state().camera.view(), kept.view(), "Android ordinary ACTION_UP must keep moved view");

            android(&mut owner, &mut router, ACTION_DOWN, 0, &[(11, TOOL_TYPE_FINGER, [450.0, 400.0], t0 + 210 * ms)]);
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[(11, TOOL_TYPE_FINGER, [510.0, 420.0], t0 + 230 * ms)]);
            assert_ne!(owner.session().state().camera.view(), kept.view());
            android(&mut owner, &mut router, ACTION_DOWN, 0, &[(11, TOOL_TYPE_FINGER, [480.0, 410.0], t0 + 250 * ms)]);
            assert_eq!(owner.session().state().camera.view(), kept.view(), "replacement ACTION_DOWN must cancel old slot back to kept baseline");
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[(11, TOOL_TYPE_FINGER, [550.0, 440.0], t0 + 270 * ms)]);
            let repl_moved = owner.session().state().camera.clone();
            assert_ne!(repl_moved.view(), kept.view());
            android(&mut owner, &mut router, ACTION_UP, 0, &[(11, TOOL_TYPE_FINGER, [550.0, 440.0], t0 + 290 * ms)]);
            assert_eq!(owner.session().state().camera.view(), repl_moved.view(), "replacement contact owns its own fresh baseline");
            android(&mut owner, &mut router, ACTION_DOWN, 0, &[(11, TOOL_TYPE_FINGER, [480.0, 410.0], t0 + 310 * ms)]);
            android(&mut owner, &mut router, ACTION_MOVE, 0, &[(11, TOOL_TYPE_FINGER, [540.0, 440.0], t0 + 330 * ms)]);
            assert_ne!(owner.session().state().camera.view(), repl_moved.view());
            android(&mut owner, &mut router, ACTION_CANCEL, 0, &[(11, TOOL_TYPE_FINGER, [540.0, 440.0], t0 + 340 * ms)]);
            assert_eq!(owner.session().state().camera.view(), repl_moved.view(), "cancel after replacement baseline restores to replacement baseline");
        }
    }

    #[test]
    fn a_drawing_opened_without_the_gallery_is_published_once_its_canvas_draws() {
        let mut owner = super::fixture::OwnerFixture::with_storage_detached([1280, 800], None);
        owner.report_launch_presented();
        assert!(settle_until(&mut owner, |owner| owner.runtime().awaiting_document_frame.is_none() && owner.runtime().shared.model.snapshot.load().is_some()));
        assert!(!owner.runtime().gallery.is_enabled());
        let shows_opened = |owner: &super::fixture::OwnerFixture| owner.runtime().shared.model.snapshot.load().as_ref().as_ref()
            .is_some_and(|snap| snap.document.layers.iter().any(|layer| layer.label == "Opened ink"));
        owner.set_hold_presented(true);
        let names = layer_core::DocumentNames { paint: "Opened ink".into(), paper: "Paper".into() };
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        owner.send(OwnerMsg::OpenProject(Box::new(layer_core::Document::new(layer_core::PortableId::random(), 400, 300, names)), reply_tx));
        owner.deliver();
        assert_eq!(reply_rx.recv().unwrap(), Ok([400, 300]));
        for _ in 0..8 { owner.turn(); }
        assert!(owner.runtime().awaiting_document_frame.is_some(), "the opened drawing's first frame is still pending");
        assert!(!shows_opened(&owner), "commands reach the opened drawing only once its canvas can serve them");
        owner.set_hold_presented(false);
        assert!(settle_until(&mut owner, |owner| owner.runtime().awaiting_document_frame.is_none() && shows_opened(owner)));
    }

    #[test]
    fn an_opened_drawing_whose_filter_keeps_playing_is_published_after_its_first_frame() {
        let mut owner = super::fixture::OwnerFixture::with_storage_detached([1280, 800], None);
        owner.report_launch_presented();
        assert!(settle_until(&mut owner, |owner| owner.runtime().awaiting_document_frame.is_none() && owner.runtime().shared.model.snapshot.load().is_some()));
        owner.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "vhs".into() } });
        assert!(settle_until(&mut owner, |owner| owner.session().engine().document().has_animated_effects()));
        let playing = owner.session().engine().document().clone();
        owner.hold_newest_frame();
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        owner.send(OwnerMsg::OpenProject(Box::new(playing), reply_tx));
        owner.deliver();
        assert!(reply_rx.recv().unwrap().is_ok());
        assert!(owner.runtime().awaiting_document_frame.is_some());
        assert!(settle_until(&mut owner, |owner| owner.runtime().awaiting_document_frame.is_none()), "a playing filter always has another frame waiting");
        assert!(!owner.session().engine().backend().frames_drawn(), "the filter was still playing");
    }

    #[test]
    fn canvas_stop_clears_awaiting_document_frame_and_publishes_stop_ui() {
        let mut owner = super::fixture::OwnerFixture::with_storage_detached([1280, 800], None);
        owner.report_launch_presented();
        assert!(settle_until(&mut owner, |owner| owner.runtime().awaiting_document_frame.is_none() && owner.runtime().shared.model.snapshot.load().is_some()));
        owner.set_hold_presented(true);
        let names = layer_core::DocumentNames { paint: "Pending".into(), paper: "Paper".into() };
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        owner.send(OwnerMsg::OpenProject(Box::new(layer_core::Document::new(layer_core::PortableId::random(), 400, 300, names)), reply_tx));
        owner.deliver();
        assert_eq!(reply_rx.recv().unwrap(), Ok([400, 300]));
        assert!(owner.runtime().awaiting_document_frame.is_some());
        owner.app_mut().rt.canvas_respawned = true;
        owner.app_mut().rt.stop_canvas("simulated stop".into()).unwrap();
        assert!(owner.runtime().awaiting_document_frame.is_none(), "suspension must clear awaiting_document_frame");
        assert!(owner.runtime().shown_snapshot.host.notice.is_some(), "suspension must publish stop UI through withholding");
    }

    #[test]
    fn owner_tab_switch_keeps_previous_navigator_texture_registered_until_incoming_worker_publishes() {
        use ctk_runtime::platform::HostTextureSource;
        use layer_canvas_host::render_thread::PublishedNavigator;
        use layer_ui::NavigatorHandoff;
        use layer_ui_kit::components::charts::{
            NavigatorOverviewSpec, navigator_live_texture_id, navigator_stand_in_texture_id,
        };

        let rasterizer = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default())
            .expect("physical GPU required");
        let make_tex = |label: &str| {
            rasterizer.device().create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: 128, height: 96, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        };
        let tex_a = make_tex("owner-nav-a");
        let tex_b = make_tex("owner-nav-b");
        let tex_c = make_tex("owner-nav-c");
        let spec = NavigatorOverviewSpec { extent: [128, 96], outline_linear: [1.0, 1.0, 1.0] };

        let mut owner = super::fixture::OwnerFixture::with_storage_detached([1280, 800], None);
        owner.report_launch_presented();
        owner.turn();
        owner.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::New { group: false, clipped: false },
        });
        owner.turn();
        let tab_a = owner.runtime().drawing_tabs.selected().to_string();

        let create_tab = |owner: &mut super::fixture::OwnerFixture, expected_len: usize| -> String {
            owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::NewDocument });
            owner.turn();
            let nd_id = owner.session().new_drawing_view().unwrap().id;
            owner.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::Create });
            for _ in 0..8 {
                owner.turn();
                if owner.runtime().drawing_tabs.order().len() == expected_len {
                    break;
                }
            }
            assert_eq!(owner.runtime().drawing_tabs.order().len(), expected_len);
            owner.runtime().drawing_tabs.selected().to_string()
        };
        let tab_b = create_tab(&mut owner, 2);
        let tab_c = create_tab(&mut owner, 3);
        assert_ne!(tab_a, tab_b);
        assert_ne!(tab_b, tab_c);

        owner.send(OwnerMsg::SelectDrawingTab(tab_a.clone()));
        owner.send(OwnerMsg::SetNavigator(Some(spec)));
        owner.turn();
        assert_eq!(owner.runtime().drawing_tabs.selected().to_string(), tab_a);
        let gen_a = owner.runtime().host_textures.navigator_generation();
        assert_eq!(owner.runtime().snapshot.navigator_generation, gen_a);
        let size_a = owner.session().engine().document().composition().size;

        *owner.session().engine().backend().navigator_handle().lock().unwrap() =
            Some(PublishedNavigator { generation: gen_a, texture: tex_a.clone(), revision: 1, document_extent: size_a });
        owner.turn();
        assert!(
            owner.runtime().host_textures.latest().iter().any(|t| t.id == navigator_live_texture_id(gen_a) && t.texture == tex_a),
            "settled tab A must expose A's Navigator texture"
        );
        let ready_events_a = owner.ui.try_iter().filter(|msg| {
            matches!(msg, UiMsg::App(CapyUiEvent::NavigatorReady { generation, ready: true }, _) if *generation == gen_a)
        }).count();
        assert_eq!(ready_events_a, 1, "initial publication on generation A must send UI readiness once");

        *owner.session().engine().backend().navigator_handle().lock().unwrap() =
            Some(PublishedNavigator { generation: gen_a, texture: tex_a.clone(), revision: 2, document_extent: size_a });
        owner.turn();
        let ready_events_a_rev2 = owner.ui.try_iter().filter(|msg| {
            matches!(msg, UiMsg::App(CapyUiEvent::NavigatorReady { .. }, _))
        }).count();
        assert_eq!(ready_events_a_rev2, 0, "same-generation revision updates must be compositor-only");
        let _ = owner.runtime().host_textures.latest();

        let handoff_a = NavigatorHandoff {
            texture_id: navigator_stand_in_texture_id(gen_a),
            document_size: size_a,
        };
        owner.send(OwnerMsg::SelectDrawingTab(tab_b.clone()));
        owner.turn();
        assert_eq!(owner.runtime().drawing_tabs.selected().to_string(), tab_b);
        let gen_b = owner.runtime().host_textures.navigator_generation();
        assert!(gen_b > gen_a);
        assert_eq!(owner.runtime().snapshot.navigator_generation, gen_b);
        assert_eq!(owner.runtime().snapshot.navigator_handoff, Some(handoff_a));
        assert!(
            owner.runtime().host_textures.latest().iter().any(|t| t.id == handoff_a.texture_id && t.texture == tex_a),
            "switching A -> B must keep A's Navigator texture registered under A's generation ID until B publishes"
        );

        let size_b = owner.session().engine().document().composition().size;
        *owner.session().engine().backend().navigator_handle().lock().unwrap() =
            Some(PublishedNavigator { generation: gen_a, texture: tex_b.clone(), revision: 99, document_extent: size_b });
        owner.turn();
        assert!(
            owner.runtime().host_textures.latest().iter().any(|t| t.id == handoff_a.texture_id && t.texture == tex_a),
            "stale generation publication on B must be ignored"
        );

        owner.send(OwnerMsg::SelectDrawingTab(tab_c.clone()));
        owner.turn();
        assert_eq!(owner.runtime().drawing_tabs.selected().to_string(), tab_c);
        let gen_c = owner.runtime().host_textures.navigator_generation();
        assert!(gen_c > gen_b);
        assert_eq!(owner.runtime().snapshot.navigator_handoff, Some(handoff_a));
        assert!(
            owner.runtime().host_textures.latest().iter().any(|t| t.id == handoff_a.texture_id && t.texture == tex_a),
            "rapid A -> B -> C before B publishes must keep A's Navigator texture registered"
        );

        let size_c = owner.session().engine().document().composition().size;
        *owner.session().engine().backend().navigator_handle().lock().unwrap() =
            Some(PublishedNavigator { generation: gen_c, texture: tex_c.clone(), revision: 1, document_extent: size_c });
        owner.turn();
        let after_c = owner.runtime().host_textures.latest();
        assert!(after_c.iter().any(|t| t.id == navigator_live_texture_id(gen_c) && t.texture == tex_c), "matching C publication must expose C");
        assert!(!after_c.iter().any(|t| t.texture == tex_a), "matching C publication must drop A's handoff");

        owner.send(OwnerMsg::SetNavigator(None));
        owner.turn();
        assert!(owner.runtime().host_textures.latest().is_empty(), "SetNavigator(None) must clear cached Navigator images");

        owner.send(OwnerMsg::SelectDrawingTab(tab_b.clone()));
        owner.turn();
        assert!(
            owner.runtime().host_textures.latest().is_empty(),
            "switching tabs while Navigator is hidden must not retain previous document's stand-in"
        );

        owner.send(OwnerMsg::SetNavigator(Some(spec)));
        owner.turn();
        let gen_b2 = owner.runtime().host_textures.navigator_generation();
        *owner.session().engine().backend().navigator_handle().lock().unwrap() =
            Some(PublishedNavigator { generation: gen_b2, texture: tex_b.clone(), revision: 1, document_extent: size_b });
        owner.turn();
        let after_reopen = owner.runtime().host_textures.latest();
        assert!(after_reopen.iter().any(|t| t.id == navigator_live_texture_id(gen_b2) && t.texture == tex_b));
        assert!(!after_reopen.iter().any(|t| t.texture == tex_c));
    }

    #[test]
    fn owner_tab_switch_to_extreme_aspect_document_replaces_handoff_overview() {
        use ctk_runtime::platform::HostTextureSource;
        use layer_canvas_host::render_thread::PublishedNavigator;
        use layer_ui::NewDrawingAction;
        use layer_ui_kit::components::charts::{
            NavigatorOverviewSpec, navigator_live_texture_id, navigator_stand_in_texture_id,
        };

        let rasterizer = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default())
            .expect("physical GPU required");
        let make_tex = |label: &str, w: u32, h: u32| {
            rasterizer.device().create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        };
        let tex_a = make_tex("extreme-nav-a", 128, 96);
        let tex_b = make_tex("extreme-nav-b", 256, 4);

        let mut owner = super::fixture::OwnerFixture::with_storage_detached([1280, 800], None);
        owner.report_launch_presented();
        owner.turn();
        owner.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::New { group: false, clipped: false },
        });
        owner.turn();
        let tab_a = owner.runtime().drawing_tabs.selected().to_string();

        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::NewDocument });
        owner.turn();
        let nd_id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Unit { unit: layer_ui::LengthUnit::Px } });
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Linked { linked: false } });
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Width { value: 4096.0 } });
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Height { value: 64.0 } });
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Create });
        for _ in 0..8 {
            owner.turn();
            if owner.runtime().drawing_tabs.order().len() == 2 {
                break;
            }
        }
        assert_eq!(owner.runtime().drawing_tabs.order().len(), 2);
        assert_eq!(owner.session().engine().document().composition().size, [4096, 64]);
        let tab_b = owner.runtime().drawing_tabs.selected().to_string();
        assert_ne!(tab_a, tab_b);

        owner.send(OwnerMsg::SelectDrawingTab(tab_a));
        owner.send(OwnerMsg::SetNavigator(Some(NavigatorOverviewSpec { extent: [128, 96], outline_linear: [1.0, 1.0, 1.0] })));
        owner.turn();
        let gen_a = owner.runtime().host_textures.navigator_generation();
        let size_a = owner.session().engine().document().composition().size;
        *owner.session().engine().backend().navigator_handle().lock().unwrap() =
            Some(PublishedNavigator { generation: gen_a, texture: tex_a.clone(), revision: 1, document_extent: size_a });
        owner.turn();
        assert!(owner.runtime().host_textures.latest().iter().any(|t| t.id == navigator_live_texture_id(gen_a) && t.texture == tex_a));

        owner.send(OwnerMsg::SelectDrawingTab(tab_b));
        owner.send(OwnerMsg::SetNavigator(Some(NavigatorOverviewSpec { extent: [256, 4], outline_linear: [1.0, 1.0, 1.0] })));
        owner.turn();
        let gen_b = owner.runtime().host_textures.navigator_generation();
        assert!(owner.runtime().host_textures.latest().iter().any(|t| t.id == navigator_stand_in_texture_id(gen_a) && t.texture == tex_a));
        let target_b = owner
            .session()
            .engine()
            .backend()
            .navigator_target()
            .expect("4096x64 document with fitted 256x4 extent must send a live NavigatorTarget to worker B");
        assert_eq!(target_b.generation, gen_b);
        assert_eq!(target_b.extent, [256, 4]);

        *owner.session().engine().backend().navigator_handle().lock().unwrap() =
            Some(PublishedNavigator { generation: gen_b, texture: tex_b.clone(), revision: 1, document_extent: [4096, 64] });
        owner.turn();
        let settled_b = owner.runtime().host_textures.latest();
        assert!(settled_b.iter().any(|t| t.id == navigator_live_texture_id(gen_b) && t.texture == tex_b));
        assert!(!settled_b.iter().any(|t| t.texture == tex_a), "4096x64 B overview must retire A's handoff");
    }

    #[test]
    fn owner_crop_wide_to_tall_before_new_overview_retains_wide_pixels_with_wide_extent_on_tab_switch() {
        use ctk_runtime::platform::HostTextureSource;
        use layer_canvas_host::pacing::FrameFeedback;
        use layer_canvas_host::platform::CanvasPlatform;
        use layer_canvas_host::render_thread::{RenderWorker, WakeHost};
        use layer_canvas_host::surface::{CanvasParent, CanvasSurface, Geometry, LaunchCompletion};
        use layer_render::{CanvasRenderer, FramePacket, ViewState};
        use layer_ui::{CommandId, NavigatorHandoff, NewDrawingAction};
        use layer_ui_kit::components::charts::{
            NavigatorOverviewSpec, navigator_stand_in_texture_id,
        };

        struct OffscreenNavSurface {
            initial_applied: AtomicBool,
        }
        impl CanvasSurface for OffscreenNavSurface {
            fn offscreen_format(&self) -> Option<wgpu::TextureFormat> {
                Some(wgpu::TextureFormat::Rgba8UnormSrgb)
            }
            fn on_offscreen_present(&mut self, _: [u32; 2]) {
                self.initial_applied.store(true, std::sync::atomic::Ordering::Release);
            }
            fn compositor_gpu(&mut self) -> Result<Option<String>, String> { Ok(None) }
            fn target(&self) -> wgpu::SurfaceTargetUnsafe { unreachable!() }
            fn describe_hdr(&mut self) -> Result<Option<layer_canvas_host::surface::HdrOutput>, String> { Ok(None) }
            fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { Ok(false) }
            fn describe_sdr(&mut self) -> Result<layer_canvas_host::display_color::ViewColor, String> {
                Ok(layer_canvas_host::display_color::ViewColor::Srgb)
            }
            fn dispatch(&mut self) -> Result<(), String> { Ok(()) }
            fn take_initial_commit(&mut self) -> bool {
                self.initial_applied.swap(false, std::sync::atomic::Ordering::AcqRel)
            }
            fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { (0, Default::default()) }
            fn feedback_pending(&self) -> bool { false }
            fn watching_display(&self) -> bool { false }
            fn set_clock(&mut self, _: Arc<layer_canvas_host::frame_clock::FrameClock>) {}
            fn has_viewport(&self) -> bool { true }
            fn geometry(&mut self, _: Geometry) -> bool { false }
            fn initial_commit(&self) {}
            fn launch_frame(&self, _: Arc<LaunchCompletion>) {}
            fn feedback(&mut self, _: u64, _: FrameFeedback) {}
            fn set_viewport_crop(&mut self, _: [u32; 2], _: OutputScale) {}
        }
        struct OffscreenNavParent;
        impl CanvasParent for OffscreenNavParent {
            fn create_surface(&self, _: Arc<layer_canvas_host::frame_clock::FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
                Ok(Box::new(OffscreenNavSurface { initial_applied: AtomicBool::new(false) }))
            }
        }
        struct NoopWakeHost;
        impl WakeHost for NoopWakeHost {
            fn wake_canvas(&self) {}
            fn chrome_ready(&self, _: u64) {}
            fn brush_stamp(&self, _: u64) {}
            fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { work(); }
        }

        let mut owner = super::fixture::OwnerFixture::with_storage_detached([1280, 800], None);
        owner.report_launch_presented();
        owner.turn();
        owner.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::New { group: false, clipped: false },
        });
        owner.turn();
        let tab_b = owner.runtime().drawing_tabs.selected().to_string();

        owner.dispatch(UiAction::Invoke { command: CommandId::NewDocument });
        owner.turn();
        let nd_id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Unit { unit: layer_ui::LengthUnit::Px } });
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Linked { linked: false } });
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Width { value: 1600.0 } });
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Height { value: 800.0 } });
        owner.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Create });
        for _ in 0..8 {
            owner.turn();
            if owner.runtime().drawing_tabs.order().len() == 2 {
                break;
            }
        }
        assert_eq!(owner.session().engine().document().composition().size, [1600, 800]);
        let tab_a = owner.runtime().drawing_tabs.selected().to_string();
        assert_ne!(tab_a, tab_b);

        owner.send(OwnerMsg::SetNavigator(Some(NavigatorOverviewSpec { extent: [160, 80], outline_linear: [1.0, 1.0, 1.0] })));
        owner.turn();
        let gen_a = owner.runtime().host_textures.navigator_generation();
        let target_a = owner
            .session()
            .engine()
            .backend()
            .navigator_target()
            .expect("owner must send a NavigatorTarget for tab A");
        assert_eq!(target_a.generation, gen_a);
        assert_eq!(target_a.extent, [160, 80]);

        let platform = CanvasPlatform::test();
        let mut gpu_worker = RenderWorker::new_with_host(
            owner.runtime().loop_host.as_ref(),
            CONTENT_STAGE,
            platform,
            OffscreenNavParent,
            None,
            Arc::new(NoopWakeHost),
            owner.session().engine().document().composition().color,
            layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
            None,
            None,
        )
        .expect("physical GPU required");
        let wait_ready = web_time::Instant::now() + std::time::Duration::from_secs(15);
        while !gpu_worker.ready().unwrap() {
            assert!(web_time::Instant::now() < wait_ready, "timed out waiting for GPU worker readiness");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        gpu_worker.finish_startup_catalog().unwrap();
        gpu_worker.geometry = Some(Geometry { epoch: 1, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0.0 });
        gpu_worker.present_frames = true;
        gpu_worker
            .prepare_startup(
                owner.session().engine().document().clone(),
                layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),
                false,
            )
            .unwrap();
        while !gpu_worker.startup.canvas_ready {
            let _ = gpu_worker.ready().unwrap();
            assert!(web_time::Instant::now() < wait_ready, "timed out waiting for GPU worker startup");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        gpu_worker.set_navigator(Some(target_a)).unwrap();

        let render_overview = |worker: &mut RenderWorker, doc: &layer_core::Document, min_revision: u64, expected_extent: [u32; 2]| {
            let extent = doc.composition().size;
            let view = ViewState { width_px: 128, height_px: 128, document_to_surface: [0.05, 0., 0., 0.05, 0., 0.] };
            let deadline = web_time::Instant::now() + std::time::Duration::from_secs(15);
            let mut sent = false;
            loop {
                let _ = worker.ready().unwrap();
                let _ = worker.grant_ready_chrome().unwrap();
                if let Some(published) = worker.navigator_handle().lock().unwrap().clone()
                    && published.revision > min_revision
                    && published.document_extent == expected_extent
                {
                    return published;
                }
                let needs_frame = !sent || worker.next_frame() == layer_render::FrameDemand::Work;
                if needs_frame && worker.submit_open() && worker.can_submit() {
                    worker
                        .submit(FramePacket {
                            time_seconds: 0.0,
                            view,
                            document_extent: extent,
                            scene: doc.scene(),
                            inspect_mask: None,
                            selection_overlays: None,
                            dabs: &[],
                            dab_batches: &[],
                            restore_rasters: &[],
                            stamp_publication: None,
                            reset_layers: !sent,
                            commit_rasters: true,
                            composite_all: true,
                            blend_space: Default::default(),
                        })
                        .unwrap();
                    sent = true;
                }
                assert!(
                    web_time::Instant::now() < deadline,
                    "timed out waiting for Navigator overview at extent {expected_extent:?}"
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };

        let pub_wide = render_overview(&mut gpu_worker, owner.session().engine().document(), 0, [1600, 800]);
        assert_eq!([pub_wide.texture.width(), pub_wide.texture.height()], [160, 80]);
        *owner.session().engine().backend().navigator_handle().lock().unwrap() = Some(pub_wide.clone());
        owner.turn();
        let consumed_wide = owner.runtime().host_textures.latest();
        assert!(consumed_wide.iter().any(|t| t.texture == pub_wide.texture));

        owner.dispatch(UiAction::Invoke { command: CommandId::Crop });
        owner.dispatch(UiAction::Invoke { command: CommandId::CropRatioSixteenNine });
        owner.dispatch(UiAction::Invoke { command: CommandId::CropSwapOrientation });
        owner.dispatch(UiAction::Invoke { command: CommandId::Pencil });
        owner.turn();
        let cropped = owner.session().engine().document().composition().size;
        assert!(cropped[1] > cropped[0], "A must be cropped to a tall portrait canvas: {cropped:?}");

        let pub_tall = render_overview(&mut gpu_worker, owner.session().engine().document(), pub_wide.revision, cropped);
        assert_eq!([pub_tall.texture.width(), pub_tall.texture.height()], [160, 80]);
        assert_ne!(
            pub_tall.texture,
            pub_wide.texture,
            "rendering cropped extent {cropped:?} at unchanged 160x80 target size must allocate a fresh GPU texture instead of overwriting wide A's retained texture in place"
        );
        *owner.session().engine().backend().navigator_handle().lock().unwrap() = Some(pub_tall.clone());

        owner.send(OwnerMsg::SelectDrawingTab(tab_b));
        owner.turn();
        assert_eq!(
            owner.runtime().snapshot.navigator_handoff,
            Some(NavigatorHandoff {
                texture_id: navigator_stand_in_texture_id(gen_a),
                document_size: [1600, 800],
            }),
            "switching tabs before syncing the cropped overview must retain wide A's [1600, 800] extent, not the cropped {cropped:?}"
        );
        let during_b = owner.runtime().host_textures.latest();
        assert_eq!(during_b.len(), 1);
        assert_eq!(during_b[0].id, navigator_stand_in_texture_id(gen_a));
        assert_eq!(during_b[0].texture, pub_wide.texture);
        assert_ne!(during_b[0].texture, pub_tall.texture);
        drop(gpu_worker.stop());
    }

    struct RecordingContentSink {
        inner: crate::capy_app::CapyContentSink,
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
    }

    impl ctk_runtime::router::ContentEventSink for RecordingContentSink {
        fn on_content_event(&self, event: ctk_runtime::router::RoutedContentEvent) {
            use ctk::PointerPhase;
            use ctk_runtime::router::RoutedContentEvent as E;
            let mut log = self.events.lock().unwrap();
            match &event {
                E::Touch(items) => {
                    for item in items {
                        log.push(match item.phase {
                            PointerPhase::Down => "touch_down",
                            PointerPhase::Move => "touch_move",
                            PointerPhase::Up => "touch_up",
                            PointerPhase::Cancel => "touch_cancel",
                            PointerPhase::Leave => "touch_leave",
                        });
                    }
                }
                E::Pointer { phase, .. } => {
                    log.push(match phase {
                        PointerPhase::Cancel => "pointer_cancel",
                        _ => "pointer",
                    });
                }
                E::Blur => log.push("blur"),
                E::Contact { .. } => log.push("contact"),
                _ => {}
            }
            drop(log);
            self.inner.on_content_event(event);
        }
    }

    struct PhoneRouterHarness {
        owner: super::fixture::OwnerFixture,
        shared: Arc<ctk_runtime::state::SharedState<layer_ui::UiSnapshot>>,
        ui_tx: CapyUiSender,
        comp_rx: mpsc::Receiver<CompMsg>,
        _ui: Box<dyn ctk_runtime::platform::ShellJoin>,
        router: ctk_runtime::router::InputRouter,
        sink: Arc<dyn ctk_runtime::router::ContentEventSink>,
        owner_events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        web_batch: bool,
        size: [u32; 2],
        pen_norm: content_input::ContactNormalizer,
        pen_device: Arc<content_input::InputDevice>,
        content_touches: usize,
    }

    impl PhoneRouterHarness {
        fn new(web_batch: bool, size: [u32; 2]) -> Self {
            let owner = if web_batch {
                super::fixture::OwnerFixture::web_phone(size)
            } else {
                super::fixture::OwnerFixture::phone_device(size, Default::default())
            };
            Self::from_owner(web_batch, size, owner)
        }

        fn with_gallery(web_batch: bool, size: [u32; 2], storage: layer_host::StorageRoots) -> Self {
            let mut owner = super::fixture::OwnerFixture::phone_with_storage(web_batch, size, storage);
            owner.turn();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            owner.worker.show_drawing();
            owner.report_launch_presented();
            assert!(settle_until(&mut owner, |o| o.runtime().gallery.is_enabled()
                && !o.runtime().session.workspace_read_only()
                && o.runtime().workspaces.as_ref().is_some_and(|w| w.view.ready)));
            if owner.runtime().gallery.state.screen != layer_ui::ScreenMode::Canvas {
                owner.dispatch(UiAction::Gallery { action: layer_ui::GalleryAction::CreateQuick { preset: None } });
                assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == layer_ui::ScreenMode::Canvas));
            }
            Self::from_owner(web_batch, size, owner)
        }

        fn from_owner(web_batch: bool, size: [u32; 2], mut owner: super::fixture::OwnerFixture) -> Self {
            use crate::capy_app::{CapyActionSink, CapyChrome, CapyContentSink, CapyCtkApp};
            use ctk_runtime::router::{ContentEventSink, InputRouter};
            use ctk_runtime::state::{ShellLayout, ShellUiSender, SurfaceConfigure};
            struct Quiet;
            impl ctk_runtime::platform::LoopWaker for Quiet { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
            impl ctk_runtime::platform::AccessibilityPlatform for Quiet {
                fn is_active(&self) -> bool { false }
                fn set_focused(&mut self, _: bool) {}
                fn set_root_bounds(&mut self, _: f64, _: f64) {}
                fn update_tree(&mut self, _: accesskit::TreeUpdate) {}
            }
            impl ctk_runtime::platform::ShellHandle for Quiet { fn send(&self, _: ShellCmd) {} fn stop(&self) {} }

            for _ in 0..3 {
                owner.turn();
                owner.report_launch_presented();
            }
            owner.turn();
            owner.dispatch(UiAction::SystemMotionChanged { reduced: true });
            owner.turn();

            let shared = Arc::new(ctk_runtime::state::SharedState::<layer_ui::UiSnapshot>::with_clock(owner.clock.clone()));
            shared.shell.layout.store(Arc::new(ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical(size),
                configured: true,
                ..Default::default()
            }));
            let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
            let (comp_tx, comp_rx) = mpsc::channel();
            let ui = ctk_runtime::ui::start_ui_loop(
                ui_slot,
                CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner.sender(), Arc::new(CapyChrome::default())),
                Arc::clone(&shared),
                ui_tx.clone(),
                ui_rx,
                CompSender::new(comp_tx, Arc::new(Quiet)),
                Box::new(|_, _, _| Box::new(Quiet)),
                Arc::new(CapyActionSink::new(owner.sender())),
                Arc::new(Quiet),
                Arc::new(ctk_runtime::services::UnsupportedServices::default()),
            ).unwrap();
            ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();
            let router = InputRouter::new(
                shared.runtime_core(),
                CompSender::new(mpsc::channel().0, Arc::new(Quiet)),
                ShellUiSender::from_ui_tx(ui_tx.clone()),
            );
            let owner_events = Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink: Arc<dyn ContentEventSink> = Arc::new(RecordingContentSink {
                inner: CapyContentSink::new(owner.sender(), Arc::new(crate::capy_app::wayland_pen_device_info)),
                events: Arc::clone(&owner_events),
            });
            let pen_device = Arc::new(content_input::InputDevice {
                id: 99,
                class: content_input::DeviceClass::Pen,
                identity: content_input::DeviceIdentity {
                    vendor: Some(1), product: Some(2), name: "Pen".into(), serial: 0, hardware_id: 0, os_key: None,
                },
                axes: content_input::Axes::PRESSURE,
                features: content_input::DeviceFeatures::HOVER,
                buttons: 1,
                tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
            });
            let mut h = Self {
                owner,
                shared,
                ui_tx,
                comp_rx,
                _ui: ui,
                router,
                sink,
                owner_events,
                web_batch,
                size,
                pen_norm: content_input::ContactNormalizer::new(),
                pen_device,
                content_touches: 0,
            };
            h.owner.settle(32);
            h.settle();
            h
        }

        fn take_owner_events(&self) -> Vec<&'static str> {
            std::mem::take(&mut *self.owner_events.lock().unwrap())
        }

        fn set_finger_drawing(&mut self, choice: u32) {
            self.owner.dispatch(UiAction::Preferences {
                action: layer_ui::PreferenceAction::Edit {
                    id: layer_ui::PreferenceId::FingerDrawing,
                    value: layer_ui::PreferenceValue::Choice(choice),
                },
            });
            self.settle();
        }

        fn set_touch_policy(&mut self, slop: f32, hold_ms: u32) {
            let policy = ctk::GesturePolicy { slop, hold_ms, ..ctk::GesturePolicy::logical(1.0) };
            self.owner.app_mut().rt.session.set_touch_policy(layer_ui::TouchPolicy::from(policy)).unwrap();
            let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::GesturePolicy(policy), Delivery::Inline));
            self.settle();
        }

        fn present_step(&mut self) -> Option<u64> {
            self.owner.turn();
            for message in self.owner.ui.try_iter() {
                let _ = self.ui_tx.send(message);
            }
            let (tx, rx) = mpsc::channel();
            self.ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(std::time::Duration::from_secs(5)).expect("ui sync");
            while let Ok(message) = self.comp_rx.try_recv() {
                if let CompMsg::Scene { frame, .. } = message {
                    let seq = frame.scene_seq;
                    self.shared.ui.present_frame(&frame);
                    let _ = self.ui_tx.send(UiMsg::ScenePresented { scene_seq: seq });
                    return Some(seq);
                }
            }
            None
        }

        fn present_next(&mut self) -> u64 {
            assert!(
                self.owner.ui.try_recv().is_err(),
                "stale owner UI message waiting before present_next",
            );
            let before = self.shared.ui.presented_scene_seq();
            let seq = self.present_step().unwrap_or_else(|| panic!("expected ScenePresented after seq {before}"));
            assert_eq!(seq, before + 1, "expected ScenePresented seq {}, got {seq}", before + 1);
            seq
        }

        fn settle(&mut self) {
            for _ in 0..8 {
                let mut forwarded = false;
                self.owner.turn();
                for message in self.owner.ui.try_iter() {
                    let _ = self.ui_tx.send(message);
                    forwarded = true;
                }
                let (tx, rx) = mpsc::channel();
                self.ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
                rx.recv_timeout(std::time::Duration::from_secs(5)).expect("ui sync");
                let mut presented = false;
                while let Ok(message) = self.comp_rx.try_recv() {
                    if let CompMsg::Scene { frame, .. } = message {
                        self.shared.ui.present_frame(&frame);
                        let _ = self.ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq });
                        presented = true;
                    }
                }
                if !forwarded && !presented {
                    return;
                }
            }
            panic!("PhoneRouterHarness did not become idle within 8 turns");
        }

        fn open_panel(&mut self, panel: layer_ui::Panel) -> ctk_scene::Rect {
            self.owner.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::Panel { panel } });
            self.present_next();
            assert!(self.drawer_open(), "panel {panel:?} must be open on its first presentation");
            self.shared.ui.presented_hits().regions.edge_candidate().expect("panel edge").sheet_rect
        }

        fn open_brush_settings(&mut self) -> ctk_scene::Rect {
            self.owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditBrush });
            self.present_next();
            self.shared.ui.presented_hits().regions.edge_candidate().expect("Brush Settings edge").sheet_rect
        }

        fn dismiss_sheet(&mut self) {
            self.owner.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::DismissSheet { sheet: None } });
            self.present_next();
            assert!(!self.drawer_open(), "sheet must close on its first presentation");
            assert!(self.shared.ui.presented_hits().regions.edge_candidate().is_none(), "edge candidate must clear on dismiss");
        }

        fn send_pen_hover_leave(&mut self, pt: [f32; 2]) {
            use ctk_runtime::router::{ContactInput, RouterInput};
            let at_ns = self.owner.clock.now_ns();
            let sample = content_input::Sample { position: pt, pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2, time_ns: at_ns, phase: PenPhase::Hover, estimate: None };
            let meta = content_input::BatchMeta::new(Arc::clone(&self.pen_device), 99, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, at_ns);
            for batch in self.pen_norm.normalize_real(meta, &[sample]) {
                let _ = self.route(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: Default::default(), press_grant: None }));
            }
            let _ = self.route(RouterInput::ContactLeave { contact: 99, time_ns: at_ns + 10_000_000 });
        }

        fn query(&self, target: layer_ui_app::TargetQuery) -> Option<ctk_scene::Rect> {
            let (tx, rx) = mpsc::channel();
            self.ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(target, tx), Delivery::BeforeRender)).unwrap();
            rx.recv_timeout(std::time::Duration::from_secs(5)).expect("query")
        }

        fn route(&mut self, input: ctk_runtime::router::RouterInput) -> Vec<ctk_runtime::router::ContentTouch> {
            use ctk_runtime::router::{RouterAction, dispatch_content_action};
            let mut emitted = Vec::new();
            let sink = &self.sink;
            let counter = &mut self.content_touches;
            self.router.handle(input, |action| {
                if let RouterAction::ContentTouch(items) = &action {
                    *counter += items.len();
                    emitted.extend_from_slice(items);
                }
                dispatch_content_action(Some(sink), action);
            });
            emitted
        }

        fn send_touch_at(
            &mut self,
            contacts: &[(i32, ctk::PointerPhase, [f32; 2])],
            at_ns: u64,
            settle: bool,
        ) -> Vec<ctk_runtime::router::ContentTouch> {
            use ctk_runtime::router::{InputTimestamp, RouterInput, TouchInput};
            let mut emitted = Vec::new();
            if self.web_batch {
                for &(slot, phase, p) in contacts {
                    emitted.extend(self.route(RouterInput::TouchSample {
                        scale: 1.0,
                        contact: TouchInput { slot, phase, position_logical: Some(p), press_grant: None, time: InputTimestamp::same(at_ns) },
                    }));
                }
                emitted.extend(self.route(RouterInput::TouchFrame));
            } else {
                let batch = contacts.iter().map(|&(slot, phase, p)| TouchInput {
                    slot, phase, position_logical: Some(p), press_grant: None, time: InputTimestamp::same(at_ns),
                }).collect();
                emitted.extend(self.route(RouterInput::Touch { scale: 1.0, contacts: batch }));
            }
            if settle {
                self.settle();
            }
            emitted
        }

        fn send_touch(&mut self, contacts: &[(i32, ctk::PointerPhase, [f32; 2])]) -> Vec<ctk_runtime::router::ContentTouch> {
            self.owner.clock.advance_ms(16);
            let at_ns = self.owner.clock.now_ns();
            self.send_touch_at(contacts, at_ns, true)
        }

        fn send_pen(&mut self, phase: PenPhase, pt: [f32; 2], pressure: f32) -> Option<(PenPhase, [f32; 2])> {
            use ctk_runtime::router::{ContactInput, RouterAction, RouterInput, dispatch_content_action};
            self.owner.clock.advance_ms(8);
            let at_ns = self.owner.clock.now_ns();
            let sample = content_input::Sample { position: pt, pressure, tilt: [0.0; 2], twist: 0.0, distance: 0.0, time_ns: at_ns, phase, estimate: None };
            let meta = content_input::BatchMeta::new(Arc::clone(&self.pen_device), 99, content_input::ToolKind::Pen, content_input::SampleFlags::PRIMARY, at_ns);
            let mut first = None;
            let batches = self.pen_norm.normalize_real(meta, &[sample]);
            let sink = &self.sink;
            for batch in batches {
                self.router.handle(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: Default::default(), press_grant: None }), |a| {
                    if let RouterAction::ContentContact { batch, .. } = &a && first.is_none() {
                        let s = batch.first();
                        first = Some((s.phase, s.position));
                    }
                    dispatch_content_action(Some(sink), a);
                });
            }
            self.settle();
            first
        }

        fn drawer_open(&self) -> bool {
            self.owner.session().state().customization.drawer.is_some()
        }
    }

    #[test]
    fn phone_and_web_outside_drawer_routing_d1_d2_d3_and_pen_contract() {
        use layer_ui::{CommandId, Panel, StrokeLifecycle};

        for (web_batch, mode_choice, landscape) in [
            (false, 1u32, false),
            (false, 0u32, false),
            (true, 1u32, false),
            (true, 0u32, true),
        ] {
            let label = format!("web={web_batch} mode={mode_choice} landscape={landscape}");
            let size = if landscape { [844u32, 390] } else { [390u32, 844] };
            let mut h = PhoneRouterHarness::new(web_batch, size);
            h.set_finger_drawing(mode_choice);
            assert!(h.owner.session().finger_drawing(), "{label}: finger drawing must be active");

            let sheet = h.open_panel(Panel::Color);
            let strip_pt = if landscape { [sheet.x - 12.0, sheet.y + sheet.height * 0.5] } else { [sheet.x + 40.0, sheet.y - 12.0] };
            let closing_mid = if landscape { [strip_pt[0] + 60.0, strip_pt[1]] } else { [strip_pt[0], strip_pt[1] + 60.0] };
            let closing_past_zero = if landscape { [size[0] as f32 - 2.0, strip_pt[1]] } else { [strip_pt[0], size[1] as f32 - 2.0] };
            let rev_before = h.owner.runtime().query().document_revision;
            let undo_before = h.owner.session().command(CommandId::Undo).enabled;

            h.send_touch(&[(0, ctk::PointerPhase::Down, strip_pt)]);
            assert!(h.drawer_open(), "{label}: outside strip Down leaves drawer open");
            assert_eq!(h.owner.session().stroke_lifecycle(), StrokeLifecycle::Idle, "{label}: no stroke held on pending Down");
            assert_eq!(h.owner.runtime().query().document_revision, rev_before, "{label}: document untouched on pending Down");

            h.send_touch(&[(0, ctk::PointerPhase::Move, closing_mid)]);
            h.send_touch(&[(0, ctk::PointerPhase::Move, closing_past_zero)]);
            h.send_touch(&[(0, ctk::PointerPhase::Up, closing_past_zero)]);
            h.settle();
            assert!(!h.drawer_open(), "{label}: closing drag to release dismisses drawer");
            assert_eq!(h.owner.session().stroke_lifecycle(), StrokeLifecycle::Idle, "{label}: no stroke after closing drag");
            assert_eq!(h.owner.runtime().query().document_revision, rev_before, "{label}: closing drag leaves document untouched");
            assert_eq!(h.owner.session().command(CommandId::Undo).enabled, undo_before, "{label}: undo unchanged");

            let far_start = if landscape { [240.0, 200.0] } else { [195.0, 260.0] };
            let far_end = [far_start[0] + 80.0, far_start[1] + 40.0];
            h.send_touch(&[(1, ctk::PointerPhase::Down, far_start)]);
            h.send_touch(&[(1, ctk::PointerPhase::Move, far_end)]);
            h.send_touch(&[(1, ctk::PointerPhase::Up, far_end)]);
            h.owner.settle(32);
            h.settle();
            assert!(h.owner.runtime().query().document_revision > rev_before, "{label}: fresh far-canvas stroke paints after drawer closes");

            let _ = h.open_panel(Panel::Color);
            let rev_d1 = h.owner.runtime().query().document_revision;
            h.send_touch(&[(2, ctk::PointerPhase::Down, far_start)]);
            assert!(h.drawer_open(), "{label}: far outside Down waits for chord window");
            h.send_touch(&[(2, ctk::PointerPhase::Move, far_end)]);
            h.send_touch(&[(2, ctk::PointerPhase::Up, far_end)]);
            h.settle();
            assert!(!h.drawer_open(), "{label}: far outside finger drag closes drawer");
            assert_eq!(h.owner.runtime().query().document_revision, rev_d1, "{label}: far outside finger drag does not paint (D1)");

            let _ = h.open_panel(Panel::Color);
            let cam_before = h.owner.session().camera().clone();
            let rev_d3 = h.owner.runtime().query().document_revision;
            h.send_touch(&[(3, ctk::PointerPhase::Down, far_start)]);
            h.send_touch(&[(4, ctk::PointerPhase::Down, [far_start[0] + 60.0, far_start[1]])]);
            h.send_touch(&[
                (3, ctk::PointerPhase::Move, [far_start[0] - 40.0, far_start[1]]),
                (4, ctk::PointerPhase::Move, [far_start[0] + 120.0, far_start[1]]),
            ]);
            h.send_touch(&[
                (3, ctk::PointerPhase::Up, [far_start[0] - 40.0, far_start[1]]),
                (4, ctk::PointerPhase::Up, [far_start[0] + 120.0, far_start[1]]),
            ]);
            assert!(h.drawer_open(), "{label}: two-finger pinch keeps drawer open (D3)");
            assert!((h.owner.session().camera().zoom - cam_before.zoom).abs() > 0.02, "{label}: two-finger pinch zooms canvas");
            assert_eq!(h.owner.runtime().query().document_revision, rev_d3, "{label}: two-finger pinch never paints");

            let cam_pan_before = h.owner.session().camera().clone();
            h.send_touch(&[(5, ctk::PointerPhase::Down, far_start)]);
            h.send_touch(&[(6, ctk::PointerPhase::Down, [far_start[0] + 50.0, far_start[1]])]);
            h.send_touch(&[
                (5, ctk::PointerPhase::Move, [far_start[0] + 45.0, far_start[1] + 20.0]),
                (6, ctk::PointerPhase::Move, [far_start[0] + 95.0, far_start[1] + 20.0]),
            ]);
            h.send_touch(&[
                (5, ctk::PointerPhase::Up, [far_start[0] + 45.0, far_start[1] + 20.0]),
                (6, ctk::PointerPhase::Up, [far_start[0] + 95.0, far_start[1] + 20.0]),
            ]);
            assert!(h.drawer_open(), "{label}: two-finger pan keeps drawer open (D3)");
            assert_ne!(h.owner.session().camera().translation, cam_pan_before.translation, "{label}: two-finger pan moves camera");
            assert_eq!(h.owner.runtime().query().document_revision, rev_d3, "{label}: two-finger pan never paints");

            h.owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } });
            h.settle();
            let layers_before_undo = h.owner.session().state().layers.len();
            h.send_touch(&[(7, ctk::PointerPhase::Down, far_start)]);
            h.send_touch(&[(8, ctk::PointerPhase::Down, [far_start[0] + 50.0, far_start[1]])]);
            h.send_touch(&[(7, ctk::PointerPhase::Up, far_start), (8, ctk::PointerPhase::Up, [far_start[0] + 50.0, far_start[1]])]);
            assert!(h.drawer_open(), "{label}: two-finger tap Undo keeps drawer open (D3)");
            assert_eq!(h.owner.session().state().layers.len(), layers_before_undo - 1, "{label}: two-finger tap Undo executes Undo");

            h.owner.report_launch_presented();
            h.settle();
            h.owner.settle(32);
            assert!(h.owner.runtime().query().paint_ready, "{label}: worker must be paint-ready before pen stroke");

            let rev_pen = h.owner.runtime().query().document_revision;
            let mut first_pen_sample = None;
            let mut active_on_down = false;
            for (phase, pt, pressure) in [(PenPhase::Down, far_start, 0.7), (PenPhase::Move, far_end, 0.7), (PenPhase::Up, far_end, 0.0)] {
                let sample = h.send_pen(phase, pt, pressure);
                if first_pen_sample.is_none() {
                    first_pen_sample = sample;
                }
                if phase == PenPhase::Down {
                    active_on_down = h.owner.session().stroke_lifecycle() != StrokeLifecycle::Idle
                        || h.owner.session().engine().has_active_stroke();
                }
            }
            h.owner.settle(32);
            h.settle();
            let q = h.owner.runtime().query();
            assert!(!h.drawer_open(), "{label}: pen stroke outside drawer closes it");
            assert_eq!(first_pen_sample, Some((PenPhase::Down, far_start)), "{label}: pen stroke routes from its first Down sample");
            assert!(active_on_down, "{label}: pen Down immediately begins the stroke while closing drawer");
            assert!(h.owner.session().state().settings.pen_seen, "{label}: pen stroke admitted");
            assert!(q.document_revision > rev_pen, "{label}: pen stroke draws from its first sample");

            h.set_finger_drawing(3);
            h.settle();
            assert!(!h.owner.session().finger_drawing(), "{label}: drawing Off active");
            let _ = h.open_panel(Panel::Color);
            let cam_off = h.owner.session().camera().clone();
            let rev_off = h.owner.runtime().query().document_revision;
            h.send_touch(&[(20, ctk::PointerPhase::Down, far_start)]);
            h.send_touch(&[(21, ctk::PointerPhase::Down, [far_start[0] + 50.0, far_start[1]])]);
            h.send_touch(&[
                (20, ctk::PointerPhase::Move, [far_start[0] - 35.0, far_start[1]]),
                (21, ctk::PointerPhase::Move, [far_start[0] + 105.0, far_start[1]]),
            ]);
            h.send_touch(&[
                (20, ctk::PointerPhase::Up, [far_start[0] - 35.0, far_start[1]]),
                (21, ctk::PointerPhase::Up, [far_start[0] + 105.0, far_start[1]]),
            ]);
            assert!(h.drawer_open(), "{label}: drawing Off pinch keeps drawer open (D3)");
            assert!((h.owner.session().camera().zoom - cam_off.zoom).abs() > 0.02, "{label}: drawing Off pinch zooms");
            assert_eq!(h.owner.runtime().query().document_revision, rev_off, "{label}: drawing Off pinch never paints");
            let cam_pan_off = h.owner.session().camera().clone();
            h.send_touch(&[(22, ctk::PointerPhase::Down, far_start)]);
            h.send_touch(&[(23, ctk::PointerPhase::Down, [far_start[0] + 50.0, far_start[1]])]);
            h.send_touch(&[
                (22, ctk::PointerPhase::Move, [far_start[0] + 40.0, far_start[1] + 20.0]),
                (23, ctk::PointerPhase::Move, [far_start[0] + 90.0, far_start[1] + 20.0]),
            ]);
            h.send_touch(&[
                (22, ctk::PointerPhase::Up, [far_start[0] + 40.0, far_start[1] + 20.0]),
                (23, ctk::PointerPhase::Up, [far_start[0] + 90.0, far_start[1] + 20.0]),
            ]);
            assert!(h.drawer_open(), "{label}: drawing Off two-finger pan keeps drawer open (D3)");
            assert_ne!(h.owner.session().camera().translation, cam_pan_off.translation, "{label}: drawing Off two-finger pan moves camera");
            h.owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } });
            h.settle();
            let layers_off = h.owner.session().state().layers.len();
            h.send_touch(&[(24, ctk::PointerPhase::Down, far_start)]);
            h.send_touch(&[(25, ctk::PointerPhase::Down, [far_start[0] + 50.0, far_start[1]])]);
            h.send_touch(&[(24, ctk::PointerPhase::Up, far_start), (25, ctk::PointerPhase::Up, [far_start[0] + 50.0, far_start[1]])]);
            assert!(h.drawer_open(), "{label}: drawing Off two-finger tap Undo keeps drawer open (D3)");
            assert_eq!(h.owner.session().state().layers.len(), layers_off - 1, "{label}: drawing Off two-finger tap Undo executes Undo");
        }
    }

    #[test]
    fn a_finger_starting_beside_a_column_closes_it_through_the_router_in_every_finger_mode() {
        use ctk::PointerPhase::{Down, Move, Up};
        use layer_ui::{Axis, Edge, FingerDrawing};
        for (choice, mode) in FingerDrawing::ALL.into_iter().enumerate() {
            for side in [Edge::Left, Edge::Right] {
                let size = [1600, 1000];
                let mut h = PhoneRouterHarness::from_owner(false, size, super::fixture::OwnerFixture::new(size));
                h.set_finger_drawing(choice as u32);
                let before = h.owner.session().layout([1600., 1000.]);
                let canvas = before.work_area;
                let (edge, outward) = if side == Edge::Left { (canvas.x, -1.) } else { (canvas.x + canvas.width, 1.) };
                assert!(before.dividers.iter().any(|d| d.axis == Axis::Horizontal && d.owner_side == Some(side) && d.bounds.distance_to([edge, 500.]) < 1.));
                let column = before.groups.iter().find(|g| !g.floating && g.bounds.distance_to([edge + outward * 12., 500.]) < 1.).unwrap().id;
                let send = |h: &mut PhoneRouterHarness, phase, past: f32| {
                    h.owner.clock.advance_ms(16);
                    let now = h.owner.clock.now_ns();
                    h.send_touch_at(&[(1, phase, [edge + outward * past, 500.])], now, false);
                    h.owner.turn();
                };
                send(&mut h, Down, -20.);
                send(&mut h, Move, -6.);
                let painting = h.owner.session().engine().has_active_stroke();
                assert_eq!(painting, h.owner.session().finger_drawing(), "{mode:?} {side:?}: ink starts before the finger reaches the edge");
                for past in [12., 120., 300.] { send(&mut h, Move, past); }
                send(&mut h, Up, 300.);
                h.owner.settle(32);
                let session = h.owner.session();
                assert!(!session.layout([1600., 1000.]).groups.iter().any(|g| g.id == column), "{mode:?} {side:?}: the column closes");
                assert_eq!(session.engine().metrics().committed_strokes, 0, "{mode:?} {side:?}");
            }
        }
    }

    #[test]
    fn phone_outside_press_above_a_shrunk_properties_drawer_closes_it_without_painting() {
        use layer_ui::Panel;
        use layer_ui_app::TargetQuery;

        let mut h = PhoneRouterHarness::new(false, [411, 760]);
        h.set_finger_drawing(1);
        for _ in 0..6 {
            h.owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } });
        }
        h.settle();

        let layers_open = h.open_panel(Panel::Layers);
        let grip = [layers_open.x + layers_open.width * 0.5, layers_open.y + 8.0];
        h.send_touch(&[(0, ctk::PointerPhase::Down, grip)]);
        h.send_touch(&[(0, ctk::PointerPhase::Move, [grip[0], 180.0])]);
        h.send_touch(&[(0, ctk::PointerPhase::Up, [grip[0], 180.0])]);
        let layers_full = h.query(TargetQuery::Drawer).expect("expanded Layers drawer");
        assert!(layers_full.y < layers_open.y - 40.0, "Layers expanded to full: {layers_open:?} -> {layers_full:?}");

        let props_toggle = [layers_full.x + 100.0, layers_full.max_y() - 24.0];
        h.send_touch(&[(1, ctk::PointerPhase::Down, props_toggle)]);
        h.send_touch(&[(1, ctk::PointerPhase::Up, props_toggle)]);
        h.settle();
        assert_eq!(h.owner.session().state().customization.drawer.as_ref().and_then(|d| d.layer_properties), Some(true), "Layer properties page opened");
        let props_rect = h.query(TargetQuery::Drawer).expect("Layer properties drawer");
        assert!(props_rect.y > layers_full.y + 80.0, "Properties drawer shrank below full top: full={layers_full:?} props={props_rect:?}");

        let exposed_y = (layers_full.y + props_rect.y) * 0.5;
        let rev_before = h.owner.runtime().query().document_revision;
        h.send_touch(&[(2, ctk::PointerPhase::Down, [205.0, exposed_y])]);
        h.send_touch(&[(2, ctk::PointerPhase::Move, [205.0, exposed_y + 40.0])]);
        h.send_touch(&[(2, ctk::PointerPhase::Up, [205.0, exposed_y + 40.0])]);
        assert!(!h.drawer_open(), "outside press in canvas exposed above shrunk Properties drawer must close Layers drawer");
        assert_eq!(h.owner.runtime().query().document_revision, rev_before, "outside press closing shrunk Properties drawer must not paint (D1)");
    }

    #[test]
    fn phone_properties_list_expands_its_drawer_scrolls_and_closes_on_an_outside_press_or_color_tile() {
        use layer_ui::Panel;
        use layer_ui_app::TargetQuery;

        let mut h = PhoneRouterHarness::new(false, [411, 760]);
        h.set_finger_drawing(1);
        h.owner.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "levels".into() } });
        h.settle();
        let bw_open = h.open_panel(Panel::Layers);
        let bw_toggle = [bw_open.x + 100.0, bw_open.max_y() - 24.0];
        h.send_touch(&[(10, ctk::PointerPhase::Down, bw_toggle)]);
        h.send_touch(&[(10, ctk::PointerPhase::Up, bw_toggle)]);
        h.settle();
        assert_eq!(h.owner.session().state().customization.drawer.as_ref().and_then(|d| d.layer_properties), Some(true));
        let bw_props = h.query(TargetQuery::Drawer).expect("Levels Properties drawer");
        assert!(
            !h.shared.ui.presented_hits().scroll_offsets.is_empty(),
            "Levels Properties exposes a scroll area (props={bw_props:?}, title={}, controls={})",
            h.owner.session().state().layer_properties.title,
            h.owner.session().state().layer_properties.controls.len(),
        );
        let drag_list_up = |h: &mut PhoneRouterHarness, id: i32| {
            let rect = h.query(TargetQuery::Drawer).expect("Properties drawer");
            let (x, y) = (rect.x + 12.0, rect.y + rect.height * 0.7);
            h.send_touch(&[(id, ctk::PointerPhase::Down, [x, y])]);
            h.send_touch(&[(id, ctk::PointerPhase::Move, [x, y - 120.0])]);
            h.send_touch(&[(id, ctk::PointerPhase::Up, [x, y - 120.0])]);
            h.settle();
            h.query(TargetQuery::Drawer).expect("Properties drawer")
        };
        let bw_full = drag_list_up(&mut h, 11);
        assert!(
            bw_full.y < bw_props.y - 40.0 && h.shared.ui.presented_hits().scroll_offsets.iter().all(|s| s.offset_y <= 1.0),
            "dragging the Properties list up expands its drawer before the list scrolls: {bw_props:?} -> {bw_full:?}, scrolls {:?}",
            h.shared.ui.presented_hits().scroll_offsets,
        );
        drag_list_up(&mut h, 13);
        assert!(
            h.shared.ui.presented_hits().scroll_offsets.iter().any(|s| s.offset_y > 1.0),
            "Properties page scrolled before outside press: {:?}",
            h.shared.ui.presented_hits().scroll_offsets,
        );
        let bw_scrolled = h.query(TargetQuery::Drawer).expect("scrolled Properties drawer");
        let rev_scrolled = h.owner.runtime().query().document_revision;
        let outside_scrolled = [205.0, (bw_scrolled.y - 80.0).max(120.0)];
        h.send_touch(&[(12, ctk::PointerPhase::Down, outside_scrolled)]);
        h.send_touch(&[(12, ctk::PointerPhase::Move, [outside_scrolled[0], outside_scrolled[1] + 40.0])]);
        h.send_touch(&[(12, ctk::PointerPhase::Up, [outside_scrolled[0], outside_scrolled[1] + 40.0])]);
        assert!(!h.drawer_open(), "outside press above scrolled Properties drawer must close Layers drawer");
        assert_eq!(h.owner.runtime().query().document_revision, rev_scrolled, "outside press closing scrolled Properties drawer must not paint (D1)");

        let _ = h.open_panel(Panel::Layers);
        let color_tile = h.owner.session().phone_layout().expect("phone layout")
            .tiles.iter().enumerate()
            .find_map(|(i, b)| {
                h.owner.runtime().snapshot.phone_bar.as_deref()
                    .and_then(|bar| bar.tiles.get(i))
                    .filter(|t| matches!(t.kind, layer_ui::PhoneTileKind::Control(layer_ui::ToolbarControl::Color | layer_ui::ToolbarControl::Panel { panel: Panel::Color })))
                    .map(|_| [b.x + b.width * 0.5, b.y + b.height * 0.5])
            })
            .expect("Color tile in phone grid");
        h.send_touch(&[(3, ctk::PointerPhase::Down, color_tile)]);
        h.send_touch(&[(3, ctk::PointerPhase::Up, color_tile)]);
        assert!(
            h.owner.session().state().customization.drawer.as_ref().is_some_and(|d| d.is_color()),
            "tapping Color tile while Layers drawer is open must switch to Color in one tap",
        );
    }

    #[test]
    fn phone_fill_drawing_off_and_ui_captures_emit_zero_canvas_phases() {
        use layer_ui::{CommandId, Panel, StrokeLifecycle};
        use layer_ui_app::TargetQuery;

        let mut h = PhoneRouterHarness::new(false, [390, 844]);
        h.set_finger_drawing(3);
        h.owner.dispatch(UiAction::Invoke { command: CommandId::Fill });
        h.settle();
        assert!(!h.owner.session().finger_drawing());
        assert!(matches!(h.owner.session().state().layer_tools.tool, layer_ui::LayerCanvasTool::Region { fill: true, .. }));

        let sheet = h.open_panel(Panel::Color);
        let rev0 = h.owner.runtime().query().document_revision;

        let strip_pt = [sheet.x + 60.0, sheet.y - 12.0];
        h.send_touch(&[(0, ctk::PointerPhase::Down, strip_pt)]);
        assert_eq!(h.content_touches, 0, "pending edge Down with Fill + drawing Off emits zero canvas phases");
        assert!(h.drawer_open());
        assert_eq!(h.owner.session().stroke_lifecycle(), StrokeLifecycle::Idle);
        assert_eq!(h.owner.runtime().query().document_revision, rev0);
        h.send_touch(&[(0, ctk::PointerPhase::Up, strip_pt)]);
        assert_eq!(h.content_touches, 0, "tap in strip dismisses with zero canvas phases and zero fill");
        assert!(!h.drawer_open());
        assert_eq!(h.owner.runtime().query().document_revision, rev0);

        h.set_finger_drawing(1);
        h.owner.dispatch(UiAction::Invoke { command: CommandId::Brush });
        for _ in 0..8 {
            h.owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } });
        }
        h.settle();

        for (slot, x, y, dy) in [(10, 0.5, 8.0, -48.0), (11, 0.1, 1.0, 44.0), (12, 0.5, 90.0, -50.0), (13, 0.9, 24.0, 0.0)] {
            let sheet = match h.query(TargetQuery::Drawer) { Some(sheet) => sheet, None => h.open_panel(Panel::Layers) };
            let from = [sheet.x + sheet.width * x, sheet.y + y];
            let to = [from[0], from[1] + dy];
            h.send_touch(&[(slot, ctk::PointerPhase::Down, from)]);
            if from != to {
                h.send_touch(&[(slot, ctk::PointerPhase::Move, to)]);
            }
            h.send_touch(&[(slot, ctk::PointerPhase::Up, to)]);
            assert_eq!(h.content_touches, 0, "a drag by {dy} from {from:?} on the sheet at {sheet:?} emits no canvas phases");
        }
        assert_eq!(h.owner.session().engine().metrics().committed_strokes, 0);

        let sheet_c = h.open_panel(Panel::Color);
        let b_minus_1 = [sheet_c.x + 80.0, sheet_c.y - 1.0];
        h.send_touch(&[(30, ctk::PointerPhase::Down, b_minus_1)]);
        h.send_touch(&[(30, ctk::PointerPhase::Move, [b_minus_1[0], b_minus_1[1] + 50.0])]);
        h.send_touch(&[(31, ctk::PointerPhase::Down, [sheet_c.x + 120.0, sheet_c.y + 90.0])]);
        h.send_touch(&[(31, ctk::PointerPhase::Move, [sheet_c.x + 120.0, sheet_c.y + 30.0])]);
        h.send_touch(&[(31, ctk::PointerPhase::Up, [sheet_c.x + 120.0, sheet_c.y + 30.0])]);
        h.send_touch(&[(30, ctk::PointerPhase::Move, [b_minus_1[0], h.size[1] as f32 - 2.0])]);
        h.send_touch(&[(30, ctk::PointerPhase::Up, [b_minus_1[0], h.size[1] as f32 - 2.0])]);
        assert!(!h.drawer_open(), "original outside owner completes dismiss despite competing body drag");
        assert_eq!(h.content_touches, 0, "boundary -1 drag and competing body drag emit zero canvas phases");
        assert_eq!(h.owner.session().engine().metrics().committed_strokes, 0);

        let sheet_far = h.open_panel(Panel::Color);
        let rev_far = h.owner.runtime().query().document_revision;
        let past_reach = [sheet_far.x + 80.0, sheet_far.y - 50.0];
        h.send_touch(&[(40, ctk::PointerPhase::Down, past_reach)]);
        h.send_touch(&[(40, ctk::PointerPhase::Move, [past_reach[0], past_reach[1] + 40.0])]);
        h.send_touch(&[(40, ctk::PointerPhase::Up, [past_reach[0], past_reach[1] + 40.0])]);
        assert!(!h.drawer_open(), "drag past 36pt reach dismisses drawer per D1");
        assert_eq!(h.content_touches, 0, "drag past 36pt reach emits zero canvas phases per D1");
        assert_eq!(h.owner.runtime().query().document_revision, rev_far);
        assert_eq!(h.owner.session().engine().metrics().committed_strokes, 0);
    }

    #[test]
    fn routing_r1_invalidated_pending_contact_discards_without_replay_or_undo() {
        use layer_ui::Panel;

        for web_batch in [true, false] {
            let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
            h.set_finger_drawing(1);

            let sheet = h.open_brush_settings();
            let strip = [sheet.x + 48.0, sheet.y - 12.0];
            let rev0 = h.owner.runtime().query().document_revision;

            h.send_touch(&[(0, ctk::PointerPhase::Down, strip)]);
            h.dismiss_sheet();
            h.send_touch(&[(0, ctk::PointerPhase::Move, [strip[0], strip[1] + 60.0])]);
            h.send_touch(&[(0, ctk::PointerPhase::Up, [strip[0], strip[1] + 60.0])]);
            assert_eq!(h.owner.runtime().query().document_revision, rev0, "web={web_batch}: dismissed standalone Brush Settings must not replay a stroke");
            assert_eq!(h.content_touches, 0, "web={web_batch}: invalidated pending edge emits zero canvas touches");

            h.owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } });
            h.owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } });
            h.settle();
            let layers_before = h.owner.session().state().layers.len();
            assert!(layers_before >= 3);

            for (case, in_strip) in [(0, true), (1, false)] {
                let color_sheet = h.open_panel(Panel::Color);
                let p1 = if in_strip { [48.0, color_sheet.y - 12.0] } else { [195.0, 220.0] };
                let rev_case = h.owner.runtime().query().document_revision;
                let s1 = 10 + case * 2;
                let s2 = s1 + 1;

                h.send_touch(&[(s1, ctk::PointerPhase::Down, p1)]);
                let _ = h.open_panel(Panel::Layers);
                h.send_touch(&[(s2, ctk::PointerPhase::Down, [250.0, 220.0])]);
                h.send_touch(&[(s1, ctk::PointerPhase::Up, p1), (s2, ctk::PointerPhase::Up, [250.0, 220.0])]);
                assert_eq!(h.owner.session().state().layers.len(), layers_before, "web={web_batch} in_strip={in_strip}: replaced sheet must not trigger Undo");
                assert_eq!(h.owner.runtime().query().document_revision, rev_case, "web={web_batch} in_strip={in_strip}: replaced sheet must not paint");
            }
        }
    }

    #[test]
    fn routing_r2_dismissal_preserves_visible_drawer_policy_before_redraw() {
        use layer_ui::Panel;

        for web_batch in [true, false] {
            let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
            h.set_finger_drawing(1);

            let sheet = h.open_panel(Panel::Color);
            let rev0 = h.owner.runtime().query().document_revision;
            h.owner.clock.advance_ms(16);
            let at_ns = h.owner.clock.now_ns();
            h.send_touch_at(&[
                (0, ctk::PointerPhase::Down, [195.0, 220.0]),
                (0, ctk::PointerPhase::Up, [195.0, 220.0]),
                (1, ctk::PointerPhase::Down, [48.0, sheet.y - 12.0]),
            ], at_ns, false);
            h.settle();
            h.send_touch(&[(1, ctk::PointerPhase::Move, [48.0, sheet.y + 48.0])]);
            h.send_touch(&[(1, ctk::PointerPhase::Up, [48.0, sheet.y + 48.0])]);
            h.owner.settle(32);
            assert_eq!(h.owner.runtime().query().document_revision, rev0, "web={web_batch}: strip press after tap in same frame must stay consumed");
            assert_eq!(h.content_touches, 0, "web={web_batch}: strip press after tap in same frame must emit zero canvas touches");

            let _ = h.open_panel(Panel::Color);
            let rev1 = h.owner.runtime().query().document_revision;
            h.owner.clock.advance_ms(16);
            let t1 = h.owner.clock.now_ns();
            h.send_touch_at(&[
                (2, ctk::PointerPhase::Down, [195.0, 220.0]),
                (2, ctk::PointerPhase::Up, [195.0, 220.0]),
            ], t1, false);
            h.owner.clock.advance_ms(16);
            let t2 = h.owner.clock.now_ns();
            h.send_touch_at(&[(3, ctk::PointerPhase::Down, [195.0, 220.0])], t2, false);
            h.owner.clock.advance_ms(16);
            let t3 = h.owner.clock.now_ns();
            h.send_touch_at(&[(3, ctk::PointerPhase::Move, [255.0, 260.0])], t3, false);
            h.owner.clock.advance_ms(16);
            let t4 = h.owner.clock.now_ns();
            h.send_touch_at(&[(3, ctk::PointerPhase::Up, [255.0, 260.0])], t4, true);
            assert_eq!(h.owner.runtime().query().document_revision, rev1, "web={web_batch}: second far drag before redraw must not paint");
        }
    }

    #[test]
    fn routing_r3_buffered_touch_sample_retains_press_snapshot_through_batch() {
        use ctk_runtime::router::{InputTimestamp, RouterInput, TouchInput};
        use layer_ui::Panel;

        let mut h = PhoneRouterHarness::new(true, [390, 844]);
        h.set_finger_drawing(1);
        let sheet = h.open_panel(Panel::Color);
        let strip = [48.0, sheet.y - 12.0];
        let rev0 = h.owner.runtime().query().document_revision;

        h.owner.clock.advance_ms(16);
        let t0 = h.owner.clock.now_ns();
        h.route(RouterInput::TouchSample {
            scale: 1.0,
            contact: TouchInput { slot: 0, phase: ctk::PointerPhase::Down, position_logical: Some(strip), press_grant: None, time: InputTimestamp::same(t0) },
        });
        h.dismiss_sheet();
        assert!(!h.drawer_open());

        h.route(RouterInput::TouchFrame);
        h.settle();
        h.send_touch(&[(0, ctk::PointerPhase::Move, [strip[0], strip[1] + 60.0])]);
        h.send_touch(&[(0, ctk::PointerPhase::Up, [strip[0], strip[1] + 60.0])]);
        h.owner.settle(32);
        assert_eq!(h.owner.runtime().query().document_revision, rev0, "buffered Down must classify against its press snapshot and not paint");
        assert_eq!(h.content_touches, 0, "buffered Down against Color strip must emit zero canvas touches");
        assert_eq!(h.shared.ui.presentation().1, h.shared.ui.presented_scene_seq(), "buffered Down must not leak a presentation pin");
    }

    #[test]
    fn routing_r4_window_focus_loss_cancels_pending_claimed_and_content_captures() {
        use ctk_runtime::router::{InputTimestamp, RouterInput};
        use layer_ui::Panel;
        use layer_ui_app::TargetQuery;

        for web_batch in [true, false] {
            let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
            h.set_finger_drawing(1);

            let sheet = h.open_panel(Panel::Color);
            let strip = [48.0, sheet.y - 12.0];
            let rev0 = h.owner.runtime().query().document_revision;

            h.send_touch(&[(0, ctk::PointerPhase::Down, strip)]);
            h.owner.clock.advance_ms(16);
            let blur_t = InputTimestamp::same(h.owner.clock.now_ns());
            assert!(h.route(RouterInput::WindowFocus { focused: false, scale: 1.0, time: blur_t }).is_empty());
            h.settle();
            h.send_touch(&[(0, ctk::PointerPhase::Up, strip)]);
            h.owner.settle(32);
            assert!(h.drawer_open(), "web={web_batch}: stray Up after WindowFocus(false) on pending strip must leave Color open");
            assert_eq!(h.owner.runtime().query().document_revision, rev0);

            h.owner.clock.advance_ms(16);
            h.route(RouterInput::WindowFocus { focused: true, scale: 1.0, time: InputTimestamp::same(h.owner.clock.now_ns()) });
            h.settle();
            let sheet_before = h.query(TargetQuery::Drawer).expect("Color before claimed drag");
            let strip2 = [48.0, sheet_before.y - 12.0];
            h.send_touch(&[(1, ctk::PointerPhase::Down, strip2)]);
            h.send_touch(&[(1, ctk::PointerPhase::Move, [strip2[0], strip2[1] + 40.0])]);
            let dragged = h.query(TargetQuery::Drawer).expect("Color during claimed drag");
            assert!(dragged.y > sheet_before.y + 10.0, "web={web_batch}: strip drag claimed Color");
            h.owner.clock.advance_ms(16);
            h.route(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(h.owner.clock.now_ns()) });
            h.settle();
            h.send_touch(&[(1, ctk::PointerPhase::Move, [strip2[0], 842.0])]);
            h.send_touch(&[(1, ctk::PointerPhase::Up, [strip2[0], 842.0])]);
            h.settle();
            assert!(h.drawer_open(), "web={web_batch}: WindowFocus(false) cancels claimed drag so stray Move/Up cannot dismiss Color");

            h.owner.clock.advance_ms(16);
            h.route(RouterInput::WindowFocus { focused: true, scale: 1.0, time: InputTimestamp::same(h.owner.clock.now_ns()) });
            h.present_next();
            assert!(
                h.drawer_open() && h.shared.ui.presented_hits().regions.edge_candidate().is_some(),
                "web={web_batch}: focus-regain frame keeps Color open with its edge",
            );
            h.dismiss_sheet();
            let down = h.send_touch(&[(2, ctk::PointerPhase::Down, [195.0, 260.0])]);
            assert_eq!(down.len(), 1);
            let _ = h.send_touch(&[(2, ctk::PointerPhase::Move, [255.0, 300.0])]);
            assert!(h.owner.session().engine().has_active_stroke(), "web={web_batch}: active canvas stroke started before blur");
            let _ = h.take_owner_events();
            h.owner.clock.advance_ms(16);
            let cancelled = h.route(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(h.owner.clock.now_ns()) });
            assert_eq!(cancelled.len(), 1, "web={web_batch}: WindowFocus(false) emits exactly one ContentTouch Cancel");
            assert_eq!(cancelled[0].phase, ctk::PointerPhase::Cancel);
            assert_eq!(cancelled[0].id, down[0].id);
            assert_eq!(
                h.take_owner_events(),
                vec!["touch_cancel", "blur"],
                "web={web_batch}: owner channel must receive Touch(Cancel) strictly before Blur",
            );
            h.owner.turn();
            assert!(!h.owner.runtime().has_live_content_touch(), "web={web_batch}: live content touch ended before Blur");
            assert!(!h.owner.session().engine().has_active_stroke(), "web={web_batch}: ContentTouch Cancel ends active stroke before UiInput::Blur runs");
            h.settle();
            h.owner.settle(32);
            assert!(!h.owner.session().engine().has_active_stroke(), "web={web_batch}: UiInput::Blur after ContentTouch Cancel stays cleanly idempotent");
            let rev_after_blur = h.owner.runtime().query().document_revision;
            assert!(h.send_touch(&[(2, ctk::PointerPhase::Move, [280.0, 320.0])]).is_empty());
            assert!(h.send_touch(&[(2, ctk::PointerPhase::Up, [280.0, 320.0])]).is_empty());
            h.owner.settle(32);
            assert_eq!(h.owner.runtime().query().document_revision, rev_after_blur, "web={web_batch}: stray Move/Up after blur must not modify document");
        }
    }

    #[test]
    fn routing_r6_pending_hold_resolves_at_hold_deadline_without_motion_or_up() {
        use ctk_runtime::router::RouterInput;
        use layer_ui::{DrawerPicker, EffectAction, Panel, PhoneAction};

        for web_batch in [true, false] {
            let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
            h.set_finger_drawing(1);
            h.set_touch_policy(8.0, 2_500);

            let sheet = h.open_brush_settings();
            let strip = [48.0, sheet.y - 12.0];

            h.owner.clock.advance_ms(16);
            let down_ns = h.owner.clock.now_ns();
            assert!(h.send_touch_at(&[(0, ctk::PointerPhase::Down, strip)], down_ns, true).is_empty());
            let deadline = h.router.next_deadline_ns().expect("Brush Settings pending hold deadline");
            assert_eq!(deadline, down_ns + 2_500_000_000, "web={web_batch}: standalone Brush Settings must use resolved touch policy hold_ns");
            let wait_ms = deadline.saturating_sub(h.owner.clock.now_ns()).div_ceil(1_000_000);
            h.owner.clock.advance_ms(wait_ms);
            let replayed = h.route(RouterInput::Tick { time_ns: h.owner.clock.now_ns() });
            assert_eq!(replayed.len(), 1, "web={web_batch}: hold deadline replays Down without Move or Up");
            assert_eq!(replayed[0].phase, ctk::PointerPhase::Down);
            assert_eq!(replayed[0].time.event_ns, down_ns);
            h.settle();
            assert!(h.owner.session().color_picker_overlay().is_some(), "web={web_batch}: eyedropper loupe must open at hold deadline above Brush Settings");
            h.send_touch(&[(0, ctk::PointerPhase::Up, strip)]);
            h.dismiss_sheet();

            h.set_touch_policy(8.0, 400);
            h.owner.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } });
            h.present_next();
            assert!(h.drawer_open());
            assert!(h.shared.ui.presented_hits().regions.edge_candidate().is_some(), "web={web_batch}: Filters picker opening frame must publish edge");
            h.owner.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } });
            h.present_next();
            assert!(h.owner.session().has_filter_trial() && !h.drawer_open(), "web={web_batch}: picking filter closes Filters drawer");
            h.owner.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } });
            h.present_next();
            assert!(h.owner.session().has_filter_trial() && h.drawer_open());
            let fsheet = h.shared.ui.presented_hits().regions.edge_candidate().expect("Filters edge").sheet_rect;
            let fstrip = [48.0, fsheet.y - 12.0];
            h.owner.clock.advance_ms(16);
            let fdown_ns = h.owner.clock.now_ns();
            assert!(h.send_touch_at(&[(1, ctk::PointerPhase::Down, fstrip)], fdown_ns, true).is_empty());
            let fdeadline = h.router.next_deadline_ns().expect("Filters trial pending hold deadline");
            assert_eq!(fdeadline, fdown_ns + 400_000_000);
            let fwait_ms = fdeadline.saturating_sub(h.owner.clock.now_ns()).div_ceil(1_000_000);
            h.owner.clock.advance_ms(fwait_ms);
            let freplayed = h.route(RouterInput::Tick { time_ns: h.owner.clock.now_ns() });
            assert_eq!(freplayed.len(), 1, "web={web_batch}: Filters trial hold deadline replays Down without Move or Up");
            assert_eq!(freplayed[0].phase, ctk::PointerPhase::Down);
            assert_eq!(freplayed[0].time.event_ns, fdown_ns);
            h.settle();
            assert!(h.drawer_open(), "web={web_batch}: Filters drawer stays open until lift after hold pass-through");
            assert!(h.owner.session().has_filter_trial(), "web={web_batch}: Filters trial stays active after hold pass-through");
            let fmove = h.send_touch(&[(1, ctk::PointerPhase::Move, [fstrip[0], fstrip[1] - 20.0])]);
            assert_eq!(fmove.len(), 1, "web={web_batch}: contact resolved at Filters hold deadline streams straight to content");
            assert_eq!(fmove[0].phase, ctk::PointerPhase::Move);
            h.send_touch(&[(1, ctk::PointerPhase::Up, [fstrip[0], fstrip[1] - 20.0])]);
            assert!(!h.drawer_open(), "web={web_batch}: Filters drawer dismisses at lift after hold pass-through");
            assert!(h.owner.session().has_filter_trial(), "web={web_batch}: Filters trial stays active after lift");

            let mut h_color = PhoneRouterHarness::new(web_batch, [390, 844]);
            h_color.set_finger_drawing(1);
            let csheet = h_color.open_panel(Panel::Color);
            let hold_ns = h_color.shared.ui.presented_hits().regions.edge_candidate().expect("Color edge").hold_ns;
            h_color.owner.clock.advance_ms(16);
            let cdown_ns = h_color.owner.clock.now_ns();
            assert!(h_color.send_touch_at(&[(2, ctk::PointerPhase::Down, [48.0, csheet.y - 12.0])], cdown_ns, true).is_empty());
            assert_eq!(h_color.router.next_deadline_ns(), Some(cdown_ns + hold_ns), "web={web_batch}: consuming Color drawer schedules layout-pin expiry at hold_ns");
            let wait_ms = hold_ns.div_ceil(1_000_000);
            h_color.owner.clock.advance_ms(wait_ms);
            assert!(h_color.route(RouterInput::Tick { time_ns: h_color.owner.clock.now_ns() }).is_empty(), "web={web_batch}: consuming Color hold tick must not emit content phases");
            assert_eq!(h_color.router.next_deadline_ns(), None);
            assert!(h_color.drawer_open());
            h_color.send_touch(&[(2, ctk::PointerPhase::Cancel, [48.0, csheet.y - 12.0])]);
        }
    }

    #[test]
    fn routing_r5_accepted_edge_drag_below_touch_slop_does_not_tap_toggle() {
        use layer_ui::Panel;
        use layer_ui_app::TargetQuery;

        for web_batch in [true, false] {
            let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
            h.set_finger_drawing(1);
            h.set_touch_policy(20.0, ctk::DEFAULT_HOLD_MS);

            let sheet = h.open_panel(Panel::Color);
            let open_height = sheet.height;
            let strip = [48.0, sheet.y - 12.0];

            h.send_touch(&[(0, ctk::PointerPhase::Down, strip)]);
            h.send_touch(&[(0, ctk::PointerPhase::Move, [strip[0], strip[1] + 15.0])]);
            h.send_touch(&[(0, ctk::PointerPhase::Up, [strip[0], strip[1] + 15.0])]);
            h.settle();
            if let Some(after) = h.query(TargetQuery::Drawer) {
                assert!(after.height <= open_height + 2.0, "web={web_batch}: accepted 15pt close below 20pt slop must not expand Color ({open_height} -> {})", after.height);
            }
        }
    }

    #[test]
    fn routing_r7_pen_hover_while_pending_discards_pending_contact_without_replay_or_stroke() {
        for web_batch in [true, false] {
            let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
            h.set_finger_drawing(1);
            let sheet = h.open_brush_settings();
            let strip = [48.0, sheet.y - 12.0];
            let rev0 = h.owner.runtime().query().document_revision;

            h.send_touch(&[(0, ctk::PointerPhase::Down, strip)]);
            h.send_pen(PenPhase::Hover, [200.0, 200.0], 0.0);
            let moved = h.send_touch(&[(0, ctk::PointerPhase::Move, [strip[0], strip[1] - 60.0])]);
            let lifted = h.send_touch(&[(0, ctk::PointerPhase::Up, [strip[0], strip[1] - 60.0])]);
            assert!(moved.is_empty() && lifted.is_empty(), "web={web_batch}: pen hover must discard pending edge contact with no replay or orphan terminal: moved={moved:?} lifted={lifted:?}");
            assert_eq!(h.owner.runtime().query().document_revision, rev0, "web={web_batch}: pen hover while pending must block stroke");
            assert_eq!(h.shared.ui.presentation().1, h.shared.ui.presented_scene_seq());
        }
    }

    #[test]
    fn routing_r8_pending_replay_preserves_stationary_sample_timestamps() {
        let mut h = PhoneRouterHarness::new(true, [390, 844]);
        h.set_finger_drawing(1);
        let sheet = h.open_brush_settings();
        let p0 = [48.0, sheet.y - 12.0];
        let p1 = [48.0, sheet.y - 15.0];
        let ms = 1_000_000u64;
        let base = h.owner.clock.now_ns();

        assert!(h.send_touch_at(&[(0, ctk::PointerPhase::Down, p0)], base + 201 * ms, false).is_empty());
        assert!(h.send_touch_at(&[(0, ctk::PointerPhase::Move, p0)], base + 205 * ms, false).is_empty());
        assert!(h.send_touch_at(&[(0, ctk::PointerPhase::Move, p1)], base + 210 * ms, false).is_empty());
        assert!(h.send_touch_at(&[(0, ctk::PointerPhase::Move, p1)], base + 215 * ms, false).is_empty());
        let replayed = h.send_touch_at(&[(0, ctk::PointerPhase::Up, p1)], base + 220 * ms, true);
        let stamps: Vec<(ctk::PointerPhase, u64)> = replayed.iter().map(|c| (c.phase, (c.time.event_ns - base) / ms)).collect();
        assert_eq!(
            stamps,
            vec![
                (ctk::PointerPhase::Down, 201),
                (ctk::PointerPhase::Move, 205),
                (ctk::PointerPhase::Move, 210),
                (ctk::PointerPhase::Move, 215),
                (ctk::PointerPhase::Up, 220),
            ],
        );
    }

    #[test]
    fn r3_item1_owner_android_delayed_down_across_color_close_never_paints_and_releases_pin() {
        use ctk_runtime::router::{InputTimestamp, RouterInput, TouchInput};
        use ctk_runtime::state::PinnedPresentation;
        use layer_ui::Panel;

        let mut h = PhoneRouterHarness::new(false, [390, 844]);
        h.set_finger_drawing(1);
        let sheet = h.open_panel(Panel::Color);
        let pinned_seq = h.shared.ui.presented_scene_seq();
        let pin = PinnedPresentation::pin(&h.shared.runtime_core());
        let rev0 = h.owner.runtime().query().document_revision;

        h.dismiss_sheet();
        let closed_seq = h.shared.ui.presented_scene_seq();
        assert!(closed_seq > pinned_seq);
        assert_eq!(h.shared.ui.presentation().1, pinned_seq);

        h.owner.clock.advance_ms(16);
        let t0 = InputTimestamp::same(h.owner.clock.now_ns());
        let frame = RouterInput::touch_frame_with(
            1.0,
            vec![TouchInput { slot: 0, phase: ctk::PointerPhase::Down, position_logical: Some([48.0, sheet.y - 12.0]), press_grant: None, time: t0 }],
            Some(pin),
        ).unwrap();
        assert!(h.route(frame).is_empty());
        h.settle();
        assert!(h.send_touch(&[(0, ctk::PointerPhase::Move, [48.0, sheet.y + 48.0])]).is_empty());
        assert!(h.send_touch(&[(0, ctk::PointerPhase::Up, [48.0, sheet.y + 48.0])]).is_empty());
        h.owner.settle(32);

        assert_eq!(h.content_touches, 0);
        assert_eq!(h.owner.runtime().query().document_revision, rev0);
        assert_eq!(h.owner.session().engine().metrics().committed_strokes, 0);
        assert_eq!(h.shared.ui.presentation().1, h.shared.ui.presented_scene_seq());
    }

    #[test]
    fn r3_item2_owner_single_rollback_and_no_blur_with_live_content_touch() {
        use ctk_runtime::lifecycle::Lifecycle;
        use ctk_runtime::router::{ContactRoute, InputTimestamp, RouterInput};

        for blur_first in [false, true] {
            let mut owner = super::fixture::OwnerFixture::phone_device([390, 844], Default::default());
            for _ in 0..3 {
                owner.turn();
                owner.report_launch_presented();
            }
            owner.turn();
            owner.dispatch(UiAction::Preferences {
                action: layer_ui::PreferenceAction::Edit {
                    id: layer_ui::PreferenceId::FingerDrawing,
                    value: layer_ui::PreferenceValue::Choice(1),
                },
            });
            owner.turn();
            let send_touch = |owner: &mut super::fixture::OwnerFixture, phase: ContactPhase, pos: [f32; 2]| {
                owner.clock.advance_ms(16);
                let t = InputTimestamp::same(owner.clock.now_ns());
                owner.send(OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                    route: ContactRoute::Direct,
                    id: 7,
                    phase,
                    position_physical: pos,
                    time: t,
                    cancel_reason: layer_ui::TouchCancelReason::Rollback,
                    navigation_only: false,
                }]));
                owner.turn();
            };

            send_touch(&mut owner, ContactPhase::Down, [195.0, 260.0]);
            send_touch(&mut owner, ContactPhase::Move, [255.0, 300.0]);
            let _ = owner.deliver();
            owner.turn();
            assert!(owner.runtime().has_live_content_touch());
            assert!(owner.session().engine().has_active_stroke());

            if blur_first {
                owner.app_mut().rt.apply_input(layer_ui::UiInput::Blur);
                assert!(owner.runtime().has_live_content_touch(), "raw UiInput::Blur alone must not clear live content touch");
                assert!(owner.session().engine().has_active_stroke(), "raw UiInput::Blur alone must not cancel live finger stroke");
                send_touch(&mut owner, ContactPhase::Cancel, [255.0, 300.0]);
            } else {
                send_touch(&mut owner, ContactPhase::Cancel, [255.0, 300.0]);
                assert!(!owner.runtime().has_live_content_touch());
                owner.send(OwnerMsg::Blur);
                owner.turn();
            }
            owner.settle(32);
            assert!(!owner.runtime().has_live_content_touch());
            assert!(!owner.session().engine().has_active_stroke());
            assert_eq!(owner.session().engine().metrics().committed_strokes, 0);
        }

        for web_batch in [true, false] {
            for via_lifecycle in [false, true] {
                let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
                h.set_finger_drawing(1);
                assert_eq!(h.send_touch(&[(0, ctk::PointerPhase::Down, [195.0, 260.0])]).len(), 1);
                let _ = h.send_touch(&[(0, ctk::PointerPhase::Move, [255.0, 300.0])]);
                assert!(h.owner.runtime().has_live_content_touch());
                let _ = h.take_owner_events();
                h.owner.clock.advance_ms(16);
                let t = InputTimestamp::same(h.owner.clock.now_ns());
                let input = if via_lifecycle {
                    RouterInput::Lifecycle { state: Lifecycle::Inactive, scale: 1.0, time: t }
                } else {
                    RouterInput::WindowFocus { focused: false, scale: 1.0, time: t }
                };
                let _ = h.route(input);
                assert_eq!(
                    h.take_owner_events(),
                    vec!["touch_cancel", "blur"],
                    "web={web_batch} lifecycle={via_lifecycle}: Cancel must precede Blur on owner channel",
                );
                h.settle();
                assert!(!h.owner.runtime().has_live_content_touch());
                assert!(!h.owner.session().engine().has_active_stroke());
                assert_eq!(h.owner.session().engine().metrics().committed_strokes, 0);
            }
        }

        let gallery_dir = std::env::temp_dir().join(format!("capy-owner-r3-gallery-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&gallery_dir).unwrap();
        let mut gallery_owner = super::fixture::OwnerFixture::with_storage_detached([1200, 800], Some(layer_host::StorageRoots::within(&gallery_dir)));
        for _ in 0..3 {
            gallery_owner.turn();
            gallery_owner.report_launch_presented();
        }
        gallery_owner.settle(32);
        if gallery_owner.runtime().gallery.state.screen != layer_ui::ScreenMode::Canvas {
            gallery_owner.dispatch(UiAction::Gallery { action: layer_ui::GalleryAction::CreateQuick { preset: None } });
            assert!(settle_until(&mut gallery_owner, |o| o.runtime().gallery.state.screen == layer_ui::ScreenMode::Canvas));
            gallery_owner.settle(32);
        }
        gallery_owner.dispatch(UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::FingerDrawing,
                value: layer_ui::PreferenceValue::Choice(1),
            },
        });
        gallery_owner.turn();
        assert_eq!(gallery_owner.runtime().gallery.state.screen, layer_ui::ScreenMode::Canvas);
        for (phase, pos) in [(ContactPhase::Down, [400.0, 300.0]), (ContactPhase::Move, [460.0, 340.0])] {
            gallery_owner.clock.advance_ms(16);
            gallery_owner.send(OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                route: ContactRoute::Direct,
                id: 9,
                phase,
                position_physical: pos,
                time: InputTimestamp::same(gallery_owner.clock.now_ns()),
                cancel_reason: layer_ui::TouchCancelReason::Rollback,
                navigation_only: false,
            }]));
            gallery_owner.turn();
        }
        let _ = gallery_owner.deliver();
        gallery_owner.turn();
        assert!(gallery_owner.runtime().has_live_content_touch());
        assert!(gallery_owner.session().engine().has_active_stroke());
        gallery_owner.dispatch(UiAction::Gallery { action: layer_ui::GalleryAction::OpenScreen });
        gallery_owner.turn();
        let _ = gallery_owner.deliver();
        gallery_owner.turn();
        assert_eq!(gallery_owner.runtime().gallery.state.screen, layer_ui::ScreenMode::Gallery);
        assert!(!gallery_owner.runtime().has_live_content_touch(), "open_gallery_screen must abandon live content touch before Blur");
        assert!(!gallery_owner.session().engine().has_active_stroke());
        assert_eq!(gallery_owner.session().engine().metrics().committed_strokes, 0);
        drop(gallery_owner);
        let _ = std::fs::remove_dir_all(&gallery_dir);
    }

    #[test]
    fn three_or_four_trackpad_fingers_scrub_the_layer_clear_and_a_blur_ends_the_scrub() {
        use ctk::PointerPhase::{Down, Move, Up};
        use ctk_runtime::router::{InputTimestamp, RouterInput};
        for (fingers, blurred, clears) in [(2, false, false), (3, false, true), (4, false, true), (3, true, false)] {
            let mut h = PhoneRouterHarness::new(false, [390, 844]);
            for (phase, x) in [(PenPhase::Down, 150.), (PenPhase::Move, 200.), (PenPhase::Up, 240.)] {
                h.send_pen(phase, [x, 400.], 0.7);
            }
            h.owner.settle(32);
            h.route(RouterInput::PointerMove {
                buttons: None, position_logical: [195., 420.], scale: 1., modifiers: Default::default(), time: InputTimestamp::same(h.owner.clock.now_ns()),
            });
            let paint = |h: &PhoneRouterHarness| h.owner.session().engine().document().artwork.paint.clone();
            let painted = paint(&h);
            let mut send = |phase, x: f32| {
                h.owner.clock.advance_ms(8);
                for slot in 0..fingers {
                    h.route(RouterInput::TrackpadTouch {
                        slot, phase, position_logical: [x + slot as f32 * 30., 40.], scale: 1., time_ns: h.owner.clock.now_ns(),
                    });
                }
                if blurred && phase == Move && x == 100. {
                    h.route(RouterInput::WindowFocus { focused: false, scale: 1., time: InputTimestamp::same(h.owner.clock.now_ns()) });
                }
                h.settle();
            };
            send(Down, 40.);
            for x in [60., 80., 100., 80., 60., 40., 60., 80., 100.] { send(Move, x); }
            send(Up, 100.);
            assert_eq!(paint(&h) != painted, clears, "{fingers} fingers, blurred: {blurred}");
            if clears {
                h.owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo });
                h.settle();
                assert_eq!(paint(&h), painted, "one Undo brings the layer back");
            }
        }
    }

    #[test]
    fn r3_item3_item4_owner_focus_loss_retires_buffered_terminal_and_suppresses_pen() {
        use ctk_runtime::router::{InputTimestamp, RouterInput, TouchInput};
        use ctk_runtime::state::GesturePhase;
        use layer_ui::Panel;

        let mut h = PhoneRouterHarness::new(true, [390, 844]);
        h.set_finger_drawing(1);
        assert_eq!(h.send_touch(&[(0, ctk::PointerPhase::Down, [195.0, 260.0])]).len(), 1);
        h.owner.clock.advance_ms(16);
        let t_up = InputTimestamp::same(h.owner.clock.now_ns());
        assert!(h.route(RouterInput::TouchSample {
            scale: 1.0,
            contact: TouchInput { slot: 0, phase: ctk::PointerPhase::Up, position_logical: Some([195.0, 260.0]), press_grant: None, time: t_up },
        }).is_empty());
        h.owner.clock.advance_ms(16);
        let cancelled = h.route(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(h.owner.clock.now_ns()) });
        assert_eq!(cancelled.len(), 1);
        assert_eq!(cancelled[0].phase, ctk::PointerPhase::Cancel);
        h.owner.clock.advance_ms(16);
        let _ = h.route(RouterInput::WindowFocus { focused: true, scale: 1.0, time: InputTimestamp::same(h.owner.clock.now_ns()) });
        assert!(h.route(RouterInput::TouchFrame).is_empty());
        h.settle();
        let cam0 = h.owner.session().camera().clone();
        let _ = h.route(RouterInput::Pinch {
            phase: GesturePhase::Begin,
            origin_logical: Some([195.0, 260.0]),
            delta_logical: [0.0, 0.0],
            scale_factor: 1.0,
            gesture_scale: Some(1.0),
            rotation_radians: 0.0,
            time_ns: h.owner.clock.now_ns(),
            explicit_end: false,
        });
        let _ = h.route(RouterInput::Pinch {
            phase: GesturePhase::Update,
            origin_logical: Some([195.0, 260.0]),
            delta_logical: [0.0, 0.0],
            scale_factor: 1.0,
            gesture_scale: Some(1.5),
            rotation_radians: 0.0,
            time_ns: h.owner.clock.now_ns() + 16_000_000,
            explicit_end: false,
        });
        let _ = h.route(RouterInput::Pinch {
            phase: GesturePhase::End,
            origin_logical: Some([195.0, 260.0]),
            delta_logical: [0.0, 0.0],
            scale_factor: 1.0,
            gesture_scale: Some(1.5),
            rotation_radians: 0.0,
            time_ns: h.owner.clock.now_ns() + 32_000_000,
            explicit_end: false,
        });
        h.settle();
        assert!((h.owner.session().camera().zoom - cam0.zoom).abs() > 0.05, "Pinch must succeed after buffered Up retired on focus loss");

        let sheet = h.open_panel(Panel::Color);
        let rev0 = h.owner.runtime().query().document_revision;
        assert!(h.send_pen(PenPhase::Down, [48.0, sheet.y + 40.0], 0.7).is_none());
        h.owner.clock.advance_ms(16);
        let _ = h.route(RouterInput::WindowFocus { focused: false, scale: 1.0, time: InputTimestamp::same(h.owner.clock.now_ns()) });
        h.settle();
        assert!(h.send_pen(PenPhase::Move, [195.0, 260.0], 0.7).is_none());
        assert!(h.send_pen(PenPhase::Up, [195.0, 260.0], 0.0).is_none());
        assert_eq!(h.owner.runtime().query().document_revision, rev0);

        h.owner.clock.advance_ms(16);
        let _ = h.route(RouterInput::WindowFocus { focused: true, scale: 1.0, time: InputTimestamp::same(h.owner.clock.now_ns()) });
        h.present_next();
        assert!(
            h.drawer_open() && h.shared.ui.presented_hits().regions.edge_candidate().is_some(),
            "focus-regain frame keeps Color open with its edge",
        );
        h.dismiss_sheet();
        h.owner.report_launch_presented();
        h.owner.settle(32);
        let rev1 = h.owner.runtime().query().document_revision;
        assert!(h.send_pen(PenPhase::Down, [195.0, 260.0], 0.7).is_some());
        let _ = h.send_pen(PenPhase::Move, [255.0, 300.0], 0.7);
        let _ = h.send_pen(PenPhase::Up, [255.0, 300.0], 0.0);
        h.owner.settle(32);
        assert!(h.owner.runtime().query().document_revision > rev1);
    }

    #[test]
    fn r3_item5_owner_vignette_diagonal_outside_handle_claims_edge_while_inside_hits_handle() {
        use layer_ui::{DrawerPicker, EffectAction, PhoneAction, PointerButton};
        use layer_ui_app::TargetQuery;

        let vignette_center = |h: &PhoneRouterHarness| {
            let mut segments = Vec::new();
            h.owner.session().append_layer_overlay(&mut segments);
            segments.into_iter().find_map(|s| {
                (s.marker == 5.0).then_some([(s.from[0] + s.to[0]) * 0.5, (s.from[1] + s.to[1]) * 0.5])
            }).expect("vignette handle overlay")
        };
        let setup_vignette = || {
            let mut h = PhoneRouterHarness::new(false, [390, 844]);
            h.set_finger_drawing(1);
            h.owner.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } });
            h.present_next();
            assert!(h.drawer_open());
            assert!(h.shared.ui.presented_hits().regions.edge_candidate().is_some(), "Filters picker opening frame must publish edge");
            h.owner.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "vignette".into() } });
            h.present_next();
            assert!(h.owner.session().has_filter_trial() && !h.drawer_open());
            h.owner.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } });
            h.present_next();
            assert!(h.owner.session().has_filter_trial() && h.drawer_open());
            let hits = h.shared.ui.presented_hits();
            let cand = hits.regions.edge_candidate().expect("vignette Filters edge");
            assert!(cand.exclusions.is_some());
            let sheet = cand.sheet_rect;
            drop(hits);
            let initial = vignette_center(&h);
            let target = [initial[0], sheet.y - 24.0];
            if (target[1] - initial[1]).abs() > 1.0 {
                for (phase, pos) in [
                    (ContactPhase::Down, initial),
                    (ContactPhase::Move, target),
                    (ContactPhase::Up, target),
                ] {
                    h.owner.clock.advance_ms(16);
                    h.owner.send(OwnerMsg::Pointer {
                        id: 1,
                        phase,
                        button: PointerButton::Primary,
                        position_physical: pos,
                        time_ns: h.owner.clock.now_ns(),
                    });
                    h.owner.turn();
                }
                h.settle();
            }
            let center = vignette_center(&h);
            let sheet = h.query(TargetQuery::Drawer).expect("Filters drawer");
            assert!((sheet.y - center[1] - 24.0).abs() < 4.0, "handle={center:?} sheet={sheet:?}");
            (h, center)
        };

        let (mut h, center) = setup_vignette();
        let diag = [center[0] + 10.0, center[1] + 10.0];
        assert!(
            h.shared.ui.presented_hits().regions.edge_candidate().unwrap().contains(diag),
            "14.1pt diagonal point outside 12pt radius must be admitted to edge strip: center={center:?} diag={diag:?}",
        );
        h.content_touches = 0;
        h.send_touch(&[(0, ctk::PointerPhase::Down, diag)]);
        h.send_touch(&[(0, ctk::PointerPhase::Move, [diag[0], diag[1] + 35.0])]);
        h.send_touch(&[(0, ctk::PointerPhase::Up, [diag[0], diag[1] + 35.0])]);
        assert_eq!(h.content_touches, 0, "14.1pt diagonal drag above Filters sheet must claim edge with zero content phases");

        let (mut h2, center2) = setup_vignette();
        let inside = [center2[0] + 10.0, center2[1]];
        assert!(
            !h2.shared.ui.presented_hits().regions.edge_candidate().unwrap().contains(inside),
            "10pt point inside 12pt handle radius must be excluded from edge claim",
        );
        h2.content_touches = 0;
        let emitted = h2.send_touch(&[(0, ctk::PointerPhase::Down, inside)]);
        assert_eq!(emitted.len(), 1, "10pt point inside handle radius routes directly to canvas handle");
        let _ = h2.send_touch(&[(0, ctk::PointerPhase::Move, [inside[0], inside[1] - 30.0])]);
        let _ = h2.send_touch(&[(0, ctk::PointerPhase::Up, [inside[0], inside[1] - 30.0])]);
        h2.settle();
        assert!(!h2.drawer_open(), "outside finger drag on Filters handle closes drawer while keeping trial active");
        assert!(h2.owner.session().has_filter_trial());
        let moved_center = vignette_center(&h2);
        assert!(moved_center[1] < center2[1] - 10.0, "canvas handle drag must move vignette handle: {center2:?} -> {moved_center:?}");
    }

    #[test]
    fn r4_item1_owner_vector_caps_and_selection_bounds_match_canvas_pick_and_claim_35pt_drag() {
        use layer_core::authored::vector::{Anchor, Cap, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
        use layer_core::{Point, Rect, Selection};
        use layer_ui::{CommandId, Panel};
        use layer_ui_app::TargetQuery;

        let make_vector_doc = |cap: Cap| {
            let mut doc = layer_ui::new_drawing(1024, 1024, &Localizer::shared(UiLanguage::English)).unwrap();
            let geometry = PathGeometry::new(vec![Subpath::new(&[
                Anchor::corner([100.0, 432.0]),
                Anchor::corner([200.0, 432.0]),
            ], false)]).unwrap();
            let stroke = Stroke { cap, ..Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 20.0) };
            let path = Record::Path(PathItem::new(
                ItemId(1),
                Arc::new(geometry),
                Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])),
            ));
            let (layer, edit) = doc.create_vector_layer_edit("Vector", VectorObject::from_records(vec![path]), None, 0).unwrap();
            doc.apply(edit).unwrap();
            let mut working = doc.working.clone();
            working.occurrence = Some(layer);
            working.layer_selection = [layer].into();
            working.vector_items = None;
            doc.apply(layer_core::Edit::Working(working)).unwrap();
            doc
        };

        let make_selection_doc = |inverted: bool| {
            let mut doc = layer_ui::new_drawing(1024, 1024, &Localizer::shared(UiLanguage::English)).unwrap();
            let base = Selection::polygon(
                Rect { min: Point { x: 100.0, y: 400.0 }, max: Point { x: 200.0, y: 480.0 } }.corners().to_vec(),
            ).unwrap();
            let mut working = doc.working.clone();
            working.selection = Some(Selection { inverted, ..base });
            doc.apply(layer_core::Edit::Working(working)).unwrap();
            doc
        };

        let points_sheet_top = 446.0_f32;
        let setup_harness = |doc: layer_core::Document, non_dismissing: bool| {
            let mut h = PhoneRouterHarness::new(false, [390, 844]);
            h.set_finger_drawing(1);
            {
                let session = &mut h.owner.app_mut().rt.session;
                session.discard_closed_document(doc);
            }
            let expected_y = if non_dismissing {
                let sheet = h.open_brush_settings();
                h.owner.dispatch(UiAction::Invoke { command: CommandId::Move });
                h.present_next();
                assert_eq!(h.owner.session().state().layer_tools.tool, layer_ui::LayerCanvasTool::Move);
                assert!(h.shared.ui.presented_hits().regions.edge_candidate().is_some());
                assert!(h.shared.ui.presented_hits().regions.content_dismissal().is_none());
                sheet.y
            } else {
                h.owner.dispatch(UiAction::Invoke { command: CommandId::Move });
                h.settle();
                h.open_panel(Panel::Color).y
            };
            let dy = expected_y - points_sheet_top;
            {
                let session = &mut h.owner.app_mut().rt.session;
                let cam = session.camera().clone();
                let _ = session.multi_touch_gesture(cam.translation, [0.0, dy], 1.0 / cam.zoom, -cam.rotation).unwrap();
            }
            h.owner.dispatch(UiAction::Invoke { command: CommandId::Move });
            h.settle();
            assert_eq!(h.owner.session().state().layer_tools.tool, layer_ui::LayerCanvasTool::Move);
            let cam = h.owner.session().camera().clone();
            assert!((cam.zoom - 1.0).abs() < 1e-5, "unit zoom required: {cam:?}");
            assert!(cam.translation[0].abs() < 1e-4 && (cam.translation[1] - dy).abs() < 1e-4, "expected translation [0, {dy}]: {cam:?}");
            let cand = h.shared.ui.presented_hits().regions.edge_candidate().expect("presented edge candidate").clone();
            assert!((cand.sheet_rect.y - expected_y).abs() < 1e-3, "sheet top expected {expected_y}, got {}", cand.sheet_rect.y);
            assert!((cand.reach - 36.0).abs() < 1e-3, "reach expected 36, got {}", cand.reach);
            (h, dy)
        };

        let cap_cases = [
            ("square_cap_(218,417)", Cap::Square, [218.0, 417.0], false),
            ("butt_cap_(217,432)", Cap::Butt, [217.0, 432.0], true),
            ("round_cap_(217,432)", Cap::Round, [217.0, 432.0], false),
        ];
        for (label, cap, pt, expected_admit) in cap_cases {
            let (h, dy) = setup_harness(make_vector_doc(cap), false);
            let admitted = h.shared.ui.presented_hits().regions.edge_candidate().unwrap().contains([pt[0], pt[1] + dy]);
            assert_eq!(admitted, expected_admit, "{label}: PresentedEdgeCandidate::contains disagreed");
        }

        let sel_cases = [
            ("ordinary_sel_(200,432)", false, [200.0, 432.0], true),
            ("inverted_sel_(200,432)", true, [200.0, 432.0], false),
            ("ordinary_sel_(199,432)", false, [199.0, 432.0], false),
            ("inverted_sel_(199,432)", true, [199.0, 432.0], true),
        ];
        for (label, inverted, pt, expected_admit) in sel_cases {
            let (h, dy) = setup_harness(make_selection_doc(inverted), false);
            let admitted = h.shared.ui.presented_hits().regions.edge_candidate().unwrap().contains([pt[0], pt[1] + dy]);
            assert_eq!(admitted, expected_admit, "{label}: PresentedEdgeCandidate::contains disagreed");
        }

        for (label, doc, pt) in [
            ("butt_cap_35pt_drag", make_vector_doc(Cap::Butt), [217.0, 432.0]),
            ("ordinary_sel_35pt_drag", make_selection_doc(false), [200.0, 432.0]),
        ] {
            let (mut h, dy) = setup_harness(doc, false);
            let pt = [pt[0], pt[1] + dy];
            h.content_touches = 0;
            h.send_touch(&[(0, ctk::PointerPhase::Down, pt)]);
            h.send_touch(&[(0, ctk::PointerPhase::Move, [pt[0], pt[1] + 35.0])]);
            let moved_sheet = h.query(TargetQuery::Drawer).expect("sheet visible during 35pt drag");
            assert!(moved_sheet.y > points_sheet_top + dy + 10.0, "{label}: sheet grip must claim 35pt closing drag, got y={}", moved_sheet.y);
            h.send_touch(&[(0, ctk::PointerPhase::Up, [pt[0], pt[1] + 35.0])]);
            assert_eq!(h.content_touches, 0, "{label}: claimed edge drag must emit zero content phases");
        }

        for (label, doc, pt) in [
            ("square_cap_canvas_hit", make_vector_doc(Cap::Square), [218.0, 417.0]),
            ("inverted_sel_canvas_hit", make_selection_doc(true), [200.0, 432.0]),
        ] {
            let (mut h, dy) = setup_harness(doc, true);
            let pt = [pt[0], pt[1] + dy];
            let sheet_y0 = h.shared.ui.presented_hits().regions.edge_candidate().unwrap().sheet_rect.y;
            assert!(!h.shared.ui.presented_hits().regions.edge_candidate().unwrap().contains(pt), "{label}: must be excluded");
            h.content_touches = 0;
            let emitted = h.send_touch(&[(0, ctk::PointerPhase::Down, pt)]);
            assert_eq!(emitted.len(), 1, "{label}: canvas hit must route directly to canvas with no edge hold");
            let sheet_y1 = h.shared.ui.presented_hits().regions.edge_candidate().unwrap().sheet_rect.y;
            assert!((sheet_y1 - sheet_y0).abs() < 1e-3, "{label}: canvas hit must not move sheet");
            let _ = h.send_touch(&[(0, ctk::PointerPhase::Move, [pt[0], pt[1] + 35.0])]);
            let sheet_y2 = h.shared.ui.presented_hits().regions.edge_candidate().unwrap().sheet_rect.y;
            assert!((sheet_y2 - sheet_y0).abs() < 1e-3, "{label}: dragging canvas hit must not claim sheet edge");
            let _ = h.send_touch(&[(0, ctk::PointerPhase::Up, [pt[0], pt[1] + 35.0])]);
        }
    }

    #[test]
    fn r3_item6_owner_consuming_hold_releases_pin_and_still_dismisses_on_up() {
        use ctk_runtime::router::RouterInput;
        use layer_ui::{Panel, Theme};

        let mut h = PhoneRouterHarness::new(false, [390, 844]);
        h.set_finger_drawing(1);
        let sheet = h.open_panel(Panel::Color);
        let strip = [48.0, sheet.y - 12.0];
        let s1 = h.shared.ui.presented_scene_seq();
        let hold_ns = h.shared.ui.presented_hits().regions.edge_candidate().expect("Color edge").hold_ns;

        h.owner.clock.advance_ms(16);
        let down_ns = h.owner.clock.now_ns();
        assert!(h.send_touch_at(&[(0, ctk::PointerPhase::Down, strip)], down_ns, true).is_empty());
        h.owner.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) });
        let s2 = h.present_next();
        assert_eq!(s2, s1 + 1);
        assert!(h.shared.ui.presentation().1 <= s1);

        let wait_ms = hold_ns.max(ctk::CHORD_NS).div_ceil(1_000_000) + 100;
        for _ in 0..20 {
            h.owner.clock.advance_ms(wait_ms / 20);
            let now = h.owner.clock.now_ns();
            assert!(h.send_touch_at(&[(0, ctk::PointerPhase::Move, strip)], now, false).is_empty());
        }
        assert!(h.route(RouterInput::Tick { time_ns: h.owner.clock.now_ns() }).is_empty());
        assert!(h.shared.ui.presentation().1 >= s2, "consuming hold must release layout pin once hold_ns expires");
        assert_eq!(h.router.next_deadline_ns(), None);

        assert!(h.send_touch(&[(0, ctk::PointerPhase::Up, strip)]).is_empty());
        assert!(!h.drawer_open(), "eventual Up after hold/chord expiry must still dismiss Color");
        assert_eq!(h.content_touches, 0);
    }

    #[test]
    fn item9_owner_edge_back_cancel_leaves_drawer_open_so_back_closes_drawer_not_gallery() {
        use ctk_runtime::router::RouterInput;
        use layer_ui::{Panel, ScreenMode, StrokeLifecycle};

        for web_batch in [false, true] {
            let dir = std::env::temp_dir().join(format!("capy-owner-item9-{web_batch}-{}", layer_core::PortableId::random()));
            std::fs::create_dir_all(&dir).unwrap();
            let mut h = PhoneRouterHarness::with_gallery(web_batch, [390, 844], layer_host::StorageRoots::within(&dir));
            h.set_finger_drawing(1);
            assert_eq!(h.owner.runtime().gallery.state.screen, ScreenMode::Canvas);

            for (label, use_strip) in [("far_canvas", false), ("edge_strip", true)] {
                let sheet = h.open_panel(Panel::Color);
                let start = if use_strip { [4.0, sheet.y - 12.0] } else { [4.0, 200.0] };
                let mid = [start[0] + 24.0, start[1]];
                let rev0 = h.owner.runtime().query().document_revision;

                h.send_touch(&[(0, ctk::PointerPhase::Down, start)]);
                assert!(h.drawer_open(), "web={web_batch} {label}: Down must leave drawer open");
                h.send_touch(&[(0, ctk::PointerPhase::Move, mid)]);
                assert!(h.drawer_open(), "web={web_batch} {label}: Move past slop must leave drawer open until lift");
                h.send_touch(&[(0, ctk::PointerPhase::Cancel, mid)]);
                assert!(h.drawer_open(), "web={web_batch} {label}: Cancel (system Back pilfer) must leave drawer open");
                assert_eq!(h.owner.runtime().query().document_revision, rev0, "web={web_batch} {label}: no paint on cancelled outside press");
                assert_eq!(h.owner.session().stroke_lifecycle(), StrokeLifecycle::Idle);

                h.owner.clock.advance_ms(16);
                let _ = h.route(RouterInput::Back { time_ns: h.owner.clock.now_ns() });
                h.settle();
                assert!(!h.drawer_open(), "web={web_batch} {label}: Back must close the drawer");
                assert_eq!(
                    h.owner.runtime().gallery.state.screen,
                    ScreenMode::Canvas,
                    "web={web_batch} {label}: Back with drawer open must stay on Canvas, not leave to Gallery",
                );
            }

            let _ = h.open_panel(Panel::Color);
            let rev_drag = h.owner.runtime().query().document_revision;
            h.send_touch(&[(1, ctk::PointerPhase::Down, [4.0, 200.0])]);
            h.send_touch(&[(1, ctk::PointerPhase::Move, [28.0, 200.0])]);
            assert!(h.drawer_open(), "web={web_batch}: outside drag stays open before lift");
            h.send_touch(&[(1, ctk::PointerPhase::Up, [28.0, 200.0])]);
            assert!(!h.drawer_open(), "web={web_batch}: outside drag closes drawer at lift");
            assert_eq!(h.owner.runtime().query().document_revision, rev_drag, "web={web_batch}: outside drag never paints");

            h.owner.clock.advance_ms(16);
            let _ = h.route(RouterInput::Back { time_ns: h.owner.clock.now_ns() });
            h.settle();
            assert_eq!(
                h.owner.runtime().gallery.state.screen,
                ScreenMode::Gallery,
                "web={web_batch}: Back with no drawer open still goes to Gallery",
            );
            drop(h);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn item9_owner_pinch_from_filters_strip_keeps_filters_open() {
        use layer_ui::{DrawerPicker, EffectAction, PhoneAction};

        for web_batch in [false, true] {
            let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
            h.set_finger_drawing(1);
            h.set_touch_policy(8.0, 400);
            h.owner.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } });
            h.present_next();
            h.owner.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } });
            h.present_next();
            assert!(h.owner.session().has_filter_trial() && !h.drawer_open(), "web={web_batch}: picking filter closes Filters drawer");
            h.owner.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } });
            h.present_next();
            assert!(h.owner.session().has_filter_trial() && h.drawer_open(), "web={web_batch}: Filters trial open");

            let sheet = h.shared.ui.presented_hits().regions.edge_candidate().expect("Filters edge").sheet_rect;
            let p0 = [48.0, sheet.y - 12.0];
            let p1 = [230.0, sheet.y - 112.0];
            let cam0 = h.owner.session().camera().zoom;

            h.send_touch(&[(0, ctk::PointerPhase::Down, p0)]);
            h.send_touch(&[(1, ctk::PointerPhase::Down, p1)]);
            h.send_touch(&[
                (0, ctk::PointerPhase::Move, [24.0, p0[1]]),
                (1, ctk::PointerPhase::Move, [280.0, p1[1]]),
            ]);
            h.send_touch(&[(0, ctk::PointerPhase::Up, [24.0, p0[1]])]);
            assert!(h.drawer_open(), "web={web_batch}: Up 0 after strip pinch must keep Filters open");
            h.send_touch(&[(1, ctk::PointerPhase::Up, [280.0, p1[1]])]);
            assert!(h.drawer_open(), "web={web_batch}: Up 1 after strip pinch must keep Filters open");
            assert!(h.owner.session().has_filter_trial(), "web={web_batch}: filter trial stays active");
            assert!(h.owner.session().camera().zoom > cam0 + 0.01, "web={web_batch}: pinch zoomed canvas");
        }
    }

    #[test]
    fn item9_owner_second_finger_in_opacity_popup_keeps_first_finger_transient_dismissal() {
        use layer_ui::Panel;
        use layer_ui_app::TargetQuery;

        for web_batch in [false, true] {
            for second_end in [ctk::PointerPhase::Up, ctk::PointerPhase::Cancel] {
                let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
                h.set_finger_drawing(1);
                let _ = h.open_panel(Panel::Layers);
                let layer_id = h.owner.session().state().layers[0].id;
                let row = h.query(TargetQuery::LayerRow(layer_id)).expect("active layer row");
                let a = [row.x + row.width * 0.43, row.y + row.height * 0.5];
                let b = [row.x + row.width * 0.57, row.y + row.height * 0.5];

                h.send_touch(&[(0, ctk::PointerPhase::Down, a), (1, ctk::PointerPhase::Down, b)]);
                h.send_touch(&[(0, ctk::PointerPhase::Up, a), (1, ctk::PointerPhase::Up, b)]);
                assert_eq!(
                    h.owner.session().state().layer_tools.opacity_popup,
                    Some(layer_id),
                    "web={web_batch}: two-finger tap opened Layers opacity popup",
                );
                assert!(h.shared.ui.presented_hits().regions.1.is_some(), "web={web_batch}: opacity popup presented as transient");
                let slider = h.query(TargetQuery::LayerOpacitySlider).expect("opacity popup slider");
                let popup_pt = [slider.x + slider.width * 0.5, slider.y + slider.height * 0.5];
                let touches0 = h.content_touches;

                h.send_touch(&[(0, ctk::PointerPhase::Down, [200.0, 200.0])]);
                assert_eq!(h.owner.session().state().layer_tools.opacity_popup, Some(layer_id), "web={web_batch}: popup stays open at Down 0");
                h.send_touch(&[(1, ctk::PointerPhase::Down, popup_pt)]);
                h.send_touch(&[(1, second_end, popup_pt)]);
                assert_eq!(h.owner.session().state().layer_tools.opacity_popup, Some(layer_id), "web={web_batch} {second_end:?}: popup stays open before Up 0");
                h.send_touch(&[(0, ctk::PointerPhase::Up, [200.0, 200.0])]);

                assert_eq!(
                    h.owner.session().state().layer_tools.opacity_popup,
                    None,
                    "web={web_batch} {second_end:?}: finger 0's deferred transient dismissal must commit at Up 0",
                );
                assert!(h.drawer_open(), "web={web_batch} {second_end:?}: Layers drawer must stay open");
                assert_eq!(h.content_touches, touches0, "web={web_batch} {second_end:?}: zero canvas events");
            }
        }
    }

    #[test]
    fn phone_and_web_merged_drawer_swipe_returns_never_activate_search_or_more() {
        use crate::capy_app::{CapyActionSink, CapyChrome, CapyContentSink, CapyCtkApp};
        use ctk_runtime::platform::{AccessibilityPlatform, LoopSlot, LoopWaker, ShellHandle};
        use ctk_runtime::router::{ContentEventSink, InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput, dispatch_content_action};
        use ctk_runtime::state::{ShellLayout, ShellUiSender, SurfaceConfigure};
        use layer_ui::{BrushSetFamily, CommandId, DrawerPicker, MessageId, PhoneAction};
        use layer_ui_app::TargetQuery;

        struct Quiet;
        impl LoopWaker for Quiet { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        struct QuietJoin;
        impl ctk_runtime::platform::ShellJoin for QuietJoin { fn join(self: Box<Self>) {} }
        struct RecordingShell { ime_enabled: Arc<AtomicBool> }
        impl ShellHandle for RecordingShell {
            fn send(&self, cmd: ShellCmd) {
                if let ShellCmd::SetImeState(ime) = cmd {
                    self.ime_enabled.store(ime.enabled, Ordering::Relaxed);
                }
            }
            fn stop(&self) {}
        }
        #[derive(Default)]
        struct A11yTree {
            root: Option<accesskit::NodeId>,
            nodes: std::collections::HashMap<accesskit::NodeId, accesskit::Node>,
        }
        impl A11yTree {
            fn apply(&mut self, update: accesskit::TreeUpdate) {
                if let Some(tree) = update.tree {
                    self.root = Some(tree.root);
                }
                for (id, node) in update.nodes {
                    self.nodes.insert(id, node);
                }
            }
            fn live_nodes(&self) -> Vec<&accesskit::Node> {
                let Some(root) = self.root else { return Vec::new() };
                let mut out = Vec::new();
                let mut stack = vec![root];
                let mut seen = std::collections::HashSet::new();
                while let Some(id) = stack.pop() {
                    if !seen.insert(id) { continue; }
                    if let Some(node) = self.nodes.get(&id) {
                        out.push(node);
                        stack.extend(node.children().iter().copied());
                    }
                }
                out
            }
            fn button_center(&self, label: &str) -> Option<[f32; 2]> {
                self.live_nodes().into_iter().find_map(|node| {
                    (node.role() == accesskit::Role::Button && node.label() == Some(label))
                        .then(|| node.bounds())
                        .flatten()
                        .map(|b| [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32])
                })
            }
            fn has_search_input(&self) -> bool {
                self.live_nodes().into_iter().any(|n| n.role() == accesskit::Role::SearchInput)
            }
        }
        struct RecordingA11y(Arc<std::sync::Mutex<A11yTree>>);
        impl AccessibilityPlatform for RecordingA11y {
            fn is_active(&self) -> bool { true }
            fn set_focused(&mut self, _: bool) {}
            fn set_root_bounds(&mut self, _: f64, _: f64) {}
            fn update_tree(&mut self, update: accesskit::TreeUpdate) {
                self.0.lock().unwrap().apply(update);
            }
        }

        struct SyncPhoneHarness {
            owner: super::fixture::OwnerFixture,
            shared: Arc<ctk_runtime::state::SharedState<layer_ui::UiSnapshot>>,
            ui_tx: CapyUiSender,
            comp_rx: mpsc::Receiver<CompMsg>,
            ui_body: Box<dyn ctk_runtime::platform::LoopBody>,
            router: InputRouter,
            sink: Arc<dyn ContentEventSink>,
            a11y: Arc<std::sync::Mutex<A11yTree>>,
            ime_enabled: Arc<AtomicBool>,
            web_batch: bool,
            content_touches: usize,
        }

        impl SyncPhoneHarness {
            fn new(web_batch: bool) -> Self {
                let size = [411u32, 869];
                let mut owner = if web_batch {
                    super::fixture::OwnerFixture::web_phone(size)
                } else {
                    super::fixture::OwnerFixture::phone_device(size, Default::default())
                };
                for _ in 0..3 {
                    owner.turn();
                    owner.report_launch_presented();
                }
                owner.turn();
                owner.dispatch(UiAction::SystemMotionChanged { reduced: true });
                owner.turn();

                let shared = Arc::new(ctk_runtime::state::SharedState::<layer_ui::UiSnapshot>::with_clock(owner.clock.clone()));
                shared.shell.layout.store(Arc::new(ShellLayout {
                    geometry_epoch: 1,
                    size: SurfaceSize::Logical(size),
                    configured: true,
                    ..Default::default()
                }));
                let waker: Arc<dyn LoopWaker> = Arc::new(Quiet);
                let (raw_tx, ui_rx) = mpsc::channel();
                let ui_tx = CapyUiSender::new(raw_tx, Arc::clone(&waker));
                let captured: Arc<std::sync::Mutex<Option<ctk_runtime::platform::LoopStart>>> = Arc::new(std::sync::Mutex::new(None));
                let slot_cap = Arc::clone(&captured);
                let ui_slot = LoopSlot::new(waker, move |start| {
                    *slot_cap.lock().unwrap() = Some(start);
                    Ok(Box::new(QuietJoin))
                });
                let a11y = Arc::new(std::sync::Mutex::new(A11yTree::default()));
                let a11y_for_ui = Arc::clone(&a11y);
                let ime_enabled = Arc::new(AtomicBool::new(false));
                let (comp_tx, comp_rx) = mpsc::channel();
                let _join = ctk_runtime::ui::start_ui_loop(
                    ui_slot,
                    CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner.sender(), Arc::new(CapyChrome::default())),
                    Arc::clone(&shared),
                    ui_tx.clone(),
                    ui_rx,
                    CompSender::new(comp_tx, Arc::new(Quiet)),
                    Box::new(move |initial, _, _| {
                        a11y_for_ui.lock().unwrap().apply(initial);
                        Box::new(RecordingA11y(Arc::clone(&a11y_for_ui)))
                    }),
                    Arc::new(CapyActionSink::new(owner.sender())),
                    Arc::new(RecordingShell { ime_enabled: Arc::clone(&ime_enabled) }),
                    Arc::new(ctk_runtime::services::UnsupportedServices::default()),
                ).unwrap();
                let ui_body = (captured.lock().unwrap().take().expect("synchronous ui start"))().expect("synchronous ui loop body");
                ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();
                let router = InputRouter::new(
                    shared.runtime_core(),
                    CompSender::new(mpsc::channel().0, Arc::new(Quiet)),
                    ShellUiSender::from_ui_tx(ui_tx.clone()),
                );
                let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(
                    owner.sender(),
                    Arc::new(crate::capy_app::wayland_pen_device_info),
                ));
                let mut h = Self { owner, shared, ui_tx, comp_rx, ui_body, router, sink, a11y, ime_enabled, web_batch, content_touches: 0 };
                h.owner.settle(32);
                h.settle();
                h
            }

            fn pump_ui_once(&mut self) -> bool {
                let _ = self.ui_body.handle();
                let _ = self.ui_body.render();
                let mut presented = false;
                while let Ok(message) = self.comp_rx.try_recv() {
                    if let CompMsg::Scene { frame, .. } = message {
                        self.shared.ui.present_frame(&frame);
                        let _ = self.ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq });
                        presented = true;
                    }
                }
                presented
            }

            fn settle(&mut self) {
                for _ in 0..12 {
                    let mut forwarded = false;
                    self.owner.turn();
                    for message in self.owner.ui.try_iter() {
                        let _ = self.ui_tx.send(message);
                        forwarded = true;
                    }
                    let presented = self.pump_ui_once();
                    if !forwarded && !presented {
                        return;
                    }
                }
            }

            fn query(&mut self, target: TargetQuery) -> Option<ctk_scene::Rect> {
                let (tx, rx) = mpsc::channel();
                self.ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(target, tx), Delivery::BeforeRender)).unwrap();
                let _ = self.ui_body.handle();
                rx.try_recv().ok().flatten()
            }

            fn queue_touch(&mut self, slot: i32, phase: ctk::PointerPhase, pos: [f32; 2], dt_ms: u64) {
                self.owner.clock.advance_ms(dt_ms);
                let at_ns = self.owner.clock.now_ns();
                let input = TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(at_ns) };
                let sink = &self.sink;
                let counter = &mut self.content_touches;
                let mut dispatch = |action: RouterAction| {
                    if let RouterAction::ContentTouch(items) = &action {
                        *counter += items.len();
                    }
                    dispatch_content_action(Some(sink), action);
                };
                if self.web_batch {
                    self.router.handle(RouterInput::TouchSample { scale: 1.0, contact: input }, &mut dispatch);
                    self.router.handle(RouterInput::TouchFrame, &mut dispatch);
                } else {
                    self.router.handle(RouterInput::Touch { scale: 1.0, contacts: vec![input] }, &mut dispatch);
                }
            }

            fn run_path(&mut self, slot: i32, center: [f32; 2], steps: &[(ctk::PointerPhase, [f32; 2], u64)], merged: bool) {
                for &(phase, delta, dt_ms) in steps {
                    self.queue_touch(slot, phase, [center[0] + delta[0], center[1] + delta[1]], dt_ms);
                    if !merged {
                        let _ = self.pump_ui_once();
                    }
                }
                if merged {
                    let _ = self.pump_ui_once();
                }
                self.settle();
            }
        }

        let search_label = Localizer::shared(UiLanguage::English).text(MessageId::BRUSH_LIBRARY_SEARCH).to_string();
        let more_label = Localizer::shared(UiLanguage::English).text(MessageId::COMMON_MORE).to_string();
        type Step = (ctk::PointerPhase, [f32; 2], u64);
        let paths: &[(&str, &[Step], bool)] = &[
            ("M16 M0 U0", &[
                (ctk::PointerPhase::Down, [0.0, 0.0], 16),
                (ctk::PointerPhase::Move, [0.0, -16.0], 5),
                (ctk::PointerPhase::Move, [0.0, 0.0], 5),
                (ctk::PointerPhase::Up, [0.0, 0.0], 2),
            ], false),
            ("M16 M6 U6", &[
                (ctk::PointerPhase::Down, [0.0, 0.0], 16),
                (ctk::PointerPhase::Move, [0.0, -16.0], 5),
                (ctk::PointerPhase::Move, [0.0, -6.0], 5),
                (ctk::PointerPhase::Up, [0.0, -6.0], 2),
            ], false),
            ("M45 M0 U0", &[
                (ctk::PointerPhase::Down, [0.0, 0.0], 16),
                (ctk::PointerPhase::Move, [0.0, -45.0], 5),
                (ctk::PointerPhase::Move, [0.0, 0.0], 5),
                (ctk::PointerPhase::Up, [0.0, 0.0], 2),
            ], false),
            ("M12 slow M0 U0", &[
                (ctk::PointerPhase::Down, [0.0, 0.0], 16),
                (ctk::PointerPhase::Move, [0.0, -12.0], 16),
                (ctk::PointerPhase::Move, [0.0, 0.0], 180),
                (ctk::PointerPhase::Up, [0.0, 0.0], 40),
            ], true),
        ];

        for web_batch in [false, true] {
            for merged in [true, false] {
                for &(target_name, is_editor) in &[("picker-Search", false), ("editor-More", true)] {
                    for &(path_name, steps, stays_open) in paths {
                        let case = format!("web={web_batch} merged={merged} {target_name} {path_name}");
                        let mut h = SyncPhoneHarness::new(web_batch);
                        if is_editor {
                            h.owner.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
                        } else {
                            h.owner.dispatch(UiAction::Phone {
                                action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } },
                            });
                        }
                        h.settle();
                        let label = if is_editor { more_label.as_str() } else { search_label.as_str() };
                        let center = h.a11y.lock().unwrap().button_center(label)
                            .unwrap_or_else(|| panic!("{case}: missing button '{label}' in a11y tree"));
                        assert!(!h.a11y.lock().unwrap().has_search_input(), "{case}: search starts closed");
                        assert!(h.query(TargetQuery::PopupMenu).is_none(), "{case}: popup starts closed");

                        h.run_path(1, center, steps, merged);
                        assert_eq!(h.content_touches, 0, "{case}: swipe on header button must not touch canvas");
                        if is_editor {
                            assert!(h.query(TargetQuery::PopupMenu).is_none(), "{case}: swipe-return on editor More must not open menu");
                        } else {
                            assert!(!h.a11y.lock().unwrap().has_search_input(), "{case}: swipe-return on picker Search must not open search field");
                            assert!(!h.ime_enabled.load(Ordering::Relaxed), "{case}: swipe-return on picker Search must not request IME");
                        }

                        if !stays_open && h.a11y.lock().unwrap().button_center(label).is_none() {
                            if is_editor {
                                h.owner.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
                            } else {
                                h.owner.dispatch(UiAction::Phone {
                                    action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } },
                                });
                            }
                            h.settle();
                        }
                        let next_center = h.a11y.lock().unwrap().button_center(label)
                            .unwrap_or_else(|| panic!("{case}: button '{label}' mounted for follow-up tap"));
                        h.run_path(2, next_center, &[
                            (ctk::PointerPhase::Down, [0.0, 0.0], 16),
                            (ctk::PointerPhase::Up, [0.0, 0.0], 16),
                        ], merged);
                        assert_eq!(h.content_touches, 0, "{case}: follow-up tap must not touch canvas");
                        if is_editor {
                            assert!(h.query(TargetQuery::PopupMenu).is_some(), "{case}: still tap on editor More must open menu");
                        } else {
                            assert!(h.a11y.lock().unwrap().has_search_input(), "{case}: still tap on picker Search must open search field");
                            assert!(h.ime_enabled.load(Ordering::Relaxed), "{case}: still tap on picker Search must request IME");
                        }
                    }
                }
            }

            let mut h = SyncPhoneHarness::new(web_batch);
            h.owner.dispatch(UiAction::Phone {
                action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } },
            });
            h.settle();
            let center = h.a11y.lock().unwrap().button_center(&search_label).expect("picker Search button");
            h.run_path(3, center, &[
                (ctk::PointerPhase::Down, [0.0, 0.0], 16),
                (ctk::PointerPhase::Move, [12.0, 0.0], 8),
                (ctk::PointerPhase::Up, [12.0, 0.0], 8),
            ], true);
            assert!(h.a11y.lock().unwrap().has_search_input(), "web={web_batch}: 12 pt horizontal wobble inside bounds+8 on Search must still click once");
            assert!(h.ime_enabled.load(Ordering::Relaxed), "web={web_batch}: 12 pt horizontal wobble on Search activates IME");
        }
    }

    #[test]
    fn phone_and_web_outside_press_commits_at_lift_for_every_sheet_kind_and_popover() {
        use ctk_runtime::router::RouterInput;
        use layer_ui::{
            BrushSetFamily, CommandId, DrawerPicker, Panel, PhoneAction,
            PhoneCanvasPanel, PhoneSheetKind, PhoneTileKind,
        };
        use layer_ui_app::TargetQuery;

        #[derive(Clone, Copy, Debug)]
        enum Case {
            MenuRoot,
            MenuSubpage,
            SettingsBar,
            DrawerColor,
            DrawerFilters,
            DrawerBrushes,
            DrawerSelect,
            DrawerLayers,
            CommandSearch,
            Alert,
            BrushSettings,
            Calibration,
            CanvasPanel,
            ContextMenuPopover,
            TransientPopover,
        }

        impl Case {
            const ALL: [Self; 15] = [
                Self::MenuRoot,
                Self::MenuSubpage,
                Self::SettingsBar,
                Self::DrawerColor,
                Self::DrawerFilters,
                Self::DrawerBrushes,
                Self::DrawerSelect,
                Self::DrawerLayers,
                Self::CommandSearch,
                Self::Alert,
                Self::BrushSettings,
                Self::Calibration,
                Self::CanvasPanel,
                Self::ContextMenuPopover,
                Self::TransientPopover,
            ];

            fn outside_dismisses(self) -> bool {
                !matches!(self, Self::BrushSettings | Self::Calibration | Self::CanvasPanel)
            }

            fn pinch_keeps_open(self) -> bool {
                !matches!(
                    self,
                    Self::CommandSearch | Self::Alert | Self::ContextMenuPopover | Self::TransientPopover
                )
            }

            fn open(self, h: &mut PhoneRouterHarness, tag: &str) {
                match self {
                    Self::MenuRoot => {
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::Menu });
                        h.settle();
                        assert_eq!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Menu));
                        assert!(h.owner.session().state().phone.menu_navigation.parent().is_none());
                    }
                    Self::MenuSubpage => {
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::Menu });
                        h.settle();
                        h.owner.dispatch(UiAction::Phone {
                            action: PhoneAction::MenuOpen {
                                page: layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::Layer),
                                menu: None,
                            },
                        });
                        h.settle();
                        assert_eq!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Menu));
                        assert!(h.owner.session().state().phone.menu_navigation.parent().is_some());
                    }
                    Self::SettingsBar => {
                        if h.owner.session().state().settings_bar.is_none() {
                            h.owner.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
                            h.settle();
                        }
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } });
                        h.settle();
                        assert_eq!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::SettingsBar));
                    }
                    Self::DrawerColor => {
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } });
                        h.settle();
                        assert!(matches!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Drawer(_))));
                    }
                    Self::DrawerFilters => {
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } });
                        h.settle();
                        assert!(matches!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Drawer(_))));
                    }
                    Self::DrawerBrushes => {
                        h.owner.dispatch(UiAction::Phone {
                            action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } },
                        });
                        h.settle();
                        assert!(matches!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Drawer(_))));
                    }
                    Self::DrawerSelect => {
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Select } });
                        h.settle();
                        assert!(matches!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Drawer(_))));
                    }
                    Self::DrawerLayers => {
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } });
                        h.settle();
                        assert!(matches!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Drawer(_))));
                    }
                    Self::CommandSearch => {
                        h.owner.dispatch(UiAction::Invoke { command: CommandId::SearchCommands });
                        h.settle();
                        assert_eq!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::CommandSearch));
                    }
                    Self::Alert => {
                        if !h.owner.session().state().document_file.modified {
                            h.owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
                            h.settle();
                        }
                        let change = h.owner.app_mut().rt.session.request_document_close().expect("request close confirm");
                        h.owner.app_mut().rt.publish_snapshot(change, SnapshotSource::Action);
                        h.settle();
                        assert!(layer_ui::pending_close_confirm(&h.owner.session().state().requests).is_some());
                    }
                    Self::BrushSettings => {
                        h.owner.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
                        h.settle();
                        assert_eq!(
                            h.owner.session().state().active_phone_sheet(),
                            Some(PhoneSheetKind::BrushSettings),
                            "{tag}: BrushSettings must open",
                        );
                    }
                    Self::Calibration => {
                        h.owner.dispatch(UiAction::Invoke { command: CommandId::PenPressure });
                        h.settle();
                        assert_eq!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Calibration));
                    }
                    Self::CanvasPanel => {
                        h.set_finger_drawing(0);
                        h.owner.dispatch(UiAction::Invoke { command: CommandId::Hand });
                        h.settle();
                        h.owner.dispatch(UiAction::Invoke { command: CommandId::FrequencySeparation });
                        h.settle();
                        assert_eq!(
                            h.owner.session().state().active_phone_sheet(),
                            Some(PhoneSheetKind::CanvasPanel(PhoneCanvasPanel::Separation)),
                        );
                    }
                    Self::ContextMenuPopover => {
                        let layout = h.owner.session().phone_layout().expect("phone layout");
                        let bar = h.owner.session().state().phone_bar().expect("phone bar");
                        let tile_idx = bar.tiles.iter()
                            .position(|t| t.enabled && matches!(t.kind, PhoneTileKind::Control(_)))
                            .expect("enabled phone control tile");
                        let b = layout.tiles[tile_idx];
                        let pos = [b.x + b.width * 0.5, b.y + b.height * 0.5];
                        h.owner.clock.advance_ms(16);
                        let opened = h.router.try_secondary_click(
                            ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary },
                            Some(pos),
                            Default::default(),
                            h.owner.clock.now_ns(),
                            |_| {},
                        );
                        assert!(opened, "secondary click on phone tile must route to UI");
                        h.settle();
                        assert!(h.shared.ui.presented_hits().regions.menu().is_some(), "context menu popover must be open");
                    }
                    Self::TransientPopover => {
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } });
                        h.settle();
                        let layer_id = h.owner.session().state().layers[0].id;
                        let row = h.query(TargetQuery::LayerRow(layer_id)).expect("active layer row");
                        let a = [row.x + row.width * 0.43, row.y + row.height * 0.5];
                        let b = [row.x + row.width * 0.57, row.y + row.height * 0.5];
                        h.send_touch(&[(0, ctk::PointerPhase::Down, a), (1, ctk::PointerPhase::Down, b)]);
                        h.send_touch(&[(0, ctk::PointerPhase::Up, a), (1, ctk::PointerPhase::Up, b)]);
                        assert_eq!(h.owner.session().state().layer_tools.opacity_popup, Some(layer_id));
                        assert!(h.shared.ui.presented_hits().regions.1.is_some(), "transient popover must be presented");
                    }
                }
            }

            fn is_open(self, h: &PhoneRouterHarness) -> bool {
                match self {
                    Self::MenuRoot => h.owner.session().state().active_phone_sheet() == Some(PhoneSheetKind::Menu),
                    Self::MenuSubpage => {
                        h.owner.session().state().active_phone_sheet() == Some(PhoneSheetKind::Menu)
                            && h.owner.session().state().phone.menu_navigation.parent().is_some()
                    }
                    Self::SettingsBar => h.owner.session().state().active_phone_sheet() == Some(PhoneSheetKind::SettingsBar),
                    Self::DrawerColor
                    | Self::DrawerFilters
                    | Self::DrawerBrushes
                    | Self::DrawerSelect
                    | Self::DrawerLayers => matches!(h.owner.session().state().active_phone_sheet(), Some(PhoneSheetKind::Drawer(_))),
                    Self::CommandSearch => h.owner.session().state().command_search.is_some(),
                    Self::Alert => layer_ui::pending_close_confirm(&h.owner.session().state().requests).is_some(),
                    Self::BrushSettings => h.owner.session().state().active_phone_sheet() == Some(PhoneSheetKind::BrushSettings),
                    Self::Calibration => h.owner.session().state().active_phone_sheet() == Some(PhoneSheetKind::Calibration),
                    Self::CanvasPanel => matches!(
                        h.owner.session().state().active_phone_sheet(),
                        Some(PhoneSheetKind::CanvasPanel(PhoneCanvasPanel::Separation)),
                    ),
                    Self::ContextMenuPopover => h.shared.ui.presented_hits().regions.menu().is_some(),
                    Self::TransientPopover => h.owner.session().state().layer_tools.opacity_popup.is_some(),
                }
            }

            fn close(self, h: &mut PhoneRouterHarness) {
                match self {
                    Self::Alert => {
                        if let Some((id, _)) = layer_ui::pending_close_confirm(&h.owner.session().state().requests) {
                            h.owner.send(OwnerMsg::RespondDocumentClose {
                                id,
                                decision: layer_ui::CloseDecision::Cancel,
                                reply: None,
                            });
                            h.settle();
                        }
                    }
                    Self::ContextMenuPopover => {
                        if self.is_open(h) {
                            h.send_touch(&[(0, ctk::PointerPhase::Down, [195.0, 120.0])]);
                            h.send_touch(&[(0, ctk::PointerPhase::Up, [195.0, 120.0])]);
                        }
                    }
                    Self::TransientPopover => {
                        if self.is_open(h) {
                            h.send_touch(&[(0, ctk::PointerPhase::Down, [195.0, 120.0])]);
                            h.send_touch(&[(0, ctk::PointerPhase::Up, [195.0, 120.0])]);
                        }
                        h.owner.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } });
                        h.settle();
                    }
                    Self::CanvasPanel => {
                        if self.is_open(h) {
                            h.owner.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } });
                            h.settle();
                        }
                        h.owner.dispatch(UiAction::Invoke { command: CommandId::DrawingBrush });
                        h.settle();
                        h.set_finger_drawing(1);
                    }
                    _ => {
                        if self.is_open(h) {
                            h.owner.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } });
                            h.settle();
                        }
                    }
                }
                h.owner.settle(32);
                h.settle();
                assert!(!self.is_open(h), "{self:?} must be closed during cleanup");
            }
        }

        let outside = [195.0, 140.0];
        let drain_canvas = |h: &mut PhoneRouterHarness, where_: &str| {
            for _ in 0..32 {
                h.owner.clock.advance_ms(16);
                let _ = h.owner.take_frames();
                h.owner.deliver();
                if !h.owner.session().engine().backend().startup.canvas_ready {
                    h.owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
                    h.owner.worker.show_drawing();
                    h.owner.deliver();
                }
                let _ = h.owner.render_now();
                h.owner.deliver();
                h.owner.turn();
                if !h.owner.runtime().waiting_for_worker
                    && h.owner.session().stroke_lifecycle() == layer_ui::StrokeLifecycle::Idle
                {
                    break;
                }
            }
            h.settle();
            assert_eq!(
                h.owner.session().stroke_lifecycle(),
                layer_ui::StrokeLifecycle::Idle,
                "{where_}: waiting={} in_flight={} canvas_ready={}",
                h.owner.runtime().waiting_for_worker,
                h.owner.worker.frames_in_flight().load(Ordering::Acquire),
                h.owner.session().engine().backend().startup.canvas_ready,
            );
        };
        for web_batch in [false, true] {
            let mut h = PhoneRouterHarness::new(web_batch, [390, 844]);
            if !h.owner.session().state().workspace.layout.fixed_settings() {
                let mut ws = h.owner.session().state().workspace.clone();
                let platform = h.owner.session().state().platform;
                ws.layout = layer_ui::WorkspacePreset::Painter.layout(platform);
                h.owner.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
                h.settle();
            }
            h.owner.deliver();
            h.owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            h.owner.worker.show_drawing();
            h.owner.settle(32);
            h.settle();
            assert!(h.owner.session().engine().backend().startup.canvas_ready);
            h.set_finger_drawing(1);

            for case in Case::ALL {
                for use_pen in [false, true] {
                    let tag = format!("web={web_batch} case={case:?} pen={use_pen}");
                    case.open(&mut h, &tag);
                    assert!(case.is_open(&h), "{tag}: opened");

                    if use_pen {
                        let _ = h.send_pen(PenPhase::Down, outside, 0.6);
                    } else {
                        let _ = h.send_touch(&[(0, ctk::PointerPhase::Down, outside)]);
                    }
                    assert!(case.is_open(&h), "{tag}: outside Down must keep open");

                    h.owner.clock.advance_ms(220);
                    if use_pen {
                        let _ = h.send_pen(PenPhase::Move, outside, 0.6);
                    } else {
                        let _ = h.send_touch(&[(0, ctk::PointerPhase::Move, outside)]);
                    }
                    let _ = h.route(RouterInput::Tick { time_ns: h.owner.clock.now_ns() });
                    h.settle();
                    assert!(case.is_open(&h), "{tag}: outside hold must keep open");

                    if use_pen {
                        let _ = h.send_pen(PenPhase::Up, outside, 0.0);
                    } else {
                        let _ = h.send_touch(&[(0, ctk::PointerPhase::Up, outside)]);
                    }
                    drain_canvas(&mut h, &tag);
                    if case.outside_dismisses() {
                        assert!(!case.is_open(&h), "{tag}: lift must close");
                    } else {
                        assert!(case.is_open(&h), "{tag}: non-dismissable sheet must stay open on lift");
                    }

                    if use_pen {
                        h.owner.clock.advance_ms(3000);
                    }
                    if !case.is_open(&h) {
                        case.open(&mut h, &tag);
                    }
                    assert!(case.is_open(&h), "{tag}: reopened for cancel");

                    if use_pen {
                        let _ = h.send_pen(PenPhase::Down, outside, 0.6);
                    } else {
                        let _ = h.send_touch(&[(1, ctk::PointerPhase::Down, outside)]);
                    }
                    h.owner.clock.advance_ms(220);
                    if use_pen {
                        let _ = h.send_pen(PenPhase::Move, outside, 0.6);
                        let _ = h.send_pen(PenPhase::Cancel, outside, 0.0);
                    } else {
                        let _ = h.send_touch(&[(1, ctk::PointerPhase::Move, outside)]);
                        let _ = h.send_touch(&[(1, ctk::PointerPhase::Cancel, outside)]);
                    }
                    drain_canvas(&mut h, &tag);
                    assert!(case.is_open(&h), "{tag}: outside cancel must keep open");
                    if use_pen {
                        h.owner.clock.advance_ms(3000);
                    }

                    if !use_pen && case.pinch_keeps_open() {
                        let cam0 = h.owner.session().camera().zoom;
                        let (p0, p1, m0, m1) = if cam0 > 2.0 {
                            ([100.0, 140.0], [290.0, 140.0], [145.0, 140.0], [245.0, 140.0])
                        } else {
                            ([145.0, 140.0], [245.0, 140.0], [100.0, 140.0], [290.0, 140.0])
                        };
                        let _ = h.send_touch(&[(2, ctk::PointerPhase::Down, p0), (3, ctk::PointerPhase::Down, p1)]);
                        let _ = h.send_touch(&[(2, ctk::PointerPhase::Move, m0), (3, ctk::PointerPhase::Move, m1)]);
                        let _ = h.send_touch(&[(2, ctk::PointerPhase::Up, m0), (3, ctk::PointerPhase::Up, m1)]);
                        assert!(case.is_open(&h), "{tag}: canvas pinch must keep sheet open");
                        assert!(
                            (h.owner.session().camera().zoom - cam0).abs() > 0.01,
                            "{tag}: canvas pinch must zoom canvas ({cam0} -> {})",
                            h.owner.session().camera().zoom,
                        );
                    }

                    case.close(&mut h);
                    drain_canvas(&mut h, &tag);
                }
            }
        }
    }

    #[test]
    fn a_finger_that_moved_while_the_owner_was_busy_paints_instead_of_opening_the_color_glass() {
        use ctk_runtime::router::{ContactRoute, InputTimestamp};
        for moved in [true, false] {
            let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
            owner.turn();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            owner.worker.show_drawing();
            owner.turn();
            assert!(owner.worker.complete_launch_frame());
            owner.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::FingerDrawing,
                value: layer_ui::PreferenceValue::Choice(layer_ui::FingerDrawing::ALL.iter().position(|mode| *mode == layer_ui::FingerDrawing::On).unwrap() as u32),
            } });
            owner.settle(64);
            let touch = |phase, x: f32, t| OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                id: 1, phase, position_physical: [x, 400.], time: InputTimestamp { event_ns: t, receipt_ns: t }, route: ContactRoute::Direct,
                cancel_reason: layer_ui::TouchCancelReason::Rollback, navigation_only: false,
            }]);
            let hold_ms = u64::from(owner.session().touch_policy().hold_ms);
            owner.send(touch(ContactPhase::Down, 600., owner.clock.now_ns()));
            owner.turn();
            let (clock, sender) = (owner.clock.clone(), owner.owner.clone());
            owner.send(OwnerMsg::LocalWork(Box::new(move || {
                for step in 1..=12u8 {
                    clock.advance_ms(8);
                    if moved { sender.send(touch(ContactPhase::Move, 600. + 6. * f32::from(step), clock.now_ns())); }
                }
                clock.advance_ms(hold_ms);
            })));
            owner.turn();
            assert!(owner.session().color_picker_overlay().is_none(), "moved {moved}: the owner has not read what the finger did meanwhile");
            for _ in 0..3 { owner.turn(); }
            assert_eq!(owner.session().color_picker_overlay().is_none(), moved, "only a finger held still opens the color glass");
            assert_eq!(owner.session().engine().has_active_stroke(), moved);
        }
    }

    #[test]
    fn a_held_finger_grows_the_color_glass_and_a_second_finger_navigates_while_it_shrinks() {
        use ctk_runtime::router::{ContactRoute, InputTimestamp};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.turn();
        assert!(owner.worker.complete_launch_frame());
        owner.settle(64);
        let touch = |owner: &mut super::fixture::OwnerFixture, id: u64, phase: ContactPhase, position_physical: [f32; 2]| {
            let t = owner.clock.now_ns();
            owner.send(OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                id, phase, position_physical, time: InputTimestamp { event_ns: t, receipt_ns: t }, route: ContactRoute::Direct,
                cancel_reason: layer_ui::TouchCancelReason::Rollback, navigation_only: false,
            }]));
        };
        let glass = |owner: &super::fixture::OwnerFixture| owner.session().engine().backend().picker.map_or(0., |glass| glass.radius);
        let rest = |owner: &mut super::fixture::OwnerFixture| {
            let mut radii = Vec::new();
            while owner.runtime().loupe.is_moving() {
                owner.take_frames();
                owner.turn();
                assert!(owner.take_frames() > 0, "every step of the spring is presented");
                radii.push(glass(owner));
                assert!(radii.len() < 60, "{radii:?}");
            }
            owner.worker.answer_color_samples([1.; 4]);
            owner.settle(8);
            owner.take_frames();
            for _ in 0..30 { owner.turn(); }
            assert_eq!(owner.take_frames(), 0, "a glass at rest asks for no frames");
            radii
        };

        touch(&mut owner, 1, ContactPhase::Down, [600., 400.]);
        owner.turn();
        owner.clock.advance_ms(u64::from(owner.session().touch_policy().hold_ms));
        for _ in 0..4 { if !owner.runtime().loupe.is_moving() { owner.turn(); } }
        let grown = rest(&mut owner);
        assert!(grown.iter().any(|radius| *radius > 80.) && grown.last() == Some(&layer_ui::LOUPE_RADIUS), "{grown:?}");

        touch(&mut owner, 2, ContactPhase::Down, [800., 400.]);
        owner.turn();
        assert!(owner.session().color_picker_overlay().is_none() && owner.runtime().loupe.is_moving());
        let zoom = owner.state().camera.zoom;
        touch(&mut owner, 2, ContactPhase::Move, [900., 400.]);
        owner.turn();
        assert!(owner.state().camera.zoom > zoom * 1.1 && glass(&owner) > 0., "both fingers navigate while the glass shrinks");
        let shrunk = rest(&mut owner);
        assert!(shrunk.last() == Some(&0.) && owner.session().engine().backend().picker.is_none(), "{shrunk:?}");
    }

    #[test]
    fn ended_ruler_strokes_clear_held_line_without_hover() {
        use ctk_runtime::router::{ContactRoute, InputTimestamp};
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.worker.publish_backing();
        let finish_startup = |owner: &mut super::fixture::OwnerFixture| {
            for _ in 0..4 {
                owner.turn();
                owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
                owner.worker.show_drawing();
                let _ = owner.worker.complete_launch_frame();
            }
        };
        finish_startup(&mut owner);
        owner.settle(32);
        owner.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Monoline as u32 });
        finish_startup(&mut owner);
        owner.settle(32);

        let guide_and_held_lines = |owner: &super::fixture::OwnerFixture| {
            let cursor = &owner.session().engine().backend().cursor;
            [cursor.iter().filter(|seg| seg.marker < 0. && (seg.distance as u32 & 63) >= 62).count(), cursor.iter().filter(|seg| seg.marker == 0. && (seg.to[0] - seg.from[0]).hypot(seg.to[1] - seg.from[1]) > 200.).count()]
        };
        let touch = |owner: &mut super::fixture::OwnerFixture, id: u64, phase: ContactPhase, pos: [f32; 2], dt_ms: u64| {
            owner.clock.advance_ms(dt_ms);
            let t = owner.clock.now_ns();
            owner.send(OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                id,
                phase,
                position_physical: pos,
                time: InputTimestamp { event_ns: t, receipt_ns: t },
                route: ContactRoute::Direct,
                cancel_reason: layer_ui::TouchCancelReason::Rollback,
                navigation_only: false,
            }]));
        };
        let check_cleared = |owner: &mut super::fixture::OwnerFixture, label: &str| {
            owner.worker.take_frames();
            owner.turn();
            assert_eq!(guide_and_held_lines(owner), [1, 0], "{label}: cursor drops held line on the very next frame without hover");
            assert!(owner.session().engine().active_ruler_constraint().is_none(), "{label}: engine dropped constraint");
            if owner.runtime().needs_present {
                owner.worker.take_frames();
                owner.turn();
            }
            assert!(owner.worker.take_frames() > 0, "{label}: cleared cursor frame went out with no event");
            assert_eq!(guide_and_held_lines(owner), [1, 0], "{label}: held line stays gone");
            assert!(!owner.runtime().needs_present, "{label}: no extra present left pending");
        };

        owner.dispatch(UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::FingerDrawing,
                value: layer_ui::PreferenceValue::Choice(
                    layer_ui::FingerDrawing::ALL.iter().position(|m| *m == layer_ui::FingerDrawing::On).unwrap() as u32,
                ),
            },
        });
        owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Ruler { kind: layer_core::RulerKind::Perspective } } });
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Brush });
        finish_startup(&mut owner);
        assert_eq!(guide_and_held_lines(&owner), [1, 0], "idle 1-point guide shows horizon only");

        let [wx, wy, ww, wh] = owner.state().camera.work_area;
        let start = [wx + ww * 0.45, wy + wh * 0.6];
        let far = [start[0] + 120., start[1]];
        let near = [start[0] + 2., start[1]];
        let other = [wx + ww * 0.3, wy + wh * 0.3];

        touch(&mut owner, 1, ContactPhase::Down, start, 16);
        owner.turn();
        touch(&mut owner, 1, ContactPhase::Move, far, 16);
        for _ in 0..3 { owner.turn(); }
        assert!(owner.session().engine().has_active_stroke(), "touch drag starts an active stroke");
        assert!(owner.session().engine().active_ruler_constraint().is_some(), "stroke holds a ruler direction");
        assert_eq!(guide_and_held_lines(&owner), [1, 1], "drawing along a direction shows the held line");
        let undo = owner.session().engine().undo_len();
        touch(&mut owner, 1, ContactPhase::Move, near, 16);
        touch(&mut owner, 1, ContactPhase::Up, near, 16);
        for _ in 0..8 { if owner.session().engine().has_active_stroke() { owner.turn(); } }
        assert_eq!(owner.session().engine().undo_len(), undo + 1, "lifting near the start keeps the line drawn before");
        check_cleared(&mut owner, "lift near the start");

        owner.clock.advance_ms(500);
        touch(&mut owner, 2, ContactPhase::Down, start, 16);
        owner.turn();
        touch(&mut owner, 2, ContactPhase::Move, far, 16);
        for _ in 0..3 { owner.turn(); }
        assert_eq!(guide_and_held_lines(&owner), [1, 1], "stroke 2 holds line before Escape");
        owner.clock.advance_ms(16);
        let esc = ctk::KeyPress { keysym: 0xff1b, utf8: String::new(), modifiers: Default::default() };
        owner.send(OwnerMsg::Key { key: esc, pressed: true, input_ns: owner.clock.now_ns(), divider: None });
        check_cleared(&mut owner, "Escape while drawing");
        touch(&mut owner, 2, ContactPhase::Up, far, 16);
        for _ in 0..3 { owner.turn(); }

        owner.clock.advance_ms(500);
        touch(&mut owner, 3, ContactPhase::Down, start, 16);
        owner.turn();
        touch(&mut owner, 3, ContactPhase::Move, far, 16);
        owner.turn();
        assert_eq!(guide_and_held_lines(&owner), [1, 1], "stroke 3 holds line before second finger");
        touch(&mut owner, 4, ContactPhase::Down, other, 16);
        check_cleared(&mut owner, "second finger on perspective guide");
        touch(&mut owner, 3, ContactPhase::Up, far, 16);
        touch(&mut owner, 4, ContactPhase::Up, other, 16);
        for _ in 0..3 { owner.turn(); }

        owner.clock.advance_ms(500);
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Ruler });
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::DeleteRuler });
        owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Ruler { kind: layer_core::RulerKind::Straight } } });
        for _ in 0..3 { owner.turn(); }
        touch(&mut owner, 5, ContactPhase::Down, [start[0] - 80., start[1]], 16);
        owner.turn();
        touch(&mut owner, 5, ContactPhase::Move, [start[0] + 180., start[1]], 16);
        touch(&mut owner, 5, ContactPhase::Up, [start[0] + 180., start[1]], 16);
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Brush });
        finish_startup(&mut owner);
        assert_eq!(guide_and_held_lines(&owner), [1, 0], "idle straight ruler shows one line");
        owner.clock.advance_ms(500);
        touch(&mut owner, 6, ContactPhase::Down, start, 16);
        owner.turn();
        touch(&mut owner, 6, ContactPhase::Move, far, 16);
        owner.turn();
        assert_eq!(guide_and_held_lines(&owner), [1, 1], "active straight ruler stroke holds its line");
        touch(&mut owner, 7, ContactPhase::Down, other, 16);
        check_cleared(&mut owner, "second finger on straight ruler");
    }

    #[test]
    fn owner_pinch_quick_fits_restores_and_respects_cancel_and_explicit_end() {
        let mut owner = super::fixture::OwnerFixture::new([1200, 800]);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        let ms = 1_000_000u64;
        let send = |owner: &mut super::fixture::OwnerFixture, phase, scale, time_ns, explicit_end| {
            owner.send(OwnerMsg::Pinch {
                phase, origin_physical: [600., 400.], delta_physical: [0.; 2],
                scale, rotation: 0., time_ns, explicit_end,
            });
        };

        owner.app_mut().rt.session.gesture([600., 400.], [520., 360.], 2.5, 0.3).unwrap();
        let saved = owner.session().camera().view();

        let t0 = owner.clock.now_ns();
        send(&mut owner, GesturePhase::Begin, 1.0, t0, true);
        send(&mut owner, GesturePhase::Update, 0.6, t0 + 80 * ms, true);
        send(&mut owner, GesturePhase::End, 0.6, t0 + 90 * ms, true);
        owner.turn();
        assert!(owner.session().animating_view(), "explicit-end quick pinch starts fit");
        owner.clock.advance_ms(500);
        owner.turn();
        assert!(!owner.session().animating_view());
        assert_eq!(owner.session().camera().rotation, 0.0);
        assert_ne!(owner.session().camera().view(), saved);

        let t1 = owner.clock.now_ns();
        send(&mut owner, GesturePhase::Begin, 1.0, t1, true);
        send(&mut owner, GesturePhase::Update, 1.5, t1 + 60 * ms, true);
        send(&mut owner, GesturePhase::Cancel, 1.5, t1 + 80 * ms, true);
        owner.turn();
        assert!(!owner.session().animating_view(), "cancelled pinch stays ordinary zoom");
        assert_ne!(owner.session().camera().view(), saved);

        owner.app_mut().rt.session.gesture([600., 400.], [600., 400.], 1.0 / 1.5, 0.0).unwrap();
        let t2 = owner.clock.now_ns();
        send(&mut owner, GesturePhase::Begin, 1.0, t2, false);
        send(&mut owner, GesturePhase::Update, 0.6, t2 + 60 * ms, false);
        send(&mut owner, GesturePhase::End, 0.6, t2 + 80 * ms, false);
        owner.turn();
        assert!(!owner.session().animating_view(), "implicit-end pinch never quick fits");

        let t3 = owner.clock.now_ns();
        send(&mut owner, GesturePhase::Begin, 1.0, t3, true);
        send(&mut owner, GesturePhase::Update, 0.6, t3 + 60 * ms, true);
        send(&mut owner, GesturePhase::End, 0.6, t3 + 80 * ms, true);
        owner.turn();
        owner.clock.advance_ms(500);
        owner.turn();
        let pre_restore = owner.session().camera().view();
        owner.app_mut().rt.session.gesture([600., 400.], [520., 360.], 2.5, 0.3).unwrap();
        let saved2 = owner.session().camera().view();
        let t4 = owner.clock.now_ns();
        send(&mut owner, GesturePhase::Begin, 1.0, t4, true);
        send(&mut owner, GesturePhase::Update, 0.6, t4 + 60 * ms, true);
        send(&mut owner, GesturePhase::End, 0.6, t4 + 80 * ms, true);
        owner.turn();
        owner.clock.advance_ms(500);
        owner.turn();
        assert_eq!(owner.session().camera().view(), pre_restore);
        let t5 = owner.clock.now_ns();
        send(&mut owner, GesturePhase::Begin, 1.0, t5, true);
        send(&mut owner, GesturePhase::Update, 1.5, t5 + 60 * ms, true);
        send(&mut owner, GesturePhase::End, 1.5, t5 + 80 * ms, true);
        owner.turn();
        owner.clock.advance_ms(500);
        owner.turn();
        assert_eq!(owner.session().camera().view(), saved2);
    }
}
